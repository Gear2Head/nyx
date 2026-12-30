//! Going on after a step: after "ışığı kıs" the user says only "biraz daha". The next sentence after
//! the wake word or in the bar may be it, and with the switch in the settings on, the microphone
//! also stays open for a moment without the wake word. A TV may be what is heard then, so nothing
//! but the few words below counts; all else is dropped where it was heard, seen by no rule, model
//! or log. Only a step the user's own words ordered by the rules is gone on with.

use super::*;
use crate::command::Media;

/// How long the microphone waits without the wake word, and the most it stays open for all that is
/// said meanwhile.
const WAIT: Duration = Duration::from_secs(6);
const CAP: Duration = Duration::from_secs(10);
/// Less than this is not worth another listen.
const LEAST: Duration = Duration::from_millis(500);
/// How long the listen waits when no voice says the result, so it can be read before it.
const READ: Duration = Duration::from_millis(1500);
/// How long after her name alone the command may begin, as after the wake word.
const COMMAND: Duration = Duration::from_secs(4);
/// How long after a step "biraz daha" is about it.
const FRESH: Duration = Duration::from_secs(60);
/// The most times in a row one step is gone on with before the wake word is needed again.
const MOST: u8 = 5;
const LINE: &str = "Dinliyorum: «biraz daha» ya da «yeter».";

/// The last step and the listen after it.
#[derive(Default)]
pub(super) struct More {
    /// Listen on after a step is on in the settings.
    on: bool,
    /// What the latest sentence did, if that was a step; any other sentence drops it.
    step: Option<Step>,
    /// The microphone is open, or about to be, for the words below alone.
    window: Option<Window>,
    /// How often the step was gone on with, without the wake word.
    turns: u8,
}

#[derive(Clone)]
struct Step {
    action: Action,
    at: Instant,
    /// The ticket [`act`] gave it; 0 for one that came without the wake word, after which nothing
    /// listens on.
    ticket: u64,
}

#[derive(Default)]
struct Window {
    /// The engine began the listen asked for last.
    open: bool,
    /// When no further listen begins, set once the first one did.
    until: Option<Instant>,
}

/// What one of the few words asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Word {
    /// "Biraz daha": the same again.
    Same,
    /// "Biraz daha aç" or "… kıs": up or down.
    Way(bool),
    /// "Yüzde otuz".
    Level(u8),
    /// "Yeter".
    Enough,
}

impl More {
    /// How long the listen after what she said waits, and after how long it is given up.
    pub(super) fn wait(&self) -> Duration {
        self.window.as_ref().map_or(FOLLOW_UP, |_| WAIT)
    }

    pub(super) fn cap(&self) -> Duration {
        self.window.as_ref().map_or(ANSWER_CAP, |_| CAP)
    }

    pub(super) fn waits(&self) -> bool {
        self.window.is_some()
    }

    pub(super) fn close(&mut self) {
        self.window = None;
    }
}

impl Speech {
    /// Asks the engine for one more listen, which waits `wait` for speech; `false` when it takes
    /// none now.
    pub(super) fn hear_on(&self, wait: Duration) -> bool {
        #[cfg(test)]
        if super::tests::HEARS.get() {
            return true;
        }
        self.engine == Engine::Running && self.voice.as_ref().is_some_and(|v| v.listen_for(wait))
    }
}

/// The choice read at the start.
pub(super) fn start(on: bool) {
    with(|s| s.more.on = on);
}

pub fn on() -> bool {
    with(|s| s.more.on)
}

/// Turns the listen after a step on or off and keeps the choice.
pub fn set_on(on: bool) {
    if !on && stays() {
        drop_listen();
        close();
    }
    with(|s| s.more.on = on);
    let error = island::write(|prefs| prefs.follow_up = on)
        .err()
        .map_or_else(String::new, |e| {
            format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner.")
        });
    with(|s| s.save_error = error);
    crate::shell::voice_changed();
}

/// Whether `action` is a step that can be taken again.
fn steps(action: &Action) -> bool {
    matches!(
        action,
        Action::LightStep(_)
            | Action::Screen(_)
            | Action::Volume(_)
            | Action::Media(Media::Next | Media::Previous)
    )
}

/// Whether `text` is one of the few words that go on after a step.
pub(super) fn says(text: &str) -> bool {
    word(text).is_some()
}

/// What `text` is, if it is one of the few words and nothing else.
fn word(text: &str) -> Option<Word> {
    let folded = nyx_intent::fold(text);
    match folded.strip_suffix(" lutfen").unwrap_or(&folded) {
        "biraz daha" | "daha fazla" | "daha" | "bir daha" | "bi daha" => Some(Word::Same),
        "biraz daha ac" | "biraz daha artir" | "biraz daha arttir" => Some(Word::Way(true)),
        "biraz daha kis" | "biraz daha azalt" => Some(Word::Way(false)),
        "yeter" | "tamam" | "dur" => Some(Word::Enough),
        said => level(said).map(Word::Level),
    }
}

/// The level `said` is, in digits or in number words alone: "tam" or "yarım" may be anything.
fn level(said: &str) -> Option<u8> {
    const NUMBERS: &[&str] = &[
        "on", "yirmi", "otuz", "kirk", "elli", "altmis", "yetmis", "seksen", "doksan", "bir",
        "iki", "uc", "dort", "bes", "alti", "yedi", "sekiz", "dokuz",
    ];
    let bare = said.strip_prefix("yuzde ");
    let number = bare.unwrap_or(said);
    let digits = number.len() <= 3 && number.bytes().all(|b| b.is_ascii_digit());
    let spelt = number.split(' ').count() <= 2 && number.split(' ').all(|w| NUMBERS.contains(&w));
    // "Yüz" is a face as well.
    let full = bare == Some("yuz");
    (digits || spelt || full).then(|| nyx_intent::level(number))?
}

/// What `word` makes of the step `last`; `None` when it says nothing about it.
fn turned(last: &Action, word: Word) -> Option<Action> {
    let way = |step: i32, up: bool| if up { step.abs() } else { -step.abs() };
    Some(match (last, word) {
        (_, Word::Same) => last.clone(),
        (Action::LightStep(by), Word::Way(up)) => Action::LightStep(way(*by, up)),
        (Action::Screen(by), Word::Way(up)) => Action::Screen(way(*by, up)),
        (Action::Volume(by), Word::Way(up)) => Action::Volume(way(*by, up)),
        (Action::LightStep(_), Word::Level(level)) => Action::Brightness(level),
        (Action::Screen(_), Word::Level(level)) => Action::SetScreen(level),
        (Action::Volume(_), Word::Level(level)) => Action::SetVolume(level),
        _ => return None,
    })
}

/// A rule's command is about to run under the ticket [`act`] takes next.
pub(super) fn note(action: &Action) {
    with(|s| {
        let named = s.window.is_none();
        let ticket = if named { s.ticket + 1 } else { 0 };
        s.more.step = steps(action).then(|| Step {
            action: action.clone(),
            at: Instant::now(),
            ticket,
        });
    });
}

/// Takes `text`, a new sentence, when it goes on with the step of the one before it. In a talk
/// without the wake word (`chat`) it is hers to answer.
pub(super) fn again(text: &str, chat: bool) -> bool {
    let step = with(|s| {
        s.more.turns = 0;
        s.more.step.take()
    });
    let step = step.filter(|step| !chat && step.at.elapsed() < FRESH && !routines::has(text));
    let word = word(text).filter(|word| matches!(word, Word::Same | Word::Way(_)));
    let (Some(step), Some(word)) = (step, word) else {
        return false;
    };
    let Some(action) = turned(&step.action, word) else {
        return false;
    };
    with(|s| {
        s.window = None;
        s.turns = (0, 0);
    });
    repeat(text, step, action);
    true
}

/// Runs `action`, which `text` made of `step`.
fn repeat(text: &str, mut step: Step, action: Action) {
    why::begin();
    island::said(text);
    // Without the action, as the words alone order nothing that could be learned from them.
    commands_log::record(text, Tier::Rule, &[]);
    // After a level "biraz daha" still goes the way it went.
    if steps(&action) {
        step.action = action.clone();
    }
    step.at = Instant::now();
    with(|s| {
        step.ticket = s.ticket + 1;
        s.more.step = Some(step);
    });
    let reply = match action {
        Action::Media(Media::Next) => "Sonraki parçaya geçildi.",
        Action::Media(Media::Previous) => "Önceki parçaya geçildi.",
        // The others tell the level they reached.
        _ => "Tamam.",
    };
    act(action, reply.to_owned());
}

/// The command of `ticket` worked and its result was told: after a step the microphone stays open,
/// as it does after an answer in a talk.
pub(super) fn listen_on(ticket: u64) {
    let wanted = with(|s| {
        let step = s.more.step.as_ref();
        s.more.on
            && !s.typed
            && s.dialog.is_none()
            && s.more.turns < MOST
            && step.is_some_and(|step| step.ticket == ticket)
    });
    // An answer of the welcome would be dropped as the room's.
    if !wanted
        || welcome::active()
        || holding()
        || kubra_waits()
        || approving()
        || song::searching()
    {
        return;
    }
    with(|s| {
        s.choice = None;
        s.dialog = next_dialog(None, "").map(|dialog| Dialog {
            chat: true,
            ..dialog
        });
        s.more.window = Some(Window::default());
    });
    if crate::speech::enabled() {
        return wait_for_question(0, None);
    }
    FOLLOW.with(|t| {
        t.start(TimerMode::SingleShot, READ, || wait_for_question(0, None));
    });
}

/// Whether the listen after a step is on or about to be; the pill keeps saying so while what it
/// heard is looked at.
pub(super) fn stays() -> bool {
    with(|s| s.more.window.is_some())
}

/// Whether what the engine heard now is for [`heard`].
pub(super) fn listening() -> bool {
    stays() && with(|s| s.dialog.as_ref().is_some_and(|d| d.listening))
}

/// A listen began: what the pill says if it is the one after a step. A second one is the hotkey's,
/// held over it: that is an order of its own, which nothing may cut.
pub(super) fn began() -> Option<&'static str> {
    let first = with(|s| {
        let window = s.more.window.as_mut()?;
        window.until.get_or_insert_with(|| Instant::now() + WAIT);
        Some(!std::mem::replace(&mut window.open, true))
    })?;
    if !first {
        end_dialog();
    }
    first.then_some(LINE)
}

/// Whether `text` begins with her name, which does what the wake word does.
pub(super) fn calls(text: &str) -> bool {
    named(text).is_some() || alone(text)
}

/// Whether `text` is her name and nothing else.
fn alone(text: &str) -> bool {
    ["nyx", "hey nyx"].contains(&nyx_intent::fold(text).as_str())
}

/// What was heard after a step without the wake word.
pub(super) fn heard(text: &str) {
    // Her name does what the wake word does.
    if let Some(rest) = named(text).filter(|rest| !crate::kubra::named(rest)) {
        return by_name(rest);
    }
    if alone(text) {
        end_dialog();
        if with(|s| s.hear_on(COMMAND)) {
            crate::identity::listens();
        } else {
            show(NyxState::Idle, "", false);
        }
        return;
    }
    if journal::meant(text) {
        return go_on(text);
    }
    let word = word(text);
    if word == Some(Word::Enough) {
        return close();
    }
    let step = with(|s| s.more.step.clone());
    let next = step.zip(word).and_then(|(step, word)| {
        let action = turned(&step.action, word)?;
        Some((step, action))
    });
    let Some((step, action)) = next else {
        return ignore();
    };
    end_dialog();
    with(|s| s.more.turns += 1);
    repeat(text, step, action);
}

/// Something else was heard, by a TV or somebody in the room: it leaves nothing, and what is left
/// of the time is still listened to.
pub(super) fn ignore() {
    let goes_on = with(|s| {
        let until = s.more.window.as_ref().and_then(|window| window.until);
        let left = until.map_or(Duration::ZERO, |until| {
            until.saturating_duration_since(Instant::now())
        });
        if left < LEAST || !s.hear_on(left) {
            return false;
        }
        if let Some(window) = &mut s.more.window {
            window.open = false;
        }
        // The end of the listen it came from is not the end of this one.
        if let Some(dialog) = &mut s.dialog {
            dialog.opened = false;
        }
        true
    });
    if !goes_on {
        close();
    }
}

fn close() {
    end_dialog();
    show(NyxState::Idle, "", false);
}

#[cfg(test)]
mod tests {
    use super::{super::tests::HEARS, *};
    use crate::voice::tests::shown;

    /// As if the user had said `text` after the wake word.
    fn said(text: &str) {
        super::super::heard(0, super::super::tests::said(text));
    }

    /// What `text`, heard with no wake word, comes to.
    fn overheard(text: &str) {
        assert!(listening(), "the microphone is open for {text}");
        super::super::heard(0, Event::State(State::Processing));
        super::super::heard(
            0,
            Event::Utterance {
                text: text.into(),
                also: "başka".into(),
                by: Trigger::Listen,
                confidence: 1.0,
                audio_ms: 900,
            },
        );
        super::super::heard(0, Event::State(State::Idle));
    }

    /// The result was told, and the engine begins the listen after it; `false` when there is none.
    fn listens() -> bool {
        let asked = with(|s| {
            let dialog = s.dialog.as_mut().filter(|dialog| dialog.chat);
            dialog.map(|dialog| dialog.listening = true).is_some()
        });
        if asked {
            FOLLOW.with(Timer::stop);
            super::super::heard(0, Event::State(State::Listening));
        }
        asked && listening()
    }

    /// The command on a thread did what it was told.
    fn done() {
        finish(with(|s| s.ticket), Ok("Tamam.".into()));
    }

    fn fresh(on: bool) {
        with(|s| *s = Speech::default());
        HEARS.set(true);
        start(on);
        routines::set(Vec::new());
        commands_log::recorded();
        gate::ran();
        shown();
    }

    /// Nothing anywhere tells that something was said.
    fn no_trace(text: &str, before: u64) {
        assert_eq!(gate::ran(), [], "{text}");
        assert_eq!(commands_log::recorded(), [], "{text}");
        assert!(cloud::sent().is_empty(), "{text}");
        assert_eq!(talk::tests::run_jobs(), 0, "{text}");
        let shown = shown().concat();
        assert!(shown.is_empty() || shown == LINE, "{text}: {shown}");
        with(|s| {
            assert_eq!(s.ticket, before, "{text}");
            assert!(s.guess.is_none() && s.last.is_none(), "{text}");
            assert_eq!(s.also, Default::default(), "{text}");
        });
    }

    #[test]
    fn only_the_few_words_and_a_bare_level_are_taken() {
        for (text, wanted) in [
            ("Biraz daha.", Word::Same),
            ("Daha fazla!", Word::Same),
            ("daha", Word::Same),
            ("Bir daha", Word::Same),
            ("Biraz daha lütfen.", Word::Same),
            ("Biraz daha kıs.", Word::Way(false)),
            ("biraz daha azalt", Word::Way(false)),
            ("Biraz daha aç.", Word::Way(true)),
            ("biraz daha artır", Word::Way(true)),
            ("Yeter.", Word::Enough),
            ("Tamam.", Word::Enough),
            ("Dur!", Word::Enough),
            ("Otuz.", Word::Level(30)),
            ("otuz beş", Word::Level(35)),
            ("Yüzde kırk", Word::Level(40)),
            ("%40", Word::Level(40)),
            ("65.", Word::Level(65)),
            ("yüzde yüz", Word::Level(100)),
        ] {
            assert_eq!(word(text), Some(wanted), "{text}");
        }
        for text in [
            "",
            "…",
            "Biraz.",
            "Biraz daha su ister misin?",
            "Daha neler",
            "Bir daha olmasın.",
            "Tam.",
            "Yarım.",
            "Yüz.",
            "Beş.",
            "250",
            "2024",
            "Otuz yaşında.",
            "Saat otuz beş",
            "Tamam mı?",
            "Durun!",
            "Yeter ki gel.",
            "Işığı kapat.",
            "Evet.",
        ] {
            assert_eq!(word(text), None, "{text}");
        }
    }

    #[test]
    fn a_voice_nobody_knows_is_not_asked_who_it_is_for_what_the_room_says() {
        use crate::identity::tests::{speaks, suspects};
        use nyx_identity::decide::Verdict;
        fresh(true);
        speaks(Verdict::Owner, false);
        said("Işığı kıs.");
        assert_eq!(gate::ran(), [Action::LightStep(-20)]);
        done();
        assert!(listens());
        shown();
        commands_log::recorded();
        for verdict in [Verdict::Stranger, Verdict::Unknown, Verdict::Unsure] {
            speaks(verdict, false);
            let before = with(|s| s.ticket);
            for text in ["Bu akşam hava yağmurlu.", "Biraz daha.", "wifi'yi kapat"] {
                overheard(text);
                no_trace(text, before);
                assert!(!suspects(), "{verdict:?} {text}");
                assert!(listens(), "the owner may still go on");
            }
        }
        speaks(Verdict::Owner, false);
        overheard("Biraz daha.");
        assert_eq!(gate::ran(), [Action::LightStep(-20)]);
        fresh(false);
    }

    #[test]
    fn the_last_step_is_taken_again_with_the_wake_word_and_in_the_bar() {
        fresh(false);
        for (order, step) in [
            ("Işığı kıs.", Action::LightStep(-20)),
            ("Parlaklığı artır.", Action::LightStep(20)),
            ("Sesi aç.", Action::Volume(10)),
            ("Sesi kıs.", Action::Volume(-10)),
            ("Ekran parlaklığını azalt.", Action::Screen(-20)),
            ("Sonraki şarkı.", Action::Media(Media::Next)),
            ("Önceki şarkı.", Action::Media(Media::Previous)),
        ] {
            let step = [step];
            said(order);
            assert_eq!(gate::ran(), step, "{order}");
            said("Biraz daha.");
            assert_eq!(gate::ran(), step, "{order}");
            assert_eq!(typed("biraz daha", false), Ok(()));
            assert_eq!(gate::ran(), step, "{order}, in the bar");
            assert!(with(|s| s.dialog.is_none()), "the switch is off");
            // The other way, and on in that one.
            let back = turned(&step[0], Word::Way(true));
            said("Biraz daha artır.");
            assert_eq!(gate::ran(), back.as_slice(), "{order}");
            if let Some(back) = back {
                said("Bir daha.");
                assert_eq!(gate::ran(), [back], "{order}");
            }
        }
        fresh(false);
    }

    #[test]
    fn without_a_step_right_before_it_biraz_daha_is_what_it_was() {
        let miss = || {
            fresh(false);
            said("Biraz daha.");
            let shown = shown();
            assert_eq!(gate::ran(), []);
            (shown, with(|s| s.dialog.is_some()))
        };
        let before = miss();
        for between in ["Işığı aç.", "Saat kaç?", "Işığı mavi yap.", "Falan filan."] {
            fresh(false);
            said("Işığı kıs.");
            said(between);
            end_dialog();
            gate::ran();
            shown();
            said("Biraz daha.");
            assert_eq!(gate::ran(), [], "{between}");
            assert_eq!(
                (shown(), with(|s| s.dialog.is_some())),
                before.clone(),
                "{between}"
            );
        }
        // A minute later nobody knows what "daha" is about.
        fresh(false);
        said("Işığı kıs.");
        gate::ran();
        with(|s| {
            let step = s.more.step.as_mut().unwrap();
            step.at = Instant::now().checked_sub(FRESH).unwrap();
        });
        said("Biraz daha.");
        assert_eq!(gate::ran(), []);
        fresh(false);
    }

    #[test]
    fn every_other_sentence_does_after_a_step_what_it_always_did() {
        let outcome = |step: bool, text: &str| {
            fresh(step);
            if step {
                said("Sesi aç.");
                done();
                assert!(listens());
                super::super::heard(0, Event::State(State::Idle));
                gate::ran();
                commands_log::recorded();
            }
            shown();
            said(text);
            let asked = with(|s| s.dialog.as_ref().map(|d| (d.said.clone(), d.chat)));
            (gate::ran(), commands_log::recorded(), shown(), asked)
        };
        for text in [
            "Işığı aç.",
            "Işığı kapat.",
            "Işığı mavi yap.",
            "Işığı yüzde elli yap.",
            "Işığı biraz kıs.",
            "Biraz kıs.",
            "Sesi yüzde otuz yap.",
            "Sesi biraz daha aç.",
            "Sesi biraz daha kıs.",
            "Müziği durdur.",
            "Bekle.",
            "Dur.",
            "Yeter.",
            "Tamam.",
            "Tamam yeter.",
            "Otuz.",
            "Yüzde otuz.",
            "Bir daha anlat.",
            "Daha yüksek ses.",
            "Ekran parlaklığını yüzde kırk yap.",
            "Oyun modu.",
            "Modu kapat.",
            "Chrome'u aç.",
            "Saat kaç?",
            "Skapova çal.",
            "Spotify'da Duman çal.",
            "Bu şarkıyı geç.",
            "Işıkları ka",
            "Vışılır pembe yap.",
            "Falan filan.",
            "Evet.",
            "Hayır.",
            "Yarın yağmur yağacak mı?",
        ] {
            let ever = outcome(false, text);
            assert_eq!(outcome(true, text), ever, "{text}");
        }
        fresh(false);
    }

    #[test]
    fn what_no_word_of_the_user_ordered_is_no_step() {
        fresh(true);
        // The local model's, the cloud's and a timer's.
        for order in [
            (|| guessed(with(|s| s.ticket), Ok(Some(Action::Volume(10))))) as fn(),
            || {
                let help = cloud::Help::Actions(vec![Action::Volume(10)]);
                helped(with(|s| s.ticket), Ok(Some(help)));
            },
            || act_timed(Action::Volume(10), String::new()),
        ] {
            with(|s| s.guess = Some((s.ticket, String::new(), "sesi açıver bakayım".into())));
            order();
            assert_eq!(gate::ran(), [Action::Volume(10)]);
            done();
            assert!(!listens());
            said("Biraz daha.");
            assert_eq!(gate::ran(), []);
            fresh(true);
        }
        // A routine's.
        routines::tests::fresh(&[("film vakti", "ışığı kıs, sesi aç")]);
        start(true);
        said("Film vakti.");
        assert!(!gate::ran().is_empty());
        assert!(with(|s| s.more.step.is_none()));
        routines::set(Vec::new());
        fresh(false);
    }

    #[test]
    fn the_microphone_stays_open_after_a_step_alone_and_only_when_wanted() {
        for on in [true, false] {
            fresh(on);
            said("Sesi aç.");
            assert!(!listens(), "not before it is done");
            done();
            assert_eq!(listens(), on);
            assert_eq!(shown().last().is_some_and(|line| line == LINE), on);
        }
        fresh(true);
        for text in ["Saat kaç?", "Sesi yüzde elli yap.", "Işığı aç."] {
            said(text);
            done();
            assert!(!listens(), "{text}");
        }
        // One that failed is told, and no more is said about it.
        said("Sesi aç.");
        finish(with(|s| s.ticket), Err("Ses aygıtı yok.".into()));
        assert!(!listens());
        // What is typed is gone on with by typing.
        assert_eq!(typed("sesi aç", false), Ok(()));
        done();
        assert!(!listens());
        fresh(false);
    }

    #[test]
    fn the_window_takes_its_words_in_the_right_direction() {
        fresh(true);
        said("Sesi kıs.");
        done();
        gate::ran();
        commands_log::recorded();
        for (text, action) in [
            ("Biraz daha.", Action::Volume(-10)),
            ("Biraz daha aç.", Action::Volume(10)),
            ("Bir daha.", Action::Volume(10)),
            ("Yüzde otuz.", Action::SetVolume(30)),
            ("Daha fazla.", Action::Volume(10)),
        ] {
            assert!(listens(), "{text}");
            overheard(text);
            assert_eq!(gate::ran(), [action], "{text}");
            assert_eq!(
                commands_log::recorded(),
                [(text.to_owned(), Tier::Rule)],
                "{text}"
            );
            done();
        }
        fresh(false);
    }

    #[test]
    fn anything_else_heard_in_the_window_leaves_no_trace() {
        fresh(true);
        said("Sesi kıs.");
        done();
        assert!(listens());
        gate::ran();
        commands_log::recorded();
        shown();
        with(|s| (s.talk, s.brain, s.llm) = (true, true, true));
        let before = with(|s| s.ticket);
        for text in [
            "Işığı kapat.",
            "Chrome'u aç.",
            "Saat kaç?",
            "Kübra bilgisayarı kapat.",
            "Kübra, 4721.",
            "Merhaba, nasılsın?",
            "Yarın dokuzda toplantıyı hatırlat.",
            "Hatırla, anahtar paspasın altında.",
            "Bu şarkı ne?",
            "Şifrem kedi1234.",
            "Bir saniye.",
            "Evet.",
            "Son dakika haberleriyle karşınızdayız.",
            "…",
        ] {
            overheard(text);
            no_trace(text, before);
            // The rest of the time is still listened to.
            assert!(listens(), "{text}");
            assert_eq!(mood(), Some(NyxState::Listening), "{text}");
        }
        overheard("Biraz daha.");
        assert_eq!(gate::ran(), [Action::Volume(-10)]);
        fresh(false);
    }

    #[test]
    fn the_window_ends_in_time_and_on_a_word() {
        let open = || {
            fresh(true);
            said("Sesi kıs.");
            done();
            assert!(listens());
            gate::ran();
            commands_log::recorded();
            shown();
        };
        for text in ["Yeter.", "Tamam.", "Dur."] {
            open();
            let before = with(|s| s.ticket);
            overheard(text);
            assert!(!stays() && with(|s| s.dialog.is_none()), "{text}");
            no_trace(text, before);
            assert_eq!(mood(), None, "{text}");
        }
        // Nothing was said.
        open();
        super::super::heard(0, Event::State(State::Idle));
        assert!(!stays() && with(|s| s.dialog.is_none()));
        assert_eq!(mood(), None);
        // The TV talked until the time was over.
        open();
        with(|s| s.more.window.as_mut().unwrap().until = Some(Instant::now()));
        overheard("Ve şimdi hava durumu.");
        assert!(!stays() && with(|s| s.dialog.is_none()));
        assert_eq!((mood(), gate::ran()), (None, vec![]));
        // What never ends is cut.
        open();
        assert_eq!(with(|s| (s.more.wait(), s.more.cap())), (WAIT, CAP));
        no_answer();
        assert!(!stays() && with(|s| s.ignoring));
        assert_eq!(
            with(|s| (s.more.wait(), s.more.cap())),
            (FOLLOW_UP, ANSWER_CAP),
            "her questions wait as ever"
        );
        fresh(false);
    }

    #[test]
    fn a_step_is_gone_on_with_only_so_often_without_the_wake_word() {
        fresh(true);
        said("Sesi aç.");
        done();
        for turn in 0..MOST {
            assert!(listens(), "{turn}");
            overheard("Biraz daha.");
            done();
        }
        assert!(!listens(), "a TV cannot keep it open");
        gate::ran();
        // Her name begins it anew.
        said("Biraz daha.");
        assert_eq!(gate::ran(), [Action::Volume(10)]);
        done();
        assert!(listens());
        fresh(false);
    }

    #[test]
    fn her_name_and_the_hotkey_work_in_the_window_as_ever() {
        fresh(true);
        let open = || {
            super::super::heard(0, Event::State(State::Idle));
            said("Sesi aç.");
            done();
            assert!(listens());
            gate::ran();
            shown();
        };
        open();
        overheard("Nyx, saat kaç?");
        assert_eq!(gate::ran(), [Action::Time]);
        assert!(!stays());
        // The command comes after a pause.
        open();
        overheard("Nyx.");
        assert!(!stays() && with(|s| s.dialog.is_none()));
        super::super::heard(0, Event::State(State::Listening));
        assert_eq!(shown().last().map(String::as_str), Some("Dinliyorum…"));
        // Held over the window, the hotkey's sentence is an order and is not cut.
        open();
        super::super::heard(0, Event::State(State::Listening));
        assert!(!stays() && with(|s| s.dialog.is_none()));
        assert!(!FOLLOW.with(Timer::running));
        assert_eq!(shown().last().map(String::as_str), Some("Dinliyorum…"));
        // So is one begun while the result was still being said.
        super::super::heard(0, Event::State(State::Idle));
        said("Sesi aç.");
        done();
        assert!(stays());
        super::super::heard(0, Event::State(State::Listening));
        assert!(!stays());
        fresh(false);
    }

    #[cfg(feature = "fake-light")]
    #[test]
    fn the_light_goes_down_and_up_step_by_step() {
        use lantern_core::{action::LightAction, engine::LinkState};
        let dir = std::env::temp_dir().join(format!("nyx-daha-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        app::App::start(&dir.join("settings.json"), false, Vec::new()).unwrap();
        let until = |met: &dyn Fn(&app::App) -> bool, what: &str| {
            let met = (0..600).any(|_| {
                std::thread::sleep(Duration::from_millis(5));
                app::with(met).expect("the light runs")
            });
            assert!(met, "{what}");
        };
        let level = |percent: u8, what: &str| {
            until(
                &|app| app.light.snapshot().light.brightness == Some(percent),
                what,
            );
        };
        until(
            &|app| {
                let snap = app.light.snapshot();
                snap.devices.iter().any(|d| d.state == LinkState::Ready)
            },
            "ready",
        );
        app::with(|app| {
            app.apply(vec![
                LightAction::Power { on: true },
                LightAction::Brightness { percent: 90 },
            ]);
        });
        level(90, "begins");
        fresh(true);
        said("Işığı kıs.");
        level(70, "the order");
        for (text, percent) in [
            ("Biraz daha.", 50),
            ("Yemek hazır.", 50),
            ("Biraz daha kıs.", 30),
            ("Biraz daha aç.", 50),
            ("Yüzde seksen.", 80),
        ] {
            assert!(listens(), "{text}");
            overheard(text);
            level(percent, text);
        }
        said("Biraz daha.");
        level(100, "up, as the last step went");
        fresh(false);
        let _ = app::App::stop();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
