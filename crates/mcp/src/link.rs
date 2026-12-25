//! One running server: its process in a job object and JSON-RPC over its standard streams, one
//! message a line. Speaks MCP 2026-07-28, where every request names its version and there is no
//! handshake, and the revisions before it, which start with `initialize`; most servers still do.

use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{self, Child, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nyx_voice::job::{self, Job};
use serde_json::{Map, Value, json};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::config::{Entry, Secrets};

/// The revision without a handshake, tried first.
const MODERN: &str = "2026-07-28";
/// Revisions agreed on with `initialize`, the newest first.
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// Errors only a server without the handshake sends.
const MODERN_ERRORS: std::ops::RangeInclusive<i64> = -32099..=-32020;

/// Each process of a server past this is ended by Windows.
/// shortcut: per process, as the shared job sets it; add a whole-job cap there if a server is
/// seen starting many.
const RAM_LIMIT: usize = 1 << 30;
/// The longest line a server may write.
const MAX_MESSAGE: usize = 1 << 20;
/// Lines that are not JSON before the server counts as broken; some print a greeting.
const MAX_JUNK: usize = 200;
/// Messages waiting to be written; a server that reads none fills it.
const QUEUE: usize = 16;
/// How much of what the server wrote to stderr is kept.
const TAIL: usize = 2048;
const MAX_ERROR: usize = 200;
/// How long a server gets to leave by itself once its input closes.
const GRACE: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(50);

/// The environment a server gets besides its own variables: where Windows and the user's
/// folders are, as the official SDKs pass on. Nyx's other variables could hold keys.
const KEPT: &[&str] = &[
    "APPDATA",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "PATH",
    "PROCESSOR_ARCHITECTURE",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "USERNAME",
    "USERPROFILE",
    "WINDIR",
];

/// The variables of [`KEPT`] that are set.
pub fn environment() -> impl Iterator<Item = (&'static str, OsString)> {
    KEPT.iter()
        .filter_map(|name| Some((*name, env::var_os(name)?)))
}

/// How long a server is waited for.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Its answer to the first message; one that stays silent is taken for an older one.
    pub probe: Duration,
    /// Each other step of the start, and the whole tool list.
    pub start: Duration,
    /// One call of a tool.
    pub call: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            probe: Duration::from_secs(10),
            start: Duration::from_secs(20),
            call: Duration::from_secs(30),
        }
    }
}

/// Why a request got no result.
#[derive(Debug)]
pub(crate) enum Trouble {
    /// The server answered with an error.
    Refused {
        code: i64,
        message: String,
    },
    /// The server is gone or no longer makes sense.
    Broken(String),
    Late,
    Cancelled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Era {
    Modern,
    /// Only here may the server ask Nyx something, and only here is it answered.
    Legacy,
}

struct State {
    era: Era,
    /// Lines to write; `None` closes the server's input.
    input: Option<SyncSender<String>>,
    /// The request being waited for; an answer to any other is dropped.
    waiting: Option<u64>,
    answer: Option<Result<Value, (i64, String)>>,
    dead: Option<&'static str>,
    /// The server said its tools changed.
    changed: bool,
    tail: Tail,
}

/// The end of what the server wrote to stderr.
#[derive(Default)]
struct Tail {
    bytes: Vec<u8>,
    cut: bool,
}

struct Shared {
    state: Mutex<State>,
    bell: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Dropping it closes the server's input, waits [`GRACE`], then ends the server and whatever it
/// started.
pub(crate) struct Link {
    child: Child,
    job: Option<Job>,
    shared: Arc<Shared>,
    errors: JoinHandle<()>,
    secrets: Secrets,
    folder: PathBuf,
    next: u64,
    /// Whether the server has tools at all.
    pub(crate) tools: bool,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shared.lock().input = None;
        if !until(GRACE, || !matches!(self.child.try_wait(), Ok(None))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        drop(self.job.take());
        // shortcut: a folder still in use, or left when Nyx itself is ended, stays in %TEMP%;
        // sweep old ones at start if they pile up.
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// Waits up to `limit` for `done`.
fn until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    loop {
        if done() {
            return true;
        }
        if started.elapsed() >= limit {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// A new empty folder for a server to work in.
fn folder() -> io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // Another run's leftover can have the same number.
    for _ in 0..1000 {
        let name = format!(
            "nyx-mcp-{}-{}",
            process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let folder = env::temp_dir().join(name);
        match fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

impl Link {
    /// Starts the server and agrees on a revision with it.
    pub(crate) fn open(
        entry: &Entry,
        secrets: &Secrets,
        limits: Limits,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Self, Trouble> {
        let mut link = Self::spawn(entry, secrets)?;
        let versions = match link.request("server/discover", Map::new(), limits.probe, cancel) {
            Ok(found) => found
                .get("supportedVersions")
                .and_then(Value::as_array)
                .cloned()
                .map(|versions| (versions, found)),
            Err(Trouble::Refused { code, .. }) if MODERN_ERRORS.contains(&code) => {
                return Err(unsupported());
            }
            // An older server that ends on a message it does not know gets a new process.
            Err(Trouble::Broken(_)) => {
                link = Self::spawn(entry, secrets)?;
                None
            }
            Err(Trouble::Refused { .. } | Trouble::Late) => None,
            Err(Trouble::Cancelled) => return Err(Trouble::Cancelled),
        };
        let has = |versions: &[Value], wanted: &str| versions.iter().any(|v| v == wanted);
        match versions {
            Some((versions, found)) if has(&versions, MODERN) => {
                let tools = &found["capabilities"]["tools"];
                link.tools = tools.is_object();
                if tools["listChanged"] == true {
                    // Its answer comes only when the server ends it, so it is not waited for.
                    let filter = json!({"notifications": {"toolsListChanged": true}});
                    link.send("subscriptions/listen", object(filter), false)?;
                }
            }
            Some((versions, _)) if !LEGACY.iter().any(|old| has(&versions, old)) => {
                return Err(unsupported());
            }
            _ => link.initialize(limits.start, cancel)?,
        }
        Ok(link)
    }

    fn initialize(&mut self, limit: Duration, cancel: &dyn Fn() -> bool) -> Result<(), Trouble> {
        self.shared.lock().era = Era::Legacy;
        let hello = json!({
            "protocolVersion": LEGACY[0],
            "capabilities": {},
            "clientInfo": client(),
        });
        let found = self.request("initialize", object(hello), limit, cancel)?;
        if !LEGACY.iter().any(|old| found["protocolVersion"] == *old) {
            return Err(unsupported());
        }
        self.tools = found["capabilities"]["tools"].is_object();
        self.write(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
    }

    fn spawn(entry: &Entry, secrets: &Secrets) -> Result<Self, Trouble> {
        let broken = |why: String| Trouble::Broken(why);
        if !std::path::Path::new(&entry.program).is_file() {
            return Err(broken(format!("program bulunamadı: {}", entry.program)));
        }
        let folder = folder().map_err(|e| broken(format!("çalışma klasörü açılamadı: {e}")))?;
        let mut command = Command::new(&entry.program);
        command
            .args(&entry.args)
            .env_clear()
            .envs(environment())
            .envs(secrets.iter())
            .current_dir(&folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, job) = match job::spawn(&mut command, CREATE_NO_WINDOW, RAM_LIMIT) {
            Ok(started) => started,
            Err(error) => {
                let _ = fs::remove_dir_all(&folder);
                let why = secrets.scrub(&error, MAX_ERROR);
                return Err(broken(format!("program başlatılamadı: {why}")));
            }
        };
        let (input, lines) = mpsc::sync_channel::<String>(QUEUE);
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                era: Era::Modern,
                input: Some(input),
                waiting: None,
                answer: None,
                dead: None,
                changed: false,
                tail: Tail::default(),
            }),
            bell: Condvar::new(),
        });
        // The pipes are there: all three were asked for above.
        if let Some(mut stdin) = child.stdin.take() {
            thread::spawn(move || {
                for line in lines {
                    if stdin.write_all(line.as_bytes()).is_err() || stdin.flush().is_err() {
                        break;
                    }
                }
            });
        }
        if let Some(stdout) = child.stdout.take() {
            let shared = shared.clone();
            thread::spawn(move || {
                let why = listen(BufReader::new(stdout), &shared);
                shared.lock().dead = Some(why);
                shared.bell.notify_all();
            });
        }
        let errors = child.stderr.take();
        let errors = thread::spawn({
            let shared = shared.clone();
            move || {
                let mut part = [0; 1024];
                let Some(mut errors) = errors else { return };
                while let Ok(read @ 1..) = errors.read(&mut part) {
                    shared.lock().tail.push(&part[..read]);
                }
            }
        });
        Ok(Self {
            child,
            job: Some(job),
            shared,
            errors,
            secrets: secrets.clone(),
            folder,
            next: 0,
            tools: false,
        })
    }

    /// Why the server can no longer be used, if so.
    pub(crate) fn dead(&mut self) -> Option<String> {
        let why = self.shared.lock().dead?;
        // The exit code and the last line on stderr come a moment after the output ends.
        until(Duration::from_millis(300), || {
            self.errors.is_finished() && !matches!(self.child.try_wait(), Ok(None))
        });
        let mut text = why.to_owned();
        if let Ok(Some(status)) = self.child.try_wait() {
            text.push_str(&format!(" (kod {})", status.code().unwrap_or_default()));
        }
        let line = self.shared.lock().tail.last(&self.secrets);
        if !line.is_empty() {
            text.push_str(&format!(": “{line}”"));
        }
        Some(text)
    }

    /// Whether the server said its tools changed since this was last asked.
    pub(crate) fn changed(&self) -> bool {
        std::mem::take(&mut self.shared.lock().changed)
    }

    /// Sends one request and waits for its answer. Late or cancelled, the server is told to
    /// stop; the caller then drops the link, so nothing it still does meets the next call.
    pub(crate) fn request(
        &mut self,
        method: &str,
        params: Map<String, Value>,
        limit: Duration,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Value, Trouble> {
        let started = Instant::now();
        let id = self.send(method, params, true)?;
        let mut state = self.shared.lock();
        let why = loop {
            if let Some(answer) = state.answer.take() {
                return answer.map_err(|(code, message)| Trouble::Refused {
                    code,
                    message: self.secrets.scrub(&message, MAX_ERROR),
                });
            }
            if state.dead.is_some() {
                drop(state);
                return Err(Trouble::Broken(self.dead().unwrap_or_default()));
            }
            if cancel() {
                break Trouble::Cancelled;
            }
            let left = limit.saturating_sub(started.elapsed());
            if left.is_zero() {
                break Trouble::Late;
            }
            state = self
                .shared
                .bell
                .wait_timeout(state, left.min(POLL))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        };
        state.waiting = None;
        drop(state);
        // The handshake is the one request that may not be cancelled.
        if method != "initialize" {
            let params = json!({"requestId": id});
            let _ = self.write(
                &json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": params}),
            );
        }
        Err(why)
    }

    /// Queues a request; its answer is kept only when `wait` says someone waits for it.
    fn send(
        &mut self,
        method: &str,
        mut params: Map<String, Value>,
        wait: bool,
    ) -> Result<u64, Trouble> {
        self.next += 1;
        let id = self.next;
        let mut state = self.shared.lock();
        if state.era == Era::Modern {
            params.insert(
                "_meta".to_owned(),
                json!({
                    "io.modelcontextprotocol/protocolVersion": MODERN,
                    "io.modelcontextprotocol/clientInfo": client(),
                    "io.modelcontextprotocol/clientCapabilities": {},
                }),
            );
        }
        if wait {
            state.waiting = Some(id);
            state.answer = None;
        }
        drop(state);
        self.write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        Ok(id)
    }

    fn write(&self, message: &Value) -> Result<(), Trouble> {
        self.shared
            .lock()
            .write(message)
            .then_some(())
            .ok_or_else(|| Trouble::Broken("sunucu gönderileni okumuyor".to_owned()))
    }
}

impl State {
    /// Never waits: a full queue means the server stopped reading.
    fn write(&self, message: &Value) -> bool {
        self.input
            .as_ref()
            .is_some_and(|input| input.try_send(format!("{message}\n")).is_ok())
    }

    /// Takes in one message from the server.
    fn take(&mut self, message: Value) {
        let Value::Object(mut message) = message else {
            return;
        };
        let id = message.remove("id");
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // An answer, kept only when it is the one waited for.
            if self.waiting.is_none() || id.and_then(|id| id.as_u64()) != self.waiting {
                return;
            }
            let answer = match (message.remove("result"), message.remove("error")) {
                (Some(result), None) => Ok(result),
                (None, Some(error)) => Err((
                    error["code"].as_i64().unwrap_or_default(),
                    error["message"].as_str().unwrap_or_default().to_owned(),
                )),
                _ => return,
            };
            self.waiting = None;
            self.answer = Some(answer);
            return;
        };
        match id {
            None if method == "notifications/tools/list_changed" => self.changed = true,
            // Sampling, roots and elicitation are refused like any other request: a server gets
            // no model, no folder and no question to the user through Nyx.
            Some(id) if self.era == Era::Legacy && (id.is_string() || id.is_number()) => {
                let answer = if method == "ping" {
                    json!({"jsonrpc": "2.0", "id": id, "result": {}})
                } else {
                    let error = json!({"code": -32601, "message": "Method not found"});
                    json!({"jsonrpc": "2.0", "id": id, "error": error})
                };
                self.write(&answer);
            }
            _ => {}
        }
    }
}

/// Reads the server's messages until its output ends or breaks the rules, and says which.
fn listen(mut output: impl BufRead, shared: &Shared) -> &'static str {
    let mut junk = 0;
    loop {
        let mut line = Vec::new();
        let read = output
            .by_ref()
            .take(MAX_MESSAGE as u64 + 1)
            .read_until(b'\n', &mut line);
        match read {
            Ok(0) | Err(_) => return "sunucu kapandı",
            Ok(_) if line.len() > MAX_MESSAGE => return "sunucu çok büyük bir yanıt gönderdi",
            Ok(_) => {}
        }
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            junk += 1;
            if junk > MAX_JUNK {
                return "sunucunun yazdıkları MCP iletisi değil";
            }
            continue;
        };
        let mut state = shared.lock();
        match message {
            // The 2025-03-26 revision may send several at once.
            Value::Array(messages) => messages.into_iter().for_each(|m| state.take(m)),
            message => state.take(message),
        }
        drop(state);
        shared.bell.notify_all();
    }
}

impl Tail {
    fn push(&mut self, part: &[u8]) {
        self.bytes.extend_from_slice(part);
        if let Some(over) = self.bytes.len().checked_sub(TAIL).filter(|n| *n > 0) {
            self.bytes.drain(..over);
            self.cut = true;
        }
    }

    /// The last line with words in it, without secrets. A line whose start was dropped could
    /// begin inside a secret, so it is never shown.
    fn last(&self, secrets: &Secrets) -> String {
        let text = String::from_utf8_lossy(&self.bytes);
        let whole = match (self.cut, text.split_once('\n')) {
            (false, _) => &text,
            (true, Some((_, rest))) => rest,
            (true, None) => "",
        };
        whole
            .lines()
            .rev()
            .map(|line| secrets.scrub(line, MAX_ERROR))
            .find(|line| !line.is_empty())
            .unwrap_or_default()
    }
}

fn client() -> Value {
    json!({"name": "nyx", "version": env!("CARGO_PKG_VERSION")})
}

fn unsupported() -> Trouble {
    Trouble::Broken("sunucunun MCP sürümü desteklenmiyor".to_owned())
}

/// The map of a `json!` object.
pub(crate) fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_error_line_is_short_and_holds_no_secret() {
        let secrets: Secrets = [("K".to_owned(), "gizli-anahtar".to_owned())]
            .into_iter()
            .collect();
        let mut tail = Tail::default();
        assert_eq!(tail.last(&secrets), "");
        tail.push("önce\nHata: gizli-anahtar \u{1b}[31mreddedildi\n\n".as_bytes());
        assert_eq!(tail.last(&secrets), "Hata: ••• [31mreddedildi");
        // Cut inside the secret: what is left of it is not shown.
        let mut tail = Tail::default();
        tail.push(format!("gizli-anahtar{}", "x".repeat(TAIL - 4)).as_bytes());
        assert!(tail.bytes.len() == TAIL && tail.last(&secrets).is_empty());
        tail.push("\nson satır".as_bytes());
        assert_eq!(tail.last(&secrets), "son satır");
    }
}
