//! Adds Nyx's hooks to Claude Code's settings, or takes them out, only when the user has seen
//! what changes and clicks again. The file is copied aside first, and whatever is not Nyx's
//! stays as it was. A status line of the user's own goes on running, called by Nyx's.

use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Map, Value, json};

pub const HOOK_ARG: &str = "--agent-hook";
pub const STATUS_ARG: &str = "--agent-statusline";
/// Seconds the agent waits for a hook that asks the user.
pub(crate) const ASK_TIMEOUT: u64 = 130;
pub(crate) const TELL_TIMEOUT: u64 = 5;
/// Holds the user's own status line while Nyx's stands in its place, next to the settings.
const OWN_STATUS: &str = "nyx-statusline.json";
const BACKUP: &str = "json.nyx-yedek-";
/// What Claude Code tells Nyx of: the event, its matcher and the seconds it waits.
pub(crate) const EVENTS: [(&str, Option<&str>, u64); 11] = [
    ("PermissionRequest", Some("*"), ASK_TIMEOUT),
    ("PreToolUse", Some("AskUserQuestion"), ASK_TIMEOUT),
    ("PostToolUse", Some("*"), TELL_TIMEOUT),
    ("Notification", None, TELL_TIMEOUT),
    ("SubagentStart", None, TELL_TIMEOUT),
    ("SubagentStop", None, TELL_TIMEOUT),
    ("SessionStart", None, TELL_TIMEOUT),
    ("UserPromptSubmit", None, TELL_TIMEOUT),
    ("Stop", None, TELL_TIMEOUT),
    ("StopFailure", None, TELL_TIMEOUT),
    ("SessionEnd", None, TELL_TIMEOUT),
];
/// The newest copies of the settings that are kept.
const MAX_BACKUPS: usize = 5;
/// The longest the user's own status line may take, and the most it may print.
const STATUS_WAIT: Duration = Duration::from_secs(5);
const MAX_STATUS: u64 = 64 << 10;
/// Unchanged lines shown around a change.
const AROUND: usize = 2;
pub(crate) const BAD: &str = "Ayar dosyası okunamadı; dokunmadım.";

/// `~/.claude/settings.json`, or under `CLAUDE_CONFIG_DIR`.
pub fn settings_path() -> Option<PathBuf> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
            Some(PathBuf::from(home).join(".claude"))
        })?;
    Some(dir.join("settings.json"))
}

fn ours(hook: &Value) -> bool {
    hook["args"] == json!([HOOK_ARG])
        && hook["command"]
            .as_str()
            .is_some_and(|c| c.to_ascii_lowercase().ends_with("nyx.exe"))
}

fn our_status(status: &Value) -> bool {
    status["command"]
        .as_str()
        .is_some_and(|c| c.ends_with(STATUS_ARG))
}

/// The user's own status line that Nyx's stands in for in the settings at `path`.
fn own_status(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path.with_file_name(OWN_STATUS)).ok()?;
    let own: Value = serde_json::from_str(&text).ok()?;
    // Nyx's own there would call itself without end.
    (own["command"].is_string() && !our_status(&own)).then_some(own)
}

/// Takes Nyx's entries out of `settings`, leaving the user's own; `own` takes the place of
/// Nyx's status line.
fn remove(settings: &mut Map<String, Value>, own: Option<Value>) {
    if settings.get("statusLine").is_some_and(our_status) {
        match own {
            Some(own) => settings.insert("statusLine".into(), own),
            None => settings.remove("statusLine"),
        };
    }
    strip(settings, ours);
}

/// Takes the hooks that are `mine` out of `settings`, and the groups and events they leave empty.
pub(crate) fn strip(settings: &mut Map<String, Value>, mine: impl Fn(&Value) -> bool) {
    let Some(events) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
        return;
    };
    let mut emptied = Vec::new();
    for (event, groups) in events.iter_mut() {
        let Some(groups) = groups.as_array_mut() else {
            continue;
        };
        let had = groups.len();
        groups.retain_mut(|group| {
            // Some agents list the hooks themselves, without groups.
            if mine(group) {
                return false;
            }
            let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let had = hooks.len();
            hooks.retain(|h| !mine(h));
            had == hooks.len() || !hooks.is_empty()
        });
        if had != groups.len() && groups.is_empty() {
            emptied.push(event.clone());
        }
    }
    // Hooks the user left empty are no sign of Nyx.
    let held = !emptied.is_empty();
    for event in emptied {
        events.remove(&event);
    }
    if held && events.is_empty() {
        settings.remove("hooks");
    }
}

/// Puts Nyx's entries for `exe` into `settings`, which hold none. The user's own status line is
/// handed back, to be called by Nyx's; one that is no command stays, and Nyx's stays out.
fn add(settings: &mut Map<String, Value>, exe: &str) -> Result<Option<Value>, &'static str> {
    let events = settings
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or(BAD)?;
    for (event, matcher, timeout) in EVENTS {
        let hook =
            json!({"type": "command", "command": exe, "args": [HOOK_ARG], "timeout": timeout});
        let mut group = json!({"hooks": [hook]});
        if let Some(matcher) = matcher {
            group["matcher"] = json!(matcher);
        }
        events
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or(BAD)?
            .push(group);
    }
    // Its other keys, such as the padding, stay as the user set them.
    let own = settings.get("statusLine").cloned();
    let mut status = match &own {
        None => json!({"type": "command"}),
        Some(own) if own["command"].is_string() => own.clone(),
        Some(_) => return Ok(None),
    };
    // Quoted only when it must be: PowerShell, used without Git Bash, runs no quoted path.
    let program = if exe.contains(' ') {
        format!("\"{exe}\"")
    } else {
        exe.to_owned()
    };
    status["command"] = json!(format!("{program} {STATUS_ARG}"));
    settings.insert("statusLine".into(), status);
    Ok(own)
}

fn read(path: &Path) -> Result<(Option<String>, Map<String, Value>), String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((None, Map::new())),
        Err(_) => return Err(BAD.into()),
    };
    let settings = serde_json::from_str(&text).map_err(|_| BAD)?;
    Ok((Some(text), settings))
}

/// Writes `text` over `path` in one step.
fn replace(path: &Path, text: &str) -> io::Result<()> {
    // A linked settings file is written where it points, and stays a link.
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let new = path.with_extension("json.nyx-yeni");
    fs::write(&new, text)?;
    fs::rename(new, path)
}

/// Copies `old`, the text of `path`, next to it, and drops the oldest copies over the limit.
fn back_up(path: &Path, old: &str) -> io::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    fs::write(path.with_extension(format!("{BACKUP}{now}")), old)?;
    let copies = path.with_extension(BACKUP);
    let (Some(dir), Some(name)) = (path.parent(), copies.file_name().and_then(|n| n.to_str()))
    else {
        return Ok(());
    };
    let mut kept: Vec<(u128, PathBuf)> = fs::read_dir(dir)?
        .flatten()
        .filter_map(|file| {
            // Only what is named exactly as above is Nyx's to drop.
            let at = file
                .file_name()
                .to_str()?
                .strip_prefix(name)?
                .parse()
                .ok()?;
            Some((at, file.path()))
        })
        .collect();
    kept.sort_unstable();
    let over = kept.len().saturating_sub(MAX_BACKUPS);
    for (_, old) in kept.into_iter().take(over) {
        // One that cannot be dropped now is tried again with the next copy.
        let _ = fs::remove_file(old);
    }
    Ok(())
}

/// Whether the settings at `path` hold Nyx's hooks.
pub fn connected(path: &Path) -> bool {
    read(path).is_ok_and(|(_, settings)| {
        let mut without = settings.clone();
        remove(&mut without, None);
        without != settings
    })
}

/// How Nyx stands in Claude Code's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Off,
    /// The hooks are there but not the status line, which alone tells the quota.
    NoStatus,
    On,
    Unreadable,
}

pub fn link(path: &Path) -> Link {
    match read(path) {
        Err(_) => Link::Unreadable,
        Ok((_, settings)) if settings.get("statusLine").is_some_and(our_status) => Link::On,
        Ok(_) if connected(path) => Link::NoStatus,
        Ok(_) => Link::Off,
    }
}

/// A change to the settings that is not written yet.
pub struct Plan {
    path: PathBuf,
    old: Option<String>,
    text: String,
    /// The user's own status line, for Nyx's to call.
    own: Option<Value>,
    /// What changes, line by line: "+ " comes, "- " goes; empty when nothing does.
    pub diff: String,
    /// The file is Claude Code's, with the kept status line next to it.
    status: bool,
    done: String,
}

impl Plan {
    fn new(
        path: &Path,
        old: Option<String>,
        before: Map<String, Value>,
        after: Map<String, Value>,
    ) -> Result<Self, String> {
        let pretty = |settings: Map<String, Value>| {
            serde_json::to_string_pretty(&Value::Object(settings)).map_err(|e| e.to_string())
        };
        let text = pretty(after)?;
        Ok(Self {
            path: path.to_owned(),
            old,
            diff: diff(&pretty(before)?, &text),
            text: text + "\n",
            own: None,
            status: true,
            done: "Bağlantı kaldırıldı.".into(),
        })
    }

    /// What `change` makes of another agent's file at `path`; `done` is said once written.
    pub(crate) fn of(
        path: &Path,
        done: String,
        change: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>,
    ) -> Result<Self, String> {
        let (old, before) = read(path)?;
        let mut after = before.clone();
        change(&mut after)?;
        let mut plan = Self::new(path, old, before, after)?;
        (plan.status, plan.done) = (false, done);
        Ok(plan)
    }

    /// The file it changes.
    pub fn file(&self) -> String {
        self.path.display().to_string()
    }

    /// Whether a status line of the user's own goes on under Nyx's.
    pub fn keeps_status(&self) -> bool {
        self.own.is_some()
    }

    /// Writes the change, unless the file is no longer the one it was made for; says what was
    /// done.
    pub fn apply(self) -> Result<String, String> {
        if read(&self.path)?.0 != self.old {
            return Err("Ayar dosyası bu arada değişti; dokunmadım. Yeniden dene.".into());
        }
        if !self.diff.is_empty() {
            self.write().map_err(|e| format!("Ayar yazılamadı: {e}"))?;
        }
        Ok(self.done)
    }

    fn write(&self) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        if let Some(old) = &self.old {
            back_up(&self.path, old)?;
        }
        let kept = self.path.with_file_name(OWN_STATUS);
        // Kept before its place is taken, and dropped only once it is back there.
        if let Some(own) = &self.own {
            replace(&kept, &format!("{own:#}\n"))?;
        }
        replace(&self.path, &self.text)?;
        if self.status && self.own.is_none() {
            match fs::remove_file(kept) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

/// What connecting `exe`, the full path of `nyx.exe`, changes; writes nothing.
pub fn plan_connect(path: &Path, exe: &str) -> Result<Plan, String> {
    let (old, before) = read(path)?;
    let mut after = before.clone();
    remove(&mut after, own_status(path));
    let own = add(&mut after, &exe.replace('\\', "/"))?;
    let quota = after.get("statusLine").is_some_and(our_status);
    let mut plan = Plan::new(path, old, before, after)?;
    plan.done = match (&own, quota) {
        (_, false) => "Bağlandı. Durum satırın bir komut olmadığı için kota gösterilemiyor.",
        (Some(_), true) => {
            "Bağlandı. Kendi durum satırın da çalışmaya devam ediyor. Açık oturumları yeniden başlat."
        }
        (None, true) => "Bağlandı. Açık oturumları yeniden başlat.",
    }
    .into();
    plan.own = own;
    Ok(plan)
}

/// What taking Nyx out changes; writes nothing.
pub fn plan_disconnect(path: &Path) -> Result<Plan, String> {
    let (old, before) = read(path)?;
    let mut after = before.clone();
    remove(&mut after, own_status(path));
    Plan::new(path, old, before, after)
}

/// The lines that differ between `old` and `new`, with a few around them; "…" stands for the
/// rest. Empty when they are the same.
fn diff(old: &str, new: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    // The longest common run of lines from each pair of places on.
    let mut common = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            common[i][j] = if a[i] == b[j] {
                common[i + 1][j + 1] + 1
            } else {
                common[i + 1][j].max(common[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut lines) = (0, 0, Vec::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            lines.push((' ', a[i]));
            (i, j) = (i + 1, j + 1);
        } else if j == b.len() || (i < a.len() && common[i + 1][j] >= common[i][j + 1]) {
            lines.push(('-', a[i]));
            i += 1;
        } else {
            lines.push(('+', b[j]));
            j += 1;
        }
    }
    let near = |at: usize| {
        let from = at.saturating_sub(AROUND);
        let to = (at + AROUND + 1).min(lines.len());
        lines[from..to].iter().any(|l| l.0 != ' ')
    };
    let mut out: Vec<String> = Vec::new();
    let mut skipped = false;
    for (at, (mark, line)) in lines.iter().enumerate() {
        if near(at) {
            if std::mem::take(&mut skipped) {
                out.push("…".into());
            }
            out.push(format!("{mark} {line}"));
        } else {
            skipped = true;
        }
    }
    if skipped && !out.is_empty() {
        out.push("…".into());
    }
    out.join("\n")
}

/// What the user's own status line prints for `input`, when Nyx's stands in for one.
pub fn own_status_line(path: &Path, input: &[u8]) -> Option<String> {
    let own = own_status(path)?;
    run(shell(own["command"].as_str()?), input, STATUS_WAIT)
}

/// Git Bash, where the agent looks for it; `var` reads the environment.
#[cfg(windows)]
fn git_bash(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    let var = |name| var(name).map(PathBuf::from);
    [
        // The program itself: joining even an empty name would make it a folder.
        var("CLAUDE_CODE_GIT_BASH_PATH"),
        var("ProgramFiles").map(|d| d.join(r"Git\bin\bash.exe")),
        var("LOCALAPPDATA").map(|d| d.join(r"Programs\Git\bin\bash.exe")),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_file())
}

/// `command` in the shell the agent would run it in: Git Bash, or PowerShell without it.
#[cfg(windows)]
fn shell(command: &str) -> Command {
    use std::os::windows::process::CommandExt;
    /// No console window flashes up.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut shell = match git_bash(|name| std::env::var_os(name)) {
        Some(bash) => {
            let mut shell = Command::new(bash);
            shell.arg("-c");
            shell
        }
        None => {
            let mut shell = Command::new("powershell.exe");
            shell.args(["-NoProfile", "-NonInteractive", "-Command"]);
            shell
        }
    };
    shell.arg(command).creation_flags(CREATE_NO_WINDOW);
    shell
}

#[cfg(not(windows))]
fn shell(command: &str) -> Command {
    let mut shell = Command::new("sh");
    shell.args(["-c", command]);
    shell
}

/// What `command` prints within `wait`, given `input`; ended when it takes longer.
fn run(mut command: Command, input: &[u8], wait: Duration) -> Option<String> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
    let input = input.to_owned();
    let (said, says) = mpsc::channel();
    // Apart, as it may print before it has read everything; neither outlives this process.
    thread::spawn(move || stdin.map(|mut to| to.write_all(&input)));
    thread::spawn(move || {
        let mut text = Vec::new();
        let read = stdout.map(|from| from.take(MAX_STATUS).read_to_end(&mut text));
        // Fails only when it took too long.
        let _ = said.send(matches!(read, Some(Ok(_))).then_some(text));
    });
    let text = says.recv_timeout(wait).ok().flatten();
    // It has said all it may.
    let _ = child.kill();
    let _ = child.wait();
    let text = String::from_utf8_lossy(&text?).trim_end().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, text: Option<&str>) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-setup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        if let Some(text) = text {
            fs::write(&path, text).unwrap();
        }
        path
    }

    fn connect(path: &Path, exe: &str) -> Result<String, String> {
        plan_connect(path, exe)?.apply()
    }

    fn disconnect(path: &Path) -> Result<String, String> {
        plan_disconnect(path)?.apply()
    }

    fn copies(path: &Path) -> Vec<String> {
        fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|f| f.file_name().to_string_lossy().contains("nyx-yedek-"))
            .map(|f| fs::read_to_string(f.path()).unwrap())
            .collect()
    }

    fn json_of(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn the_link_tells_whether_the_quota_can_come() {
        let path = file("link", None);
        assert_eq!(link(&path), Link::Off);
        connect(&path, r"C:\nyx.exe").unwrap();
        assert_eq!(link(&path), Link::On);
        disconnect(&path).unwrap();
        assert_eq!(link(&path), Link::Off);
        let path = file("link-static", Some(r#"{"statusLine":{"type":"x"}}"#));
        connect(&path, r"C:\nyx.exe").unwrap();
        assert_eq!(link(&path), Link::NoStatus);
        assert_eq!(link(&file("link-bad", Some("{"))), Link::Unreadable);
    }

    #[test]
    fn hooks_the_user_left_empty_are_not_nyx() {
        let path = file("empty", Some(r#"{"hooks":{}}"#));
        assert!(!connected(&path));
        assert!(plan_disconnect(&path).unwrap().diff.is_empty());
        connect(&path, r"C:\nyx.exe").unwrap();
        assert!(connected(&path));
        disconnect(&path).unwrap();
        assert!(!connected(&path));
    }

    #[test]
    fn connecting_keeps_the_users_own_and_backs_up_first() {
        let own =
            r#"{"model":"x","hooks":{"Stop":[{"hooks":[{"type":"command","command":"a"}]}]}}"#;
        let path = file("keep", Some(own));
        assert!(!connected(&path));
        connect(&path, r"C:\n y x\nyx.exe").unwrap();
        connect(&path, r"C:\n y x\nyx.exe").unwrap();
        let now = json_of(&path);
        assert!(connected(&path));
        assert_eq!(now["hooks"]["PostToolUse"][0]["matcher"], "*");
        assert_eq!(
            now["hooks"]["Stop"].as_array().unwrap().len(),
            2,
            "no doubles"
        );
        assert_eq!(
            now["statusLine"]["command"],
            "\"C:/n y x/nyx.exe\" --agent-statusline"
        );
        let backups = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|f| fs::read_to_string(f.path()).is_ok_and(|t| t == own))
            .count();
        assert_eq!(backups, 1);
        disconnect(&path).unwrap();
        assert_eq!(json_of(&path), serde_json::from_str::<Value>(own).unwrap());
    }

    #[test]
    fn entries_nyx_does_not_understand_are_kept_as_they_were() {
        let odd = r#"{"hooks":{"Stop":["text",{"matcher":"x"}],"Other":5}}"#;
        let path = file("odd", Some(odd));
        connect(&path, "nyx.exe").unwrap();
        disconnect(&path).unwrap();
        assert_eq!(json_of(&path), serde_json::from_str::<Value>(odd).unwrap());
    }

    #[test]
    fn the_users_status_line_is_called_by_nyxs_and_comes_back() {
        let own = r#"{"statusLine":{"type":"command","command":"cat","padding":3}}"#;
        let path = file("status", Some(own));
        for _ in 0..2 {
            connect(&path, r"C:\nyx\nyx.exe").unwrap();
            let status = &json_of(&path)["statusLine"];
            assert_eq!(status["command"], "C:/nyx/nyx.exe --agent-statusline");
            assert_eq!(status["padding"], 3);
            assert_eq!(own_status(&path).unwrap()["command"], "cat");
        }
        disconnect(&path).unwrap();
        assert_eq!(json_of(&path), serde_json::from_str::<Value>(own).unwrap());
        assert!(!path.with_file_name(OWN_STATUS).exists());
    }

    #[test]
    fn a_status_line_set_after_connecting_is_the_one_kept() {
        let path = file("later", Some(r#"{"statusLine":{"command":"first"}}"#));
        connect(&path, "nyx.exe").unwrap();
        let mut now = json_of(&path);
        now["statusLine"] = json!({"command": "second"});
        fs::write(&path, now.to_string()).unwrap();
        connect(&path, "nyx.exe").unwrap();
        disconnect(&path).unwrap();
        assert_eq!(json_of(&path)["statusLine"]["command"], "second");
    }

    #[test]
    fn a_status_line_that_is_no_command_is_left_alone() {
        let path = file("nocommand", Some(r#"{"statusLine":5}"#));
        assert!(connect(&path, "nyx.exe").unwrap().contains("kota"));
        assert_eq!(json_of(&path)["statusLine"], 5);
    }

    #[test]
    fn nyxs_own_status_line_is_never_called_by_itself() {
        let path = file("loop", None);
        let own = json!({"command": format!("nyx.exe {STATUS_ARG}")});
        fs::write(path.with_file_name(OWN_STATUS), own.to_string()).unwrap();
        assert_eq!(own_status(&path), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_git_bash_the_user_names_is_the_one_run() {
        let named = std::env::current_exe().unwrap();
        let found = git_bash(|name| {
            (name == "CLAUDE_CODE_GIT_BASH_PATH").then(|| named.clone().into_os_string())
        });
        assert_eq!(found, Some(named));
        assert_eq!(git_bash(|_| None), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_users_status_line_gets_the_input_and_cannot_hang() {
        let path = file("run", None);
        let own = json!({"command": "cat; echo; echo two"});
        fs::write(path.with_file_name(OWN_STATUS), own.to_string()).unwrap();
        assert_eq!(own_status_line(&path, b"{}").unwrap(), "{}\ntwo");
        let started = std::time::Instant::now();
        let slow = run(shell("exec sleep 30"), b"", Duration::from_millis(100));
        assert_eq!(slow, None);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn nothing_is_written_before_the_plan_is_applied() {
        let own = r#"{"a":1,"b":2,"c":3,"d":4,"model":"x"}"#;
        let path = file("plan", Some(own));
        let plan = plan_connect(&path, "nyx.exe").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), own);
        assert!(plan.diff.contains("+   \"hooks\": {"));
        assert!(plan.diff.contains("--agent-statusline"));
        let mut gone = plan.diff.lines().filter(|l| l.starts_with('-'));
        // Its line only gains a comma.
        assert!(gone.all(|l| l.contains("model")), "{}", plan.diff);
        assert!(!plan.diff.contains("\"a\""), "far lines are left out");
        // Changed by another program after the user saw the difference.
        fs::write(&path, r#"{"model":"y"}"#).unwrap();
        assert!(plan.apply().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"model":"y"}"#);
        assert!(copies(&path).is_empty());
    }

    #[test]
    fn a_difference_names_what_goes_and_what_comes() {
        assert_eq!(diff("a\nb", "a\nb"), "");
        assert_eq!(
            diff("1\n2\n3\n4\n5\n6", "1\n2\n3\nx\n5\n6\n7"),
            "…\n  2\n  3\n- 4\n+ x\n  5\n  6\n+ 7"
        );
    }

    #[test]
    fn only_the_newest_copies_are_kept() {
        let path = file("copies", Some("{}"));
        let mine = path.with_extension("json.nyx-yedek-benim");
        fs::write(&mine, "kept").unwrap();
        for i in 0..MAX_BACKUPS + 3 {
            fs::write(&path, format!("{{\"i\":{i}}}")).unwrap();
            connect(&path, "nyx.exe").unwrap();
        }
        let mut copies = copies(&path);
        copies.sort_unstable();
        let newest = (3..MAX_BACKUPS + 3).map(|i| format!("{{\"i\":{i}}}"));
        let expected: Vec<String> = std::iter::once("kept".into()).chain(newest).collect();
        let mut expected = expected;
        expected.sort_unstable();
        assert_eq!(copies, expected);
    }

    #[test]
    fn every_event_is_connected_and_only_the_asking_ones_may_wait() {
        let path = file("events", None);
        connect(&path, "nyx.exe").unwrap();
        let hooks = json_of(&path)["hooks"].clone();
        for event in [
            "PostToolUse",
            "StopFailure",
            "SubagentStart",
            "SubagentStop",
            "Notification",
            "Stop",
        ] {
            assert_eq!(
                hooks[event][0]["hooks"][0]["timeout"], TELL_TIMEOUT,
                "{event}"
            );
        }
        for event in ["PermissionRequest", "PreToolUse"] {
            assert_eq!(
                hooks[event][0]["hooks"][0]["timeout"], ASK_TIMEOUT,
                "{event}"
            );
        }
    }

    #[test]
    fn a_broken_file_is_not_touched_and_a_missing_one_is_made() {
        let path = file("broken", Some("{nope"));
        assert!(connect(&path, "nyx.exe").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{nope");
        let path = file("missing", None);
        connect(&path, "nyx.exe").unwrap();
        assert!(connected(&path));
    }
}
