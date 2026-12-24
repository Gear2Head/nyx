//! The vision model behind a `llama-server` child on 127.0.0.1: in a kill-on-close job, with a
//! random API key in its environment and its port checked to belong to it.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use nyx_voice::job::{self, Job};
use nyx_voice::model::Artifact;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::action::Coords;

/// A first load that compiles CUDA kernels takes long once; later loads take seconds.
const READY_TIMEOUT: Duration = Duration::from_secs(180);
/// Kills a runaway server before it starves the machine; the weights go to VRAM, not RAM.
const RAM_LIMIT: usize = 8 << 30;
/// VRAM the context and the image encoder need on top of the files.
const VRAM_MARGIN: u64 = 1 << 30;
/// The server listens on this machine, so a connection takes no time or fails.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Tokens for the prompt, the picture and the answer. The room in VRAM_MARGIN is for this many: at
/// about 150 KB of cache a token, twice as many would take all of it.
pub const CONTEXT: usize = 4096;
/// The error of a request that takes more than [`CONTEXT`].
pub const TOO_LONG: &str = "istek modelin bağlamına sığmıyor";
const MAX_RESPONSE: usize = 1 << 20;
const MAX_BODY: usize = 4 << 20;

#[derive(Debug, Clone, Copy)]
pub struct Model {
    pub name: &'static str,
    pub file: &'static str,
    pub mmproj: &'static str,
    /// Files outside `nyxfall\`, such as the voice model's Qwen, are not downloaded here.
    pub downloads: Option<(Artifact, Artifact)>,
    pub coords: Coords,
}

// Quantised by mradermacher; the model makers publish no GGUF. Pinned to a commit.
macro_rules! holo {
    ($file:literal) => {
        concat!(
            "https://huggingface.co/mradermacher/Holo2-4B-GGUF/resolve/26722cf67095413610e95d086f0bfe9fa216c6c7/",
            $file
        )
    };
}
macro_rules! tars {
    ($file:literal) => {
        concat!(
            "https://huggingface.co/mradermacher/UI-TARS-1.5-7B-GGUF/resolve/ae7049069016c5829821d9af687f144aef72068a/",
            $file
        )
    };
}

pub const MODELS: [Model; 3] = [
    Model {
        name: "holo2",
        file: r"nyxfall\Holo2-4B.Q4_K_M.gguf",
        mmproj: r"nyxfall\Holo2-4B.mmproj-Q8_0.gguf",
        downloads: Some((
            Artifact {
                url: holo!("Holo2-4B.Q4_K_M.gguf"),
                size: 2_716_070_336,
                sha256: "7081e269fb8b93952d4a913989698ab54d176fb658251b3a4b21d587d83c4ca6",
                archive: false,
                root: None,
            },
            Artifact {
                url: holo!("Holo2-4B.mmproj-Q8_0.gguf"),
                size: 453_974_688,
                sha256: "ddcadf125c400c605b56a97038c89dd3de9ef70df59af8c3cee88ea732086933",
                archive: false,
                root: None,
            },
        )),
        coords: Coords::Thousandths,
    },
    Model {
        name: "uitars",
        file: r"nyxfall\UI-TARS-1.5-7B.Q4_K_M.gguf",
        mmproj: r"nyxfall\UI-TARS-1.5-7B.mmproj-Q8_0.gguf",
        downloads: Some((
            Artifact {
                url: tars!("UI-TARS-1.5-7B.Q4_K_M.gguf"),
                size: 4_683_073_856,
                sha256: "3233f143243135ef458a3e18894c4d6883d384abcef23367a538a3a78003009b",
                archive: false,
                root: None,
            },
            Artifact {
                url: tars!("UI-TARS-1.5-7B.mmproj-Q8_0.gguf"),
                size: 856_130_240,
                sha256: "31492401b0da4d2fc68e353c66bdcf3837818c68abb5265207ec1923abf738d3",
                archive: false,
                root: None,
            },
        )),
        coords: Coords::Pixels,
    },
    Model {
        name: "qwen",
        file: "Qwen2.5-VL-7B-Instruct-Q4_K_M.gguf",
        mmproj: "mmproj-Qwen2.5-VL-7B-Instruct-Q8_0.gguf",
        downloads: None,
        coords: Coords::Pixels,
    },
];

/// The default model: 10/10 in `--bench` against Holo2-4B's 8/10, at about 8 s per step and
/// 6 GB of VRAM (Holo2: 2.5 s, 4 GB; `--model holo2`).
pub const DEFAULT: &str = "uitars";

pub fn model(name: &str) -> Result<Model, String> {
    MODELS
        .iter()
        .find(|m| m.name == name)
        .copied()
        .ok_or_else(|| {
            let names: Vec<_> = MODELS.iter().map(|m| m.name).collect();
            format!("bilinmeyen model {name}; seçenekler: {}", names.join(", "))
        })
}

pub fn models_dir() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA yok")?;
    Ok(PathBuf::from(base).join(r"GearTech\Nyx\models"))
}

impl Model {
    pub fn paths(&self, models: &Path) -> (PathBuf, PathBuf) {
        (models.join(self.file), models.join(self.mmproj))
    }

    /// Downloads and verifies the model and its projector unless they are there.
    pub fn ensure(&self, models: &Path) -> Result<(), String> {
        let (file, mmproj) = self.paths(models);
        let Some((a, b)) = self.downloads else {
            return if file.is_file() && mmproj.is_file() {
                Ok(())
            } else {
                Err(format!(
                    "{} yok; Nyx'in model indirmesi getirir",
                    file.display()
                ))
            };
        };
        for (artifact, path) in [(a, file), (b, mmproj)] {
            nyx_voice::model::ensure(&artifact, &path, &path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

/// A started server and the model asked for, which a fallback may have replaced.
pub struct Loaded {
    pub server: Server,
    pub asked: &'static str,
    /// Said to the user once.
    pub note: Option<String>,
}

/// Starts `model`, or Holo2-4B with a note when `model` does not fit in the free VRAM.
pub fn start_fitting(model: Model, models: &Path) -> Result<Loaded, String> {
    let fallback = MODELS[0];
    let (server, note) = match Server::start(model, models, false) {
        Ok(server) => (server, None),
        Err(why) if why.starts_with("VRAM") && model.name != fallback.name => {
            let server = Server::start(fallback, models, false)
                .map_err(|e| format!("{why}; {} de olmadı: {e}", fallback.name))?;
            let note = format!(
                "{} sığmadı ({why}); daha küçük {} kullanılıyor.",
                model.name, fallback.name
            );
            (server, Some(note))
        }
        Err(why) => return Err(why),
    };
    Ok(Loaded {
        server,
        asked: model.name,
        note,
    })
}

pub struct Server {
    pub model: Model,
    child: Child,
    _job: Job,
    port: u16,
    key: String,
    started: Instant,
    ready: bool,
}

impl Server {
    /// Starts the server on the GPU once enough VRAM is free; it loads in the background.
    /// `partial` (the benchmark only) skips that check and lets llama.cpp keep the layers that
    /// do not fit on the CPU.
    pub fn start(model: Model, models: &Path, partial: bool) -> Result<Self, String> {
        let server = models.join(r"llama.cpp-b13517-cuda\llama-server.exe");
        let (file, mmproj) = model.paths(models);
        let mut needed = VRAM_MARGIN;
        for path in [&server, &file, &mmproj] {
            let meta = std::fs::metadata(path).map_err(|_| {
                format!(
                    "{} yok; önce nyxfall --download {}",
                    path.display(),
                    model.name
                )
            })?;
            if path != &server {
                needed += meta.len();
            }
        }
        if !partial
            && let Some(free) = nyx_voice::free_vram()
            && free < needed
        {
            return Err(format!(
                "VRAM yetersiz: {} MB boş, {} MB gerekli",
                free >> 20,
                needed >> 20
            ));
        }
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|l| l.local_addr())
            .map_err(|e| format!("boş port yok: {e}"))?
            .port();
        let key = key()?;
        // The CUDA runtime comes with whisper's build, as for the voice model.
        let cuda = models.join(r"whisper.cpp-b5907-cuda\Release");
        let mut path = cuda.into_os_string();
        path.push(";");
        path.push(std::env::var_os("PATH").unwrap_or_default());
        let mut command = Command::new(&server);
        command
            .arg("--model")
            .arg(&file)
            .arg("--mmproj")
            .arg(&mmproj)
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args([
                "--ctx-size",
                &CONTEXT.to_string(),
                "--parallel",
                "1",
                "--n-gpu-layers",
                if partial { "auto" } else { "all" },
            ])
            .args([
                "--no-ui",
                "--cache-ram",
                "0",
                "--log-disable",
                "--load-mode",
                "none",
            ])
            // In its environment rather than on the command line, which every process can list.
            .env("LLAMA_API_KEY", &key)
            .env("PATH", path)
            .current_dir(server.parent().unwrap_or(models))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (child, job) = job::spawn(&mut command, CREATE_NO_WINDOW, RAM_LIMIT)
            .map_err(|e| format!("llama-server: {e}"))?;
        Ok(Self {
            model,
            child,
            _job: job,
            port,
            key,
            started: Instant::now(),
            ready: false,
        })
    }

    /// Waits until the model is in VRAM and the port is the server's own, or `stopped` says so.
    pub fn wait_ready(&mut self, stopped: &dyn Fn() -> bool) -> Result<(), String> {
        while !self.ready {
            if stopped() {
                return Err("kullanıcı durdurdu".into());
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                return Err(format!("llama-server kapandı: {status}"));
            }
            // The exact reply, so another program that grabbed the port is not trusted.
            let wait = Duration::from_millis(500);
            if connect(self.port, wait)
                .and_then(|stream| request(&stream, "/health", None, b"", wait))
                .is_ok_and(|body| body.trim() == r#"{"status":"ok"}"#)
            {
                // Its port was free when picked but not held; a program that took it meanwhile
                // would read the screenshots.
                if !listens(self.port, self.child.id()) {
                    return Err("port başka bir programda".into());
                }
                self.ready = true;
            } else if self.started.elapsed() > READY_TIMEOUT {
                return Err("model zamanında yüklenmedi".into());
            } else {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        Ok(())
    }

    /// A handle for asking from another thread while this one watches for the user's stop.
    /// Fails once the server has exited or its port is no longer its own.
    pub fn endpoint(&mut self) -> Result<Endpoint, String> {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return Err("llama-server kapandı".into());
        }
        let endpoint = Endpoint {
            port: self.port,
            key: self.key.clone(),
            pid: self.child.id(),
        };
        endpoint.owned()?;
        Ok(endpoint)
    }
}

/// Where a running server answers.
pub struct Endpoint {
    port: u16,
    key: String,
    pid: u32,
}

impl Endpoint {
    fn owned(&self) -> Result<(), String> {
        if listens(self.port, self.pid) {
            Ok(())
        } else {
            Err("port artık llama-server'ın değil".into())
        }
    }

    /// A connection for one [`Endpoint::chat`]. Shutting it down from another thread ends that
    /// request, and the server then stops working on it instead of keeping its only slot busy.
    /// Share it, do not clone it: Windows may take a cloned handle for not connected yet.
    pub fn connect(&self) -> Result<TcpStream, String> {
        connect(self.port, CONNECT_TIMEOUT)
    }

    /// The model's reply text to an OpenAI-style chat `body` sent over `stream`. The port is
    /// checked to still be the server's right before the key and the screenshot are sent.
    pub fn chat(
        &self,
        stream: &TcpStream,
        body: &[u8],
        timeout: Duration,
    ) -> Result<String, String> {
        if body.len() > MAX_BODY {
            return Err("istek çok büyük".into());
        }
        self.owned()?;
        chat_over(stream, &self.key, body, timeout)
    }
}

fn chat_over(
    stream: &TcpStream,
    key: &str,
    body: &[u8],
    timeout: Duration,
) -> Result<String, String> {
    let reply = request(stream, "/v1/chat/completions", Some(key), body, timeout)?;
    let value: serde_json::Value =
        serde_json::from_str(&reply).map_err(|e| format!("JSON: {e}"))?;
    value["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "yanıtta metin yok".into())
}

impl Drop for Server {
    fn drop(&mut self) {
        // Already exited is the only failure, and the job kills it anyway.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn key() -> Result<String, String> {
    use windows::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut bytes = [0u8; 16];
    // SAFETY: fills the buffer it is given.
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(|e| format!("anahtar: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether process `pid` listens on 127.0.0.1:`port`.
fn listens(port: u16, pid: u32) -> bool {
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
        TCP_TABLE_OWNER_PID_LISTENER,
    };
    use windows::Win32::Networking::WinSock::AF_INET;
    let mut size = 0u32;
    let mut table: Vec<u64> = Vec::new();
    // The table can grow between the size query and the read; a few tries are plenty.
    for _ in 0..4 {
        table.resize((size as usize).div_ceil(8), 0);
        // SAFETY: `table` holds `size` bytes, aligned for the rows.
        let code = unsafe {
            GetExtendedTcpTable(
                Some(table.as_mut_ptr().cast()),
                &mut size,
                false,
                AF_INET.0.into(),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        if code != 0 {
            continue;
        }
        // SAFETY: on success the buffer starts with the count and then that many rows.
        let rows = unsafe {
            let header = &*table.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
            std::slice::from_raw_parts::<MIB_TCPROW_OWNER_PID>(
                header.table.as_ptr(),
                header.dwNumEntries as usize,
            )
        };
        return rows
            .iter()
            .any(|row| u16::from_be(row.dwLocalPort as u16) == port && row.dwOwningPid == pid);
    }
    false
}

fn connect(port: u16, timeout: Duration) -> Result<TcpStream, String> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&address, timeout).map_err(|e| e.to_string())
}

/// One HTTP/1.1 request to 127.0.0.1: GET for an empty body, else a JSON POST.
fn request(
    mut stream: &TcpStream,
    path: &str,
    bearer: Option<&str>,
    body: &[u8],
    timeout: Duration,
) -> Result<String, String> {
    let io = |e: std::io::Error| e.to_string();
    stream.set_read_timeout(Some(timeout)).map_err(io)?;
    stream.set_write_timeout(Some(timeout)).map_err(io)?;
    let auth = bearer.map_or_else(String::new, |k| format!("Authorization: Bearer {k}\r\n"));
    let head = if body.is_empty() {
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Connection: close\r\n\r\n")
    } else {
        format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Connection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
    };
    stream.write_all(head.as_bytes()).map_err(io)?;
    stream.write_all(body).map_err(io)?;
    // The socket timeout is per read; this deadline bounds the whole reply.
    let deadline = Instant::now() + timeout;
    let mut response = Vec::new();
    let mut chunk = [0; 16 * 1024];
    loop {
        let read = stream.read(&mut chunk).map_err(io)?;
        if read == 0 {
            break;
        }
        response.extend_from_slice(&chunk[..read]);
        if response.len() > MAX_RESPONSE {
            return Err("yanıt çok büyük".into());
        }
        if Instant::now() > deadline {
            return Err("yanıt zamanında bitmedi".into());
        }
    }
    reply(&response)
}

/// The body of a whole `200` reply; a chunked body is refused, a `Content-Length` cuts it.
fn reply(response: &[u8]) -> Result<String, String> {
    let split = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("bozuk yanıt")?;
    let head = String::from_utf8_lossy(&response[..split]);
    let mut body = &response[split + 4..];
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_default();
    // As llama-server names it in the error's body.
    if status == "400" && String::from_utf8_lossy(body).contains("exceed_context_size_error") {
        return Err(TOO_LONG.into());
    }
    if status != "200" {
        return Err(format!("HTTP {status}"));
    }
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let (name, value) = (name.trim(), value.trim());
        if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            return Err("parçalı yanıt desteklenmiyor".into());
        }
        if name.eq_ignore_ascii_case("content-length") {
            let length = value
                .parse::<usize>()
                .ok()
                .filter(|_| value.bytes().all(|b| b.is_ascii_digit()))
                .ok_or("bozuk uzunluk")?;
            body = body.get(..length).ok_or("yanıt eksik")?;
        }
    }
    String::from_utf8(body.to_vec()).map_err(|_| "yanıt UTF-8 değil".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_read_strictly() {
        assert_eq!(
            reply(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nokEXTRA").unwrap(),
            "ok"
        );
        for bad in [
            &b"HTTP/1.1 401 Unauthorized\r\n\r\n"[..],
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nok",
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nok",
            b"HTTP/1.1 200 OK\r\nContent-Length: +2\r\n\r\nok",
            b"garbage",
        ] {
            assert!(reply(bad).is_err());
        }
        let refused = |kind| {
            let body = format!(r#"{{"error":{{"code":400,"type":"{kind}"}}}}"#);
            reply(format!("HTTP/1.1 400 Bad Request\r\n\r\n{body}").as_bytes()).unwrap_err()
        };
        assert_eq!(refused("exceed_context_size_error"), TOO_LONG);
        assert_eq!(refused("invalid_request_error"), "HTTP 400");
    }

    #[test]
    fn a_server_sees_at_once_that_its_request_was_shut_down() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stream = std::sync::Arc::new(connect(port, CONNECT_TIMEOUT).unwrap());
        let shared = stream.clone();
        let (mut server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let asked = Instant::now();
        let asking = std::thread::spawn(move || {
            chat_over(&shared, "k", b"{}", Duration::from_secs(60)).unwrap_err()
        });
        // The whole request is in before it is ended, as when the server works on the answer.
        let mut got = Vec::new();
        while !got.ends_with(b"\r\n\r\n{}") {
            let mut chunk = [0; 1024];
            let read = server.read(&mut chunk).unwrap();
            assert_ne!(read, 0);
            got.extend_from_slice(&chunk[..read]);
        }
        stream.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(server.read(&mut [0; 16]).unwrap(), 0, "the server is told");
        // It then drops the connection, which ends the asking thread too.
        drop(server);
        asking.join().unwrap();
        assert!(asked.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn the_port_owner_and_keys_are_checked() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(listens(port, std::process::id()));
        assert!(!listens(port, std::process::id() + 4));
        let (a, b) = (key().unwrap(), key().unwrap());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }

    #[test]
    fn models_are_known_by_name() {
        assert_eq!(model(DEFAULT).unwrap().name, DEFAULT);
        assert!(model("gpt").is_err());
        for m in MODELS {
            if let Some((a, b)) = m.downloads {
                let name = |p: &str| p.rsplit(['\\', '/']).next().unwrap().to_owned();
                assert_eq!(name(m.file), name(a.url), "{}", m.name);
                assert_eq!(name(m.mmproj), name(b.url), "{}", m.name);
            }
        }
    }
}
