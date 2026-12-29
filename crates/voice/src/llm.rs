//! A small local language model behind a `llama-server` child on 127.0.0.1, for sentences the
//! command rules do not know. It loads on the first such sentence and the caller unloads it once
//! idle, so it costs no memory while unused. Its answer is untrusted text for the caller to check.

use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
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
const PAUSE_AFTER_FAILURE: Duration = Duration::from_secs(60);
/// The longest request body sent.
const MAX_BODY: usize = 64 << 10;
/// How often a stream looks whether it was cancelled.
const POLL: Duration = Duration::from_millis(50);
/// The most of a streamed reply that is read, with its framing; a real one is under 100 KB.
const MAX_STREAM: usize = 1 << 20;
/// The longest line of a streamed reply, and of its headers together.
const MAX_LINE: usize = 64 << 10;

/// How a model is loaded and what it may take of the machine. The default is for [`MODEL`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup {
    /// The context in tokens: prompt and answer together.
    pub ctx: u32,
    /// How many of the model's layers go to the GPU; more than it has means all.
    pub gpu_layers: u32,
    /// The free VRAM it needs to load, in bytes.
    pub vram: u64,
    /// Kills a runaway server that commits more memory than this, long before it can starve the
    /// machine.
    pub ram: usize,
    /// Whether the CPU runs it while the GPU is off or short of VRAM. Without it the first means
    /// no answer and the second is [`VoiceError::NoVram`].
    pub cpu: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            ctx: 2048,
            gpu_layers: 99,
            // The model and its context take about 1.3 GB.
            vram: 1_600 << 20,
            ram: 3 << 30,
            cpu: true,
        }
    }
}

/// How long [`Llm::stream`] waits.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// For the server to load.
    pub load: Duration,
    /// For the first text; a server that says nothing for this long counts as hung.
    pub first: Duration,
    /// For the whole reply; what came until then stands.
    pub total: Duration,
}

/// How a streamed reply ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The model finished.
    Done,
    /// The token limit or [`Limits::total`] cut it, maybe in the middle of a word.
    Cut,
    /// The reader wanted no more.
    Stopped,
    Cancelled,
    /// Nothing was asked: the server still loads, rests after a failure or may not use the GPU.
    NotReady,
}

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
    setup: Setup,
    /// The server, whether it runs on the GPU and the key it wants with every request.
    running: Option<(Running, bool, String)>,
    last_used: Instant,
    paused_until: Option<Instant>,
}

impl Llm {
    pub fn new(paths: Paths) -> Self {
        Self::with(paths, Setup::default())
    }

    /// The model at `paths.model`, loaded as `setup` says.
    pub fn with(paths: Paths, setup: Setup) -> Self {
        Self {
            paths,
            setup,
            running: None,
            last_used: Instant::now(),
            paused_until: None,
        }
    }

    pub fn loaded(&self) -> bool {
        self.running.is_some()
    }

    /// Whether the server holds room on the GPU.
    pub fn on_gpu(&self) -> bool {
        self.running.as_ref().is_some_and(|(_, gpu, _)| *gpu)
    }

    /// Whether the next request on the GPU loads the model: it does not run, nor rest after a failure.
    pub fn loads(&self) -> bool {
        self.running.is_none()
            && self
                .paused_until
                .is_none_or(|until| Instant::now() >= until)
    }

    /// Starts loading the model for a request to come. What goes wrong is left to that request, which
    /// tries again: nothing rests for it.
    pub fn warm(&mut self, gpu: bool) {
        if self.start(gpu).is_ok_and(|on| on.is_some()) {
            self.last_used = Instant::now();
        }
    }

    /// Whether the server runs but its model is not loaded yet, as after [`Llm::warm`]. One that ended
    /// meanwhile is cleared away, so the next request starts it anew.
    pub fn loading(&mut self) -> bool {
        match self.ready(Duration::ZERO) {
            Ok(ready) => ready.is_none() && self.running.is_some(),
            Err(_) => {
                self.stop();
                false
            }
        }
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
        self.settle(result)
    }

    /// Posts `body`, which must ask for `"stream": true`, and hands every piece of the reply's text
    /// to `on_text` as it comes, until it answers `false`. `cancel` ends it within a moment, also
    /// while the server loads; closing the connection stops the server's work on it. The GPU, the
    /// server and what a failure does are as for [`Llm::chat`], but a load that lacks VRAM fails
    /// without a pause.
    pub fn stream(
        &mut self,
        body: &str,
        gpu: bool,
        limits: Limits,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str) -> bool,
    ) -> Result<End, VoiceError> {
        if body.len() > MAX_BODY {
            return Err(VoiceError::Llm("istek çok büyük".into()));
        }
        let result = self.try_stream(body, gpu, limits, cancel, on_text);
        self.settle(result)
    }

    /// After a failure the server stops and rests.
    fn settle<T>(&mut self, result: Result<T, VoiceError>) -> Result<T, VoiceError> {
        self.last_used = Instant::now();
        if result
            .as_ref()
            .is_err_and(|error| !matches!(error, VoiceError::NoVram { .. }))
        {
            self.stop();
            self.paused_until = Some(Instant::now() + PAUSE_AFTER_FAILURE);
        }
        result.map_err(|error| match error {
            VoiceError::Whisper(message) => VoiceError::Llm(message),
            other => other,
        })
    }

    /// Whether the GPU runs the model, if asked to; `None` when nothing may run it.
    fn place(&self, gpu: bool) -> Result<Option<bool>, VoiceError> {
        let cudart = self.paths.cuda.join("cudart64_12.dll");
        let free = whisper::free_vram;
        if self.setup.cpu {
            // Once it is loaded there, the free VRAM no longer counts what it takes itself.
            let there = self.running.as_ref().is_some_and(|(_, on_gpu, _)| *on_gpu);
            let fits = || there || free().is_none_or(|free| free >= self.setup.vram);
            return Ok(Some(gpu && cudart.is_file() && fits()));
        }
        if !gpu {
            return Ok(None);
        }
        // Once it is loaded, the free VRAM no longer counts what it takes itself.
        if self.running.is_none() {
            if !cudart.is_file() {
                return Err(VoiceError::ModelMissing(cudart));
            }
            let need = self.setup.vram;
            if let Some(free) = free().filter(|free| *free < need) {
                return Err(VoiceError::NoVram { free, need });
            }
        }
        Ok(Some(true))
    }

    /// Starts the server unless it runs, and tells whether it is on the GPU; `None` while it rests
    /// or may not run.
    fn start(&mut self, gpu: bool) -> Result<Option<bool>, VoiceError> {
        if self
            .paused_until
            .is_some_and(|until| Instant::now() < until)
        {
            return Ok(None);
        }
        let Some(gpu) = self.place(gpu)? else {
            self.stop();
            return Ok(None);
        };
        if self
            .running
            .as_ref()
            .is_some_and(|(_, on_gpu, _)| *on_gpu != gpu)
        {
            self.stop();
        }
        if self.running.is_none() {
            let key = key()?;
            self.running = Some((spawn(&self.paths, &self.setup, gpu, &key)?, gpu, key));
        }
        Ok(Some(gpu))
    }

    /// The server's port and key once it has loaded, which it gets `wait` for.
    fn ready(&mut self, wait: Duration) -> Result<Option<(u16, &str)>, VoiceError> {
        let Some((run, _, key)) = self.running.as_mut() else {
            return Ok(None);
        };
        if !run.ready {
            if !whisper::wait_ready(run, wait, READY_TIMEOUT)? {
                return Ok(None);
            }
            // Its port was free when picked but not held; a program that took it meanwhile
            // would read the sentences and answer for the model.
            if !listens(run.port, run.child.id()) {
                return Err(VoiceError::Llm("port başka bir programda".into()));
            }
        }
        Ok(Some((run.port, key)))
    }

    fn try_chat(
        &mut self,
        body: &str,
        gpu: bool,
        timeout: Duration,
    ) -> Result<Option<String>, VoiceError> {
        let Some(gpu) = self.start(gpu)? else {
            return Ok(None);
        };
        let Some((port, key)) = self.ready(timeout)? else {
            return Ok(None);
        };
        // The answer gets its own budget: the CPU reads a cold prompt of about 1000 tokens in up
        // to 4 s (measured), which a shared one would cut off.
        let answer = if gpu { timeout } else { timeout * 2 };
        let reply = whisper::post_as(
            port,
            CHAT,
            "application/json",
            Some(key),
            body.as_bytes(),
            answer,
        )?;
        message(&reply).map(Some)
    }

    fn try_stream(
        &mut self,
        body: &str,
        gpu: bool,
        limits: Limits,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str) -> bool,
    ) -> Result<End, VoiceError> {
        let cancelled = || cancel.load(Ordering::Acquire);
        if cancelled() {
            return Ok(End::Cancelled);
        }
        if self.start(gpu)?.is_none() {
            return Ok(End::NotReady);
        }
        let asked = Instant::now();
        while self.ready(POLL)?.is_none() {
            if cancelled() {
                return Ok(End::Cancelled);
            }
            if asked.elapsed() >= limits.load {
                return Ok(End::NotReady);
            }
        }
        match self.ready(POLL)? {
            Some((port, key)) => read_stream(port, key, body, limits, cancel, on_text),
            None => Ok(End::NotReady),
        }
    }
}

const CHAT: &str = "/v1/chat/completions";

impl Drop for Llm {
    fn drop(&mut self) {
        self.stop();
    }
}

fn fail(message: impl Into<String>) -> VoiceError {
    VoiceError::Llm(message.into())
}

/// One streamed chat completion from the server on `port`.
fn read_stream(
    port: u16,
    key: &str,
    body: &str,
    limits: Limits,
    cancel: &AtomicBool,
    on_text: &mut dyn FnMut(&str) -> bool,
) -> Result<End, VoiceError> {
    let io = |error: std::io::Error| fail(error.to_string());
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, limits.first).map_err(io)?;
    stream.set_read_timeout(Some(POLL)).map_err(io)?;
    stream.set_write_timeout(Some(limits.first)).map_err(io)?;
    let head = format!(
        "POST {CHAT} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {key}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).map_err(io)?;
    stream.write_all(body.as_bytes()).map_err(io)?;
    let asked = Instant::now();
    let mut events = Events::default();
    let mut heard = false;
    let mut chunk = [0; 4096];
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(End::Cancelled);
        }
        if asked.elapsed() >= limits.total {
            return if heard {
                Ok(End::Cut)
            } else {
                Err(fail("yanıt zamanında gelmedi"))
            };
        }
        if !heard && asked.elapsed() >= limits.first {
            return Err(fail("yanıt zamanında başlamadı"));
        }
        let read = match stream.read(&mut chunk) {
            Ok(0) => return events.closed(),
            Ok(read) => read,
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(error) => return Err(io(error)),
        };
        let end = events.push(&chunk[..read], &mut |text| {
            heard = true;
            !cancel.load(Ordering::Acquire) && on_text(text)
        })?;
        match end {
            Some(End::Stopped) if cancel.load(Ordering::Acquire) => return Ok(End::Cancelled),
            Some(end) => return Ok(end),
            None => {}
        }
    }
}

/// Where in an HTTP reply the next byte belongs.
#[derive(Debug, Default, Clone, Copy)]
enum Part {
    #[default]
    Head,
    /// A chunk's length line.
    Size,
    /// This many bytes of a chunk are left.
    Chunk(usize),
    /// The line end after a chunk.
    Gap,
    /// A body that is not in chunks.
    Plain,
}

/// Reads an HTTP reply of server-sent events as its bytes arrive, in pieces of any size, and holds
/// at most one line of it.
#[derive(Default)]
struct Events {
    part: Part,
    /// The headers, then the unfinished line of the body.
    line: Vec<u8>,
    size: String,
    total: usize,
    /// The model said how it ended; only the closing mark is missing.
    finished: Option<End>,
}

impl Events {
    /// How the reply ended, once it has.
    fn push(
        &mut self,
        bytes: &[u8],
        on_text: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Option<End>, VoiceError> {
        self.total += bytes.len();
        if self.total > MAX_STREAM {
            return Err(fail("yanıt çok büyük"));
        }
        for &byte in bytes {
            match self.part {
                Part::Head => {
                    self.keep(byte)?;
                    if self.line.ends_with(b"\r\n\r\n") {
                        self.part = head(&String::from_utf8_lossy(&self.line))?;
                        self.line.clear();
                    }
                    continue;
                }
                Part::Size if byte == b'\n' => {
                    let digits = self.size.split(';').next().unwrap_or_default().trim();
                    let length =
                        usize::from_str_radix(digits, 16).map_err(|_| fail("bozuk parça"))?;
                    if length == 0 {
                        return self.closed().map(Some);
                    }
                    self.size.clear();
                    self.part = Part::Chunk(length);
                    continue;
                }
                Part::Size => {
                    if self.size.len() >= 64 {
                        return Err(fail("bozuk parça"));
                    }
                    self.size.push(byte.into());
                    continue;
                }
                Part::Gap => {
                    match byte {
                        b'\r' => {}
                        b'\n' => self.part = Part::Size,
                        _ => return Err(fail("bozuk parça")),
                    }
                    continue;
                }
                Part::Chunk(1) => self.part = Part::Gap,
                Part::Chunk(left) => self.part = Part::Chunk(left - 1),
                Part::Plain => {}
            }
            if byte != b'\n' {
                self.keep(byte)?;
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let end = self.event(&line, on_text)?;
            if end.is_some() {
                return Ok(end);
            }
        }
        Ok(None)
    }

    fn keep(&mut self, byte: u8) -> Result<(), VoiceError> {
        if self.line.len() >= MAX_LINE {
            return Err(fail("yanıtta çok uzun satır"));
        }
        self.line.push(byte);
        Ok(())
    }

    /// One line of the body.
    fn event(
        &mut self,
        line: &[u8],
        on_text: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Option<End>, VoiceError> {
        let line = std::str::from_utf8(line).map_err(|_| fail("yanıt UTF-8 değil"))?;
        if line.starts_with("error:") {
            return Err(fail("sunucu hata verdi"));
        }
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            // Blank lines between events, comments and fields nobody needs.
            return Ok(None);
        };
        if data == "[DONE]" {
            return Ok(Some(self.finished.unwrap_or(End::Done)));
        }
        let value: serde_json::Value =
            serde_json::from_str(data).map_err(|error| fail(format!("JSON: {error}")))?;
        if !value["error"].is_null() {
            return Err(fail("sunucu hata verdi"));
        }
        let choice = &value["choices"][0];
        if let Some(text) = choice["delta"]["content"].as_str()
            && !text.is_empty()
            && !on_text(text)
        {
            return Ok(Some(End::Stopped));
        }
        match choice["finish_reason"].as_str() {
            Some("length") => self.finished = Some(End::Cut),
            Some(_) => self.finished = Some(End::Done),
            None => {}
        }
        Ok(None)
    }

    /// The connection ended: well, if the model had said that it was finished.
    fn closed(&self) -> Result<End, VoiceError> {
        self.finished.ok_or_else(|| fail("yanıt yarıda kesildi"))
    }
}

/// How the body of a `200` reply with these headers is framed.
fn head(head: &str) -> Result<Part, VoiceError> {
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or_default();
    if status != "200" {
        return Err(fail(format!(
            "HTTP {}",
            status.chars().take(8).collect::<String>()
        )));
    }
    let chunked = lines
        .filter_map(|line| line.split_once(':'))
        .any(|(name, value)| {
            name.trim().eq_ignore_ascii_case("transfer-encoding")
                && value.to_ascii_lowercase().contains("chunked")
        });
    Ok(if chunked { Part::Size } else { Part::Plain })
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
pub(crate) fn listens(port: u16, pid: u32) -> bool {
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

fn spawn(paths: &Paths, setup: &Setup, gpu: bool, key: &str) -> Result<Running, VoiceError> {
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
        .args(["--ctx-size", &setup.ctx.to_string()])
        .args(["--parallel", "1", "--threads", "6"])
        .args(["--no-ui", "--cache-ram", "0", "--log-disable"])
        // In its environment rather than on the command line, which every process can list.
        .env("LLAMA_API_KEY", key)
        // Its own folder holds the ggml DLLs; nothing is loaded from Nyx's directory.
        .current_dir(paths.server.parent().unwrap_or(&paths.server))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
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
            .args(["--n-gpu-layers", &setup.gpu_layers.to_string()])
            .args(["--load-mode", "none"]);
    } else {
        command.args(["--device", "none", "--n-gpu-layers", "0"]);
    }
    let (child, job) = job::spawn(&mut command, CREATE_NO_WINDOW, setup.ram)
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
        command.args(["/c", "ping -n 30 127.0.0.1 >nul"]);
        let (child, job) = job::spawn(&mut command, CREATE_NO_WINDOW, 1 << 30).unwrap();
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

    /// The events of a reply that says `pieces`, as llama-server frames them.
    fn events(pieces: &[&str], finish: &str) -> String {
        let mut out = String::new();
        for piece in pieces {
            let delta = serde_json::json!({
                "choices": [{"index": 0, "delta": {"content": piece}, "finish_reason": null}]
            });
            out += &format!("data: {delta}\n\n");
        }
        let last =
            serde_json::json!({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]});
        out + &format!("data: {last}\n\ndata: [DONE]\n\n")
    }

    /// The events as an HTTP reply cut into chunks of `size` bytes, which split letters and lines.
    fn chunked(events: &str, size: usize) -> Vec<u8> {
        let mut out = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for chunk in events.as_bytes().chunks(size) {
            out.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
            out.extend_from_slice(chunk);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"0\r\n\r\n");
        out
    }

    fn read(reply: &[u8], step: usize) -> (String, Result<Option<End>, VoiceError>) {
        let (mut events, mut text) = (Events::default(), String::new());
        for bytes in reply.chunks(step) {
            let end = events.push(bytes, &mut |piece| {
                text.push_str(piece);
                true
            });
            if !matches!(end, Ok(None)) {
                return (text, end);
            }
        }
        let end = events.closed().map(Some);
        (text, end)
    }

    #[test]
    fn a_stream_gives_its_text_however_its_bytes_are_cut() {
        let reply = events(&["Işık ", "hızı… ", "çok \"hızlı\"\n"], "stop");
        for size in [1, 3, 7, 4096] {
            for step in [1, 2, 5, 4096] {
                let (text, end) = read(&chunked(&reply, size), step);
                assert_eq!(text, "Işık hızı… çok \"hızlı\"\n", "{size} {step}");
                assert_eq!(end.unwrap(), Some(End::Done));
            }
        }
        let plain = format!("HTTP/1.1 200 OK\r\n\r\n: yorum\r\n{reply}");
        assert_eq!(read(plain.as_bytes(), 9).0, "Işık hızı… çok \"hızlı\"\n");
        let cut = chunked(&events(&["Uzun"], "length"), 50);
        assert_eq!(read(&cut, 50).1.unwrap(), Some(End::Cut));
    }

    #[test]
    fn a_broken_stream_is_an_error_and_stays_small() {
        let ok = "HTTP/1.1 200 OK\r\n\r\n";
        let chunks = "HTTP/1.1 200 OK\r\nTransfer-Encoding: Chunked\r\n\r\n";
        for bad in [
            String::new(),
            "HTTP/1.1 500 Oops\r\n\r\n".into(),
            "çöp\r\n\r\n".into(),
            format!("{ok}data: {{\n"),
            format!("{ok}data: {{\"error\":{{\"message\":\"x\"}}}}\n"),
            format!("{ok}error: {{}}\n"),
            // It ends before the model said so.
            format!("{ok}data: {{\"choices\":[{{\"delta\":{{\"content\":\"a\"}}}}]}}\n\n"),
            format!("{chunks}zz\r\n"),
            format!("{chunks}\r\n"),
            format!("{chunks}ffffffffffffffffffffff\r\n"),
            format!("{chunks}1\r\naXX"),
            format!("{chunks}{}", "1".repeat(100)),
            format!("{chunks}0\r\n\r\n"),
        ] {
            assert!(read(bad.as_bytes(), 3).1.is_err(), "{bad:?}");
        }
        let mut invalid = ok.as_bytes().to_vec();
        invalid.extend_from_slice(b"data: \xff\xfe\n");
        assert!(read(&invalid, 64).1.is_err());
        for endless in [
            "x".repeat(MAX_LINE + 1),
            format!("{ok}data: {}", "x".repeat(MAX_LINE)),
            format!("{ok}{}", ": x\n".repeat(MAX_STREAM / 4)),
        ] {
            assert!(read(endless.as_bytes(), 4096).1.is_err());
        }
        // Odd but valid events carry no text.
        let odd = "data: {}\n\ndata: []\n\ndata: {\"choices\":[]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":null}}]}\n\ndata: [DONE]\n";
        let (text, end) = read(format!("{ok}{odd}").as_bytes(), 8);
        assert_eq!((text.as_str(), end.unwrap()), ("", Some(End::Done)));
    }

    const QUICK: Limits = Limits {
        load: Duration::from_secs(2),
        first: Duration::from_millis(400),
        total: Duration::from_millis(900),
    };

    /// Never in the way on a busy PC, where a test expects an answer.
    const PATIENT: Limits = Limits {
        load: Duration::from_secs(60),
        first: Duration::from_secs(60),
        total: Duration::from_secs(60),
    };

    /// A server that reads one request, sends `reply` and then holds the connection for `hold`.
    fn serve(reply: Vec<u8>, hold: Duration) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 1024];
            while !request.ends_with(b"{}") {
                let read = stream.read(&mut chunk).unwrap();
                assert!(read > 0);
                request.extend_from_slice(&chunk[..read]);
            }
            let _ = stream.write_all(&reply);
            std::thread::sleep(hold);
            String::from_utf8(request).unwrap()
        });
        (port, served)
    }

    #[test]
    fn a_stream_is_read_live_and_can_be_stopped_or_cancelled() {
        let live = AtomicBool::new(false);
        let reply = chunked(&events(&["Merhaba. ", "Nasılsın?"], "stop"), 11);
        let (port, served) = serve(reply.clone(), Duration::ZERO);
        let mut text = String::new();
        let end = read_stream(port, "anahtar", "{}", PATIENT, &live, &mut |piece| {
            text.push_str(piece);
            true
        });
        assert_eq!(
            (text.as_str(), end.unwrap()),
            ("Merhaba. Nasılsın?", End::Done)
        );
        let request = served.join().unwrap();
        assert!(request.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
        assert!(request.contains("Authorization: Bearer anahtar\r\n"));

        let (port, _served) = serve(reply, Duration::ZERO);
        let end = read_stream(port, "k", "{}", PATIENT, &live, &mut |_| false);
        assert_eq!(end.unwrap(), End::Stopped);

        // The server goes quiet after the first words: cancelling does not wait for more.
        let open =
            b"HTTP/1.1 200 OK\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"Bir\"}}]}\n\n";
        let cancel = AtomicBool::new(false);
        let (port, _served) = serve(open.to_vec(), Duration::from_secs(60));
        let started = Instant::now();
        let end = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                cancel.store(true, Ordering::Release);
            });
            read_stream(port, "k", "{}", PATIENT, &cancel, &mut |_| true)
        });
        assert_eq!(end.unwrap(), End::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(30));

        // Without a cancel the time limit ends it, not the one for the first words, and silence
        // from the start is a failure.
        let (port, _served) = serve(open.to_vec(), Duration::from_secs(60));
        let short = Limits {
            first: Duration::from_secs(4),
            total: Duration::from_secs(5),
            ..PATIENT
        };
        let end = read_stream(port, "k", "{}", short, &live, &mut |_| true);
        assert_eq!(end.unwrap(), End::Cut);
        let (port, _served) = serve(Vec::new(), Duration::from_secs(60));
        assert!(read_stream(port, "k", "{}", QUICK, &live, &mut |_| true).is_err());
    }

    #[test]
    fn a_warm_up_that_fails_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("nyx-llm-warm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cudart64_12.dll"), b"").unwrap();
        let mut paths = Paths::under(Path::new(r"C:\nowhere"));
        paths.cuda.clone_from(&dir);
        let setup = Setup {
            vram: 0,
            cpu: false,
            ..Setup::default()
        };
        let mut llm = Llm::with(paths, setup);
        for gpu in [true, false] {
            llm.warm(gpu);
            assert!(!llm.loaded() && !llm.loading());
            assert!(llm.loads(), "the request to come tries again at once");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_model_that_does_not_fit_is_told_apart_and_does_not_rest() {
        let dir = std::env::temp_dir().join(format!("nyx-llm-fit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cudart64_12.dll"), b"").unwrap();
        let mut paths = Paths::under(Path::new(r"C:\nowhere"));
        paths.cuda.clone_from(&dir);
        let setup = Setup {
            vram: u64::MAX,
            cpu: false,
            ..Setup::default()
        };
        let mut llm = Llm::with(paths, setup);
        let live = AtomicBool::new(false);
        let ask = |llm: &mut Llm, gpu| llm.stream("{}", gpu, QUICK, &live, &mut |_| true);
        // A machine without a GPU to ask cannot tell, and then goes on to the missing files.
        let known = whisper::free_vram().is_some();
        for _ in 0..2 {
            match ask(&mut llm, true) {
                Err(VoiceError::NoVram { need, .. }) => assert!(known && need == u64::MAX),
                Err(VoiceError::ModelMissing(_)) => {
                    assert!(!known);
                    llm.paused_until = None;
                }
                other => panic!("{other:?}"),
            }
        }
        assert!(llm.paused_until.is_none() && llm.loads());
        llm.paused_until = Some(Instant::now() + PAUSE_AFTER_FAILURE);
        assert!(!llm.loads() && !llm.loaded(), "it rests, nothing opens");
        llm.paused_until = None;
        assert_eq!(ask(&mut llm, false).unwrap(), End::NotReady);
        assert_eq!(llm.chat("{}", false, Duration::ZERO).unwrap(), None);
        let cancelled = AtomicBool::new(true);
        let end = llm.stream("{}", true, QUICK, &cancelled, &mut |_| true);
        assert_eq!(end.unwrap(), End::Cancelled);
        let _ = std::fs::remove_dir_all(dir);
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
