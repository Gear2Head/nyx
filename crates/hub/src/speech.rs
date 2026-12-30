//! Spoken replies. Every voice command's answer is said aloud while "Sesli yanıt" is on; a new
//! command or "dur" cuts it. The speech thread and its voice servers live in `nyx-tts`.

use std::{
    cell::RefCell,
    path::PathBuf,
    time::{Duration, Instant},
};

use nyx_lang::Language;
use nyx_tts::{PITCH, Paths, Prefs, SPEED, Speaker, VoiceSpec};
use slint::{Timer, TimerMode};

use crate::settings::HubPrefs;

const SAMPLE: &str = "Merhaba, ben Nyx. Sesim böyle duyuluyor.";
/// The tempo of a voice as it was made, in percent.
const NORMAL: u16 = 100;
/// How often the end of what is said is looked for while more waits.
const TICK: Duration = Duration::from_millis(50);
/// How long a line handed over may take to be heard before the next one goes anyway.
const BEGIN: Duration = Duration::from_secs(10);
/// How long a line is watched for never being heard; its pill is long gone by then.
const WATCH: Duration = Duration::from_secs(60);

/// Lines said one after another, as [`Speaker::say`] cuts what it says.
// shortcut: her echo's tail lies between two lines as a short pause; let the speaker itself take
// more text once that bothers.
#[derive(Default)]
struct Queue {
    /// Each with the language it is in, which may be changed while it waits.
    waiting: Vec<(String, Language)>,
    /// When a line was handed over that is not heard yet.
    handed: Option<Instant>,
}

impl Queue {
    /// What to say next, all that waits in one language as one, once nothing is being said.
    fn next(&mut self, speaking: bool, now: Instant) -> Option<(String, Language)> {
        if speaking {
            self.handed = None;
            return None;
        }
        let begins = |at: Instant| now.saturating_duration_since(at) < BEGIN;
        if self.handed.is_some_and(begins) {
            return None;
        }
        self.handed = (!self.waiting.is_empty()).then_some(now);
        self.handed?;
        let language = self.waiting[0].1;
        let end = self.waiting.iter().position(|(_, l)| *l != language);
        let lines = self.waiting.drain(..end.unwrap_or(self.waiting.len()));
        let lines: Vec<String> = lines.map(|(line, _)| line).collect();
        Some((lines.join(" "), language))
    }

    fn busy(&self) -> bool {
        self.handed.is_some() || !self.waiting.is_empty()
    }
}

#[derive(Default)]
struct Speech {
    path: Option<PathBuf>,
    prefs: Prefs,
    speaker: Option<Speaker>,
    /// The voices whose files are there, in picker order.
    voices: Vec<&'static VoiceSpec>,
    /// Why a voice was skipped, or why nothing speaks.
    note: String,
    /// Why the chosen voice cannot speak on this computer, if it cannot.
    missing: Option<String>,
    queue: Queue,
}

thread_local! {
    static SPEECH: RefCell<Speech> = RefCell::default();
    static NEXT: Timer = Timer::default();
    static WATCHED: Timer = Timer::default();
}

fn with<R>(f: impl FnOnce(&mut Speech) -> R) -> R {
    SPEECH.with_borrow_mut(f)
}

/// Reads the choice kept at `path` and starts the speech thread; servers load only when needed.
pub fn start(path: PathBuf) {
    let prefs = HubPrefs::load(&path).speech;
    let started = Paths::new().and_then(|paths| {
        let voices = nyx_tts::voices(&paths);
        let missing = nyx_tts::explain(&paths, &prefs.voice);
        let speaker = Speaker::new(paths, |reason| {
            // Fails only once the loop has ended, when nobody reads the note.
            let _ = slint::invoke_from_event_loop(move || {
                with(|s| s.note = reason);
                crate::shell::voice_changed();
            });
        })
        .map_err(|e| e.to_string())?;
        Ok((voices, missing, speaker))
    });
    with(|s| {
        s.path = Some(path);
        s.prefs = prefs;
        match started {
            Ok((voices, missing, speaker)) => {
                s.voices = voices;
                s.missing = missing;
                s.speaker = Some(speaker);
            }
            Err(why) => s.note = format!("Konuşma başlatılamadı: {why}"),
        }
    });
    // Copies the voices out of the old bench folder once; the next start reads them from there.
    let spawned = std::thread::Builder::new()
        .name("nyx-tts-migrate".into())
        .spawn(|| {
            let moved_in = nyx_tts::migrate();
            let _ = slint::invoke_from_event_loop(move || match moved_in {
                Ok(0) => {}
                Ok(_) => refresh_voices(),
                Err(why) => moved(why),
            });
        });
    if let Err(e) = spawned {
        moved(e.to_string());
    }
}

/// Looks again which voices are there, after a download brought some.
pub fn refresh_voices() {
    if let Ok(paths) = Paths::new() {
        with(|s| {
            s.voices = nyx_tts::voices(&paths);
            s.missing = nyx_tts::explain(&paths, &s.prefs.voice);
        });
        crate::shell::voice_changed();
    }
}

fn moved(why: String) {
    with(|s| s.note = format!("Sesler models\\tts klasörüne kopyalanamadı: {why}"));
    crate::shell::voice_changed();
}

/// Stops speaking and ends the speech thread, which stops its servers.
pub fn end() {
    let speaker = with(|s| {
        s.queue = Queue::default();
        s.speaker.take()
    });
    drop(speaker);
}

/// Says `line` unless spoken replies are off, instead of what is being said.
pub fn say(line: &str) {
    let line = crate::english::reply(line);
    let on = with(|s| {
        s.queue = Queue::default();
        if let Some(speaker) = &s.speaker
            && s.prefs.on
        {
            speaker.say(&line, crate::english::spoken(&line), &s.prefs);
            return true;
        }
        false
    });
    if on {
        crate::island::aloud(&line, false);
        watch_line();
    }
}

fn watch_line() {
    if let Some(line) = line() {
        watch(line, Instant::now());
    }
}

/// Hands `line` back to the screen reader when it ends without a sound.
fn watch(line: u64, since: Instant) {
    let failed = with(|s| {
        let speaker = s.speaker.as_ref()?;
        (speaker.line() == line && !speaker.heard(line)).then(|| speaker.failed(line))
    });
    match failed {
        Some(true) => crate::island::unheard(),
        Some(false) if since.elapsed() < WATCH => WATCHED.with(|timer| {
            timer.start(TimerMode::SingleShot, TICK, move || watch(line, since));
        }),
        _ => {}
    }
}

/// Says `line` after what is being said, unless spoken replies are off.
pub fn add(line: &str) {
    let line = crate::english::reply(line);
    let on = with(|s| {
        let on = s.prefs.on && s.speaker.is_some();
        if on {
            let language = crate::english::spoken(&line);
            s.queue.waiting.push((line.to_string(), language));
        }
        on
    });
    if on {
        crate::island::aloud(&line, true);
        go_on();
    }
}

/// Says what waits once it is its turn, and looks again until nothing does.
fn go_on() {
    let (handed, busy) = with(|s| {
        let mut handed = false;
        if let Some(speaker) = &s.speaker
            && let Some((line, language)) = s.queue.next(speaker.speaking(), Instant::now())
        {
            speaker.say(&line, language, &s.prefs);
            handed = true;
        }
        (handed, s.queue.busy())
    });
    if handed {
        watch_line();
    }
    if busy {
        NEXT.with(|next| next.start(TimerMode::SingleShot, TICK, go_on));
    }
}

pub fn stop() {
    with(|s| {
        s.queue = Queue::default();
        if let Some(speaker) = &s.speaker {
            speaker.stop();
        }
    });
}

/// A command is being said: its answer's voice loads meanwhile.
pub fn warm() {
    with(|s| {
        if let Some(speaker) = &s.speaker
            && s.prefs.on
        {
            speaker.warm(&s.prefs, crate::language::current());
        }
    });
}

/// Off while a game or a full-screen window has the GPU.
pub fn gpu(on: bool) {
    with(|s| {
        if let Some(speaker) = &s.speaker {
            speaker.set_gpu(on);
        }
    });
}

/// Nyx is speaking, is about to go on, or just stopped, so the microphone may hear her own voice.
pub fn speaking() -> bool {
    with(|s| s.queue.busy() || s.speaker.as_ref().is_some_and(Speaker::speaking))
}

/// How loud the voice heard now is, 0..1, for a mouth to follow; 0 while Nyx is silent.
pub fn level() -> f32 {
    with(|s| s.speaker.as_ref().map_or(0.0, Speaker::level))
}

/// The line handed over last, for [`heard`]; `None` when nothing speaks.
pub fn line() -> Option<u64> {
    with(|s| {
        let speaker = s.speaker.as_ref().filter(|_| s.prefs.on)?;
        Some(speaker.line())
    })
}

/// Whether `line` itself was heard by now, and not another one.
pub fn heard(line: u64) -> bool {
    with(|s| {
        s.speaker
            .as_ref()
            .is_some_and(|speaker| speaker.heard(line))
    })
}

/// Whether a line handed over can be said at all: replies are on and the speech thread began.
pub fn able() -> bool {
    with(|s| s.prefs.on && s.speaker.is_some())
}

pub fn enabled() -> bool {
    with(|s| s.prefs.on)
}

pub fn note() -> String {
    with(|s| match &s.missing {
        Some(missing) if s.note.is_empty() => missing.clone(),
        _ => s.note.clone(),
    })
}

/// The id of the chosen voice, whether or not its files are there.
pub fn chosen() -> String {
    with(|s| s.prefs.voice.clone())
}

/// Names and details of the voices on disk, and the index of the chosen one (-1 if it is missing).
pub fn voices() -> (Vec<(&'static str, &'static str)>, i32, u16, u16) {
    with(|s| {
        let rows = s.voices.iter().map(|v| (v.name, v.detail)).collect();
        let chosen = s
            .voices
            .iter()
            .position(|v| v.id == s.prefs.voice)
            .map_or(-1, |i| i as i32);
        (rows, chosen, s.prefs.speed, s.prefs.pitch)
    })
}

pub fn set_enabled(on: bool) {
    if !on {
        stop();
    }
    change(|p| p.on = on);
}

pub fn set_voice(index: i32) {
    let Some(id) = with(|s| {
        usize::try_from(index)
            .ok()
            .and_then(|i| s.voices.get(i))
            .map(|v| v.id)
    }) else {
        return;
    };
    change(|p| p.voice = id.into());
    if let Ok(paths) = Paths::new() {
        with(|s| s.missing = nyx_tts::explain(&paths, id));
    }
}

pub fn set_tune(speed: f32, pitch: f32) {
    // The sliders stay inside these; a bad value only rounds to an edge.
    let speed = (speed.round() as u16).clamp(SPEED.0, SPEED.1);
    let pitch = (pitch.round() as u16).clamp(PITCH.0, PITCH.1);
    change(|p| {
        p.speed = speed;
        p.pitch = pitch;
    });
}

/// Moves the tempo by `by` percent of the normal one, or back to that without it, and keeps it as
/// the settings page does; `false` when it is there already.
pub fn pace(by: Option<i16>) -> bool {
    let now = with(|s| s.prefs.speed);
    let to = by.map_or(NORMAL, |by| {
        now.saturating_add_signed(by).clamp(SPEED.0, SPEED.1)
    });
    if to == now {
        return false;
    }
    change(|p| p.speed = to);
    crate::shell::voice_changed();
    true
}

/// Says a sample in the chosen voice, even while spoken replies are off.
pub fn preview() {
    with(|s| {
        s.queue = Queue::default();
        if let Some(speaker) = &s.speaker {
            let line = crate::english::reply(SAMPLE);
            speaker.say(&line, crate::english::spoken(&line), &s.prefs);
        }
    });
}

/// Applies `edit` and keeps it; a failed save is shown and the choice holds until Nyx restarts.
fn change(edit: impl FnOnce(&mut Prefs)) {
    let path = with(|s| {
        edit(&mut s.prefs);
        s.path.clone()
    });
    let prefs = with(|s| s.prefs.clone());
    let saved = path.map_or(Ok(()), |path| {
        let mut all = HubPrefs::load(&path);
        all.speech = prefs;
        all.save(&path)
    });
    with(|s| match saved {
        Ok(()) if s.note.starts_with("Seçim kaydedilemedi") => s.note.clear(),
        Ok(()) => {}
        Err(e) => {
            s.note = format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner.");
        }
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The line handed over last ends without a sound, and is looked at at once.
    pub(crate) fn fail() {
        with(|s| {
            if let Some(speaker) = &s.speaker {
                speaker.fail();
            }
        });
        watch_line();
    }

    /// Replies go to a speaker without a voice; with `sound` the last one begins to be heard.
    pub(crate) fn mute(sound: bool) {
        with(|s| {
            let speaker = s.speaker.get_or_insert_with(Speaker::mute);
            if sound {
                speaker.sound();
            }
        });
    }

    #[test]
    fn a_line_waits_for_the_one_before_and_is_not_held_for_ever() {
        let start = Instant::now();
        let mut queue = Queue::default();
        assert_eq!(queue.next(false, start), None);
        assert!(!queue.busy());
        queue.waiting.push(("Bir.".into(), Language::Turkish));
        assert_eq!(
            queue.next(false, start),
            Some(("Bir.".to_owned(), Language::Turkish))
        );
        // Handed over, but not heard yet: the next one must not cut it.
        queue.waiting.push(("İki.".into(), Language::Turkish));
        assert_eq!(queue.next(false, start + TICK), None);
        assert_eq!(queue.next(true, start + TICK), None);
        queue.waiting.push(("Üç.".into(), Language::Turkish));
        assert_eq!(
            queue.next(false, start + TICK),
            Some(("İki. Üç.".to_owned(), Language::Turkish))
        );
        assert!(queue.busy(), "still to be heard");
        // One of another language is said by itself, as its own voice reads it.
        let mut mixed = Queue::default();
        mixed.waiting.push(("One.".into(), Language::English));
        mixed.waiting.push(("İki.".into(), Language::Turkish));
        assert_eq!(mixed.next(false, start).unwrap().0, "One.");
        assert_eq!(mixed.next(true, start), None);
        assert_eq!(mixed.next(false, start).unwrap().0, "İki.");
        // A voice that never begins holds nothing back for good.
        assert_eq!(queue.next(false, start + TICK + BEGIN), None);
        assert!(!queue.busy());
    }
}
