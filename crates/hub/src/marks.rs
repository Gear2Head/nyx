//! "Numaraları göster", "4'e tıkla" and "bana göster: kaydet düğmesi nerede": marks on the window in
//! front. `nyxfall.exe --marks` draws them and clicks, as it already knows which windows and fields
//! never to touch; it lives as long as they do. Only the user's own words begin one: it is no
//! [`crate::command::Action`], so no routine, timer, plan or model can. Nothing of the screen leaves
//! this computer, and nothing here is logged or remembered.

use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Read, Write},
    process::ChildStdout,
    thread,
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::json;
use slint::{Timer, TimerMode};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::{screen, voice};

/// The most numbers there are at once.
const MAX_NUMBER: usize = 99;
/// The longest name asked for, in words and characters.
const MAX_NAME: (usize, usize) = (8, 60);
/// Another program that hangs may hold an answer until then.
const LIMIT: Duration = Duration::from_secs(10);
/// So long the next click still hears why the numbers went.
const FRESH: Duration = Duration::from_secs(60);
/// The longest line read from the child, and the longest text in it.
const MAX_LINE: u64 = 4 << 10;
const MAX_TEXT: usize = 200;

const FAILED: &str = "Pencereye bakamadım.";
const NONE: &str = "Ekranda numara yok; önce \"numaraları göster\" de.";
const WAITING: &str = "Önce ekrandaki onayı cevapla.";
const CLICKING: &str = "Önceki tıklama bitmedi, birazdan yeniden söyle.";
const AT_WORK: &str = "Ekranda bir iş sürüyor, önce o bitsin.";

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Wish {
    Numbers,
    Hide,
    Click(usize),
    /// Where the control of that name is, folded.
    Point(String),
}

type Done = Box<dyn FnOnce(Result<String, String>)>;

#[derive(Default)]
struct Marks {
    proc: Option<screen::Proc>,
    /// Counts the marks, so the late lines of earlier ones are dropped.
    turn: u64,
    /// How many numbers stand; 0 also while a frame does.
    count: usize,
    /// Hears the answer to what was asked last.
    done: Option<Done>,
    /// When and why the last numbers went by themselves.
    gone: Option<(Instant, String)>,
}

thread_local! {
    static MARKS: RefCell<Marks> = RefCell::default();
    static HANGS: Timer = Timer::default();
}

/// Whether `text` asks for marks or a click on one.
pub(crate) fn asked(text: &str) -> bool {
    wish(text).is_some()
}

/// What `text` asks for, as a whole sentence only.
pub(crate) fn wish(text: &str) -> Option<Wish> {
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded
        .split_whitespace()
        .filter(|word| !["hey", "nyx", "lutfen"].contains(word))
        .collect();
    match words[..] {
        ["numaralari" | "numaralar", "goster"] | ["numaralari", "gosterir", "misin"] => {
            Some(Wish::Numbers)
        }
        ["numaralari", "gizle" | "kapat" | "kaldir"] => Some(Wish::Hide),
        [ref what @ .., "tikla" | "tiklasana"] | [ref what @ .., "tiklar", "misin"] => {
            number(what).map(Wish::Click)
        }
        ["bana", "goster", ref name @ .., "nerede" | "nerde"]
        | [ref name @ .., "nerede" | "nerde", "bana", "goster"]
        | ["bana", ref name @ .., "nerede" | "nerde", "goster"] => {
            let name = named(name)?;
            // A file or folder is opened where it is, as ever.
            crate::paths::heard(text)
                .is_none()
                .then_some(Wish::Point(name))
        }
        _ => None,
    }
}

fn named(words: &[&str]) -> Option<String> {
    let name = words.join(" ");
    let fits = (1..=MAX_NAME.0).contains(&words.len()) && name.chars().count() <= MAX_NAME.1;
    fits.then_some(name)
}

/// The number in "4'e", "dörde", "4 numaraya", "numara 4'e", "on ikiye"; folded. "Bir tıkla" is no
/// number: without "numara" a word counts only as what is clicked on, "bire".
fn number(words: &[&str]) -> Option<usize> {
    let (said, bare) = match words {
        [said @ .., "numaraya"] | ["numara", said @ ..] => (said, false),
        [said @ .., "numarali", "ogeye" | "dugmeye"] => (said, false),
        said => (said, true),
    };
    if bare && said.last().is_some_and(|word| names(word)) {
        return None;
    }
    let n = match said {
        // "Ona tıkla" is about something else than a ten.
        ["ona"] if bare => return None,
        [one] => digits(one).or_else(|| ten(one)).or_else(|| unit(one))?,
        [tens, one] => ten(tens).filter(|_| !tens.ends_with(['a', 'e']))? + unit(one)?,
        _ => return None,
    };
    (1..=MAX_NUMBER).contains(&n).then_some(n)
}

/// "4", and "4e" as it is heard without the apostrophe.
fn digits(word: &str) -> Option<usize> {
    const ENDINGS: [&str; 5] = ["", "a", "e", "ya", "ye"];
    let end = word.find(|c: char| !c.is_ascii_digit());
    let (number, ending) = word.split_at(end.unwrap_or(word.len()));
    let short = number.len() <= 2 && ENDINGS.contains(&ending);
    number.parse().ok().filter(|_| short)
}

const UNITS: [(&str, &str); 9] = [
    ("bir", "bire"),
    ("iki", "ikiye"),
    ("uc", "uce"),
    ("dort", "dorde"),
    ("bes", "bese"),
    ("alti", "altiya"),
    ("yedi", "yediye"),
    ("sekiz", "sekize"),
    ("dokuz", "dokuza"),
];
const TENS: [(&str, &str); 9] = [
    ("on", "ona"),
    ("yirmi", "yirmiye"),
    ("otuz", "otuza"),
    ("kirk", "kirka"),
    ("elli", "elliye"),
    ("altmis", "altmisa"),
    ("yetmis", "yetmise"),
    ("seksen", "seksene"),
    ("doksan", "doksana"),
];

/// Whether `word` is a number as it is counted, "bir", and not as it is clicked on, "bire".
fn names(word: &str) -> bool {
    UNITS.iter().chain(&TENS).any(|(bare, _)| word == *bare)
}

fn unit(word: &str) -> Option<usize> {
    place(word, &UNITS)
}

fn ten(word: &str) -> Option<usize> {
    place(word, &TENS).map(|n| n * 10)
}

fn place(word: &str, names: &[(&str, &str)]) -> Option<usize> {
    let at = names
        .iter()
        .position(|(bare, to)| word == *bare || word == *to)?;
    Some(at + 1)
}

/// Does `wish`; `done` hears how it went, at once or when the child has told. Nothing is drawn or
/// clicked over an approval, which only the user's own hand or word answers.
pub(crate) fn run(wish: Wish, done: impl FnOnce(Result<String, String>) + 'static) {
    let result = match wish {
        Wish::Hide => {
            let stood = MARKS.with_borrow(|m| m.proc.is_some());
            stop();
            let line = if stood {
                "Kaldırdım."
            } else {
                "Ekranda numara yok."
            };
            return done(Ok(line.into()));
        }
        _ if voice::approving() => Err(WAITING.to_owned()),
        _ if screen::running() => Err(AT_WORK.to_owned()),
        Wish::Numbers => begin(json!({"cmd": "numbers"})),
        Wish::Point(name) => begin(json!({"cmd": "point", "name": name})),
        Wish::Click(n) => click(n),
    };
    if let Err(why) = result {
        return done(Err(why));
    }
    MARKS.with_borrow_mut(|m| m.done = Some(Box::new(done)));
    HANGS.with(|t| {
        t.start(TimerMode::SingleShot, LIMIT, || {
            end(Some(FAILED.to_owned()));
        });
    });
}

/// Takes the marks away. Nobody hears of what was asked before.
pub(crate) fn stop() {
    HANGS.with(Timer::stop);
    let old = MARKS.with_borrow_mut(|m| {
        let turn = m.turn + 1;
        std::mem::replace(
            m,
            Marks {
                turn,
                ..Marks::default()
            },
        )
    });
    // Its child ends with it.
    drop(old);
}

/// The user cut Nyx off: what was asked for and is not done yet is not done any more. Numbers that
/// stand stay, as the next words may be about them.
pub(crate) fn cancel() {
    if MARKS.with_borrow(|m| m.done.is_some()) {
        stop();
    }
}

/// Has the window in front marked as `order` says.
fn begin(mut order: serde_json::Value) -> Result<(), String> {
    stop();
    let mut pid = 0;
    // SAFETY: plain queries; no window leaves the 0.
    let window = unsafe {
        let window = GetForegroundWindow();
        GetWindowThreadProcessId(window, Some(&mut pid));
        window.0 as isize
    };
    order["window"] = window.into();
    order["pid"] = pid.into();
    // The windows of password managers are left alone, as their copies are.
    order["avoid"] = json!(nyx_clip::DEFAULT_EXCLUDE);
    let (mut proc, stdout) = screen::child("--marks")?;
    write(&mut proc, &order)?;
    let turn = MARKS.with_borrow(|m| m.turn);
    thread::Builder::new()
        .name("nyx-marks".into())
        .spawn(move || read(stdout, turn))
        .map_err(|_| FAILED)?;
    MARKS.with_borrow_mut(|m| m.proc = Some(proc));
    Ok(())
}

fn click(n: usize) -> Result<(), String> {
    MARKS.with_borrow_mut(|m| {
        if m.done.is_some() {
            return Err(CLICKING.to_owned());
        }
        let count = m.count;
        let Some(proc) = m.proc.as_mut().filter(|_| count > 0) else {
            let gone = m.gone.as_ref().filter(|(at, _)| at.elapsed() < FRESH);
            return Err(gone.map_or(NONE, |(_, why)| why).to_owned());
        };
        if n > count {
            return Err(format!("{n} numara yok; en büyüğü {count}."));
        }
        write(proc, &json!({"cmd": "click", "n": n}))
    })
}

fn write(proc: &mut screen::Proc, order: &serde_json::Value) -> Result<(), String> {
    // It is far shorter than the pipe's buffer, so this never waits for the reader.
    writeln!(proc.stdin, "{order}")
        .and_then(|()| proc.stdin.flush())
        .map_err(|_| FAILED.to_owned())
}

/// What the child tells; see `nyxfall/src/marks.rs`.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    /// `more` when the window has more than got a number, or was looked at.
    Shown {
        count: usize,
        more: bool,
    },
    Pointed {
        label: String,
        more: bool,
    },
    Sure {
        label: String,
    },
    Clicked {
        label: String,
    },
    End {
        why: Option<String>,
    },
}

/// Hands each of the child's lines to the UI thread until one ends the marks, breaks a rule or is
/// missing.
fn read(stdout: ChildStdout, turn: u64) {
    let mut stdout = BufReader::new(stdout);
    loop {
        let mut line = String::new();
        // A failed read leaves no whole line, which is refused next.
        let _ = stdout.by_ref().take(MAX_LINE).read_line(&mut line);
        let event = parse(&line).unwrap_or_else(|| Event::End {
            why: Some(FAILED.to_owned()),
        });
        let last = matches!(event, Event::End { .. } | Event::Clicked { .. });
        let told = slint::invoke_from_event_loop(move || heard(turn, event));
        if last || told.is_err() {
            return;
        }
    }
}

fn parse(line: &str) -> Option<Event> {
    let event = serde_json::from_str(line).ok()?;
    let fits = |text: &str| {
        !text.is_empty() && text.chars().count() <= MAX_TEXT && !text.chars().any(char::is_control)
    };
    match &event {
        Event::Shown { count, .. } => (1..=MAX_NUMBER).contains(count),
        Event::Pointed { label, .. } | Event::Sure { label } | Event::Clicked { label } => {
            fits(label)
        }
        Event::End { why } => why.as_deref().is_none_or(fits),
    }
    .then_some(event)
}

fn heard(turn: u64, event: Event) {
    if MARKS.with_borrow(|m| m.turn) != turn {
        return;
    }
    match event {
        Event::Shown { count, more } => {
            MARKS.with_borrow_mut(|m| m.count = count);
            let rest = if more {
                " Pencerede numara almayan başka öğeler de var."
            } else {
                ""
            };
            answer(Ok(format!(
                "{count} numara koydum. Birini söyleyip \"tıkla\" de.{rest}"
            )));
        }
        Event::Pointed { label, more } => {
            let rest = if more {
                " Pencerenin tamamına bakamadım, aynı adda başka bir öğe daha olabilir."
            } else {
                ""
            };
            answer(Ok(format!("{label} çerçevenin içinde.{rest}")));
        }
        Event::Sure { label } => answer(Ok(format!(
            "{label}: emin misin? Tıklamam için aynı numarayı bir daha söyle."
        ))),
        Event::Clicked { label } => {
            let done = MARKS.with_borrow_mut(|m| m.done.take());
            stop();
            if let Some(done) = done {
                done(Ok(format!("Tıkladım: {label}.")));
            }
        }
        Event::End { why } => end(why),
    }
}

fn answer(result: Result<String, String>) {
    HANGS.with(Timer::stop);
    if let Some(done) = MARKS.with_borrow_mut(|m| m.done.take()) {
        done(result);
    }
}

/// The marks went by themselves: who waits for an answer hears `why`, else the next click does.
fn end(why: Option<String>) {
    let (done, stood) = MARKS.with_borrow_mut(|m| (m.done.take(), m.count > 0));
    stop();
    match done {
        Some(done) => done(Err(why.unwrap_or_else(|| NONE.to_owned()))),
        None if stood => {
            MARKS.with_borrow_mut(|m| m.gone = why.map(|why| (Instant::now(), why)));
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    #[test]
    fn a_number_is_clicked_only_when_the_whole_sentence_says_so() {
        for (text, n) in [
            ("4'e tıkla", 4),
            ("4’e tıkla.", 4),
            ("4e tıkla", 4),
            ("Dörde tıkla!", 4),
            ("12'ye tıkla", 12),
            ("on ikiye tıkla", 12),
            ("yirmiye tıkla", 20),
            ("doksan dokuza tıkla", 99),
            ("4 numaraya tıkla", 4),
            ("on numaraya tıkla", 10),
            ("numara üçe tıklar mısın", 3),
            ("bire tıkla", 1),
            ("bire tıklar mısın", 1),
            ("4 tıkla", 4),
            ("bir numaraya tıkla", 1),
            ("numara bir tıkla", 1),
            ("4 numaralı düğmeye tıkla", 4),
            ("hey Nyx, 7'ye tıkla lütfen", 7),
        ] {
            assert_eq!(wish(text), Some(Wish::Click(n)), "{text}");
        }
        for text in [
            "",
            "tıkla",
            "ona tıkla",
            "buna tıkla",
            "0'a tıkla",
            "100'e tıkla",
            "4'e tıklama",
            "4'e tıkladım",
            "sakın 4'e tıkla",
            "4 dakika sonra 5'e tıkla",
            "4'e 5'e tıkla",
            "kaydet düğmesine tıkla",
            "ışığı 4'e tıkla",
            "4'ü aç",
            "ona dörde tıkla",
            "bir tıkla",
            "bir tıklar mısın",
            "bir tıklasana",
            "iki tıkla",
            "on tıkla",
            "on iki tıkla",
        ] {
            assert_eq!(wish(text), None, "{text}");
        }
    }

    #[test]
    fn the_numbers_come_and_go_by_their_own_sentences() {
        for text in [
            "numaraları göster",
            "Nyx, numaraları göster.",
            "numaraları gösterir misin",
        ] {
            assert_eq!(wish(text), Some(Wish::Numbers), "{text}");
        }
        for text in ["numaraları gizle", "Numaraları kapat", "numaraları kaldır"] {
            assert_eq!(wish(text), Some(Wish::Hide), "{text}");
        }
        for text in [
            "telefon numaralarını göster",
            "numaraları gösterme",
            "numaraları göster dedi",
            "10 dakika sonra numaraları göster",
            "numara",
        ] {
            assert_eq!(wish(text), None, "{text}");
        }
    }

    #[test]
    fn a_control_is_shown_only_when_she_is_asked_to_show_it() {
        for (text, name) in [
            ("bana göster: kaydet düğmesi nerede?", "kaydet dugmesi"),
            ("Bana göster, Ayarlar nerede", "ayarlar"),
            ("kaydet düğmesi nerede, bana göster", "kaydet dugmesi"),
            ("bana kaydet düğmesi nerede göster", "kaydet dugmesi"),
        ] {
            assert_eq!(wish(text), Some(Wish::Point(name.into())), "{text}");
        }
        let long = format!("bana göster: {} nerede", "çok ".repeat(9));
        for text in [
            "kaydet düğmesi nerede",
            "Ankara nerede?",
            "bana göster nerede",
            "bana göster",
            "bana göster: kaydet düğmesi",
            &long,
        ] {
            assert_eq!(wish(text), None, "{text}");
        }
    }

    #[test]
    fn the_child_is_believed_only_when_its_line_fits() {
        assert_eq!(
            parse(r#"{"event":"shown","count":12,"more":false}"#),
            Some(Event::Shown {
                count: 12,
                more: false
            })
        );
        assert_eq!(
            parse(r#"{"event":"end","why":null}"#),
            Some(Event::End { why: None })
        );
        let long = format!(r#"{{"event":"clicked","label":"{}"}}"#, "a".repeat(201));
        for bad in [
            "",
            "{",
            r#"{"event":"shown","count":5}"#,
            r#"{"event":"shown","count":0,"more":false}"#,
            r#"{"event":"shown","count":100,"more":false}"#,
            r#"{"event":"pointed","label":"","more":false}"#,
            r#"{"event":"pointed","label":"a\nb","more":false}"#,
            r#"{"event":"clicked","label":"a","x":1}"#,
            r#"{"event":"type","text":"a"}"#,
            &long,
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    type Told = Rc<RefCell<Vec<Result<String, String>>>>;

    /// Where the answers go.
    fn ear() -> (Told, Done) {
        let told = Rc::new(RefCell::new(Vec::new()));
        let ear = told.clone();
        (told, Box::new(move |result| ear.borrow_mut().push(result)))
    }

    fn waits(count: usize) -> (Told, u64) {
        stop();
        let (told, done) = ear();
        let turn = MARKS.with_borrow_mut(|m| {
            m.done = Some(done);
            m.count = count;
            m.turn
        });
        (told, turn)
    }

    #[test]
    fn why_the_numbers_went_is_told_with_the_next_click() {
        let (told, turn) = waits(0);
        heard(
            turn,
            Event::Shown {
                count: 5,
                more: false,
            },
        );
        assert!(told.borrow()[0].as_ref().unwrap().starts_with("5 numara"));
        let moved = "Pencere yerinden oynadı.";
        let why = Some(moved.to_owned());
        heard(turn, Event::End { why });
        assert_eq!(told.borrow().len(), 1, "it is no news by itself");
        let (told, done) = ear();
        run(Wish::Click(4), done);
        assert_eq!(told.take(), [Err(moved.to_owned())]);
        stop();
        let (told, done) = ear();
        run(Wish::Click(4), done);
        assert_eq!(told.take(), [Err(NONE.to_owned())]);
    }

    #[test]
    fn a_refused_click_says_why_and_late_lines_are_dropped() {
        let (told, turn) = waits(5);
        let why = Some("Öndeki pencere değişti.".to_owned());
        heard(turn, Event::End { why: why.clone() });
        assert_eq!(told.take(), [Err(why.clone().unwrap())]);
        let label = "\"Kaydet\" düğmesi".to_owned();
        let (told, turn) = waits(5);
        heard(
            turn - 1,
            Event::Clicked {
                label: label.clone(),
            },
        );
        assert!(told.borrow().is_empty());
        heard(turn, Event::Clicked { label });
        assert_eq!(
            told.take(),
            [Ok("Tıkladım: \"Kaydet\" düğmesi.".to_owned())]
        );
        assert_eq!(MARKS.with_borrow(|m| m.count), 0, "the numbers are gone");
    }

    #[test]
    fn cutting_her_off_ends_only_what_is_not_done_yet() {
        let (told, turn) = waits(5);
        // A second click waits for the first.
        let (second, done) = ear();
        run(Wish::Click(4), done);
        assert_eq!(second.take(), [Err(CLICKING.to_owned())]);
        cancel();
        let label = "\"Kaydet\" düğmesi".to_owned();
        heard(turn, Event::Clicked { label });
        assert!(told.borrow().is_empty());
        assert_eq!(MARKS.with_borrow(|m| m.count), 0);
        let (_, turn) = waits(0);
        heard(
            turn,
            Event::Shown {
                count: 5,
                more: false,
            },
        );
        cancel();
        assert_eq!(MARKS.with_borrow(|m| m.count), 5, "they stand");
    }

    #[test]
    fn a_frame_that_went_is_no_reason_for_a_later_click() {
        let (_, turn) = waits(0);
        let label = "\"Ara\" kutusu".to_owned();
        heard(turn, Event::Pointed { label, more: false });
        let why = Some("Pencere yerinden oynadı.".to_owned());
        heard(turn, Event::End { why });
        let (told, done) = ear();
        run(Wish::Click(4), done);
        assert_eq!(told.take(), [Err(NONE.to_owned())]);
    }

    #[test]
    fn what_was_left_out_is_told() {
        for more in [false, true] {
            let (told, turn) = waits(0);
            heard(turn, Event::Shown { count: 99, more });
            let line = told.take().remove(0).unwrap();
            assert_eq!(line.contains("numara almayan"), more, "{line}");
            let (told, turn) = waits(0);
            let label = "\"Ara\" kutusu".to_owned();
            heard(turn, Event::Pointed { label, more });
            let line = told.take().remove(0).unwrap();
            assert_eq!(line.contains("tamamına bakamadım"), more, "{line}");
        }
    }

    #[test]
    fn a_test_starts_no_marks() {
        let (told, done) = ear();
        run(Wish::Numbers, done);
        assert!(told.borrow()[0].is_err());
        assert_eq!(crate::gate::held(), ["nyxfall"]);
    }
}
