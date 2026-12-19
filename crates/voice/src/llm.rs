//! A small local language model behind a `llama-server` child on 127.0.0.1, for sentences the
//! command rules do not know. It loads on the first such sentence and the caller unloads it once
//! idle, so it costs no memory while unused. Its answer is untrusted text for the caller to check.

use std::net::{Ipv4Addr, TcpListener};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::VoiceError;
use crate::job;
use crate::model::Artifact;
use crate::whisper::{self, Running};

/// Qwen2.5 1.5B Instruct, 4-bit: about 1.1 GB, a warm answer in about 0.1 s on the GPU.
pub const MODEL: Artifact = Artifact {
    url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf",
    size: 1_117_320_736,
    sha256: "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e",
    archive: false,
    root: None,
};
/// The CUDA 12.4 build; its CPU backends run the model when the GPU is busy or missing.
pub const SERVER: Artifact = Artifact {
    url: "https://github.com/ggml-org/llama.cpp/releases/download/b13517/llama-b13517-bin-win-cuda-12.4-x64.zip",
    size: 407_802_364,
    sha256: "9f867ed14722186920fd93114cf781672926eef43184b1cf4074d5681a9c27cd",
    archive: true,
    root: None,
};

/// A load that needs the CUDA kernels compiled for a new GPU takes about 40 s once; later loads
/// take under 2 s.
const READY_TIMEOUT: Duration = Duration::from_secs(90);
/// The model and a 2048-token context need about 1.3 GB of VRAM.
const VRAM_NEEDED: u64 = 1_600 << 20;
const PAUSE_AFTER_FAILURE: Duration = Duration::from_secs(60);
/// The longest request body sent.
const MAX_BODY: usize = 64 << 10;
/// Kills a runaway server long before it can starve the machine.
const RAM_LIMIT: usize = 3 << 30;

#[derive(Debug, Clone)]
pub struct Paths {
    pub model: PathBuf,
    pub server: PathBuf,
    /// The CUDA runtime DLLs whisper's build brings; without them the server runs on the CPU.
    pub cuda: PathBuf,
}

impl Paths {
    /// The default paths under `%LOCALAPPDATA%\GearTech\Nyx\models`.
    pub fn new() -> Result<Self, VoiceError> {
        Ok(Self::under(
            &crate::local_app_data()?.join(r"GearTech\Nyx\models"),
        ))
    }

    pub fn under(models: &Path) -> Self {
        let whisper = whisper::Paths::under(models).server;
        Self {
            model: models.join("qwen2.5-1.5b-instruct-q4_k_m.gguf"),
            server: models.join(r"llama.cpp-b13517-cuda\llama-server.exe"),
            cuda: whisper.parent().map(Path::to_owned).unwrap_or_default(),
        }
    }

    pub fn present(&self) -> bool {
        self.model.is_file() && self.server.is_file()
    }

    /// Downloads and verifies the model and the server build unless they are there (about 1.5 GB).
    pub fn ensure(&self) -> Result<(), VoiceError> {
        crate::model::ensure(&MODEL, &self.model, &self.model)?;
        let dest = self.server.parent().ok_or_else(|| {
            VoiceError::Download(format!("üst klasör yok: {}", self.server.display()))
        })?;
        crate::model::ensure(&SERVER, dest, &self.server)
    }
}

pub struct Llm {
    paths: Paths,
    /// The server, whether it runs on the GPU and the key it wants with every request.
    running: Option<(Running, bool, String)>,
    last_used: Instant,
    paused_until: Option<Instant>,
}

impl Llm {
    pub fn new(paths: Paths) -> Self {
        Self {
            paths,
            running: None,
            last_used: Instant::now(),
            paused_until: None,
        }
    }

    pub fn loaded(&self) -> bool {
        self.running.is_some()
    }

    /// How long ago the server last answered or started.
    pub fn idle(&self) -> Duration {
        self.last_used.elapsed()
    }

    pub fn stop(&mut self) {
        if let Some((mut run, ..)) = self.running.take() {
            // Already exited is the only failure, and the job kills it on drop anyway.
            let _ = run.child.kill();
            let _ = run.child.wait();
        }
    }

    /// Posts `body` to `/v1/chat/completions` and returns the reply's message text, waiting at
    /// most `timeout` for the server to load and as long for the answer, twice that on the CPU.
    /// `None` while the server still loads or rests after a failure; it keeps loading for the
    /// next sentence. `gpu` asks for the GPU, which is still skipped when short of free VRAM; a
    /// change restarts the server.
    pub fn chat(
        &mut self,
        body: &str,
        gpu: bool,
        timeout: Duration,
    ) -> Result<Option<String>, VoiceError> {
        if body.len() > MAX_BODY {
            return Err(VoiceError::Llm("istek çok büyük".into()));
        }
        let result = self.try_chat(body, gpu, timeout);
        self.last_used = Instant::now();
        if result.is_err() {
            self.stop();
            self.paused_until = Some(Instant::now() + PAUSE_AFTER_FAILURE);
        }
        result.map_err(|error| match error {
            VoiceError::Whisper(message) => VoiceError::Llm(message),
            other => other,
        })
    }

    fn try_chat(
        &mut self,
        body: &str,
        gpu: bool,
        timeout: Duration,
    ) -> Result<Option<String>, VoiceError> {
        if self
            .paused_until
            .is_some_and(|until| Instant::now() < until)
        {
            return Ok(None);
        }
        let gpu = gpu
            && self.paths.cuda.join("cudart64_12.dll").is_file()
            && whisper::free_vram().is_none_or(|free| free >= VRAM_NEEDED);
        if self
            .running
            .as_ref()
            .is_some_and(|(_, on_gpu, _)| *on_gpu != gpu)
        {
            self.stop();
        }
        if self.running.is_none() {
            let key = key()?;
            self.running = Some((spawn(&self.paths, gpu, &key)?, gpu, key));
        }
        let Some((run, _, key)) = self.running.as_mut() else {
            return Ok(None);
        };
        if !run.ready {
            if !whisper::wait_ready(run, timeout, READY_TIMEOUT)? {
                return Ok(None);
            }
            // Its port was free when picked but not held; a program that took it meanwhile
            // would read the sentences and answer for the model.
            if !listens(run.port, run.child.id()) {
                return Err(VoiceError::Llm("port başka bir programda".into()));
            }
        }
        // The answer gets its own budget: the CPU reads a cold prompt of about 1000 tokens in up
        // to 4 s (measured), which a shared one would cut off.
        let answer = if gpu { timeout } else { timeout * 2 };
        let reply = whisper::post_as(
            run.port,
            "/v1/chat/completions",
            "application/json",
            Some(key),
            body.as_bytes(),
            answer,
        )?;
        message(&reply).map(Some)
    }
}

impl Drop for Llm {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The first choice's message text of a chat completion.
fn message(reply: &str) -> Result<String, VoiceError> {
    let value: serde_json::Value =
        serde_json::from_str(reply).map_err(|error| VoiceError::Llm(format!("JSON: {error}")))?;
    value["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| VoiceError::Llm("yanıtta metin yok".into()))
}

/// A fresh random API key, so only Nyx can use the server.
fn key() -> Result<String, VoiceError> {
    use windows::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut bytes = [0u8; 16];
    // SAFETY: fills the buffer it is given.
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .map_err(|error| VoiceError::Llm(format!("anahtar: {error}")))?;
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

fn spawn(paths: &Paths, gpu: bool, key: &str) -> Result<Running, VoiceError> {
    for path in [&paths.server, &paths.model] {
        if !path.is_file() {
            return Err(VoiceError::ModelMissing(path.to_owned()));
        }
    }
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .map_err(|error| VoiceError::Llm(format!("boş port yok: {error}")))?
        .port();
    let mut command = Command::new(&paths.server);
    command
        .arg("--model")
        .arg(&paths.model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        // One short sentence at a time; no web page and no prompt cache kept in RAM.
        .args(["--ctx-size", "2048", "--parallel", "1", "--threads", "6"])
        .args(["--no-ui", "--cache-ram", "0", "--log-disable"])
        // In its environment rather than on the command line, which every process can list.
        .env("LLAMA_API_KEY", key)
        // Its own folder holds the ggml DLLs; nothing is loaded from Nyx's directory.
        .current_dir(paths.server.parent().unwrap_or(&paths.server))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0);
    if gpu {
        // The CUDA backend finds its runtime on PATH, so whisper's copy is not downloaded twice.
        let path = std::env::var_os("PATH").unwrap_or_default();
        let mut joined = paths.cuda.clone().into_os_string();
        joined.push(";");
        joined.push(path);
        // Read into VRAM rather than mapped, so the 1.1 GB file does not stay in RAM as well:
        // about 650 MB instead of 1.5 GB of working set (measured).
        command
            .env("PATH", joined)
            .args(["--n-gpu-layers", "99", "--load-mode", "none"]);
    } else {
        command.args(["--device", "none", "--n-gpu-layers", "0"]);
    }
    let (child, job) = job::spawn(&mut command, RAM_LIMIT)
        .map_err(|error| VoiceError::Llm(format!("{}: {error}", paths.server.display())))?;
    Ok(Running {
        child,
        _job: job,
        port,
        started: Instant::now(),
        ready: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_gives_its_message_or_an_error() {
        assert_eq!(
            message(r#"{"choices":[{"message":{"content":"{\"intent\":\"none\"}"}}]}"#).unwrap(),
            r#"{"intent":"none"}"#
        );
        for bad in [
            "",
            "{}",
            r#"{"choices":[]}"#,
            r#"{"choices":[{"message":{"content":1}}]}"#,
        ] {
            assert!(message(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_the_listening_process_owns_its_port() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(listens(port, std::process::id()));
        assert!(!listens(port, std::process::id() + 4));
        drop(listener);
        assert!(!listens(port, std::process::id()));
        let (a, b) = (key().unwrap(), key().unwrap());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }

    #[test]
    fn a_server_whose_port_is_not_its_own_is_stopped() {
        use std::io::{Read, Write};
        // Another program holds the port and answers like a ready server.
        let squatter = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = squatter.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in squatter.incoming().flatten().take(4) {
                let mut stream = stream;
                let _ = stream.read(&mut [0; 1024]);
                let body = r#"{"status":"ok"}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let mut command = Command::new("cmd.exe");
        command
            .args(["/c", "ping -n 30 127.0.0.1 >nul"])
            .creation_flags(CREATE_NO_WINDOW.0);
        let (child, job) = job::spawn(&mut command, RAM_LIMIT).unwrap();
        let mut llm = Llm::new(Paths::under(Path::new(r"C:\nowhere")));
        let run = Running {
            child,
            _job: job,
            port,
            started: Instant::now(),
            ready: false,
        };
        llm.running = Some((run, false, key().unwrap()));
        assert!(matches!(
            llm.chat("{}", false, Duration::from_secs(2)),
            Err(VoiceError::Llm(why)) if why.contains("port")
        ));
        assert!(
            !llm.loaded(),
            "the run is gone, so no later request skips the check"
        );
        assert_eq!(
            llm.chat("{}", false, Duration::from_secs(2)).unwrap(),
            None,
            "it rests instead"
        );
    }

    #[test]
    fn missing_files_and_huge_bodies_fail_without_a_process() {
        let nowhere = Path::new(r"C:\nowhere");
        let mut llm = Llm::new(Paths::under(nowhere));
        assert!(!llm.paths.present());
        assert!(matches!(
            llm.chat("{}", false, Duration::from_secs(1)),
            Err(VoiceError::ModelMissing(_))
        ));
        assert!(!llm.loaded());
        let huge = "x".repeat(MAX_BODY + 1);
        assert!(matches!(
            llm.chat(&huge, false, Duration::from_secs(1)),
            Err(VoiceError::Llm(_))
        ));
    }

    #[test]
    #[ignore = "needs llama-server and the Qwen model under %LOCALAPPDATA%\\GearTech\\Nyx\\models"]
    fn answers_on_the_cpu_and_the_gpu() {
        let paths = Paths::new().unwrap();
        paths.ensure().expect("download");
        let body = serde_json::json!({
            "messages": [{"role": "user", "content": "Sadece 'evet' yaz."}],
            "temperature": 0,
            "max_tokens": 8,
        })
        .to_string();
        for gpu in [false, true] {
            let mut llm = Llm::new(paths.clone());
            let started = Instant::now();
            let reply = llm.chat(&body, gpu, READY_TIMEOUT).expect("chat");
            let first = started.elapsed();
            let started = Instant::now();
            llm.chat(&body, gpu, Duration::from_secs(4)).expect("chat");
            println!(
                "gpu {gpu}: first {first:?}, warm {:?}, {reply:?}",
                started.elapsed()
            );
            assert!(reply.is_some_and(|r| r.to_lowercase().contains("evet")));
            llm.stop();
            assert!(!llm.loaded());
        }
    }
}
