//! Dictation: what is said lands in the command bar's field, where it is corrected, and Enter has it
//! written where the cursor was. [`crate::voice`] hears it, [`crate::bar`] shows it, and here
//! `nyxfall.exe --dictate` writes it, which already knows how to type and which windows never to
//! type into. Only the user's own words or keys begin one: it is no [`crate::command::Action`], so no
//! routine, timer, plan or model can. The text is private: nothing here or there logs or keeps it.

use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Read, Write},
    process::ChildStdout,
    thread,
    time::Duration,
};

use serde::Deserialize;
use slint::{Timer, TimerMode};

use crate::screen;

/// The longest text, in characters; nyxfall takes no longer one.
pub const MAX_TEXT: usize = 1000;
/// A writer still not done by then hangs in another program.
const LIMIT: Duration = Duration::from_secs(20);
/// The longest answer read from it, and the longest reason in it.
const MAX_LINE: u64 = 4096;
const MAX_WHY: usize = 200;
const UNKNOWN: &str = "Yazma yarıda kaldı, bir kısmı yazılmış olabilir; önce pencereye bak.";

/// How many characters were written, and why not all of them.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Written {
    #[serde(rename = "written")]
    pub chars: usize,
    pub why: Option<String>,
}

impl Written {
    pub fn failed(why: &str) -> Self {
        Self {
            chars: 0,
            why: Some(why.to_owned()),
        }
    }
}

#[derive(Default)]
struct Writer {
    proc: Option<screen::Proc>,
    /// Counts the texts, so the late answer of an earlier writer is dropped.
    turn: u64,
}

thread_local! {
    static WRITER: RefCell<Writer> = RefCell::default();
    static HANGS: Timer = Timer::default();
}

/// Whether `text` asks for a dictation and for nothing else.
pub fn wanted(text: &str) -> bool {
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded
        .split_whitespace()
        .filter(|word| !["hey", "nyx", "lutfen"].contains(word))
        .collect();
    matches!(words[..], ["yaziya", "dok"] | ["dikte", "et"])
}

/// Whether `text`, heard in a dictation, ends it: "dur" alone.
pub fn ends(text: &str) -> bool {
    nyx_intent::fold(text) == "dur"
}

/// `text` on one line, as a line break could send or run it where it is written, and without the
/// signs that turn text around. The joiner inside an emoji stays.
pub fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .map(|c| match c {
            '\u{2028}' | '\u{2029}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `text` with what was heard next after it, and whether all of that fitted.
pub fn joined(text: &str, next: &str) -> (String, bool) {
    let mut all = text.to_owned();
    if !all.is_empty() && !all.ends_with(char::is_whitespace) {
        all.push(' ');
    }
    all.push_str(&plain(next));
    match all.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => (all[..end].to_owned(), false),
        None => (all, true),
    }
}

/// Has `text` written into `window` of process `pid`, which is in front; [`crate::bar::written`]
/// hears how it went.
pub fn write(window: isize, pid: u32, text: &str) -> Result<(), String> {
    stop();
    let (mut proc, stdout) = screen::child("--dictate")?;
    let mut line = serde_json::json!({"window": window, "pid": pid, "text": text}).to_string();
    line.push('\n');
    // It is far shorter than the pipe's buffer, so this never waits for the reader.
    proc.stdin
        .write_all(line.as_bytes())
        .and_then(|()| proc.stdin.flush())
        .map_err(|_| "Yazacak program başlamadı.")?;
    let turn = WRITER.with_borrow_mut(|w| {
        w.turn += 1;
        w.turn
    });
    let all = text.chars().count();
    thread::Builder::new()
        .name("nyx-dictation".into())
        .spawn(move || {
            let how = answer(stdout, all);
            let _ = slint::invoke_from_event_loop(move || done(turn, how));
        })
        .map_err(|_| "Yazacak program okunamadı.")?;
    WRITER.with_borrow_mut(|w| w.proc = Some(proc));
    // Ended, it closes its output, which the thread above tells.
    HANGS.with(|t| t.start(TimerMode::SingleShot, LIMIT, end));
    Ok(())
}

/// Stops the writer, if one is at work; nobody hears of it any more.
pub fn stop() {
    WRITER.with_borrow_mut(|w| w.turn += 1);
    end();
}

fn end() {
    HANGS.with(Timer::stop);
    drop(WRITER.with_borrow_mut(|w| w.proc.take()));
}

fn done(turn: u64, how: Written) {
    if WRITER.with_borrow(|w| w.turn) == turn {
        end();
        crate::bar::written(how);
    }
}

/// The writer's one line about a text of `all` characters.
fn answer(stdout: ChildStdout, all: usize) -> Written {
    let mut line = String::new();
    // A failed read leaves no whole line, which is refused next.
    let _ = BufReader::new(stdout.take(MAX_LINE)).read_line(&mut line);
    parse(&line, all).unwrap_or_else(|| Written::failed(UNKNOWN))
}

fn parse(line: &str, all: usize) -> Option<Written> {
    let how: Written = serde_json::from_str(line).ok()?;
    let fits = match &how.why {
        None => how.chars == all,
        Some(why) => {
            how.chars <= all
                && !why.is_empty()
                && why.chars().count() <= MAX_WHY
                && !why.chars().any(char::is_control)
        }
    };
    fits.then_some(how)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_bare_order_begins_a_dictation() {
        for text in [
            "yazıya dök",
            "Yazıya dök.",
            "YAZIYA DÖK",
            "Dikte et!",
            "hey Nyx, dikte et",
            "lütfen yazıya dök",
            "dikte et lütfen",
        ] {
            assert!(wanted(text), "{text}");
        }
        for text in [
            "",
            "dikte",
            "yazıya",
            "dikte etme",
            "yazıya dökme",
            "toplantıyı yazıya dök",
            "duygularımı yazıya döktüm",
            "bunu yazıya dökmek zor",
            "yazıya döker misin diye sordu",
            "öğretmen bize dikte etti",
            "bana ne yapacağımı dikte et bakalım",
            "dikte et dedi",
            "5 dakika sonra dikte et",
            "çayı yere dök",
            "kedi et yedi",
            "dikkat et",
            "yazıya bak",
        ] {
            assert!(!wanted(text), "{text}");
        }
    }

    #[test]
    fn no_rule_makes_a_command_of_it_so_nothing_else_can_begin_one() {
        for text in ["yazıya dök", "dikte et", "5 dakika sonra dikte et"] {
            let (_, ruled) = crate::voice::rules(text);
            assert!(!matches!(ruled, Some(Ok(_))), "{text}: {ruled:?}");
        }
    }

    #[test]
    fn dur_alone_ends_it() {
        assert!(ends("Dur."));
        for text in ["dur bir dakika", "durdur", "orada dur", ""] {
            assert!(!ends(text), "{text}");
        }
    }

    #[test]
    fn a_text_is_one_line_of_bounded_length() {
        assert_eq!(plain(" a\r\nb\tc\u{1b}d\u{2028}e\n"), "a  b c d e");
        assert_eq!(plain("a\u{202e}b\u{2066}c\u{2069}\u{200f}d"), "abcd");
        assert_eq!(plain("👨\u{200d}👩"), "👨\u{200d}👩", "one picture");
        assert_eq!(joined("", "Merhaba."), ("Merhaba.".into(), true));
        assert_eq!(joined("Bir.", " İki.\n"), ("Bir. İki.".into(), true));
        assert_eq!(joined("Bir. ", "İki."), ("Bir. İki.".into(), true));
        let (text, all) = joined(&"ş".repeat(MAX_TEXT - 2), "abc");
        assert_eq!((text.chars().count(), all), (MAX_TEXT, false));
        assert!(text.ends_with(" a"));
    }

    #[test]
    fn the_writer_is_believed_only_when_its_answer_fits() {
        let ok = |chars, why: Option<&str>| {
            Some(Written {
                chars,
                why: why.map(str::to_owned),
            })
        };
        assert_eq!(parse(r#"{"written":5,"why":null}"#, 5), ok(5, None));
        let half = r#"{"written":2,"why":"İmleç başka bir yere geçti."}"#;
        assert_eq!(parse(half, 5), ok(2, Some("İmleç başka bir yere geçti.")));
        for bad in [
            "",
            "{",
            r#"{"written":4,"why":null}"#,
            r#"{"written":6,"why":"x"}"#,
            r#"{"written":1,"why":""}"#,
            r#"{"written":1,"why":"a\nb"}"#,
            r#"{"written":5,"why":null,"text":"x"}"#,
        ] {
            assert_eq!(parse(bad, 5), None, "{bad}");
        }
    }

    #[test]
    fn a_test_starts_no_writer() {
        assert!(write(1, 1, "a").is_err());
        assert_eq!(crate::gate::held(), ["nyxfall"]);
    }
}
