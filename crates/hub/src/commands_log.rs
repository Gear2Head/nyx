//! The command log, off unless the user turns it on: what was heard, which tier mapped it and the
//! actions chosen, one JSON line each in `%LOCALAPPDATA%\GearTech\Nyx\log\commands.jsonl`. No
//! audio and no cloud answer is kept. It feeds a later fine-tune of the local model. A thread of
//! its own writes it, so the UI never waits on the disk.

use std::{
    cell::Cell,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{OnceLock, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::command::Action;

/// Past this the file becomes `commands.1.jsonl`, replacing the one before.
const CAP: u64 = 5 << 20;
const FILE: &str = "commands.jsonl";
const OLD: &str = "commands.1.jsonl";
/// A failing disk is reported at most this often, not once per command.
const NOTE_EVERY: Duration = Duration::from_secs(60);
/// A transcript longer than this is cut; commands are a few words.
const MAX_TEXT: usize = 500;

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
        }
    }
}

enum Job {
    Line(String),
    Clear,
}

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    /// Every sentence handed to [`record`] on this thread, so tests can see what reaches it.
    #[cfg(test)]
    static RECORDED: std::cell::RefCell<Vec<(String, Tier)>> = const { std::cell::RefCell::new(Vec::new()) };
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

pub fn set_on(on: bool) {
    ON.set(on);
}

pub fn on() -> bool {
    ON.get()
}

/// Logs one routed Nyx command while the log is on. Only `respond` and the answers to its
/// sentences call it, never the raw utterance events, so nothing said to Kübra or as her code is
/// written.
pub fn record(text: &str, tier: Tier, actions: &[Action]) {
    #[cfg(test)]
    RECORDED.with_borrow_mut(|seen| seen.push((text.to_owned(), tier)));
    if let Some(line) = line(on(), false, text, tier, actions, now()) {
        send(Job::Line(line));
    }
}

/// Deletes the log and its older half.
pub fn clear() {
    send(Job::Clear);
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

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
    let text: String = text.trim().chars().take(MAX_TEXT).collect();
    let actions: Vec<String> = actions.iter().map(|a| format!("{a:?}")).collect();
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

fn send(job: Job) {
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
                        Job::Clear => remove(&dir),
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
        Some(writer) => {
            let _ = writer.send(job);
        }
        None => failed("klasör ya da yazıcı yok".into()),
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
}
