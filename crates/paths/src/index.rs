//! The index: names, not contents, of what lies in the chosen folders. It is built by whoever
//! asks first and again only after `notify` saw a name change, so an idle Nyx reads no disk.
//! Building walks folders, so it never belongs on the UI thread.

use std::{
    collections::HashMap,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

use ignore::{DirEntry, WalkBuilder};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher, event::ModifyKind};

use crate::MAX_ROOTS;

/// The most entries kept, shared evenly between the chosen folders.
const MAX_ENTRIES: usize = 60_000;
/// How deep below a chosen folder the index goes.
const MAX_DEPTH: usize = 10;
const SYSTEM: u32 = 0x4;
/// Folders of made or fetched files, which nobody asks for by name.
const SKIPPED: &[&str] = &[
    "node_modules",
    "target",
    "__pycache__",
    "AppData",
    "$Recycle.Bin",
    "System Volume Information",
];
/// What Turkish Windows shows for its folders, whose names on disk are English.
const ALIASES: &[(&str, &str)] = &[
    ("desktop", "masaustu"),
    ("documents", "belgeler"),
    ("downloads", "indirilenler"),
    ("pictures", "resimler"),
    ("projects", "projeler"),
];

pub(crate) struct Entry {
    pub root: usize,
    pub rel: String,
    /// The folder it lies in, as an index of [`Finder::entries`]; none for a chosen folder.
    pub parent: Option<usize>,
    pub folder: bool,
    /// The folded words of its name, the extension's last.
    pub words: Vec<String>,
    /// How many of `words` come before the extension.
    pub stem: usize,
    /// A second name, for a chosen folder in [`ALIASES`].
    pub alias: Option<String>,
}

pub struct Finder {
    pub(crate) roots: Vec<PathBuf>,
    pub(crate) entries: Vec<Entry>,
    /// Some entries were past [`MAX_ENTRIES`] and are not in it.
    partial: bool,
    /// The folders asked for and when each was made, to see one come, go or be replaced.
    chosen: Vec<PathBuf>,
    made: Vec<Option<SystemTime>>,
    /// A name changed since the last walk.
    stale: Arc<AtomicBool>,
    /// A chosen folder was removed or could not be watched on; its watch is over.
    lost: Arc<AtomicBool>,
    /// None when Windows refused to watch; every question then walks again.
    watcher: Option<RecommendedWatcher>,
}

impl Finder {
    /// Indexes `roots`, at most [`MAX_ROOTS`]; one that is gone, not allowed or inside another
    /// is left out.
    pub fn new(roots: &[PathBuf]) -> Self {
        // Read first, so a change from here on is seen at the next question.
        let made = made(roots);
        let kept = outermost(roots);
        // Watched before the walk, so a change during it is not missed.
        let stale = Arc::new(AtomicBool::new(false));
        let lost = Arc::new(AtomicBool::new(false));
        let watcher = watch(&kept, stale.clone(), lost.clone()).ok();
        let mut finder = Self {
            roots: kept,
            entries: Vec::new(),
            partial: false,
            chosen: roots.to_vec(),
            made,
            stale,
            lost,
            watcher,
        };
        finder.walk();
        finder
    }

    /// Whether `root` is one of the folders indexed.
    pub fn has(&self, root: &Path) -> bool {
        self.roots.iter().any(|r| r == root)
    }

    /// Whether the folders were too big to index whole, so nothing found may only mean unread.
    pub fn partial(&self) -> bool {
        self.partial
    }

    /// Walks again if a name changed since the last time, and starts anew if a chosen folder
    /// came, went or was replaced, as its watch does not follow.
    pub fn refresh(&mut self) {
        if self.lost.load(Ordering::Acquire) || made(&self.chosen) != self.made {
            *self = Self::new(&std::mem::take(&mut self.chosen));
        } else if self.stale.swap(false, Ordering::AcqRel) || self.watcher.is_none() {
            self.walk();
        }
    }

    fn walk(&mut self) {
        let share = MAX_ENTRIES / self.roots.len().max(1);
        self.entries.clear();
        self.partial = false;
        for (n, root) in self.roots.iter().enumerate() {
            self.partial |= walk(n, root, share, &mut self.entries);
        }
    }
}

/// `roots`, at most [`MAX_ROOTS`], without one that is gone, not allowed or inside another.
pub(crate) fn outermost(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut kept: Vec<PathBuf> = Vec::new();
    let mut real: Vec<PathBuf> = roots
        .iter()
        .take(MAX_ROOTS)
        .filter_map(|root| crate::unmoved(root).ok())
        .collect();
    // Outer folders first, so the inner ones are seen as inside.
    real.sort_by_key(|root| root.components().count());
    for root in real {
        if !kept.iter().any(|k| nyx_kubra::root::inside(k, &root)) {
            kept.push(root);
        }
    }
    kept
}

/// Adds `root` and at most `limit` entries below it. Links and junctions are not followed, and
/// hidden, system and git-ignored entries are left out. `true` when more were there.
fn walk(n: usize, root: &Path, limit: usize, entries: &mut Vec<Entry>) -> bool {
    let mut folders: HashMap<PathBuf, usize> = HashMap::new();
    let walk = WalkBuilder::new(root)
        .max_depth(Some(MAX_DEPTH))
        .follow_links(false)
        .filter_entry(|entry| entry.depth() == 0 || wanted(entry))
        .build();
    // An unreadable folder is left out; the rest is still worth having.
    for (read, entry) in walk.flatten().enumerate() {
        if read == limit {
            return true;
        }
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        // A name that is not Unicode cannot be said.
        let (Some(rel), Some(name)) = (rel.to_str(), path.file_name().and_then(|n| n.to_str()))
        else {
            continue;
        };
        let folder = entry.file_type().is_some_and(|t| t.is_dir());
        let words = words(name);
        let stem = match name.rsplit_once('.') {
            Some((stem, _)) if !folder => self::words(stem).len(),
            _ => words.len(),
        };
        let top = entry.depth() == 0;
        let alias = alias(name).filter(|_| top).map(str::to_owned);
        if folder {
            folders.insert(path.to_owned(), entries.len());
        }
        entries.push(Entry {
            root: n,
            rel: rel.to_owned(),
            parent: path.parent().and_then(|p| folders.get(p)).copied(),
            folder,
            words,
            stem,
            alias,
        });
    }
    false
}

/// The Turkish name of a chosen folder called `name`, folded.
pub(crate) fn alias(name: &str) -> Option<&'static str> {
    ALIASES
        .iter()
        .find(|(disk, _)| name.eq_ignore_ascii_case(disk))
        .map(|(_, said)| *said)
}

pub(crate) fn wanted(entry: &DirEntry) -> bool {
    let link = entry.path_is_symlink();
    let system = entry
        .metadata()
        .is_ok_and(|m| m.file_attributes() & SYSTEM != 0);
    !link && !system && !skipped(&entry.file_name().to_string_lossy())
}

fn skipped(name: &str) -> bool {
    name.starts_with('.') || SKIPPED.iter().any(|s| name.eq_ignore_ascii_case(s))
}

/// The words of a file name or a spoken one, folded.
pub(crate) fn words(name: &str) -> Vec<String> {
    nyx_intent::fold(name)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn made(roots: &[PathBuf]) -> Vec<Option<SystemTime>> {
    let made = |root: &PathBuf| root.metadata().and_then(|m| m.created()).ok();
    roots.iter().take(MAX_ROOTS).map(made).collect()
}

fn watch(
    roots: &[PathBuf],
    stale: Arc<AtomicBool>,
    lost: Arc<AtomicBool>,
) -> notify::Result<RecommendedWatcher> {
    let tops = roots.to_vec();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        let over = event.as_ref().map_or(true, |event| {
            matches!(event.kind, EventKind::Remove(_))
                && event.paths.iter().any(|path| tops.contains(path))
        });
        if over {
            lost.store(true, Ordering::Release);
        }
        // An error may stand for changes that were lost.
        if event.map_or(true, |event| renames(&event, &tops)) {
            stale.store(true, Ordering::Release);
        }
    })?;
    for root in roots {
        watcher.watch(root, RecursiveMode::Recursive)?;
    }
    Ok(watcher)
}

/// Whether `event` may change a name the index holds: a build writing into a skipped folder or
/// a file's new contents do not.
fn renames(event: &Event, roots: &[PathBuf]) -> bool {
    if event.need_rescan() {
        return true;
    }
    let kind = matches!(
        event.kind,
        EventKind::Any
            | EventKind::Other
            | EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Modify(ModifyKind::Name(_))
    );
    kind && (event.paths.is_empty()
        || event.paths.iter().any(|path| {
            let rel = roots.iter().find_map(|root| path.strip_prefix(root).ok());
            rel.is_none_or(|rel| !rel.iter().any(|part| skipped(&part.to_string_lossy())))
        }))
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{Duration, Instant},
    };

    use notify::event::{CreateKind, DataChange};

    use super::*;
    use crate::{Temp, junction};

    fn rels(finder: &Finder) -> Vec<&str> {
        let mut rels: Vec<&str> = finder.entries.iter().map(|e| e.rel.as_str()).collect();
        rels.sort_unstable();
        rels
    }

    #[test]
    fn hidden_made_and_linked_entries_stay_out() {
        let temp = Temp::new("index");
        let outside = temp.root("dış", &["sır.txt"]);
        let root = temp.root(
            "kök",
            &[
                "src/app.css",
                ".git/config",
                ".env",
                "node_modules/x/y.js",
                "target/z.txt",
                "taslak.tmp",
            ],
        );
        fs::write(root.join(".gitignore"), "*.tmp").unwrap();
        junction(&root.join("bağ"), &outside);
        assert_eq!(rels(&Finder::new(&[root])), ["", "src", r"src\app.css"]);
    }

    #[test]
    fn the_index_is_bounded() {
        let temp = Temp::new("bounds");
        let deep = "a/".repeat(MAX_DEPTH + 3);
        let root = temp.root("kök", &["1.txt", "2.txt", "3.txt", &deep]);
        let mut entries = Vec::new();
        walk(0, &root, 3, &mut entries);
        assert_eq!(entries.len(), 3);
        let finder = Finder::new(std::slice::from_ref(&root));
        let depth = |e: &Entry| Path::new(&e.rel).components().count();
        assert_eq!(finder.entries.iter().map(depth).max(), Some(MAX_DEPTH));
        // The same folder twice, one inside it and one that is gone count once.
        let roots = [root.join("a"), root.clone(), root.clone(), root.join("yok")];
        assert_eq!(Finder::new(&roots).roots, [root]);
        assert!(Finder::new(&[]).entries.is_empty());
    }

    #[test]
    fn a_new_file_is_found_after_a_refresh() {
        let temp = Temp::new("watch");
        let root = temp.root("kök", &["eski.txt"]);
        let mut finder = Finder::new(std::slice::from_ref(&root));
        fs::write(root.join("yeni.txt"), "x").unwrap();
        let until = Instant::now() + Duration::from_secs(60);
        while !rels(&finder).contains(&"yeni.txt") {
            assert!(Instant::now() < until, "the change was never seen");
            std::thread::sleep(Duration::from_millis(20));
            finder.refresh();
        }
    }

    #[test]
    fn a_root_that_goes_and_comes_back_is_indexed_and_watched_again() {
        let temp = Temp::new("comeback");
        let root = temp.root("kök", &["eski.txt"]);
        let mut finder = Finder::new(std::slice::from_ref(&root));
        let until_found = |finder: &mut Finder, name: &str| {
            let until = Instant::now() + Duration::from_secs(60);
            while !rels(finder).contains(&name) {
                assert!(Instant::now() < until, "{name} was never seen");
                std::thread::sleep(Duration::from_millis(20));
                finder.refresh();
            }
        };
        fs::remove_dir_all(&root).unwrap();
        finder.refresh();
        assert!(finder.entries.iter().all(|e| e.rel != "eski.txt"));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("bir.txt"), "x").unwrap();
        until_found(&mut finder, "bir.txt");
        fs::write(root.join("iki.txt"), "x").unwrap();
        until_found(&mut finder, "iki.txt");
        // One that was not there at the start, such as a stick put in later.
        let late = temp.0.join("geç");
        fs::create_dir(&late).unwrap();
        let late = crate::check_root(&late.to_string_lossy()).unwrap();
        fs::remove_dir(&late).unwrap();
        let mut finder = Finder::new(std::slice::from_ref(&late));
        assert!(finder.roots.is_empty());
        fs::create_dir(&late).unwrap();
        fs::write(late.join("üç.txt"), "x").unwrap();
        until_found(&mut finder, "üç.txt");
    }

    #[test]
    fn only_name_changes_outside_skipped_folders_count() {
        let root = PathBuf::from(r"C:\kök");
        let seen = |kind, path: &str| {
            let event = Event::new(kind).add_path(PathBuf::from(path));
            renames(&event, std::slice::from_ref(&root))
        };
        let made = EventKind::Create(CreateKind::Any);
        assert!(seen(made, r"C:\kök\a.txt"));
        assert!(!seen(made, r"C:\kök\nyx\target\debug\a.o"));
        assert!(!seen(made, r"C:\kök\nyx\.git\index.lock"));
        let written = EventKind::Modify(ModifyKind::Data(DataChange::Any));
        assert!(!seen(written, r"C:\kök\a.txt"));
    }
}
