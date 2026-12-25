//! Where the work on a project stands, for "nerede kalmıştım?": its branch, last commits, changed
//! files and what was not pushed, as Git tells them. Git only ever reads here, by fixed arguments
//! and without a shell. The repository may be anybody's, so nothing its own settings name is run or
//! fetched, and all text from it is cleaned before it is shown.

use std::{
    any::Any,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime},
};

use crate::{cards, sessions::Session};

/// The most one call of Git may print; what a list has beyond it is only known to be there.
const MAX_OUTPUT: u64 = 1 << 20;
/// The most of a list of things to do that is read.
const MAX_TODO: u64 = 64 << 10;
/// Folders looked at for repositories, and how deep below a chosen one: "Projects\client\app".
const MAX_FOLDERS: usize = 2000;
const DEPTH: usize = 2;
const MAX_FILTERS: usize = 32;
const COMMITS: &str = "-2";
const NAMES: usize = 2;
/// What the five lines of the island's pill hold, and how many characters one has about.
const ROWS: usize = 5;
const ROW: usize = 36;

pub const NO_GIT: &str = "Git kurulu değil ya da bulunamadı.";
const FAILED: &str = "Git bu projeyi okuyamadı.";
const SLOW: &str = "Git zamanında yanıt vermedi.";
const UNSAFE: &str = "Bu projenin git ayarları alışılmadık; güvenli olmadığı için bakmadım.";

/// A folder that may be a project.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub dir: PathBuf,
    /// When Git last changed something in it; `None` without a repository.
    pub touched: Option<SystemTime>,
}

impl Project {
    pub fn name(&self) -> String {
        let name = self.dir.file_name().unwrap_or_default();
        clean(&name.to_string_lossy(), 40)
    }
}

/// The folders in `roots`, which the user chose, and those of the open agent `sessions`. The one
/// the user worked on last comes first: that of the newest session, then by what Git changed.
pub fn projects(roots: &[PathBuf], sessions: &[Session]) -> Vec<Project> {
    let mut found = Vec::new();
    for session in sessions.iter().rev() {
        let dir = Path::new(&session.cwd);
        if dir.is_absolute() && !cards::remote(dir) && dir.is_dir() {
            add(&mut found, cards::top(dir).unwrap_or(dir));
        }
    }
    let open = found.len();
    let mut left = MAX_FOLDERS;
    let mut level = roots.to_vec();
    for depth in 0..=DEPTH {
        let mut next = Vec::new();
        for dir in level {
            let repo = dir.join(".git").exists();
            // Deeper ones without a repository are parts of something else.
            if repo || depth == 1 {
                add(&mut found, &dir);
            }
            if !repo && depth < DEPTH {
                next.extend(folders(&dir, &mut left));
            }
        }
        level = next;
    }
    found[open..].sort_by_key(|p| std::cmp::Reverse(p.touched));
    found
}

fn add(found: &mut Vec<Project>, dir: &Path) {
    if !found.iter().any(|p| p.dir == dir) {
        found.push(Project {
            dir: dir.to_owned(),
            touched: touched(dir),
        });
    }
}

/// The plain folders in `dir`; no link leads out of what the user chose.
fn folders(dir: &Path, left: &mut usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if *left == 0 {
            break;
        }
        *left -= 1;
        let name = entry.file_name();
        let hidden = name.to_string_lossy().starts_with('.') || name == "node_modules";
        if !hidden && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            found.push(entry.path());
        }
    }
    found
}

fn touched(dir: &Path) -> Option<SystemTime> {
    if !dir.join(".git").exists() {
        return None;
    }
    let folder = cards::folder(dir);
    let newest = folder.and_then(|folder| {
        ["index", "HEAD", "logs/HEAD"]
            .iter()
            .filter_map(|name| fs::metadata(folder.join(name)).ok()?.modified().ok())
            .max()
    });
    Some(newest.unwrap_or(SystemTime::UNIX_EPOCH))
}

/// Starts a program; what comes with the child ends all it started once dropped.
pub type Start<'a> = &'a dyn Fn(&mut Command) -> Result<(Child, Box<dyn Any>), String>;

/// How Git is run.
pub struct Git<'a> {
    pub program: PathBuf,
    pub start: Start<'a>,
    /// The longest one call may take.
    pub wait: Duration,
}

/// Git's program in the folders of `path`, a `PATH`; none relative, as that would be looked for in
/// the project.
pub fn program(path: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute() && !cards::remote(dir))
        .map(|dir| dir.join(format!("git{}", std::env::consts::EXE_SUFFIX)))
        .find(|file| file.is_file())
}

#[derive(Clone, Debug, PartialEq)]
pub enum Head {
    Branch(String),
    /// No branch, only a commit.
    Detached(String),
}

/// How many commits the branch it follows does not have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unpushed {
    Count(u64),
    /// It follows none, or one that is gone.
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub head: Head,
    /// The newest first, each with its time in Unix seconds.
    pub commits: Vec<(i64, String)>,
    pub changed: usize,
    /// There are more than were counted.
    pub more: bool,
    /// The first few of the changed.
    pub names: Vec<String>,
    pub unpushed: Unpushed,
    pub todo: Option<String>,
}

/// Asks Git where the project in `dir` stands. Blocks, so never on the UI thread.
pub fn look(dir: &Path, git: &Git) -> Result<State, String> {
    let guard = guard(dir, git)?;
    let ask = |args: &[&str]| {
        let mut command = command(git, dir);
        command.args(&guard).args(args);
        let printed = run(git, command)?;
        if printed.cut || printed.code == Some(0) {
            Ok(printed)
        } else {
            Err(FAILED.to_owned())
        }
    };
    let status = ask(&[
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--ahead-behind",
        "--untracked-files=normal",
        "--ignore-submodules=all",
        "--no-renames",
    ])?;
    let (mut state, born) = parse_status(&status).ok_or(FAILED)?;
    if born {
        let log = ask(&[
            "log",
            COMMITS,
            "-z",
            "--format=%ct %s",
            "--encoding=UTF-8",
            "--no-color",
            "--no-notes",
            "--no-show-signature",
            "--no-ext-diff",
            "--no-textconv",
            "HEAD",
            "--",
        ])?;
        state.commits = parse_log(&log.text);
    }
    state.todo = todo(dir);
    Ok(state)
}

/// The settings that keep Git from running or reaching anything the repository in `dir` names, or
/// why it is not looked at.
fn guard(dir: &Path, git: &Git) -> Result<Vec<String>, String> {
    let dot = dir.join(".git");
    if dot.is_file() {
        named(&dot, "gitdir: ")?;
    }
    let folder = cards::folder(dir).ok_or(UNSAFE)?;
    let other = folder.join("commondir");
    let common = if fs::symlink_metadata(&other).is_ok() {
        folder.join(named(&other, "")?)
    } else {
        folder.clone()
    };
    let linked = |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink());
    if cards::remote(&common) || linked(&dot) || linked(&common.join("config")) {
        return Err(UNSAFE.into());
    }
    // Without these Git would take the project for no repository and look further.
    if cards::line(&folder.join("HEAD")).is_none()
        || !common.join("objects").is_dir()
        || !common.join("refs").is_dir()
    {
        return Err(FAILED.into());
    }
    // It names folders with more objects, whose own list may lead on to another computer.
    if fs::symlink_metadata(common.join("objects/info/alternates")).is_ok() {
        return Err(UNSAFE.into());
    }
    let mut guard = vec!["--no-pager".to_owned()];
    let mut set = |setting: String| guard.extend(["-c".to_owned(), setting]);
    for setting in [
        "core.fsmonitor=false",
        "core.hooksPath=/dev/null",
        "core.pager=cat",
        "diff.external=",
        "log.mailmap=false",
        "status.submoduleSummary=false",
        "submodule.recurse=false",
        "safe.bareRepository=explicit",
    ] {
        set(setting.to_owned());
    }
    // Read as files on their own, so that no other file they name is opened yet.
    for file in [common.join("config"), folder.join("config.worktree")] {
        if !file.is_file() {
            continue;
        }
        let mut list = command(git, &std::env::temp_dir());
        list.args(["config", "--no-includes", "--null", "--list", "--file"]);
        list.arg(&file);
        let list = run(git, list)?;
        if list.cut || list.code != Some(0) {
            return Err(UNSAFE.into());
        }
        for entry in list.text.split('\0') {
            let key = entry.split('\n').next().unwrap_or_default();
            if key.starts_with("include.") || key.starts_with("includeif.") {
                return Err(UNSAFE.into());
            }
            // They may name a file on another computer.
            if ["core.excludesfile", "core.attributesfile"].contains(&key) {
                set(format!("{key}="));
            }
        }
    }
    // A filter is a program for the files that changed; the user's own, as that of Git LFS, would
    // run on what the repository holds.
    let mut names = command(git, dir);
    names.args([
        "config",
        "--null",
        "--name-only",
        "--get-regexp",
        r"^filter\.",
    ]);
    let names = run(git, names)?;
    // 1 when there is none.
    if names.cut || !matches!(names.code, Some(0 | 1)) {
        return Err(UNSAFE.into());
    }
    let mut filters: Vec<&str> = names
        .text
        .split('\0')
        .filter_map(|key| Some(key.strip_prefix("filter.")?.rsplit_once('.')?.0))
        .collect();
    filters.sort_unstable();
    filters.dedup();
    let odd = |name: &str| {
        name.contains(['=', char::REPLACEMENT_CHARACTER]) || name.chars().any(char::is_control)
    };
    if filters.len() > MAX_FILTERS || filters.iter().any(|name| odd(name)) {
        return Err(UNSAFE.into());
    }
    for name in filters {
        for end in ["clean=", "smudge=", "process=", "required=false"] {
            set(format!("filter.{name}.{end}"));
        }
    }
    Ok(guard)
}

/// The path after `start` in one of Git's files that hold nothing else; refused when Git could read
/// another one there than Nyx does.
fn named(file: &Path, start: &str) -> Result<String, String> {
    text(file, MAX_TODO)
        .and_then(|text| {
            let path = text.trim_end_matches(['\r', '\n']).strip_prefix(start)?;
            let odd = |c: char| c.is_control() || c == char::REPLACEMENT_CHARACTER;
            let plain = !path.is_empty() && path == path.trim() && !path.contains(odd);
            plain.then(|| path.to_owned())
        })
        .ok_or_else(|| UNSAFE.into())
}

/// Git in `dir`, with no setting of the surroundings and no way to the network.
fn command(git: &Git, dir: &Path) -> Command {
    let mut command = Command::new(&git.program);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().to_uppercase().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    command
        .current_dir(dir)
        .env("GIT_WORK_TREE", dir)
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "none")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

struct Printed {
    text: String,
    /// It printed more than is read.
    cut: bool,
    code: Option<i32>,
}

fn run(git: &Git, mut command: Command) -> Result<Printed, String> {
    let end = Instant::now() + git.wait;
    let (mut child, whole) = (git.start)(&mut command)?;
    let read = child.stdout.take().map(|stdout| {
        let (tell, told) = mpsc::channel();
        let reader = thread::Builder::new()
            .name("nyx-git".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                let read = stdout.take(MAX_OUTPUT + 1).read_to_end(&mut bytes);
                // Fails only when it took too long.
                let _ = tell.send(read.map(|_| bytes));
            });
        reader.map_err(|_| FAILED)?;
        let left = end.saturating_duration_since(Instant::now());
        told.recv_timeout(left)
            .map_err(|_| SLOW)?
            .map_err(|_| FAILED)
    });
    let cut = matches!(&read, Some(Ok(bytes)) if bytes.len() as u64 > MAX_OUTPUT);
    let mut code = None;
    if let Some(Ok(_)) = read
        && !cut
    {
        // All was printed, so it is about to end.
        while Instant::now() < end {
            match child.try_wait() {
                Ok(None) => thread::sleep(Duration::from_millis(2)),
                ended => {
                    code = ended.ok().flatten().and_then(|status| status.code());
                    break;
                }
            }
        }
    }
    // Both fail only when it ended by itself.
    let _ = child.kill();
    drop(whole);
    let _ = child.wait();
    let bytes = read.unwrap_or(Err(FAILED))?;
    Ok(Printed {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        cut,
        code,
    })
}

/// What `git status --porcelain=v2 -z --branch` printed, and whether there is a commit yet.
fn parse_status(printed: &Printed) -> Option<(State, bool)> {
    let mut commit = None;
    let mut head = None;
    let mut unpushed = Unpushed::Unknown;
    let (mut changed, mut names) = (0, Vec::new());
    let mut entries: Vec<&str> = printed.text.split('\0').collect();
    // The last is empty, or cut in the middle.
    entries.pop();
    for entry in entries {
        if let Some(header) = entry.strip_prefix("# ") {
            match header.split_once(' ')? {
                ("branch.oid", id) => commit = Some(id),
                ("branch.head", name) => head = Some(name),
                ("branch.ab", counts) => {
                    let ahead = counts.split(' ').next()?.strip_prefix('+')?;
                    unpushed = Unpushed::Count(ahead.parse().ok()?);
                }
                _ => {}
            }
            continue;
        }
        // The path is the last of the fields and may hold spaces.
        let fields = match entry.as_bytes().first()? {
            b'1' => 9,
            b'u' => 11,
            b'?' => 2,
            _ => return None,
        };
        let path = entry.splitn(fields, ' ').nth(fields - 1)?;
        changed += 1;
        if names.len() < NAMES {
            let folder = path.ends_with('/');
            let name = path.trim_end_matches('/').rsplit('/').next()?;
            names.push(clean(
                &format!("{name}{}", if folder { "/" } else { "" }),
                60,
            ));
        }
    }
    let commit = commit?;
    let head = match head? {
        "(detached)" => Head::Detached(commit.chars().take(7).collect()),
        name => Head::Branch(clean(name, 60)),
    };
    let state = State {
        head,
        commits: Vec::new(),
        changed,
        more: printed.cut,
        names,
        unpushed,
        todo: None,
    };
    Some((state, commit != "(initial)"))
}

/// What `git log -z --format="%ct %s"` printed.
fn parse_log(text: &str) -> Vec<(i64, String)> {
    text.split('\0')
        .filter_map(|commit| {
            let (time, subject) = commit.trim_start().split_once(' ')?;
            Some((time.parse().ok()?, clean(subject, 80)))
        })
        .collect()
}

/// The first open line of the project's own list: "- [ ] …", or with no boxes in it "- …".
fn todo(dir: &Path) -> Option<String> {
    let file = ["TODO.md", "TODO.txt", "TODO"]
        .iter()
        .map(|name| dir.join(name))
        .find(|file| fs::symlink_metadata(file).is_ok_and(|m| m.is_file()))?;
    let text = text(&file, MAX_TODO)?;
    let items: Vec<&str> = text
        .lines()
        .filter_map(|line| {
            line.trim_start()
                .strip_prefix(['-', '*', '+'])?
                .strip_prefix(' ')
        })
        .map(str::trim_start)
        .collect();
    let boxed = |item: &str| ["[ ]", "[x]", "[X]"].iter().any(|b| item.starts_with(b));
    let item = if items.iter().any(|item| boxed(item)) {
        items.iter().find_map(|item| item.strip_prefix("[ ]"))?
    } else {
        items.first()?
    };
    let item = clean(&item.replace("**", "").replace('`', ""), 100);
    (!item.is_empty()).then_some(item)
}

/// The first `most` bytes of a file.
fn text(file: &Path, most: u64) -> Option<String> {
    let mut bytes = Vec::new();
    File::open(file)
        .ok()?
        .take(most)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// `text` in one line of at most `most` characters, without what could hide or turn a part of it.
pub fn clean(text: &str, most: usize) -> String {
    let hidden = |c: &char| {
        matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{E0000}'..='\u{E007F}')
    };
    let plain: String = text
        .chars()
        .filter(|c| !hidden(c))
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    cut(
        &plain.split_whitespace().collect::<Vec<_>>().join(" "),
        most,
    )
}

fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let start: String = text.chars().take(most.saturating_sub(1)).collect();
    format!("{}…", start.trim_end())
}

/// "2 saat önce"; a clock that was wrong makes nothing of the future.
fn age(then: i64, now: i64) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    let past = now.saturating_sub(then);
    if past < MINUTE {
        return "az önce".into();
    }
    let (count, unit) = [
        (365 * DAY, "yıl"),
        (30 * DAY, "ay"),
        (DAY, "gün"),
        (HOUR, "saat"),
    ]
    .iter()
    .find(|(size, _)| past >= *size)
    .map_or((past / MINUTE, "dakika"), |(size, unit)| {
        (past / size, *unit)
    });
    format!("{count} {unit} önce")
}

/// Where `project` stands `now`, in Unix seconds: the lines to show, and the short of it to say.
pub fn told(project: &str, state: &State, now: i64) -> (String, String) {
    // As much of each text as the pill can hold with the others.
    let mut line = String::new();
    for most in [60, 40, 28, 20] {
        line = lines(project, state, now, most);
        let rows = line.lines().map(|l| l.chars().count().div_ceil(ROW));
        if rows.sum::<usize>() <= ROWS {
            break;
        }
    }
    let place = match &state.head {
        Head::Branch(name) => format!("{name} dalında"),
        Head::Detached(_) => "hiçbir dalda değil".into(),
    };
    let last = match state.commits.first() {
        Some((time, _)) => format!("Son commit {}.", age(*time, now)),
        None => "Henüz commit yok.".into(),
    };
    let mut open = vec![files(state)];
    if let Unpushed::Count(1..) = state.unpushed {
        open.push(unpushed(state));
    }
    (
        line,
        format!("{project}, {place}. {last} {}.", open.join(", ")),
    )
}

fn lines(project: &str, state: &State, now: i64, most: usize) -> String {
    let head = match &state.head {
        Head::Branch(name) => cut(name, most),
        Head::Detached(commit) => format!("dalsız ({commit})"),
    };
    let mut lines = vec![format!(
        "{} · {head} · {}",
        cut(project, most),
        unpushed(state)
    )];
    let names: Vec<String> = state.names.iter().map(|name| cut(name, most)).collect();
    let rest = if state.changed > names.len() {
        ", …"
    } else {
        ""
    };
    lines.push(match names.as_slice() {
        [] => files(state),
        names => format!("{}: {}{rest}", files(state), names.join(", ")),
    });
    let commits: Vec<String> = state
        .commits
        .iter()
        .map(|(time, subject)| format!("{} ({})", cut(subject, most), age(*time, now)))
        .collect();
    lines.push(match commits.as_slice() {
        [] => "Henüz commit yok".into(),
        commits => format!("Son: {}", commits.join("; ")),
    });
    if let Some(todo) = &state.todo {
        lines.push(format!("Sırada: {}", cut(todo, most)));
    }
    lines.join("\n")
}

fn files(state: &State) -> String {
    match state.changed {
        0 => "commit edilmemiş dosya yok".into(),
        n if state.more => format!("en az {n} dosya commit edilmemiş"),
        n => format!("{n} dosya commit edilmemiş"),
    }
}

fn unpushed(state: &State) -> String {
    match state.unpushed {
        Unpushed::Count(0) => "hepsi gönderilmiş".into(),
        Unpushed::Count(n) => format!("{n} commit gönderilmemiş"),
        Unpushed::Unknown => "uzak dalı yok".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3600;
    const NOW: i64 = 1_000 * 24 * HOUR;

    fn printed(text: &str) -> Printed {
        Printed {
            text: text.into(),
            cut: false,
            code: Some(0),
        }
    }

    fn status(text: &str) -> Option<(State, bool)> {
        parse_status(&printed(&text.replace('\n', "\0")))
    }

    #[test]
    fn a_status_is_read() {
        let (state, born) = status(
            "# branch.oid 0123456789abcdef\n# branch.head gece/temel\n\
             # branch.upstream origin/gece/temel\n# branch.ab +2 -1\n# stash 3\n\
             1 .M N... 100644 100644 100644 aa bb src/iki söz.rs\n\
             u UU N... 100644 100644 100644 100644 aa bb cc b.rs\n\
             ? yeni/\n",
        )
        .unwrap();
        assert!(born);
        assert_eq!(state.head, Head::Branch("gece/temel".into()));
        assert_eq!(state.unpushed, Unpushed::Count(2));
        assert_eq!((state.changed, state.more), (3, false));
        assert_eq!(state.names, ["iki söz.rs", "b.rs"]);
        let (state, _) = status("# branch.oid ab\n# branch.head x\n? yeni/\n").unwrap();
        assert_eq!(state.names, ["yeni/"]);
    }

    #[test]
    fn a_branch_a_commit_or_an_upstream_may_be_missing() {
        let (state, born) = status("# branch.oid (initial)\n# branch.head main\n").unwrap();
        assert!(!born && state.unpushed == Unpushed::Unknown);
        let (state, born) =
            status("# branch.oid 0123456789abcdef\n# branch.head (detached)\n").unwrap();
        assert!(born);
        assert_eq!(state.head, Head::Detached("0123456".into()));
        // The one it followed is gone.
        let gone = "# branch.oid ab\n# branch.head x\n# branch.upstream origin/x\n";
        assert_eq!(status(gone).unwrap().0.unpushed, Unpushed::Unknown);
        for bad in ["", "# branch.oid ab\n", "fatal: x\n", "# branch.head x\n"] {
            assert_eq!(status(bad), None, "{bad}");
        }
    }

    #[test]
    fn what_was_cut_off_is_told_as_at_least() {
        let text = "# branch.oid ab\0# branch.head x\0? a\0? b\0? yar";
        let (state, _) = parse_status(&Printed {
            cut: true,
            ..printed(text)
        })
        .unwrap();
        assert_eq!((state.changed, state.more), (2, true));
        assert!(told("p", &state, NOW).1.contains("en az 2 dosya"));
    }

    #[test]
    fn text_from_a_repository_is_cleaned_and_cut() {
        assert_eq!(
            clean("a\u{1b}[31m\tb\u{202E}c\u{200B}\r\nd", 40),
            "a [31m bc d"
        );
        assert_eq!(clean("bir iki üç", 8), "bir iki…");
        let log = "1700000000 fix: \u{1b}]0;x\u{7}iki\0yok\0-5 eski\0";
        assert_eq!(
            parse_log(log),
            [(1_700_000_000, "fix: ]0;x iki".into()), (-5, "eski".into())]
        );
        assert_eq!(parse_log(""), []);
    }

    #[test]
    fn an_age_is_told_in_its_largest_unit() {
        for (past, told) in [
            (-HOUR, "az önce"),
            (59, "az önce"),
            (60, "1 dakika önce"),
            (2 * HOUR + 5, "2 saat önce"),
            (24 * HOUR, "1 gün önce"),
            (29 * 24 * HOUR, "29 gün önce"),
            (45 * 24 * HOUR, "1 ay önce"),
            (800 * 24 * HOUR, "2 yıl önce"),
        ] {
            assert_eq!(age(NOW - past, NOW), told, "{past}");
        }
        age(i64::MIN, i64::MAX);
    }

    fn state() -> State {
        State {
            head: Head::Branch("gece/temel".into()),
            commits: vec![
                (NOW - 2 * HOUR, "Sınav modunu ekle".into()),
                (NOW - 48 * HOUR, "Dili düzelt".into()),
            ],
            changed: 3,
            more: false,
            names: vec!["a.rs".into(), "b.rs".into()],
            unpushed: Unpushed::Count(2),
            todo: Some("Canlı dene".into()),
        }
    }

    #[test]
    fn the_details_are_shown_and_the_short_of_them_said() {
        let (line, aloud) = told("lutheus", &state(), NOW);
        assert_eq!(
            line,
            "lutheus · gece/temel · 2 commit gönderilmemiş\n\
             3 dosya commit edilmemiş: a.rs, b.rs, …\n\
             Son: Sınav modunu ekle (2 saat önce); Dili düzelt (2 gün önce)\n\
             Sırada: Canlı dene"
        );
        assert_eq!(
            aloud,
            "lutheus, gece/temel dalında. Son commit 2 saat önce. 3 dosya commit edilmemiş, \
             2 commit gönderilmemiş."
        );
    }

    #[test]
    fn what_is_not_there_is_told_as_it_is() {
        let mut state = state();
        state.head = Head::Detached("0123456".into());
        state.commits.clear();
        (state.changed, state.unpushed, state.todo) = (0, Unpushed::Unknown, None);
        state.names.clear();
        let (line, aloud) = told("nyx", &state, NOW);
        assert_eq!(
            line,
            "nyx · dalsız (0123456) · uzak dalı yok\ncommit edilmemiş dosya yok\nHenüz commit yok"
        );
        assert_eq!(
            aloud,
            "nyx, hiçbir dalda değil. Henüz commit yok. commit edilmemiş dosya yok."
        );
        state.unpushed = Unpushed::Count(0);
        assert!(told("nyx", &state, NOW).0.contains("hepsi gönderilmiş"));
    }

    #[test]
    fn long_texts_are_cut_to_leave_room_for_all() {
        let long = |c: &str| c.repeat(200);
        let mut state = state();
        state.commits.iter_mut().for_each(|c| c.1 = long("k"));
        state.names = vec![long("n"), long("m")];
        state.todo = Some(long("t"));
        let (line, _) = told(&long("p"), &state, NOW);
        assert_eq!(line.lines().count(), 4);
        assert!(line.chars().count() < 300, "{line}");
    }

    /// A folder for one test, removed at its end.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("nyx-repo-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn at(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(&path).unwrap();
            path
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn start(command: &mut Command) -> Result<(Child, Box<dyn Any>), String> {
        let child = command.spawn().map_err(|e| e.to_string())?;
        Ok((child, Box::new(())))
    }

    fn git() -> Git<'static> {
        Git {
            program: program(&std::env::var_os("PATH").unwrap()).expect("these tests need Git"),
            start: &start,
            wait: Duration::from_secs(60),
        }
    }

    /// Git as the user runs it, with nothing switched off.
    fn plain(dir: &Path, args: &[&str]) -> bool {
        Command::new(git().program)
            .current_dir(dir)
            .args([
                "-c",
                "user.name=Deneme",
                "-c",
                "user.email=deneme@example.com",
            ])
            .args([
                "-c",
                "commit.gpgSign=false",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    fn does(dir: &Path, args: &[&str]) {
        assert!(plain(dir, args), "{args:?}");
    }

    fn repo(temp: &Temp, name: &str) -> PathBuf {
        let dir = temp.at(name);
        does(&dir, &["init", "-q", "-b", "ana"]);
        dir
    }

    fn commit(dir: &Path, file: &str, subject: &str) {
        fs::write(dir.join(file), subject).unwrap();
        does(dir, &["add", file]);
        does(dir, &["commit", "-q", "-m", subject]);
    }

    #[test]
    fn a_real_project_is_told() {
        let temp = Temp::new("real");
        let dir = repo(&temp, "proje");
        fs::write(
            dir.join("TODO.md"),
            "# İş\n- [x] eski\n- [ ] **Canlı** `dene`\n",
        )
        .unwrap();
        let state = look(&dir, &git()).unwrap();
        assert_eq!(state.head, Head::Branch("ana".into()));
        assert_eq!(
            (state.commits.len(), state.changed),
            (0, 1),
            "no commit yet"
        );
        assert_eq!(state.todo.as_deref(), Some("Canlı dene"));

        commit(&dir, "bir.txt", "İlk adım");
        assert_eq!(look(&dir, &git()).unwrap().unpushed, Unpushed::Unknown);
        let far = temp.at("uzak");
        does(&far, &["init", "-q", "--bare"]);
        does(&dir, &["remote", "add", "origin", "../uzak"]);
        does(&dir, &["push", "-q", "-u", "origin", "ana"]);
        commit(&dir, "bir.txt", "İkinci adım");
        fs::write(dir.join("iki söz.txt"), "x").unwrap();
        let state = look(&dir, &git()).unwrap();
        let subjects: Vec<&str> = state.commits.iter().map(|c| c.1.as_str()).collect();
        assert_eq!(subjects, ["İkinci adım", "İlk adım"]);
        assert_eq!(state.unpushed, Unpushed::Count(1));
        assert_eq!(state.names, ["TODO.md", "iki söz.txt"]);

        does(&dir, &["checkout", "-q", "--detach"]);
        assert!(matches!(look(&dir, &git()).unwrap().head, Head::Detached(id) if id.len() == 7));

        let tree = temp.0.join("agac");
        does(
            &dir,
            &["worktree", "add", "-q", "-b", "yan", tree.to_str().unwrap()],
        );
        assert_eq!(
            look(&tree, &git()).unwrap().head,
            Head::Branch("yan".into())
        );
    }

    #[test]
    fn a_folder_without_a_whole_repository_is_not_taken_for_the_one_above() {
        let temp = Temp::new("above");
        let above = repo(&temp, "ust");
        commit(&above, "a", "Üstteki");
        let inside = above.join("ic");
        fs::create_dir_all(inside.join(".git")).unwrap();
        assert_eq!(look(&inside, &git()), Err(FAILED.into()));
        fs::write(inside.join(".git/HEAD"), "ref: refs/heads/x\n").unwrap();
        fs::create_dir_all(inside.join(".git/objects")).unwrap();
        fs::create_dir_all(inside.join(".git/refs")).unwrap();
        fs::write(
            inside.join(".git/config"),
            "[core]\n\trepositoryformatversion = 9\n",
        )
        .unwrap();
        assert!(look(&inside, &git()).is_err());
    }

    /// A repository with a changed file, and the file a program it names would leave.
    fn trapped(temp: &Temp, name: &str) -> (PathBuf, PathBuf, String) {
        let dir = repo(temp, name);
        commit(&dir, "a.txt", "Bir");
        fs::write(dir.join("a.txt"), "başka bir metin").unwrap();
        let mark = temp.0.join(format!("{name}.ran"));
        let program = format!("echo x >> '{}'", mark.to_str().unwrap().replace('\\', "/"));
        (dir, mark, program)
    }

    /// Makes `file` a program that runs `line`.
    fn script(file: &Path, line: &str) {
        fs::write(file, format!("#!/bin/sh\n{line}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// Whether `args` of a plain Git ran the program, so that the trap is known to work.
    fn springs(dir: &Path, mark: &Path, args: &[&str]) -> bool {
        plain(dir, args);
        fs::remove_file(mark).is_ok()
    }

    #[test]
    fn a_monitor_a_filter_and_a_hook_of_the_repository_do_not_run() {
        let temp = Temp::new("traps");
        let (dir, mark, program) = trapped(&temp, "monitor");
        does(&dir, &["config", "core.fsmonitor", &format!("{program};:")]);
        assert!(springs(&dir, &mark, &["status"]));
        assert_eq!(look(&dir, &git()).unwrap().changed, 1);
        assert!(!mark.exists());

        for kind in ["clean", "process"] {
            let (dir, mark, program) = trapped(&temp, kind);
            fs::write(dir.join(".gitattributes"), "* filter=a.B\n").unwrap();
            does(&dir, &["config", &format!("filter.a.B.{kind}"), &program]);
            does(&dir, &["config", "filter.a.B.required", "true"]);
            // As long as before, so that only its text tells whether it changed.
            fs::write(dir.join("a.txt"), "Bi2").unwrap();
            assert!(springs(&dir, &mark, &["status"]), "{kind}");
            let state = look(&dir, &git()).unwrap();
            assert_eq!(state.changed, 2, "{kind}");
            assert!(!mark.exists(), "{kind}");
        }

        let (dir, mark, program) = trapped(&temp, "hook");
        let hooks = dir.join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        script(&hooks.join("post-index-change"), &program);
        assert!(springs(&dir, &mark, &["add", "a.txt"]));
        // The same text with a newer time has Git write its index anew.
        thread::sleep(Duration::from_millis(1100));
        fs::write(dir.join("a.txt"), "başka bir metin").unwrap();
        let index = fs::read(dir.join(".git/index")).unwrap();
        look(&dir, &git()).unwrap();
        assert!(!mark.exists());
        assert_eq!(
            fs::read(dir.join(".git/index")).unwrap(),
            index,
            "only read"
        );
    }

    #[test]
    fn a_pager_a_diff_and_a_signature_program_of_the_repository_do_not_run() {
        let temp = Temp::new("show");
        let (dir, mark, program) = trapped(&temp, "show");
        fs::write(dir.join(".gitattributes"), "* diff=x\n").unwrap();
        for key in [
            "core.pager",
            "pager.log",
            "pager.status",
            "diff.external",
            "diff.x.textconv",
            "diff.x.command",
            "core.sshCommand",
            "core.editor",
            "alias.status",
            "alias.log",
        ] {
            let value = if key.starts_with("alias") { "!" } else { "" };
            does(&dir, &["config", key, &format!("{value}{program};:")]);
        }
        // A commit that says it is signed.
        does(&dir, &["config", "log.showSignature", "true"]);
        let gpg = temp.0.join("gpg");
        script(&gpg, &program);
        does(&dir, &["config", "gpg.program", gpg.to_str().unwrap()]);
        let signed = temp.0.join("imzali");
        fs::write(
            &signed,
            "tree 4b825dc642cb6eb9a060e54bf8d69288fbee4904\n\
             author Deneme <deneme@example.com> 1700000000 +0000\n\
             committer Deneme <deneme@example.com> 1700000000 +0000\n\
             gpgsig -----BEGIN PGP SIGNATURE-----\n \n x\n -----END PGP SIGNATURE-----\n\nİmzalı\n",
        )
        .unwrap();
        let id = Command::new(git().program)
            .current_dir(&dir)
            .args(["hash-object", "-t", "commit", "-w"])
            .arg(&signed)
            .output()
            .unwrap();
        let id = String::from_utf8(id.stdout).unwrap();
        does(&dir, &["update-ref", "HEAD", id.trim()]);
        assert!(springs(&dir, &mark, &["-c", "alias.log=", "log"]));
        assert!(springs(&dir, &mark, &["diff"]));
        look(&dir, &git()).unwrap();
        assert!(!mark.exists());
    }

    #[test]
    fn a_missing_object_is_not_fetched() {
        let temp = Temp::new("fetch");
        let (dir, mark, program) = trapped(&temp, "fetch");
        let script = temp.0.join("al.sh");
        fs::write(&script, format!("{program}\n")).unwrap();
        let script = script.to_str().unwrap().replace('\\', "/");
        for (key, value) in [
            ("core.repositoryFormatVersion", "1"),
            ("extensions.partialClone", "origin"),
            ("remote.origin.promisor", "true"),
            ("remote.origin.url", &format!("ext::sh {script}")),
            ("protocol.ext.allow", "always"),
        ] {
            does(&dir, &["config", key, value]);
        }
        // Every tree and file of the commit is gone; only the commit is left.
        let id = fs::read_to_string(dir.join(".git/refs/heads/ana")).unwrap();
        let (two, rest) = id.trim().split_at(2);
        let objects = dir.join(".git/objects");
        // Git makes them read-only, which Windows does not remove.
        let old = dir.join(".git/eski");
        fs::rename(&objects, &old).unwrap();
        fs::create_dir_all(objects.join(two)).unwrap();
        fs::copy(old.join(two).join(rest), objects.join(two).join(rest)).unwrap();
        fs::remove_file(dir.join(".git/index")).unwrap();
        assert!(springs(&dir, &mark, &["status"]));
        assert!(look(&dir, &git()).is_err());
        assert!(!mark.exists());
    }

    #[test]
    fn settings_that_lead_elsewhere_are_refused_or_left_out() {
        let temp = Temp::new("else");
        let (dir, _, _) = trapped(&temp, "else");
        let other = temp.0.join("baska");
        fs::write(&other, "a.txt\nyeni\n").unwrap();
        let other = other.to_str().unwrap().replace('\\', "/");
        fs::write(dir.join("yeni"), "x").unwrap();
        does(&dir, &["config", "core.excludesFile", &other]);
        assert_eq!(
            look(&dir, &git()).unwrap().changed,
            2,
            "no such file is read"
        );
        does(
            &dir,
            &["config", "core.worktree", &temp.at("bos").to_string_lossy()],
        );
        assert_eq!(look(&dir, &git()).unwrap().names, ["a.txt", "yeni"]);
        let config = dir.join(".git/config");
        let before = fs::read(&config).unwrap();
        for key in ["include.path", "includeIf.gitdir:**.path"] {
            does(&dir, &["config", key, &other]);
            assert_eq!(look(&dir, &git()), Err(UNSAFE.into()), "{key}");
            fs::write(&config, &before).unwrap();
        }
        does(&dir, &["config", "filter.a=b.clean", "x"]);
        assert_eq!(look(&dir, &git()), Err(UNSAFE.into()));
        fs::write(&config, &before).unwrap();
        assert!(look(&dir, &git()).is_ok());
        let far = dir.join(".git/objects/info/alternates");
        fs::create_dir_all(far.parent().unwrap()).unwrap();
        fs::write(&far, "\"//server/share\"\n").unwrap();
        assert_eq!(look(&dir, &git()), Err(UNSAFE.into()));
        fs::remove_file(far).unwrap();
        for common in [
            &b"//server/share\n"[..],
            b"x\xff\n",
            b"x\xc2\xa0\n",
            b"x\ny\n",
            b"",
        ] {
            fs::write(dir.join(".git/commondir"), common).unwrap();
            assert_eq!(look(&dir, &git()), Err(UNSAFE.into()), "{common:?}");
        }
        let tree = temp.at("agac");
        for named in ["gitdir: ../else/.git\u{A0}\n", "gitdir: //server/x\n", "x"] {
            fs::write(tree.join(".git"), named).unwrap();
            assert_eq!(look(&tree, &git()), Err(UNSAFE.into()), "{named}");
        }
    }

    #[test]
    fn a_program_that_hangs_or_floods_is_ended() {
        let temp = Temp::new("hang");
        let run = |unix: &str, windows: &str, wait: u64| {
            let mut command = if cfg!(windows) {
                let mut command = Command::new("cmd");
                command.args(["/c", windows]);
                command
            } else {
                let mut command = Command::new("sh");
                command.args(["-c", unix]);
                command
            };
            command.current_dir(&temp.0).stdout(Stdio::piped());
            let git = Git {
                wait: Duration::from_secs(wait),
                ..git()
            };
            run(&git, command)
        };
        let began = Instant::now();
        let slow = run("exec sleep 30", "ping -n 30 127.0.0.1", 1);
        assert_eq!(slow.err().as_deref(), Some(SLOW));
        assert!(began.elapsed() < Duration::from_secs(20));
        fs::write(temp.0.join("cok"), "x".repeat(MAX_OUTPUT as usize + 9)).unwrap();
        let flood = run("cat cok cok cok", "type cok cok cok", 30).unwrap();
        assert!(flood.cut && flood.text.len() as u64 == MAX_OUTPUT + 1);
    }

    #[test]
    fn git_is_found_in_whole_paths_alone() {
        let temp = Temp::new("path");
        let name = format!("git{}", std::env::consts::EXE_SUFFIX);
        let bin = temp.at("bin");
        let path = |dirs: &[&Path]| std::env::join_paths(dirs).unwrap();
        assert_eq!(program(&path(&[&bin])), None, "not installed");
        fs::write(bin.join(&name), "").unwrap();
        assert_eq!(
            program(&path(&[Path::new("."), &bin])),
            Some(bin.join(&name))
        );
        assert_eq!(program(&path(&[Path::new("//server/bin")])), None);
    }

    #[test]
    fn the_known_projects_are_those_chosen_and_those_an_agent_is_in() {
        let temp = Temp::new("known");
        let root = temp.at("Projects");
        for (n, name) in ["eski", "yeni", "musteri/app"].iter().enumerate() {
            let folder = root.join(name).join(".git");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("HEAD"), "ref: refs/heads/x\n").unwrap();
            let file = File::options()
                .write(true)
                .open(folder.join("HEAD"))
                .unwrap();
            let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1000 * (n as u64 + 1));
            file.set_modified(time).unwrap();
        }
        for name in [
            "notlar/ic",
            ".gizli/.git",
            "node_modules/x/.git",
            "a/b/c/.git",
        ] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        let session = |cwd: &Path| Session {
            id: "1".into(),
            cwd: cwd.to_str().unwrap().into(),
            state: "boşta",
        };
        let names = |sessions: &[Session]| {
            let known = projects(std::slice::from_ref(&root), sessions);
            let names = known.iter().map(|p| (p.name(), p.touched.is_some()));
            names.collect::<Vec<_>>()
        };
        let known = names(&[]);
        let repos = [("app", true), ("yeni", true), ("eski", true)];
        assert_eq!(known[..3], repos.map(|(n, r)| (n.to_owned(), r)));
        let mut rest: Vec<&str> = known[3..].iter().map(|p| p.0.as_str()).collect();
        rest.sort_unstable();
        assert_eq!(rest, ["a", "musteri", "notlar"], "no repositories");
        // An open agent's project was worked on last; two in one are one.
        let inside = root.join("eski/src");
        fs::create_dir_all(&inside).unwrap();
        let both = [session(&inside), session(&root.join("eski"))];
        let known = names(&both);
        assert_eq!((known[0].0.as_str(), known[1].0.as_str()), ("eski", "app"));
        assert_eq!(known.len(), 6);
        assert_eq!(projects(&[], &[session(Path::new("//server/x"))]), []);
        assert_eq!(projects(&[], &[session(Path::new("goreli"))]), []);
    }

    #[test]
    fn the_first_open_line_of_the_list_is_the_next_thing() {
        let temp = Temp::new("todo");
        let read = |text: &str| {
            fs::write(temp.0.join("TODO.md"), text).unwrap();
            todo(&temp.0)
        };
        assert_eq!(
            read("- [x] a\n  * [ ] b\u{202E}c\n- [ ] d"),
            Some("bc".into())
        );
        assert_eq!(
            read("# Yapılacak\n- önce bu\n- sonra"),
            Some("önce bu".into())
        );
        assert_eq!(read("- [x] a\n- [X] b\n- c"), None, "all is done");
        assert_eq!(read("düz yazı"), None);
        fs::remove_file(temp.0.join("TODO.md")).unwrap();
        assert_eq!(todo(&temp.0), None);
    }
}
