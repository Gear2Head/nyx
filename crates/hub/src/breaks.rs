//! A quiet note on the island after a long time at the computer without a break; off until asked
//! for. It waits for the end of a game, a full screen, an exam, a listen and whatever else Nyx has
//! to tell. "Molayı ertele" puts it off.

use std::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use slint::{Timer, TimerMode};

use crate::{exam, focus, island, screen, system, voice, watch};

/// How often the timer looks.
const EVERY: Duration = Duration::from_secs(15);
/// So long without the mouse and the keyboard is a break.
const REST: Duration = Duration::from_secs(5 * 60);
/// What "molayı ertele" adds, and the most it adds in all until the note comes.
const LATER: Duration = Duration::from_secs(10 * 60);
const MOST_LATER: Duration = Duration::from_secs(60 * 60);
/// The intervals to choose from, in minutes, and the one before anything was chosen.
pub const CHOICES: [u16; 4] = [30, 45, 60, 90];
const USUAL: u16 = 45;

/// Whether the reminder is on, for the threads that ask what a sentence means.
static ON: AtomicBool = AtomicBool::new(false);

/// Whether `text` puts the break off. Without the reminder it means what it ever did.
pub(crate) fn asked(text: &str) -> bool {
    ON.load(Ordering::Acquire) && postpones(text)
}

fn postpones(text: &str) -> bool {
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded
        .split_whitespace()
        .filter(|word| !["hey", "nyx", "lutfen"].contains(word))
        .collect();
    matches!(
        words[..],
        ["molayi" | "molami", "ertele" | "ertelesene"] | ["molayi" | "molami", "erteler", "misin"]
    )
}

/// Does what [`asked`] knows.
pub(crate) fn heard(text: &str) -> Option<Result<String, String>> {
    if !asked(text) {
        return None;
    }
    let put_off = STATE.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        Some(state.clock.postpone(state.breaks.interval()))
    })?;
    Some(if put_off {
        Ok("Molayı 10 dakika erteledim.".into())
    } else {
        Err("Molayı bir saat erteledin; daha fazla ertelemem.".into())
    })
}

/// The choices as they are kept.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Breaks {
    pub on: bool,
    pub minutes: u16,
}

impl Default for Breaks {
    fn default() -> Self {
        Self {
            on: false,
            minutes: USUAL,
        }
    }
}

impl Breaks {
    /// Its place in [`CHOICES`]; a file with another number gets the usual one.
    pub fn choice(self) -> usize {
        let at = |minutes| CHOICES.iter().position(|m| *m == minutes);
        at(self.minutes).or_else(|| at(USUAL)).unwrap_or_default()
    }

    fn interval(self) -> Duration {
        Duration::from_secs(u64::from(CHOICES[self.choice()]) * 60)
    }
}

/// The time at the computer since the last break.
#[derive(Debug, Default, PartialEq)]
struct Clock {
    used: Duration,
    /// How much "molayı ertele" added.
    later: Duration,
    /// Since the last note, while no break came after it.
    told: Option<Duration>,
}

impl Clock {
    /// Counts `passed`, at the end of which nothing was touched for `idle`. True when the note is
    /// due and nothing keeps it `quiet`; a new interval then begins.
    fn tick(&mut self, interval: Duration, passed: Duration, idle: Duration, quiet: bool) -> bool {
        if idle >= REST {
            *self = Self::default();
            return false;
        }
        self.used += passed;
        self.told = self.told.map(|told| told + passed);
        if quiet || self.used < interval + self.later {
            return false;
        }
        *self = Self {
            told: Some(Duration::ZERO),
            ..Self::default()
        };
        true
    }

    /// Puts the note off: the one just told comes again after [`LATER`], one still to come so much
    /// later. False when it was put off often enough.
    fn postpone(&mut self, interval: Duration) -> bool {
        if self.told.take().is_some_and(|told| told < LATER) {
            self.used = interval.saturating_sub(LATER);
            self.later = Duration::ZERO;
            return true;
        }
        if self.later >= MOST_LATER {
            return false;
        }
        // One that is due and held back is put off from now.
        self.used = self.used.min(interval + self.later);
        self.later += LATER;
        true
    }
}

struct State {
    breaks: Breaks,
    clock: Clock,
    looked: Instant,
    input: Option<u32>,
    idle: Duration,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static TICK: Timer = Timer::default();
}

pub fn start(breaks: Breaks) {
    ON.store(breaks.on, Ordering::Release);
    STATE.set(Some(State {
        breaks,
        clock: Clock::default(),
        looked: Instant::now(),
        input: system::last_input(),
        idle: Duration::ZERO,
    }));
    if breaks.on {
        TICK.with(|t| t.start(TimerMode::Repeated, EVERY, tick));
    } else {
        TICK.with(Timer::stop);
    }
}

pub fn stop() {
    TICK.with(Timer::stop);
    ON.store(false, Ordering::Release);
    STATE.set(None);
}

/// A break was taken, so the time starts over.
pub(crate) fn rested() {
    STATE.with_borrow_mut(|s| {
        if let Some(s) = s {
            s.clock = Clock::default();
        }
    });
}

pub fn chosen() -> Breaks {
    STATE.with_borrow(|s| s.as_ref().map(|s| s.breaks).unwrap_or_default())
}

/// Keeps `breaks` and begins to count anew with them.
pub fn choose(breaks: Breaks) -> Result<(), String> {
    island::write(|prefs| prefs.breaks = breaks)
        .map_err(|e| format!("Mola ayarı kaydedilemedi ({e})."))?;
    start(breaks);
    Ok(())
}

fn tick() {
    let quiet = !island::enabled()
        || island::covered_now()
        // The island only knows of its own monitor.
        || lantern_game::foreground::current().is_some_and(|w| w.covers_monitor)
        || voice::game_playing()
        || exam::running()
        // It has a break of its own.
        || focus::running().is_some()
        || voice::occupied();
    let due = STATE.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        // A sleep between two looks is no time at the computer.
        let passed = state.looked.elapsed().min(EVERY * 2);
        state.looked = Instant::now();
        let input = system::last_input();
        let locked = system::locked() == Some(true);
        // What Nyx clicks and types is not the user's.
        state.idle = if input == state.input || locked || screen::acts() {
            state.idle + passed
        } else {
            // Until just now, as while the computer slept.
            Duration::from_secs(system::away(state.input, input).into())
        };
        state.input = input;
        let interval = state.breaks.interval();
        state
            .clock
            .tick(interval, passed, state.idle, quiet || locked)
            .then_some(interval)
    });
    if let Some(interval) = due {
        watch::show_silently(&note(interval));
    }
}

fn note(interval: Duration) -> String {
    format!(
        "{} dakikadır ara vermedin, kısa bir mola iyi gelir.",
        interval.as_secs() / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(3600);
    const MINUTE: Duration = Duration::from_secs(60);

    /// The minutes after which the note comes, for `minutes` of use without a pause.
    fn told(clock: &mut Clock, minutes: u32) -> Vec<u32> {
        (1..=minutes)
            .filter(|_| clock.tick(HOUR, MINUTE, Duration::ZERO, false))
            .collect()
    }

    #[test]
    fn the_note_comes_after_each_interval_of_use() {
        assert_eq!(told(&mut Clock::default(), 150), [60, 120]);
    }

    #[test]
    fn only_a_real_break_starts_the_interval_over() {
        let mut clock = Clock::default();
        assert!(told(&mut clock, 50).is_empty());
        assert!(!clock.tick(HOUR, MINUTE, REST - MINUTE, false));
        assert_eq!(told(&mut clock, 20), [9], "reading for a while is no break");
        assert!(told(&mut clock, 40).is_empty());
        assert!(!clock.tick(HOUR, MINUTE, REST, false));
        assert_eq!(told(&mut clock, 70), [60]);
    }

    #[test]
    fn the_note_waits_for_the_end_of_what_keeps_it_quiet() {
        let mut clock = Clock::default();
        for _ in 0..90 {
            assert!(!clock.tick(HOUR, MINUTE, Duration::ZERO, true));
        }
        assert_eq!(told(&mut clock, 60), [1], "and comes once");
        // A break taken in the meantime was one.
        for _ in 0..90 {
            clock.tick(HOUR, MINUTE, Duration::ZERO, true);
        }
        clock.tick(HOUR, MINUTE, REST, true);
        assert!(told(&mut clock, 59).is_empty());
    }

    #[test]
    fn a_break_is_put_off_before_and_after_its_note() {
        let mut clock = Clock::default();
        told(&mut clock, 55);
        assert!(clock.postpone(HOUR));
        assert_eq!(told(&mut clock, 15), [15]);
        // Just told, it comes again ten minutes later.
        assert!(clock.postpone(HOUR));
        assert_eq!(told(&mut clock, 30), [10]);
    }

    #[test]
    fn a_note_that_is_held_back_is_put_off_too() {
        let mut clock = Clock::default();
        for _ in 0..90 {
            assert!(!clock.tick(HOUR, MINUTE, Duration::ZERO, true));
        }
        assert!(clock.postpone(HOUR));
        assert_eq!(told(&mut clock, 30), [10]);
    }

    #[test]
    fn a_break_is_not_put_off_for_ever() {
        let mut clock = Clock::default();
        for _ in 0..6 {
            assert!(clock.postpone(HOUR));
        }
        assert!(!clock.postpone(HOUR));
        assert_eq!(told(&mut clock, 130), [120]);
    }

    #[test]
    fn only_the_whole_sentence_puts_it_off_and_only_while_it_is_on() {
        for text in [
            "molayı ertele",
            "Molayı ertele.",
            "Nyx, molamı ertele lütfen",
        ] {
            assert!(postpones(text), "{text}");
        }
        for text in [
            "molayı erteleme",
            "10 dakika ertele",
            "molayı yarına ertele",
            "mola ver",
        ] {
            assert!(!postpones(text), "{text}");
        }
        assert!(!asked("molayı ertele"), "off until asked for");
        assert_eq!(heard("molayı ertele"), None);
    }

    #[test]
    fn a_broken_choice_is_the_usual_one() {
        assert_eq!(Breaks::default().interval(), 45 * MINUTE);
        let odd = Breaks {
            on: true,
            minutes: 1,
        };
        assert_eq!(odd.interval(), 45 * MINUTE);
        assert_eq!(
            Breaks {
                on: true,
                minutes: 90
            }
            .choice(),
            3
        );
    }
}
