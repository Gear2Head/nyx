//! The command log, off unless the user turns it on: what was heard, which tier mapped it and the
//! actions chosen, one JSON line each in `%LOCALAPPDATA%\GearTech\Nyx\log\commands.jsonl`. No
//! audio and no cloud answer is kept, only why one ended a task ([`fault`]). It feeds a later
//! fine-tune of the local model. A thread of its own writes it, so the UI never waits on the disk.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{OnceLock, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::{
    command::Action,
    ledger::{self, hunt::Mistake},
};

pub mod habits;

/// Past this the file becomes `commands.1.jsonl`, replacing the one before.
const CAP: u64 = 5 << 20;
const FILE: &str = "commands.jsonl";
const OLD: &str = "commands.1.jsonl";
/// A failing disk is reported at most this often, not once per command.
const NOTE_EVERY: Duration = Duration::from_secs(60);
/// A transcript longer than this is cut; commands are a few words.
const MAX_TEXT: usize = 500;
/// The most of a model's error kept, in characters.
const MAX_FAULT: usize = 200;
/// How many of the newest commands the Asistan page shows.
pub const SHOWN: usize = 200;
/// How many of the newest corrections are used.
const MAX_LEARNED: usize = 256;
/// How many different sentences that ran are kept to guess from.
const MAX_HISTORY: usize = 200;
/// How long ago a sentence may have been missed to be looked into, in seconds, and how many
/// different ones are.
const MISSED_FOR: u64 = 30 * 86_400;
const MAX_MISSED: usize = 500;
/// The newest commands are read from at most this much of the file's end; a line is under 2 KB.
const TAIL: u64 = 512 * 1024;

/// Who chose the actions: the intent rules, a site name, the local model or a cloud CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Rule,
    Site,
    Qwen,
    Agy,
    Claude,
    /// Nothing mapped the sentence.
    None,
    /// Nothing mapped a sentence the wake word brought, so it was dropped unanswered: most likely
    /// talk that woke Nyx by mistake, not a command.
    Dropped,
    /// The command was not run: Nyx warned first and waits for it to be said again.
    Warned,
    /// Not the user's words: the question Nyx asked about the sentence.
    Question,
    /// Not the user's words: the line Nyx gave up with.
    GaveUp,
}

impl Tier {
    fn name(self) -> &'static str {
        match self {
            Tier::Rule => "rule",
            Tier::Site => "site",
            Tier::Qwen => "qwen",
            Tier::Agy => "agy",
            Tier::Claude => "claude",
            Tier::None => "none",
            Tier::Dropped => "dropped",
            Tier::Warned => "warned",
            Tier::Question => "question",
            Tier::GaveUp => "gave_up",
        }
    }
}

enum Job {
    Line(String),
    Clear,
    /// The user's own command for the entry heard at `time` as `text`.
    Fix {
        time: u64,
        text: String,
        fixed: String,
    },
    /// Reads the corrections for [`learned`] and the sentences for [`history`].
    Learn,
    /// Reads the newest commands in order with the writes, so a clear or a new line is seen.
    Read,
    /// Reads the habits for the look with this number.
    Habits(u64),
    /// Looks for what the user's mistakes may have been, for the look with this number.
    Mistakes {
        look: u64,
        /// Whether the log is on; it is not read otherwise.
        log: bool,
        mistakes: Vec<Mistake>,
        meant: Vec<(String, String)>,
    },
}

/// One logged command, as the Asistan page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub time: u64,
    pub text: String,
    pub tier: String,
    pub actions: Vec<String>,
    /// The command the user wrote in for a wrong entry, for the fine-tune.
    pub fixed: String,
}

/// The page's name for a tier, as it is written in the file.
pub fn tier_label(tier: &str) -> &str {
    match tier {
        "rule" => "Kural",
        "site" => "Site",
        "qwen" => "Yerel model",
        "agy" => "agy",
        "claude" => "Claude",
        "none" => "Anlaşılmadı",
        "dropped" => "Yok sayıldı",
        "warned" => "Uyarıldı, çalışmadı",
        "question" => "Nyx'in sorusu",
        "gave_up" => "Nyx vazgeçti",
        other => other,
    }
}

/// How long ago `time` was at `now`, both in Unix seconds.
pub fn age(now: u64, time: u64) -> String {
    let secs = now.saturating_sub(time);
    match secs {
        0..60 => "az önce".to_owned(),
        60..3600 => format!("{} dk önce", secs / 60),
        3600..86_400 => format!("{} sa önce", secs / 3600),
        _ => format!("{} gün önce", secs / 86_400),
    }
}

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    /// What the user wrote with "Düzelt", by the normalised words it was heard as.
    static LEARNED: RefCell<HashMap<String, String>> = RefCell::default();
    /// The sentences that ran a command and how often, the newest first.
    static HISTORY: RefCell<Vec<(String, u32)>> = RefCell::default();
    /// The correction the latest sentence was taken as, and what was heard.
    static TAKEN: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
    /// Every sentence handed to [`record`] on this thread, so tests can see what reaches it.
    #[cfg(test)]
    static RECORDED: std::cell::RefCell<Vec<(String, Tier)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The lines for the file, as [`RECORDED`].
    #[cfg(test)]
    static WRITTEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The lines [`record`] wrote on this thread, taken; none while the log is off.
#[cfg(test)]
pub fn written() -> Vec<String> {
    WRITTEN.take()
}

/// The sentences handed to [`record`] on this thread, taken.
#[cfg(test)]
pub fn recorded() -> Vec<(String, Tier)> {
    RECORDED.take()
}

static WRITER: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();

/// `%LOCALAPPDATA%\GearTech\Nyx\log`.
pub fn folder() -> Result<PathBuf, String> {
    nyx_voice::local_app_data()
        .map(|local| local.join(r"GearTech\Nyx\log"))
        .map_err(|e| e.to_string())
}

/// Turning the log off forgets the corrections and the history; [`learn`] reads them when it is on.
pub fn set_on(on: bool) {
    ON.set(on);
    if !on {
        LEARNED.take();
        HISTORY.take();
        crate::voice::habit::forget();
    }
}

/// Reads the corrections off the UI thread, while the log is on.
pub fn learn() {
    if on() {
        send(Job::Learn);
    }
}

/// Reads what [`crate::voice::habit`] offers a routine for off the UI thread.
pub fn look_for_habits(look: u64) {
    send(Job::Habits(look));
}

/// Looks off the UI thread for what these `mistakes`, and while the log is on those in it, may have
/// been; see [`ledger::hunt`]. Whether it began.
pub fn look_for_mistakes(look: u64, mistakes: Vec<Mistake>, meant: Vec<(String, String)>) -> bool {
    send(Job::Mistakes {
        look,
        log: on(),
        mistakes,
        meant,
    })
}

/// The corrections were read, or are gone after a clear.
fn keep_learned(corrections: HashMap<String, String>) {
    if on() {
        LEARNED.set(corrections);
    }
}

/// [`keep_learned`] for the sentences that ran.
fn keep_history(past: Vec<(String, u32)>) {
    if on() {
        HISTORY.set(past);
    }
}

/// The sentences that ran a command and how often, the newest first; none while the log is off.
pub fn history() -> Vec<(String, u32)> {
    HISTORY.with_borrow(Clone::clone)
}

/// Whether a sentence may be kept to guess from: not hidden, hers or one with a password.
fn recallable(text: &str) -> bool {
    !nyx_intent::normalize(text).is_empty()
        && text != SECRET
        && !crate::kubra::named(text)
        && !nyx_memory::looks_secret(text)
}

/// Counts `text`, which ran just now, among [`history`].
fn remember(text: &str) {
    let text: String = text.trim().chars().take(MAX_TEXT).collect();
    if !on() || !recallable(&text) {
        return;
    }
    let key = nyx_intent::normalize(&text);
    HISTORY.with_borrow_mut(|all| {
        let at = all
            .iter()
            .position(|(t, _)| nyx_intent::normalize(t) == key);
        let runs = at.map_or(0, |at| all.remove(at).1);
        all.insert(0, (text, runs.saturating_add(1)));
        all.truncate(MAX_HISTORY);
    });
}

/// What `text` is taken for: what the user wrote with "Düzelt", or else a proposal of the ledger's
/// they agreed to.
pub fn taken_for(text: &str) -> Option<String> {
    let heard = nyx_intent::normalize(text);
    LEARNED
        .with_borrow(|all| all.get(&heard).cloned())
        .or_else(|| ledger::learned(&heard))
}

/// What was heard, when `text` is only what the latest sentence was taken for.
pub fn as_heard(text: &str) -> String {
    let heard = TAKEN.with_borrow(|taken| {
        let (fixed, heard) = taken.as_ref()?;
        (fixed == text).then(|| heard.clone())
    });
    heard.unwrap_or_else(|| text.to_owned())
}

/// What the user wrote as the right command for exactly these words, whatever their case and
/// punctuation, or agreed to on the ledger's page; `None` for any others. Until the next sentence or answer
/// [`record`] writes `text` for it, as only what was heard can be corrected again.
pub fn learned(text: &str) -> Option<String> {
    let fixed = taken_for(text);
    TAKEN.set(fixed.clone().map(|fixed| (fixed, text.to_owned())));
    fixed
}

/// From here on [`record`] writes every sentence as it is given.
pub fn answered() {
    TAKEN.set(None);
}

/// Turns the log on with these corrections.
#[cfg(test)]
pub fn teach(corrections: &[(&str, &str)]) {
    ON.set(true);
    LEARNED.set(
        corrections
            .iter()
            .filter_map(|(text, fixed)| correction(text, fixed))
            .collect(),
    );
}

pub fn on() -> bool {
    ON.get()
}

/// Logs one routed Nyx command, or Nyx's question or give-up line about it, while the log is on.
/// Only `respond`, `follow_up` and the answers to their sentences call it, never the raw utterance
/// events, so nothing said to Kübra or as her code is written.
pub fn record(text: &str, tier: Tier, actions: &[Action]) {
    let heard = crate::english::original(&as_heard(text));
    let text = heard.as_str();
    #[cfg(test)]
    RECORDED.with_borrow_mut(|seen| seen.push((text.to_owned(), tier)));
    // A talk's answer or a translation is logged with no action and ran nothing.
    if ran_a_command(tier.name()) && !actions.is_empty() {
        remember(text);
        if let [action] = actions {
            crate::voice::habit::said(action, now());
        }
        crate::usage::command(actions);
        if tier == Tier::Qwen {
            crate::usage::model(false);
        }
    }
    let line = line(on(), false, text, tier, actions, now());
    #[cfg(test)]
    WRITTEN.with_borrow_mut(|lines| lines.extend(line.clone()));
    if let Some(line) = line
        && send(Job::Line(line))
    {
        crate::shell::command_logged();
    }
}

/// Logs why a cloud model's answer ended a task, while the log is on; main thread. The line has no
/// `text`, so the Asistan page and its corrections pass over it.
pub fn fault(tier: Tier, why: &str) {
    if let Some(line) = fault_line(on(), tier, why, now()) {
        send(Job::Line(line));
    }
}

fn fault_line(on: bool, tier: Tier, why: &str, time: u64) -> Option<String> {
    let why: String = why.trim().chars().take(MAX_FAULT).collect();
    on.then(|| serde_json::json!({"time": time, "tier": tier.name(), "error": why}).to_string())
}

/// Deletes the log, its older half and the corrections in them.
pub fn clear() {
    LEARNED.take();
    HISTORY.take();
    crate::voice::habit::forget();
    ledger::log_deleted();
    send(Job::Clear);
}

/// Keeps `fixed` as the right command for the entry heard at `time` as `text`; an empty one
/// takes a correction back. Answers why it was refused, if it was.
pub fn fix(time: u64, text: &str, fixed: &str) -> Result<(), &'static str> {
    let fixed = fixed.trim();
    if fixed.chars().count() > MAX_TEXT {
        return Err("Düzeltme çok uzun.");
    }
    if fixed.chars().any(char::is_control) {
        return Err("Düzeltme tek satır olmalı.");
    }
    let job = Job::Fix {
        time,
        text: text.to_owned(),
        fixed: fixed.to_owned(),
    };
    if send(job) {
        Ok(())
    } else {
        Err("Komut kaydı yazılamadı.")
    }
}

/// Reads the newest commands off the UI thread and hands them to the hub window.
pub fn load() {
    if !send(Job::Read) {
        crate::shell::command_log_read(Err("klasör ya da yazıcı yok".into()));
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Written instead of a sentence that seems to hold a password or a code.
const SECRET: &str = "(gizli)";

/// The JSON line for one command, or `None` while the log is off or the sentence was for Kübra
/// or her security code (`private`), which the kubra crate audits on its own, without text.
fn line(
    on: bool,
    private: bool,
    text: &str,
    tier: Tier,
    actions: &[Action],
    time: u64,
) -> Option<String> {
    if !on || private {
        return None;
    }
    // What the memory refuses as a credential is not written here either.
    let secret = crate::cloud::secret(text);
    let text: String = if secret { SECRET } else { text.trim() }
        .chars()
        .take(MAX_TEXT)
        .collect();
    let actions: Vec<String> = if secret { &[] } else { actions }
        .iter()
        .map(|a| format!("{a:?}"))
        .collect();
    Some(
        serde_json::json!({
            "time": time,
            "text": text,
            "tier": tier.name(),
            "actions": actions,
        })
        .to_string(),
    )
}

/// Whether `job` was queued. A test build drops it, so no test reads or changes the user's log.
fn send(job: Job) -> bool {
    if cfg!(test) {
        return true;
    }
    let writer = WRITER.get_or_init(|| {
        let dir = folder().ok()?;
        let (jobs, inbox) = mpsc::channel();
        std::thread::Builder::new()
            .name("nyx-command-log".into())
            .spawn(move || {
                let mut noted: Option<Instant> = None;
                for job in inbox {
                    let result = match job {
                        Job::Line(line) => append(&dir, &line, CAP),
                        Job::Clear => {
                            // After it, so corrections being read just before do not come back.
                            let _ = slint::invoke_from_event_loop(|| {
                                keep_learned(HashMap::new());
                                keep_history(Vec::new());
                                // One was written while this waited its turn.
                                ledger::log_deleted();
                            });
                            remove(&dir)
                        }
                        Job::Learn => corrections(&dir).and_then(|all| {
                            let past = sentences(&dir)?;
                            let _ = slint::invoke_from_event_loop(move || {
                                keep_learned(all);
                                keep_history(past);
                            });
                            Ok(())
                        }),
                        Job::Habits(look) => habits::read(&dir, now()).map(|past| {
                            let _ = slint::invoke_from_event_loop(move || {
                                crate::voice::habit::looked(look, past);
                            });
                        }),
                        Job::Mistakes {
                            look,
                            log,
                            mut mistakes,
                            meant,
                        } => {
                            // Shown on the ledger's page, not as a disk failure elsewhere.
                            let read = if log {
                                missed(&dir, now()).and_then(|more| {
                                    mistakes.extend(more);
                                    sentences(&dir)
                                })
                            } else {
                                Ok(Vec::new())
                            };
                            let found = read
                                .map(|past| ledger::hunt::find(mistakes, &meant, past))
                                .map_err(|e| format!("komut kaydı okunamadı ({e})."));
                            let _ = slint::invoke_from_event_loop(move || {
                                ledger::found(look, found);
                            });
                            Ok(())
                        }
                        Job::Fix { time, text, fixed } => {
                            // Shown on the log page itself, not as a disk failure elsewhere.
                            let note = amend(&dir, time, &text, &fixed)
                                .err()
                                .map(|e| format!("Düzeltme kaydedilemedi: {e}"));
                            let _ = slint::invoke_from_event_loop(move || {
                                if note.is_none() {
                                    ledger::corrected(&text, &fixed);
                                }
                                crate::shell::command_fixed(note);
                                learn();
                            });
                            Ok(())
                        }
                        Job::Read => {
                            let read = recent(&dir, SHOWN).map_err(|e| e.to_string());
                            let _ = slint::invoke_from_event_loop(move || {
                                crate::shell::command_log_read(read);
                            });
                            Ok(())
                        }
                    };
                    if let Err(e) = result
                        && noted.is_none_or(|at| at.elapsed() >= NOTE_EVERY)
                    {
                        noted = Some(Instant::now());
                        failed(e.to_string());
                    }
                }
            })
            .ok()?;
        Some(jobs)
    });
    match writer {
        // The thread only ends with the process.
        Some(writer) => writer.send(job).is_ok(),
        None => {
            failed("klasör ya da yazıcı yok".into());
            false
        }
    }
}

/// Shows on the settings page why the log was not written.
fn failed(why: String) {
    let _ = slint::invoke_from_event_loop(move || {
        crate::voice::noted(format!("Komut kaydı yazılamadı: {why}"));
    });
}

/// Appends `line`; a file that would pass `cap` first becomes the older half.
fn append(dir: &Path, line: &str, cap: u64) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let file = dir.join(FILE);
    let size = fs::metadata(&file).map_or(0, |m| m.len());
    if size > 0 && size + line.len() as u64 + 1 > cap && fs::rename(&file, dir.join(OLD)).is_err() {
        // The older half is open elsewhere, such as in an editor: drop this half instead, or
        // every later line would fail on a file past its cap.
        OpenOptions::new().write(true).truncate(true).open(&file)?;
    }
    let mut out = OpenOptions::new().create(true).append(true).open(&file)?;
    out.write_all(format!("{line}\n").as_bytes())
}

/// The newest `max` commands, newest first, from the end of the current file; lines that do not
/// parse are skipped.
fn recent(dir: &Path, max: usize) -> io::Result<Vec<Entry>> {
    let mut file = match File::open(dir.join(FILE)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        file => file?,
    };
    let mut entries = tail(&mut file, max)?;
    // Just after a rotation the older half still holds the newest of the rest.
    if entries.len() < max
        && let Ok(mut old) = File::open(dir.join(OLD))
    {
        entries.extend(tail(&mut old, max - entries.len())?);
    }
    Ok(entries)
}

/// The newest `max` commands of `file`, newest first, from its last [`TAIL`] bytes.
fn tail(file: &mut File, max: usize) -> io::Result<Vec<Entry>> {
    let start = file.metadata()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(TAIL).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    if start > 0 {
        // Begins inside a line.
        lines.next();
    }
    Ok(lines.rev().filter_map(entry).take(max).collect())
}

fn entry(line: &str) -> Option<Entry> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    Some(Entry {
        time: value["time"].as_u64()?,
        text: value["text"].as_str()?.to_owned(),
        tier: value["tier"].as_str()?.to_owned(),
        actions: value["actions"]
            .as_array()?
            .iter()
            .filter_map(|a| a.as_str().map(str::to_owned))
            .collect(),
        fixed: value["fixed"].as_str().unwrap_or_default().to_owned(),
    })
}

/// The sentences of the last [`MISSED_FOR`] seconds that nothing mapped and the user has not
/// corrected, of both files, each with how often.
fn missed(dir: &Path, now: u64) -> io::Result<Vec<Mistake>> {
    let mut all: Vec<Mistake> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for name in [FILE, OLD] {
        let file = match File::open(dir.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            file => file?,
        };
        let mut bytes = Vec::new();
        file.take(2 * CAP).read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        for entry in text.lines().rev().filter_map(entry) {
            if ![Tier::None.name(), Tier::Dropped.name()].contains(&entry.tier.as_str())
                || !entry.fixed.is_empty()
                || now.saturating_sub(entry.time) > MISSED_FOR
                || !recallable(&entry.text)
            {
                continue;
            }
            let key = nyx_intent::normalize(&entry.text);
            match at.get(&key) {
                Some(&i) => all[i].times = all[i].times.saturating_add(1),
                None if all.len() < MAX_MISSED => {
                    at.insert(key, all.len());
                    all.push(Mistake {
                        text: entry.text,
                        times: 1,
                    });
                }
                None => {}
            }
        }
    }
    Ok(all)
}

/// The normalised words and the command written for them; `None` for what must not be used: Nyx's
/// own lines, hidden text, a sentence for Kübra or one with a password.
pub fn correction(text: &str, fixed: &str) -> Option<(String, String)> {
    let (heard, meant) = (nyx_intent::normalize(text), nyx_intent::normalize(fixed));
    let odd = heard.is_empty() || meant.is_empty() || heard == meant || text == SECRET;
    let private = crate::kubra::named(text)
        || crate::kubra::named(fixed)
        || nyx_memory::looks_secret(fixed)
        || nyx_clip::holds_key(fixed);
    (!odd && !private).then(|| (heard, fixed.trim().to_owned()))
}

/// The newest [`MAX_LEARNED`] corrections of both files; for the same words the newest counts.
fn corrections(dir: &Path) -> io::Result<HashMap<String, String>> {
    let mut all = HashMap::new();
    for name in [FILE, OLD] {
        let file = match File::open(dir.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            file => file?,
        };
        let mut bytes = Vec::new();
        // `append` keeps a file under its cap.
        file.take(2 * CAP).read_to_end(&mut bytes)?;
        for entry in String::from_utf8_lossy(&bytes)
            .lines()
            .rev()
            .filter_map(entry)
        {
            if all.len() >= MAX_LEARNED {
                return Ok(all);
            }
            let hers = [Tier::Question.name(), Tier::GaveUp.name()];
            if !hers.contains(&entry.tier.as_str())
                && let Some((heard, meant)) = correction(&entry.text, &entry.fixed)
            {
                all.entry(heard).or_insert(meant);
            }
        }
    }
    Ok(all)
}

/// Whether a line of this tier is the user's sentence that a command came of.
fn ran_a_command(tier: &str) -> bool {
    [Tier::Rule, Tier::Site, Tier::Qwen, Tier::Agy, Tier::Claude]
        .iter()
        .any(|t| t.name() == tier)
}

/// The newest [`MAX_HISTORY`] sentences of both files that ran a command, the newest first, each
/// with how often it did.
fn sentences(dir: &Path) -> io::Result<Vec<(String, u32)>> {
    let mut all: Vec<(String, u32)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for name in [FILE, OLD] {
        let file = match File::open(dir.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            file => file?,
        };
        let mut bytes = Vec::new();
        file.take(2 * CAP).read_to_end(&mut bytes)?;
        for entry in String::from_utf8_lossy(&bytes)
            .lines()
            .rev()
            .filter_map(entry)
        {
            if !ran_a_command(&entry.tier)
                || entry.actions.is_empty()
                || entry.text.chars().count() > MAX_TEXT
                || !recallable(&entry.text)
            {
                continue;
            }
            match at.get(&nyx_intent::normalize(&entry.text)) {
                Some(&i) => all[i].1 = all[i].1.saturating_add(1),
                None if all.len() < MAX_HISTORY => {
                    at.insert(nyx_intent::normalize(&entry.text), all.len());
                    all.push((entry.text, 1));
                }
                None => {}
            }
        }
    }
    Ok(all)
}

/// Writes `fixed` into the newest entry heard at `time` as `text`, in the current file or the
/// older half; an empty `fixed` removes the correction.
fn amend(dir: &Path, time: u64, text: &str, fixed: &str) -> io::Result<()> {
    for name in [FILE, OLD] {
        let path = dir.join(name);
        let size = match fs::metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            meta => meta?.len(),
        };
        // `append` keeps a file under its cap; one far past it is not ours to rewrite.
        if size > 2 * CAP {
            return Err(io::Error::other("kayıt dosyası beklenenden büyük"));
        }
        let mut lines: Vec<String> = fs::read_to_string(&path)?
            .lines()
            .map(str::to_owned)
            .collect();
        let found = lines.iter_mut().rev().find_map(|line| {
            let mut value: serde_json::Value = serde_json::from_str(line).ok()?;
            let same = value["time"].as_u64() == Some(time) && value["text"].as_str() == Some(text);
            let entry = value.as_object_mut().filter(|_| same)?;
            if fixed.is_empty() {
                entry.remove("fixed");
            } else {
                entry.insert("fixed".into(), fixed.into());
            }
            *line = value.to_string();
            Some(())
        });
        if found.is_some() {
            let new = dir.join(format!("{name}.new"));
            let written = File::create(&new)
                .and_then(|mut file| {
                    file.write_all((lines.join("\n") + "\n").as_bytes())?;
                    // Else a power cut could leave an empty file in place of every entry.
                    file.sync_all()
                })
                .and_then(|()| fs::rename(&new, path));
            if written.is_err() {
                let _ = fs::remove_file(&new);
            }
            return written;
        }
    }
    Err(io::Error::other("düzeltilecek komut kayıtta yok"))
}

fn remove(dir: &Path) -> io::Result<()> {
    for name in [FILE, OLD] {
        match fs::remove_file(dir.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_ran_is_kept_to_guess_from() {
        let dir = std::env::temp_dir().join(format!("nyx-command-past-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let ran = [Action::Power(true)];
        for (text, tier, actions) in [
            ("ışıkları aç", Tier::Rule, &ran[..]),
            ("Işıkları aç.", Tier::Qwen, &ran),
            ("nasılsın", Tier::Qwen, &[]),
            ("ışığı kapa", Tier::None, &ran),
            ("ışık yap", Tier::Question, &ran),
            ("kübra ışığı aç", Tier::Rule, &ran),
            ("kedi1234 wifi şifresi", Tier::Agy, &ran),
        ] {
            let line = line(true, false, text, tier, actions, 1).expect("on");
            append(&dir, &line, CAP).expect("written");
        }
        assert_eq!(
            sentences(&dir).expect("read"),
            [("Işıkları aç.".to_owned(), 2)]
        );
        fs::remove_dir_all(&dir).expect("removed");

        ON.set(true);
        record("saat kaç", Tier::Rule, &ran);
        record("ışıkları aç", Tier::Rule, &ran);
        record("Saat kaç?", Tier::Rule, &ran);
        record("zırva", Tier::None, &[]);
        record("kübra ışığı aç", Tier::Rule, &ran);
        let past = history();
        assert_eq!(
            past,
            [("Saat kaç?".to_owned(), 2), ("ışıkları aç".to_owned(), 1)]
        );
        set_on(false);
        assert!(history().is_empty());
        recorded();
    }

    #[test]
    fn a_credential_is_not_written() {
        let search = [Action::Playlist("kedi1234".into())];
        let line = line(true, false, "kedi1234 wifi şifresi", Tier::Agy, &search, 5).unwrap();
        assert!(
            line.contains(SECRET) && !line.contains("kedi1234"),
            "{line}"
        );
    }

    #[test]
    fn nothing_is_written_while_off() {
        assert_eq!(line(false, false, "ışığı aç", Tier::Rule, &[], 1), None);
        set_on(false);
        assert!(!on());
    }

    #[test]
    fn kubra_requests_and_codes_are_never_logged() {
        for tier in [Tier::Rule, Tier::Qwen, Tier::None] {
            assert_eq!(
                line(true, true, "kübra kod dört iki", tier, &[Action::Time], 1),
                None
            );
        }
    }

    #[test]
    fn a_line_holds_the_text_tier_and_actions() {
        let got = line(
            true,
            false,
            "  youtube'da lofi aç ",
            Tier::Qwen,
            &[Action::Power(true), Action::Volume(-10)],
            1_700_000_000,
        )
        .expect("on");
        let value: serde_json::Value = serde_json::from_str(&got).expect("json");
        assert_eq!(value["time"], 1_700_000_000);
        assert_eq!(value["text"], "youtube'da lofi aç");
        assert_eq!(value["tier"], "qwen");
        assert_eq!(value["actions"][0], "Power(true)");
        assert_eq!(value["actions"][1], "Volume(-10)");
        assert!(!got.contains('\n'));
        let none = line(true, false, &"a".repeat(2000), Tier::None, &[], 0).expect("on");
        let value: serde_json::Value = serde_json::from_str(&none).expect("json");
        assert_eq!(value["text"].as_str().map(str::len), Some(MAX_TEXT));
        assert_eq!(value["tier"], "none");
        assert_eq!(value["actions"], serde_json::json!([]));
    }

    #[test]
    fn a_fault_is_one_bounded_line_the_page_skips() {
        assert_eq!(fault_line(false, Tier::Agy, "zaman aşımı", 1), None);
        let got = fault_line(true, Tier::Agy, &format!("a\nb{}", "ç".repeat(900)), 7).expect("on");
        assert!(!got.contains('\n'));
        let value: serde_json::Value = serde_json::from_str(&got).expect("json");
        assert_eq!(value["time"], 7);
        assert_eq!(value["tier"], "agy");
        let error = value["error"].as_str().expect("text");
        assert_eq!(error.chars().count(), MAX_FAULT);
        assert_eq!(entry(&got), None);
    }

    #[test]
    fn the_newest_commands_come_first_and_bad_lines_are_skipped() {
        let dir = std::env::temp_dir().join(format!("nyx-command-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(recent(&dir, 5).expect("no file is empty"), Vec::new());
        for i in 0..4 {
            let line = line(
                true,
                false,
                &format!("komut {i}"),
                Tier::Rule,
                &[Action::Time],
                i,
            )
            .expect("on");
            append(&dir, &line, CAP).expect("append");
        }
        append(&dir, "{not json", CAP).expect("append");
        let got = recent(&dir, 3).expect("read");
        let texts: Vec<&str> = got.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["komut 3", "komut 2", "komut 1"]);
        assert_eq!(got[0].tier, "rule");
        assert_eq!(got[0].actions, ["Time"]);
        assert_eq!(got[0].time, 3);
        // A file past the tail is read from inside a line, which is dropped.
        let long = "x".repeat(MAX_TEXT);
        let many = TAIL as usize / MAX_TEXT + 50;
        for i in 0..many {
            let line = line(true, false, &long, Tier::Qwen, &[], 10 + i as u64).expect("on");
            append(&dir, &line, CAP).expect("append");
        }
        let got = recent(&dir, many).expect("read");
        assert!(
            !got.is_empty() && got.len() < many,
            "read from inside the file"
        );
        assert_eq!(got[0].time, 10 + many as u64 - 1);
        assert!(got.iter().all(|e| e.text == long));
        // After a rotation the older half fills up the rest.
        fs::rename(dir.join(FILE), dir.join(OLD)).expect("rotate");
        let line = line(true, false, "yeni", Tier::Site, &[], 9_999).expect("on");
        append(&dir, &line, CAP).expect("append");
        let got = recent(&dir, 3).expect("read");
        let times: Vec<u64> = got.iter().map(|e| e.time).collect();
        assert_eq!(times, [9_999, 10 + many as u64 - 1, 10 + many as u64 - 2]);
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn a_fix_lands_in_its_own_entry_and_can_be_taken_back() {
        let dir = std::env::temp_dir().join(format!("nyx-command-fix-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(amend(&dir, 1, "x", "y").is_err(), "no file, nothing to fix");
        for (time, text) in [(1, "ışığı aç"), (2, "sesi kıs"), (2, "sesi aç")] {
            let line = line(true, false, text, Tier::None, &[], time).expect("on");
            append(&dir, &line, CAP).expect("append");
        }
        amend(&dir, 2, "sesi kıs", "sesi yüzde yirmi kıs").expect("fix");
        let got = recent(&dir, 5).expect("read");
        let fixes: Vec<&str> = got.iter().map(|e| e.fixed.as_str()).collect();
        assert_eq!(fixes, ["", "sesi yüzde yirmi kıs", ""]);
        assert!(
            amend(&dir, 3, "sesi kıs", "z").is_err(),
            "a wrong time fixes nothing"
        );
        amend(&dir, 2, "sesi kıs", "").expect("take back");
        assert!(
            recent(&dir, 5)
                .expect("read")
                .iter()
                .all(|e| e.fixed.is_empty())
        );
        // An entry in the older half is fixed there.
        fs::rename(dir.join(FILE), dir.join(OLD)).expect("rotate");
        let line = line(true, false, "yeni", Tier::Rule, &[], 9).expect("on");
        append(&dir, &line, CAP).expect("append");
        amend(&dir, 1, "ışığı aç", "lambayı aç").expect("fix old");
        assert_eq!(recent(&dir, 5).expect("read")[3].fixed, "lambayı aç");
        assert_eq!(
            fs::read_dir(&dir).expect("listing").count(),
            2,
            "no temp file is left"
        );
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn corrections_are_read_newest_first_bounded_and_never_a_private_one() {
        let dir = std::env::temp_dir().join(format!("nyx-command-learn-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(corrections(&dir).expect("no file").is_empty());
        let add = |text: &str, tier, fixed: &str| {
            let time = 1;
            let line = line(true, false, text, tier, &[], time).expect("on");
            append(&dir, &line, CAP).expect("append");
            if !fixed.is_empty() {
                amend(&dir, time, text, fixed).expect("fix");
            }
        };
        add("Bulu tut kapat", Tier::None, "ışıkları kapat");
        add("bulu tut, kapat.", Tier::None, "bluetooth'u kapat");
        add("Işıkları aç", Tier::Rule, "");
        add("Sesi aç", Tier::Rule, "sesi aç");
        add("Hangi renk?", Tier::Question, "mavi");
        add("Kübra kapat", Tier::None, "müziği durdur");
        add("Kübo kapat", Tier::None, "Kübra bilgisayarı kapat");
        add("Şifre", Tier::None, "wifi şifresi kedi1234");
        let all = corrections(&dir).expect("read");
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all["bulu tut kapat"], "bluetooth'u kapat");
        for i in 0..MAX_LEARNED + 5 {
            let line = serde_json::json!({
                "time": i, "text": format!("söz {i}"), "tier": "none", "actions": [], "fixed": "dur"
            });
            append(&dir, &line.to_string(), CAP).expect("append");
        }
        let all = corrections(&dir).expect("read");
        assert_eq!(all.len(), MAX_LEARNED);
        assert!(!all.contains_key("söz 4") && !all.contains_key("bulu tut kapat"));
        fs::remove_dir_all(&dir).expect("cleanup");
        // Off or cleared, nothing learned is left.
        teach(&[("Bulu tut", "dur")]);
        assert_eq!(learned("bulu TUT!").as_deref(), Some("dur"));
        assert_eq!(learned("bulu tut kapat"), None, "only the same words");
        set_on(false);
        assert_eq!(learned("bulu tut"), None);
        keep_learned(HashMap::from([("bulu tut".into(), "dur".into())]));
        assert_eq!(learned("bulu tut"), None, "read before it was turned off");
    }

    #[test]
    fn a_fix_is_one_bounded_line() {
        assert_eq!(
            fix(1, "x", &"a".repeat(MAX_TEXT + 1)),
            Err("Düzeltme çok uzun.")
        );
        assert_eq!(fix(1, "x", "a\nb"), Err("Düzeltme tek satır olmalı."));
    }

    #[test]
    fn no_test_reaches_the_users_log() {
        teach(&[("bulu tut", "dur")]);
        record("ışığı aç", Tier::Rule, &[]);
        fault(Tier::Agy, "zaman aşımı");
        assert_eq!(fix(1, "ışığı aç", "lambayı aç"), Ok(()));
        learn();
        load();
        clear();
        // Whatever the other tests of this run did as well.
        assert!(WRITER.get().is_none(), "the writer never starts");
    }

    #[test]
    fn ages_and_tiers_read_turkish() {
        assert_eq!(age(100, 100), "az önce");
        assert_eq!(age(100, 200), "az önce", "a clock set back is not negative");
        assert_eq!(age(3600, 0), "1 sa önce");
        assert_eq!(age(150, 0), "2 dk önce");
        assert_eq!(age(3 * 86_400, 0), "3 gün önce");
        assert_eq!(tier_label("qwen"), "Yerel model");
        assert_eq!(tier_label("dropped"), "Yok sayıldı");
        assert_eq!(tier_label("yeni"), "yeni");
    }

    #[test]
    fn the_log_rotates_once_at_its_cap_and_clears() {
        let dir = std::env::temp_dir().join(format!("nyx-command-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let line = "x".repeat(39);
        for _ in 0..3 {
            append(&dir, &line, 100).expect("append");
        }
        // Two 40-byte lines fit in 100; the third starts a new file.
        assert_eq!(fs::metadata(dir.join(OLD)).expect("old").len(), 80);
        assert_eq!(fs::metadata(dir.join(FILE)).expect("new").len(), 40);
        for _ in 0..3 {
            append(&dir, &line, 100).expect("append");
        }
        // Only one older half is kept.
        assert_eq!(fs::metadata(dir.join(OLD)).expect("old").len(), 80);
        assert_eq!(fs::metadata(dir.join(FILE)).expect("new").len(), 80);
        let names = fs::read_dir(&dir).expect("listing").count();
        assert_eq!(names, 2);
        // An older half that cannot be replaced: the full file starts over instead.
        fs::remove_file(dir.join(OLD)).expect("old");
        fs::create_dir_all(dir.join(OLD).join("held")).expect("blocker");
        append(&dir, &line, 100).expect("truncates instead of failing");
        assert_eq!(fs::metadata(dir.join(FILE)).expect("new").len(), 40);
        fs::remove_dir_all(dir.join(OLD)).expect("blocker");
        remove(&dir).expect("clear");
        assert_eq!(fs::read_dir(&dir).expect("listing").count(), 0);
        remove(&dir).expect("clearing twice is fine");
        fs::remove_dir_all(&dir).expect("cleanup");
    }

    #[test]
    fn a_key_is_no_correction() {
        assert!(correction("ışığı aç", "lambayı aç").is_some());
        let key = format!("şunu yaz (ghp_{})", "a1B2".repeat(9));
        assert_eq!(correction("ışığı aç", &key), None);
    }

    #[test]
    fn mistakes_are_the_recent_misses_nobody_corrected() {
        let dir = std::env::temp_dir().join(format!("nyx-missed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(missed(&dir, 0).unwrap(), []);
        let now = 100 * 86_400;
        let put = |name: &str, lines: &[(u64, &str, &str, &str)]| {
            let lines: Vec<String> = lines
                .iter()
                .map(|(time, text, tier, fixed)| {
                    serde_json::json!({"time": time, "text": text, "tier": tier,
                        "actions": [], "fixed": fixed})
                    .to_string()
                })
                .collect();
            fs::write(dir.join(name), lines.join("\n")).unwrap();
        };
        put(OLD, &[(now - 9, "Sesi aza.", "none", "")]);
        put(
            FILE,
            &[
                (now - MISSED_FOR - 1, "çok eski", "none", ""),
                (now, "sesi aza", "dropped", ""),
                (now, "ışığı kapay", "none", "ışığı kapat"),
                (now, "ışığı kapat", "rule", ""),
                (now, "Tam anlayamadım", "gave_up", ""),
                (now, SECRET, "none", ""),
                (now, "kübra kapat", "none", ""),
            ],
        );
        assert_eq!(
            missed(&dir, now).unwrap(),
            [Mistake {
                text: "sesi aza".into(),
                times: 2
            }]
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
