//! Meeting notes: what is said around the microphone is written down on this computer until the
//! user ends it, and then told in a few words by the local model. Only the user's own words or
//! buttons begin one: it is no [`crate::command::Action`], so no routine, timer, plan or model can.
//! The voice engine hears and writes ([`nyx_voice::Voice::meeting`]); no sound is kept or sent.
//! Nothing here logs what was said. The cloud sees a note only when the user presses for that one,
//! and never one with a line that [`cloud::secret`] or [`cloud::held_back`] stops.

mod note;

use std::{
    cell::RefCell,
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use nyx_light::ui::{MeetingLine, MeetingRow, MeetingWindow, NyxState};
use nyx_talk::Minutes;
use nyx_voice::Meeting;
use slint::{ComponentHandle, ModelRc, Timer, TimerMode, VecModel};

use crate::{
    cloud::{self, Provider},
    commands_log, dictation, gate, island,
    island::clock,
    kubra, talk, voice,
};
pub use note::clock_time;
use note::{Head, Line, MAX_NOTES, Note, Shelf, Summary, length, stamp};

const TICK: Duration = Duration::from_secs(1);
/// Longer between two ticks and the computer slept: what is said after it is no longer the meeting.
/// An open tray menu also holds the ticks, but not for that long.
const SLEPT: Duration = Duration::from_secs(120);
const LONGEST: Duration = Duration::from_secs(4 * 60 * 60);
/// Without a frame for this long the microphone is away.
const SILENT: Duration = Duration::from_secs(5);
/// Nothing heard for this long and the note ends.
const DEAF: Duration = Duration::from_secs(5 * 60);
/// How long the last words may take to be written.
const FINISH: Duration = Duration::from_secs(150);
/// Words that begin this long after a moment something of Kübra's waited may be hers.
const NEAR_KUBRA: Duration = Duration::from_secs(3);
/// So may those that began this long before it: a piece of speech is up to 30 s long.
const BEFORE_KUBRA: Duration = Duration::from_secs(33);
const KUBRA_S: &str = "Kübra beklerken söylenenler yazılmadı.";
/// The model is asked again after this long, this many times, and as often as the user's own
/// sentences to Nyx took it.
const AGAIN: Duration = Duration::from_secs(4);
const TRIES: u32 = 5;
const TAKEN: u32 = 60;
/// The most of a transcript one request shows the cloud, in half tokens.
const PART_AWAY: usize = 48_000;

const NONE_RUNS: &str = "Şu an toplantı notu almıyorum.";
const LAST_WORDS: &str = "Son sözler yazılıyor; birazdan yeniden dene.";
const EMPTY: &str = "Konuşma duymadım; not kaydedilmedi.";
const SECRET: &str = "Dökümde şifreye veya anahtara benzeyen bir şey var; buluta göndermedim. Döküm bu bilgisayarda.";

/// The meeting that runs.
struct Run {
    note: Note,
    began: Instant,
    /// When the last tick came.
    ticked: Instant,
    /// Counts the engines that wrote for it, so the end of an old one ends nothing.
    engine: u32,
    /// Since when nothing can be heard.
    deaf: Option<Instant>,
    /// The times something of Kübra's waited, from when to when.
    kubra: Vec<(Instant, Instant)>,
    /// It was ended and waits for its last words since then; and what is told besides.
    ending: Option<(Instant, String)>,
    /// The note could not be written; told once.
    unwritten: bool,
}

/// A note being summed up, part by part.
struct Digest {
    note: u64,
    /// `None` is the local model.
    cloud: Option<Provider>,
    stop: Arc<AtomicBool>,
    left: VecDeque<String>,
    parts: usize,
    minutes: Minutes,
    /// The summaries of the parts, which are told as one in the end.
    abouts: Vec<String>,
    merging: bool,
    tries: u32,
    taken: u32,
}

#[derive(Default)]
struct State {
    shelf: Shelf,
    run: Option<Run>,
    digest: Option<Digest>,
    /// The number of the last request to a model, so the answer to an older one is left out.
    ticket: u64,
    window: Option<MeetingWindow>,
    heads: Vec<Head>,
    /// The note shown in the window.
    shown: Option<Note>,
    status: String,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static CLOCK: Timer = Timer::default();
    static RETRY: Timer = Timer::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

/// Uses the `meetings` folder beside `prefs`.
pub fn start(prefs: &Path) {
    let shelf = Shelf::new(prefs.with_file_name("meetings"));
    match shelf.recover() {
        Ok(0) => {}
        Ok(_) => tell("Yarıda kalan toplantı notu kurtarıldı."),
        Err(e) => tell(&format!("Yarıda kalan toplantı notu okunamadı: {e}")),
    }
    with(|s| s.shelf = shelf);
}

/// Nyx quits. What was heard is kept; what is not yet written of it is lost, and the note says so.
pub fn stop() {
    CLOCK.with(Timer::stop);
    drop_digest();
    if let Some(run) = with(|s| s.run.take()) {
        let mut note = run.note;
        note.length = run.began.elapsed().as_secs();
        note.add(gap(note.length, "Nyx kapandı; son sözler eksik olabilir."));
        // A failure leaves the open file, which the next start finds.
        let _ = with(|s| s.shelf.close(&note));
    }
    // The window goes before the platform does.
    drop(with(|s| s.window.take()));
}

// --- What the user says -------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Start,
    End,
}

/// Whether `text` begins or ends a meeting note and asks for nothing else.
pub fn wish(text: &str) -> Option<Wish> {
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded
        .split_whitespace()
        .filter(|word| !["hey", "nyx", "lutfen"].contains(word))
        .collect();
    let ["toplanti", what, does @ ..] = &words[..] else {
        return None;
    };
    if !["notu", "notunu", "notlari", "notlarini"].contains(what) {
        return None;
    }
    match does {
        ["baslat"] | ["almaya" | "tutmaya", "basla"] => Some(Wish::Start),
        ["bitir" | "durdur" | "sonlandir"] => Some(Wish::End),
        _ => None,
    }
}

/// Does what `text` asks for; `None` when that is nothing of a meeting's.
pub fn heard(text: &str) -> Option<Result<String, String>> {
    Some(match wish(text)? {
        Wish::Start => begin(),
        Wish::End => end(""),
    })
}

// --- The meeting ----------------------------------------------------------------------------------

/// How long the meeting takes so far, and whether it cannot be heard now; `None` when none runs.
pub fn running() -> Option<(Duration, bool)> {
    with(|s| {
        let run = s.run.as_ref().filter(|run| run.ending.is_none())?;
        Some((run.began.elapsed(), run.deaf.is_some()))
    })
}

fn begin() -> Result<String, String> {
    if let Some(run) = with(|s| s.run.as_ref().map(|run| (run.began, run.ending.is_some()))) {
        return Err(match run {
            (_, true) => LAST_WORDS.into(),
            (began, false) => format!(
                "Toplantı notu zaten alınıyor: {}.",
                clock_time(began.elapsed().as_secs())
            ),
        });
    }
    if let Some(why) = voice::deaf() {
        return Err(why.into());
    }
    let unkept = |e: std::io::Error| format!("Toplantı notu yazılamıyor: {e}");
    let shelf = with(|s| s.shelf.clone());
    if shelf.count().map_err(unkept)? >= MAX_NOTES {
        return Err(format!(
            "{MAX_NOTES} toplantı notu var; yenisi için birini sil."
        ));
    }
    let note = Note::new(commands_log::now(), clock::now());
    // Before anything is heard, so a full disk is told now.
    shelf.keep_open(&note).map_err(unkept)?;
    let now = Instant::now();
    with(|s| {
        s.run = Some(Run {
            note,
            began: now,
            ticked: now,
            engine: 0,
            deaf: None,
            kubra: Vec::new(),
            ending: None,
            unwritten: false,
        });
        s.status.clear();
    });
    if !listen() {
        if let Some(run) = with(|s| s.run.take()) {
            // Nobody was heard, so this only takes the file away.
            let _ = shelf.close(&run.note);
        }
        return Err("Ses motoru şu an çalışmıyor.".into());
    }
    CLOCK.with(|t| t.start(TimerMode::Repeated, TICK, || tick(Instant::now())));
    push();
    Ok("Toplantı notu başladı. Yanındakilere not aldığını söyle.".into())
}

/// Has the engine write for the meeting; `false` without one.
fn listen() -> bool {
    let (notes, news) = mpsc::channel();
    let Some((id, engine)) = with(|s| {
        let run = s.run.as_mut()?;
        run.engine += 1;
        Some((run.note.id, run.engine))
    }) else {
        return false;
    };
    // Its own thread, as the news come from the engine's.
    let relay = thread::Builder::new()
        .name("nyx-meeting".into())
        .spawn(move || {
            for news in news {
                deliver(move || came(id, engine, news));
            }
            deliver(move || gone(id, engine));
        });
    relay.is_ok() && voice::meeting(Some(notes))
}

/// The voice engine was started anew, so a meeting that runs goes on with it.
pub fn resume() {
    let runs = with(|s| s.run.as_ref().is_some_and(|run| run.ending.is_none()));
    if runs && listen() {
        missing("Ses motoru yeniden başladı; arada bir bölüm eksik olabilir.");
    }
}

#[cfg(not(test))]
fn deliver(f: impl FnOnce() + Send + 'static) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(f);
}

/// A test hands on what comes by itself.
#[cfg(test)]
fn deliver(_: impl FnOnce() + Send + 'static) {}

/// News of the `engine`th engine for the meeting `id`.
fn came(id: u64, engine: u32, news: Meeting) {
    let Some(began) = with(|s| Some(s.run.as_ref().filter(|run| run.note.id == id)?.began)) else {
        return;
    };
    let since = |at: Instant| at.saturating_duration_since(began).as_secs();
    match news {
        Meeting::Text { at, text } => {
            let near = |(from, to): &(Instant, Instant)| {
                at + BEFORE_KUBRA >= *from && at <= *to + NEAR_KUBRA
            };
            let told = |run: &Run| run.note.lines.last().is_some_and(|l| l.text == KUBRA_S);
            let hers = with(|s| {
                let run = s.run.as_ref()?;
                run.kubra.iter().any(near).then(|| told(run))
            });
            if let Some(told) = hers {
                if !told {
                    add(gap(since(at), KUBRA_S));
                }
            } else if let Some(text) = clean(&text) {
                add(Line {
                    at: since(at),
                    text,
                    gap: false,
                });
            }
        }
        Meeting::Lost(at) => add(gap(since(at), "Bu bölüm yazıya dökülemedi.")),
        Meeting::Over => gone(id, engine),
        Meeting::Failed(why) => {
            let _ = end(&format!("Toplantı dinlenemedi: {why}."));
            gone(id, engine);
        }
    }
}

/// `text` as it is kept, on one line; `None` when nothing is, as with anything that names Kübra.
fn clean(text: &str) -> Option<String> {
    let text = dictation::plain(text);
    let folded = nyx_intent::fold(&text);
    let kubra = folded.split_whitespace().any(|w| w.starts_with("kubra"));
    (!text.is_empty() && !kubra).then_some(text)
}

fn gap(at: u64, text: &str) -> Line {
    Line {
        at,
        text: text.into(),
        gap: true,
    }
}

/// Marks in the note that something is missing from now on.
fn missing(why: &str) {
    if let Some(at) = with(|s| s.run.as_ref().map(|run| run.began.elapsed().as_secs())) {
        add(gap(at, why));
    }
}

/// Adds `line` to the meeting's note and writes that.
fn add(line: Line) {
    let Some((full, kept)) = with(|s| {
        let run = s.run.as_mut()?;
        let full = !run.note.add(line);
        // Late words come after its end.
        if run.ending.is_none() {
            run.note.length = run.began.elapsed().as_secs();
        }
        let kept = s.shelf.keep_open(&run.note);
        // Tried again with the next line.
        let told = std::mem::replace(&mut run.unwritten, kept.is_err());
        Some((full, kept.map_err(|e| (e, told))))
    }) else {
        return;
    };
    if let Err((e, false)) = kept {
        tell(&format!("Toplantı notu diske yazılamıyor: {e}"));
    }
    if full {
        let _ = end("Not doldu.");
    }
    push();
}

/// Ends the meeting; `why` is told with the end when it was not the user.
fn end(why: &str) -> Result<String, String> {
    end_after(why, None)
}

/// [`end`], with the meeting's `length` in seconds when that was not until now.
fn end_after(why: &str, length: Option<u64>) -> Result<String, String> {
    let ended = with(|s| {
        let run = s.run.as_mut().ok_or(NONE_RUNS)?;
        if run.ending.is_some() {
            return Err(LAST_WORDS);
        }
        run.note.length = length.unwrap_or_else(|| run.began.elapsed().as_secs());
        run.ending = Some((Instant::now(), why.to_owned()));
        Ok((run.note.id, run.engine))
    });
    let (id, engine) = ended?;
    // Its end comes once the last words are written; without an engine there are none.
    if !voice::meeting(None) {
        gone(id, engine);
    }
    push();
    Ok("Toplantı notu bitti; son sözleri yazıyorum.".into())
}

/// The `engine`th engine writes nothing more for the meeting `id`. One that broke while the meeting
/// runs is followed by another, or [`tick`] ends the note.
fn gone(id: u64, engine: u32) {
    let over = |run: &mut Run| run.note.id == id && run.engine == engine && run.ending.is_some();
    let Some(run) = with(|s| s.run.take_if(over)) else {
        return;
    };
    close(run);
}

/// Keeps the note of a meeting that is over and has it summed up.
fn close(run: Run) {
    CLOCK.with(Timer::stop);
    let note = run.note;
    let why = run.ending.map(|(_, why)| why).unwrap_or_default();
    let and = |line: &str| format!("{why} {line}").trim().to_owned();
    if let Err(e) = with(|s| s.shelf.close(&note)) {
        let line = and(&format!("Toplantı notu kaydedilemedi: {e}"));
        return news(NyxState::Error, &line);
    }
    if !note.spoken() {
        return news(NyxState::Error, &and(EMPTY));
    }
    list();
    open(note.id);
    match sum_up(note.id, None) {
        Ok(()) => news(
            NyxState::Happy,
            &and("Toplantı dökümü kaydedildi; özeti hazırlıyorum."),
        ),
        Err(reason) => news(
            NyxState::Happy,
            &and(&format!("Toplantı dökümü kaydedildi. {reason}")),
        ),
    }
}

/// Looks every second at what may have happened to the meeting.
fn tick(now: Instant) {
    let hers = kubra::waits() || kubra::wants_speech();
    let lost = lost();
    let Some((slept, long, deaf, turned, late)) = with(|s| {
        let run = s.run.as_mut()?;
        // The sleep is no part of it.
        let slept = (now.saturating_duration_since(run.ticked) > SLEPT)
            .then(|| run.ticked.saturating_duration_since(run.began).as_secs());
        run.ticked = now;
        if hers {
            match run.kubra.last_mut() {
                Some((_, to)) if now.saturating_duration_since(*to) <= TICK * 3 => *to = now,
                _ => run.kubra.push((now, now)),
            }
        }
        let turned = run.deaf.is_some() != lost;
        if turned {
            run.deaf = lost.then_some(now);
        }
        let long = now.saturating_duration_since(run.began) >= LONGEST;
        let deaf = run
            .deaf
            .is_some_and(|at| now.saturating_duration_since(at) >= DEAF);
        let ending = run.ending.as_ref();
        let late = ending.is_some_and(|(at, _)| now.saturating_duration_since(*at) >= FINISH);
        Some((
            slept,
            long,
            deaf,
            turned && run.ending.is_none(),
            late.then_some((run.note.id, run.engine)),
        ))
    }) else {
        return;
    };
    if let Some((id, engine)) = late {
        missing("Son sözler yazıya dökülemedi.");
        return gone(id, engine);
    }
    if turned {
        missing(if lost {
            "Mikrofon kesildi."
        } else {
            "Mikrofon geri geldi."
        });
    }
    let why = if slept.is_some() {
        "Bilgisayar uyudu; toplantı notunu orada bitirdim."
    } else if long {
        "Toplantı notu 4 saate ulaştı."
    } else if deaf {
        "5 dakikadır mikrofonu duyamıyorum."
    } else {
        return push_time();
    };
    // Refused only when it is ending already.
    let _ = end_after(why, slept);
}

/// Whether nothing can be heard now.
fn lost() -> bool {
    let arrived = || nyx_voice::mic_heard().0;
    // An engine that just began got no frame yet; [`voice::deaf`] tells of one that is not there.
    voice::deaf().is_some() || arrived().is_some_and(|ago| ago > SILENT)
}

// --- The summary ------------------------------------------------------------------------------------

/// Has the note `id` summed up, by the local model or by the cloud the user pressed for.
fn sum_up(id: u64, cloud: Option<Provider>) -> Result<(), String> {
    if with(|s| s.digest.is_some()) {
        return Err("Başka bir özet hazırlanıyor.".into());
    }
    let note = with(|s| s.shelf.read(id)).map_err(|e| format!("Not okunamadı: {e}"))?;
    let budget = match cloud {
        Some(_) => {
            may_leave(&note)?;
            PART_AWAY
        }
        None => {
            if !present() {
                return Err("Özet için yerel model yok; Ayarlar'dan indir.".into());
            }
            nyx_talk::PART
        }
    };
    let left = VecDeque::from(nyx_talk::parts(note.said(), budget));
    if left.is_empty() {
        return Err(EMPTY.into());
    }
    with(|s| {
        s.digest = Some(Digest {
            note: id,
            cloud,
            stop: Arc::default(),
            parts: left.len(),
            left,
            minutes: Minutes::default(),
            abouts: Vec::new(),
            merging: false,
            tries: 0,
            taken: 0,
        });
        s.status.clear();
    });
    step();
    push();
    Ok(())
}

#[cfg(not(test))]
fn present() -> bool {
    talk::present()
}

#[cfg(test)]
fn present() -> bool {
    true
}

/// Whether nothing in the transcript looks like a secret, also over the end of a line.
fn may_leave(note: &Note) -> Result<(), String> {
    let lines: Vec<&str> = note.said().collect();
    let held = |text: &str| cloud::secret(text) || cloud::held_back(text);
    let alone = lines.iter().any(|line| held(line));
    if alone || lines.windows(2).any(|pair| held(&pair.join(" "))) {
        return Err(SECRET.into());
    }
    Ok(())
}

/// Asks for the next part, or ends the summary.
fn step() {
    RETRY.with(Timer::stop);
    enum Next {
        Ask(String),
        Done(Digest),
    }
    let next = with(|s| {
        let digest = s.digest.as_mut()?;
        if digest.left.is_empty() && digest.abouts.len() > 1 {
            let budget = digest.cloud.map_or(nyx_talk::PART, |_| PART_AWAY);
            let parts = nyx_talk::parts(digest.abouts.iter().map(String::as_str), budget);
            // Else they would be told one by one for ever.
            if parts.len() < digest.abouts.len() {
                digest.merging = true;
                digest.left = parts.into();
                digest.abouts.clear();
            }
        }
        match digest.left.front() {
            Some(part) => Some(Next::Ask(part.clone())),
            None => s.digest.take().map(Next::Done),
        }
    });
    match next {
        Some(Next::Ask(part)) => ask(&part),
        Some(Next::Done(digest)) => summed(digest),
        None => {}
    }
}

fn ask(part: &str) {
    let Some((ticket, cloud, merging, stop)) = with(|s| {
        s.ticket += 1;
        let digest = s.digest.as_mut()?;
        // A sentence said to Nyx sets the old one.
        digest.stop = Arc::default();
        Some((s.ticket, digest.cloud, digest.merging, digest.stop.clone()))
    }) else {
        return;
    };
    let (_, gpu, _) = voice::helpers();
    let mut written = String::new();
    let mut steps = move |step: talk::Step<'_>| match step {
        talk::Step::Text(text) => {
            written.push_str(text);
            true
        }
        talk::Step::End(end) => {
            let written = std::mem::take(&mut written);
            answer(move || answered(ticket, end.map(|end| (end, written))));
            false
        }
    };
    let Some(provider) = cloud else {
        let body = if merging {
            nyx_talk::merge_body(part)
        } else {
            nyx_talk::minutes_body(part)
        };
        if !talk::chat(body, gpu, stop, Box::new(steps)) {
            answered(ticket, Err("Yerel model başlatılamadı.".into()));
        }
        return;
    };
    let prompt = if merging {
        nyx_talk::merge_prompt(part, PART_AWAY)
    } else {
        nyx_talk::minutes_prompt(part, PART_AWAY)
    };
    let begun = gate::pass("meeting cloud").and_then(|()| {
        let thread = thread::Builder::new().name("nyx-meeting-cloud".into());
        let thread = thread.spawn(move || {
            let stop = || stop.load(Ordering::Acquire);
            let end = cloud::chat(provider, &prompt, &stop, &mut |text| {
                steps(talk::Step::Text(text))
            });
            steps(talk::Step::End(end));
        });
        thread.map(drop).map_err(|e| e.to_string())
    });
    if let Err(why) = begun {
        answered(ticket, Err(why));
    }
}

#[cfg(not(test))]
fn answer(f: impl FnOnce() + Send + 'static) {
    deliver(f);
}

#[cfg(test)]
fn answer(f: impl FnOnce() + Send + 'static) {
    f();
}

/// What a model wrote for the request `ticket`.
fn answered(ticket: u64, answer: Result<(nyx_chat::End, String), String>) {
    use nyx_chat::End;
    if with(|s| s.ticket != ticket || s.digest.is_none()) {
        return;
    }
    let local = with(|s| s.digest.as_ref().is_some_and(|d| d.cloud.is_none()));
    let failed = match answer {
        Ok((End::Stopped, _)) if local => {
            let on = with(|s| {
                let digest = s.digest.as_mut()?;
                digest.taken += 1;
                Some(digest.taken <= TAKEN)
            });
            if on == Some(true) {
                return again();
            }
            "Model hep başka işteydi.".to_owned()
        }
        Ok((_, written)) => {
            let taken = with(|s| {
                let digest = s.digest.as_mut()?;
                let about = if digest.merging {
                    nyx_talk::summary(&written)?.to_owned()
                } else {
                    let mut minutes = nyx_talk::minutes(&written)?;
                    let about = std::mem::take(&mut minutes.about);
                    digest.minutes.join(minutes);
                    about
                };
                digest.abouts.push(about);
                digest.left.pop_front();
                digest.tries = 0;
                Some(())
            });
            if taken.is_some() {
                step();
                return push();
            }
            "Model beklenen biçimde yazmadı.".to_owned()
        }
        Err(why) => why,
    };
    // A game has the GPU for longer than a few tries, and what the cloud refused costs a request.
    let (_, gpu, _) = voice::helpers();
    let more = local
        && gpu
        && with(|s| {
            s.digest.as_mut().is_some_and(|digest| {
                digest.tries += 1;
                digest.tries < TRIES
            })
        });
    if more {
        return again();
    }
    drop_digest();
    let line = format!("Özet hazırlanamadı: {failed} Döküm duruyor.");
    news(NyxState::Error, &line);
}

/// Asks once more in a while, when nobody speaks with Nyx.
fn again() {
    RETRY.with(|t| {
        t.start(TimerMode::SingleShot, AGAIN, || {
            if voice::busy() { again() } else { step() }
        });
    });
}

fn summed(digest: Digest) {
    let mut minutes = digest.minutes;
    minutes.about = digest.abouts.join(" ");
    let kept = with(|s| {
        let mut note = s.shelf.read(digest.note)?;
        note.summary = Some(Summary::new(minutes, digest.cloud.is_some()));
        s.shelf.keep(&note)?;
        if s.shown.as_ref().is_some_and(|shown| shown.id == note.id) {
            s.shown = Some(note);
        }
        Ok::<_, std::io::Error>(())
    });
    list();
    show_note();
    match kept {
        Ok(()) => news(NyxState::Happy, "Toplantı özeti hazır."),
        Err(e) => news(NyxState::Error, &format!("Özet kaydedilemedi: {e}")),
    }
}

/// Gives a summary under way up.
fn drop_digest() {
    RETRY.with(Timer::stop);
    if let Some(digest) = with(|s| s.digest.take()) {
        digest.stop.store(true, Ordering::Release);
    }
}

// --- The window -------------------------------------------------------------------------------------

/// Shows `line` in the window, and on the island when Nyx may speak up.
fn news(state: NyxState, line: &str) {
    tell(line);
    if !voice::occupied() && !island::covered_now() && !voice::game_playing() {
        voice::show(state, line, true);
    }
}

fn tell(line: &str) {
    with(|s| line.clone_into(&mut s.status));
    push();
}

/// The "Toplantı notları" window.
pub fn show() {
    let there = with(|s| s.window.as_ref().map(ComponentHandle::clone_strong));
    let shown = there.map_or_else(make, Ok).and_then(|window| {
        list();
        push();
        window.show()
    });
    if let Err(e) = shown {
        nyx_light::win::error_box(&format!("Toplantı notları penceresi açılamadı: {e}"));
    }
}

fn make() -> Result<MeetingWindow, slint::PlatformError> {
    let window = MeetingWindow::new()?;
    window.on_toggle(|| {
        let done = if with(|s| s.run.is_some()) {
            end("")
        } else {
            begin()
        };
        tell(&done.unwrap_or_else(|why| why));
    });
    window.on_open(|row| {
        let id = usize::try_from(row)
            .ok()
            .and_then(|row| with(|s| s.heads.get(row).map(|head| head.id)));
        if let Some(id) = id {
            with(|s| s.status.clear());
            open(id);
        }
    });
    window.on_copy(|| {
        let copied = shown_text(false).and_then(|(_, text)| {
            gate::pass("clipboard")?;
            nyx_clip::copy(&text)
        });
        tell(&copied.map_or_else(
            |why| format!("Kopyalanamadı: {why}"),
            |()| "Kopyalandı.".into(),
        ));
    });
    window.on_export(|| {
        let saved = shown_text(true).and_then(|(id, text)| {
            gate::pass("meeting export")?;
            save_to(downloads()?, id, &text)
        });
        tell(&saved.unwrap_or_else(|why| format!("Kaydedilemedi: {why}")));
    });
    window.on_sum_up(|away| {
        let Some(id) = with(|s| s.shown.as_ref().map(|note| note.id)) else {
            return;
        };
        let cloud = if away { voice::helpers().2 } else { None };
        let begun = if away && cloud.is_none() {
            Err("Bulut yardımı kapalı ya da giriş yapılmamış.".into())
        } else {
            sum_up(id, cloud)
        };
        if let Err(why) = begun {
            tell(&why);
        }
    });
    window.on_cancel(|| {
        drop_digest();
        tell("Özet durduruldu; döküm duruyor.");
    });
    window.on_remove(remove);
    with(|s| s.window = Some(window.clone_strong()));
    Ok(window)
}

fn shown_text(markdown: bool) -> Result<(u64, String), String> {
    with(|s| {
        let note = s.shown.as_ref().ok_or("açık bir not yok")?;
        Ok((note.id, note.text(markdown)))
    })
}

fn downloads() -> Result<PathBuf, String> {
    island::downloads().ok_or_else(|| "İndirilenler klasörü bulunamadı".into())
}

fn save_to(dir: PathBuf, id: u64, text: &str) -> Result<String, String> {
    let path = note::export(&dir, clock::now(), id, text).map_err(|e| e.to_string())?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(format!("İndirilenler'e kaydedildi: {name}"))
}

/// Deletes the note that is shown; the window asked whether that is sure.
fn remove() {
    let Some(id) = with(|s| s.shown.as_ref().map(|note| note.id)) else {
        return;
    };
    if with(|s| s.digest.as_ref().is_some_and(|digest| digest.note == id)) {
        drop_digest();
    }
    match with(|s| s.shelf.delete(id)) {
        Ok(()) => {
            with(|s| s.shown = None);
            show_note();
            list();
            tell("Not silindi.");
        }
        Err(e) => tell(&format!("Not silinemedi: {e}")),
    }
}

/// Reads the notes anew for the list, if the window was opened.
fn list() {
    let Some(window) = window() else { return };
    let read = with(|s| s.shelf.heads());
    let heads = match read {
        Ok((heads, broken)) => {
            window.set_broken(i32::try_from(broken).unwrap_or(i32::MAX));
            heads
        }
        Err(e) => return tell(&format!("Notlar okunamadı: {e}")),
    };
    let rows: Vec<MeetingRow> = heads.iter().map(row).collect();
    window.set_rows(ModelRc::new(VecModel::from(rows)));
    with(|s| s.heads = heads);
    push();
}

fn row(head: &Head) -> MeetingRow {
    let summed = if head.summed { " · özetli" } else { "" };
    MeetingRow {
        when: head.when.as_str().into(),
        detail: format!("{}{summed}", length(head.length)).into(),
    }
}

/// Shows the note `id` in the window.
fn open(id: u64) {
    if window().is_none() {
        return;
    }
    match with(|s| s.shelf.read(id)) {
        Ok(note) => with(|s| s.shown = Some(note)),
        Err(e) => return tell(&format!("Not okunamadı: {e}")),
    }
    show_note();
    push();
}

/// Fills the window with the note it shows.
fn show_note() {
    let Some(window) = window() else { return };
    window.set_sure(0);
    let lines = with(|s| s.shown.as_ref().map(lines)).unwrap_or_default();
    window.set_lines(ModelRc::new(VecModel::from(lines)));
}

/// The rows of a note: 0 a heading, 1 a paragraph, 2 what was said, 3 what is missing.
fn lines(note: &Note) -> Vec<MeetingLine> {
    let line = |kind, time: &str, text: &str| MeetingLine {
        kind,
        time: time.into(),
        text: text.into(),
    };
    let mut out = Vec::new();
    if let Some(summary) = &note.summary {
        let by = if summary.cloud {
            "Özet (bulut)"
        } else {
            "Özet"
        };
        out.extend([line(0, "", by), line(1, "", &summary.about)]);
        for (name, items) in [
            ("Kararlar", &summary.decisions),
            ("Yapılacaklar", &summary.todos),
        ] {
            out.push(line(0, "", name));
            if items.is_empty() {
                out.push(line(1, "", "Yok."));
            }
            out.extend(items.iter().map(|item| line(1, "", &format!("• {item}"))));
        }
    }
    out.push(line(0, "", "Döküm"));
    out.extend(note.lines.iter().map(|said| {
        let kind = if said.gap { 3 } else { 2 };
        line(kind, &stamp(said.at), &said.text)
    }));
    out
}

fn window() -> Option<MeetingWindow> {
    with(|s| s.window.as_ref().map(ComponentHandle::clone_strong))
}

/// The time alone, every second.
fn push_time() {
    if let (Some(window), Some((time, deaf))) = (window(), running()) {
        window.set_time(clock_time(time.as_secs()).into());
        window.set_deaf(deaf);
    }
}

/// Shows where it stands, if the window was opened.
fn push() {
    let Some(window) = window() else { return };
    push_time();
    let (runs, ends, status, digest, shown, last) = with(|s| {
        let run = s.run.as_ref();
        let digest = s.digest.as_ref().map(|digest| {
            let at = digest.parts - digest.left.len().min(digest.parts) + 1;
            match (digest.merging, digest.parts) {
                (true, _) | (_, 1) => "Özet hazırlanıyor…".to_owned(),
                (false, parts) => format!("Özet hazırlanıyor… {}/{parts}", at.min(parts)),
            }
        });
        let said = run.and_then(|run| run.note.lines.last());
        (
            run.is_some(),
            run.is_some_and(|run| run.ending.is_some()),
            s.status.clone(),
            digest,
            s.shown.as_ref().map(|n| (n.id, n.when.clone(), n.length)),
            said.map(|line| line.text.clone()).unwrap_or_default(),
        )
    });
    window.set_running(runs);
    window.set_ending(ends);
    window.set_status(status.into());
    window.set_last(last.into());
    window.set_digesting(digest.is_some());
    window.set_progress(digest.unwrap_or_default().into());
    let at = with(|s| {
        let id = shown.as_ref()?.0;
        s.heads.iter().position(|head| head.id == id)
    });
    window.set_chosen(at.and_then(|at| i32::try_from(at).ok()).unwrap_or(-1));
    window.set_shown(shown.is_some());
    window.set_title_line(
        shown
            .map(|(_, when, long)| format!("{when} · {}", length(long)))
            .unwrap_or_default()
            .into(),
    );
    window.set_cloud(
        match voice::helpers().2 {
            Some(Provider::Claude) => "Claude",
            Some(Provider::Agy) => "Agy (Google)",
            _ => "",
        }
        .into(),
    );
}

#[cfg(test)]
mod tests;
