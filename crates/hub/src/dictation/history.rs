//! The history of dictation, off unless the user turns it on: the newest [`MOST`] texts and when
//! they were said, in `%LOCALAPPDATA%\GearTech\Nyx\dictation.bin`, sealed for this Windows user like
//! the owner's profile. What seems to hold a password, a key or a code, and what names Kübra, never
//! gets there. A thread of its own reads and writes it; the texts are in memory only while the page
//! with them is open, and are never logged.

use std::{
    cell::{Cell, RefCell},
    fs, io,
    path::Path,
    sync::{OnceLock, mpsc},
};

use nyx_identity::{store::Sealer, win::Dpapi};
use serde::{Deserialize, Serialize};

use crate::commands_log::now;

/// The most texts kept; the oldest goes first.
const MOST: usize = 300;
/// The longest of one, in characters: twice what is written at once, as a hands-free one that was
/// too long is kept whole.
const MAX_TEXT: usize = 2 * super::MAX_TEXT;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix seconds.
    pub time: u64,
    pub text: String,
}

enum Job {
    Add(Entry),
    Read,
    Clear,
}

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    /// What was read for the page, the newest first.
    static ROWS: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    #[cfg(test)]
    static KEPT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

static WORKER: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();

pub fn on() -> bool {
    ON.get()
}

/// Turning it off keeps what is there until it is deleted.
pub fn set_on(on: bool) {
    ON.set(on);
}

/// Keeps `text`, which is about to be written, while the history is on.
pub fn keep(text: &str) {
    if !on() || !may_keep(text) {
        return;
    }
    #[cfg(test)]
    KEPT.with_borrow_mut(|kept| kept.push(text.to_owned()));
    send(Job::Add(Entry {
        time: now(),
        text: text.chars().take(MAX_TEXT).collect(),
    }));
}

/// The texts handed to the file on this thread, taken.
#[cfg(test)]
pub fn kept() -> Vec<String> {
    KEPT.take()
}

fn may_keep(text: &str) -> bool {
    !text.trim().is_empty()
        && !crate::cloud::secret(text)
        && !crate::extras::password(text)
        && !crate::kubra::named(text)
}

/// Reads it off the UI thread for the page, which [`crate::shell::dictations_read`] tells.
pub fn load() {
    send(Job::Read);
}

/// Deletes all of it.
pub fn clear() {
    put_away();
    send(Job::Clear);
}

/// Forgets what was read for the page.
pub fn put_away() {
    for entry in ROWS.take() {
        nyx_kubra::code::wipe(entry.text);
    }
}

/// Takes what was read for the page.
pub fn read(entries: Vec<Entry>) {
    put_away();
    ROWS.set(entries);
}

/// What was read and holds every word of `query`, the newest first.
pub fn find(query: &str) -> Vec<Entry> {
    ROWS.with_borrow(|rows| matching(rows, query).cloned().collect())
}

fn matching<'a>(rows: &'a [Entry], query: &str) -> impl Iterator<Item = &'a Entry> {
    let query = nyx_intent::fold(query);
    rows.iter().filter(move |entry| {
        let text = nyx_intent::fold(&entry.text);
        query.split_whitespace().all(|word| text.contains(word))
    })
}

fn send(job: Job) {
    if cfg!(test) {
        return;
    }
    let worker = WORKER.get_or_init(|| {
        let local = nyx_voice::local_app_data().ok()?;
        let file = local.join(r"GearTech\Nyx\dictation.bin");
        let (jobs, inbox) = mpsc::channel();
        std::thread::Builder::new()
            .name("nyx-dictation-history".into())
            .spawn(move || work(&file, inbox))
            .ok()?;
        Some(jobs)
    });
    if worker.as_ref().is_none_or(|jobs| jobs.send(job).is_err()) {
        crate::shell::dictations_read(Err("klasör ya da yazıcı yok".into()));
    }
}

fn work(file: &Path, inbox: mpsc::Receiver<Job>) {
    for job in inbox {
        let read = match job {
            Job::Add(entry) => add(file, &Dpapi, entry),
            Job::Read => open(file, &Dpapi),
            Job::Clear => delete(file).map(|()| Vec::new()),
        };
        let _ = slint::invoke_from_event_loop(move || crate::shell::dictations_read(read));
    }
}

/// Everything in `file`, the newest first; nothing when there is none.
fn open(file: &Path, sealer: &impl Sealer) -> Result<Vec<Entry>, String> {
    match fs::read(file) {
        Ok(sealed) => {
            serde_json::from_slice(&sealer.open(&sealed)?).map_err(|_| "dosya bozuk".to_owned())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}

/// Puts `entry` before the others and tells all of them. A file that cannot be opened stays as it is.
fn add(file: &Path, sealer: &impl Sealer, entry: Entry) -> Result<Vec<Entry>, String> {
    let mut all = open(file, sealer)?;
    all.insert(0, entry);
    all.truncate(MOST);
    let plain = serde_json::to_vec(&all).map_err(|e| e.to_string())?;
    let sealed = sealer.seal(&plain)?;
    lantern_core::store::write_atomic(file, &sealed).map_err(|e| e.to_string())?;
    Ok(all)
}

fn delete(file: &Path) -> Result<(), String> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// Stands in for DPAPI: flips every bit.
    struct Flip;

    impl Sealer for Flip {
        fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, String> {
            Ok(plain.iter().map(|b| !b).collect())
        }
        fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, String> {
            self.seal(sealed)
        }
    }

    fn entry(time: u64, text: &str) -> Entry {
        Entry {
            time,
            text: text.into(),
        }
    }

    fn file(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nyx-dictations-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("dictation.bin")
    }

    #[test]
    fn the_newest_are_kept_sealed_up_to_the_limit_and_all_go_at_once() {
        let file = file("limit");
        assert_eq!(open(&file, &Flip), Ok(Vec::new()));
        for i in 0..MOST as u64 + 5 {
            add(&file, &Flip, entry(i, &format!("yazı {i}"))).unwrap();
        }
        let all = open(&file, &Flip).unwrap();
        assert_eq!(all.len(), MOST);
        assert_eq!(all[0].time, MOST as u64 + 4);
        let raw = fs::read(&file).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("yaz"), "sealed");
        delete(&file).unwrap();
        assert!(!file.exists());
        delete(&file).expect("nothing to delete is fine");
    }

    #[test]
    fn a_file_that_cannot_be_opened_is_not_replaced() {
        let file = file("broken");
        fs::write(&file, b"garbage").unwrap();
        assert!(add(&file, &Flip, entry(1, "bir")).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"garbage");
    }

    #[test]
    fn nothing_is_kept_while_it_is_off_nor_a_secret_ever() {
        set_on(false);
        keep("yarın saat onda geliyorum");
        assert!(kept().is_empty());
        set_on(true);
        for text in [
            "şifrem mavi123",
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "Kübra bilgisayarı kapat",
            "wifi şifresi ne",
            " ",
        ] {
            keep(text);
            assert!(kept().is_empty(), "{text}");
        }
        keep("yarın saat onda geliyorum");
        assert_eq!(kept(), ["yarın saat onda geliyorum"]);
        set_on(false);
    }

    #[test]
    fn a_search_finds_every_word_whatever_its_letters() {
        let rows = [
            entry(2, "Işıkları aç, İzmir'e gel"),
            entry(1, "toplantı yarın"),
        ];
        let found = |query| matching(&rows, query).map(|e| e.time).collect::<Vec<_>>();
        assert_eq!(found("izmir ISIK"), [2]);
        assert_eq!(found("toplanti"), [1]);
        assert_eq!(found(""), [2, 1]);
        assert!(found("izmir yarın").is_empty());
    }
}
