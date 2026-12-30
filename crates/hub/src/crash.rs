//! Why Nyx went away: the last panics, newest last, in
//! `%LOCALAPPDATA%\GearTech\Nyx\log\crash.txt`, beside the command log. A release build ends at
//! the first panic and has no console, so without this file a crash leaves nothing to look at. It
//! holds the time, the version, the thread, the place and the message, whose quoted parts are cut
//! out, as Rust quotes the text a failing slice was in, which may be what the user said.

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    panic::{self, PanicHookInfo},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use crate::island::clock;

/// Where it is, from `%LOCALAPPDATA%` on.
pub const PLACE: &str = r"GearTech\Nyx\log\crash.txt";
/// The file never grows past this; the oldest panics go first.
const CAP: usize = 64 * 1024;
/// The most of a message kept, in characters.
const MAX_MESSAGE: usize = 400;

/// From now on every panic is written down before it does what it did until now.
pub fn watch() {
    // Without the folder Nyx still runs; only the record is missing.
    if let Ok(folder) = nyx_voice::local_app_data() {
        watch_in(folder.join(PLACE));
    }
}

fn watch_in(file: PathBuf) {
    let before = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        // A failed write has nobody left to tell. Nothing in here may panic: that would end Nyx
        // before the hook below ran.
        let _ = write(&file, &entry(info));
        before(info);
    }));
}

/// One panic, as a line of its own.
fn entry(info: &PanicHookInfo<'_>) -> String {
    let now = clock::now();
    let thread = std::thread::current();
    let place = info
        .location()
        .map_or_else(|| "?".to_owned(), ToString::to_string);
    format!(
        "{:04}-{:02}-{:02} {}:{:02} | Nyx {} | {} | {place} | {}\n",
        now.year,
        now.month,
        now.day,
        clock::hhmm(now),
        now.second,
        env!("CARGO_PKG_VERSION"),
        thread.name().unwrap_or("?"),
        bare(info.payload_as_str().unwrap_or("?")),
    )
}

/// `message` on one line without what it quotes, but for the names Rust itself quotes, as in
/// "called `Option::unwrap()` on a `None` value".
fn bare(message: &str) -> String {
    let mut out = String::new();
    let mut rest = message;
    while let Some((before, quoted)) = rest.split_once(['`', '"']) {
        let quote = if rest[before.len()..].starts_with('`') {
            '`'
        } else {
            '"'
        };
        out.push_str(before);
        out.push(quote);
        // A quote that never ends takes the rest with it.
        let (inside, after) = quoted.split_once(quote).unwrap_or((quoted, ""));
        let rusts = ["None", "Some", "Ok", "Err"].contains(&inside)
            || (inside.contains("::") && inside.ends_with("()") && !inside.contains(' '));
        out.push_str(if rusts { inside } else { "…" });
        out.push(quote);
        rest = after;
    }
    out.push_str(rest);
    let line = |c: char| if c.is_control() { ' ' } else { c };
    out.chars().map(line).take(MAX_MESSAGE).collect()
}

/// Adds `entry` to `file`, without its oldest lines once it would be over [`CAP`].
fn write(file: &Path, entry: &str) -> io::Result<()> {
    /// Two threads may panic at once.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let size = fs::metadata(file).map_or(0, |m| m.len());
    if size + entry.len() as u64 <= CAP as u64 {
        let mut file = OpenOptions::new().create(true).append(true).open(file)?;
        return file.write_all(entry.as_bytes());
    }
    let old = fs::read(file)?;
    // Half goes at once, so a crash that comes back does not rewrite the file each time.
    let half = &old[old.len() - old.len().min(CAP / 2)..];
    let whole = half.iter().position(|b| *b == b'\n').map_or(0, |i| i + 1);
    fs::write(file, [&half[whole..], entry.as_bytes()].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "crash.txt";

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = format!("nyx-crash-{}-{name}", std::process::id());
            Self(std::env::temp_dir().join(dir))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_panic_is_written_down_with_its_thread_and_place_and_goes_on() {
        let dir = TempDir::new("hook");
        let file = dir.0.join("log").join(FILE);
        watch_in(file.clone());
        let crashed = std::thread::Builder::new()
            .name("nyx-crash-test".into())
            .spawn(|| panic!("no light for \"salonu mavi yap\""))
            .unwrap()
            .join();
        drop(panic::take_hook());
        assert!(crashed.is_err(), "the panic itself goes on");
        let text = fs::read_to_string(&file).unwrap();
        // Another test may have panicked on purpose meanwhile.
        let line = text.lines().find(|l| l.contains("nyx-crash-test")).unwrap();
        assert!(line.contains(concat!("Nyx ", env!("CARGO_PKG_VERSION"))));
        assert!(line.contains("crash.rs:"), "{line}");
        assert!(line.ends_with("| no light for \"…\""), "{line}");
        assert!(line.starts_with("20"), "{line}");
    }

    #[test]
    fn a_message_keeps_its_reason_but_not_the_text_it_quotes() {
        for (message, kept) in [
            (
                "called `Option::unwrap()` on a `None` value",
                "called `Option::unwrap()` on a `None` value",
            ),
            (
                "called `Result::unwrap()` on an `Err` value: Bad(\"annemi ara\")",
                "called `Result::unwrap()` on an `Err` value: Bad(\"…\")",
            ),
            (
                "byte index 4 is out of bounds of `annemi ara`",
                "byte index 4 is out of bounds of `…`",
            ),
            ("in `annemi \"ara\" dedi`", "in `…`"),
            ("cut off in `annemi ar", "cut off in `…`"),
            ("two\nlines\r\n", "two lines  "),
            ("", ""),
        ] {
            assert_eq!(bare(message), kept);
        }
        assert_eq!(bare(&"ı".repeat(9999)).chars().count(), MAX_MESSAGE);
    }

    #[test]
    fn the_file_stays_small_and_keeps_the_newest_whole_lines() {
        let dir = TempDir::new("cap");
        let file = dir.0.join(FILE);
        let line = |i: usize| format!("{i} {}\n", "ş".repeat(500));
        let last = 3 * CAP / line(0).len();
        for i in 0..=last {
            write(&file, &line(i)).unwrap();
            assert!(fs::metadata(&file).unwrap().len() <= CAP as u64);
        }
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.ends_with(&line(last)));
        let first: usize = text.split(' ').next().unwrap().parse().unwrap();
        let all: String = (first..=last).map(line).collect();
        assert!(first > 0 && text == all, "no line is cut or missing");
    }
}
