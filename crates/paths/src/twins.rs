//! Files with the same contents in the chosen folders. They are only listed: nothing here
//! writes, moves or deletes. Two files count as the same when their size and the SHA-256 of all
//! they hold are. Links, second names of one file (hard links), files that are only in the cloud
//! and files that are locked or change meanwhile are left out.

use std::{
    collections::{HashMap, HashSet},
    fs::{File, OpenOptions},
    io::{ErrorKind, Read},
    mem,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use ignore::WalkBuilder;
use nyx_kubra::root::{real_root, recheck};
use sha2::{Digest, Sha256};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        THREAD_MODE_BACKGROUND_END,
    },
};

use crate::{
    Hit,
    index::{alias, outermost, wanted, words},
    resolve::{close, filler},
    text::AWAY,
};

/// Smaller files are not looked at: there are many of them and little room to win.
pub const MIN_SIZE: u64 = 1 << 20;
/// What is compared before a file is read whole.
const HEAD: u64 = 64 << 10;
const CHUNK: usize = 256 << 10;
/// Far below any real folder, and well before a path gets too long to open.
const MAX_DEPTH: usize = 64;
/// The most files named of one group.
const MAX_NAMED: usize = 10;

/// Where a search ends, and with what it has by then.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Entries walked over, in all folders together.
    pub entries: usize,
    /// Bytes read.
    pub bytes: u64,
    pub time: Duration,
    /// Groups answered, those that hold the most room first.
    pub groups: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            entries: 300_000,
            bytes: 100 << 30,
            time: Duration::from_secs(15 * 60),
            groups: 50,
        }
    }
}

/// Files that hold the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Twins {
    /// The size of each.
    pub size: u64,
    pub count: usize,
    /// The first few of them.
    pub files: Vec<Hit>,
}

impl Twins {
    /// The room all but one of them take, by their size; compressed or sparse ones take less.
    pub fn spare(&self) -> u64 {
        self.size * (self.count as u64 - 1)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// The groups with the most room to win first, at most [`Limits::groups`].
    pub groups: Vec<Twins>,
    /// How many groups there were, and the room of all of them.
    pub found: usize,
    pub spare: u64,
    /// Chosen folders that could not be looked at: gone, on a drive that is not there, or with a
    /// link in their place.
    pub missing: Vec<PathBuf>,
    /// Files and folders that were locked, could not be read or changed meanwhile.
    pub left_out: usize,
    /// A limit was met before all was looked at.
    pub partial: bool,
    /// It was given up before the end.
    pub stopped: bool,
}

/// The one of `roots` that `said` names: "indirilenler", "projects klasöründe".
pub fn named_root(roots: &[PathBuf], said: &str) -> Option<PathBuf> {
    let said: Vec<String> = words(said).into_iter().filter(|w| !filler(w)).collect();
    let (last, before) = said.split_last()?;
    let fits = |name: &[String]| {
        name.split_last()
            .is_some_and(|(end, start)| start == before && close(last, end))
    };
    roots
        .iter()
        .find(|root| {
            root.file_name().is_some_and(|name| {
                let name = name.to_string_lossy();
                fits(&words(&name)) || alias(&name).is_some_and(|a| fits(&[a.to_owned()]))
            })
        })
        .cloned()
}

/// Looks for files with the same contents in `roots` until done, a limit is met or `stop` is
/// set. Runs at background priority for processor and disk, so never call it on a thread with
/// other work.
pub fn twins(roots: &[PathBuf], limits: &Limits, stop: &AtomicBool) -> Report {
    let _quiet = Background::begin();
    let mut search = Search {
        limits,
        until: Instant::now() + limits.time,
        stop,
        read: 0,
        report: Report::default(),
    };
    let sizes = search.walk(roots);
    let mut sizes: Vec<(u64, Vec<Hit>)> = sizes.into_iter().filter(|(_, h)| h.len() > 1).collect();
    // What frees the most comes first, in case a limit ends the search.
    sizes.sort_by_key(|(size, hits)| std::cmp::Reverse(size * (hits.len() as u64 - 1)));
    for (size, hits) in sizes {
        if search.over() {
            break;
        }
        search.compare(size, hits);
    }
    let mut report = search.report;
    report.found = report.groups.len();
    report.spare = report.groups.iter().map(Twins::spare).sum();
    report.groups.sort_by(|a, b| {
        let name = |t: &Twins| t.files.first().map(|f| f.rel.clone());
        b.spare()
            .cmp(&a.spare())
            .then_with(|| name(a).cmp(&name(b)))
    });
    report.groups.truncate(limits.groups);
    report
}

struct Search<'a> {
    limits: &'a Limits,
    until: Instant,
    stop: &'a AtomicBool,
    read: u64,
    report: Report,
}

/// What tells that a file is still the one seen before.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    size: u64,
    written: u64,
    /// The disk and the file's number on it, the same for each of its names.
    id: (u32, u64),
}

impl Search<'_> {
    /// Whether to end now, with the reason noted.
    fn over(&mut self) -> bool {
        self.report.stopped |= self.stop.load(Ordering::Relaxed);
        let late = Instant::now() >= self.until;
        self.report.partial |= late;
        self.report.stopped || late
    }

    /// The files of at least [`MIN_SIZE`] by their size.
    fn walk(&mut self, roots: &[PathBuf]) -> HashMap<u64, Vec<Hit>> {
        let mut sizes: HashMap<u64, Vec<Hit>> = HashMap::new();
        let mut seen = 0;
        self.report.missing = roots
            .iter()
            .filter(|root| crate::unmoved(root).is_err())
            .cloned()
            .collect();
        for root in outermost(roots) {
            // It may go at this very moment.
            let Ok(real) = real_root(&root) else {
                self.report.missing.push(root);
                continue;
            };
            // Git-ignored files take room as well, so only names and attributes decide.
            let walk = WalkBuilder::new(&real)
                .standard_filters(false)
                .hidden(true)
                .max_depth(Some(MAX_DEPTH))
                .follow_links(false)
                // Listing a folder that is only in the cloud would fetch it.
                .filter_entry(|e| e.depth() == 0 || wanted(e) && !away(e))
                .build();
            for entry in walk {
                if self.over() {
                    return sizes;
                }
                if seen == self.limits.entries {
                    self.report.partial = true;
                    return sizes;
                }
                seen += 1;
                let Ok(entry) = entry else {
                    self.report.left_out += 1;
                    continue;
                };
                if !entry.file_type().is_some_and(|t| t.is_file()) {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    self.report.left_out += 1;
                    continue;
                };
                if meta.len() < MIN_SIZE {
                    continue;
                }
                let rel = entry.path().strip_prefix(&real).ok().and_then(Path::to_str);
                let Some(rel) = rel else {
                    self.report.left_out += 1;
                    continue;
                };
                sizes.entry(meta.len()).or_default().push(Hit {
                    root: root.clone(),
                    rel: rel.to_owned(),
                });
            }
        }
        sizes
    }

    /// Adds the groups among `hits`, which all had `size`.
    fn compare(&mut self, size: u64, hits: Vec<Hit>) {
        let mut names = HashSet::new();
        let mut heads: HashMap<[u8; 32], Vec<(Hit, Stamp)>> = HashMap::new();
        for hit in hits {
            if self.over() {
                return;
            }
            if self.spent(HEAD) {
                break;
            }
            match self.head(&hit, size) {
                // Another name of a file that is already there takes no room.
                Ok(Some((_, stamp))) if !names.insert(stamp.id) => {}
                Ok(Some((hash, stamp))) => heads.entry(hash).or_default().push((hit, stamp)),
                Ok(None) => {}
                Err(_) => self.report.left_out += 1,
            }
        }
        for alike in heads.into_values().filter(|alike| alike.len() > 1) {
            // One file alone says nothing, so a group is read whole or not at all.
            if self.spent(size.saturating_mul(alike.len() as u64)) {
                continue;
            }
            let mut same: HashMap<[u8; 32], Vec<Hit>> = HashMap::new();
            for (hit, stamp) in alike {
                match self.whole(&hit, stamp) {
                    Ok(Some(hash)) => same.entry(hash).or_default().push(hit),
                    Ok(None) => return,
                    Err(_) => self.report.left_out += 1,
                }
            }
            for mut files in same.into_values().filter(|files| files.len() > 1) {
                files.sort_by(|a, b| (&a.root, &a.rel).cmp(&(&b.root, &b.rel)));
                let count = files.len();
                files.truncate(MAX_NAMED);
                self.report.groups.push(Twins { size, count, files });
            }
        }
    }

    /// Whether `more` bytes are past the limit, which is then noted.
    fn spent(&mut self, more: u64) -> bool {
        let over = self.read.saturating_add(more) > self.limits.bytes;
        self.report.partial |= over;
        over
    }

    /// The hash of a file's beginning; `None` for one that is only in the cloud by now.
    fn head(&mut self, hit: &Hit, size: u64) -> std::io::Result<Option<([u8; 32], Stamp)>> {
        let file = open(hit)?;
        if file.metadata()?.file_attributes() & AWAY != 0 {
            return Ok(None);
        }
        let stamp = stamp(&file)?;
        if stamp.size != size {
            return Err(changed());
        }
        let mut bytes = Vec::new();
        self.read += file.take(HEAD).read_to_end(&mut bytes)? as u64;
        Ok(Some((Sha256::digest(&bytes).into(), stamp)))
    }

    /// The hash of the whole file, if it is still as `before`; `None` when the search is over.
    fn whole(&mut self, hit: &Hit, before: Stamp) -> std::io::Result<Option<[u8; 32]>> {
        let mut file = open(hit)?;
        if file.metadata()?.file_attributes() & AWAY != 0 || stamp(&file)? != before {
            return Err(changed());
        }
        let mut hash = Sha256::new();
        let mut chunk = vec![0; CHUNK];
        let mut read = 0;
        loop {
            if self.over() {
                return Ok(None);
            }
            let n = file.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            hash.update(&chunk[..n]);
            read += n as u64;
            self.read += n as u64;
            // One that grows meanwhile would be read for ever.
            if read > before.size {
                return Err(changed());
            }
        }
        if read != before.size || stamp(&file)? != before {
            return Err(changed());
        }
        Ok(Some(hash.finalize().into()))
    }
}

fn changed() -> std::io::Error {
    ErrorKind::InvalidData.into()
}

fn away(entry: &ignore::DirEntry) -> bool {
    entry
        .metadata()
        .is_ok_and(|m| m.file_attributes() & AWAY != 0)
}

/// Opens a file as it is: a link is not followed, nothing is fetched from the cloud, and other
/// programs may write, rename or delete it meanwhile.
fn open(hit: &Hit) -> std::io::Result<File> {
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const OPEN_NO_RECALL: u32 = 0x0010_0000;
    let refused = |why: String| std::io::Error::new(ErrorKind::PermissionDenied, why);
    let real = real_root(&hit.root).map_err(refused)?.join(&hit.rel);
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_REPARSE_POINT | OPEN_NO_RECALL)
        .open(&real)?;
    // A folder above it may have become a link since the walk.
    recheck(&hit.root, &real).map_err(refused)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(changed())
    }
}

fn stamp(file: &File) -> std::io::Result<Stamp> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open as long as `file` lives, and `info` outlives the call.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .map_err(std::io::Error::from)?;
    let wide = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    let written = info.ftLastWriteTime;
    Ok(Stamp {
        size: wide(info.nFileSizeHigh, info.nFileSizeLow),
        written: wide(written.dwHighDateTime, written.dwLowDateTime),
        id: (
            info.dwVolumeSerialNumber,
            wide(info.nFileIndexHigh, info.nFileIndexLow),
        ),
    })
}

/// Low processor, disk and memory priority for this thread until dropped.
struct Background(bool);

impl Background {
    fn begin() -> Self {
        // SAFETY: the pseudo handle of the calling thread is always valid. It fails only when
        // the thread is in this mode already, and then it is not this one's to end.
        Self(unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }.is_ok())
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        if mem::take(&mut self.0) {
            // SAFETY: as above.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::{Temp, junction};

    const MB: usize = MIN_SIZE as usize;

    /// A file of `size` bytes of `fill`, whose last one is `last`.
    fn write(root: &Path, rel: &str, size: usize, fill: u8, last: u8) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = vec![fill; size];
        *bytes.last_mut().unwrap() = last;
        fs::write(path, bytes).unwrap();
    }

    fn run(roots: &[PathBuf], limits: &Limits) -> Report {
        twins(roots, limits, &AtomicBool::new(false))
    }

    fn rels(twins: &Twins) -> Vec<&str> {
        twins.files.iter().map(|f| f.rel.as_str()).collect()
    }

    #[test]
    fn only_files_that_hold_the_same_are_twins() {
        let temp = Temp::new("twins");
        let outside = temp.root("dış", &[]);
        write(&outside, "a.bin", MB, 1, 1);
        let root = temp.root("kök", &["boş1", "boş2"]);
        for rel in ["a.bin", r"alt\a kopya.bin", r"alt\ü.bin"] {
            write(&root, rel, MB, 1, 1);
        }
        for rel in ["b1.bin", "b2.bin"] {
            write(&root, rel, 3 * MB, 2, 2);
        }
        // The same size and beginning, another end; then another beginning.
        write(&root, "a son.bin", MB, 1, 9);
        write(&root, "a baş.bin", MB, 7, 1);
        write(&root, "küçük1", MB - 1, 1, 1);
        write(&root, "küçük2", MB - 1, 1, 1);
        for rel in [r".git\a", r"node_modules\a", r"target\a", r"AppData\a"] {
            write(&root, rel, MB, 1, 1);
        }
        fs::write(root.join(".gitignore"), "b1.bin").unwrap();
        junction(&root.join("bağ"), &outside);
        fs::hard_link(root.join("a.bin"), root.join("a ikinci ad.bin")).unwrap();
        fs::hard_link(root.join("a baş.bin"), root.join("a baş ikinci ad.bin")).unwrap();

        // The folder twice and one inside it are looked at once.
        let roots = [root.join("alt"), root.clone(), root.clone()];
        let report = run(&roots, &Limits::default());
        assert_eq!(report.groups.len(), 2, "{report:?}");
        assert_eq!(rels(&report.groups[0]), ["b1.bin", "b2.bin"]);
        let a = &report.groups[1];
        assert_eq!((a.count, a.size), (3, MIN_SIZE), "{a:?}");
        assert!(a.files.iter().any(|f| f.rel == r"alt\ü.bin"));
        assert_eq!((report.found, report.spare), (2, 5 * MIN_SIZE));
        assert_eq!(
            (report.left_out, report.partial, report.stopped),
            (0, false, false)
        );
        assert!(report.missing.is_empty());
        // One that is gone and one that a link took the place of are told.
        let (gone, swapped) = (temp.0.join("yok"), temp.root("takas", &[]));
        fs::remove_dir(&swapped).unwrap();
        junction(&swapped, &outside);
        let lost = [gone.clone(), root.clone(), swapped.clone()];
        let part = run(&lost, &Limits::default());
        assert_eq!((part.found, part.missing), (2, vec![gone, swapped]));
        // Two chosen folders are compared with each other.
        let both = run(&[root, outside], &Limits::default());
        assert!(both.groups.iter().any(|g| g.count == 4), "{both:?}");
    }

    #[test]
    fn a_locked_or_changed_file_is_left_out_and_counted() {
        let temp = Temp::new("twins-locked");
        let root = temp.root("kök", &[]);
        for rel in ["a", "b", "c"] {
            write(&root, rel, MB, 1, 1);
        }
        let locked = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(root.join("c"))
            .unwrap();
        let report = run(std::slice::from_ref(&root), &Limits::default());
        assert_eq!((report.groups[0].count, report.left_out), (2, 1));
        drop(locked);

        let hit = Hit {
            root: root.clone(),
            rel: "a".into(),
        };
        let limits = Limits::default();
        let mut search = Search {
            limits: &limits,
            until: Instant::now() + limits.time,
            stop: &AtomicBool::new(false),
            read: 0,
            report: Report::default(),
        };
        let (_, seen) = search.head(&hit, MIN_SIZE).unwrap().unwrap();
        assert!(search.whole(&hit, seen).unwrap().is_some());
        fs::remove_file(root.join("a")).unwrap();
        write(&root, "a", MB, 1, 1);
        assert!(search.whole(&hit, seen).is_err(), "another file by now");
        write(&root, "a", MB + 1, 1, 1);
        assert!(search.head(&hit, MIN_SIZE).is_err(), "another size");
    }

    #[test]
    fn a_search_ends_at_its_limits_and_when_given_up() {
        let temp = Temp::new("twins-limits");
        let root = temp.root("kök", &[]);
        for (rel, size) in [("a1", 2 * MB), ("a2", 2 * MB), ("b1", MB), ("b2", MB)] {
            write(&root, rel, size, 1, 1);
        }
        let roots = std::slice::from_ref(&root);
        let all = Limits::default();
        assert_eq!(run(roots, &all).found, 2);

        let one = run(
            roots,
            &Limits {
                groups: 1,
                ..all.clone()
            },
        );
        assert_eq!((one.groups.len(), one.found), (1, 2));
        assert_eq!(one.spare, 3 * MIN_SIZE, "counts the unlisted too");
        // The big pair is past it, the small one is not.
        let few = run(
            roots,
            &Limits {
                bytes: 3 * MIN_SIZE,
                ..all.clone()
            },
        );
        assert!(few.partial);
        assert_eq!(rels(&few.groups[0]), ["b1", "b2"]);
        for limits in [
            Limits {
                entries: 2,
                ..all.clone()
            },
            Limits {
                time: Duration::ZERO,
                ..all.clone()
            },
        ] {
            let report = run(roots, &limits);
            assert!(report.partial && report.groups.is_empty(), "{report:?}");
        }
        let stopped = twins(roots, &all, &AtomicBool::new(true));
        assert!(stopped.stopped && stopped.groups.is_empty());
        // Nothing was touched.
        assert_eq!(fs::read_dir(&root).unwrap().count(), 4);
        assert_eq!(run(&[], &all), Report::default());
    }

    #[test]
    fn a_folder_is_named_as_it_is_said() {
        let roots = [r"C:\u\Downloads", r"C:\u\Projects", r"D:\Tatil Fotoları"].map(PathBuf::from);
        for (said, at) in [
            ("indirilenlerde", Some(0)),
            ("indirilenler klasöründe", Some(0)),
            ("Projects'te", Some(1)),
            ("projelerde", Some(1)),
            ("tatil fotoları", Some(2)),
            ("masaüstünde", None),
            ("tatil", None),
            ("klasöründe", None),
            ("", None),
        ] {
            let found = named_root(&roots, said);
            assert_eq!(found, at.map(|at: usize| roots[at].clone()), "{said}");
        }
    }
}
