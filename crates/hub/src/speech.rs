//! Spoken replies. Every voice command's answer is said aloud while "Sesli yanıt" is on; a new
//! command or "dur" cuts it. The speech thread and its voice servers live in `nyx-tts`.

use std::{cell::RefCell, path::PathBuf};

use nyx_tts::{PITCH, Paths, Prefs, SPEED, Speaker, VoiceSpec};

use crate::settings::HubPrefs;

const SAMPLE: &str = "Merhaba, ben Nyx. Sesim böyle duyuluyor.";

#[derive(Default)]
struct Speech {
    path: Option<PathBuf>,
    prefs: Prefs,
    speaker: Option<Speaker>,
    /// The voices whose files are there, in picker order.
    voices: Vec<&'static VoiceSpec>,
    /// Why a voice was skipped, or why nothing speaks.
    note: String,
}

thread_local! {
    static SPEECH: RefCell<Speech> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut Speech) -> R) -> R {
    SPEECH.with_borrow_mut(f)
}

/// Reads the choice kept at `path` and starts the speech thread; servers load only when needed.
pub fn start(path: PathBuf) {
    let prefs = HubPrefs::load(&path).speech;
    let started = Paths::new().and_then(|paths| {
        let voices = nyx_tts::voices(&paths);
        let speaker = Speaker::new(paths, |reason| {
            // Fails only once the loop has ended, when nobody reads the note.
            let _ = slint::invoke_from_event_loop(move || {
                with(|s| s.note = reason);
                crate::shell::voice_changed();
            });
        })
        .map_err(|e| e.to_string())?;
        Ok((voices, speaker))
    });
    with(|s| {
        s.path = Some(path);
        s.prefs = prefs;
        match started {
            Ok((voices, speaker)) => {
                s.voices = voices;
                s.speaker = Some(speaker);
            }
            Err(why) => s.note = format!("Konuşma başlatılamadı: {why}"),
        }
    });
    // Copies the voices out of the old bench folder once; the next start reads them from there.
    let spawned = std::thread::Builder::new()
        .name("nyx-tts-migrate".into())
        .spawn(|| {
            if let Err(why) = nyx_tts::migrate() {
                let _ = slint::invoke_from_event_loop(move || moved(why));
            }
        });
    if let Err(e) = spawned {
        moved(e.to_string());
    }
}

fn moved(why: String) {
    with(|s| s.note = format!("Sesler models\\tts klasörüne kopyalanamadı: {why}"));
    crate::shell::voice_changed();
}

/// Stops speaking and ends the speech thread, which stops its servers.
pub fn end() {
    let speaker = with(|s| s.speaker.take());
    drop(speaker);
}

/// Says `line` unless spoken replies are off.
pub fn say(line: &str) {
    with(|s| {
        if let Some(speaker) = &s.speaker
            && s.prefs.on
        {
            speaker.say(line, &s.prefs);
        }
    });
}

pub fn stop() {
    with(|s| {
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
            speaker.warm(&s.prefs);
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

/// Nyx is speaking, or just stopped, so the microphone may hear her own voice.
pub fn speaking() -> bool {
    with(|s| s.speaker.as_ref().is_some_and(Speaker::speaking))
}

/// How loud the voice heard now is, 0..1, for a mouth to follow; 0 while Nyx is silent.
pub fn level() -> f32 {
    with(|s| s.speaker.as_ref().map_or(0.0, Speaker::level))
}

pub fn enabled() -> bool {
    with(|s| s.prefs.on)
}

pub fn note() -> String {
    with(|s| s.note.clone())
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

/// Says a sample in the chosen voice, even while spoken replies are off.
pub fn preview() {
    with(|s| {
        if let Some(speaker) = &s.speaker {
            speaker.say(SAMPLE, &s.prefs);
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
