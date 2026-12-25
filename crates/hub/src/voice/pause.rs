//! "Bir saniye": who says only that, "bekle" or "şey" has more to say. The listen it was said into
//! goes on once for longer, with nothing run or answered, and what follows is taken as if it had
//! been said at once: with the wake word's or the question's rights, and behind half a sentence
//! said before it ("Işığı, bir saniye … kıs").

use super::*;

/// How long more may take to come.
const WAIT: Duration = Duration::from_secs(8);
const LINE: &str = "Bekliyorum, devam et…";

/// A listen that goes on.
pub(super) struct Kept {
    /// The half sentence said before the pause.
    before: String,
    /// Who brought it: what follows a wake word is still treated as that.
    by: Trigger,
    /// The engine began the listen asked for.
    open: bool,
}

/// How a pause was asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Asked {
    /// "Bekle", which also pauses the music.
    wait: bool,
    /// "Dur" or "bekle", which also stop something.
    stop: bool,
    /// "Bir dakika", which may be how long.
    minute: bool,
    second: bool,
}

/// The engine's state changed: the listen that goes on began, or it is over. A second one that
/// begins is the hotkey's, for a new sentence.
pub(super) fn state(s: &mut Speech, state: State) {
    match (state, &mut s.pause) {
        (State::Listening, Some(kept)) if !kept.open => kept.open = true,
        (State::Listening, _) => s.pause = None,
        (State::Idle, Some(kept)) if kept.open => s.pause = None,
        _ => {}
    }
}

/// What the pill says while it is waited for more.
pub(super) fn line() -> Option<&'static str> {
    with(|s| s.pause.is_some()).then_some(LINE)
}

/// Takes `text` when it only asks for a moment, `None` then. Any other comes back as it is to be
/// taken, with what was said before the pause and who brought that.
pub(super) fn held(text: String, also: String, by: Trigger) -> Option<(String, String, Trigger)> {
    if with(|s| s.kubra) {
        return Some((text, also, by));
    }
    let kept = with(|s| s.pause.take());
    match split(&text) {
        Some((before, asked)) if before.is_empty() && !means(&text, asked) => {
            if kept.is_some() {
                // Once is enough: nobody goes on, and it is still no order.
                end_dialog();
                show(NyxState::Idle, "", false);
                return None;
            }
            if hold(String::new(), by) {
                return None;
            }
        }
        Some((before, asked))
            if kept.is_none()
                && asked.second
                && !asked.minute
                && half(&before, &text)
                && !means(&text, asked)
                && hold(before.clone(), by) =>
        {
            return None;
        }
        _ => {}
    }
    let Some(kept) = kept else {
        return Some((text, also, by));
    };
    let joined = format!("{} {}", kept.before, text.trim());
    // "10 dakika sonra, bir saniye. Işığı kapat." must not run now.
    let hangs = crate::timer::split(&joined).is_some()
        || when::tied(&kept.before).is_some()
        || teach::begins(&kept.before);
    if kept.before.is_empty() || (whole_of_its_own(&text) && !hangs) {
        return Some((text, also, kept.by));
    }
    let text = joined;
    Some((text, String::new(), kept.by))
}

/// Has the engine listen on for what `by` brought; `false` when it cannot now.
fn hold(before: String, by: Trigger) -> bool {
    let (held, asks) = with(|s| {
        if !s.hear_on(WAIT) {
            return (false, false);
        }
        // Her question stays open; the end of the listen it came from is not the end of this one.
        if let Some(dialog) = &mut s.dialog {
            dialog.opened = false;
        }
        s.pause = Some(Kept {
            before,
            by,
            open: false,
        });
        (true, s.dialog.is_some())
    });
    if held && asks {
        FOLLOW.with(|t| t.start(TimerMode::SingleShot, ANSWER_CAP, no_answer));
    }
    held
}

/// What stands before the words at the end of `text` that ask for a moment, and which those are;
/// `None` when it does not end in any.
fn split(text: &str) -> Option<(String, Asked)> {
    const HUMS: &[&str] = &["sey", "ya", "ee", "eee", "hmm"];
    const AROUND: &[&str] = &["bir", "bi", "dur", "bekle", "saniye", "dakika", "lutfen"];
    let words: Vec<&str> = text.split_whitespace().collect();
    let folded: Vec<String> = words.iter().map(|w| nyx_intent::fold(w)).collect();
    let of_it = |word: &String| {
        let word = word.as_str();
        word.is_empty() || HUMS.contains(&word) || AROUND.contains(&word)
    };
    let tail = folded.iter().rev().take_while(|w| of_it(w)).count();
    let (before, end) = folded.split_at(folded.len() - tail);
    let said: Vec<&str> = end
        .iter()
        .map(String::as_str)
        .filter(|w| !w.is_empty())
        .collect();
    let one = |unit: &str| {
        let mut pairs = said.windows(2);
        pairs.any(|w| ["bir", "bi"].contains(&w[0]) && w[1] == unit)
    };
    let asked = Asked {
        wait: said.contains(&"bekle"),
        stop: said.iter().any(|w| ["dur", "bekle"].contains(w)),
        minute: one("dakika"),
        second: one("saniye"),
    };
    let hums = said.contains(&"sey") && said.iter().all(|w| HUMS.contains(w));
    (asked.wait || asked.minute || asked.second || hums).then(|| {
        let before = words[..before.len()].join(" ");
        let before = before.trim_end_matches(|c: char| !c.is_alphanumeric());
        (before.to_owned(), asked)
    })
}

/// Whether `text` only asks for a moment.
pub(super) fn only(text: &str) -> bool {
    split(text).is_some_and(|(before, _)| before.is_empty())
}

/// Whether `text`, which asks for a moment, means something else now, as it always did.
fn means(text: &str, asked: Asked) -> bool {
    let (translating, about, cut, ticket) = with(|s| {
        // [`cut_off`] took one ticket after the one it cut.
        let cut = s.cut.last().is_some_and(|cut| cut + 1 == s.ticket);
        (s.translating.is_some(), s.agenda.is_some(), cut, s.ticket)
    });
    // "Dur" and "bekle" stop what she says, what plays and what she does.
    let stops = asked.stop && (cut || plays())
        || asked.wait && command::spotify_on()
        || crate::screen::running()
        || crate::plan::live(ticket);
    // It may also be what is to be translated, how long before a reminder, or a routine's name.
    stops || translating || about && asked.minute || routines::has(text)
}

/// Whether something plays that "bekle" would pause.
fn plays() -> bool {
    #[cfg(test)]
    if tests::PLAYS.get() {
        return true;
    }
    island::with_island(|island| island.get_media() && island.get_playing()).unwrap_or(false)
}

/// Whether `before`, which `text` ends a moment after, is no sentence yet: neither it nor both
/// together say anything the rules or the reminders know.
fn half(before: &str, text: &str) -> bool {
    with(|s| s.dialog.is_none())
        && !crate::kubra::named(text)
        && !whole(before)
        && !whole(text)
        && rules(text).1.is_none()
        && agenda::parse(text).is_none()
}

/// Whether what came after the pause is an order or a question that leaves the half before it out.
fn whole_of_its_own(text: &str) -> bool {
    matches!(rules(text).1, Some(Ok(_))) || whole(text) || crate::kubra::named(text)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{super::tests::HEARS, *};
    use crate::{command::Media, voice::tests::shown};

    thread_local! {
        /// Music plays.
        pub(super) static PLAYS: Cell<bool> = const { Cell::new(false) };
    }

    fn fresh() {
        with(|s| *s = Speech::default());
        HEARS.set(true);
        PLAYS.set(false);
        routines::set(Vec::new());
        commands_log::recorded();
        gate::ran();
        shown();
    }

    /// The engine hears `text` in the listen `by` began.
    fn says(text: &str, by: Trigger) {
        let state = |state| super::super::heard(0, Event::State(state));
        state(State::Listening);
        state(State::Processing);
        super::super::heard(
            0,
            Event::Utterance {
                text: text.into(),
                also: String::new(),
                by,
                confidence: 1.0,
                audio_ms: 900,
            },
        );
        state(State::Idle);
    }

    fn waits() -> bool {
        with(|s| s.pause.is_some())
    }

    fn answered(line: &str) -> bool {
        ["Dinliyorum…", "Düşünüyorum…", LINE, ""].contains(&line)
    }

    #[test]
    fn a_sentence_that_only_asks_for_a_moment_is_neither_run_nor_answered() {
        for text in [
            "Bir saniye.",
            "Bi saniye…",
            "Bir saniye bekle.",
            "Bekle.",
            "Dur bir dakika.",
            "Dur, bi saniye.",
            "Bir dakika lütfen.",
            "Şey…",
            "Ee, şey.",
            "Şey, bir saniye.",
        ] {
            for by in [Trigger::Wake, Trigger::Hotkey, Trigger::Listen] {
                fresh();
                says(text, by);
                assert!(waits(), "{text}");
                assert_eq!(gate::ran(), [], "{text}");
                assert_eq!(commands_log::recorded(), [], "{text}");
                let shown = shown();
                assert!(shown.iter().all(|line| answered(line)), "{text}: {shown:?}");
                // What follows is the sentence, and brought by what brought the pause.
                says("Falan filan.", Trigger::Listen);
                let dropped =
                    commands_log::recorded().contains(&("Falan filan.".into(), Tier::Dropped));
                assert_eq!(dropped, by == Trigger::Wake, "{text}");
                assert!(!waits(), "{text}");
            }
        }
        fresh();
        says("Bir saniye.", Trigger::Wake);
        shown();
        super::super::heard(0, Event::State(State::Listening));
        assert_eq!(shown(), [LINE]);
        super::super::heard(0, Event::State(State::Idle));
        assert!(!waits());
        assert_eq!(
            mood(),
            None,
            "nothing more came, and nothing is said about it"
        );
        fresh();
    }

    #[test]
    fn it_is_waited_for_only_once() {
        fresh();
        says("Bir saniye.", Trigger::Wake);
        says("Bekle.", Trigger::Listen);
        assert!(!waits());
        assert_eq!((gate::ran(), mood()), (vec![], None));
        // The hotkey over it begins a new sentence.
        says("Işığı, bir saniye.", Trigger::Wake);
        super::super::heard(0, Event::State(State::Listening));
        says("Kapat.", Trigger::Hotkey);
        assert!(!waits());
        assert_eq!(gate::ran(), []);
        fresh();
    }

    #[test]
    fn half_a_sentence_before_it_is_gone_on_with() {
        let light = |action| [action];
        for (first, then, action) in [
            (
                "Işığı, bir saniye.",
                "Mavi yap.",
                Action::Color([0, 0, 255]),
            ),
            ("Işığı… bi saniye", "kapat", Action::Power(false)),
            ("Sesi, dur bir saniye.", "Kıs.", Action::Volume(-10)),
            // A whole one leaves the half out.
            (
                "Işığı, bir saniye.",
                "Müziği durdur.",
                Action::Media(Media::Pause),
            ),
            ("Işığı, bir saniye.", "Saat kaç?", Action::Time),
        ] {
            fresh();
            says(first, Trigger::Wake);
            assert!(waits(), "{first}");
            assert_eq!(gate::ran(), [], "{first}");
            says(then, Trigger::Listen);
            assert_eq!(gate::ran(), light(action), "{first} {then}");
        }
        fresh();
    }

    #[test]
    fn a_condition_or_a_lesson_said_before_it_is_not_dropped() {
        for first in [
            "Yarın akşam, bir saniye.",
            "Annem gelince, bir saniye.",
            "Bundan sonra sinema deyince, bir saniye.",
        ] {
            fresh();
            says(first, Trigger::Wake);
            says("Işığı kıs.", Trigger::Listen);
            assert_eq!(gate::ran(), [], "{first}");
        }
        fresh();
    }

    #[test]
    fn a_delay_said_before_it_still_holds() {
        fresh();
        says("On dakika sonra, bir saniye.", Trigger::Wake);
        says("Işığı kapat.", Trigger::Listen);
        assert_eq!(
            gate::ran(),
            [Action::Later(
                std::time::Duration::from_secs(600),
                Box::new(Action::Power(false))
            )]
        );
        fresh();
    }

    #[test]
    fn her_question_stays_open_for_the_answer() {
        fresh();
        respond("Vışılır pembe yap.", Trigger::Wake);
        with(|s| s.dialog.iter_mut().for_each(|d| d.listening = true));
        FOLLOW.with(Timer::stop);
        commands_log::recorded();
        for text in ["Dur bir dakika.", "Evet."] {
            assert!(with(|s| s.dialog.is_some()), "{text}");
            says(text, Trigger::Listen);
        }
        assert_eq!(gate::ran(), [Action::Color([255, 105, 180])]);
        // One that no answer follows ends as ever.
        respond("Vışılır pembe yap.", Trigger::Wake);
        with(|s| s.dialog.iter_mut().for_each(|d| d.listening = true));
        says("Bekle.", Trigger::Listen);
        assert!(with(|s| s.dialog.is_some()));
        assert!(FOLLOW.with(Timer::running));
        super::super::heard(0, Event::State(State::Listening));
        super::super::heard(0, Event::State(State::Idle));
        assert!(with(|s| s.dialog.is_none()));
        assert_eq!((gate::ran(), mood()), (vec![], None));
        fresh();
    }

    #[test]
    fn bekle_and_dur_still_stop_what_plays_and_what_she_says() {
        let pause = [Action::Media(Media::Pause)];
        fresh();
        PLAYS.set(true);
        says("Bekle.", Trigger::Wake);
        assert_eq!(gate::ran(), pause);
        assert!(!waits());
        says("Dur bir dakika.", Trigger::Wake);
        assert!(!waits());
        // "Bir saniye" stops nothing.
        says("Bir saniye.", Trigger::Wake);
        assert!(waits());
        // Called over her voice.
        fresh();
        cut_off();
        says("Bekle.", Trigger::Wake);
        assert_eq!(gate::ran(), pause);
        assert!(!waits());
        fresh();
        crate::screen::run_for_test(true);
        says("Dur bir saniye.", Trigger::Wake);
        crate::screen::run_for_test(false);
        assert!(!waits(), "it stops the task on the screen");
        // Alone it is the stop it always was.
        fresh();
        says("Dur.", Trigger::Wake);
        assert!(!waits());
        // A dictation writes it, and typed it is a sentence.
        with(|s| s.dictating = Some(Dictating::Open));
        says("Bir saniye.", Trigger::Listen);
        assert!(!waits());
        fresh();
        assert_eq!(typed("bir saniye", false), Ok(()));
        assert!(!waits());
        fresh();
    }

    #[test]
    fn every_other_sentence_is_taken_as_ever() {
        fresh();
        for text in [
            "Işığı aç.",
            "Işığı kapat, bir saniye.",
            "Işıkları bir saniye sonra kapat.",
            "Bir saniye sonra ışığı kapat.",
            "Bir dakika sonra müziği durdur.",
            "Yarım saat bekle.",
            "Beş dakika bekle.",
            "Bir dakikaya geliyorum.",
            "Bir dakika kaç saniye?",
            "Müziği beklet.",
            "Beni bekle.",
            "Dur.",
            "Dur artık.",
            "Dur lütfen.",
            "Durdur.",
            "Bir şey yok.",
            "Bir şey.",
            "Hiçbir şey.",
            "Güzel bir şey çal.",
            "Bana bir şey söyle.",
            "Zamanlayıcı kur, bir dakika.",
            "Bir.",
            "Bir daha.",
            "Saat kaç?",
            "Müziği durdur.",
            "Sesi biraz kıs.",
            "Bekleyen işlerim ne?",
            "Hatırla, saniye saniye saydım.",
            "Kübra, bir saniye.",
            "Tamam.",
            "Evet.",
            "",
        ] {
            let taken = held(text.into(), "x".into(), Trigger::Wake);
            let ever = (text.to_owned(), "x".to_owned(), Trigger::Wake);
            assert_eq!(taken, Some(ever), "{text}");
            assert!(!waits(), "{text}");
        }
        // It may be what is to be translated, or a routine's name.
        with(|s| s.translating = Some(nyx_talk::Language::English));
        says("Bir saniye.", Trigger::Wake);
        assert!(!waits());
        routines::tests::fresh(&[("bekle bir saniye", "ışığı kıs")]);
        says("Bekle bir saniye.", Trigger::Wake);
        assert!(!waits());
        fresh();
    }

    #[test]
    fn without_an_engine_to_listen_it_is_a_sentence_as_before() {
        fresh();
        HEARS.set(false);
        says("Bir saniye.", Trigger::Hotkey);
        assert!(!waits());
        assert!(!shown().iter().all(|line| answered(line)));
        fresh();
    }
}
