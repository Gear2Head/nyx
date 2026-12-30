//! Lychnos, the same owner's process and task manager, asked by voice: what runs, which ports are
//! taken and which processes are orphaned, through its read-only MCP server `lychnos-cli mcp`; and
//! one process stopped through `lychnos-cli kill`, only once it was held "Onayla" on the sheet.
//! The path is in `lychnos.json` beside `hub.json`: `{"path": "C:\\...\\lychnos-cli.exe"}`.
//! Only the user's own words come here, and nothing of it is logged or handed to a model.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nyx_light::ui::NyxState;
use nyx_voice::job;
use serde::Deserialize;
use serde_json::Value;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::{command, dictation::plain, voice};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Query {
    Overview,
    Projects,
    Ports,
    Orphans,
}

impl Query {
    /// The server's tool of that name.
    fn tool(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Projects => "list_projects",
            Self::Ports => "list_ports",
            Self::Orphans => "find_orphans",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Pid(u32),
    Port(u16),
    Name(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    Ask(Query),
    Stop(Target),
}

/// `lychnos.json`.
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Where `lychnos-cli.exe` is.
    path: String,
    /// Arguments before `mcp`.
    args: Vec<String>,
    /// The kill command's arguments, `{pid}` for the number, and its flag that skips the question;
    /// both only for a `kill --help` that is not understood.
    kill: Vec<String>,
    yes: String,
}

/// A process as it was when it was shown.
#[derive(Clone, Debug)]
pub struct Found {
    pid: u32,
    started: u64,
    name: String,
    exe: String,
}

/// The longest told, in characters, and the most entries of a list.
const MAX_TOLD: usize = 400;
const MAX_ITEMS: usize = 5;
/// The most read of the program's output, in bytes.
const MAX_OUTPUT: u64 = 64 << 10;
const LIMIT: Duration = Duration::from_secs(20);
const RAM_LIMIT: usize = 1 << 30;
/// How `kill` ends when it only told what it would do.
const NOT_CONFIRMED: i32 = 4;
const VERBS: &[&str] = &["durdur", "kapat", "sonlandir", "oldur"];
/// Without these Windows or the session ends.
const SYSTEM: &[&str] = &[
    "system",
    "registry",
    "smss",
    "csrss",
    "wininit",
    "winlogon",
    "services",
    "lsass",
    "svchost",
    "dwm",
    "explorer",
    "sihost",
    "fontdrvhost",
    "taskhostw",
];

static FILE: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Counts the sentences, so an older answer or sheet is dropped.
static TURN: AtomicU64 = AtomicU64::new(0);

/// Uses the `lychnos.json` beside `prefs`.
pub fn start(prefs: &Path) {
    *FILE.lock().unwrap_or_else(PoisonError::into_inner) =
        Some(prefs.with_file_name("lychnos.json"));
}

/// Sentences that may as well be meant for something else.
const VAGUE: &[&str] = &["neler calisiyor", "su an neler calisiyor"];

/// What `text` asks of Lychnos; a sentence that may mean something else only where it is installed,
/// or where a process of that name runs.
pub fn wanted(text: &str) -> Option<Wish> {
    let wish = parse(text)?;
    if let Wish::Stop(Target::Name(name)) = &wish
        && !names_program(text)
        && !runs(name)
    {
        return None;
    }
    if VAGUE.contains(&said(text).as_str()) && configured().is_err() {
        return None;
    }
    Some(wish)
}

/// Whether `text` itself says that its name is a program's: "node.exe sürecini", "node adlı süreci".
/// "Yükleme sürecini durdur" does not.
fn names_program(text: &str) -> bool {
    said(text)
        .split_whitespace()
        .any(|word| ["exe", "adli"].contains(&word))
}

#[cfg(not(test))]
fn runs(name: &str) -> bool {
    running(ProcessRefreshKind::nothing())
        .iter()
        .any(|p| stem(&p.name) == stem(name))
}

/// In a test only "node" runs, whatever this computer does.
#[cfg(test)]
fn runs(name: &str) -> bool {
    name == "node"
}

fn configured() -> Result<(), String> {
    let file = FILE.lock().unwrap_or_else(PoisonError::into_inner).clone();
    installed(&load(file.as_deref())?)
}

/// `text` folded, without the words that only address Nyx.
fn said(text: &str) -> String {
    nyx_intent::fold(text)
        .split_whitespace()
        .filter(|word| !["hey", "nyx", "lutfen"].contains(word))
        .collect::<Vec<_>>()
        .join(" ")
}

/// What `text` asks of Lychnos, if it asks for that and nothing else.
fn parse(text: &str) -> Option<Wish> {
    let said = said(text);
    let words: Vec<&str> = said.split_whitespace().collect();
    let asked = |query, all: &[&str]| all.contains(&said.as_str()).then_some(Wish::Ask(query));
    asked(
        Query::Overview,
        &[
            "neler calisiyor",
            "su an neler calisiyor",
            "calisan surecler neler",
            "calisan surecleri goster",
            "calisan surecleri listele",
        ],
    )
    .or_else(|| {
        asked(
            Query::Projects,
            &[
                "hangi projeler calisiyor",
                "hangi projeler acik",
                "calisan projeler neler",
                "calisan projeleri goster",
            ],
        )
    })
    .or_else(|| {
        asked(
            Query::Ports,
            &[
                "hangi portlar kullanimda",
                "hangi portlar acik",
                "hangi portlar dolu",
                "kullanimdaki portlar neler",
                "kullanimdaki portlari goster",
            ],
        )
    })
    .or_else(|| {
        asked(
            Query::Orphans,
            &[
                "sahipsiz surecler",
                "sahipsiz surecler neler",
                "sahipsiz surecler hangileri",
                "sahipsiz surecleri goster",
                "sahipsiz surecleri listele",
                "sahipsiz surec var mi",
            ],
        )
    })
    .or_else(|| stop_wish(&words).map(Wish::Stop))
}

fn stop_wish(words: &[&str]) -> Option<Target> {
    let (verb, rest) = words.split_last()?;
    if !VERBS.contains(verb) {
        return None;
    }
    let port = |n: &str| n.parse().ok().filter(|n| *n > 0).map(Target::Port);
    match rest {
        [n, "numarali", "sureci" | "islemi"] | ["pid", n] => n.parse().ok().map(Target::Pid),
        [n, "portundaki", "sureci" | "islemi"] => port(n),
        [n, "portunu", "kullanan", "sureci" | "islemi"] => port(n),
        [name, "surecini"] if !["bu", "su", "o"].contains(name) => {
            Some(Target::Name((*name).to_owned()))
        }
        [name, "exe", "surecini"] | [name, "adli", "sureci" | "islemi"] => {
            Some(Target::Name((*name).to_owned()))
        }
        _ => None,
    }
}

/// Does `wish`; main thread. The answer comes later, unless another sentence did.
pub fn run(wish: Wish) {
    let turn = TURN.fetch_add(1, Ordering::SeqCst) + 1;
    if let Err(why) = crate::gate::pass("lychnos") {
        return voice::show(NyxState::Error, &why, true);
    }
    voice::show(NyxState::Thinking, "Lychnos'a bakıyorum…", false);
    let file = FILE.lock().unwrap_or_else(PoisonError::into_inner).clone();
    spawn(move || {
        let config = match load(file.as_deref()) {
            Ok(config) => config,
            Err(why) => return tell_user(turn, Err(why)),
        };
        match wish {
            Wish::Ask(query_) => tell_user(turn, query(&config, query_)),
            Wish::Stop(target) => match plan(&config, &target) {
                Ok(planned) => ask(turn, config, planned),
                Err(why) => tell_user(turn, Err(why)),
            },
        }
    });
}

/// The island's button: opens the window of Lychnos, or brings the one that runs to the front.
pub fn open() {
    static OPENING: AtomicBool = AtomicBool::new(false);
    if OPENING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = thread::Builder::new()
        .name("nyx-lychnos-open".into())
        .spawn(|| {
            let opened = command::open_file(Path::new(command::LYCHNOS));
            OPENING.store(false, Ordering::SeqCst);
            if let Err(why) = opened {
                // Fails only while the app quits.
                let _ = slint::invoke_from_event_loop(move || {
                    voice::show(NyxState::Error, &format!("Lychnos açılamadı: {why}"), true);
                });
            }
        });
    if spawned.is_err() {
        OPENING.store(false, Ordering::SeqCst);
        voice::show(NyxState::Error, "Lychnos açılamadı.", true);
    }
}

/// A new sentence: no older answer is told and no older sheet stays.
pub fn cancel() {
    TURN.fetch_add(1, Ordering::SeqCst);
}

fn live(turn: u64) -> bool {
    TURN.load(Ordering::SeqCst) == turn
}

fn spawn(work: impl FnOnce() + Send + 'static) {
    let spawned = thread::Builder::new()
        .name("nyx-lychnos".into())
        .spawn(work);
    if spawned.is_err() {
        voice::show(NyxState::Error, "Lychnos'a bakamadım.", true);
    }
}

fn tell_user(turn: u64, said: Result<String, String>) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(move || {
        if live(turn) {
            match said {
                Ok(line) => voice::show(NyxState::Happy, &line, true),
                Err(why) => voice::show(NyxState::Error, &why, true),
            }
        }
    });
}

fn load(file: Option<&Path>) -> Result<Config, String> {
    let Some(bytes) = file.and_then(|file| fs::read(file).ok()) else {
        return Ok(Config::default());
    };
    serde_json::from_slice(&bytes)
        .map_err(|e| format!("lychnos.json okunamadı: satır {}.", e.line()))
}

fn installed(config: &Config) -> Result<(), String> {
    if Path::new(&config.path).is_file() {
        // What a server of the list must be: a plain `.exe` of this computer, no shell.
        let entry = nyx_mcp::Entry {
            id: "lychnos".to_owned(),
            program: config.path.clone(),
            args: config.args.clone(),
            ..Default::default()
        };
        return entry.check().map_err(|why| format!("lychnos.json: {why}"));
    }
    Err(
        "Lychnos bulunamadı. Kuruluysa lychnos.json içine yolunu yaz: \
{\"path\": \"…lychnos-cli.exe\"}"
            .to_owned(),
    )
}

fn server(config: &Config, tool: &str) -> Result<String, String> {
    installed(config)?;
    let mut args = config.args.clone();
    args.push("mcp".to_owned());
    nyx_mcp::ask(&config.path, &args, tool, nyx_mcp::Limits::default())
        .map_err(|why| format!("Lychnos: {why}."))
}

fn query(config: &Config, query: Query) -> Result<String, String> {
    server(config, query.tool()).map(|text| match query {
        Query::Overview => overview(&text),
        _ => tell(&text),
    })
}

/// The totals of `text` and its busiest processes; its projects have a question of their own.
fn overview(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let at = |start: &str| lines.iter().position(|line| line.starts_with(start));
    match (at("Busiest projects:"), at("Busiest processes:")) {
        (Some(projects), Some(processes)) if projects < processes => tell(
            &[&lines[..projects], &lines[processes..]]
                .concat()
                .join("\n"),
        ),
        _ => tell(text),
    }
}

/// At most `most` of `lines` and no more than can be told, then how many are left with the `more`
/// that were never there.
fn fit(mut lines: Vec<String>, most: usize, mut more: usize, unit: &str) -> String {
    // Room for the line that counts the rest.
    let room = MAX_TOLD - 40;
    while lines.len() > most
        || lines.len() > 1 && lines.iter().map(|l| l.chars().count() + 1).sum::<usize>() > room
    {
        lines.pop();
        more += 1;
    }
    if more > 0 {
        lines.push(format!("… ve {more} {unit} daha."));
    }
    lines.join("\n")
}

/// `text` short enough to be told: a list's first entries, a record's fields, or its start.
fn tell(text: &str) -> String {
    let value: Option<Value> = serde_json::from_str(text).ok();
    let list = value.as_ref().and_then(|value| match value {
        Value::Array(list) => Some(list),
        Value::Object(map) => map.values().find_map(Value::as_array),
        _ => None,
    });
    let told = if let Some(list) = list {
        if list.is_empty() {
            "Hiçbir şey yok.".to_owned()
        } else {
            fit(list.iter().map(entry).collect(), MAX_ITEMS, 0, "tane")
        }
    } else if let Some(Value::Object(map)) = &value {
        fields(map).take(6).collect::<Vec<_>>().join("\n")
    } else {
        let mut lines: Vec<String> = text
            .lines()
            .map(plain)
            .filter(|line| !line.is_empty())
            .collect();
        // The server's own count of what it left out: "38 more; use query or limit".
        let left = lines
            .last()
            .and_then(|line| line.split_once(" more;")?.0.parse().ok());
        if left.is_some() {
            lines.pop();
        }
        // The first is taken for the header of a table.
        fit(lines, MAX_ITEMS + 1, left.unwrap_or(0), "satır")
    };
    match told.char_indices().nth(MAX_TOLD) {
        Some((end, _)) => format!("{}…", &told[..end]),
        None => told,
    }
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(plain(text)),
        Value::Number(_) | Value::Bool(_) => Some(value.to_string()),
        _ => None,
    }
}

fn fields(map: &serde_json::Map<String, Value>) -> impl Iterator<Item = String> {
    map.iter()
        .filter_map(|(key, value)| Some(format!("{}: {}", plain(key), scalar(value)?)))
}

/// One entry of a list: its name, numbers of process and port, else its first fields.
fn entry(value: &Value) -> String {
    let Value::Object(map) = value else {
        return scalar(value).unwrap_or_default();
    };
    let mut parts = Vec::new();
    for wanted in ["name", "pid", "port"] {
        let found = map
            .iter()
            .find(|(key, _)| key.to_ascii_lowercase() == wanted)
            .and_then(|(_, value)| scalar(value));
        if let Some(found) = found {
            parts.push(match wanted {
                "name" => found,
                "pid" => format!("PID {found}"),
                _ => format!("port {found}"),
            });
        }
    }
    if parts.is_empty() {
        parts = fields(map).take(3).collect();
    }
    parts.join(" · ")
}

/// The one process the result of `ports` names beside `port`.
fn pid_on(text: &str, port: u16) -> Option<u32> {
    fn number(value: &Value) -> Option<u64> {
        value.as_u64().or_else(|| value.as_str()?.parse().ok())
    }
    fn pid(value: &Value) -> Option<u32> {
        let map = value.as_object()?;
        map.iter()
            .find(|(key, _)| key.eq_ignore_ascii_case("pid"))
            .and_then(|(_, value)| u32::try_from(number(value)?).ok())
            .or_else(|| map.values().find_map(pid))
    }
    fn walk(value: &Value, port: u64, found: &mut Vec<u32>) {
        match value {
            Value::Array(list) => list.iter().for_each(|v| walk(v, port, found)),
            Value::Object(map) => {
                let here = map.iter().any(|(key, value)| {
                    let key = key.to_ascii_lowercase();
                    key.contains("port") && !key.contains("remote") && number(value) == Some(port)
                });
                if here && let Some(pid) = pid(value) {
                    if !found.contains(&pid) {
                        found.push(pid);
                    }
                } else {
                    map.values().for_each(|v| walk(v, port, found));
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    walk(&serde_json::from_str(text).ok()?, port.into(), &mut found);
    match found[..] {
        [pid] => Some(pid),
        _ => None,
    }
}

/// The running processes.
fn processes() -> Vec<Found> {
    running(ProcessRefreshKind::nothing().with_exe(UpdateKind::Always))
}

fn running(what: ProcessRefreshKind) -> Vec<Found> {
    let Ok(mut system) = System::new() else {
        return Vec::new();
    };
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, what);
    system
        .processes()
        .values()
        .map(|p| Found {
            pid: p.pid().as_u32(),
            started: p.start_time(),
            name: plain(&p.name().to_string_lossy()),
            exe: p
                .exe()
                .map_or(String::new(), |exe| plain(&exe.to_string_lossy())),
        })
        .collect()
}

fn stem(name: &str) -> String {
    let lower = name.to_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    nyx_intent::fold(stem)
}

fn find(config: &Config, target: &Target) -> Result<Found, String> {
    let pid = match target {
        Target::Pid(pid) => *pid,
        Target::Port(port) => pid_on(&ports(config)?, *port)
            .ok_or_else(|| format!("{port} portunu kullanan tek bir süreç bulamadım."))?,
        Target::Name(name) => {
            let mut named = processes();
            named.retain(|p| stem(&p.name) == stem(name));
            return match &named[..] {
                [one] => Ok(one.clone()),
                [] => Err(format!("{name} adında çalışan süreç yok.")),
                many => {
                    let pids: Vec<String> =
                        many.iter().take(8).map(|p| p.pid.to_string()).collect();
                    Err(format!(
                        "{} tane {name} var (PID {}). Numarasıyla söyle.",
                        many.len(),
                        pids.join(", ")
                    ))
                }
            };
        }
    };
    processes()
        .into_iter()
        .find(|p| p.pid == pid)
        .ok_or_else(|| format!("{pid} numaralı süreç yok."))
}

fn protected(found: &Found) -> Option<&'static str> {
    if found.pid <= 4 || SYSTEM.contains(&stem(&found.name).as_str()) {
        Some("Windows'un kendi süreçlerini durdurmam.")
    } else if found.pid == std::process::id() {
        Some("Kendimi durdurmam.")
    } else {
        None
    }
}

/// Whether the number still belongs to the process that was shown.
fn same(shown: &Found, now: Option<Found>) -> bool {
    now.is_some_and(|now| {
        (now.pid, now.started, &now.name) == (shown.pid, shown.started, &shown.name)
    })
}

/// Runs `lychnos-cli` with `args` and no input, so a question of it gets no yes; its exit
/// code, and what it wrote.
fn exec(config: &Config, args: &[String]) -> Result<(Option<i32>, String), String> {
    let failed = |why: String| format!("Lychnos çalıştırılamadı: {why}.");
    installed(config)?;
    let mut command = Command::new(&config.path);
    command
        .args(args)
        .env_clear()
        .envs(nyx_mcp::environment())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (mut child, job) =
        job::spawn(&mut command, CREATE_NO_WINDOW, RAM_LIMIT).map_err(|e| failed(e.to_string()))?;
    fn all(from: Option<impl Read + Send + 'static>) -> thread::JoinHandle<String> {
        thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(from) = from {
                let _ = from.take(MAX_OUTPUT).read_to_end(&mut bytes);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        })
    }
    let out = all(child.stdout.take());
    let errors = all(child.stderr.take());
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < LIMIT => thread::sleep(Duration::from_millis(20)),
            _ => {
                drop(job);
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed("zamanında bitmedi".to_owned()));
            }
        }
    };
    drop(job);
    let mut text = out.join().unwrap_or_default();
    if text.trim().is_empty() {
        text = errors.join().unwrap_or_default();
    }
    Ok((status.code(), text))
}

/// The ports as JSON; the server writes them for a reader only.
fn ports(config: &Config) -> Result<String, String> {
    match exec(config, &["--json".to_owned(), "ports".to_owned()])? {
        (Some(0), out) => Ok(out),
        (_, said) => Err(format!("Lychnos portları söylemedi: {}", tell(&said))),
    }
}

/// The arguments that stop `pid` and the flag that skips the question, as `help`, the output of
/// `kill --help`, names them; `None` when it does not, as nothing is guessed.
fn kill_args(config: &Config, help: &str, pid: u32) -> Option<(Vec<String>, String)> {
    let pid = pid.to_string();
    if !config.kill.is_empty() && !config.yes.is_empty() {
        let args = config.kill.iter().map(|a| a.replace("{pid}", &pid));
        return Some((args.collect(), config.yes.clone()));
    }
    let yes = "--yes";
    help.split(|c: char| c.is_whitespace() || c == ',')
        .any(|word| word == yes)
        .then_some(())?;
    let kill = "kill".to_owned();
    let args = if help.contains("--pid <PID") || help.contains("--pid [PID") {
        vec![kill, "--pid".to_owned(), pid]
    } else {
        help.lines()
            .any(|line| {
                line.trim_start().starts_with("Usage:")
                    && line.split_whitespace().any(|w| w == "kill")
                    && ["<PID>", "<PIDS>", "[PID]", "[PIDS]"]
                        .iter()
                        .any(|word| line.contains(word))
            })
            .then_some(())?;
        vec![kill, pid]
    };
    Some((args, yes.to_owned()))
}

struct Planned {
    found: Found,
    args: Vec<String>,
    yes: String,
    sheet: String,
}

/// The processes that `plan`, what `kill` wrote without the flag, says would end, a line each;
/// `None` when it does not look like that or `pid` is not among them.
fn ending(plan: &str, pid: u32) -> Option<Vec<String>> {
    let mut lines = plan.lines();
    if lines.next()?.trim_end() != "Will end:" {
        return None;
    }
    let (named, rest): (Vec<&str>, Vec<&str>) = lines
        .filter(|line| !line.trim().is_empty())
        .partition(|line| line.starts_with("  "));
    // After them only that it was not confirmed.
    if rest.len() != 1 {
        return None;
    }
    let pids: Option<Vec<u32>> = named
        .iter()
        .map(|line| line.split_whitespace().next()?.parse().ok())
        .collect();
    pids?
        .contains(&pid)
        .then(|| named.into_iter().map(plain).collect())
}

/// What the sheet asks; `None` when it does not fit whole.
fn sheet_text(found: &Found, ending: &[String]) -> Option<String> {
    let exe = if found.exe.is_empty() {
        "(yolu okunamadı)"
    } else {
        &found.exe
    };
    let laid = |exe: &str| {
        let mut text = format!("Durdurulacak: {} · PID {}\n{exe}", found.name, found.pid);
        if ending.len() > 1 {
            text.push_str(&format!("\nToplam {} süreç kapanacak:", ending.len()));
        }
        for line in ending {
            text.push('\n');
            text.push_str(line);
        }
        crate::mcp::lay_out(&text)
    };
    // A long path loses its middle; its drive and file stay, and nothing else is cut.
    laid(exe).or_else(|| {
        let letters: Vec<char> = exe.chars().collect();
        let start = letters.len().checked_sub(40)?.max(3);
        let head: String = letters[..3].iter().collect();
        let tail: String = letters[start..].iter().collect();
        laid(&format!("{head}…{tail}"))
    })
}

/// Finds the process and has Lychnos tell what stopping it would do.
fn plan(config: &Config, target: &Target) -> Result<Planned, String> {
    installed(config)?;
    let found = find(config, target)?;
    if let Some(why) = protected(&found) {
        return Err(why.to_owned());
    }
    let (_, help) = exec(config, &["kill".to_owned(), "--help".to_owned()])?;
    let (args, yes) = kill_args(config, &help, found.pid).ok_or(
        "lychnos-cli kill'in kullanımını tanıyamadım; lychnos.json'a \"kill\" ve \"yes\" yaz.",
    )?;
    // Without the flag it only says what it would do and asks, which no input answers.
    let (code, said) = exec(config, &args)?;
    if code != Some(NOT_CONFIRMED) {
        return Err(format!("Lychnos planını söylemedi: {}", tell(&said)));
    }
    let ending = ending(&said, found.pid).ok_or("Lychnos'un planını tanıyamadım; durdurmadım.")?;
    let sheet = sheet_text(&found, &ending)
        .ok_or("Lychnos'un planı onay ekranına sığmıyor; Lychnos'tan durdur.")?;
    Ok(Planned {
        found,
        args,
        yes,
        sheet,
    })
}

fn ask(turn: u64, config: Config, planned: Planned) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(move || {
        if live(turn) {
            show_sheet(turn, config, planned);
        }
    });
}

/// Main thread.
fn show_sheet(turn: u64, config: Config, planned: Planned) {
    let text = planned.sheet.clone();
    let answered = move |yes| decided(yes, turn, config, planned);
    if !crate::mcp::confirm(&text, move || live(turn), answered) {
        voice::show(NyxState::Error, "Onay gösterilemedi; durdurmadım.", true);
    }
}

/// The sheet is gone, with a yes or not. No task goes on after a no, so its end is told here.
fn decided(yes: bool, turn: u64, config: Config, planned: Planned) {
    if !live(turn) {
        return;
    }
    let request = voice::why::current();
    if !yes {
        voice::why::over(request, NyxState::Error, "Onaylanmadı; durdurmadım.");
        return voice::show(NyxState::Happy, "Onaylanmadı; durdurmadım.", true);
    }
    spawn(move || {
        let said = stop(&config, planned);
        // Fails only while the app quits.
        let _ = slint::invoke_from_event_loop(move || stopped(request, said));
    });
}

/// What was done is told even if something else was said meanwhile, but is not that one's result.
fn stopped(request: u64, said: Result<String, String>) {
    let (state, line) = match said {
        Ok(line) => (NyxState::Happy, line),
        Err(why) => (NyxState::Error, why),
    };
    voice::why::over(request, state, &line);
    voice::why::aside(|| voice::show(state, &line, true));
}

fn stop(config: &Config, mut planned: Planned) -> Result<String, String> {
    let Found { pid, name, .. } = planned.found.clone();
    let now = processes().into_iter().find(|p| p.pid == pid);
    if !same(&planned.found, now) {
        return Err(format!(
            "{name} (PID {pid}) artık o süreç değil; durdurmadım."
        ));
    }
    // shortcut: `kill` takes no start time, so the number could pass to another process between here
    // and its own look; hand it the start time once it takes one.
    planned.args.push(planned.yes);
    match exec(config, &planned.args)? {
        (Some(0), _) => Ok(format!("{name} (PID {pid}) durduruldu.")),
        (_, said) => Err(format!("Lychnos durduramadı: {}", tell(&said))),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, Write};

    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn a_process_not_stopped_is_the_reason_of_its_own_request() {
        let why = || {
            voice::show(NyxState::Idle, "", false);
            voice::tests::shown();
            voice::typed("neden yapmadın", false).unwrap();
            voice::tests::shown().concat()
        };
        voice::tests::reset();
        voice::why::begin();
        let request = voice::why::current();
        voice::why::begin();
        stopped(request, Err("Lychnos durduramadı.".into()));
        assert!(why().contains("henüz bilmiyorum"), "another is under way");
        voice::why::note(voice::why::Why::Done);
        stopped(request, Err("Lychnos durduramadı.".into()));
        assert_eq!(why(), "Çünkü olmadı: Lychnos durduramadı.");
    }

    /// A fake `lychnos-cli mcp`, when started as one; nothing in a test run.
    #[test]
    fn fake() {
        let Some(mode) = std::env::args().find_map(|a| a.strip_prefix("mode=").map(str::to_owned))
        else {
            return;
        };
        let mut out = std::io::stdout();
        for line in std::io::stdin().lock().lines() {
            let ask: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let result = match ask["method"].as_str() {
                Some("server/discover") => json!({
                    "supportedVersions": ["2026-07-28"], "capabilities": {"tools": {}}
                }),
                Some("tools/list") => {
                    let mut schema = json!({"type": "object", "properties": {}});
                    if mode == "required" {
                        schema["required"] = json!(["surprise"]);
                    }
                    json!({"tools": [{"name": "list_ports", "inputSchema": schema}]})
                }
                Some("tools/call") => {
                    assert_eq!(ask["params"]["arguments"], json!({}));
                    assert_eq!(ask["params"]["name"], "list_ports");
                    // Plain text for a reader, as the server writes it; its columns are made up.
                    let ports = "PORT   PID    NAME\n3000   4321   node.exe\n8080   99     x.exe";
                    json!({"content": [{"type": "text", "text": ports}]})
                }
                _ => continue,
            };
            writeln!(
                out,
                "\n{}",
                json!({"jsonrpc": "2.0", "id": ask["id"], "result": result})
            )
            .unwrap();
            out.flush().unwrap();
        }
        std::process::exit(0);
    }

    fn fake_config(mode: &str) -> Config {
        Config {
            path: std::env::current_exe()
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned(),
            args: [
                "--exact",
                "lychnos::tests::fake",
                "--nocapture",
                &format!("mode={mode}"),
            ]
            .map(str::to_owned)
            .to_vec(),
            ..Config::default()
        }
    }

    #[test]
    fn a_question_is_answered_from_the_tool_of_the_server() {
        let text = query(&fake_config("ok"), Query::Ports).unwrap();
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(text.lines().nth(1).unwrap().contains("node.exe"), "{text}");
    }

    #[test]
    fn a_tool_that_is_missing_or_wants_arguments_is_not_guessed_at() {
        assert!(
            query(&fake_config("ok"), Query::Orphans)
                .unwrap_err()
                .contains("find_orphans")
        );
        assert!(
            query(&fake_config("required"), Query::Ports)
                .unwrap_err()
                .contains("argüman")
        );
    }

    #[test]
    fn a_shell_in_lychnos_s_place_is_never_started() {
        let windows = std::env::var("SystemRoot").unwrap();
        let config = Config {
            path: format!(r"{windows}\System32\cmd.exe"),
            ..Config::default()
        };
        for why in [
            query(&config, Query::Ports),
            exec(&config, &[]).map(|_| String::new()),
        ] {
            assert!(why.unwrap_err().contains("lychnos.json"));
        }
    }

    #[test]
    fn a_missing_lychnos_is_said_plainly() {
        for path in ["", r"C:\yok\lychnos-cli.exe"] {
            let config = Config {
                path: path.to_owned(),
                ..Config::default()
            };
            let why = query(&config, Query::Ports).unwrap_err();
            assert!(
                why.contains("Lychnos") && why.contains("lychnos.json"),
                "{why}"
            );
        }
    }

    #[test]
    fn a_sentence_is_told_from_the_others() {
        use Target::{Name, Pid, Port};
        for (said, wish) in [
            ("neler çalışıyor", Wish::Ask(Query::Overview)),
            (
                "Hey Nyx, çalışan süreçler neler?",
                Wish::Ask(Query::Overview),
            ),
            ("hangi projeler çalışıyor", Wish::Ask(Query::Projects)),
            ("hangi portlar kullanımda", Wish::Ask(Query::Ports)),
            ("sahipsiz süreçler hangileri", Wish::Ask(Query::Orphans)),
            ("sahipsiz süreçleri göster", Wish::Ask(Query::Orphans)),
            ("4321 numaralı süreci durdur", Wish::Stop(Pid(4321))),
            ("4321 numaralı işlemi sonlandır", Wish::Stop(Pid(4321))),
            ("3000 portundaki süreci durdur", Wish::Stop(Port(3000))),
            ("3000 portunu kullanan süreci kapat", Wish::Stop(Port(3000))),
            ("node sürecini durdur", Wish::Stop(Name("node".into()))),
            ("node.exe sürecini durdur", Wish::Stop(Name("node".into()))),
            ("node adlı süreci kapat", Wish::Stop(Name("node".into()))),
        ] {
            assert_eq!(parse(said), Some(wish), "{said}");
        }
        for said in [
            "",
            "chrome'u kapat",
            "müziği durdur",
            "süreci durdur",
            "onu durdur",
            "4321 numaralı süreci durdurma",
            "70000 portundaki süreci durdur",
            "süreç yönetimi nedir",
        ] {
            assert_eq!(parse(said), None, "{said}");
        }
    }

    #[test]
    fn no_rule_takes_these_sentences_already() {
        for said in [
            "neler çalışıyor",
            "hangi portlar kullanımda",
            "node sürecini durdur",
            "3000 portundaki süreci kapat",
        ] {
            let (_, ruled) = crate::voice::rules(said);
            assert!(!matches!(ruled, Some(Ok(_))), "{said}: {ruled:?}");
        }
    }

    #[test]
    fn a_port_finds_its_process_whatever_the_result_is_wrapped_in() {
        let text = r#"{"result":[{"localPort":"3000","process":{"pid":7}},{"port":8080,"pid":9}]}"#;
        assert_eq!(pid_on(text, 8080), Some(9));
        assert_eq!(pid_on(r#"[{"port":3000,"pid":4321}]"#, 3000), Some(4321));
        assert_eq!(
            pid_on("3000 4321", 3000),
            None,
            "plain text is not guessed at"
        );
        assert_eq!(
            pid_on(r#"[{"port":3000,"pid":1},{"port":3000,"pid":2}]"#, 3000),
            None,
            "two"
        );
    }

    #[test]
    fn a_result_is_told_short_and_plain() {
        let many: Vec<Value> = (0..9)
            .map(|n| json!({"name": format!("p{n}"), "pid": n}))
            .collect();
        let text = tell(&json!({"items": many}).to_string());
        assert!(
            text.contains("p0") && text.contains("4 tane daha") && !text.contains("p7"),
            "{text}"
        );
        assert_eq!(
            tell(r#"{"processes":12,"projects":2}"#),
            "processes: 12\nprojects: 2"
        );
        assert_eq!(tell("a\u{1b}[31m\u{202e}b"), "a [31mb");
        assert_eq!(tell("[]"), "Hiçbir şey yok.");
        assert!(tell(&"x".repeat(5000)).chars().count() <= 401);
    }

    #[test]
    fn the_kill_command_is_learned_from_its_help() {
        let args = |help: &str| kill_args(&Config::default(), help, 42);
        let positional = "Usage: lychnos-cli kill [OPTIONS] <PID>\n  -y, --yes  Do not ask";
        assert_eq!(
            args(positional),
            Some((vec!["kill".into(), "42".into()], "--yes".into()))
        );
        let option = "Usage: lychnos-cli kill --pid <PID>\n  --yes";
        assert_eq!(
            args(option),
            Some((
                vec!["kill".into(), "--pid".into(), "42".into()],
                "--yes".into()
            ))
        );
        for unknown in [
            "",
            "Usage: lychnos-cli kill <PID>",
            "Usage: lychnos-cli kill <NAME>\n --yes",
            "--yesterday <PID>",
        ] {
            assert_eq!(args(unknown), None, "{unknown}");
        }
        let own = Config {
            kill: vec!["stop".into(), "{pid}".into()],
            yes: "-f".into(),
            ..Config::default()
        };
        assert_eq!(
            kill_args(&own, "", 42),
            Some((vec!["stop".into(), "42".into()], "-f".into()))
        );
    }

    fn target(pid: u32, started: u64) -> Found {
        Found {
            pid,
            started,
            name: "node.exe".into(),
            exe: r"C:\node\node.exe".into(),
        }
    }

    #[test]
    fn the_sheet_shows_exactly_which_process() {
        let plan = ["4321 node.exe [site (main)]".to_owned()];
        let text = sheet_text(&target(4321, 5), &plan).unwrap();
        for part in [
            "PID 4321",
            r"C:\node\node.exe",
            "4321 node.exe [site (main)]",
        ] {
            assert!(text.replace('\n', "").contains(part), "{part}: {text}");
        }
        assert!(
            sheet_text(&target(4321, 5), &vec!["1 a.exe".to_owned(); 20]).is_none(),
            "never half shown"
        );
    }

    #[test]
    fn only_the_very_process_shown_is_stopped() {
        assert!(same(&target(1, 5), Some(target(1, 5))));
        assert!(
            !same(&target(1, 5), Some(target(1, 6))),
            "the number went to another"
        );
        assert!(!same(&target(1, 5), None));
    }

    #[test]
    fn nyx_and_windows_itself_are_never_stopped() {
        for pid in [0, 4, std::process::id()] {
            assert!(protected(&target(pid, 1)).is_some(), "{pid}");
        }
        let mut system = target(900, 1);
        system.name = "csrss.exe".into();
        assert!(protected(&system).is_some());
        assert!(protected(&target(900, 1)).is_none());
    }

    #[test]
    fn the_users_sentence_reaches_lychnos_and_a_test_starts_nothing() {
        for said in ["4321 numaralı süreci durdur", "hangi portlar kullanımda"] {
            crate::gate::held();
            crate::voice::typed(said, false).unwrap();
            assert_eq!(crate::gate::held(), ["lychnos"], "{said}");
        }
    }

    #[test]
    fn a_long_plain_answer_keeps_its_first_lines() {
        let many: Vec<String> = (0..20).map(|n| format!("p{n}\u{1b}")).collect();
        let text = tell(&many.join("\n"));
        assert!(text.starts_with("p0\np1"), "{text}");
        assert!(
            text.contains("14 satır daha") && !text.contains("p9"),
            "{text}"
        );
    }

    #[test]
    fn the_pid_is_found_in_the_help_of_the_real_shape() {
        let help = "Usage: lychnos-cli.exe kill [OPTIONS] [PID]\n\nOptions:\n      --yes  Skip";
        assert_eq!(
            kill_args(&Config::default(), help, 7),
            Some((vec!["kill".into(), "7".into()], "--yes".into()))
        );
    }

    #[test]
    fn the_shell_and_its_hosts_are_never_stopped() {
        for name in [
            "explorer.exe",
            "sihost.exe",
            "fontdrvhost.exe",
            "taskhostw.exe",
        ] {
            let mut system = target(900, 1);
            system.name = name.into();
            assert!(protected(&system).is_some(), "{name}");
        }
    }

    #[test]
    fn a_long_path_is_shortened_to_fit_the_sheet() {
        let mut long = target(4321, 5);
        long.exe = format!(
            r"C:\Users\biri\{}\node.exe",
            r"cok-uzun-bir-klasor\".repeat(12)
        );
        let plan = plan_text("  4321 node.exe [site/@site/client (duzelt/uzun-bir-dal-adi)]\n");
        let text = sheet_text(&long, &ending(&plan, 4321).unwrap()).unwrap();
        let joined = text.replace('\n', "");
        for part in [
            "4321",
            r"C:\",
            "…",
            r"\node.exe",
            "(duzelt/uzun-bir-dal-adi)]",
        ] {
            assert!(joined.contains(part), "{part}: {text}");
        }
    }

    #[test]
    fn without_lychnos_only_a_sentence_that_surely_means_it_is_taken() {
        for said in ["neler çalışıyor", "şu an neler çalışıyor"] {
            assert!(wanted(said).is_none(), "{said}");
        }
        for said in [
            "hangi portlar kullanımda",
            "node sürecini durdur",
            "çalışan süreçler neler",
        ] {
            assert!(wanted(said).is_some(), "{said}");
        }
    }

    /// What the real `kill` writes without its flag, about `processes`.
    fn plan_text(processes: &str) -> String {
        format!(
            "Will end:\n{processes}No terminal to ask on. Nothing was ended; pass --yes to confirm.\n"
        )
    }

    #[test]
    fn only_a_plan_of_the_known_shape_is_shown_and_all_it_ends_is_counted() {
        let plan = plan_text("  4321 node.exe [site (main)]\r\n  77 esbuild.exe\r\n");
        let both = ending(&plan, 4321).unwrap();
        assert_eq!(both, ["4321 node.exe [site (main)]", "77 esbuild.exe"]);
        let text = sheet_text(&target(4321, 5), &both).unwrap();
        assert!(text.contains("Toplam 2 süreç") && text.contains("77 esbuild.exe"));
        for unknown in [
            "",
            "No process with pid 4321.\n",
            "Will end:\n  4321 node.exe\n",
            &plan_text(""),
            &plan_text("  99 other.exe\n"),
            &plan_text("  4321 node.exe\nand 3 others\n"),
            &plan_text("  4321 node.exe\n  others\n"),
        ] {
            assert_eq!(ending(unknown, 4321), None, "{unknown}");
        }
    }

    #[test]
    fn a_sheet_without_a_yes_ends_in_a_line_that_leaves_by_itself() {
        let planned = || Planned {
            found: target(4321, 5),
            args: Vec::new(),
            yes: String::new(),
            sheet: "x".into(),
        };
        crate::voice::tests::reset();
        let turn = TURN.load(Ordering::SeqCst);
        // Without an island no sheet can show.
        show_sheet(turn, Config::default(), planned());
        let (state, line) = crate::voice::tests::standing().unwrap();
        assert!(state == NyxState::Error && line.contains("gösterilemedi"));
        // Other tests start sentences of their own, which end this turn.
        let told = (0..100).any(|_| {
            crate::voice::tests::reset();
            let turn = TURN.load(Ordering::SeqCst);
            decided(false, turn, Config::default(), planned());
            crate::voice::tests::standing().is_some_and(|(_, line)| line.contains("durdurmadım"))
        });
        assert!(told);
        crate::voice::tests::reset();
        decided(false, u64::MAX, Config::default(), planned());
        assert_eq!(crate::voice::tests::standing(), None, "a newer sentence's");
    }

    #[test]
    fn the_rows_the_server_left_out_are_counted_too() {
        let row = |n: usize| format!("udp {n} | program.exe pid {n} | 127.0.0.1");
        let mut lines = vec!["53 open ports, those of projects first".to_owned()];
        lines.extend((0..15).map(row));
        lines.push("38 more; use query or limit".to_owned());
        let text = tell(&lines.join("\n"));
        assert!(text.ends_with("… ve 48 satır daha."), "{text}");
        assert!(text.contains(&row(4)) && !text.contains(&row(5)), "{text}");
    }

    #[test]
    fn the_overview_reaches_the_busiest_processes_whole() {
        let root = r"C:\kod\uzun-bir-klasor\site";
        let project = format!("site (main) | CPU 3.1 % | 3.5 GB | 6 processes | {root}");
        let process = "derleyici.exe pid 19812 | CPU 3.1 % | 3.4 GB | site (duzelt/bir-dal)";
        let head = "279 processes, CPU 8.7 %, memory 13.9 GB of 31.7 GB\n\
            3 projects, 80 open ports, 0 suspected orphans";
        let text = overview(&format!(
            "{head}\nBusiest projects:\n{project}\n{project}\n{project}\n\
            Busiest processes:\n{process}\n{process}\n{process}\n{process}\n{process}"
        ));
        assert_eq!(
            text,
            format!(
                "{head}\nBusiest processes:\n{process}\n{process}\n{process}\n… ve 2 satır daha."
            )
        );
        assert!(text.chars().count() <= MAX_TOLD);
    }

    #[test]
    fn a_process_that_is_no_program_is_left_to_the_rest() {
        for said in ["yükleme sürecini durdur", "boşanma sürecini durdur"] {
            assert!(wanted(said).is_none(), "{said}");
        }
        for said in [
            "node sürecini durdur",
            "yok.exe sürecini durdur",
            "yok adlı süreci kapat",
        ] {
            assert!(wanted(said).is_some(), "{said}");
        }
    }
}
