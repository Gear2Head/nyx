//! Dictation: what is said lands in the command bar's field, where it is corrected, and Enter has it
//! written where the cursor was. [`crate::voice`] hears it, [`crate::bar`] shows it, and here
//! `nyxfall.exe --dictate` writes it, which already knows how to type and which windows never to
//! type into. Held, Ctrl+Win or what [`crate::keys`] has instead does the same without the bar:
//! [`crate::voice`] hears until it is let go, and the text is pasted where the cursor is. Only the user's own words or keys begin one: it
//! is no [`crate::command::Action`], so no routine, timer, plan or model can. The text is private:
//! nothing here or there logs it, and the last one is only kept in memory, for [`KEPT`], so one that
//! could not be pasted is not lost. Only [`history`], off by default, keeps more.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::ChildStdout,
    thread,
    time::Duration,
};

use serde::Deserialize;
use slint::{Timer, TimerMode};

use crate::{island, screen, settings::HubPrefs};

pub mod history;

/// The longest text, in characters; nyxfall takes no longer one.
pub const MAX_TEXT: usize = 1000;
/// A writer still not done by then hangs in another program.
const LIMIT: Duration = Duration::from_secs(20);
/// The longest answer read from it, and the longest reason in it.
const MAX_LINE: u64 = 4096;
const MAX_WHY: usize = 200;
pub const PASTING: &str = "Önceki yazı hâlâ yapıştırılıyor; birazdan yeniden dene.";
/// How long the last text can be pasted again.
const KEPT: Duration = Duration::from_secs(10 * 60);
/// The most words of the user's own, and the longest of them, in characters.
const MAX_WORDS: usize = 200;
const MAX_WORD: usize = 80;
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

/// How a text goes out. Each has its own writer: ended early, a paste would not give the clipboard
/// back.
#[derive(Clone, Copy)]
enum Way {
    Type,
    Paste,
}

/// Hears how it went.
type Done = fn(Written);

thread_local! {
    static WRITERS: [RefCell<Writer>; 2] = Default::default();
    static HANGS: [Timer; 2] = Default::default();
    /// The last text that was to be pasted, and when it is forgotten.
    static LAST: RefCell<String> = const { RefCell::new(String::new()) };
    static FORGETS: Timer = Timer::default();
    /// How a word is heard, and how the user wants it written.
    static WORDS: RefCell<BTreeMap<String, String>> = const { RefCell::new(BTreeMap::new()) };
}

/// Reads the user's own words kept at `prefs`, and whether there is a [`history`].
pub fn start_words(prefs: &Path) {
    let prefs = HubPrefs::load(prefs);
    WORDS.set(prefs.words);
    history::set_on(prefs.dictation_log);
}

pub fn words() -> BTreeMap<String, String> {
    WORDS.with_borrow(Clone::clone)
}

/// Keeps `words` for the next start, then uses them.
fn keep_words(words: BTreeMap<String, String>) -> Result<(), String> {
    island::write(|prefs| prefs.words = words.clone())
        .map_err(|e| format!("Sözcükler kaydedilemedi: {e}"))?;
    WORDS.set(words);
    Ok(())
}

/// Has `heard` written as `wanted` from now on, or says why not.
pub fn add_word(heard: &str, wanted: &str) -> Result<(), String> {
    let (heard, wanted) = (plain(heard), plain(wanted));
    let long = |text: &str| text.chars().count() > MAX_WORD;
    if spoken(&heard).is_empty() || wanted.is_empty() {
        return Err("İki kutuyu da doldur: nasıl duyuluyor, nasıl yazılsın.".into());
    }
    if long(&heard) || long(&wanted) {
        return Err(format!("Bir sözcük en çok {MAX_WORD} harf olabilir."));
    }
    // What may not be typed, a key or Kübra's, is not kept either.
    for text in [&heard, &wanted] {
        crate::voice::typable(text)?;
    }
    let mut words = words();
    words.retain(|old, _| spoken(old) != spoken(&heard));
    if words.len() >= MAX_WORDS {
        return Err(format!("En çok {MAX_WORDS} sözcük eklenebilir."));
    }
    words.insert(heard, wanted);
    keep_words(words)
}

pub fn remove_word(heard: &str) -> Result<(), String> {
    let mut words = words();
    words.remove(heard);
    keep_words(words)
}

/// The words of `text` as they are compared: folded, with where each stands.
fn spans(text: &str) -> Vec<(usize, usize, String)> {
    let mut found = Vec::new();
    let mut from = None;
    for (at, c) in text.char_indices().chain([(text.len(), ' ')]) {
        match (c.is_alphanumeric(), from) {
            (true, None) => from = Some(at),
            (false, Some(start)) => {
                found.push((start, at, nyx_intent::fold(&text[start..at])));
                from = None;
            }
            _ => {}
        }
    }
    found
}

fn spoken(text: &str) -> Vec<String> {
    spans(text).into_iter().map(|(.., word)| word).collect()
}

/// `text` with the user's own words written the way they want; what follows one after an
/// apostrophe stays. The longest that fits wins.
pub fn corrected(text: &str) -> String {
    WORDS.with_borrow(|words| corrected_by(words, text))
}

fn corrected_by(words: &BTreeMap<String, String>, text: &str) -> String {
    let mut known: Vec<(Vec<String>, &String)> = words
        .iter()
        .map(|(heard, wanted)| (spoken(heard), wanted))
        .filter(|(heard, _)| !heard.is_empty())
        .collect();
    known.sort_by_key(|(heard, _)| std::cmp::Reverse(heard.len()));
    let said = spans(text);
    let (mut out, mut done, mut i) = (String::new(), 0, 0);
    while i < said.len() {
        let fits = known.iter().find(|(heard, _)| {
            said.get(i..i + heard.len())
                .is_some_and(|part| part.iter().zip(heard).all(|(a, b)| a.2 == *b))
                // Words of one entry stand side by side, with no sentence ending between them.
                && said[i..i + heard.len()]
                    .windows(2)
                    .all(|two| text[two[0].1..two[1].0].chars().all(|c| c == ' ' || c == '-'))
        });
        let Some((heard, wanted)) = fits else {
            i += 1;
            continue;
        };
        out.push_str(&text[done..said[i].0]);
        out.push_str(wanted);
        i += heard.len();
        done = said[i - 1].1;
    }
    out.push_str(&text[done..]);
    out
}

/// Whether `text` asks for the last dictated text once more and for nothing else.
pub fn wants_again(text: &str) -> bool {
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded
        .split_whitespace()
        .filter(|word| !["hey", "nyx", "lutfen", "yeniden", "tekrar"].contains(word))
        .collect();
    matches!(
        words[..],
        ["son", "diktemi" | "dikteyi" | "yazdigimi", "yapistir"]
    )
}

/// Keeps `text`, about to be pasted, for [`KEPT`].
pub fn remember(text: &str) {
    forget();
    LAST.set(text.to_owned());
    FORGETS.with(|timer| timer.start(TimerMode::SingleShot, KEPT, forget));
}

pub fn last() -> Option<String> {
    LAST.with_borrow(|text| (!text.is_empty()).then(|| text.clone()))
}

fn forget() {
    nyx_kubra::code::wipe(LAST.take());
}

fn writer<R>(way: Way, f: impl FnOnce(&mut Writer) -> R) -> R {
    WRITERS.with(|all| f(&mut all[way as usize].borrow_mut()))
}

/// The window in front and its process, where the cursor is.
#[cfg(not(test))]
pub fn front() -> Option<(isize, u32)> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetShellWindow, GetWindowThreadProcessId,
    };
    let mut pid = 0;
    // SAFETY: plain queries; a stale handle only leaves the 0.
    let window = unsafe {
        let window = GetForegroundWindow();
        GetWindowThreadProcessId(window, Some(&mut pid));
        (window != GetShellWindow()).then_some(window.0 as isize)?
    };
    (window != 0 && pid != 0 && pid != std::process::id()).then_some((window, pid))
}

#[cfg(test)]
pub fn front() -> Option<(isize, u32)> {
    Some((5, 7))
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
    start(Way::Type, window, pid, text, crate::bar::written)
}

/// Whether a paste is at work, which must not be cut short.
pub fn pasting() -> bool {
    writer(Way::Paste, |w| w.proc.is_some())
}

/// Has `text` pasted into `window` of process `pid`, if it is still in front; `done` hears how it
/// went. What the user has on the clipboard comes back.
pub fn paste(window: isize, pid: u32, text: &str, done: Done) -> Result<(), String> {
    if pasting() {
        return Err(PASTING.into());
    }
    start(Way::Paste, window, pid, text, done)
}

fn start(way: Way, window: isize, pid: u32, text: &str, done: Done) -> Result<(), String> {
    let (mut proc, stdout) = screen::child("--dictate")?;
    let mut line = serde_json::json!({"window": window, "pid": pid, "text": text});
    if let Way::Paste = way {
        line["paste"] = true.into();
    }
    let mut line = line.to_string();
    line.push('\n');
    // It is far shorter than the pipe's buffer, so this never waits for the reader.
    proc.stdin
        .write_all(line.as_bytes())
        .and_then(|()| proc.stdin.flush())
        .map_err(|_| "Yazacak program başlamadı.")?;
    let turn = writer(way, |w| {
        w.turn += 1;
        w.turn
    });
    let all = text.chars().count();
    thread::Builder::new()
        .name("nyx-dictation".into())
        .spawn(move || {
            let how = answer(stdout, all);
            let _ = slint::invoke_from_event_loop(move || told(way, turn, how, done));
        })
        .map_err(|_| "Yazacak program okunamadı.")?;
    writer(way, |w| w.proc = Some(proc));
    // Ended, it closes its output, which the thread above tells.
    HANGS.with(|t| t[way as usize].start(TimerMode::SingleShot, LIMIT, move || end(way)));
    Ok(())
}

/// Stops the writer that types, if one is at work; nobody hears of it any more.
pub fn stop() {
    writer(Way::Type, |w| w.turn += 1);
    end(Way::Type);
}

fn end(way: Way) {
    HANGS.with(|t| t[way as usize].stop());
    drop(writer(way, |w| w.proc.take()));
}

fn told(way: Way, turn: u64, how: Written, done: Done) {
    if writer(way, |w| w.turn) == turn {
        end(way);
        done(how);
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
    fn the_user_s_own_words_are_written_their_way() {
        let words = BTreeMap::from([
            ("klod".to_owned(), "Claude".to_owned()),
            ("klod kod".to_owned(), "Claude Code".to_owned()),
            ("ışık".to_owned(), "Işık".to_owned()),
        ]);
        for (said, written) in [
            (
                "Klod'a sor, klod kod açık.",
                "Claude'a sor, Claude Code açık.",
            ),
            ("klod. kod yaz", "Claude. kod yaz"),
            ("klodu aç", "klodu aç"),
            ("bu ışık", "bu Işık"),
            ("", ""),
            ("…", "…"),
        ] {
            assert_eq!(corrected_by(&words, said), written, "{said}");
        }
    }

    #[test]
    fn the_last_text_is_kept_until_it_is_forgotten() {
        assert_eq!(last(), None);
        remember("bir");
        remember("iki");
        assert_eq!(last().as_deref(), Some("iki"));
        forget();
        assert_eq!(last(), None);
        for (text, asks) in [
            ("Son diktemi yapıştır.", true),
            ("hey nyx son yazdığımı tekrar yapıştır", true),
            ("yapıştır", false),
            ("son diktemi yapıştır ve ışığı kapat", false),
        ] {
            assert_eq!(wants_again(text), asks, "{text}");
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
        assert!(paste(1, 1, "a", |_| {}).is_err());
        assert_eq!(crate::gate::held(), ["nyxfall", "nyxfall"]);
        assert!(!pasting());
    }
}
