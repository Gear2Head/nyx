//! `audiocpp_server` children on 127.0.0.1, one per model and backend, and the streaming speech
//! request: raw s16le audio in a chunked HTTP reply.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use nyx_voice::job::{self, Job};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    VoxQ8,
    VoxQ4,
    Pocket,
}

impl Model {
    pub fn family(self) -> &'static str {
        match self {
            Model::VoxQ8 | Model::VoxQ4 => "voxcpm2",
            Model::Pocket => "pocket_tts",
        }
    }

    pub fn rate(self) -> u32 {
        match self {
            Model::VoxQ8 | Model::VoxQ4 => 48_000,
            Model::Pocket => 24_000,
        }
    }

    /// Free VRAM it needs on the GPU, measured peak minus the idle card plus some room.
    pub fn vram(self) -> u64 {
        match self {
            Model::VoxQ8 => 3_600 << 20,
            Model::VoxQ4 => 2_600 << 20,
            Model::Pocket => 500 << 20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub model: Model,
    pub gpu: bool,
}

/// Loading VoxCPM q8 from a cold disk takes several seconds; this only catches a hung server.
const READY_TIMEOUT: Duration = Duration::from_secs(40);
const POLL: Duration = Duration::from_millis(50);
/// The first audio of a cold model comes after its lazy load.
const FIRST_BYTE: Duration = Duration::from_secs(60);
/// Kills a runaway server long before it can starve the machine.
const RAM_LIMIT: usize = 6 << 30;
/// 40 s of 48 kHz audio for one sentence; more means the model is babbling.
pub const MAX_AUDIO_BYTES: usize = 48_000 * 2 * 40;
const MAX_HEAD: usize = 16 * 1024;
/// A chunk size line is a few hex digits.
const MAX_SIZE_LINE: usize = 64;

pub struct Sidecar {
    pub key: Key,
    child: Child,
    /// Closing it kills the server, even if Nyx itself dies.
    _job: Job,
    pub port: u16,
    started: Instant,
    ready: bool,
    pub last_used: Instant,
}

impl Sidecar {
    pub fn spawn(key: Key, exe: &Path, model: &Path) -> Result<Self, String> {
        for path in [exe, model] {
            if !path.is_file() {
                return Err(format!("dosya yok: {}", path.display()));
            }
        }
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.local_addr())
            .map_err(|error| format!("boş port yok: {error}"))?
            .port();
        let mut command = Command::new(exe);
        command
            .arg("--model")
            .arg(model)
            .args(["--family", key.model.family(), "--model-id", "m"])
            .args(["--task", "tts", "--mode", "streaming", "--no-ui"])
            .args(["--backend", if key.gpu { "cuda" } else { "cpu" }])
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--threads", "4"])
            .current_dir(exe.parent().unwrap_or(exe))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (child, job) = job::spawn(&mut command, CREATE_NO_WINDOW, RAM_LIMIT)
            .map_err(|error| format!("{}: {error}", exe.display()))?;
        Ok(Self {
            key,
            child,
            _job: job,
            port,
            started: Instant::now(),
            ready: false,
            last_used: Instant::now(),
        })
    }

    /// Waits until `/health` answers; `stopped` ends the wait early with `Ok(false)`.
    pub fn wait_ready(&mut self, stopped: &dyn Fn() -> bool) -> Result<bool, String> {
        while !self.ready {
            if let Ok(Some(status)) = self.child.try_wait() {
                return Err(format!("ses sunucusu kapandı: {status}"));
            }
            // The port was free when picked but not held; a program that took it meanwhile would
            // read every sentence. audio.cpp is one process, so the child itself listens.
            if nyx_voice::llm::listens(self.port, self.child.id())
                && get(self.port, "/health").is_ok_and(|body| {
                    body.contains(r#""status":"ok""#) && body.contains(r#""backend""#)
                })
            {
                self.ready = true;
                break;
            }
            if self.started.elapsed() > READY_TIMEOUT {
                return Err("ses sunucusu zamanında hazır olmadı".into());
            }
            if stopped() {
                return Ok(false);
            }
            thread::sleep(POLL);
        }
        Ok(true)
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        // Already exited is the only failure, and the job kills it on drop anyway.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Whether a server unused since `last_used` should be unloaded at `now`.
pub fn idle(last_used: Instant, now: Instant, after: Duration) -> bool {
    now.saturating_duration_since(last_used) >= after
}

fn connect(port: u16, timeout: Duration) -> std::io::Result<TcpStream> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    Ok(stream)
}

fn get(port: u16, path: &str) -> Result<String, String> {
    let mut stream = connect(port, Duration::from_millis(500)).map_err(|e| e.to_string())?;
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let mut body = Vec::new();
    stream
        .take(MAX_HEAD as u64)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&body);
    match text.split_once("\r\n\r\n") {
        Some((head, body)) if head.split_whitespace().nth(1) == Some("200") => Ok(body.to_owned()),
        _ => Err("bozuk yanıt".into()),
    }
}

/// Posts `body` to `/v1/audio/speech` and hands the audio to `sink` as it arrives. `stream` gets
/// a clone of the socket first, so another thread can shut it down to interrupt. An empty reply is
/// an error: the server answers a failed synthesis with 200 and no audio.
pub fn speak(
    port: u16,
    body: &[u8],
    stream: &mut dyn FnMut(&TcpStream),
    sink: &mut dyn FnMut(&[i16]) -> bool,
) -> Result<usize, String> {
    let io = |e: std::io::Error| e.to_string();
    let mut socket = connect(port, FIRST_BYTE).map_err(io)?;
    stream(&socket);
    write!(
        socket,
        "POST /v1/audio/speech HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .map_err(io)?;
    socket.write_all(body).map_err(io)?;
    let mut reader = BufReader::new(socket);
    let status = line(&mut reader, MAX_HEAD)?;
    if status.split_whitespace().nth(1) != Some("200") {
        return Err(format!("HTTP {}", status.trim()));
    }
    let mut chunked = false;
    let mut head = status.len();
    loop {
        let line = line(&mut reader, MAX_HEAD.saturating_sub(head))?;
        if line.is_empty() {
            return Err("yanıt yarıda kesildi".into());
        }
        head += line.len();
        if line == "\r\n" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
            chunked = true;
        }
    }
    let mut pcm = Pcm::default();
    if chunked {
        loop {
            let size = line(&mut reader, MAX_SIZE_LINE)?;
            if size.is_empty() {
                break;
            }
            let size = usize::from_str_radix(size.trim().split(';').next().unwrap_or(""), 16)
                .map_err(|_| "bozuk parça".to_owned())?;
            if size == 0 {
                break;
            }
            if !pcm.read(&mut (&mut reader).take(size as u64), sink)? {
                return Ok(pcm.bytes);
            }
            let mut crlf = [0; 2];
            reader.read_exact(&mut crlf).map_err(io)?;
        }
    } else if !pcm.read(&mut reader, sink)? {
        return Ok(pcm.bytes);
    }
    if pcm.bytes < 2 {
        return Err("ses sunucusu boş ses döndü".into());
    }
    Ok(pcm.bytes)
}

/// One line of at most `max` bytes; empty at the end of the stream.
fn line(reader: &mut BufReader<TcpStream>, max: usize) -> Result<String, String> {
    let mut line = String::new();
    reader
        .take(max as u64)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    if !line.is_empty() && !line.ends_with('\n') {
        return Err("yanıt satırı çok uzun".into());
    }
    Ok(line)
}

/// Bytes to samples, a sample split across reads kept for the next.
#[derive(Default)]
struct Pcm {
    odd: Option<u8>,
    bytes: usize,
}

impl Pcm {
    /// `Ok(false)` once `sink` wants no more.
    fn read(
        &mut self,
        from: &mut dyn Read,
        sink: &mut dyn FnMut(&[i16]) -> bool,
    ) -> Result<bool, String> {
        let mut buffer = [0u8; 8192];
        let mut samples = Vec::with_capacity(buffer.len() / 2 + 1);
        loop {
            let read = from.read(&mut buffer).map_err(|e| e.to_string())?;
            if read == 0 {
                return Ok(true);
            }
            self.bytes += read;
            if self.bytes > MAX_AUDIO_BYTES {
                return Err("ses çok uzun".into());
            }
            samples.clear();
            let mut bytes = &buffer[..read];
            if let Some(low) = self.odd.take() {
                samples.push(i16::from_le_bytes([low, bytes[0]]));
                bytes = &bytes[1..];
            }
            let (pairs, rest) = bytes.as_chunks::<2>();
            samples.extend(pairs.iter().map(|p| i16::from_le_bytes(*p)));
            self.odd = rest.first().copied();
            if !samples.is_empty() && !sink(&samples) {
                return Ok(false);
            }
        }
    }
}

/// The audio files every voice needs: under `%LOCALAPPDATA%\GearTech\Nyx\models\tts`, or in the
/// old bench folder `tts-bench` until they are copied over.
#[derive(Debug, Clone)]
pub struct Paths {
    pub root: PathBuf,
    /// `root` is the bench folder, laid out as it was while the voices were chosen.
    pub bench: bool,
}

impl Paths {
    pub fn server(&self) -> PathBuf {
        self.root.join(if self.bench {
            r"native\bin-cuda\audiocpp_server.exe"
        } else {
            r"audiocpp\audiocpp_server.exe"
        })
    }

    pub fn model(&self, model: Model) -> PathBuf {
        self.root.join(match (self.bench, model) {
            (true, Model::VoxQ8) => r"native\models\VoxCPM2-GGUF\voxcpm2-q8_0.gguf",
            (true, Model::VoxQ4) => r"native\models\VoxCPM2-GGUF\voxcpm2-q4_k.gguf",
            (true, Model::Pocket) => r"native\models\pocket-tts-tr-gguf\pocket-tts-tr-q8_0.gguf",
            (false, Model::VoxQ8) => r"voxcpm2\voxcpm2-q8_0.gguf",
            (false, Model::VoxQ4) => r"voxcpm2\voxcpm2-q4_k.gguf",
            (false, Model::Pocket) => r"pocket\pocket-tts-tr-q8_0.gguf",
        })
    }

    pub fn reference(&self, name: &str) -> PathBuf {
        self.root.join("refs").join(name)
    }

    /// The public recording that Nyx's voice clones without her own.
    pub fn stand_in(&self) -> PathBuf {
        self.reference("nyx_stand_in.wav")
    }

    /// The voices that come with the Turkish Pocket model; in the bench folder they sit in the
    /// Hugging Face cache they came in.
    pub fn pocket_voice(&self, file: &str) -> Option<PathBuf> {
        if !self.bench {
            return Some(self.root.join(r"pocket\voices").join(file));
        }
        let snapshots = self
            .root
            .join(r"pocket\hf\hub\models--wite-tech--pocket-tts-turkish\snapshots");
        std::fs::read_dir(snapshots)
            .ok()?
            .flatten()
            .map(|entry| entry.path().join("voices").join(file))
            .find(|path| path.is_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers one request with `reply` written in `parts`, then closes.
    fn fake(reply: Vec<Vec<u8>>) -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream);
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap_or(0);
                }
            }
            let mut request = vec![0; length];
            let _ = reader.read_exact(&mut request);
            let mut stream = reader.into_inner();
            for part in reply {
                let _ = stream.write_all(&part);
                let _ = stream.flush();
                thread::sleep(Duration::from_millis(5));
            }
        });
        port
    }

    fn chunked(chunks: &[&[u8]]) -> Vec<Vec<u8>> {
        let mut parts = vec![
            b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec(),
        ];
        for chunk in chunks {
            let mut part = format!("{:x}\r\n", chunk.len()).into_bytes();
            part.extend_from_slice(chunk);
            part.extend_from_slice(b"\r\n");
            parts.push(part);
        }
        parts.push(b"0\r\n\r\n".to_vec());
        parts
    }

    fn collect(port: u16) -> (Result<usize, String>, Vec<i16>) {
        let mut got = Vec::new();
        let result = speak(port, b"{}", &mut |_| {}, &mut |s| {
            got.extend_from_slice(s);
            true
        });
        (result, got)
    }

    #[test]
    fn chunked_audio_arrives_with_split_samples_joined() {
        // 1, -2, 3 as s16le, cut in the middle of the second sample.
        let port = fake(chunked(&[&[1, 0, 0xFE], &[0xFF, 3, 0]]));
        let (result, got) = collect(port);
        assert_eq!(result, Ok(6));
        assert_eq!(got, [1, -2, 3]);
    }

    #[test]
    fn empty_and_failed_replies_are_errors() {
        let (result, _) = collect(fake(chunked(&[])));
        assert!(result.unwrap_err().contains("boş"));
        let (result, _) = collect(fake(vec![
            b"HTTP/1.1 503 Busy\r\nContent-Length: 0\r\n\r\n".to_vec(),
        ]));
        assert!(result.unwrap_err().contains("503"));
        let (result, _) = collect(fake(vec![
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n".to_vec(),
        ]));
        assert!(result.is_err());
        let endless = format!("HTTP/1.1 200 OK\r\nX: {}", "a".repeat(MAX_HEAD * 4));
        let (result, _) = collect(fake(vec![endless.into_bytes()]));
        assert!(result.unwrap_err().contains("uzun"));
        let (result, _) = collect(fake(vec![
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec(),
            "f".repeat(1000).into_bytes(),
        ]));
        assert!(result.unwrap_err().contains("uzun"));
    }

    #[test]
    fn a_server_whose_port_another_program_holds_is_never_ready() {
        let body = r#"{"status":"ok","backend":"cpu"}"#;
        let port = fake(vec![format!("HTTP/1.1 200 OK\r\n\r\n{body}").into_bytes()]);
        let mut command = Command::new("cmd.exe");
        command.args(["/c", "ping -n 30 127.0.0.1 >nul"]);
        let (child, job) = job::spawn(&mut command, CREATE_NO_WINDOW, 1 << 30).expect("spawn");
        let mut sidecar = Sidecar {
            key: Key {
                model: Model::Pocket,
                gpu: false,
            },
            child,
            _job: job,
            port,
            started: Instant::now(),
            ready: false,
            last_used: Instant::now(),
        };
        let polls = std::cell::Cell::new(0);
        let waited = sidecar.wait_ready(&|| {
            polls.set(polls.get() + 1);
            polls.get() > 3
        });
        assert_eq!(waited, Ok(false));
    }

    #[test]
    fn a_sink_that_stops_ends_the_read() {
        let port = fake(chunked(&[&[1, 0], &[2, 0], &[3, 0]]));
        let mut calls = 0;
        let result = speak(port, b"{}", &mut |_| {}, &mut |_| {
            calls += 1;
            false
        });
        assert_eq!(result, Ok(2));
        assert_eq!(calls, 1);
    }

    #[test]
    fn idle_is_measured_from_the_last_use() {
        let then = Instant::now();
        let after = Duration::from_secs(120);
        assert!(!idle(then, then + Duration::from_secs(119), after));
        assert!(idle(then, then + after, after));
        // A clock that seems to run backwards never unloads.
        assert!(!idle(then + after, then, after));
    }
}
