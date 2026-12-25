//! Offers a routine for commands the user often says together; [`habits`] finds them in the
//! command log. A card on the Asistan page shows what was found, and she asks about it aloud once,
//! right after the last of the commands, at most once a day and only when a warning might be given
//! too. A yes asks for the phrase; a no is remembered with the log. Nothing of it leaves this
//! computer.

use std::collections::VecDeque;

use super::*;
use crate::commands_log::habits::{self, Past, Suggestion};

/// The log is read again for a spoken offer when the last look is older.
const FRESH: Duration = Duration::from_secs(6 * 60 * 60);
/// Quiet after a command before she asks, so she never speaks into the next one.
const PAUSE: Duration = Duration::from_secs(4);
/// How often she waits for the end of what goes on before she lets it be.
const TRIES: u8 = 8;
/// The most commands said just now that are kept to know the end of a habit.
const MAX_JUST: usize = 12;
/// The most words of a spoken phrase, so what a TV says makes no routine.
const PHRASE_WORDS: usize = 4;
const TOO_LONG: &str = "Söz en çok 4 kelime olsun. Asistan sayfasından da kurabilirsin.";
const NAME: &str = "Tamam. Ne deyince yapayım?";
const NEVER: &str = "Tamam, bunu bir daha önermem.";

/// What the open question about a routine is.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Asked {
    Whether(Suggestion),
    Name(Suggestion),
}

#[derive(Default)]
struct State {
    past: Option<Past>,
    /// The suggestion of `past`, once it was worked out.
    found: Option<Option<Suggestion>>,
    /// The one to ask about aloud, once it was worked out.
    to_ask: Option<Option<Suggestion>>,
    looked: Option<Instant>,
    /// Counts the looks, so one from before the log was cleared brings nothing back.
    look: u64,
    /// What the commands said just now did, and when.
    just: VecDeque<(u64, String)>,
    tries: u8,
}

impl State {
    /// What was worked out from `past` no longer holds.
    fn outdate(&mut self) {
        self.found = None;
        self.to_ask = None;
    }
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static LATER: Timer = Timer::default();
}

fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

/// Reads the log for habits off the UI thread; [`looked`] gets them.
pub(crate) fn look() {
    if commands_log::on() {
        let look = state(|s| {
            s.look += 1;
            s.looked = Some(Instant::now());
            s.look
        });
        commands_log::look_for_habits(look);
    }
}

/// The log was read for the look `look`.
pub(crate) fn looked(look: u64, past: Past) {
    let waits = state(|s| {
        if s.look != look {
            return None;
        }
        s.past = Some(past);
        s.outdate();
        Some(!s.just.is_empty())
    });
    let Some(waits) = waits else { return };
    crate::shell::habit_changed();
    if waits {
        later();
    }
}

/// The log was cleared or turned off: nothing of it is offered any more.
pub(crate) fn forget() {
    state(|s| {
        *s = State {
            look: s.look + 1,
            ..State::default()
        };
    });
    LATER.with(Timer::stop);
    withdraw(|_| true);
    crate::shell::habit_changed();
}

/// The routines changed, and with them what is worth offering.
pub(super) fn routines_changed() {
    state(State::outdate);
    let all = routines::all();
    withdraw(|asked| all.iter().any(|routine| routine.commands == asked.list()));
}

/// Ends her open question about a routine if what it asks no longer holds, as `gone` tells.
fn withdraw(gone: impl FnOnce(&Suggestion) -> bool) {
    let open = with(|s| s.habit.clone());
    if let Some(Asked::Whether(asked) | Asked::Name(asked)) = open
        && gone(&asked)
    {
        crate::speech::stop();
        drop_question();
    }
}

/// The routine to offer now, if any.
pub(crate) fn found() -> Option<Suggestion> {
    if let Some(found) = state(|s| s.found.clone()) {
        return found;
    }
    let past = state(|s| s.past.take())?;
    let found = habits::suggest(&past);
    state(|s| {
        s.past = Some(past);
        s.found = Some(found.clone());
    });
    found
}

/// The routine to ask about aloud at `now`, if any.
fn to_ask(now: u64) -> Option<Suggestion> {
    if let Some(found) = state(|s| s.to_ask.clone()) {
        return found;
    }
    let mut past = state(|s| s.past.take())?;
    let found = habits::to_ask(&mut past, now);
    state(|s| {
        s.past = Some(past);
        s.to_ask = Some(found.clone());
    });
    found
}

/// The user wants no routine for the commands of `suggestion`.
fn decline(suggestion: &Suggestion) {
    state(|s| {
        // A read under way does not hold this yet.
        s.look += 1;
        s.outdate();
        if let Some(past) = &mut s.past {
            habits::decline(past, suggestion);
        }
    });
}

/// "İstemiyorum" on the card, about the `commands` it showed.
pub(crate) fn declined(commands: &str) {
    if let Some(suggestion) = found().filter(|s| s.list() == commands) {
        decline(&suggestion);
        withdraw(|asked| *asked == suggestion);
    }
}

/// A command of the user's that does `action` was logged at `time`.
pub(crate) fn said(action: &Action, time: u64) {
    if !commands_log::on() || with(|s| s.typed) {
        return;
    }
    state(|s| {
        if s.just.len() == MAX_JUST {
            s.just.pop_front();
        }
        s.just.push_back((time, format!("{action:?}")));
        s.tries = 0;
    });
    later();
}

fn later() {
    LATER.with(|t| t.start(TimerMode::SingleShot, PAUSE, moment));
}

/// Asks about the habit whose last command was just said, once nothing else goes on.
fn moment() {
    if occupied() {
        let again = state(|s| {
            s.tries += 1;
            s.tries < TRIES
        });
        if again {
            later();
        }
        return;
    }
    // One command alone ends no habit.
    if state(|s| s.just.iter().all(|(_, does)| *does == s.just[0].1)) {
        return;
    }
    if state(|s| s.looked.is_none_or(|at| at.elapsed() >= FRESH)) {
        return look();
    }
    let now = commands_log::now();
    let Some(suggestion) = to_ask(now) else {
        return;
    };
    let ready = state(|s| suggestion.just_said(s.just.make_contiguous(), now));
    if ready && allowed() {
        ask(suggestion, now);
    }
}

/// Whether she can ask and hear the answer, and may speak up unasked now.
#[cfg(not(test))]
fn allowed() -> bool {
    crate::speech::able()
        && with(|s| s.engine == Engine::Running && !s.typed && s.dialog.is_none())
        && !kubra_waits()
        && crate::watch::speaks_up()
}

#[cfg(test)]
use tests::allowed;

fn ask(suggestion: Suggestion, now: u64) {
    state(|s| {
        s.just.clear();
        // A read under way does not hold this yet.
        s.look += 1;
        s.to_ask = None;
        if let Some(past) = &mut s.past {
            habits::asked(past, &suggestion, now);
        }
    });
    journal::asked();
    let question = format!(
        "Bunları sık sık birlikte söylüyorsun: {}. Tek sözle yapayım mı?",
        suggestion.list()
    );
    // She asks unasked, so it is not about the last request.
    why::aside(|| ask_here(&question, |s| s.habit = Some(Asked::Whether(suggestion))));
    // The read dropped above may have been the card's.
    crate::shell::habit_changed();
}

/// A yes or no to "… yapayım mı?", which "yap" and "yapma" answer too.
fn wants(text: &str) -> Option<bool> {
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded
        .split(' ')
        .map(|word| match word {
            "yap" | "kur" | "isterim" | "yapabilirsin" | "yapalim" | "kuralim" | "istiyorum"
            | "peki" | "olsun" => "evet",
            "yapma" | "kurma" | "yapmayalim" | "gerek" | "istemem" | "olmaz" => "hayir",
            "hadi" | "haydi" | "bakalim" => "lutfen",
            word => word,
        })
        .collect();
    agrees(&words.join(" "))
}

/// Whether `text` names no phrase but lets the question for one be: "bilmiyorum", "şimdi değil".
fn gives_up(text: &str) -> bool {
    /// Any of these does; no phrase has one.
    const ENDS: &[&str] = &[
        "bilmiyorum",
        "bilmem",
        "neyse",
        "bosver",
        "istemem",
        "istemiyorum",
        "dusuneyim",
        "dusunelim",
    ];
    /// These do when nothing else is said.
    const LATER: &[&str] = &[
        "simdi", "degil", "sonra", "daha", "belki", "baska", "zaman", "soylerim", "bir", "dakika",
    ];
    let folded = nyx_intent::fold(text);
    let mut words = folded.split(' ');
    agrees(text) == Some(false)
        || journal::undoes(text)
        || journal::after_no(text).is_some()
        || journal::declines(text)
        || words.clone().any(|word| ENDS.contains(&word))
        || words.all(|word| LATER.contains(&word))
}

/// Takes back or corrects the last command when `text` does that in place of an answer; the
/// suggestion is not declined by it.
fn takes_back(text: &str) -> bool {
    if !journal::meant(text) {
        return false;
    }
    end_dialog();
    // Without her name no more than in a talk.
    let chat = with(|s| {
        s.window = (!s.typed).then_some(true);
        !s.typed
    });
    island::said(text);
    journal::said(text);
    if !taken_back(text, chat) {
        show(NyxState::Idle, "", false);
    }
    true
}

/// The phrase in "çıkıyorum deyince" or "çıkıyorum olsun".
fn phrase(text: &str) -> &str {
    let text = text.trim().trim_end_matches(['.', '!', '?', '…', ',']);
    match text.rsplit_once(' ') {
        Some((phrase, last))
            if ["deyince", "diyince", "dedigimde", "olsun"]
                .contains(&nyx_intent::fold(last).as_str()) =>
        {
            phrase.trim_end()
        }
        _ => text,
    }
}

/// Takes `text` as the answer to `asked`.
pub(super) fn answer(asked: Asked, text: &str) {
    match asked {
        // Said right after a command, "geri al" and "hayır, mavi yap" are about that.
        Asked::Whether(_) | Asked::Name(_) if takes_back(text) => {}
        Asked::Whether(suggestion) => match wants(text) {
            Some(true) => {
                island::said(text);
                ask_here(NAME, |s| s.habit = Some(Asked::Name(suggestion)));
            }
            Some(false) => {
                end_dialog();
                island::said(text);
                decline(&suggestion);
                crate::shell::habit_changed();
                show(NyxState::Happy, NEVER, true);
            }
            None => {
                end_dialog();
                if with(|s| s.typed) {
                    return respond(text, Trigger::Hotkey);
                }
                // She spoke up herself, so without her name only what needs none is done.
                with(|s| s.window = Some(true));
                if !in_window(text) {
                    show(NyxState::Idle, "", false);
                }
            }
        },
        Asked::Name(suggestion) => {
            end_dialog();
            if gives_up(text) {
                why::note(why::Why::Declined);
                return show(NyxState::Idle, "", false);
            }
            island::said(text);
            let phrase = phrase(text);
            if !with(|s| s.typed) && phrase.split_whitespace().count() > PHRASE_WORDS {
                return show(NyxState::Error, TOO_LONG, true);
            }
            match crate::shell::add_routine(phrase, &suggestion.list()) {
                Ok(()) => show(
                    NyxState::Happy,
                    &format!("Tamam, «{phrase}» deyince yaparım."),
                    true,
                ),
                Err(why) => show(
                    NyxState::Error,
                    &format!("{why} Asistan sayfasından da kurabilirsin."),
                    true,
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{super::tests::shown, *};
    use crate::{commands_log::habits::tests::past, voice::routines::tests::fresh};

    thread_local! {
        static ALLOWED: Cell<bool> = const { Cell::new(true) };
    }

    pub(super) fn allowed() -> bool {
        ALLOWED.get()
    }

    const TWO: &[&str] = &["ışığı kapat", "müziği durdur"];
    const LIST: &str = "ışığı kapat, müziği durdur";
    const QUESTION: &str =
        "Bunları sık sık birlikte söylüyorsun: ışığı kapat, müziği durdur. Tek sözle yapayım mı?";

    /// The user has said both commands daily, and the log was read.
    fn known() {
        let past = past(TWO);
        with(|s| *s = Speech::default());
        fresh(&[]);
        ALLOWED.set(true);
        forget();
        look();
        looked(state(|s| s.look), past);
        shown();
        commands_log::written();
    }

    fn just(texts: &[&str]) {
        for text in texts {
            let (action, _) = routines::step(text).expect("a command");
            said(&action, commands_log::now());
        }
    }

    fn line() -> String {
        with(|s| s.pill.clone())
    }

    fn asks() {
        known();
        just(TWO);
        moment();
        assert_eq!(line(), QUESTION);
        with(|s| s.dialog.as_mut().expect("a question").listening = true);
    }

    #[test]
    fn a_yes_and_a_phrase_make_the_routine() {
        for (yes, said, phrase) in [
            ("Evet.", "Çıkıyorum.", "Çıkıyorum"),
            ("Yap.", "Ben gidiyorum deyince.", "Ben gidiyorum"),
            ("Olur, kur.", "hoşça kal ev olsun", "hoşça kal ev"),
            ("Evet, yapalım.", "Çıkıyorum.", "Çıkıyorum"),
            ("Yapalım.", "Çıkıyorum.", "Çıkıyorum"),
            ("Hadi yap.", "Çıkıyorum.", "Çıkıyorum"),
            ("Peki.", "Çıkıyorum.", "Çıkıyorum"),
            ("Kur bakalım.", "Çıkıyorum.", "Çıkıyorum"),
            ("İstiyorum.", "Çıkıyorum.", "Çıkıyorum"),
        ] {
            fresh(&[]);
            asks();
            follow_up(yes);
            assert_eq!(line(), NAME);
            assert!(routines::all().is_empty());
            follow_up(said);
            assert_eq!(line(), format!("Tamam, «{phrase}» deyince yaparım."));
            let all = routines::all();
            assert_eq!((all.len(), all[0].commands.as_str()), (1, LIST));
            assert_eq!(all[0].phrase, phrase);
            assert!(with(|s| s.dialog.is_none() && s.habit.is_none()));
            assert_eq!(found(), None, "it is one now");
        }
        fresh(&[]);
    }

    #[test]
    fn a_no_is_kept_and_silence_or_another_sentence_makes_nothing() {
        for no in ["Hayır.", "Gerek yok.", "Yapma.", "Yok, istemem.", "Olmaz."] {
            asks();
            commands_log::written();
            follow_up(no);
            assert_eq!(line(), NEVER);
            assert_eq!(found(), None);
            assert!(commands_log::written().concat().contains("declined"));
        }
        for text in ["Vazgeç.", "Annem yarın gelecekmiş."] {
            asks();
            follow_up(text);
            assert!(with(|s| s.dialog.is_none() && s.habit.is_none()), "{text}");
            assert_eq!(line(), "", "{text}");
            assert!(found().is_some(), "the card stays");
        }
        asks();
        no_answer();
        assert!(with(|s| s.dialog.is_none() && s.habit.is_none()));
        // Without her name no more than a plain order runs.
        asks();
        gate::ran();
        follow_up("Chrome'u aç.");
        assert_eq!((gate::ran(), line()), (vec![], NEEDS_NAME.to_owned()));
        // A phrase no routine may have, and a no in its place.
        asks();
        follow_up("Evet.");
        follow_up("Işığı kapat.");
        assert!(line().contains("zaten bir komut"), "{}", line());
        for no in [
            "Hayır.",
            "Bilmiyorum.",
            "Bilmiyorum ki, sonra söylerim.",
            "Sağ ol.",
            "Teşekkürler.",
            "Neyse.",
            "Kalsın.",
            "İstemem.",
            "Şimdi değil.",
            "Sonra.",
            "Sonra söylerim.",
            "Düşüneyim.",
            "Bir dakika.",
            "Geri al.",
            "Hayır, kapatma.",
            "Hayır, mavi yap.",
        ] {
            asks();
            follow_up("Evet.");
            follow_up(no);
            assert_eq!(line(), "", "{no}");
            assert!(routines::all().is_empty(), "{no}");
            assert!(with(|s| s.dialog.is_none() && s.habit.is_none()), "{no}");
        }
    }

    #[cfg(feature = "fake-light")]
    #[test]
    fn the_last_command_is_taken_back_or_corrected_over_her_question() {
        use super::super::tests::hear;
        use journal::tests::{Lit, light};
        let _lit = Lit::new("habit");
        let green = light().look;
        // A new Speech counts its tickets from the start, and the journal knows the old ones.
        let mut ticket = 0;
        let mut blue_said = || {
            known();
            ticket += 100;
            with(|s| s.ticket = ticket);
            hear("ışığı mavi yap");
        };
        for typed in [false, true] {
            for (answer, takes) in [("Geri al.", true), ("Hayır, kırmızı yap.", false)] {
                blue_said();
                let blue = light().look;
                assert!(journal::awaits("Hayır."));
                ask(found().expect("a habit"), commands_log::now());
                assert!(!journal::awaits("Hayır."), "it answers her question");
                with(|s| {
                    s.dialog.as_mut().expect("a question").listening = true;
                    s.typed = typed;
                });
                commands_log::written();
                follow_up(answer);
                let now = light().look;
                assert_eq!(now == green, takes, "{answer}");
                assert_ne!(now, blue, "{answer}: {}", line());
                assert!(with(|s| s.dialog.is_none() && s.habit.is_none()));
                assert!(found().is_some(), "not declined: {answer}");
                assert!(!commands_log::written().concat().contains("declined"));
                hear("ışığı yeşil yap");
            }
        }
        // So it is after the yes, at the question for the phrase.
        blue_said();
        let blue = light().look;
        ask(found().expect("a habit"), commands_log::now());
        with(|s| s.dialog.as_mut().expect("a question").listening = true);
        follow_up("Evet.");
        assert_eq!(line(), NAME);
        with(|s| s.dialog.as_mut().expect("a question").listening = true);
        follow_up("Geri al.");
        assert_ne!(light().look, blue, "{}", line());
        assert!(routines::all().is_empty());
        // A bare no is still the answer.
        blue_said();
        let blue = light().look;
        ask(found().expect("a habit"), commands_log::now());
        follow_up("Hayır.");
        assert_eq!((line().as_str(), light().look), (NEVER, blue));
    }

    #[test]
    fn she_asks_only_at_the_end_of_the_habit_and_when_she_may() {
        let silent = |why: &str| {
            moment();
            assert!(with(|s| s.dialog.is_none()), "{why}");
        };
        known();
        just(&TWO[..1]);
        silent("the second is still to come");
        just(&TWO[1..]);
        ALLOWED.set(false);
        silent("the quiet hours");
        ALLOWED.set(true);
        with(|s| s.mood = Some(NyxState::Thinking));
        silent("she is busy");
        with(|s| s.mood = None);
        moment();
        assert_eq!(line(), QUESTION);
        end_dialog();
        with(|s| s.mood = None);
        just(TWO);
        silent("asked before");
        assert!(found().is_some());
        // Typed in the bar, no microphone waits for an answer.
        known();
        with(|s| s.typed = true);
        just(TWO);
        with(|s| s.typed = false);
        silent("typed");
        known();
        just(TWO);
        commands_log::set_on(false);
        silent("the log is off");
        assert_eq!(found(), None);
        commands_log::set_on(true);
    }

    #[test]
    fn a_typed_sentence_in_place_of_an_answer_is_a_new_one() {
        asks();
        with(|s| s.typed = true);
        gate::ran();
        follow_up("Chrome'u aç.");
        assert_eq!(gate::ran().len(), 1);
        assert_ne!(line(), NEEDS_NAME);
        with(|s| *s = Speech::default());
    }

    #[test]
    fn her_question_ends_when_what_it_asks_is_gone() {
        let ends: [(&str, fn()); 4] = [
            ("cleared", commands_log::clear),
            ("off", || commands_log::set_on(false)),
            ("declined on the card", || declined(LIST)),
            ("added on the card", || {
                crate::shell::add_routine("çıkıyorum", LIST).expect("added");
            }),
        ];
        for (why, end) in ends {
            for named in [false, true] {
                asks();
                if named {
                    follow_up("Evet.");
                    assert_eq!(line(), NAME);
                }
                end();
                assert!(with(|s| s.dialog.is_none() && s.habit.is_none()), "{why}");
                assert_eq!(line(), "", "{why}");
                commands_log::set_on(true);
            }
        }
        // Another routine has nothing to do with it.
        asks();
        crate::shell::add_routine("geldim", "ışığı aç, müziği başlat").expect("added");
        assert!(with(|s| s.dialog.is_some() && s.habit.is_some()));
        with(|s| *s = Speech::default());
        fresh(&[]);
    }

    #[test]
    fn what_a_tv_goes_on_with_is_no_phrase() {
        asks();
        follow_up("Evet.");
        follow_up("Hava yarın bütün yurtta yağışlı olacak sayın seyirciler.");
        assert_eq!(line(), TOO_LONG);
        assert!(routines::all().is_empty());
    }

    #[test]
    fn a_read_under_way_does_not_undo_what_she_asked_or_was_told() {
        known();
        just(TWO);
        look();
        let before = state(|s| s.look);
        moment();
        assert_eq!(line(), QUESTION);
        end_dialog();
        looked(before, past(TWO));
        just(TWO);
        moment();
        assert!(with(|s| s.dialog.is_none()), "asked today");
        look();
        let before = state(|s| s.look);
        declined(LIST);
        looked(before, past(TWO));
        assert_eq!(found(), None);
    }

    #[test]
    fn a_look_from_before_the_log_was_cleared_brings_nothing() {
        known();
        look();
        let before = state(|s| s.look);
        commands_log::clear();
        looked(before, past(TWO));
        assert_eq!(found(), None);
    }

    #[test]
    fn the_card_declines_only_what_it_showed() {
        known();
        declined("saat kaç, müziği durdur");
        assert_eq!(found().expect("still there").list(), LIST);
        declined(LIST);
        assert_eq!(found(), None);
    }
}
