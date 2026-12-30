//! Command transcription through a warm `whisper-server` child process on 127.0.0.1.

use std::io::{self, Read, Write};
use std::mem;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
    IDXGIAdapter3, IDXGIFactory1,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::core::Interface;

use nyx_lang::Language;

use crate::VoiceError;
use crate::job::{self, Job};
use crate::model::Artifact;
use crate::names::{self, NameHint};

pub const MODEL: Artifact = Artifact {
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q8_0.bin",
    size: 874_188_075,
    sha256: "317eb69c11673c9de1e1f0d459b253999804ec71ac4c23c17ecf5fbe24e259a1",
    archive: false,
    root: None,
};
pub const SERVER_GPU: Artifact = Artifact {
    url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-win-cuda-12.4.0-x64.zip",
    size: 735_571_214,
    sha256: "34f872ce724ca1ff0a4afca481853e5ee74250f8cb22153e499f953562846039",
    archive: true,
    root: None,
};

/// Speech longer than this is cut: whisper hears 30 s at once and its server never sees more.
pub const MAX_AUDIO: usize = 30 * 16_000;
/// Without timestamps whisper skipped most of 7 in 18 clips of 26 to 28 s; with them it skipped
/// none. A shorter command never needs them.
const LONG_AUDIO: usize = 10 * 16_000;
const READY_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a finished command waits for a server that is still loading.
const FINISH_WAIT: Duration = Duration::from_millis(1500);
const PAUSE_AFTER_FAILURE: Duration = Duration::from_secs(60);
/// The rest after one answer that came too late: only long enough that the sentence it was for is
/// not waited for twice. A second in a row means a hung server.
const PAUSE_AFTER_TIMEOUT: Duration = Duration::from_secs(3);
/// Above this, whisper itself judges a segment to be silence.
const NO_SPEECH: f64 = 0.6;
/// Subtitle credits whisper learnt from Turkish video and invents for noise.
const HALLUCINATIONS: [&str; 4] = [
    "altyazı",
    "izlediğiniz için teşekkür",
    "abone olmayı unutmayın",
    "bir sonraki videoda görüşmek",
];
/// The same from English video, as a sentence begins; "Thank you." alone may be the user's.
const ENGLISH_HALLUCINATIONS: [&str; 6] = [
    "thanks for watching",
    "thank you for watching",
    "please subscribe",
    "don't forget to subscribe",
    "subtitles by",
    "transcription by",
];
/// A warm GPU server answers a command in about 150 ms and 28 s of speech in under 0.8 s; this
/// only catches a hung one. Speech over [`SHORT_AUDIO`] gets a quarter of its extra length more.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// The most any speech gets. The hub closes a dialog 60 s after its listen began: 8 s for speech
/// to begin, 30 s of it and this leave room for a server still loading and for seda.
const MAX_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// All a sentence for Kübra or her code may hold; the hub waits 20 s for the code, listen and all,
/// so it gets no more than [`REQUEST_TIMEOUT`].
const SHORT_AUDIO: usize = 8 * 16_000;
const POLL: Duration = Duration::from_millis(50);
/// Turbo q8 needs about 1.3 GB of VRAM; with less free, commands stay on Vosk. Whisper on the CPU
/// takes over 8 s per command (measured), so there is no CPU build.
pub const VRAM_NEEDED: u64 = 1_800 << 20;
/// Kills a runaway server long before it can starve the machine.
const RAM_LIMIT: usize = 3 << 30;
const MAX_RESPONSE: u64 = 1 << 20;

#[derive(Debug, Clone)]
pub struct Paths {
    pub model: PathBuf,
    pub server: PathBuf,
}

impl Paths {
    pub fn under(models: &Path) -> Self {
        Self {
            model: models.join(r"whisper\ggml-large-v3-turbo-q8_0.bin"),
            server: models.join(r"whisper.cpp-b5907-cuda\Release\whisper-server.exe"),
        }
    }
}

/// Downloads the model and the CUDA server build unless they are already there.
pub fn ensure(paths: &Paths) -> Result<(), VoiceError> {
    crate::model::ensure(&MODEL, &paths.model, &paths.model)?;
    let dest = paths
        .server
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| {
            VoiceError::Download(format!("üst klasör yok: {}", paths.server.display()))
        })?;
    crate::model::ensure(&SERVER_GPU, dest, &paths.server)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub text: String,
    pub confidence: f32,
}

/// How the engine's server fares, for the hub's self-check.
struct Health {
    loaded: AtomicBool,
    failed: AtomicBool,
}

impl Health {
    const fn new() -> Self {
        Self {
            loaded: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        }
    }
}

static HEALTH: Health = Health::new();

/// Whether the server is up or loading; the free VRAM no longer counts what it takes.
pub fn loaded() -> bool {
    HEALTH.loaded.load(Ordering::Relaxed)
}

/// Whether the last start or request failed, or the server died, and nothing was answered since.
pub fn failed() -> bool {
    HEALTH.failed.load(Ordering::Relaxed)
}

pub(crate) struct Running {
    pub(crate) child: Child,
    /// Closing it kills the server, even if Nyx itself dies.
    pub(crate) _job: Job,
    pub(crate) port: u16,
    pub(crate) started: Instant,
    pub(crate) ready: bool,
}

pub struct Server {
    paths: Paths,
    pub gpu: bool,
    hint: NameHint,
    /// What is spoken in the audio.
    pub language: Language,
    running: Option<Running>,
    last_used: Instant,
    /// After a failure whisper rests, so a broken server does not cost every command a timeout.
    paused_until: Option<Instant>,
    /// The last request timed out, and none was answered since.
    late: bool,
    /// How long the answer to so many samples is waited for; tests wait less.
    limit: fn(usize) -> Duration,
    /// Whether the run's own process listens on its port; tests stand in their fake server's.
    owns_port: fn(&Running) -> bool,
    /// Tests watch their own.
    health: &'static Health,
}

impl Server {
    pub fn new(paths: Paths, gpu: bool, hint: NameHint) -> Self {
        // A new engine may have better files.
        HEALTH.failed.store(false, Ordering::Relaxed);
        Self {
            paths,
            gpu,
            hint,
            language: Language::Turkish,
            running: None,
            last_used: Instant::now(),
            paused_until: None,
            late: false,
            limit: request_timeout,
            owns_port: |run| crate::llm::listens(run.port, run.child.id()),
            health: &HEALTH,
        }
    }

    /// Starts the server in the background so it loads while the user is still speaking. It stays
    /// off while the GPU is switched off or short of free VRAM.
    pub fn warm(&mut self) -> Result<(), VoiceError> {
        self.last_used = Instant::now();
        if !self.gpu {
            self.stop();
        }
        let paused = self
            .paused_until
            .is_some_and(|until| Instant::now() < until);
        if self.running.is_some()
            || !self.gpu
            || paused
            || free_vram().is_some_and(|free| free < VRAM_NEEDED)
        {
            return Ok(());
        }
        let started = spawn(&self.paths.server, &self.paths.model);
        self.running = Some(started.inspect_err(|_| self.failed())?);
        self.health.loaded.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Whether a server is up or loading, so it may answer the next command.
    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    /// Whether the server has loaded its model, so no text from it means no words.
    pub fn ready(&self) -> bool {
        self.running.as_ref().is_some_and(|run| run.ready)
    }

    fn failed(&self) {
        self.health.failed.store(true, Ordering::Relaxed);
    }

    /// Stops the server once it has been idle for `idle`.
    pub fn unload_after(&mut self, idle: Duration) {
        // One that died is only told of; the next command finds it gone, reports it and rests.
        if let Some(run) = &mut self.running
            && matches!(run.child.try_wait(), Ok(Some(_)))
        {
            self.health.loaded.store(false, Ordering::Relaxed);
            self.failed();
        }
        if self.running.is_some() && self.last_used.elapsed() >= idle {
            self.stop();
        }
    }

    pub fn stop(&mut self) {
        if let Some(mut run) = self.running.take() {
            self.health.loaded.store(false, Ordering::Relaxed);
            // Already exited is the only failure, and the job kills it on drop anyway.
            let _ = run.child.kill();
            let _ = run.child.wait();
        }
    }

    /// `None` while the server is meant to be off. Any failure stops it, so the next command starts
    /// a fresh one: soon after one timeout, only after a long rest for anything else.
    pub fn transcribe(&mut self, pcm: &[i16]) -> Result<Option<Transcript>, VoiceError> {
        let result = self.try_transcribe(pcm);
        self.last_used = Instant::now();
        result.map_err(|failure| {
            self.stop();
            self.failed();
            let first = matches!(failure, Failure::Timeout) && !mem::replace(&mut self.late, true);
            let rest = if first {
                PAUSE_AFTER_TIMEOUT
            } else {
                PAUSE_AFTER_FAILURE
            };
            self.paused_until = Some(Instant::now() + rest);
            failure.into()
        })
    }

    fn try_transcribe(&mut self, pcm: &[i16]) -> Result<Option<Transcript>, Failure> {
        self.warm()?;
        let Some(run) = self.running.as_mut() else {
            return Ok(None);
        };
        if !run.ready {
            // Still loading: this command takes Vosk's text and the server keeps warming for the next.
            if !wait_ready(run, FINISH_WAIT, READY_TIMEOUT)? {
                return Ok(None);
            }
            // whisper-server takes no key, and its port was free when picked but not held: a
            // program that took it meanwhile would hear every command.
            if !(self.owns_port)(run) {
                return Err(fail("port başka bir programda").into());
            }
        }
        let pcm = &pcm[..pcm.len().min(MAX_AUDIO)];
        let limit = (self.limit)(pcm.len());
        let hint = self.hint.get();
        let mut form = language_part(self.language);
        form.extend_from_slice(&multipart(pcm, &hint));
        let body = post(run.port, "/inference", &form, limit)?;
        self.late = false;
        let mut transcript = parse(&body, &hint)?;
        if self.language == Language::English {
            transcript.text = without_credits(&transcript.text);
        }
        self.health.failed.store(false, Ordering::Relaxed);
        Ok((!transcript.text.is_empty()).then_some(transcript))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

fn fail(message: impl Into<String>) -> VoiceError {
    VoiceError::Whisper(message.into())
}

/// Why a request got no answer. A timeout may be one slow answer; the rest means a broken server.
#[derive(Debug)]
pub(crate) enum Failure {
    Timeout,
    Broken(VoiceError),
}

impl From<VoiceError> for Failure {
    fn from(error: VoiceError) -> Self {
        Self::Broken(error)
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Self::Timeout,
            _ => Self::Broken(fail(error.to_string())),
        }
    }
}

impl From<Failure> for VoiceError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Timeout => fail("yanıt zamanında gelmedi"),
            Failure::Broken(error) => error,
        }
    }
}

/// How long the answer to `samples` of speech is waited for.
fn request_timeout(samples: usize) -> Duration {
    let extra = samples.saturating_sub(SHORT_AUDIO) as f64 / 16_000.0 / 4.0;
    (REQUEST_TIMEOUT + Duration::from_secs_f64(extra)).min(MAX_REQUEST_TIMEOUT)
}

fn spawn(exe: &Path, model: &Path) -> Result<Running, VoiceError> {
    for path in [exe, model] {
        if !path.is_file() {
            return Err(VoiceError::ModelMissing(path.to_owned()));
        }
    }
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .map_err(|error| fail(format!("boş port yok: {error}")))?
        .port();
    let mut command = Command::new(exe);
    command
        .arg("--model")
        .arg(model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["--language", "tr", "--no-timestamps", "--threads", "4"])
        // Its own folder holds the CUDA and ggml DLLs; nothing is loaded from Nyx's directory.
        .current_dir(exe.parent().unwrap_or(exe))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let (child, job) = job::spawn(&mut command, CREATE_NO_WINDOW, RAM_LIMIT)
        .map_err(|error| fail(format!("{}: {error}", exe.display())))?;
    Ok(Running {
        child,
        _job: job,
        port,
        started: Instant::now(),
        ready: false,
    })
}

/// `Ok(false)` when the server is still loading after `wait`; an error once it died or has loaded
/// for longer than `limit`.
pub(crate) fn wait_ready(
    run: &mut Running,
    wait: Duration,
    limit: Duration,
) -> Result<bool, VoiceError> {
    let deadline = Instant::now() + wait;
    loop {
        if let Ok(Some(status)) = run.child.try_wait() {
            return Err(fail(format!("sunucu kapandı: {status}")));
        }
        // whisper-server's exact reply, so another program that grabbed the port is not trusted.
        if post(run.port, "/health", &[], Duration::from_millis(500))
            .is_ok_and(|body| body.trim() == r#"{"status":"ok"}"#)
        {
            run.ready = true;
            return Ok(true);
        }
        if run.started.elapsed() > limit {
            return Err(fail("sunucu zamanında hazır olmadı"));
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(POLL);
    }
}

/// Free local VRAM budget of the adapter with the most dedicated memory (the discrete GPU on a
/// hybrid laptop), as Windows reports it to this process.
pub fn free_vram() -> Option<u64> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let adapter = (0..)
            .map_while(|index| factory.EnumAdapters1(index).ok())
            .max_by_key(|adapter| {
                adapter
                    .GetDesc1()
                    .map_or(0, |desc| desc.DedicatedVideoMemory)
            })?;
        let adapter: IDXGIAdapter3 = adapter.cast().ok()?;
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        adapter
            .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info)
            .ok()?;
        Some(info.Budget.saturating_sub(info.CurrentUsage))
    }
}

pub(crate) const BOUNDARY: &str = "nyx-voice-7d1f0c";

/// What goes before [`multipart`] for another language than the Turkish the server was started for.
fn language_part(language: Language) -> Vec<u8> {
    if language == Language::Turkish {
        return Vec::new();
    }
    format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\n{}\r\n",
        language.tag()
    )
    .into_bytes()
}

/// `text` without the sentences whisper invents from English subtitles.
fn without_credits(text: &str) -> String {
    let credit = |sentence: &str| {
        let lower = sentence.trim_start().to_lowercase().replace('’', "'");
        ENGLISH_HALLUCINATIONS.iter().any(|c| lower.starts_with(c))
    };
    text.split_inclusive(['.', '!', '?'])
        .filter(|sentence| !credit(sentence))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `hint` comes from [`crate::name_hint`], so it holds neither a line end nor the boundary.
fn multipart(pcm: &[i16], hint: &str) -> Vec<u8> {
    let mut body = format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"command.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(&wav(pcm));
    let no_timestamps = if pcm.len() > LONG_AUDIO {
        "false"
    } else {
        "true"
    };
    for (name, value) in [
        ("response_format", "verbose_json"),
        ("temperature", "0.0"),
        ("no_timestamps", no_timestamps),
        ("prompt", hint),
    ] {
        if value.is_empty() {
            continue;
        }
        body.extend_from_slice(
            format!(
                "\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    body
}

/// 16 kHz mono 16-bit PCM in a RIFF container.
pub fn wav(pcm: &[i16]) -> Vec<u8> {
    let data = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&[
        16, 0, 0, 0, 1, 0, 1, 0, 0x80, 0x3E, 0, 0, 0, 0x7D, 0, 0, 2, 0, 16, 0,
    ]);
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for sample in pcm {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// One HTTP/1.1 request to 127.0.0.1 with a multipart body; an empty body is sent as GET.
fn post(port: u16, path: &str, body: &[u8], timeout: Duration) -> Result<String, Failure> {
    let multipart = format!("multipart/form-data; boundary={BOUNDARY}");
    post_as(port, path, &multipart, None, body, timeout)
}

/// One HTTP/1.1 request to 127.0.0.1 with a body of `content_type` and, given a key, a bearer
/// token; an empty body is sent as GET. It is over within `timeout`, whatever the server does.
pub(crate) fn post_as(
    port: u16,
    path: &str,
    content_type: &str,
    bearer: Option<&str>,
    body: &[u8],
    timeout: Duration,
) -> Result<String, Failure> {
    let deadline = Instant::now() + timeout;
    // A socket timeout is per call; each gets only what is left.
    let left = || match deadline.saturating_duration_since(Instant::now()) {
        Duration::ZERO => Err(Failure::Timeout),
        left => Ok(Some(left)),
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, timeout)?;
    let auth = bearer.map_or_else(String::new, |key| {
        format!("Authorization: Bearer {key}\r\n")
    });
    let head = if body.is_empty() {
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Connection: close\r\n\r\n")
    } else {
        format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Connection: close\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
    };
    for part in [head.as_bytes(), body] {
        stream.set_write_timeout(left()?)?;
        stream.write_all(part)?;
    }
    let mut response = Vec::new();
    let mut chunk = [0; 16 * 1024];
    loop {
        stream.set_read_timeout(left()?)?;
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        response.extend_from_slice(&chunk[..read]);
        if response.len() as u64 > MAX_RESPONSE {
            return Err(fail("yanıt çok büyük").into());
        }
    }
    Ok(reply(&response)?)
}

/// The body of a whole `200` reply. Header names are matched without case and values trimmed;
/// a chunked body is refused, and a `Content-Length` cuts the body or, if longer, fails.
fn reply(response: &[u8]) -> Result<String, VoiceError> {
    let split = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| fail("bozuk yanıt"))?;
    let head = String::from_utf8_lossy(&response[..split]);
    let mut body = &response[split + 4..];
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_default();
    if status != "200" {
        return Err(fail(format!("HTTP {status}")));
    }
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let (name, value) = (name.trim(), value.trim());
        if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            return Err(fail("parçalı yanıt desteklenmiyor"));
        }
        if name.eq_ignore_ascii_case("content-length") {
            let length = value
                .parse::<usize>()
                .ok()
                .filter(|_| value.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| fail("bozuk uzunluk"))?;
            body = body.get(..length).ok_or_else(|| fail("yanıt eksik"))?;
        }
    }
    String::from_utf8(body.to_vec()).map_err(|_| fail("yanıt UTF-8 değil"))
}

/// `hint` is what the request carried.
fn parse(body: &str, hint: &str) -> Result<Transcript, VoiceError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|error| fail(format!("JSON: {error}")))?;
    if let Some(error) = value["error"].as_str() {
        return Err(fail(error.to_owned()));
    }
    let mut text = value["text"]
        .as_str()
        .ok_or_else(|| fail("yanıtta metin yok"))?
        .trim()
        .to_owned();
    let mut segments: Vec<_> = value["segments"].as_array().into_iter().flatten().collect();
    let credit = |text: &str| {
        let lower = text.replace('I', "ı").replace('İ', "i").to_lowercase();
        HALLUCINATIONS.iter().any(|credit| lower.contains(credit))
    };
    let silent = |segment: &serde_json::Value| {
        segment["no_speech_prob"]
            .as_f64()
            .is_some_and(|p| p > NO_SPEECH)
    };
    if segments.len() > 1 && segments.iter().all(|s| s["text"].is_string()) {
        // What is invented for the silence after long speech must not take the speech with it.
        let invented = |text: &str| credit(text) || names::echoed_to_its_end(hint, text);
        segments.retain(|s| !silent(s) && !s["text"].as_str().is_some_and(invented));
        let kept: Vec<_> = segments
            .iter()
            .filter_map(|s| s["text"].as_str())
            .map(str::trim)
            .collect();
        text = kept.join(" ");
    } else if segments.iter().any(|s| silent(s)) || credit(&text) {
        text.clear();
    }
    if names::echoed(hint, &text) {
        text.clear();
    }
    let probabilities: Vec<f64> = segments
        .iter()
        .filter_map(|segment| segment["avg_logprob"].as_f64())
        .map(f64::exp)
        .collect();
    let confidence = if probabilities.is_empty() {
        0.0
    } else {
        (probabilities.iter().sum::<f64>() / probabilities.len() as f64) as f32
    };
    Ok(Transcript { text, confidence })
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::io::BufRead;
    use std::io::BufReader;

    /// Answers one request per entry with that status line and body, then closes; [`HANG`] is
    /// never answered.
    fn fake(responses: Vec<(&'static str, &'static str)>) -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        thread::spawn(move || {
            let mut hung = Vec::new();
            for (status, body) in responses {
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
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap_or(0);
                    }
                }
                let mut request = vec![0; length];
                let _ = reader.read_exact(&mut request);
                let mut stream = reader.into_inner();
                if (status, body) == HANG {
                    hung.push(stream);
                    continue;
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
            // A connection closed now would be an answer.
            while !hung.is_empty() {
                thread::park();
            }
        });
        port
    }

    fn cmd(script: &str) -> Child {
        let shell = std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
            .join(r"System32\cmd.exe");
        Command::new(shell)
            .args(["/c", script])
            .stdout(Stdio::null())
            .spawn()
            .expect("cmd")
    }

    fn running(port: u16, child: Child) -> Running {
        let job = Job::new(RAM_LIMIT).expect("job");
        job.assign(&child).expect("assign");
        Running {
            child,
            _job: job,
            port,
            started: Instant::now(),
            ready: false,
        }
    }

    fn adopted(port: u16, child: Child) -> Server {
        let missing = PathBuf::from(r"C:\nowhere\whisper-server.exe");
        let mut server = Server::new(
            Paths {
                model: missing.clone(),
                server: missing,
            },
            true,
            NameHint::default(),
        );
        server.running = Some(running(port, child));
        server.health = Box::leak(Box::new(Health::new()));
        server.health.loaded.store(true, Ordering::Relaxed);
        // The fake server is this test's own listener.
        server.owns_port = |run| crate::llm::listens(run.port, std::process::id());
        server
    }

    const OK: (&str, &str) = ("200 OK", r#"{"status":"ok"}"#);
    const HANG: (&str, &str) = ("", "");

    #[test]
    fn replies_are_read_by_their_headers() {
        let ok = |r: &str| reply(r.as_bytes());
        assert_eq!(
            ok("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi").unwrap(),
            "hi"
        );
        assert_eq!(
            ok("HTTP/1.1 200 OK\r\ncontent-length:  2 \r\n\r\nhi there").unwrap(),
            "hi"
        );
        assert_eq!(ok("HTTP/1.1 200 OK\r\n\r\n{}").unwrap(), "{}");
        for bad in [
            "HTTP/1.1 200 OK\r\nTransfer-Encoding:  Chunked\r\n\r\n2\r\nhi\r\n0\r\n\r\n",
            "HTTP/1.1 200 OK\r\ntransfer-encoding: gzip, chunked\r\n\r\nx",
            "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhi",
            "HTTP/1.1 200 OK\r\nContent-Length: +2\r\n\r\nhi",
            "HTTP/1.1 500 Oops\r\n\r\n{}",
            "HTTP/1.1 200 OK",
        ] {
            assert!(ok(bad).is_err(), "{bad:?}");
        }
        assert!(reply(b"HTTP/1.1 200 OK\r\n\r\n\xff").is_err());
    }

    #[test]
    fn transcribes_once_ready_and_stays_warm() {
        let port = fake(vec![
            ("503 Service Unavailable", r#"{"status":"loading model"}"#),
            OK,
            (
                "200 OK",
                r#"{"text":" Sesi kıs.","segments":[{"avg_logprob":0.0}]}"#,
            ),
        ]);
        let mut server = adopted(port, cmd("ping -n 30 127.0.0.1"));
        let got = server.transcribe(&[0; 1600]).expect("transcript");
        assert_eq!(
            got,
            Some(Transcript {
                text: "Sesi kıs.".into(),
                confidence: 1.0
            })
        );
        assert!(server.running.as_ref().is_some_and(|run| run.ready));
        server.unload_after(Duration::from_secs(3600));
        assert!(server.running.is_some());
        server.unload_after(Duration::ZERO);
        assert!(server.running.is_none());
    }

    #[test]
    fn loading_server_leaves_the_command_to_vosk() {
        let port = fake(vec![
            (
                "503 Service Unavailable",
                r#"{"status":"loading model"}"#
            );
            60
        ]);
        let mut server = adopted(port, cmd("ping -n 30 127.0.0.1"));
        let started = Instant::now();
        assert_eq!(server.transcribe(&[0; 1600]).expect("no error"), None);
        // The command waits this briefly, not until the server is given up; how much longer the
        // PC takes to notice is its own affair.
        assert!(FINISH_WAIT < Duration::from_secs(3));
        assert!(started.elapsed() < READY_TIMEOUT / 2);
        assert!(server.running.as_ref().is_some_and(|run| !run.ready));
    }

    #[test]
    fn server_error_stops_the_server() {
        let port = fake(vec![
            OK,
            ("500 Internal Server Error", r#"{"error":"boom"}"#),
        ]);
        let mut server = adopted(port, cmd("ping -n 30 127.0.0.1"));
        assert!(
            matches!(server.transcribe(&[0; 1600]), Err(VoiceError::Whisper(message)) if message == "HTTP 500")
        );
        assert!(server.running.is_none());
    }

    #[test]
    fn dead_server_is_reported_not_awaited() {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.local_addr())
            .expect("port")
            .port();
        let mut server = adopted(port, cmd("exit 3"));
        // On a busy PC it may take longer to end than a command waits.
        let run = server.running.as_mut().expect("running");
        run.child.wait().expect("exit");
        let started = Instant::now();
        assert!(
            matches!(server.transcribe(&[0; 1600]), Err(VoiceError::Whisper(message)) if message.contains("kapandı"))
        );
        assert!(started.elapsed() < READY_TIMEOUT / 2);
        assert!(server.running.is_none());
        // A fresh start finds no server binary, unless too little VRAM is free to try at all.
        assert!(matches!(
            server.transcribe(&[0; 1600]),
            Err(VoiceError::ModelMissing(_)) | Ok(None)
        ));
        // One that ends while it is waited for.
        let mut run = running(1, cmd("ping -n 2 127.0.0.1 >nul & exit 3"));
        let long = Duration::from_secs(60);
        let started = Instant::now();
        assert!(
            matches!(wait_ready(&mut run, long, long), Err(VoiceError::Whisper(message)) if message.contains("kapandı"))
        );
        assert!(started.elapsed() < long / 2);
    }

    #[test]
    fn a_failure_is_known_until_whisper_answers_again() {
        let health = |server: &Server| {
            let read = |flag: &AtomicBool| flag.load(Ordering::Relaxed);
            (read(&server.health.loaded), read(&server.health.failed))
        };
        let port = fake(vec![
            OK,
            ("500 Internal Server Error", r#"{"error":"boom"}"#),
        ]);
        let mut server = adopted(port, cmd("ping -n 30 127.0.0.1"));
        assert_eq!(health(&server), (true, false));
        assert!(server.transcribe(&[0; 1600]).is_err());
        assert_eq!(health(&server), (false, true));
        let port = fake(vec![OK, ("200 OK", r#"{"text":" Sesi kıs."}"#)]);
        server.running = Some(running(port, cmd("ping -n 30 127.0.0.1")));
        assert!(server.transcribe(&[0; 1600]).expect("answer").is_some());
        assert_eq!(health(&server), (false, false));

        // Dies with nothing asked of it.
        let mut server = adopted(1, cmd("exit 3"));
        let run = server.running.as_mut().expect("running");
        run.child.wait().expect("exit");
        server.unload_after(Duration::from_secs(3600));
        assert_eq!(health(&server), (false, true));
        assert!(server.running.is_some(), "the next command reports it");
    }

    #[test]
    fn a_server_whose_port_is_not_its_own_is_stopped() {
        let port = fake(vec![OK; 4]);
        let mut server = adopted(port, cmd("ping -n 30 127.0.0.1"));
        // The real check: the ping child does not listen there, this test does.
        server.owns_port = |run| crate::llm::listens(run.port, run.child.id());
        assert!(
            matches!(server.transcribe(&[0; 1600]), Err(VoiceError::Whisper(message)) if message.contains("port"))
        );
        assert!(server.running.is_none(), "the run is gone");
        assert!(
            server.paused_until.is_some(),
            "and whisper rests before it tries again"
        );
    }

    #[test]
    fn longer_speech_is_waited_for_longer_up_to_a_bound() {
        let limit = |seconds: usize| request_timeout(seconds * 16_000);
        assert_eq!(limit(0), REQUEST_TIMEOUT);
        assert_eq!(limit(8), REQUEST_TIMEOUT, "Kübra's code");
        assert_eq!(limit(18), Duration::from_millis(7500));
        assert_eq!(request_timeout(MAX_AUDIO), MAX_REQUEST_TIMEOUT);
        assert_eq!(request_timeout(usize::MAX / 2), MAX_REQUEST_TIMEOUT);
    }

    #[test]
    fn one_timeout_rests_briefly_and_the_next_in_a_row_for_a_minute() {
        let hung = |answers: &[(&'static str, &'static str)]| {
            let port = fake([answers, &[HANG]].concat());
            // Loaded already, so that only the limit set here decides.
            Running {
                ready: true,
                ..running(port, cmd("ping -n 30 127.0.0.1"))
            }
        };
        let rest = |server: &Server| {
            let until = server.paused_until.expect("a rest");
            until.saturating_duration_since(Instant::now())
        };
        let timed_out = |server: &mut Server| {
            let started = Instant::now();
            assert!(
                matches!(server.transcribe(&[0; 1600]), Err(VoiceError::Whisper(message)) if message.contains("zamanında"))
            );
            assert!(started.elapsed() < REQUEST_TIMEOUT, "by the limit");
            assert!(server.running.is_none(), "the hung run is gone");
        };
        // While it rests a sentence costs no wait, the timed-out one asked again included.
        let resting = |server: &mut Server| {
            let started = Instant::now();
            assert_eq!(server.transcribe(&[0; 1600]).expect("no error"), None);
            assert!(started.elapsed() < PAUSE_AFTER_TIMEOUT);
        };
        let mut server = adopted(1, cmd("ping -n 30 127.0.0.1"));
        let short: fn(usize) -> Duration = |_| Duration::from_millis(300);
        server.limit = short;

        server.running = Some(hung(&[]));
        timed_out(&mut server);
        assert!(rest(&server) <= PAUSE_AFTER_TIMEOUT);
        resting(&mut server);

        // Resting is no answer, so the next timeout is the second in a row, and so is each after.
        for _ in 0..2 {
            server.running = Some(hung(&[]));
            timed_out(&mut server);
            assert!(rest(&server) > PAUSE_AFTER_FAILURE / 2);
            resting(&mut server);
        }

        // An answer in between makes the next timeout a first one again.
        server.running = Some(hung(&[("200 OK", r#"{"text":" Sesi kıs."}"#)]));
        server.limit = |_| Duration::from_secs(60);
        assert!(server.transcribe(&[0; 1600]).expect("answer").is_some());
        server.limit = short;
        timed_out(&mut server);
        assert!(rest(&server) <= PAUSE_AFTER_TIMEOUT);
    }

    #[test]
    fn a_refused_connection_rests_whisper_for_a_minute() {
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|listener| listener.local_addr())
            .expect("port")
            .port();
        let mut server = adopted(port, cmd("ping -n 30 127.0.0.1"));
        server.running.as_mut().expect("run").ready = true;
        assert!(server.transcribe(&[0; 1600]).is_err());
        assert!(server.running.is_none());
        let until = server.paused_until.expect("a rest");
        assert!(until > Instant::now() + PAUSE_AFTER_FAILURE / 2);
    }

    #[test]
    fn a_reply_that_trickles_ends_at_the_limit() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        // Long enough that a busy PC does not make up the difference looked for.
        let limit = Duration::from_secs(4);
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            thread::sleep(limit * 9 / 10);
            let _ = stream.write_all(b"H");
            thread::sleep(limit * 3);
        });
        let started = Instant::now();
        assert!(matches!(
            post(port, "/health", &[], limit),
            Err(Failure::Timeout)
        ));
        // A read begun just before the limit had the whole of it again.
        assert!(started.elapsed() < limit * 9 / 5);
    }

    #[test]
    fn gpu_off_stops_the_server_and_keeps_vosk() {
        let mut server = adopted(1, cmd("ping -n 30 127.0.0.1"));
        server.gpu = false;
        assert_eq!(server.transcribe(&[0; 1600]).expect("no error"), None);
        assert!(server.running.is_none());
    }

    #[test]
    fn wav_header_matches_pcm() {
        let bytes = wav(&[1, -2, 3]);
        assert_eq!(bytes.len(), 44 + 6);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 6);
        assert_eq!(i16::from_le_bytes([bytes[46], bytes[47]]), -2);
    }

    #[test]
    fn parses_text_confidence_and_errors() {
        let got = parse(
            r#"{"text":" Işıkları aç.\n","segments":[{"avg_logprob":-0.1},{"avg_logprob":-0.3}]}"#,
            "",
        )
        .expect("transcript");
        assert_eq!(got.text, "Işıkları aç.");
        assert!((got.confidence - ((-0.1f64).exp() + (-0.3f64).exp()) as f32 / 2.0).abs() < 1e-6);
        assert!(
            matches!(parse(r#"{"error":"no audio"}"#, ""), Err(VoiceError::Whisper(message)) if message == "no audio")
        );
        assert!(parse("<html>", "").is_err());
        assert!(parse(r#"{"segments":[]}"#, "").is_err());
        assert_eq!(parse(r#"{"text":""}"#, "").expect("empty").confidence, 0.0);
        assert_eq!(
            parse(r#"{"text":" Altyazı M.K."}"#, "")
                .expect("credit")
                .text,
            ""
        );
        let silent = r#"{"text":"Sesi kıs","segments":[{"avg_logprob":0.0,"no_speech_prob":0.9}]}"#;
        assert_eq!(parse(silent, "").expect("silence").text, "");
    }

    #[test]
    fn a_credit_after_long_speech_takes_only_itself() {
        let long = r#"{"text":" Sesi kıs.\n Müziği aç.\n Hı.\n Altyazı M.K.","segments":[
            {"text":" Sesi kıs.","avg_logprob":0.0,"no_speech_prob":0.0},
            {"text":" Müziği aç.","avg_logprob":0.0,"no_speech_prob":0.0},
            {"text":" Hı.","avg_logprob":-2.0,"no_speech_prob":0.9},
            {"text":" Altyazı M.K.","avg_logprob":-2.0,"no_speech_prob":0.0}]}"#;
        let got = parse(long, "").expect("transcript");
        assert_eq!(got.text, "Sesi kıs. Müziği aç.");
        assert!((got.confidence - 1.0).abs() < 1e-6);
    }

    #[test]
    fn english_is_asked_for_with_each_request_and_turkish_as_before() {
        assert!(language_part(Language::Turkish).is_empty());
        let mut form = language_part(Language::English);
        form.extend_from_slice(&multipart(&[0; 4], ""));
        let form = String::from_utf8_lossy(&form).into_owned();
        let parts: Vec<&str> = form.split(&format!("--{BOUNDARY}\r\n")).collect();
        assert_eq!(parts[0], "");
        assert_eq!(
            parts[1],
            "Content-Disposition: form-data; name=\"language\"\r\n\r\nen\r\n"
        );
        assert!(parts[2].starts_with("Content-Disposition: form-data; name=\"file\""));
    }

    #[test]
    fn english_credits_take_only_themselves() {
        for (heard, left) in [
            ("Turn it down. Thanks for watching!", "Turn it down."),
            ("Thank you for watching.", ""),
            ("Don’t forget to subscribe!", ""),
            ("Thank you.", "Thank you."),
            ("Set it to 3.5 percent.", "Set it to 3.5 percent."),
            (
                "Search for thanks for watching",
                "Search for thanks for watching",
            ),
        ] {
            assert_eq!(without_credits(heard), left);
        }
    }

    #[test]
    fn only_long_speech_asks_for_timestamps() {
        let asks = |samples: usize| {
            let body = multipart(&vec![0; samples], "");
            String::from_utf8_lossy(&body[body.len() - 80..]).contains("\r\n\r\nfalse\r\n")
        };
        assert!(!asks(LONG_AUDIO));
        assert!(asks(LONG_AUDIO + 1));
    }

    #[test]
    fn a_hint_is_its_own_field_and_none_sends_no_field() {
        let without = multipart(&[0; 4], "");
        assert!(!String::from_utf8_lossy(&without).contains("prompt"));
        let hint = "Discord'u, Projects klasörünü. Işıkları kıs.";
        let with = String::from_utf8_lossy(&multipart(&[0; 4], hint)).into_owned();
        let field = format!(
            "\r\n--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"prompt\"\r\n\r\n{hint}\r\n--{BOUNDARY}--\r\n"
        );
        assert!(with.ends_with(&field));
        assert_eq!(
            with.replace(&field, &format!("\r\n--{BOUNDARY}--\r\n")),
            String::from_utf8_lossy(&without)
        );
    }

    #[test]
    fn noise_that_only_reads_the_hint_back_is_dropped() {
        let hint = "Discord'u, Steam'i, Epic Games'i. Işıkları kıs.";
        let text = |body: &str| parse(body, hint).expect("transcript").text;
        assert_eq!(text(&format!(r#"{{"text":" {hint}"}}"#)), "");
        assert_eq!(text(r#"{"text":" Işıkları kıs."}"#), "Işıkları kıs.");
        assert_eq!(text(r#"{"text":" İzlediğiniz için teşekkür ederim."}"#), "");
        let after = r#"{"text":"","segments":[
            {"text":" Işıkları kıs."},
            {"text":" Discord'u, Steam'i, Epic Games'i. Işıkları kıs."}]}"#;
        assert_eq!(text(after), "Işıkları kıs.");
        let cut = r#"{"text":"","segments":[
            {"text":" Discord'u,"},{"text":" Steam'i,"},{"text":" Epic Games'i."}]}"#;
        assert_eq!(text(cut), "");
        let listed = r#"{"text":"","segments":[
            {"text":" Discord'u, Steam'i, Epic Games'i"},{"text":" kapat."}]}"#;
        assert_eq!(text(listed), "Discord'u, Steam'i, Epic Games'i kapat.");
    }

    #[test]
    fn each_request_reads_the_hint_anew() {
        let echo = r#"{"text":" Discord'u. Işıkları kıs."}"#;
        let port = fake(vec![OK, ("200 OK", echo), ("200 OK", echo)]);
        let mut server = adopted(port, cmd("ping -n 30 127.0.0.1"));
        let hub = server.hint.clone();
        hub.set(&crate::Names {
            apps: vec!["Discord".into()],
            ..Default::default()
        });
        assert_eq!(server.transcribe(&[0; 1600]).expect("dropped"), None);
        hub.clear();
        assert!(server.transcribe(&[0; 1600]).expect("kept").is_some());
    }
}
