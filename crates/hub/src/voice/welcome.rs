//! The welcome of a first run, held as a conversation: Nyx asks, the user answers by voice or
//! typing, and nothing of it is kept until the confirmation card is agreed to. An answer is read
//! by the model on this computer; without it, or when it finds nothing to say, by agy if the user
//! chose it for cloud help, and else by the rules of [`crate::welcome`].

use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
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
    /// Set once nobody waits for it any more, which ends agy.
    over: Arc<AtomicBool>,
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Release);
    }
}

struct Live {
    session: Session,
    /// What was said, Nyx's lines marked.
    lines: Vec<(bool, String)>,
    reading: Option<Reading>,
    saving: bool,
    note: String,
    /// The user stopped her while she read an answer: her next line is only shown.
    hushed: bool,
    /// The user has been through the welcome before.
    again: bool,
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
    let again = with(|s| s.prefs.clone()).is_some_and(|path| HubPrefs::load(&path).welcomed);
    LIVE.set(Some(Live {
        session: Session::new(),
        lines: Vec::new(),
        reading: None,
        saving: false,
        note: String::new(),
        hushed: false,
        again,
        touched: Instant::now(),
    }));
    crate::speech::stop();
    with(|s| s.typed = false);
    say(welcome::INTRO);
}

/// The window was closed in the middle: nothing is kept, and it is offered again.
pub fn closed() {
    if let Some(live) = LIVE.take() {
        if live.reading.is_some() {
            talk::cancel();
        }
        if asking() {
            // Else what is said next is taken for an ordinary sentence.
            drop_listen();
            end_dialog();
            crate::speech::stop();
            show(NyxState::Idle, "", false);
        }
        DUE.set(with(|s| s.prefs.clone()).is_some_and(|path| !HubPrefs::load(&path).welcomed));
    }
}

/// Whether what is said or typed now is first of all an answer of the welcome.
pub(super) fn waits() -> bool {
    live(|l| l.touched.elapsed() < QUIET) == Some(true) && !approving()
}

/// Takes a sentence said or typed while the welcome is on; `false` for one that is none of its
/// business, such as a plain command.
pub(super) fn take(text: &str) -> bool {
    let Some(card) = live(|l| l.session.card) else {
        return false;
    };
    if !waits() || memory::parse(text).is_some() {
        return false;
    }
    let request = welcome::input(text, card) == Input::Answer
        && welcome::by_rules(None, text).is_empty()
        && !secret(text)
        && requests(text);
    if request {
        return false;
    }
    island::said(text);
    answer(text);
    true
}

/// Whether `text` surely wants something done or told, whatever she asked.
fn requests(text: &str) -> bool {
    let timer = || {
        nyx_intent::fold(text)
            .split_whitespace()
            .any(|word| word.starts_with("zamanlayici"))
            && talk::ordered(text)
    };
    routines::has(text)
        || orders(text)
        || crate::ledger::asked(text)
        || agenda::parse(text).is_some_and(|wish| wish.sure())
        || timer()
}

/// Whether `text` holds a password, which is neither kept nor shown.
fn secret(text: &str) -> bool {
    nyx_memory::looks_secret(text) || nyx_clip::holds_key(text) || crate::extras::password(text)
}

/// Whether `text` tells of the user's own life, or has a number as long as a phone's: no model
/// outside gets it. [`talk::stays`] would keep every answer, as none of them asks for anything.
fn stays(text: &str) -> bool {
    let digits = text.chars().filter(char::is_ascii_digit).count();
    nyx_talk::secret(text) || nyx_talk::life(text) || digits >= 7
}

/// What was heard or typed as the answer to her question. A TV may have said it, so what is no
/// answer does only what needs no wake word.
pub(super) fn heard(text: &str) {
    if small::repeats_question(text) && small::again(text) || why::overheard(text) {
        return;
    }
    let text = text.trim();
    if with(|s| s.typed) {
        return respond(text, Trigger::Hotkey);
    }
    // Her name does what the wake word does.
    if let Some(rest) = named(text) {
        return by_name(rest);
    }
    end_dialog();
    talk::cancel();
    if !text.chars().any(char::is_alphanumeric) {
        return show(NyxState::Error, "Seni duyamadım.", true);
    }
    if take(text) {
        return;
    }
    with(|s| s.window = Some(true));
    if !in_window(text) {
        show(NyxState::Error, NEEDS_NAME, true);
    }
}

/// A sentence typed into the page itself; `false` when it stays in the field.
pub fn typed(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() || !active() {
        return false;
    }
    // It may be Kübra's code, which must not stand on the screen.
    if kubra_waits() {
        note(TYPED_WAITS);
        return true;
    }
    if text.chars().count() > MAX_TYPED {
        note(TYPED_LONG);
        return false;
    }
    drop_listen();
    crate::speech::stop();
    with(|s| s.typed = true);
    leave_question();
    if !why::heard(text) {
        why::aside(|| answer(text));
    }
    true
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

/// Whatever else was listened for would take the answer.
fn open_question() {
    end_dictation();
    end_dialog();
    with(|s| {
        s.choice = None;
        s.dialog = next_dialog(None, ASKED);
    });
}

fn asking() -> bool {
    with(|s| s.dialog.as_ref().is_some_and(|d| d.said == ASKED))
}

/// Ends the question of the welcome, and no other.
fn leave_question() {
    if asking() {
        end_dialog();
    }
}

/// Before a button has her speak: an open microphone would take her words for the user's.
fn unhear() {
    if !kubra_waits() {
        drop_listen();
    }
}

/// Nyx's next line: on the page, on the island and aloud, and then she listens if she can.
fn say(line: &str) {
    let quiet = live(|l| {
        push(l, true, line);
        std::mem::take(&mut l.hushed)
    });
    refresh();
    if quiet != Some(false) || kubra_waits() || approving() {
        return;
    }
    if deaf().is_some() {
        return why::aside(|| show(NyxState::Happy, line, true));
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

/// How many answers of the user the page shows.
#[cfg(test)]
pub(super) fn heard_lines() -> usize {
    live(|l| l.lines.iter().filter(|(nyx, _)| !nyx).count()).unwrap_or_default()
}

fn note(line: &str) {
    live(|l| line.clone_into(&mut l.note));
    refresh();
}

fn answer(text: &str) {
    // A second sentence before the model is done with the first: the rules read the first.
    let before = live(|l| l.reading.take()).flatten();
    let changed = before.is_some();
    if let Some(before) = before {
        talk::cancel();
        understood(welcome::by_rules(before.asked, &before.text));
    }
    let secret = secret(text);
    let Some((card, asked, saving)) = live(|l| {
        l.touched = Instant::now();
        l.note.clear();
        let shown = if secret { "…" } else { text };
        push(l, false, shown);
        (l.session.card, l.session.asked, l.saving)
    }) else {
        return;
    };
    if saving {
        return;
    }
    if secret {
        return say(welcome::SECRET);
    }
    match welcome::input(text, card) {
        Input::Skip | Input::Discard => put_off(),
        // What the first one put on the card was not seen yet; it was just shown.
        Input::Confirm if changed => {}
        Input::Confirm => agree(),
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

/// Has a model read `text`: the one on this computer, or agy when that is not there. While it is
/// only switched off or a game has the graphics card, the rules do it at once.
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
            over: Arc::default(),
        });
    });
    let gpu = !island::covered_now() && !game_playing();
    let (on, there) = with(|s| (s.talk, s.brain));
    if !on || !gpu {
        return done(ticket, None);
    }
    if !there {
        return ask_agy(ticket);
    }
    if talk::extract(&welcome::local_body(asked, text), gpu, ticket) {
        put(NyxState::Thinking, "Düşünüyorum…", false);
        return refresh();
    }
    done(ticket, None);
}

/// The answer of `ticket` goes to agy, if the user chose it and it is signed in; else to the
/// rules.
fn ask_agy(ticket: u64) {
    let Some((asked, text)) = reading(ticket) else {
        return;
    };
    let over = live(|l| l.reading.as_ref().map(|r| r.over.clone()))
        .flatten()
        .unwrap_or_default();
    let provider = with(|s| s.cloud);
    let allowed = provider == cloud::Provider::Agy && cloud_on() && !stays(&text);
    let prompt = welcome::cloud_prompt(asked, &text);
    let spawned = allowed
        && crate::gate::pass("cloud").is_ok()
        && thread::Builder::new()
            .name("nyx-welcome".into())
            .spawn(move || {
                let schema = welcome::schema();
                let over = || over.load(Ordering::Acquire);
                let reply = cloud::call(provider, &schema, prompt, CLOUD_LIMIT, over);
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
        // Stopped by the user or for a newer sentence: that is no reason to send it out.
        Said::Cancelled => {
            live(|l| l.hushed = true);
            done(ticket, None);
            let hears = with(|s| matches!(s.heard, Some(State::Listening | State::Processing)));
            if mood() == Some(NyxState::Thinking) && !hears {
                show(NyxState::Idle, "", false);
            }
            return true;
        }
        Said::Extracted(reply) => reply
            .as_deref()
            .and_then(|reply| serde_json::from_str::<serde_json::Value>(reply).ok()),
        // It could not read now, which is not that it did not understand.
        _ => {
            done(ticket, None);
            return true;
        }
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
    live(|l| {
        if !l.session.learned.merge(learned) {
            welcome::FULL.clone_into(&mut l.note);
        }
    });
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

/// The button that puts the welcome off or throws the card away.
pub fn skip() {
    // What is being saved is kept.
    if live(|l| l.saving) == Some(false) {
        unhear();
        put_off();
    }
}

/// The user put the whole welcome off, or threw the card away: nothing of it is kept.
fn put_off() {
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

/// The card's "Kaydet" button.
pub fn confirm() {
    if active() {
        unhear();
        agree();
    }
}

/// The user agreed to the card: now, and only now, it is kept.
fn agree() {
    let Some(learned) = live(|l| {
        let ready = l.session.card && !l.saving && l.reading.is_none();
        ready.then(|| l.session.learned.clone())
    })
    .flatten() else {
        return;
    };
    // Every line was taken off.
    if learned.is_empty() {
        return put_off();
    }
    leave_question();
    let (all, refused) = with_routines(&learned);
    let facts = learned.facts();
    if facts.is_empty() && refused.len() == learned.routines.len() {
        return say(&refused.join(" "));
    }
    let before = routines::all();
    let again = live(|l| l.again).unwrap_or_default();
    let turn_on = !facts.is_empty() && !memory::on();
    // First, and in one write: if it fails, nothing is kept.
    let written = island::write(|prefs| {
        prefs.routines = all.clone();
        prefs.memory |= turn_on;
        prefs.welcomed = true;
    });
    if let Err(e) = written {
        return failed(&format!("Ayarlar kaydedilemedi ({e})."));
    }
    keep_choices(all, turn_on || memory::on());
    let line = if refused.is_empty() {
        welcome::SAVED.to_owned()
    } else {
        format!("Kaydettim, ama eksik kaldı. {}", refused.join(" "))
    };
    if facts.is_empty() {
        return finish(&line);
    }
    live(|l| l.saving = true);
    memory::keep_all(facts, move |result| match result {
        // Closed meanwhile, there is nobody to tell.
        Ok(()) if live(|l| l.saving) == Some(true) => finish(&line),
        Ok(()) => {}
        Err(why) => {
            live(|l| l.saving = false);
            let undone = island::write(|prefs| {
                prefs.routines = before.clone();
                prefs.memory &= !turn_on;
                prefs.welcomed = again;
            });
            keep_choices(before, memory::on() && !turn_on);
            failed(&match undone {
                Ok(()) => why,
                Err(e) => format!("{why} Ayarlar da geri alınamadı ({e})."),
            });
        }
    });
}

/// Uses what was written for the next start.
fn keep_choices(all: Vec<routines::Routine>, memory: bool) {
    routines::set(all);
    memory::set_on(memory);
    crate::shell::routines_changed();
    crate::shell::voice_changed();
}

/// The card stays, with why it was not kept.
fn failed(why: &str) {
    note(why);
    show(NyxState::Error, why, true);
}

/// What the user should know before the card is kept.
fn warnings(live: &Live) -> Vec<String> {
    let learned = &live.session.learned;
    let mut notes = with_routines(learned).1;
    let had = routines::all();
    for (phrase, _) in &learned.routines {
        if had
            .iter()
            .any(|r| nyx_intent::normalize(&r.phrase) == nyx_intent::normalize(phrase))
        {
            notes.push(format!("«{phrase}» için kurduğun rutinin yerine bu geçer."));
        }
    }
    if learned.facts().is_empty() {
        return notes;
    }
    if live.again || memory::on() {
        notes.push("Aynı başlıkta daha önce anlattıklarının yerine bunlar geçer.".into());
    }
    if !memory::on() {
        notes.push(
            "Kaydedince hafıza açılır: bundan sonra söylediklerin ve yanıtlarım da bu \
bilgisayarda saklanır. Bulut yardımı açıksa ilgili birkaç not cümlenle birlikte gönderilir."
                .into(),
        );
    }
    notes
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
                notes = warnings(l);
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
    use super::{
        super::tests::{HEARS, SHOWN},
        *,
    };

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
            "Deniz",
            "kısa ve şakacı konuş",
            "yok",
            "yüzme ve satranç",
            "eve geldim deyince ışığı aç",
        ] {
            assert!(take(text), "{text}");
        }
        assert!(card(), "{}", said());
        assert!(!memory::on() && routines::all().is_empty());
        assert!(memory::notes("Adım Deniz").is_empty());
        remove(2);
        assert!(take("kaydet"));
        assert!(!active());
        assert!(memory::on());
        let kept = |query: &str| memory::notes(query).join(" ");
        assert!(kept("Adım").contains("Adım: Deniz"));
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
        assert!(take("adım Deniz"));
        assert!(take("atla"));
        assert!(!active() && !memory::on());
        assert!(!take("adım Deniz"));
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

    /// The hub's talk, which shows what was said, holds nothing of the welcome, skipped or not.
    #[test]
    fn the_talk_of_the_hub_holds_nothing_of_the_welcome() {
        island::said("saat kaç");
        begin();
        assert!(take("adım Deniz"));
        assert!(take("ev ağının şifresi mavi balina"));
        assert_eq!(said(), welcome::SECRET);
        assert!(take("atla"));
        assert_eq!(crate::home::told(), ["saat kaç"]);
        island::said("ışığı aç");
        assert_eq!(crate::home::told(), ["saat kaç", "ışığı aç"]);
    }

    /// An answer under way to the model of this computer, with agy chosen and signed in; how
    /// often agy is started once `said` is what came of it.
    fn sent_after(asked: Topic, text: &str, said: &Said) -> usize {
        cloud::fake();
        with(|s| s.cloud = cloud::Provider::Agy);
        begin();
        live(|l| {
            l.session.asked = Some(asked);
            l.reading = Some(Reading {
                ticket: 7,
                text: text.to_owned(),
                asked: Some(asked),
                over: Arc::default(),
            });
        });
        crate::gate::held();
        assert!(talked(7, said));
        let held = crate::gate::held();
        held.iter().filter(|what| *what == "cloud").count()
    }

    #[test]
    fn only_what_was_not_understood_goes_to_agy() {
        let text = "biraz ciddi, biraz şakacı";
        let manner = || live(|l| l.session.learned.personality.clone()).flatten();
        let lost = Said::Extracted(None);
        assert_eq!(sent_after(Topic::Personality, text, &lost), 1);
        // "Dur", the microphone button or a command stops the model: nothing goes out for that,
        // and she says nothing more of it.
        SHOWN.take();
        assert_eq!(sent_after(Topic::Personality, text, &Said::Cancelled), 0);
        assert_eq!(manner().as_deref(), Some(text));
        assert_eq!(SHOWN.take(), [welcome::INTRO], "only that of the start");
        // Somebody's illness stays here, as in any other sentence.
        let text = "annem kanser, her akşam ilacını veririm";
        assert_eq!(sent_after(Topic::Routines, text, &lost), 0);
        let habits = live(|l| l.session.learned.habits.clone()).unwrap();
        assert_eq!(habits, [text]);
        // Nor does anything else of the user's own life go out.
        for text in [
            "astımım var, her sabah ilacımı alırım",
            "her gün insülin vuruyorum",
            "alkol bağımlısıyım",
            "evim Moda Mahallesi Bahar Sokak 5",
            "tc kimlik numaram 12345678901",
            "her ay kiramı yatırırım",
            "telefonum 0532 123 45 67",
            "0532 123 45 67",
            "+90 (532) 123-45-67",
        ] {
            assert_eq!(sent_after(Topic::Routines, text, &lost), 0, "{text}");
        }
        // Not ready or broken is not "not understood".
        let text = "biraz ciddi, biraz şakacı";
        for said in [Said::NotReady(""), Said::Failed(String::new())] {
            assert_eq!(sent_after(Topic::Personality, text, &said), 0);
            assert_eq!(manner().as_deref(), Some(text));
        }
        LIVE.set(None);
        with(|s| *s = Speech::default());
    }

    #[test]
    fn a_card_nobody_has_seen_is_not_agreed_to() {
        let pending = Said::Loading;
        sent_after(Topic::Routines, "sabahları koşarım", &pending);
        live(|l| {
            l.session.finish();
            l.session.learned.name = Some("Deniz".into());
        });
        // Said while the last answer is still being read.
        assert!(take("tamam"));
        assert!(active() && card() && !memory::on());
        // A button does no more while the card may still change.
        live(|l| {
            l.reading = Some(Reading {
                ticket: 8,
                text: "adım Ahmet".into(),
                asked: None,
                over: Arc::default(),
            });
        });
        confirm();
        assert!(active() && !memory::on());
        LIVE.set(None);
        with(|s| *s = Speech::default());
    }

    /// Choices in a file of their own, with the island off.
    fn with_prefs(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hub.json");
        let prefs = HubPrefs {
            island: false,
            welcomed: false,
            ..HubPrefs::default()
        };
        prefs.save(&path).unwrap();
        island::start(path.clone());
        path
    }

    /// Nothing of the card is there if the choices cannot be written, and the memory stays off.
    #[test]
    fn a_card_that_cannot_be_written_keeps_nothing() {
        let path = with_prefs("welcome-unwritable");
        memory::set_on(false);
        routines::set(Vec::new());
        begin();
        assert!(take("Deniz"));
        assert!(take("bu kadar"));
        assert!(card());
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(take("kaydet"));
        assert!(active(), "the card is still there");
        assert!(!memory::on(), "the memory was not turned on");
        memory::set_on(true);
        assert!(memory::notes("Adım Deniz").is_empty());
        memory::set_on(false);
        LIVE.set(None);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// What the memory refuses takes the rest of the card back with it, and says so in Turkish.
    #[test]
    fn a_card_the_memory_refuses_keeps_nothing() {
        let path = with_prefs("welcome-refused");
        memory::set_on(false);
        routines::set(Vec::new());
        begin();
        for text in ["Deniz", "geç", "geç", "2048", "eve geldim deyince ışığı aç"] {
            assert!(take(text), "{text}");
        }
        assert!(card());
        // Fine alone, but the two in one line look like a code.
        live(|l| l.session.learned.hobbies.push("kod".into()));
        confirm();
        assert!(active() && !memory::on() && routines::all().is_empty());
        let note = live(|l| l.note.clone()).unwrap();
        assert_eq!(note, "Şifre ya da anahtar gibi şeyleri saklamam.");
        let kept = HubPrefs::load(&path);
        assert!(!kept.memory && !kept.welcomed && kept.routines.is_empty());
        remove(2);
        confirm();
        assert!(!active() && memory::on());
        let kept = HubPrefs::load(&path);
        assert!(kept.memory && kept.welcomed && kept.routines.len() == 1);
        memory::forget_all();
        memory::set_on(false);
        routines::set(Vec::new());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_long_answer_stays_in_the_field_and_a_replaced_routine_is_told() {
        routines::set(Vec::new());
        let mut had = Vec::new();
        routines::add(&mut had, "eve geldim", "müziği başlat").unwrap();
        routines::set(had);
        begin();
        assert!(!typed(&"kısa konuş ".repeat(40)));
        assert_eq!(live(|l| l.note.clone()).unwrap(), TYPED_LONG);
        assert!(typed("eve geldim deyince ışığı aç"));
        let notes = live(|l| warnings(l)).unwrap().join(" ");
        assert!(notes.contains("«eve geldim»"), "{notes}");
        // An ordinary answer is not taken for a command.
        for text in [
            "müzik dinlemek",
            "oyun oynamak",
            "YouTube izlemek",
            "film izlerim",
        ] {
            assert!(take(text), "{text}");
        }
        LIVE.set(None);
        routines::set(Vec::new());
    }

    #[test]
    fn a_routine_that_cannot_be_is_not_said_to_be_kept() {
        routines::set(Vec::new());
        begin();
        SHOWN.take();
        assert!(take("eve geldim deyince bilgisayarı kapat"));
        assert!(take("bu kadar"));
        assert!(card());
        assert!(take("kaydet"));
        let shown = SHOWN.take().join(" ");
        assert!(!shown.contains(welcome::SAVED), "{shown}");
        assert!(active() && routines::all().is_empty());
        LIVE.set(None);
    }

    /// The welcome begun with an engine that hears, and nothing left of an earlier test.
    fn fresh() {
        HEARS.set(true);
        with(|s| *s = Speech::default());
        commands_log::recorded();
        crate::gate::ran();
        memory::set_on(false);
        routines::set(Vec::new());
        begin();
        listens();
        SHOWN.take();
    }

    /// Her question was said, and she listens for its answer.
    fn listens() {
        assert!(asking(), "a question of the welcome is open");
        FOLLOW.with(Timer::stop);
        with(|s| s.dialog.as_mut().unwrap().listening = true);
    }

    /// `text`, heard without the wake word.
    fn overheard(text: &str) {
        heard_by(text, Trigger::Listen);
    }

    fn heard_by(text: &str, by: Trigger) {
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
    }

    fn over() {
        LIVE.set(None);
        HEARS.set(false);
        with(|s| *s = Speech::default());
    }

    fn last_line() -> String {
        SHOWN.with_borrow(|shown| shown.last().cloned().unwrap_or_default())
    }

    /// "Daha yavaş konuş" says how she should be, and "neler yapabilirsin" is told by the welcome.
    #[test]
    fn the_small_things_take_no_answer_of_the_welcome() {
        for by in [Trigger::Wake, Trigger::Listen] {
            fresh();
            live(|l| l.session.asked = Some(Topic::Personality));
            heard_by("Daha yavaş konuş.", by);
            let manner = live(|l| l.session.learned.personality.clone()).flatten();
            assert_eq!(manner.as_deref(), Some("Daha yavaş konuş"), "{by:?}");
            listens();
            heard_by("Neler yapabilirsin?", by);
            assert!(said().starts_with(welcome::FEATURES), "{by:?}");
            assert!(commands_log::recorded().is_empty(), "{by:?}");
            over();
        }
    }

    #[test]
    fn a_question_of_the_welcome_is_said_again_and_stays_open() {
        fresh();
        overheard("Tekrar et.");
        assert_eq!(last_line(), welcome::INTRO);
        assert!(asking(), "she still waits for the answer");
        // With the wake word it is no wish for how she should be either.
        live(|l| l.session.asked = Some(Topic::Personality));
        heard_by("Tekrar et.", Trigger::Wake);
        assert_eq!(last_line(), welcome::INTRO);
        assert!(live(|l| l.session.learned.is_empty()).unwrap());
        over();
    }

    /// A TV may say it into her question: only what needs no wake word runs.
    #[test]
    fn a_command_said_into_a_question_of_the_welcome_needs_her_name() {
        for text in ["Wifi'yi kapat.", "YouTube'u aç.", "Unut adım."] {
            fresh();
            overheard(text);
            assert_eq!(last_line(), NEEDS_NAME, "{text}");
            assert!(crate::gate::ran().is_empty(), "{text}");
            over();
        }
        fresh();
        overheard("Işığı kapat.");
        assert_eq!(crate::gate::ran(), [Action::Power(false)]);
        over();
        fresh();
        overheard("Nyx, ekran parlaklığını azalt.");
        assert_eq!(crate::gate::ran(), [Action::Screen(-20)], "with her name");
        assert!(active());
        over();
    }

    /// The listen after a step hears a few words only, and would drop an answer as the room's.
    #[test]
    fn the_listen_after_a_step_takes_no_answer_of_the_welcome() {
        let step = || {
            heard_by("Işığı kıs.", Trigger::Wake);
            assert_eq!(crate::gate::ran(), [Action::LightStep(-20)]);
            super::super::finish(with(|s| s.ticket), Ok("Tamam.".into()));
        };
        fresh();
        more::start(true);
        step();
        assert!(!more::stays(), "none begins while the welcome is on");
        LIVE.set(None);
        step();
        assert!(more::stays());
        begin();
        assert!(!more::stays(), "one under way ends as the welcome begins");
        listens();
        overheard("Adım Deniz");
        let name = live(|l| l.session.learned.name.clone()).flatten();
        assert_eq!(name.as_deref(), Some("Deniz"));
        over();
    }

    /// A request is done and not written down as a hobby; without her name it needs that first.
    #[test]
    fn a_request_is_no_answer() {
        let start = || {
            fresh();
            let mut had = Vec::new();
            routines::add(&mut had, "sinema keyfi", "ışığı kıs").unwrap();
            routines::set(had);
        };
        let nothing = |text: &str| {
            assert!(
                live(|l| l.session.learned.is_empty()).unwrap(),
                "{text} is on the card"
            );
        };
        for topic in [Topic::Hobbies, Topic::Routines] {
            for text in [
                "yarın 9'da toplantıyı hatırlat",
                "listeme süt ekle",
                "10 dakikalık zamanlayıcı kur",
                "hava nasıl",
                "ekranda hesap makinesini aç",
                "sınavı bitir",
                "sinema keyfi",
            ] {
                start();
                live(|l| l.session.asked = Some(topic));
                assert!(!take(text), "{text}");
                nothing(text);
                if text != "hava nasıl" {
                    overheard(text);
                    assert_eq!(last_line(), NEEDS_NAME, "{text}");
                    assert!(crate::gate::ran().is_empty(), "{text}");
                    nothing(text);
                }
                over();
            }
            for text in [
                "resim yaparım",
                "her sabah 9'da toplantım var",
                "zamanlayıcı",
            ] {
                start();
                live(|l| l.session.asked = Some(topic));
                assert!(take(text), "{text}");
                over();
            }
        }
        let (_one, dir) = crate::exam::tests::under_way("welcome");
        for text in ["geçti", "kaldı"] {
            start();
            live(|l| l.session.asked = Some(Topic::Hobbies));
            assert!(!take(text), "{text}");
            nothing(text);
            over();
        }
        routines::set(Vec::new());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Agy is for a model that is not there, not for one that is switched off.
    #[test]
    fn with_the_talk_off_the_rules_read_the_answer() {
        cloud::fake();
        let sent = |talk: bool| {
            fresh();
            with(|s| {
                s.cloud = cloud::Provider::Agy;
                s.talk = talk;
            });
            live(|l| l.session.asked = Some(Topic::Personality));
            crate::gate::held();
            assert!(take("biraz ciddi, biraz şakacı"));
            let held = crate::gate::held();
            over();
            held.iter().filter(|what| *what == "cloud").count()
        };
        assert_eq!(sent(false), 0);
        // A full screen in front of this computer now keeps it here as well.
        let free = !island::covered_now() && !game_playing();
        assert_eq!(sent(true), usize::from(free));
    }

    #[test]
    fn what_is_being_saved_is_not_said_to_be_thrown_away() {
        fresh();
        live(|l| l.saving = true);
        skip();
        assert!(active());
        assert!(SHOWN.take().is_empty());
        over();
    }

    /// A dictation would take the answer into the bar.
    #[test]
    fn a_dictation_ends_as_the_welcome_begins() {
        fresh();
        LIVE.set(None);
        with(|s| s.dictating = Some(Dictating::Open));
        begin();
        assert!(!dictating());
        over();
    }

    /// The welcome can be opened again by the owner; nobody else's voice answers it.
    #[test]
    fn a_strangers_voice_does_not_answer_the_welcome() {
        use crate::identity::tests::speaks;
        use nyx_identity::decide::Verdict;
        let name = || live(|l| l.session.learned.name.clone()).flatten();
        for verdict in [Verdict::Stranger, Verdict::Unknown, Verdict::Unsure] {
            for by in [Trigger::Listen, Trigger::Wake] {
                fresh();
                speaks(verdict, false);
                heard_by("Adım Deniz", by);
                assert_eq!(name(), None, "{verdict:?} {by:?}");
                // Nor does it agree to the card.
                live(|l| {
                    l.session.learned.name = Some("Ali".into());
                    l.session.finish();
                    l.session.advance();
                });
                open_question();
                listens();
                heard_by("Kaydet", by);
                assert!(active() && card() && !memory::on(), "{verdict:?} {by:?}");
                over();
            }
        }
        fresh();
        speaks(Verdict::Owner, false);
        overheard("Adım Deniz");
        assert_eq!(name().as_deref(), Some("Deniz"));
        over();
    }
}
