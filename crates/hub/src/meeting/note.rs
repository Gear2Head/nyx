//! One meeting's note as it is kept: a JSON file of its own in the `meetings` folder beside the
//! settings, written anew after every line. While the meeting runs it is called `<start>.open`, so
//! what a crash left is known at the next start.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use lantern_core::store::write_atomic;
use nyx_talk::Minutes;
use serde::{Deserialize, Serialize};

use crate::island::clock::{self, Now};

/// The most notes kept; a new one then waits until the user deletes one.
pub const MAX_NOTES: usize = 100;
/// The most lines of a note and letters in it, some hours of talk.
pub const MAX_LINES: usize = 5000;
pub const MAX_TEXT: usize = 400_000;
/// The most letters of one line.
const MAX_LINE: usize = 2000;
/// `write_atomic` writes no larger one.
const MAX_FILE: u64 = 4 << 20;

/// What was said, or a word of Nyx about what is missing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    /// Seconds since the meeting began.
    pub at: u64,
    pub text: String,
    /// Nobody said it: it tells of a gap.
    pub gap: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Summary {
    pub about: String,
    pub decisions: Vec<String>,
    pub todos: Vec<String>,
    /// The cloud wrote it, as the user asked for this note.
    pub cloud: bool,
}

impl Summary {
    pub fn new(minutes: Minutes, cloud: bool) -> Self {
        Self {
            about: minutes.about,
            decisions: minutes.decisions,
            todos: minutes.todos,
            cloud,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    /// When it began: seconds since 1970, which also names it, and the local time as it is shown.
    pub id: u64,
    pub when: String,
    /// How long it took, in seconds.
    pub length: u64,
    pub lines: Vec<Line>,
    pub summary: Option<Summary>,
}

impl Note {
    pub fn new(id: u64, now: Now) -> Self {
        let (day, month, year) = (now.day, clock::month_name(now.month), now.year);
        Self {
            id,
            when: format!("{day} {month} {year}, {}", clock::hhmm(now)),
            ..Self::default()
        }
    }

    /// Adds a line in its place in time; `false` when the note is full.
    pub fn add(&mut self, line: Line) -> bool {
        let letters: usize = self.lines.iter().map(|line| line.text.len()).sum();
        if self.lines.len() >= MAX_LINES || letters + line.text.len() > MAX_TEXT {
            return false;
        }
        let place = self.lines.partition_point(|before| before.at <= line.at);
        self.lines.insert(place, line);
        true
    }

    /// Whether anybody was heard.
    pub fn spoken(&self) -> bool {
        self.said().next().is_some()
    }

    /// What was said, line by line.
    pub fn said(&self) -> impl Iterator<Item = &str> {
        let said = self.lines.iter().filter(|line| !line.gap);
        said.map(|line| line.text.as_str())
    }

    /// All of it to read elsewhere, as Markdown or plain.
    pub fn text(&self, markdown: bool) -> String {
        let clean = |text: &str| {
            if markdown {
                escaped(text)
            } else {
                text.to_owned()
            }
        };
        let (title, head) = if markdown { ("# ", "## ") } else { ("", "") };
        let mut out = format!("{title}Toplantı notu, {}\n\n", self.when);
        out += &format!("Süre: {}\n", length(self.length));
        if let Some(summary) = &self.summary {
            out += &format!("\n{head}Özet\n\n{}\n", clean(&summary.about));
            for (name, items) in [
                ("Kararlar", &summary.decisions),
                ("Yapılacaklar", &summary.todos),
            ] {
                out += &format!("\n{head}{name}\n\n");
                if items.is_empty() {
                    out += "Yok.\n";
                }
                for item in items {
                    out += &format!("- {}\n", clean(item));
                }
            }
        }
        out += &format!("\n{head}Döküm\n\n");
        for line in &self.lines {
            let (at, text) = (stamp(line.at), clean(&line.text));
            // Two spaces less and Markdown would run the lines into one.
            let end = if markdown { "  " } else { "" };
            out += &format!("{at} {text}{end}\n");
        }
        out
    }
}

/// `text` so that Markdown shows it as it is.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\`*_[]<>#|~&".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// "[1:02:03]" or "[02:03]".
pub fn stamp(seconds: u64) -> String {
    format!("[{}]", clock_time(seconds))
}

/// "1:02:03" or "02:03".
pub fn clock_time(seconds: u64) -> String {
    if seconds >= 3600 {
        let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        format!("{h}:{m:02}:{s:02}")
    } else {
        clock::mmss(Duration::from_secs(seconds))
    }
}

/// "42 dk".
pub fn length(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} sn"),
        60..3600 => format!("{} dk", seconds / 60),
        _ => format!("{} sa {} dk", seconds / 3600, seconds / 60 % 60),
    }
}

/// What a list shows of a note.
#[derive(Clone, Debug, PartialEq)]
pub struct Head {
    pub id: u64,
    pub when: String,
    pub length: u64,
    pub summed: bool,
}

/// The folder the notes are in.
#[derive(Clone, Debug, Default)]
pub struct Shelf(PathBuf);

impl Shelf {
    pub fn new(dir: PathBuf) -> Self {
        Self(dir)
    }

    fn file(&self, id: u64) -> PathBuf {
        self.0.join(format!("{id}.json"))
    }

    fn open_file(&self, id: u64) -> PathBuf {
        self.0.join(format!("{id}.open"))
    }

    /// The ids of the files with `ending`, the newest first.
    fn ids(&self, ending: &str) -> io::Result<Vec<u64>> {
        let entries = match fs::read_dir(&self.0) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut ids = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            let id = name.to_str().and_then(|name| name.strip_suffix(ending));
            ids.extend(id.and_then(|id| id.parse::<u64>().ok()));
        }
        ids.sort_unstable_by(|a, b| b.cmp(a));
        Ok(ids)
    }

    pub fn count(&self) -> io::Result<usize> {
        self.ids(".json").map(|ids| ids.len())
    }

    /// Keeps the note of a meeting that still runs.
    pub fn keep_open(&self, note: &Note) -> io::Result<()> {
        write_atomic(&self.open_file(note.id), &serde_json::to_vec(note)?)
    }

    pub fn keep(&self, note: &Note) -> io::Result<()> {
        write_atomic(&self.file(note.id), &serde_json::to_vec(note)?)
    }

    /// The meeting is over: its note goes to the others, or away when nobody was heard.
    pub fn close(&self, note: &Note) -> io::Result<()> {
        if note.spoken() {
            self.keep(note)?;
        }
        match fs::remove_file(self.open_file(note.id)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Gives what a crash left its place among the others. Answers how many there were.
    pub fn recover(&self) -> io::Result<usize> {
        let mut found = 0;
        for id in self.ids(".open")? {
            let path = self.open_file(id);
            match read(&path, id) {
                Ok(mut note) => {
                    let last = note.lines.last().map_or(0, |line| line.at);
                    note.length = note.length.max(last);
                    if note.spoken() {
                        note.add(Line {
                            at: note.length,
                            text: "Nyx burada beklenmedik şekilde kapandı.".into(),
                            gap: true,
                        });
                        found += 1;
                    }
                    self.close(&note)?;
                }
                // Set aside, not thrown away.
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    fs::rename(&path, path.with_extension("bad"))?;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(found)
    }

    /// The notes, the newest first, and how many cannot be read.
    pub fn heads(&self) -> io::Result<(Vec<Head>, usize)> {
        let mut heads = Vec::new();
        let mut broken = 0;
        for id in self.ids(".json")? {
            match self.read(id) {
                Ok(note) => heads.push(Head {
                    id,
                    when: note.when,
                    length: note.length,
                    summed: note.summary.is_some(),
                }),
                Err(_) => broken += 1,
            }
        }
        Ok((heads, broken))
    }

    pub fn read(&self, id: u64) -> io::Result<Note> {
        read(&self.file(id), id)
    }

    pub fn delete(&self, id: u64) -> io::Result<()> {
        fs::remove_file(self.file(id))
    }
}

/// A note from its file, whose name is right about when it was, within the bounds of any other.
fn read(path: &Path, id: u64) -> io::Result<Note> {
    let length = fs::metadata(path)?.len();
    if length > MAX_FILE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut note: Note = serde_json::from_slice(&fs::read(path)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    note.id = id;
    note.lines.truncate(MAX_LINES);
    for line in &mut note.lines {
        if let Some((end, _)) = line.text.char_indices().nth(MAX_LINE) {
            line.text.truncate(end);
        }
    }
    Ok(note)
}

/// Writes `text` into `dir` as a new file named after the meeting; an earlier one stays.
pub fn export(dir: &Path, now: Now, id: u64, text: &str) -> io::Result<PathBuf> {
    use std::io::Write;
    let (y, m, d) = (now.year, now.month, now.day);
    for nth in 1..100 {
        let more = if nth > 1 {
            format!(" ({nth})")
        } else {
            String::new()
        };
        let path = dir.join(format!("Toplantı notu {y}-{m:02}-{d:02} {id}{more}.md"));
        match fs::File::create_new(&path) {
            Ok(mut file) => {
                file.write_all(text.as_bytes())?;
                file.sync_all()?;
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub struct Dir(pub PathBuf);

    impl Dir {
        pub fn new(name: &str) -> Self {
            let name = format!("nyx-meeting-{name}-{}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub const NOW: Now = Now {
        year: 2026,
        month: 12,
        day: 29,
        hour: 14,
        minute: 5,
        second: 0,
        millis: 0,
    };

    pub fn said(at: u64, text: &str) -> Line {
        Line {
            at,
            text: text.into(),
            gap: false,
        }
    }

    #[test]
    fn a_note_is_kept_read_and_deleted() {
        let dir = Dir::new("kept");
        let shelf = Shelf::new(dir.0.join("meetings"));
        assert_eq!(shelf.count().unwrap(), 0, "no folder yet");
        let mut note = Note::new(7, NOW);
        assert_eq!(note.when, "29 Aralık 2026, 14:05");
        note.add(said(3, "Başlayalım."));
        shelf.keep_open(&note).unwrap();
        assert_eq!(shelf.count().unwrap(), 0, "it still runs");
        shelf.close(&note).unwrap();
        assert_eq!(shelf.read(7).unwrap(), note);
        assert!(!shelf.open_file(7).exists());
        let (heads, broken) = shelf.heads().unwrap();
        assert_eq!((heads.len(), heads[0].id, broken), (1, 7, 0));
        shelf.delete(7).unwrap();
        assert!(shelf.read(7).is_err());
        assert!(shelf.delete(7).is_err(), "told, not passed over");
    }

    #[test]
    fn what_a_crash_left_is_found_and_an_empty_one_goes() {
        let dir = Dir::new("crash");
        let shelf = Shelf::new(dir.0.clone());
        let mut note = Note::new(7, NOW);
        note.add(said(65, "Yarım kaldı."));
        shelf.keep_open(&note).unwrap();
        shelf.keep_open(&Note::new(8, NOW)).unwrap();
        fs::write(shelf.open_file(9), "{").unwrap();
        assert_eq!(shelf.recover().unwrap(), 1);
        let found = shelf.read(7).unwrap();
        assert_eq!((found.length, found.lines.len()), (65, 2));
        assert!(found.lines[1].gap);
        assert!(!shelf.open_file(8).exists() && !shelf.file(8).exists());
        assert!(dir.0.join("9.bad").exists(), "set aside");
        assert_eq!(shelf.recover().unwrap(), 0);
        // One broken note does not hide the others, and foreign files are none.
        fs::write(shelf.file(3), "{\"id\":").unwrap();
        fs::write(dir.0.join("x.json"), "{}").unwrap();
        let (heads, broken) = shelf.heads().unwrap();
        assert_eq!((heads.len(), broken), (1, 1));
    }

    #[test]
    fn a_note_is_bounded_and_its_lines_are_in_order() {
        let mut note = Note::default();
        note.add(said(5, "iki"));
        note.add(said(1, "bir"));
        note.add(said(5, "üç"));
        assert_eq!(note.said().collect::<Vec<_>>(), ["bir", "iki", "üç"]);
        assert!(!note.add(said(6, &"a".repeat(MAX_TEXT))));
        note.lines = vec![said(0, "a"); MAX_LINES];
        assert!(!note.add(said(6, "b")));
        // The longest still fits the store's file.
        let mut long = Note::new(1, NOW);
        while long.add(said(9_999, &"ş".repeat(40))) {}
        let dir = Dir::new("long");
        Shelf::new(dir.0.clone()).keep(&long).unwrap();
    }

    #[test]
    fn the_text_is_markdown_that_shows_what_was_said() {
        let mut note = Note::new(7, NOW);
        note.length = 3700;
        note.add(said(5, "C# ve *yıldız* <b>"));
        note.add(said(3661, "Bitti."));
        assert!(!note.text(true).contains("Özet"));
        note.summary = Some(Summary {
            about: "Bir_iki.".into(),
            decisions: vec!["Karar".into()],
            ..Summary::default()
        });
        assert_eq!(
            note.text(true),
            "# Toplantı notu, 29 Aralık 2026, 14:05\n\nSüre: 1 sa 1 dk\n\n## Özet\n\nBir\\_iki.\n\n\
## Kararlar\n\n- Karar\n\n## Yapılacaklar\n\nYok.\n\n## Döküm\n\n\
[00:05] C\\# ve \\*yıldız\\* \\<b\\>  \n[1:01:01] Bitti.  \n"
        );
        let plain = note.text(false);
        assert!(plain.contains("[00:05] C# ve *yıldız* <b>\n") && !plain.contains("##"));
    }

    #[test]
    fn an_export_never_writes_over_another() {
        let dir = Dir::new("export");
        let first = export(&dir.0, NOW, 7, "bir").unwrap();
        let second = export(&dir.0, NOW, 7, "iki").unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read_to_string(first).unwrap(), "bir");
        assert_eq!(fs::read_to_string(second).unwrap(), "iki");
        assert!(export(&dir.0.join("yok"), NOW, 7, "").is_err());
    }
}
