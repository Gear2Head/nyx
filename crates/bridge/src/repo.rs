//! Where the work on a project stands, for "nerede kalmıştım?": its branch, last commits, changed
//! files and what was not pushed, as Git tells them. Git only ever reads here, by fixed arguments
//! and without a shell. The repository may be anybody's, so nothing its own settings name is run or
//! fetched, and all text from it is cleaned before it is shown.

use std::{
    any::Any,
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use crate::{cards, sessions::Session};

/// The most one call of Git may print; what a list has beyond it is only known to be there.
const MAX_OUTPUT: u64 = 1 << 20;
/// As much of the names of all files in a project.
const MAX_NAMES: u64 = 16 << 20;
/// The most of a list of things to do that is read.
const MAX_TODO: u64 = 64 << 10;
/// Folders looked at for repositories, and how deep below a chosen one: "Projects\client\app".
const MAX_FOLDERS: usize = 2000;
const DEPTH: usize = 2;
const MAX_FILTERS: usize = 32;
/// The most linked work trees of one repository that are known.
const MAX_TREES: usize = 64;
/// What is looked through for other repositories before Git may look at the files: how many files
/// and folders, for how long, and how many repositories.
const MAX_ENTRIES: usize = 200_000;
const SEARCH: Duration = Duration::from_secs(3);
const MAX_NESTED: usize = 100;
/// Folders that hold so much that Git is asked first whether it passes over them, and how many.
const BIG: &[&str] = &[
    "node_modules",
    "target",
    "build",
    "dist",
    ".venv",
    "venv",
    ".next",
    ".gradle",
];
const MAX_BIG: usize = 64;
/// How many times it is asked so, and the most links to folders.
const MAX_ASKED: usize = 4;
const MAX_LINKS: usize = 256;
const COMMITS: &str = "-2";
const NAMES: usize = 2;
/// What the five lines of the island's pill hold, and how many characters one has about.
const ROWS: usize = 5;
const ROW: usize = 36;

pub const NO_GIT: &str = "Git kurulu değil ya da bulunamadı.";
const FAILED: &str = "Git bu projeyi okuyamadı.";
const SLOW: &str = "Git zamanında yanıt vermedi.";
const UNSAFE: &str = "Bu projenin git ayarları alışılmadık; güvenli olmadığı için bakmadım.";
const SHARED: &str =
    "Bu proje commit'lerini başka bir depodan alıyor (git clone --shared); böylesine bakmıyorum.";
const PARTIAL: &str = "Bu proje kısmi bir klon (partial clone) ve bu Git sürümü eksiğini ağdan \
     isteyebilir; bakmam için Git'i güncelle.";
/// Why the changed files are not told.
const NESTED: &str = "içindeki başka bir depo ya da bağlantı dışarıya çıkabilir";
const CLOSED: &str = "içinde açılamayan bir klasör var";
const BIG_ONE: &str = "klasör çok büyük";

/// How long a look may take in all, and whether anybody still waits for it.
#[derive(Clone, Copy)]
pub struct Limit<'a> {
    pub until: Instant,
    pub stop: &'a AtomicBool,
}

impl Limit<'_> {
    pub fn over(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || Instant::now() >= self.until
    }
}

/// A folder that may be a project.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub dir: PathBuf,
    /// The work tree the repository was made in, whose name the linked ones go by as well; `dir`
    /// itself for most.
    pub main: PathBuf,
    /// When Git last changed something in it; `None` without a repository.
    pub touched: Option<SystemTime>,
}

impl Project {
    /// The folder's name, after that of the repository when it is a linked work tree.
    pub fn name(&self) -> String {
        let name = |dir: &Path| {
            let name = dir.file_name().unwrap_or_default();
            clean(&name.to_string_lossy(), 40)
        };
        if same(&self.dir, &self.main) {
            name(&self.dir)
        } else {
            format!("{} ({})", name(&self.main), name(&self.dir))
        }
    }
}

/// The folders in `roots`, which the user chose, those of the open agent `sessions`, and the other
/// work trees of their repositories. The one the user worked on last comes first: that of the
/// newest session, then by what Git changed.
pub fn projects(
    roots: &[PathBuf],
    sessions: &[Session],
    limit: Limit,
) -> Result<Vec<Project>, String> {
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
            if limit.over() {
                return Err(SLOW.into());
            }
            let repo = there(&dir.join(".git"));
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
    let mut looked: Vec<PathBuf> = Vec::new();
    for at in 0..found.len() {
        if limit.over() {
            return Err(SLOW.into());
        }
        if found[at].touched.is_some()
            && let Ok((_, common)) = place(&found[at].dir)
            && !looked.iter().any(|other| same(other, &common))
        {
            for tree in trees(&common) {
                add(&mut found, &tree);
            }
            looked.push(common);
        }
    }
    found[open..].sort_by_key(|p| std::cmp::Reverse(p.touched));
    Ok(found)
}

fn add(found: &mut Vec<Project>, dir: &Path) {
    if !found.iter().any(|p| same(&p.dir, dir)) {
        found.push(Project {
            dir: dir.to_owned(),
            main: match place(dir) {
                // That of a submodule lies in the repository around it.
                Ok((folder, common)) if folder != common || folder.ends_with(".git") => {
                    main(&common)
                }
                _ => dir.to_owned(),
            },
            touched: touched(dir),
        });
    }
}

/// Whether two paths are of one folder, which Git and an agent may write in other letters.
pub fn same(one: &Path, other: &Path) -> bool {
    let plain = |path: &Path| path.to_string_lossy().to_uppercase();
    one == other || cfg!(windows) && plain(one) == plain(other)
}

/// The work tree the repository in `common` was made in; a bare one has none and is it itself.
fn main(common: &Path) -> PathBuf {
    match common.parent() {
        Some(tree) if common.file_name().is_some_and(|name| name == ".git") => tree.to_owned(),
        _ => common.to_owned(),
    }
}

/// The work trees of the repository in `common`, but for those that are gone or another's.
fn trees(common: &Path) -> Vec<PathBuf> {
    let main = main(common);
    let mut found = Vec::new();
    if main != common {
        found.push(main);
    }
    let listed = common.join("worktrees");
    if fs::symlink_metadata(&listed).is_ok_and(|m| m.is_dir()) {
        for entry in fs::read_dir(listed)
            .into_iter()
            .flatten()
            .flatten()
            .take(MAX_TREES)
        {
            let id = entry.path();
            let tree = named(&id.join("gitdir"), "")
                .ok()
                .and_then(|dot| near(&id, &dot))
                .filter(|dot| dot.file_name().is_some_and(|name| name == ".git"))
                .and_then(|dot| Some(dot.parent()?.to_owned()));
            if let Some(tree) = tree
                && place(&tree).is_ok_and(|(_, of)| same(&of, common))
            {
                found.push(tree);
            }
        }
    }
    found
}

/// Whether something is at `path`, a link too: it is not followed.
fn there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Where the `path` that one of Git's files in `base` names is, if it is a plain one on this PC
/// with no link on the way. No link and no other computer is touched to tell.
fn near(base: &Path, path: &str) -> Option<PathBuf> {
    // A drive's letter has the only colon; "\\??\\" and streams are no plain paths.
    let odd = |(at, c)| c == '?' || c == ':' && at != 1;
    let drive = path.as_bytes().get(1) == Some(&b':');
    if cards::remote(Path::new(path))
        || path.char_indices().any(odd)
        || drive && !matches!(path.as_bytes().get(2), Some(b'/' | b'\\'))
    {
        return None;
    }
    let whole = base.join(path);
    // Another name Windows has for a folder would hide which one it is.
    if cards::remote(&whole) || path.split(['/', '\\']).any(short) {
        return None;
    }
    let mut at = PathBuf::new();
    for part in whole.components() {
        match part {
            Component::ParentDir => {
                at.pop();
            }
            Component::CurDir => {}
            part => at.push(part),
        }
        let linked = || fs::symlink_metadata(&at).is_ok_and(|m| m.is_symlink());
        // `base` itself was come to in a way the user chose.
        if matches!(part, Component::Normal(_)) && !base.starts_with(&at) && linked() {
            return None;
        }
    }
    Some(at)
}

/// Where Git keeps what is of the work tree `dir` alone, and what all of its repository share.
fn place(dir: &Path) -> Result<(PathBuf, PathBuf), String> {
    let dot = dir.join(".git");
    let kind = fs::symlink_metadata(&dot).map_err(|_| FAILED)?;
    let folder = if kind.is_dir() {
        dot
    } else {
        near(dir, &named(&dot, "gitdir: ")?).ok_or(UNSAFE)?
    };
    let other = folder.join("commondir");
    let common = if there(&other) {
        near(&folder, &named(&other, "")?).ok_or(UNSAFE)?
    } else {
        folder.clone()
    };
    Ok((folder, common))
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
    if !there(&dir.join(".git")) {
        return None;
    }
    let newest = place(dir).ok().and_then(|(folder, _)| {
        ["index", "HEAD", "logs/HEAD"]
            .iter()
            .filter_map(|name| {
                let file = fs::symlink_metadata(folder.join(name)).ok()?;
                file.modified().ok()
            })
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
    /// For all its calls together.
    pub limit: Limit<'a>,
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
    /// Why the changed files were not looked at.
    pub unseen: Option<&'static str>,
    pub unpushed: Unpushed,
    pub todo: Option<String>,
}

/// Asks Git where the project in `dir` stands. Blocks, so never on the UI thread.
pub fn look(dir: &Path, git: &Git) -> Result<State, String> {
    let mut search = Search {
        git,
        left: MAX_ENTRIES,
        until: (Instant::now() + SEARCH).min(git.limit.until),
        safe: Vec::new(),
    };
    let guard = guard(dir, &mut search)?;
    let unseen = search.files(dir, &guard).err();
    let ask = |args: &[&str]| {
        let mut command = command(git, dir);
        command.args(&guard).args(args);
        if unseen.is_some() {
            // With no list of files Git looks at none in the project; there is nothing here.
            let none = format!("nyx-no-index-{}", std::process::id());
            command.env("GIT_INDEX_FILE", std::env::temp_dir().join(none));
        }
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
        if unseen.is_some() {
            "--untracked-files=no"
        } else {
            "--untracked-files=normal"
        },
        "--ignore-submodules=all",
        "--no-renames",
    ])?;
    let (mut state, born) = parse_status(&status).ok_or(FAILED)?;
    if unseen.is_some() {
        (state.changed, state.more, state.unseen) = (0, false, unseen);
        state.names.clear();
    }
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

/// Looks through folders before Git does, as Git follows what other repositories in a project name,
/// even to another computer, and has no setting against it.
struct Search<'a> {
    git: &'a Git<'a>,
    /// How many more files and folders may be looked at, and until when.
    left: usize,
    until: Instant,
    /// Git's own folders that lead nowhere else.
    safe: Vec<PathBuf>,
}

impl Search<'_> {
    /// Refuses the files of the project in `dir` unless no repository and no link in it leads Git
    /// elsewhere. What Git does not go into by the `guard`'s settings is not looked through.
    fn files(&mut self, dir: &Path, guard: &[String]) -> Result<(), &'static str> {
        let tracked = self.tracked(dir, guard)?;
        let own = place(dir).ok().and_then(|(own, _)| own.canonicalize().ok());
        let own = own.ok_or(NESTED)?;
        let other = |at: &Path| at.canonicalize().is_ok_and(|at| !same(&at, &own));
        let (mut big, mut links) = (Vec::new(), Vec::new());
        let (mut nested, mut asked) = (0, 0);
        let mut open = vec![dir.to_owned()];
        loop {
            while let Some(folder) = open.pop() {
                if folder != dir && there(&folder.join(".git")) {
                    nested += 1;
                    if nested > MAX_NESTED {
                        return Err(BIG_ONE);
                    }
                    let (at, common, _) = self.repository(&folder).map_err(|_| NESTED)?;
                    // Git goes into another repository only for a file that this one tracks there.
                    if whole(&at, &common) && other(&at) && !tracks(&tracked, dir, &folder) {
                        continue;
                    }
                }
                for entry in self.list(&folder)? {
                    let (name, path) = (entry.file_name(), entry.path());
                    let kind = entry.file_type().map_err(|_| NESTED)?;
                    if name.eq_ignore_ascii_case(".git") {
                        continue;
                    }
                    if enters(kind) {
                        links.push(path);
                        if links.len() > MAX_LINKS {
                            return Err(NESTED);
                        }
                    } else if kind.is_dir() {
                        let first =
                            folder == dir || BIG.iter().any(|big| name.eq_ignore_ascii_case(big));
                        // Git looks for a repository even in one that it passes over.
                        if first
                            && asked < MAX_ASKED
                            && big.len() < MAX_BIG
                            && !there(&path.join(".git"))
                        {
                            big.push(path);
                        } else {
                            open.push(path);
                        }
                    }
                }
            }
            let (over, into) = self.sorted(dir, guard, std::mem::take(&mut links), &tracked);
            if !into.is_empty() {
                return Err(NESTED);
            }
            for link in over {
                self.behind(&link)?;
            }
            if big.is_empty() {
                return Ok(());
            }
            asked += 1;
            open = self
                .sorted(dir, guard, std::mem::take(&mut big), &tracked)
                .1;
        }
    }

    /// Refuses a `link` that Git passes over when the folder behind it is not a plain one on this PC
    /// or holds a repository that leads elsewhere, as Git looks for one there.
    fn behind(&mut self, link: &Path) -> Result<(), &'static str> {
        let to = fs::read_link(link).map_err(|_| NESTED)?;
        let to = near(link.parent().ok_or(NESTED)?, to.to_str().ok_or(NESTED)?).ok_or(NESTED)?;
        if there(&to.join(".git")) {
            // What it names may be meant from either place.
            for dir in [&to, link] {
                self.repository(dir).map_err(|_| NESTED)?;
            }
        }
        Ok(())
    }

    /// The names of the files Git tracks in `dir`, in capital letters. Its own list of them may be
    /// anybody's, and Git looks for each as it stands there.
    fn tracked(&self, dir: &Path, guard: &[String]) -> Result<Vec<String>, &'static str> {
        let mut ask = command(self.git, dir);
        ask.args(guard).args(["ls-files", "-z", "--cached"]);
        let listed = run_to(self.git, ask, MAX_NAMES).map_err(|_| BIG_ONE)?;
        if listed.cut {
            return Err(BIG_ONE);
        }
        if listed.code != Some(0) {
            return Err(NESTED);
        }
        let names = listed.text.split_terminator('\0');
        names
            .map(|name| inner(name).then(|| name.to_uppercase()).ok_or(NESTED))
            .collect()
    }

    /// The `paths` in `dir` that Git passes over, and those it does not: it goes into one with a
    /// `tracked` file, which Windows finds in any letters and Git's own answer does not.
    fn sorted(
        &self,
        dir: &Path,
        guard: &[String],
        paths: Vec<PathBuf>,
        tracked: &[String],
    ) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let named = |path: &Path| Some(format!("./{}", inside(dir, path)?));
        let names: Vec<String> = paths.iter().filter_map(|path| named(path)).collect();
        let mut passed = Vec::new();
        for names in names.chunks(MAX_BIG) {
            passed.extend(self.passed(dir, guard, names));
        }
        paths.into_iter().partition(|path| {
            named(path).is_some_and(|name| passed.contains(&name)) && !tracks(tracked, dir, path)
        })
    }

    /// Those of `names` in `dir` that Git says it passes over.
    fn passed(&self, dir: &Path, guard: &[String], names: &[String]) -> Vec<String> {
        if names.is_empty() || Instant::now() >= self.until {
            return Vec::new();
        }
        let mut ask = command(self.git, dir);
        ask.args(guard)
            .args(["-c", "core.quotePath=false", "check-ignore", "--"]);
        ask.args(names);
        match run(self.git, ask) {
            Ok(told) if !told.cut && matches!(told.code, Some(0 | 1)) => {
                told.text.lines().map(str::to_owned).collect()
            }
            // One name that it does not take, as of a file in a submodule, leaves all unanswered.
            Ok(_) if names.len() > 1 => {
                let (one, other) = names.split_at(names.len() / 2);
                let mut passed = self.passed(dir, guard, one);
                passed.extend(self.passed(dir, guard, other));
                passed
            }
            _ => Vec::new(),
        }
    }

    /// Refuses the repository of the work tree `dir` when it leads elsewhere, else tells where it
    /// is and the settings that take the rest out of it.
    fn repository(&mut self, dir: &Path) -> Result<(PathBuf, PathBuf, Vec<String>), String> {
        let (folder, common) = place(dir)?;
        let mut open: Vec<PathBuf> = [&folder, &common]
            .into_iter()
            .filter(|dir| !self.safe.iter().any(|safe| dir.starts_with(safe)))
            .cloned()
            .collect();
        while let Some(at) = open.pop() {
            let entries = self.list(&at);
            for entry in entries.map_err(|why| if why == BIG_ONE { SLOW } else { UNSAFE })? {
                let kind = entry.file_type().map_err(|_| UNSAFE)?;
                if kind.is_symlink() {
                    return Err(UNSAFE.into());
                }
                if kind.is_dir() {
                    open.push(entry.path());
                }
            }
        }
        // It names folders with more objects, whose own list may lead on to another computer.
        if there(&common.join("objects/info/alternates")) {
            return Err(SHARED.into());
        }
        let mut left_out = Vec::new();
        for file in [common.join("config"), folder.join("config.worktree")] {
            // Those of a repository with many work trees are read once.
            let read = file.starts_with(&common) && self.safe.contains(&common);
            if file.is_file() && (!read || file.starts_with(&folder)) {
                let (more, partial) = settings(self.git, &file)?;
                left_out.extend(more);
                if partial && !self.stays_here() {
                    return Err(PARTIAL.into());
                }
            }
        }
        self.safe.extend([folder.clone(), common.clone()]);
        Ok((folder, common, left_out))
    }

    /// Whether Git can be kept from fetching what a partial clone lacks. An older one does not know
    /// the setting for it, and would not say so.
    fn stays_here(&self) -> bool {
        let mut ask = command(self.git, &std::env::temp_dir());
        ask.args(["--no-lazy-fetch", "version"]);
        run(self.git, ask).is_ok_and(|told| told.code == Some(0))
    }

    /// What is in `dir`, all of it: Git may go through a folder that does not tell.
    fn list(&mut self, dir: &Path) -> Result<Vec<fs::DirEntry>, &'static str> {
        let mut found = Vec::new();
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            // Removed since it was listed.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(found),
            Err(_) => return Err(CLOSED),
        };
        for entry in entries {
            if self.left == 0 || self.git.limit.over() || Instant::now() >= self.until {
                return Err(BIG_ONE);
            }
            self.left -= 1;
            found.push(entry.map_err(|_| CLOSED)?);
        }
        Ok(found)
    }
}

/// Whether `part` of a path may be the short name Windows has for a longer one, "LONGFO~1".
fn short(part: &str) -> bool {
    let mut parts = part.split('~').skip(1);
    parts.any(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// Whether the file `name` in Git's list is one inside the project, and written as it is there:
/// "NODE_M~1" and "x." are other names Windows has for a folder.
fn inner(name: &str) -> bool {
    !name.contains(['\\', ':'])
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.ends_with(['.', ' ']) && !short(part))
}

/// The name in Git's way of the `path` in `dir`.
fn inside(dir: &Path, path: &Path) -> Option<String> {
    Some(path.strip_prefix(dir).ok()?.to_str()?.replace('\\', "/"))
}

/// Whether one of the `tracked` files of `dir` lies in its folder `path`. In capital letters names
/// are one when they are for Windows; small ones differ by their place in a word, "ς" and "σ".
fn tracks(tracked: &[String], dir: &Path, path: &Path) -> bool {
    inside(dir, path).is_none_or(|name| {
        let within = format!("{}/", name.to_uppercase());
        tracked.iter().any(|file| file.starts_with(&within))
    })
}

/// Whether Git surely takes what is in `folder` and `common` for a repository: only what it writes
/// itself, to the letter, as it goes into the folder around one that it does not take for one.
fn whole(folder: &Path, common: &Path) -> bool {
    let mut head = Vec::new();
    let read = File::open(folder.join("HEAD")).and_then(|f| f.take(4096).read_to_end(&mut head));
    let id = |line: &[u8]| matches!(line.len(), 40 | 64) && line.iter().all(u8::is_ascii_hexdigit);
    let line = head.strip_suffix(b"\n").unwrap_or(&head);
    read.is_ok()
        && (id(line) || line.starts_with(b"ref: refs/heads/"))
        && common.join("objects").is_dir()
        && common.join("refs").is_dir()
}

/// Whether Git may go through a link in a project as if it were the folder: on Windows one kind
/// of them does not look like a link to it.
fn enters(kind: fs::FileType) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        kind.is_symlink_dir()
    }
    #[cfg(not(windows))]
    {
        kind.is_symlink()
    }
}

/// Reads the settings in `file`, a repository's own, on their own, so that no other file they name
/// is opened yet. Refuses those that lead elsewhere; the ones told take the rest out. Also tells
/// whether it is a partial clone, for which Git fetches what is missing.
fn settings(git: &Git, file: &Path) -> Result<(Vec<String>, bool), String> {
    let mut list = command(git, &std::env::temp_dir());
    list.args(["config", "--no-includes", "--null", "--list", "--file"]);
    list.arg(file);
    let list = run(git, list)?;
    if list.cut || list.code != Some(0) {
        return Err(UNSAFE.into());
    }
    let (mut left_out, mut partial) = (Vec::new(), false);
    for entry in list.text.split('\0') {
        let (key, value) = match entry.split_once('\n') {
            Some((key, value)) => (key, Some(value)),
            None => (entry, None),
        };
        let extension = key.strip_prefix("extensions.");
        if key.starts_with("include.")
            || key.starts_with("includeif.")
            || extension.is_some_and(|name| !harmless(name, value))
        {
            return Err(UNSAFE.into());
        }
        partial |= key == "extensions.partialclone"
            || key.starts_with("remote.")
                && (key.ends_with(".promisor") || key.ends_with(".partialclonefilter"));
        // They may name a file on another computer.
        if ["core.excludesfile", "core.attributesfile"].contains(&key) {
            left_out.push(format!("{key}="));
        }
    }
    Ok((left_out, partial))
}

/// Whether the extension `name` of a repository changes only how Git reads what is in it. The
/// value of "refStorage" may lead to another computer, and what a new one does is not known.
fn harmless(name: &str, value: Option<&str>) -> bool {
    match name {
        "noop" | "noop-v1" | "preciousobjects" | "worktreeconfig" | "relativeworktrees" => true,
        // Looked at on its own.
        "partialclone" => true,
        "objectformat" | "compatobjectformat" => matches!(value, Some("sha1" | "sha256")),
        "refstorage" => matches!(value, Some("files" | "reftable")),
        _ => false,
    }
}

/// The settings that keep Git from running or reaching anything the repository in `dir` names, or
/// why it is not looked at.
fn guard(dir: &Path, search: &mut Search) -> Result<Vec<String>, String> {
    let git = search.git;
    let (folder, common, left_out) = search.repository(dir)?;
    // Without these Git would take the project for no repository and look further.
    if cards::line(&folder.join("HEAD")).is_none()
        || !common.join("objects").is_dir()
        || !common.join("refs").is_dir()
    {
        return Err(FAILED.into());
    }
    let mut guard = vec!["--no-pager".to_owned()];
    let mut set = |setting: String| guard.extend(["-c".to_owned(), setting]);
    for setting in [
        "core.fsmonitor=false",
        "core.hooksPath=/dev/null",
        "core.pager=cat",
        "diff.external=",
        // It may name a file on another computer.
        "diff.orderFile=/dev/null",
        "log.mailmap=false",
        "status.submoduleSummary=false",
        "submodule.recurse=false",
        "safe.bareRepository=explicit",
    ] {
        set(setting.to_owned());
    }
    left_out.into_iter().for_each(&mut set);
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
/// another one there than Nyx does, or when the file is a link.
fn named(file: &Path, start: &str) -> Result<String, String> {
    // Git would read on where a longer one is cut.
    fs::symlink_metadata(file)
        .is_ok_and(|m| m.is_file() && m.len() < MAX_TODO)
        .then(|| text(file, MAX_TODO))
        .flatten()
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

fn run(git: &Git, command: Command) -> Result<Printed, String> {
    run_to(git, command, MAX_OUTPUT)
}

/// Runs `command` and reads the first `most` bytes it prints.
fn run_to(git: &Git, mut command: Command, most: u64) -> Result<Printed, String> {
    if git.limit.over() {
        return Err(SLOW.into());
    }
    let (mut child, whole) = (git.start)(&mut command)?;
    let read = child.stdout.take().map(|stdout| {
        let (tell, told) = mpsc::channel();
        let reader = thread::Builder::new()
            .name("nyx-git".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                let read = stdout.take(most + 1).read_to_end(&mut bytes);
                // Fails only when it took too long.
                let _ = tell.send(read.map(|_| bytes));
            });
        reader.map_err(|_| FAILED)?;
        loop {
            match told.recv_timeout(Duration::from_millis(50)) {
                Ok(read) => break read.map_err(|_| FAILED),
                Err(mpsc::RecvTimeoutError::Timeout) if !git.limit.over() => {}
                Err(_) => break Err(SLOW),
            }
        }
    });
    let cut = matches!(&read, Some(Ok(bytes)) if bytes.len() as u64 > most);
    let mut code = None;
    if let Some(Ok(_)) = read
        && !cut
    {
        // All was printed, so it is about to end.
        while !git.limit.over() {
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
    if code.is_none() && !cut && git.limit.over() {
        return Err(SLOW.into());
    }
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
        unseen: None,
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
        [] => match state.unseen {
            Some(why) => format!("{}: {why}", files(state)),
            None => files(state),
        },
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
    if state.unseen.is_some() {
        return "değişen dosyalara bakmadım".into();
    }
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
            unseen: None,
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

    static NEVER: AtomicBool = AtomicBool::new(false);

    fn limit(seconds: u64) -> Limit<'static> {
        Limit {
            until: Instant::now() + Duration::from_secs(seconds),
            stop: &NEVER,
        }
    }

    fn git() -> Git<'static> {
        Git {
            program: program(&std::env::var_os("PATH").unwrap()).expect("these tests need Git"),
            start: &start,
            limit: limit(60),
        }
    }

    /// As `look`, a few times again while the search's own seconds ran out, as they do on a busy
    /// PC: it then tells the files or the repository as unseen.
    fn look(dir: &Path, git: &Git) -> Result<State, String> {
        for _ in 0..4 {
            let began = Instant::now();
            let told = super::look(dir, git);
            let doubtful = match &told {
                Ok(state) => state.unseen.is_some(),
                Err(why) => why == SLOW,
            };
            if !doubtful || began.elapsed() < SEARCH {
                return told;
            }
        }
        super::look(dir, git)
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
        for key in ["remote.o.promisor", "remote.o.partialCloneFilter"] {
            does(&dir, &["config", key, "true"]);
            // Told only by a Git that can be kept from fetching.
            let able = plain(&dir, &["--no-lazy-fetch", "version"]);
            let told = look(&dir, &git()).map(|state| state.commits.len());
            let told_so = if able { Ok(1) } else { Err(PARTIAL.into()) };
            assert_eq!(told, told_so, "{key}");
            fs::write(&config, &before).unwrap();
        }
        does(&dir, &["config", "filter.a=b.clean", "x"]);
        assert_eq!(look(&dir, &git()), Err(UNSAFE.into()));
        fs::write(&config, &before).unwrap();
        assert!(look(&dir, &git()).is_ok());
        let far = dir.join(".git/objects/info/alternates");
        fs::create_dir_all(far.parent().unwrap()).unwrap();
        fs::write(&far, "\"//server/share\"\n").unwrap();
        assert_eq!(look(&dir, &git()), Err(SHARED.into()));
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
                limit: limit(wait),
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
            ..Session::default()
        };
        let names = |sessions: &[Session]| {
            let known = projects(std::slice::from_ref(&root), sessions, limit(60)).unwrap();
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
        for elsewhere in ["//server/x", "goreli"] {
            let sessions = [session(Path::new(elsewhere))];
            assert_eq!(projects(&[], &sessions, limit(60)), Ok(vec![]));
        }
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

    #[test]
    fn an_extension_or_a_file_of_the_settings_that_leads_elsewhere_is_not_followed() {
        let temp = Temp::new("extension");
        let (dir, _, _) = trapped(&temp, "extension");
        let config = dir.join(".git/config");
        let before = fs::read_to_string(&config).unwrap();
        let with = |line: &str| {
            let text = before.replace("repositoryformatversion = 0", "repositoryformatversion = 1");
            fs::write(&config, format!("{text}[extensions]\n\t{line}\n")).unwrap();
            look(&dir, &git())
        };
        for line in [
            "refStorage = files:////host/share/x",
            "refStorage = reftable://x",
            "refStorage",
            "objectFormat = //host/share",
            "yeni = true",
        ] {
            assert_eq!(with(line), Err(UNSAFE.into()), "{line}");
        }
        assert!(with("preciousObjects = true").is_ok());
        assert!(with("objectFormat = sha1").is_ok());
        // Git fails when it cannot open this one, so it is seen to try.
        fs::write(&config, &before).unwrap();
        does(&dir, &["config", "diff.orderFile", "//host/share/x"]);
        assert!(!plain(&dir, &["status"]));
        assert_eq!(look(&dir, &git()).unwrap().changed, 1);
    }

    #[test]
    fn a_link_in_the_folder_of_git_is_not_followed() {
        let temp = Temp::new("link");
        let dir = repo(&temp, "link");
        commit(&dir, "a", "Bir");
        #[cfg(unix)]
        {
            let refs = dir.join(".git/hooks/x");
            fs::create_dir_all(refs.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink("//host/share/x", &refs).unwrap();
            assert_eq!(look(&dir, &git()), Err(UNSAFE.into()));
            fs::remove_file(refs).unwrap();
            assert!(look(&dir, &git()).is_ok());
            // Nor is one on the way to it.
            let tree = temp.at("agac");
            std::os::unix::fs::symlink(&dir, temp.0.join("yol")).unwrap();
            fs::write(tree.join(".git"), "gitdir: ../yol/.git\n").unwrap();
            assert_eq!(look(&tree, &git()), Err(UNSAFE.into()));
        }
        #[cfg(windows)]
        {
            let refs = dir.join(".git/refs/heads/x");
            link(&refs, &temp.at("bos"));
            assert_eq!(look(&dir, &git()), Err(UNSAFE.into()));
            fs::remove_dir(refs).unwrap();
            // Git may take one among the files for a folder.
            link(&dir.join("yol"), &temp.at("bos"));
            assert_eq!(look(&dir, &git()).unwrap().unseen, Some(NESTED));
        }
    }

    #[test]
    fn only_plain_names_are_looked_for() {
        for name in ["a", "a/b c.rs", ".github/x~", "a~b/c", "ş/..x"] {
            assert!(inner(name), "{name}");
        }
        for name in [
            "//host/share/f",
            "/a",
            r"\\host\x",
            r"a\b",
            "C:/x",
            "a:b",
            "../x",
            "a/../b",
            "a//b",
            "NODE_M~1/x",
            "node_modules./x",
            "node_modules /x",
            "",
        ] {
            assert!(!inner(name), "{name}");
        }
    }

    /// Has the list of files name `path` as another repository, whatever Git thinks of it.
    fn lists(dir: &Path, path: &str) {
        let index = dir.join(".git/index");
        let _ = fs::remove_file(&index);
        // As long as the path, which then takes its place.
        let safe = "z".repeat(path.len());
        let id = "0123456789012345678901234567890123456789";
        let info = format!("160000,{id},{safe}");
        does(dir, &["update-index", "--add", "--cacheinfo", &info]);
        does(dir, &["config", "index.skipHash", "true"]);
        let mut bytes = fs::read(&index).unwrap();
        let at = bytes
            .windows(safe.len())
            .position(|part| part == safe.as_bytes());
        let at = at.unwrap();
        bytes[at..at + safe.len()].copy_from_slice(path.as_bytes());
        // Git takes a sum of zeros for none.
        let end = bytes.len();
        bytes[end - 20..].fill(0);
        fs::write(index, bytes).unwrap();
    }

    #[test]
    fn git_s_own_list_of_files_leads_nowhere_else() {
        let temp = Temp::new("index");
        let dir = repo(&temp, "p");
        commit(&dir, ".gitignore", "node_modules/\n");
        lists(&dir, "//host/share/f");
        let state = look(&dir, &git()).unwrap();
        assert_eq!((state.unseen, state.changed), (Some(NESTED), 0));
        // Windows finds this one in the folder of small letters, which Git is said to pass over.
        let deep = dir.join("node_modules/x");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join(".git"), "gitdir: //host/share/x\n").unwrap();
        lists(&dir, "NODE_MODULES/x");
        assert_eq!(look(&dir, &git()).unwrap().unseen, Some(NESTED));
        // Small letters are not enough to tell: "Σ" ends a word as "ς".
        let deep = dir.join("aσ/node_modules/x");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join(".git"), "gitdir: //host/share/x\n").unwrap();
        lists(&dir, "aΣ/node_modules/x");
        assert_eq!(look(&dir, &git()).unwrap().unseen, Some(NESTED));
        lists(&dir, "node/x");
        assert_eq!(look(&dir, &git()).unwrap().unseen, None);
    }

    /// Makes a link to a folder at `at`.
    fn link(at: &Path, to: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, at).unwrap();
        #[cfg(windows)]
        {
            let made = Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                // To `cmd` a `/` begins a switch.
                .args([at, to].map(|path| path.components().collect::<PathBuf>()))
                .stdout(Stdio::null())
                .status();
            assert!(made.unwrap().success());
        }
    }

    #[test]
    fn what_git_does_not_go_into_is_no_reason_to_refuse_the_files() {
        let temp = Temp::new("into");
        let dir = repo(&temp, "p");
        commit(&dir, ".gitignore", "cikti/\nyol\n");
        let unseen = || look(&dir, &git()).unwrap().unseen;
        let far = temp.at("uzak");
        // In another repository, and in a folder that is passed over.
        let inner = dir.join("ic");
        fs::create_dir_all(inner.join("alt/s")).unwrap();
        does(&inner, &["init", "-q", "-b", "ana"]);
        link(&inner.join("bag"), &far);
        fs::create_dir_all(dir.join("cikti/x")).unwrap();
        link(&dir.join("cikti/x/bag"), &far);
        fs::write(inner.join("alt/s/.git"), "gitdir: //host/share/x\n").unwrap();
        assert_eq!(unseen(), None);
        // Git goes into the other one for a file of this one, or when it is no whole repository.
        lists(&dir, "ic/alt/s");
        assert_eq!(unseen(), Some(NESTED));
        lists(&dir, "baska");
        assert_eq!(unseen(), None);
        let head = inner.join(".git/HEAD");
        let before = fs::read(&head).unwrap();
        // The last ones only look like what Git takes.
        let id = "0123456789012345678901234567890123456789";
        for odd in [
            "x\n",
            " ref: refs/heads/ana\n",
            "\tref: refs/heads/ana\n",
            &format!(" {id}\n"),
        ] {
            fs::write(&head, odd).unwrap();
            assert_eq!(unseen(), Some(NESTED), "{odd:?}");
        }
        fs::write(&head, format!("{id}\n")).unwrap();
        assert_eq!(unseen(), None);
        fs::write(&head, before).unwrap();
        assert_eq!(unseen(), None);

        // A link of its own that is passed over, until what is behind it leads elsewhere.
        link(&dir.join("yol"), &far);
        assert_eq!(unseen(), None);
        fs::write(far.join(".git"), "gitdir: //host/share/x\n").unwrap();
        assert_eq!(unseen(), Some(NESTED));
        fs::remove_file(far.join(".git")).unwrap();
        fs::write(dir.join(".gitignore"), "cikti/\n").unwrap();
        assert_eq!(unseen(), Some(NESTED), "not passed over");
    }

    #[test]
    fn the_folder_with_the_project_s_own_repository_is_looked_through() {
        let temp = Temp::new("own");
        let dir = repo(&temp, "p");
        commit(&dir, "a", "Bir");
        // Git goes into the folder that holds it, as that is no other repository.
        let holds = dir.join("uzunklasor");
        fs::create_dir_all(holds.join("y")).unwrap();
        fs::rename(dir.join(".git"), holds.join(".git")).unwrap();
        fs::write(holds.join("y/.git"), "gitdir: //host/share/x\n").unwrap();
        fs::write(dir.join(".git"), "gitdir: uzunklasor/.git\n").unwrap();
        assert_eq!(look(&dir, &git()).unwrap().unseen, Some(NESTED));
        fs::write(dir.join(".git"), "gitdir: UZUNKL~1/.git\n").unwrap();
        assert_eq!(look(&dir, &git()), Err(UNSAFE.into()));
        // One too long to be read whole is not read at all.
        let long = "uzunklasor/../".repeat(MAX_TODO as usize / 14 + 1);
        fs::write(dir.join(".git"), format!("gitdir: {long}uzunklasor/.git\n")).unwrap();
        assert_eq!(look(&dir, &git()), Err(UNSAFE.into()));
    }

    #[test]
    fn a_name_git_does_not_take_leaves_the_others_answered() {
        let temp = Temp::new("answer");
        let dir = repo(&temp, "p");
        commit(&dir, ".gitignore", "build/\ntarget/\n");
        for name in ["build", "target", "ic", "src"] {
            fs::create_dir_all(dir.join(name)).unwrap();
        }
        lists(&dir, "ic");
        let git = git();
        let search = Search {
            git: &git,
            left: 9,
            until: Instant::now() + Duration::from_secs(60),
            safe: Vec::new(),
        };
        let names = ["./build", "./ic/target", "./src", "./target"].map(str::to_owned);
        assert!(!plain(
            &dir,
            &["check-ignore", "--", "./build", "./ic/target"]
        ));
        assert_eq!(search.passed(&dir, &[], &names), ["./build", "./target"]);
    }

    #[test]
    fn a_folder_that_does_not_tell_what_is_in_it_is_told() {
        let git = git();
        let mut search = Search {
            git: &git,
            left: 9,
            until: Instant::now() + Duration::from_secs(60),
            safe: Vec::new(),
        };
        let temp = Temp::new("closed");
        fs::write(temp.0.join("a"), "").unwrap();
        // A file cannot be listed, by an administrator neither.
        assert_eq!(search.list(&temp.0.join("a")).err(), Some(CLOSED));
        assert!(search.list(&temp.0.join("yok")).is_ok_and(|l| l.is_empty()));
    }

    #[test]
    fn only_a_plain_path_on_this_pc_is_near() {
        let base = std::env::temp_dir();
        for path in [
            "//host/x",
            r"\\host\x",
            r"\/host/x",
            r"\\?\UNC\host\x",
            r"\??\UNC\host\x",
            "C:x",
            "a:b",
            "a/b:c",
            "LONGFO~1/.git",
            r"..\LONGFO~12\.git",
        ] {
            assert_eq!(near(&base, path), None, "{path}");
        }
        assert_eq!(near(&base, "a/./b/../c"), Some(base.join("a").join("c")));
    }

    #[test]
    fn a_repository_inside_that_leads_elsewhere_keeps_git_from_the_files_alone() {
        let temp = Temp::new("nested");
        let dir = repo(&temp, "nested");
        commit(&dir, ".gitignore", "node_modules/\n");
        let far = temp.at("uzak");
        does(&far, &["init", "-q", "--bare"]);
        does(&dir, &["remote", "add", "origin", "../uzak"]);
        does(&dir, &["push", "-q", "-u", "origin", "ana"]);
        // A whole one inside, which the project tracks.
        let inner = dir.join("ic");
        fs::create_dir_all(&inner).unwrap();
        does(&inner, &["init", "-q", "-b", "ana"]);
        commit(&inner, "b", "İçteki");
        does(&dir, &["add", "ic"]);
        does(&dir, &["commit", "-q", "-m", "Alt depo"]);
        fs::write(dir.join("yeni"), "x").unwrap();
        // Git passes over what is in here.
        let deep = dir.join("node_modules/a");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join(".git"), "gitdir: //host/share/x\n").unwrap();
        let state = look(&dir, &git()).unwrap();
        assert_eq!((state.unseen, state.changed), (None, 1));

        let unseen = |case: &str| {
            let state = look(&dir, &git()).unwrap();
            assert_eq!(state.unseen, Some(NESTED), "{case}");
            assert_eq!((state.changed, state.names.len()), (0, 0), "{case}");
            assert_eq!(state.head, Head::Branch("ana".into()), "{case}");
            assert_eq!(state.unpushed, Unpushed::Count(1), "{case}");
            assert_eq!(state.commits.len(), 2, "{case}");
        };
        let config = inner.join(".git/config");
        let before = fs::read_to_string(&config).unwrap();
        let text = before.replace("repositoryformatversion = 0", "repositoryformatversion = 1");
        let text = format!("{text}[extensions]\n\trefStorage = files:////host/share/x\n");
        fs::write(&config, text).unwrap();
        unseen("its settings");
        fs::write(&config, before).unwrap();
        fs::write(inner.join(".git/commondir"), "//host/share/x\n").unwrap();
        unseen("its other folder");
        fs::remove_file(inner.join(".git/commondir")).unwrap();
        assert_eq!(look(&dir, &git()).unwrap().unseen, None);
        fs::rename(inner.join(".git"), temp.0.join("eski")).unwrap();
        fs::write(inner.join(".git"), "gitdir: //host/share/x\n").unwrap();
        unseen("a tracked one");
        fs::remove_file(inner.join(".git")).unwrap();
        let new = dir.join("bir/iki");
        fs::create_dir_all(&new).unwrap();
        fs::write(new.join(".git"), "gitdir: //host/share/x\n").unwrap();
        unseen("a new one");
        fs::remove_file(new.join(".git")).unwrap();
        // Git looks at one that it passes over itself, and into those it does not.
        let over = dir.join("node_modules/.git");
        fs::write(&over, "gitdir: //host/share/x\n").unwrap();
        unseen("one passed over");
        fs::remove_file(over).unwrap();
        fs::write(dir.join(".gitignore"), "").unwrap();
        unseen("one no longer passed over");

        let (line, aloud) = told("p", &look(&dir, &git()).unwrap(), NOW);
        let why = format!("değişen dosyalara bakmadım: {NESTED}");
        assert!(line.contains(&why), "{line}");
        assert!(aloud.ends_with("değişen dosyalara bakmadım, 1 commit gönderilmemiş."));
    }

    #[test]
    fn a_folder_too_big_to_look_through_is_left_to_nobody() {
        let temp = Temp::new("big");
        does(&temp.0, &["init", "-q"]);
        // With the folder of Git there are 20.
        for n in 0..19 {
            fs::write(temp.0.join(n.to_string()), "").unwrap();
        }
        let git = git();
        let files = |left: usize, until: Instant| {
            let mut search = Search {
                git: &git,
                left,
                until,
                safe: Vec::new(),
            };
            search.files(&temp.0, &[])
        };
        let later = Instant::now() + Duration::from_secs(60);
        assert_eq!(files(20, later), Ok(()));
        assert_eq!(files(19, later), Err(BIG_ONE));
        assert_eq!(files(20, Instant::now()), Err(BIG_ONE));
    }

    #[test]
    fn one_deadline_and_one_stop_are_for_the_whole_look() {
        let temp = Temp::new("deadline");
        let dir = repo(&temp, "p");
        commit(&dir, "a", "Bir");
        let calls = std::cell::Cell::new(0);
        let slowly = |command: &mut Command| {
            calls.set(calls.get() + 1);
            // Long beside what Git itself takes on a busy PC.
            thread::sleep(Duration::from_secs(2));
            start(command)
        };
        let late = Git {
            start: &slowly,
            limit: limit(5),
            ..git()
        };
        assert_eq!(super::look(&dir, &late), Err(SLOW.into()));
        assert!((2..=3).contains(&calls.get()), "{}", calls.get());

        // Nobody waits any more after the first call.
        let stop = AtomicBool::new(false);
        calls.set(0);
        let stopping = |command: &mut Command| {
            calls.set(calls.get() + 1);
            stop.store(true, Ordering::Relaxed);
            start(command)
        };
        let left = Limit {
            stop: &stop,
            ..limit(60)
        };
        let left_alone = Git {
            start: &stopping,
            limit: left,
            ..git()
        };
        assert!(look(&dir, &left_alone).is_err());
        assert_eq!(calls.get(), 1);
        assert_eq!(
            projects(std::slice::from_ref(&temp.0), &[], left),
            Err(SLOW.into())
        );
        assert!(projects(std::slice::from_ref(&temp.0), &[], limit(0)).is_err());
    }

    #[test]
    fn the_other_work_trees_of_a_repository_are_known_by_its_name() {
        let temp = Temp::new("trees");
        let root = temp.at("Projects");
        let main = root.join("proje");
        fs::create_dir_all(&main).unwrap();
        does(&main, &["init", "-q", "-b", "ana"]);
        commit(&main, "a", "Bir");
        let tree = temp.at("baska").join("agac");
        let to = tree.to_str().unwrap();
        does(&main, &["worktree", "add", "-q", "-b", "yan", to]);
        // Neither one elsewhere nor one that is of another repository.
        let other = repo(&temp, "yabanci");
        commit(&other, "a", "Bir");
        for (id, path) in [
            ("x", "//host/share/x/.git".to_owned()),
            ("y", format!("{}/.git", other.to_str().unwrap())),
            ("z", "/yok/.git".to_owned()),
        ] {
            let listed = main.join(".git/worktrees").join(id);
            fs::create_dir_all(&listed).unwrap();
            fs::write(listed.join("gitdir"), format!("{path}\n")).unwrap();
        }
        let old = SystemTime::now() - Duration::from_secs(1000);
        for file in ["index", "HEAD", "logs/HEAD"] {
            let file = File::options()
                .write(true)
                .open(main.join(".git").join(file));
            file.unwrap().set_modified(old).unwrap();
        }
        let known = projects(std::slice::from_ref(&root), &[], limit(60)).unwrap();
        let names: Vec<String> = known.iter().map(Project::name).collect();
        assert_eq!(names, ["proje (agac)", "proje"], "the last touched first");
        assert!(known.iter().all(|p| same(&p.main, &main)));
        let state = look(&known[0].dir, &git()).unwrap();
        assert_eq!(state.head, Head::Branch("yan".into()));
        // One inside another goes by its own name.
        does(
            &main,
            &["submodule", "add", "-q", other.to_str().unwrap(), "alt"],
        );
        let inside = projects(&[main.join("alt")], &[], limit(60)).unwrap();
        assert_eq!(inside[0].name(), "alt");
        // The repository is found from the other one as well.
        let from = projects(&[tree], &[], limit(60)).unwrap();
        assert_eq!(from.len(), 2);
    }
}
