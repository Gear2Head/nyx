//! Commands said with a delay, such as "ışıkları 20 saniye sonra kapat": the delay is split off
//! before the table matches the rest, and the command then runs once on a main-thread timer.
//! shortcut: waiting commands live in memory only and are lost when Nyx quits; store them if
//! users ask for timers that outlive a restart.

use std::{cell::RefCell, time::Duration};

use crate::command::Action;

/// The most commands that wait at once.
pub const MAX_WAITING: usize = 8;
/// The longest delay, in seconds: a day.
const MAX_DELAY: u64 = 24 * 60 * 60;

thread_local! {
    /// The waiting commands' timers; dropping one cancels it.
    static TIMERS: RefCell<Vec<slint::Timer>> = const { RefCell::new(Vec::new()) };
}

/// The delay "N saniye/dakika/saat sonra" names in `text`, in seconds, and the sentence without
/// it; `None` when there is no such delay or nothing else is said. The seconds are not checked
/// here; see [`delayed`].
pub fn split(text: &str) -> Option<(u64, String)> {
    let words: Vec<&str> = text.split_whitespace().take(64).collect();
    let folded: Vec<String> = words.iter().map(|w| nyx_intent::fold(w)).collect();
    let after = folded.iter().position(|w| w == "sonra")?;
    let (mut seconds, mut start) = before_unit(&folded, after.checked_sub(1)?)?;
    // "1 saat 30 dakika sonra": every unit with its own amount before it adds up.
    loop {
        // "10 dakika ve 30 saniye"
        let unit = start.checked_sub(if start > 1 && folded[start - 1] == "ve" {
            2
        } else {
            1
        });
        let Some((more, from)) = unit.and_then(|at| before_unit(&folded, at)) else {
            break;
        };
        seconds = seconds.saturating_add(more);
        start = from;
    }
    let rest = words[..start]
        .iter()
        .chain(&words[after + 1..])
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    rest.chars()
        .any(char::is_alphanumeric)
        .then_some((seconds, rest))
}

/// The most number words one amount takes: "iki yüz elli beş".
const MAX_PARTS: usize = 6;

/// The seconds said by the unit at `at` and the amount before it, and where that amount starts;
/// `None` when `at` is no unit or no whole amount comes before it.
fn before_unit(folded: &[String], at: usize) -> Option<(u64, usize)> {
    let unit: u64 = match folded.get(at)?.as_str() {
        "saniye" | "sn" => 1,
        "dakika" | "dk" => 60,
        "saat" => 3600,
        _ => return None,
    };
    let mut start = at;
    // "bir buçuk saat": half a unit more
    let half = start > 0 && folded[start - 1] == "bucuk";
    if half {
        start -= 1;
    }
    let mut parts = Vec::new();
    while start > 0
        && parts.len() < MAX_PARTS
        && let Some(part) = number(&folded[start - 1])
    {
        parts.insert(0, part);
        start -= 1;
    }
    let seconds = match parts.as_slice() {
        // "yarım saat"
        [Part::Half] if !half => unit / 2,
        _ => amount(&parts)?
            .saturating_mul(unit)
            .saturating_add(if half { unit / 2 } else { 0 }),
    };
    Some((seconds, start))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Digits(u64),
    Half,
    Hundred,
    Word(u64),
}

fn number(word: &str) -> Option<Part> {
    if !word.is_empty() && word.len() <= 6 && word.bytes().all(|b| b.is_ascii_digit()) {
        return word.parse().ok().map(Part::Digits);
    }
    const WORDS: &[(&str, u64)] = &[
        ("bir", 1),
        ("iki", 2),
        ("uc", 3),
        ("dort", 4),
        ("bes", 5),
        ("alti", 6),
        ("yedi", 7),
        ("sekiz", 8),
        ("dokuz", 9),
        ("on", 10),
        ("yirmi", 20),
        ("otuz", 30),
        ("kirk", 40),
        ("elli", 50),
        ("altmis", 60),
        ("yetmis", 70),
        ("seksen", 80),
        ("doksan", 90),
    ];
    match word {
        "yarim" => Some(Part::Half),
        "yuz" => Some(Part::Hundred),
        _ => WORDS
            .iter()
            .find(|(w, _)| *w == word)
            .map(|(_, n)| Part::Word(*n)),
    }
}

/// The whole number the parts say: digits alone or number words; `None` for a half, which
/// [`split`] reads itself, or for digits mixed with words.
fn amount(parts: &[Part]) -> Option<u64> {
    match parts {
        [] => None,
        [Part::Digits(n)] => Some(*n),
        _ if parts
            .iter()
            .any(|p| matches!(p, Part::Digits(_) | Part::Half)) =>
        {
            None
        }
        _ => {
            let (mut total, mut current) = (0, 0);
            for part in parts {
                match part {
                    Part::Hundred => {
                        total += current.max(1) * 100;
                        current = 0;
                    }
                    Part::Word(n) => current += n,
                    Part::Digits(_) | Part::Half => {}
                }
            }
            Some(total + current)
        }
    }
}

/// `action`, to run after `seconds` when a delay was said; refused when it cannot wait or the
/// delay is out of bounds.
pub fn delayed(seconds: Option<u64>, action: Action) -> Result<Action, &'static str> {
    let Some(seconds) = seconds else {
        return Ok(action);
    };
    if matches!(
        action,
        Action::Stop | Action::Time | Action::Later(..) | Action::CancelTimers
    ) {
        return Err("Bunu sonraya kuramam.");
    }
    if !(1..=MAX_DELAY).contains(&seconds) {
        return Err("Süre 1 saniye ile 24 saat arasında olmalı.");
    }
    Ok(Action::Later(
        Duration::from_secs(seconds),
        Box::new(action),
    ))
}

/// Runs `action` once after `after` on the main thread and answers when; `reply` is its answer
/// then. Main thread only.
pub fn start(after: Duration, action: Action, reply: String) -> Result<String, String> {
    TIMERS.with_borrow_mut(|timers| {
        timers.retain(slint::Timer::running);
        if timers.len() >= MAX_WAITING {
            return Err(format!(
                "En fazla {MAX_WAITING} zamanlayıcı kurabilirim; birini iptal et."
            ));
        }
        let timer = slint::Timer::default();
        let mut job = Some((action, reply));
        timer.start(slint::TimerMode::SingleShot, after, move || {
            if let Some((action, reply)) = job.take() {
                crate::voice::act_timed(action, reply);
            }
        });
        timers.push(timer);
        Ok(format!("Tamam, {} sonra yapacağım.", spoken(after)))
    })
}

/// How many commands wait. Main thread only.
pub fn waiting() -> usize {
    TIMERS.with_borrow(|timers| timers.iter().filter(|t| t.running()).count())
}

/// Cancels every waiting command and answers how many there were. Main thread only.
pub fn cancel() -> usize {
    TIMERS.with_borrow_mut(|timers| {
        let waiting = timers.iter().filter(|t| t.running()).count();
        timers.clear();
        waiting
    })
}

/// "1 saat 30 dakika", "20 saniye".
fn spoken(after: Duration) -> String {
    let s = after.as_secs();
    let parts = [
        (s / 3600, "saat"),
        (s / 60 % 60, "dakika"),
        (s % 60, "saniye"),
    ];
    parts
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, unit)| format!("{n} {unit}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_are_split_off_wherever_they_are_said() {
        for (said, seconds, rest) in [
            ("ışıkları 20 saniye sonra kapat", 20, "ışıkları kapat"),
            ("10 dakika sonra müziği durdur", 600, "müziği durdur"),
            ("müziği durdur 10 dakika sonra", 600, "müziği durdur"),
            ("Işıkları yirmi saniye sonra kapat.", 20, "Işıkları kapat."),
            ("beş dakika sonra sesi kıs", 300, "sesi kıs"),
            ("bir dakika sonra ışıkları aç", 60, "ışıkları aç"),
            ("otuz beş saniye sonra ışıkları aç", 35, "ışıkları aç"),
            ("yüz yirmi saniye sonra ışıkları aç", 120, "ışıkları aç"),
            ("iki yüz saniye sonra ışıkları aç", 200, "ışıkları aç"),
            ("yarım saat sonra ışıkları kapat", 1800, "ışıkları kapat"),
            (
                "bir buçuk saat sonra ışıkları kapat",
                5400,
                "ışıkları kapat",
            ),
            (
                "2 saat sonra bilgisayarın sesini kıs",
                7200,
                "bilgisayarın sesini kıs",
            ),
            ("90 dk sonra ışıkları kapat", 5400, "ışıkları kapat"),
            (
                "2 saat 15 dakika sonra bilgisayarın sesini kıs",
                8100,
                "bilgisayarın sesini kıs",
            ),
            (
                "1 saat 30 dakika sonra ışıkları kapat",
                5400,
                "ışıkları kapat",
            ),
            ("bir dakika on saniye sonra sesi kıs", 70, "sesi kıs"),
            (
                "iki yüz elli beş saniye sonra ışıkları aç",
                255,
                "ışıkları aç",
            ),
        ] {
            assert_eq!(split(said), Some((seconds, rest.to_owned())), "{said:?}");
        }
    }

    #[test]
    fn sentences_without_a_whole_delay_are_left_alone() {
        for said in [
            "ışıkları kapat",
            "sonraki şarkıya geç",
            "sonra ışıkları kapat",
            "biraz sonra ışıkları kapat",
            "birkaç dakika sonra ışıkları kapat",
            "dakika sonra ışıkları kapat",
            "20 saniye sonra",
            "10 dakika önce ışıkları kapattım",
            "on dakika şarkısını çal",
            "20 yarım saniye sonra kapat",
        ] {
            assert_eq!(split(said), None, "{said:?}");
        }
    }

    #[test]
    fn only_bounded_delays_of_commands_that_can_wait_are_kept() {
        let off = Action::Power(false);
        assert_eq!(delayed(None, off.clone()), Ok(off.clone()));
        assert_eq!(
            delayed(Some(20), off.clone()),
            Ok(Action::Later(
                Duration::from_secs(20),
                Box::new(off.clone())
            ))
        );
        assert!(delayed(Some(0), off.clone()).is_err());
        assert!(delayed(Some(MAX_DELAY + 1), off.clone()).is_err());
        assert!(delayed(Some(MAX_DELAY), off.clone()).is_ok());
        let huge = split("999999 saat sonra ışıkları kapat").unwrap().0;
        assert!(delayed(Some(huge), off.clone()).is_err());
        for action in [Action::Stop, Action::Time, Action::CancelTimers] {
            assert!(delayed(Some(5), action).is_err());
        }
        let later = delayed(Some(5), off).unwrap();
        assert!(delayed(Some(5), later).is_err());
    }

    #[test]
    fn waiting_commands_are_bounded_and_cancelled() {
        assert_eq!(cancel(), 0);
        for _ in 0..MAX_WAITING {
            assert!(start(Duration::from_secs(60), Action::Power(false), "x".into()).is_ok());
        }
        assert!(start(Duration::from_secs(60), Action::Power(false), "x".into()).is_err());
        assert_eq!(cancel(), MAX_WAITING);
        assert!(start(Duration::from_secs(60), Action::Power(false), "x".into()).is_ok());
        assert_eq!(cancel(), 1);
    }

    #[test]
    fn delays_are_said_in_units() {
        assert_eq!(spoken(Duration::from_secs(20)), "20 saniye");
        assert_eq!(spoken(Duration::from_secs(5400)), "1 saat 30 dakika");
        assert_eq!(spoken(Duration::from_secs(61)), "1 dakika 1 saniye");
    }
}
