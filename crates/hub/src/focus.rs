//! "Odak sayacını başlat": 25 minutes of work, then a 5 minute break, both counted down on the
//! closed island. One round and no more, so nothing goes on while nobody is there. It is kept
//! nowhere and ends with Nyx.

use std::{
    cell::{Cell, RefCell},
    time::{Duration, Instant},
};

use slint::{Timer, TimerMode};

use crate::{breaks, island, timer, voice, watch};

const WORK: Duration = Duration::from_secs(25 * 60);
const REST: Duration = Duration::from_secs(5 * 60);
/// A turn that comes later than this was slept through.
const LATE: Duration = Duration::from_secs(60);
/// How often a turn that Nyx is too busy to tell is tried again.
const AGAIN: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Wish {
    Start,
    Stop,
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Work,
    Rest,
}

/// What comes after `part` that ended `late` ago, and its line.
fn after(part: Part, late: Duration) -> (Option<Part>, &'static str) {
    match part {
        Part::Work if late < LATE => (
            Some(Part::Rest),
            "25 dakikalık odak bitti. 5 dakika ara ver.",
        ),
        Part::Work => (None, "Odak süresi bilgisayar uyurken bitti."),
        Part::Rest => (None, "Ara bitti. Yeni tur için «odak sayacını başlat» de."),
    }
}

thread_local! {
    static RUN: Cell<Option<(Part, Instant)>> = const { Cell::new(None) };
    static TURN: Timer = Timer::default();
    /// The line that is still to be told.
    static LINE: RefCell<&'static str> = const { RefCell::new("") };
    static TELL: Timer = Timer::default();
}

fn wish(text: &str) -> Option<Wish> {
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded
        .split_whitespace()
        .filter(|word| !["hey", "nyx", "lutfen"].contains(word))
        .collect();
    let named = matches!(words.get(1), Some(word) if word.starts_with("sayac"));
    let words = match words[..] {
        [
            "odak" | "pomodoro",
            "sayaci" | "sayacini" | "sayacinda" | "sayacinin",
            ref rest @ ..,
        ] => rest,
        ["odagi" | "odak" | "pomodoro" | "pomodoroyu", ref rest @ ..] => rest,
        _ => return None,
    };
    match words {
        ["baslat"] => Some(Wish::Start),
        ["durdur" | "bitir"] | ["iptal", "et"] => Some(Wish::Stop),
        // Without "sayacı" these are for a program of that name.
        ["kur" | "ac"] if named => Some(Wish::Start),
        ["kapat"] if named => Some(Wish::Stop),
        ["ne", "kadar", "kaldi"] | ["kac", "dakika", "kaldi"] => Some(Wish::Left),
        _ => None,
    }
}

/// Whether `text` is about the focus timer and nothing else.
pub(crate) fn asked(text: &str) -> bool {
    wish(text).is_some()
}

/// Does what [`asked`] knows.
pub(crate) fn heard(text: &str) -> Option<Result<String, String>> {
    let none = || Err("Çalışan bir odak sayacı yok.".to_owned());
    Some(match (wish(text)?, running()) {
        (Wish::Start, Some((_, left))) => Err(format!(
            "Odak sayacı zaten çalışıyor, {} kaldı.",
            timer::spoken(left)
        )),
        (Wish::Start, None) => {
            // The end of the last round may still wait to be told.
            stop();
            begin(Part::Work);
            Ok("25 dakikalık odak başladı.".to_owned())
        }
        (Wish::Stop, Some(_)) => {
            stop();
            Ok("Odak sayacını durdurdum.".to_owned())
        }
        (Wish::Left, Some((name, left))) => Ok(format!("{name}: {} kaldı.", timer::spoken(left))),
        (Wish::Stop, None) => {
            stop();
            none()
        }
        (Wish::Left, None) => none(),
    })
}

/// What runs and the time left of it, in whole seconds.
pub(crate) fn running() -> Option<(&'static str, Duration)> {
    let (part, ends) = RUN.get()?;
    let name = match part {
        Part::Work => "Odak",
        Part::Rest => "Ara",
    };
    let left = ends.saturating_duration_since(Instant::now());
    Some((name, Duration::from_secs(left.as_secs_f32().ceil() as u64)))
}

fn begin(part: Part) {
    let time = if part == Part::Work { WORK } else { REST };
    RUN.set(Some((part, Instant::now() + time)));
    TURN.with(|t| t.start(TimerMode::SingleShot, time, turn));
}

pub(crate) fn stop() {
    TURN.with(Timer::stop);
    TELL.with(Timer::stop);
    RUN.set(None);
}

fn turn() {
    let Some((part, ends)) = RUN.take() else {
        return;
    };
    let (next, line) = after(part, ends.elapsed());
    if part == Part::Rest {
        breaks::rested();
    }
    if let Some(next) = next {
        begin(next);
    }
    // A line still waiting is out of date, and its next try would tell this one twice.
    TELL.with(Timer::stop);
    LINE.set(line);
    tell();
}

/// Tells the turn once Nyx is free: the user asked to be told, so it waits only for a sentence or
/// a full screen.
fn tell() {
    // The island only knows of its own monitor.
    let films = lantern_game::foreground::current().is_some_and(|w| w.covers_monitor);
    if voice::occupied() || voice::game_playing() || island::covered_now() || films {
        return TELL.with(|t| t.start(TimerMode::SingleShot, AGAIN, tell));
    }
    watch::show_silently(LINE.with_borrow(|line| *line));
    island::rang();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_sentence_about_the_focus_timer_is_taken() {
        for (text, wanted) in [
            ("Odak sayacını başlat.", Some(Wish::Start)),
            ("hey nyx odak başlat lütfen", Some(Wish::Start)),
            ("pomodoro başlat", Some(Wish::Start)),
            ("odağı bitir", Some(Wish::Stop)),
            ("odak sayacını iptal et", Some(Wish::Stop)),
            ("odak sayacında ne kadar kaldı?", Some(Wish::Left)),
            ("odak", None),
            ("odak sayacını başlatma", None),
            ("odak müziği aç", None),
            ("pomodoro aç", None),
            ("odak sayacını kapat", Some(Wish::Stop)),
            ("odak sayacını başlat ve ışığı kapat", None),
        ] {
            assert_eq!(wish(text), wanted, "{text}");
        }
    }

    #[test]
    fn work_is_followed_by_one_break_and_then_nothing() {
        assert_eq!(after(Part::Work, Duration::ZERO).0, Some(Part::Rest));
        assert_eq!(after(Part::Rest, Duration::ZERO).0, None);
        assert_eq!(after(Part::Work, 2 * LATE).0, None, "slept through");
    }

    #[test]
    fn it_starts_once_tells_what_is_left_and_stops() {
        assert!(heard("odak ne kadar kaldı").unwrap().is_err());
        assert!(heard("odak başlat").unwrap().is_ok());
        assert_eq!(running().unwrap(), ("Odak", WORK));
        assert!(heard("odak başlat").unwrap().is_err(), "it runs already");
        assert!(heard("odak ne kadar kaldı").unwrap().is_ok());
        assert!(heard("odağı durdur").unwrap().is_ok());
        assert_eq!(running(), None);
        assert_eq!(heard("ışığı aç"), None);
    }
}
