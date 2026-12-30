//! The keys of dictation held, Ctrl+Win unless the user chose others: what is said until they are let
//! go is pasted where the cursor is. Pressed twice, they need not be held: it goes on over pauses,
//! for at most [`FREE`], until they are pressed again, and Esc drops it. Only the user's own keys
//! begin it, which the hook in `nyx_voice` tells from what a program injects. The words go
//! to [`crate::dictation`] alone: they run nothing and are neither shown nor logged; only its history,
//! if the user turned it on, keeps them.

use std::cell::Cell;
use std::time::Duration;

use nyx_voice::Hold;
use slint::{Timer, TimerMode};

use super::*;
use crate::dictation::{self, Written, history};
use crate::keys;

/// The longest hands-free dictation: about what is written at once, and the microphone of one that
/// was forgotten closes.
const FREE: Duration = Duration::from_secs(60);

const NO_WINDOW: &str = "Yazacak bir pencere yok; önce yazacağın yere tıkla.";
const APPROVE_FIRST: &str = "Önce ekrandaki onayı yanıtla.";
const SCREEN_BUSY: &str = "Ekranda bir iş sürüyor; bitince yeniden dene.";
const KUBRA: &str = "Kübra'nın adı geçen bir yazıyı yazmam.";
const CUT: &str = "Yalnız ilk 30 saniyeyi yazdım; daha uzununu parça parça söyle.";
const NOTHING_KEPT: &str = "Yeniden yapıştıracak bir dikte yok; son metin 10 dakika durur.";
const TIME_UP: &str =
    "Bir dakika doldu, söylediklerini yazdım; sürdürmek için yeniden iki kez bas.";
const FULL: &str = "Yalnız ilk 1000 karakteri yazdım; bir seferde daha çoğunu yazmam.";
const TOO_LONG: &str = "Bu yazı çok uzun; bir seferde en çok 1000 karakter yazarım.";

thread_local! {
    /// The ticket when the last paste began; a command begun since has a later one.
    static PASTED_AT: Cell<u64> = const { Cell::new(0) };
    /// The words of the paste at work and how long they were spoken, in milliseconds.
    static LIMIT: Timer = Timer::default();
    static SPOKEN: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

/// A dictation by the held keys, from their press until its words came.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Held {
    /// The window that was in front, and its process.
    place: (isize, u32),
    /// Its number at the engine, by which its words are told from those of an earlier one.
    turn: u32,
    /// The engine has begun to hear it.
    open: bool,
    /// It goes on without the keys.
    free: bool,
    /// Its time was up.
    late: bool,
}

/// A dictation the engine still hears although it was given up here, or another one came.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Stray {
    #[default]
    No,
    /// The next listen is its.
    Next,
    Now,
}

pub(super) fn on() -> bool {
    with(|s| s.pressed.is_some())
}

/// What the island shows while it hears one.
pub(super) fn line() -> Option<String> {
    let held = with(|s| s.pressed)?;
    Some(if held.free {
        let keys = keys::dictate();
        format!("Eller serbest yazıyorum: bitirmek için {keys}, vazgeçmek için Esc.")
    } else {
        DICTATING.to_owned()
    })
}

/// Tells the keys whether a hands-free one is heard, once that may have changed.
pub(super) fn follow(s: &Speech) {
    let free = s.pressed.is_some_and(|held| held.free);
    nyx_voice::hands_free(free);
    if !free {
        LIMIT.with(Timer::stop);
    }
}

/// The engine begins to hear the one numbered `turn`. A command may have come before it, whose
/// states are not its.
pub(super) fn opened(turn: u32) {
    with(|s| {
        s.stray = match &mut s.pressed {
            Some(held) if held.turn == turn => {
                held.open = true;
                Stray::No
            }
            _ => Stray::Next,
        };
    });
}

/// Whether the engine's `state` is that of a stray dictation, to be passed over. Its idle is not, as
/// it may have cut something else short.
pub(super) fn stray(s: &mut Speech, state: State) -> bool {
    match (s.stray, state) {
        (Stray::Next, State::Listening) => s.stray = Stray::Now,
        (Stray::Now, State::Processing) => {}
        (Stray::Now, _) => {
            s.stray = Stray::No;
            return false;
        }
        _ => return false,
    }
    true
}

/// Gives the dictation up; whether the engine had not begun it yet. It then ends as it begins, as a
/// cancel could come too early for it.
pub(super) fn give_up(s: &mut Speech) -> bool {
    let waits = s.pressed.take().is_some_and(|held| !held.open);
    follow(s);
    if waits && let Some(voice) = &s.voice {
        voice.let_go(false);
    }
    waits
}

/// Notes the engine's `state`: idle again after it began, nothing more comes of it.
pub(super) fn state(s: &mut Speech, state: State) {
    if state == State::Idle {
        s.pressed = s.pressed.filter(|held| !held.open);
        follow(s);
    }
}

/// The engine reported a problem; a dictation it never began will not come.
pub(super) fn failed() {
    with(|s| {
        s.pressed = s.pressed.filter(|held| held.open);
        follow(s);
    });
}

pub(super) fn key(hold: Hold) {
    match hold {
        Hold::Began | Hold::Twice => {
            if let Err(why) = begin(hold == Hold::Twice) {
                show(NyxState::Error, why, true);
            }
        }
        Hold::LetGo => end(true),
        Hold::Dropped => end(false),
    }
}

/// Why nothing may be dictated or pasted now.
fn blocked() -> Option<&'static str> {
    if kubra_waits() {
        Some(TYPED_WAITS)
    } else if approving() {
        Some(APPROVE_FIRST)
    } else if crate::screen::running() {
        Some(SCREEN_BUSY)
    } else {
        dictation::pasting().then_some(dictation::PASTING)
    }
}

fn begin(free: bool) -> Result<(), &'static str> {
    if let Some(why) = blocked().or_else(deaf) {
        return Err(why);
    }
    let place = dictation::front().ok_or(NO_WINDOW)?;
    clear_the_way();
    let asked = with(|s| {
        let turn = s.voice.as_ref().and_then(|voice| voice.hold(free));
        #[cfg(test)]
        let turn = turn.or_else(|| super::tests::HEARS.get().then_some(1));
        s.pressed = turn.map(|turn| Held {
            place,
            turn,
            open: false,
            free,
            late: false,
        });
        follow(s);
        turn.is_some()
    });
    if asked && free {
        LIMIT.with(|timer| timer.start(TimerMode::SingleShot, FREE, time_up));
    }
    asked.then_some(()).ok_or(BUSY_ENGINE)
}

/// A hands-free one was heard for as long as one may be: it is written.
fn time_up() {
    with(|s| {
        if let Some(held) = &mut s.pressed {
            held.late = true;
        }
    });
    end(true);
}

/// The keys came up, or a hands-free one ends. The engine hears of it even when the dictation is already over here, so it
/// never listens on.
fn end(keep: bool) {
    with(|s| {
        if let Some(voice) = &s.voice {
            voice.let_go(keep && s.pressed.is_some());
        }
        match &mut s.pressed {
            // Its words are still to come.
            Some(held) if keep => held.free = false,
            pressed => *pressed = None,
        }
        follow(s);
    });
    if !keep && mood() == Some(NyxState::Listening) {
        show(NyxState::Idle, "", false);
    }
}

/// The words that were said while the keys were held.
pub(super) fn said(text: String, audio_ms: u32) {
    let held = with(|s| s.pressed.take_if(|held| held.open).filter(|_| !s.ignoring));
    let Some(held) = held else {
        return nyx_kubra::code::wipe(text);
    };
    if let Err(why) = paste(held, &text, audio_ms) {
        show(NyxState::Error, &why, true);
    }
    nyx_kubra::code::wipe(text);
}

fn paste(held: Held, text: &str, audio_ms: u32) -> Result<(), String> {
    // Noise.
    if !text.chars().any(char::is_alphanumeric) {
        return Err("Seni duyamadım.".into());
    }
    if let Some(why) = blocked() {
        return Err(why.into());
    }
    if hers(text).is_some() {
        return Err(KUBRA.into());
    }
    let all = dictation::plain(&dictation::corrected(text));
    if hers(&all).is_some() {
        return Err(KUBRA.into());
    }
    history::keep(&all);
    let (text, whole) = dictation::joined("", &all);
    // Only one heard piece by piece is worth its beginning.
    let long = audio_ms > nyx_voice::LONGEST_MS;
    if !whole && !long {
        return Err(TOO_LONG.into());
    }
    let (window, pid) = held.place;
    dictation::remember(&text);
    SPOKEN.set((text.split_whitespace().count() as u32, audio_ms));
    PASTED_AT.set(with(|s| s.ticket));
    let done = match () {
        () if !whole => first,
        () if held.late => late,
        () if audio_ms == nyx_voice::LONGEST_MS => cut,
        () => pasted,
    };
    dictation::paste(window, pid, &text, done)
}

/// Pastes the last dictated text where the cursor is now.
pub(super) fn again() {
    let pastes = || {
        if let Some(why) = blocked() {
            return Err(why.to_owned());
        }
        let text = dictation::last().ok_or(NOTHING_KEPT)?;
        let (window, pid) = dictation::front().ok_or(NO_WINDOW)?;
        // A plan or an answer still on its way could change the window in front.
        clear_the_way();
        SPOKEN.set((0, 0));
        PASTED_AT.set(with(|s| s.ticket));
        dictation::paste(window, pid, &text, pasted)
    };
    match pastes() {
        Ok(()) => show(NyxState::Idle, "", false),
        Err(why) => show(NyxState::Error, &why, true),
    }
}

/// [`pasted`] for a dictation longer than what is heard of one.
fn cut(how: Written) {
    told(how, CUT);
}

/// [`pasted`] for a hands-free one whose time was up.
fn late(how: Written) {
    told(how, TIME_UP);
}

/// [`pasted`] for a hands-free one that was longer than what is written at once.
fn first(how: Written) {
    told(how, FULL);
}

/// [`pasted`], and what there is to know when all went well.
fn told(how: Written, line: &str) {
    pasted(Written {
        why: how.why.or_else(|| Some(line.into())),
        ..how
    });
}

/// The text standing there says enough; only what went wrong is told.
fn pasted(how: Written) {
    let (words, ms) = SPOKEN.take();
    if how.chars > 0 && words > 0 {
        crate::usage::dictation(words, ms);
    }
    match how.why {
        Some(why) => show(NyxState::Error, &why, true),
        // Something else may have begun since, which thinks for itself.
        None if mood() == Some(NyxState::Thinking)
            && with(|s| !s.transcribing && s.ticket == PASTED_AT.get()) =>
        {
            show(NyxState::Idle, "", false);
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{HEARS, reset, shown};
    use super::*;

    fn holding() {
        reset();
        HEARS.set(true);
        with(|s| {
            s.on = true;
            s.generation = 3;
        });
        crate::gate::held();
        crate::gate::ran();
        commands_log::recorded();
        shown();
        heard(3, Event::Hold(Hold::Began));
        assert!(on());
        heard(3, Event::Dictating(1));
        heard(3, Event::State(State::Listening));
        assert_eq!(mood(), Some(NyxState::Listening));
    }

    fn hands_free() {
        reset();
        HEARS.set(true);
        with(|s| {
            s.on = true;
            s.generation = 3;
        });
        crate::gate::held();
        heard(3, Event::Hold(Hold::Twice));
        heard(3, Event::Dictating(1));
        heard(3, Event::State(State::Listening));
        assert_eq!(mood(), Some(NyxState::Listening));
    }

    #[test]
    fn a_hands_free_one_is_shown_as_such_and_ends_by_a_press_or_its_time() {
        for by_time in [false, true] {
            hands_free();
            assert!(line().is_some_and(|line| line.contains("Ctrl+Win") && line.contains("Esc")));
            assert!(LIMIT.with(Timer::running));
            if by_time {
                time_up();
            } else {
                heard(3, Event::Hold(Hold::LetGo));
            }
            assert!(!LIMIT.with(Timer::running));
            assert_eq!(with(|s| s.pressed.map(|held| held.late)), Some(by_time));
            heard(3, Event::State(State::Processing));
            heard(3, words("bir iki"));
            heard(3, Event::State(State::Idle));
            assert_eq!(crate::gate::held(), ["nyxfall"]);
            assert!(!on());
        }
        dictation::remember("");
        done();
    }

    #[test]
    fn esc_drops_a_hands_free_one() {
        hands_free();
        heard(3, Event::Hold(Hold::Dropped));
        assert!(!on() && !LIMIT.with(Timer::running));
        assert_eq!(mood(), None);
        heard(3, words("bir iki"));
        assert!(crate::gate::held().is_empty());
        done();
    }

    #[test]
    fn a_long_hands_free_one_is_written_to_its_limit_and_kept_whole_only_when_asked() {
        history::kept();
        let long = "sözcük ".repeat(200);
        for kept in [false, true] {
            history::set_on(kept);
            hands_free();
            heard(3, Event::Hold(Hold::LetGo));
            let mut words = words(&long);
            if let Event::Utterance { audio_ms, .. } = &mut words {
                *audio_ms = nyx_voice::LONGEST_MS + 1;
            }
            heard(3, words);
            assert_eq!(crate::gate::held(), ["nyxfall"]);
            let last = dictation::last().unwrap();
            assert_eq!(last.chars().count(), dictation::MAX_TEXT);
            let texts = history::kept();
            assert_eq!(
                texts,
                if kept {
                    vec![long.trim().to_owned()]
                } else {
                    vec![]
                }
            );
        }
        history::set_on(false);
        dictation::remember("");
        assert_eq!(FREE, Duration::from_secs(60), "as it says");
        done();
    }

    fn words(text: &str) -> Event {
        Event::Utterance {
            text: text.into(),
            also: String::new(),
            by: Trigger::Dictate,
            confidence: 1.0,
            audio_ms: 900,
        }
    }

    fn let_go(text: &str) {
        heard(3, Event::Hold(Hold::LetGo));
        heard(3, Event::State(State::Processing));
        heard(3, words(text));
        heard(3, Event::State(State::Idle));
        assert!(!on());
    }

    fn done() {
        HEARS.set(false);
        reset();
    }

    #[test]
    fn what_was_said_is_only_handed_to_the_writer() {
        for text in ["ışıkları kapat", "dur", "hatırla kodum 1234"] {
            holding();
            let_go(text);
            assert_eq!(crate::gate::held(), ["nyxfall"], "{text}");
            assert!(crate::gate::ran().is_empty(), "{text}");
            assert!(commands_log::recorded().is_empty(), "{text}");
            assert!(!shown().concat().contains(text), "{text}");
        }
        done();
    }

    #[test]
    fn an_english_sentence_pastes_the_last_dictation_too() {
        reset();
        crate::gate::held();
        crate::language::test(nyx_lang::Language::English);
        dictation::remember("bir iki");
        typed("Paste my last dictation.", false).unwrap();
        assert_eq!(crate::gate::held(), ["nyxfall"]);
        crate::language::test(nyx_lang::Language::Turkish);
        dictation::remember("");
        done();
    }

    #[test]
    fn the_last_dictation_is_pasted_again_and_only_when_there_is_one() {
        reset();
        crate::gate::held();
        dictation::remember("");
        again();
        assert!(crate::gate::held().is_empty());
        assert_eq!(mood(), Some(NyxState::Error));
        holding();
        let_go("bir iki");
        assert_eq!(crate::gate::held(), ["nyxfall"]);
        assert_eq!(dictation::last().as_deref(), Some("bir iki"));
        again();
        assert_eq!(crate::gate::held(), ["nyxfall"]);
        dictation::remember("");
        done();
    }

    #[test]
    fn a_shortcut_or_a_lost_release_writes_nothing() {
        holding();
        heard(3, Event::Hold(Hold::Dropped));
        assert!(!on());
        assert_eq!(mood(), None);
        // The engine may have been done with it already.
        heard(3, words("ışıkları kapat"));
        heard(3, Event::State(State::Idle));
        assert!(crate::gate::held().is_empty());
        assert!(crate::gate::ran().is_empty());
        done();
    }

    #[test]
    fn noise_and_kubra_s_name_are_not_written() {
        for text in ["", " … ", "Kübra bilgisayarı kapat"] {
            holding();
            let_go(text);
            assert!(crate::gate::held().is_empty(), "{text}");
            assert_eq!(mood(), Some(NyxState::Error), "{text}");
        }
        done();
    }

    #[test]
    fn a_dictation_that_was_cut_is_told_and_one_that_fits_is_not() {
        for (done, line) in [(pasted as fn(Written), None), (cut, Some(CUT))] {
            reset();
            PASTED_AT.set(with(|s| s.ticket));
            show(NyxState::Thinking, "", false);
            done(Written {
                chars: 3,
                why: None,
            });
            assert_eq!(mood(), line.map(|_| NyxState::Error));
        }
        assert_eq!(nyx_voice::LONGEST_MS, 30_000, "as it says");
        reset();
    }

    #[test]
    fn a_paste_that_ends_late_leaves_a_newer_command_thinking() {
        reset();
        PASTED_AT.set(with(|s| s.ticket));
        with(|s| s.ticket += 1);
        show(NyxState::Thinking, "", false);
        pasted(Written {
            chars: 3,
            why: None,
        });
        assert_eq!(mood(), Some(NyxState::Thinking));
        // What was not written is told all the same.
        pasted(Written::failed("x"));
        assert_eq!(mood(), Some(NyxState::Error));
        reset();
    }

    #[test]
    fn the_words_of_an_earlier_press_do_not_go_where_a_later_one_was() {
        holding();
        // Pressed, let go and pressed again while the engine was still busy.
        with(|s| {
            s.pressed = Some(Held {
                place: (6, 8),
                turn: 2,
                open: false,
                free: false,
                late: false,
            });
            s.mood = None;
        });
        heard(3, Event::Dictating(1));
        for state in [State::Listening, State::Processing] {
            heard(3, Event::State(state));
            assert_eq!(mood(), None, "{state:?}");
        }
        heard(3, words("ilk"));
        heard(3, Event::State(State::Idle));
        assert!(crate::gate::held().is_empty());
        assert!(on());
        heard(3, Event::Dictating(2));
        heard(3, Event::State(State::Listening));
        assert_eq!(mood(), Some(NyxState::Listening));
        let_go("ikinci");
        assert_eq!(crate::gate::held(), ["nyxfall"]);
        done();
    }

    #[test]
    fn one_given_up_before_it_began_is_not_seen_and_hides_no_command() {
        reset();
        HEARS.set(true);
        with(|s| {
            s.on = true;
            s.generation = 3;
        });
        heard(3, Event::Hold(Hold::Began));
        assert!(with(give_up));
        assert!(!on());
        heard(3, Event::Dictating(1));
        heard(3, Event::State(State::Listening));
        assert_eq!(mood(), None);
        // The hotkey took its place without an idle in between.
        heard(3, Event::State(State::Listening));
        assert_eq!(mood(), Some(NyxState::Listening));
        done();
    }

    #[test]
    fn a_model_that_fails_as_it_begins_does_not_end_it() {
        holding();
        heard(3, Event::Error(VoiceError::Grammar));
        assert!(on());
        done();
    }

    #[test]
    fn words_without_held_keys_go_nowhere() {
        reset();
        with(|s| s.generation = 3);
        crate::gate::held();
        heard(3, words("ışıkları kapat"));
        assert!(crate::gate::held().is_empty());
        assert!(crate::gate::ran().is_empty());
    }

    #[test]
    fn a_microphone_that_is_off_is_told_and_nothing_begins() {
        reset();
        with(|s| s.generation = 3);
        heard(3, Event::Hold(Hold::Began));
        assert!(!on());
        assert_eq!(mood(), Some(NyxState::Error));
        reset();
    }

    #[test]
    fn a_command_that_came_in_between_does_not_end_it() {
        reset();
        HEARS.set(true);
        with(|s| {
            s.on = true;
            s.generation = 3;
        });
        heard(3, Event::Hold(Hold::Began));
        heard(3, Event::State(State::Idle));
        assert!(on());
        // A wake word heard before the engine got to the keys.
        heard(3, Event::State(State::Listening));
        heard(3, Event::State(State::Idle));
        assert!(on());
        heard(3, Event::Dictating(1));
        heard(3, Event::State(State::Listening));
        heard(3, Event::State(State::Idle));
        assert!(!on());
        done();
    }
}
