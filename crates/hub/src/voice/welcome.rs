//! The welcome of a first run, held as a conversation: Nyx asks, the user answers by voice or
//! typing, and nothing of it is kept until the confirmation card is agreed to. An answer is read
//! by the model on this computer; without it, or when it finds nothing to say, by agy if the user
//! chose it for cloud help, and else by the rules of [`crate::welcome`].

use std::{
    cell::{Cell, RefCell},
    thread,
};

use nyx_light::ui::{Welcome, WelcomeLine, WelcomeRow};
use slint::{ComponentHandle, ModelRc, VecModel};

use super::*;
use crate::welcome::{self, Input, Learned, Session, Topic};

/// The lines the page shows; the older ones scroll away.
const SHOWN_LINES: usize = 6;
/// Left unanswered this long, what is said is no longer taken for the welcome.
const QUIET: Duration = Duration::from_secs(10 * 60);
/// How long agy gets to read an answer.
const CLOUD_LIMIT: Duration = Duration::from_secs(20);
/// Marks the question that is open as the welcome's, in [`Dialog::said`].
pub(super) const ASKED: &str = "\u{0}karşılama";

/// An answer a model is reading.
struct Reading {
    ticket: u64,
    text: String,
    asked: Option<Topic>,
}

struct Live {
    session: Session,
    /// What was said, Nyx's lines marked.
    lines: Vec<(bool, String)>,
    reading: Option<Reading>,
    saving: bool,
    note: String,
    touched: Instant,
}

thread_local! {
    static LIVE: RefCell<Option<Live>> = const { RefCell::new(None) };
    /// The user has not been through the welcome yet.
    static DUE: Cell<bool> = const { Cell::new(false) };
}

/// Whether to offer the welcome once the window is there; set as the settings are read.
pub(super) fn set_due(due: bool) {
    DUE.set(due);
}

fn live<R>(f: impl FnOnce(&mut Live) -> R) -> Option<R> {
    LIVE.with_borrow_mut(|live| live.as_mut().map(f))
}

pub fn active() -> bool {
    LIVE.with_borrow(Option::is_some)
}

/// The window came up: the first run's welcome begins in it.
pub fn window_opened() {
    if DUE.replace(false) {
        begin();
    } else {
        refresh();
    }
}

/// Starts the welcome anew, from the settings or on the first run.
pub fn begin() {
    DUE.set(false);
    LIVE.set(Some(Live {
        session: Session::new(),
        lines: Vec::new(),
        reading: None,
        saving: false,
        note: String::new(),
        touched: Instant::now(),
    }));
    crate::speech::stop();
    with(|s| s.typed = false);
    say(welcome::INTRO);
}

/// The window was closed in the middle: nothing is kept, and it is offered again.
pub fn closed() {
    if LIVE.take().is_some() {
        leave_question();
        DUE.set(with(|s| s.prefs.clone()).is_some_and(|path| !HubPrefs::load(&path).welcomed));
    }
}

/// Takes a sentence said or typed while the welcome is on; `false` for one that is none of its
/// business, such as a plain command.
pub(super) fn take(text: &str) -> bool {
    let Some((card, fresh)) = live(|l| (l.session.card, l.touched.elapsed() < QUIET)) else {
        return false;
    };
    if !fresh || approving() || memory::parse(text).is_some() {
        return false;
    }
    let command = welcome::input(text, card) == Input::Answer
        && welcome::by_rules(None, text).is_empty()
        && matches!(rules(text).1, Some(Ok(_)));
    if command {
        return false;
    }
    island::said(text);
    answer(text);
    true
}

/// A sentence typed into the page itself.
pub fn typed(text: &str) {
    let text = text.trim();
    if text.is_empty() || !active() {
        return;
    }
    let text: String = text.chars().take(MAX_TYPED).collect();
    drop_listen();
    crate::speech::stop();
    with(|s| s.typed = true);
    leave_question();
    answer(&text);
}

/// The page's microphone button.
pub fn listen() {
    if !active() {
        return;
    }
    crate::speech::stop();
    leave_question();
    with(|s| s.typed = false);
    if let Some(why) = deaf() {
        return note(why);
    }
    open_question();
    show(NyxState::Listening, "Dinliyorum…", false);
    wait_for_question(SPEECH_CAP, None);
}

fn open_question() {
    with(|s| s.dialog = next_dialog(None, ASKED));
}

/// Ends the listen for an answer to the welcome, and no other question.
fn leave_question() {
    if with(|s| s.dialog.as_ref().is_some_and(|d| d.said == ASKED)) {
        end_dialog();
    }
}

/// Nyx's next line: on the page, on the island and aloud, and then she listens if she can.
fn say(line: &str) {
    let shown = live(|l| push(l, true, line));
    refresh();
    if shown.is_none() || kubra_waits() || approving() {
        return;
    }
    if deaf().is_some() {
        return show(NyxState::Happy, line, true);
    }
    open_question();
    show_question(line);
    crate::speech::say(line);
    wait_for_question(0, None);
}

fn push(live: &mut Live, nyx: bool, line: &str) {
    live.lines.push((nyx, line.to_owned()));
    let extra = live.lines.len().saturating_sub(SHOWN_LINES);
    live.lines.drain(..extra);
}

fn note(line: &str) {
    live(|l| line.clone_into(&mut l.note));
    refresh();
}

fn answer(text: &str) {
    // A second sentence before the model is done with the first: the rules read the first.
    if let Some(Some(before)) = live(|l| l.reading.take()) {
        talk::cancel();
        understood(welcome::by_rules(before.asked, &before.text));
    }
    let Some((card, asked, saving)) = live(|l| {
        l.touched = Instant::now();
        l.note.clear();
        let shown = if nyx_memory::looks_secret(text) {
            "…"
        } else {
            text
        };
        push(l, false, shown);
        (l.session.card, l.session.asked, l.saving)
    }) else {
        return;
    };
    if saving {
        return;
    }
    if nyx_memory::looks_secret(text) {
        return say(welcome::SECRET);
    }
    match welcome::input(text, card) {
        Input::Skip => skip(),
        Input::Discard => skip(),
        Input::Confirm => confirm(),
        Input::Wrong => say(welcome::WRONG),
        Input::Features => {
            let question = live(|l| l.session.asked.map(|topic| l.session.question(topic)));
            let question = question.flatten().unwrap_or_default();
            say(format!("{} {question}", welcome::FEATURES).trim());
        }
        Input::Pass => {
            live(|l| l.session.answered());
            advance();
        }
        Input::Finish => {
            live(|l| l.session.finish());
            advance();
        }
        Input::Answer => read(text, asked),
    }
}

fn advance() {
    let Some((line, empty)) = live(|l| {
        let line = l.session.advance();
        (line, l.session.card && l.session.learned.is_empty())
    }) else {
        return;
    };
    if empty {
        finish(&line);
    } else {
        say(&line);
    }
}

/// Has a model read `text`; without one the rules do it at once.
fn read(text: &str, asked: Option<Topic>) {
    let ticket = with(|s| {
        s.ticket += 1;
        s.ticket
    });
    live(|l| {
        l.reading = Some(Reading {
            ticket,
            text: text.to_owned(),
            asked,
        });
    });
    let gpu = !island::covered_now() && !game_playing();
    let local = with(|s| s.talk && s.brain) && gpu;
    if local && talk::extract(&welcome::local_body(asked, text), gpu, ticket) {
        put(NyxState::Thinking, "Düşünüyorum…", false);
        return refresh();
    }
    ask_agy(ticket);
}

/// The answer of `ticket` goes to agy, if the user chose it and it is signed in; else to the
/// rules.
fn ask_agy(ticket: u64) {
    let Some((asked, text)) = reading(ticket) else {
        return;
    };
    let provider = with(|s| s.cloud);
    let allowed = provider == cloud::Provider::Agy && cloud_on();
    let prompt = welcome::cloud_prompt(asked, &text);
    let spawned = allowed
        && crate::gate::pass("cloud").is_ok()
        && thread::Builder::new()
            .name("nyx-welcome".into())
            .spawn(move || {
                let schema = welcome::schema();
                let reply = cloud::call(provider, &schema, prompt, CLOUD_LIMIT, || false);
                let _ = slint::invoke_from_event_loop(move || {
                    done(ticket, reply.ok().flatten().as_ref());
                });
            })
            .is_ok();
    if spawned {
        put(NyxState::Thinking, "Düşünüyorum…", false);
        return refresh();
    }
    done(ticket, None);
}

fn reading(ticket: u64) -> Option<(Option<Topic>, String)> {
    live(|l| {
        let reading = l.reading.as_ref().filter(|r| r.ticket == ticket)?;
        Some((reading.asked, reading.text.clone()))
    })
    .flatten()
}

/// What the local model made of the answer of `ticket`; `true` when it was the welcome's.
pub(super) fn talked(ticket: u64, said: &Said) -> bool {
    if reading(ticket).is_none() {
        return false;
    }
    let value = match said {
        Said::Loading | Said::Sentence(_) => return true,
        Said::Extracted(Some(reply)) => serde_json::from_str::<serde_json::Value>(reply).ok(),
        _ => None,
    };
    match value {
        Some(value) if value.is_object() => done(ticket, Some(&value)),
        _ => ask_agy(ticket),
    }
    true
}

/// The reading of `ticket` is over; a stale one is dropped.
fn done(ticket: u64, value: Option<&serde_json::Value>) {
    let Some((asked, text)) = reading(ticket) else {
        return;
    };
    live(|l| l.reading = None);
    understood(match value {
        Some(value) => welcome::combine(asked, value, &text),
        None => welcome::by_rules(asked, &text),
    });
}

fn understood(learned: Learned) {
    let Some(card) = live(|l| l.session.card) else {
        return;
    };
    if learned.is_empty() {
        let again = live(|l| l.session.asked.map(|topic| l.session.question(topic))).flatten();
        let line = format!("{} {}", welcome::LOST, again.unwrap_or_default());
        return say(line.trim());
    }
    live(|l| l.session.learned.merge(learned));
    if card {
        say(welcome::CARD);
    } else {
        advance();
    }
}

/// Takes one line off the card.
pub fn remove(at: i32) {
    if let Ok(at) = usize::try_from(at) {
        live(|l| {
            if !l.saving {
                l.session.learned.remove(at);
                l.touched = Instant::now();
            }
        });
        refresh();
    }
}

/// The user put the whole welcome off, or threw the card away: nothing of it is kept.
pub fn skip() {
    if !active() {
        return;
    }
    if let Err(e) = island::write(|prefs| prefs.welcomed = true) {
        noted(format!("Karşılama kaydedilemedi ({e})."));
    }
    finish(welcome::NOTHING);
}

/// Ends the welcome with a last line.
fn finish(line: &str) {
    talk::cancel();
    leave_question();
    LIVE.set(None);
    refresh();
    show(NyxState::Happy, line, true);
}

/// The routines with the card's added, and why any of those could not be.
fn with_routines(learned: &Learned) -> (Vec<routines::Routine>, Vec<String>) {
    let mut all = routines::all();
    let mut refused = Vec::new();
    for (phrase, commands) in &learned.routines {
        let mut next = all.clone();
        next.retain(|r| nyx_intent::normalize(&r.phrase) != nyx_intent::normalize(phrase));
        match routines::add(&mut next, phrase, commands) {
            Ok(()) => all = next,
            Err(why) => refused.push(format!("Rutin kurulamaz: {why}")),
        }
    }
    (all, refused)
}

/// The user agreed to the card: now, and only now, it is kept.
pub fn confirm() {
    let Some(learned) = live(|l| {
        let ready = l.session.card && !l.saving && !l.session.learned.is_empty();
        ready.then(|| {
            l.saving = true;
            l.session.learned.clone()
        })
    })
    .flatten() else {
        return;
    };
    leave_question();
    let facts = learned.facts();
    if facts.is_empty() {
        return kept(&learned, Ok(()));
    }
    if !memory::on() {
        set_memory(true);
    }
    memory::keep_all(facts, move |result| kept(&learned, result));
}

fn kept(learned: &Learned, result: Result<(), String>) {
    if !active() {
        return;
    }
    let result = result.and_then(|()| {
        let (all, _) = with_routines(learned);
        island::write(|prefs| {
            prefs.routines = all.clone();
            prefs.welcomed = true;
        })
        .map_err(|e| format!("Ayarlar kaydedilemedi ({e})."))?;
        routines::set(all);
        Ok(())
    });
    match result {
        Ok(()) => finish(welcome::SAVED),
        Err(why) => {
            live(|l| l.saving = false);
            note(&why);
            show(NyxState::Error, &why, true);
        }
    }
}

/// Puts the welcome as it is on the window, if there is one.
pub fn refresh() {
    let Some(window) = crate::shell::window() else {
        return;
    };
    let page = window.global::<Welcome>();
    let shown = LIVE.with_borrow(|live| {
        live.as_ref().map(|l| {
            let lines: Vec<WelcomeLine> = l
                .lines
                .iter()
                .map(|(nyx, text)| WelcomeLine {
                    nyx: *nyx,
                    text: text.into(),
                })
                .collect();
            let rows: Vec<WelcomeRow> = l
                .session
                .learned
                .rows()
                .into_iter()
                .map(|(label, value)| WelcomeRow {
                    label: label.into(),
                    value: value.into(),
                })
                .collect();
            let mut notes: Vec<String> = Vec::new();
            if l.session.card {
                notes = with_routines(&l.session.learned).1;
                if !memory::on() && !l.session.learned.facts().is_empty() {
                    notes.push("Kaydedince hafıza açılır.".into());
                }
            }
            if !l.note.is_empty() {
                notes.push(l.note.clone());
            }
            (lines, rows, l.session.card, l.reading.is_some(), notes)
        })
    });
    page.set_open(shown.is_some());
    let (lines, rows, card, busy, notes) = shown.unwrap_or_default();
    page.set_lines(ModelRc::new(VecModel::from(lines)));
    page.set_rows(ModelRc::new(VecModel::from(rows)));
    page.set_card(card);
    page.set_busy(busy);
    page.set_note(notes.join("\n").into());
    page.set_cloud(with(|s| s.cloud) == cloud::Provider::Agy);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said() -> String {
        live(|l| l.lines.last().map(|(_, text)| text.clone()))
            .flatten()
            .unwrap_or_default()
    }

    fn card() -> bool {
        live(|l| l.session.card).unwrap_or_default()
    }

    /// The whole talk without any model: the rules read, the card shows, and only "kaydet" keeps.
    #[test]
    fn nothing_is_kept_before_the_card_is_agreed_to() {
        memory::set_on(false);
        routines::set(Vec::new());
        begin();
        assert_eq!(said(), welcome::INTRO);
        for text in [
            "Kadir",
            "kısa ve şakacı konuş",
            "yok",
            "yüzme ve satranç",
            "eve geldim deyince ışığı aç",
        ] {
            assert!(take(text), "{text}");
        }
        assert!(card(), "{}", said());
        assert!(!memory::on() && routines::all().is_empty());
        assert!(memory::notes("Adım Kadir").is_empty());
        remove(2);
        assert!(take("kaydet"));
        assert!(!active());
        assert!(memory::on());
        let kept = |query: &str| memory::notes(query).join(" ");
        assert!(kept("Adım").contains("Adım: Kadir"));
        assert!(kept("Hobilerim").contains("satranç") && !kept("Hobilerim").contains("yüzme"));
        assert_eq!(routines::all().len(), 1);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        memory::with_profile("selam", move |profile, _| tx.send(profile).unwrap());
        assert_eq!(rx.try_recv().unwrap().len(), 3);
        memory::forget_all();
        memory::set_on(false);
        routines::set(Vec::new());
    }

    #[test]
    fn a_skipped_welcome_keeps_nothing_and_takes_nothing_more() {
        memory::set_on(false);
        begin();
        assert!(take("adım Kadir"));
        assert!(take("atla"));
        assert!(!active() && !memory::on());
        assert!(!take("adım Kadir"));
    }

    #[test]
    fn a_plain_command_and_a_secret_are_not_answers() {
        begin();
        assert!(!take("ışığı kapat"));
        assert!(!take("unut adım"));
        assert!(take("şifrem kedi1234"));
        assert_eq!(said(), welcome::SECRET);
        assert!(live(|l| l.session.learned.is_empty()).unwrap());
        closed();
        assert!(!active());
    }
}
