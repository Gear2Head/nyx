//! Spoken commands. While "Sesli komut" is on, the voice engine hears the wake word, the
//! push-to-talk hotkey and the mascot's listen button on threads of its own; its events come to
//! the main thread, where Nyx shows them and the command runs. No audio is kept and no transcript
//! is written anywhere.

use std::{cell::RefCell, path::PathBuf, thread, time::Duration};

use nyx_intent::Intents;
use nyx_light::{app, ui::NyxState};
use nyx_voice::{Config, Event, State, Voice, VoiceError, WakeWord};
use slint::{Timer, TimerMode};

use crate::{
    command::{self, Action, Outcome},
    island,
    settings::HubPrefs,
};

/// How long an answer or a failure stays in the pill.
const SHOW: Duration = Duration::from_secs(3);
/// The longest engine message the settings page shows, in characters.
const MAX_NOTE: usize = 300;
pub const HOTKEY: &str = "Win+Alt+N";

#[derive(Clone, Debug, Default, PartialEq)]
enum Engine {
    #[default]
    Off,
    Starting,
    Running,
    /// libvosk or the Turkish model is not there.
    Missing,
    Failed(String),
}

#[derive(Default)]
struct Speech {
    prefs: Option<PathBuf>,
    on: bool,
    voice: Option<Voice>,
    /// Counts engine starts, so events of a stopped engine are dropped.
    generation: u64,
    engine: Engine,
    /// What the engine last said it does.
    heard: Option<State>,
    /// What Nyx shows.
    mood: Option<NyxState>,
    /// The command now heard was cancelled or began with "Kübra": its events are dropped until
    /// the engine is idle again.
    ignoring: bool,
    /// Counts commands, so the late answer of an older one is dropped.
    ticket: u64,
    gpu: Option<bool>,
    /// Whisper is there; without it Vosk recognises commands.
    whisper: bool,
    /// What a running download does.
    download: Option<String>,
    /// The last problem the engine or a download reported.
    note: String,
    intents: Option<Intents>,
}

thread_local! {
    static SPEECH: RefCell<Speech> = RefCell::default();
    static AFTER: Timer = Timer::default();
}

fn with<R>(f: impl FnOnce(&mut Speech) -> R) -> R {
    SPEECH.with_borrow_mut(f)
}

/// Reads the choice kept at `prefs` and starts the engine when it is on.
pub fn start(prefs: PathBuf) {
    let on = HubPrefs::load(&prefs).voice;
    with(|s| {
        s.prefs = Some(prefs);
        s.on = on;
    });
    if on {
        launch();
    }
}

/// Stops the engine at the end; waits for its threads, so only after the event loop.
pub fn stop() {
    let voice = with(|s| {
        s.generation += 1;
        s.voice.take()
    });
    drop(voice);
}

pub fn enabled() -> bool {
    with(|s| s.on)
}

pub fn downloading() -> bool {
    with(|s| s.download.is_some())
}

/// Turns spoken commands on or off and keeps the choice.
pub fn set_enabled(on: bool) -> Result<(), String> {
    let path = with(|s| {
        s.on = on;
        s.prefs.clone()
    });
    if on {
        launch();
    } else {
        halt();
    }
    let saved = path.map_or(Ok(()), |path| {
        let mut prefs = HubPrefs::load(&path);
        prefs.voice = on;
        prefs.save(&path)
    });
    saved.map_err(|e| format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner."))
}

/// What the settings page says about the engine.
pub fn status() -> String {
    with(|s| {
        let state = if let Some(download) = &s.download {
            download.clone()
        } else {
            match &s.engine {
                _ if !s.on => "Kapalı.".to_owned(),
                Engine::Off | Engine::Starting => "Başlatılıyor…".to_owned(),
                Engine::Running if s.whisper => "Hazır.".to_owned(),
                Engine::Running => {
                    "Hazır. Whisper yok; komutları daha az isabetli olan Vosk tanıyor.".to_owned()
                }
                Engine::Missing => "Ses modeli yok. Modelleri indir.".to_owned(),
                Engine::Failed(why) => format!("Başlatılamadı: {why}"),
            }
        };
        if s.note.is_empty() {
            state
        } else {
            format!("{state}\n{}", s.note)
        }
    })
}

/// Starts the engine on a thread unless it runs; missing models only show in the settings.
fn launch() {
    let config = match Config::new() {
        Ok(config) => config,
        Err(e) => return engine(Engine::Failed(e.to_string())),
    };
    let present = config.library.is_file() && config.model_dir.join("final.mdl").is_file();
    let whisper = config.command.as_ref().is_some_and(|c| {
        c.whisper.model.is_file() && c.whisper.server.is_file() && c.vad.model.is_file()
    });
    let generation = with(|s| {
        if s.voice.is_some() || s.engine == Engine::Starting {
            return None;
        }
        s.whisper = whisper;
        s.generation += 1;
        Some(s.generation)
    });
    let Some(generation) = generation else { return };
    if !present {
        return engine(Engine::Missing);
    }
    engine(Engine::Starting);
    // Starting registers the hotkey and waits for its thread, so it stays off the main thread.
    let spawned = thread::Builder::new()
        .name("nyx-voice-relay".into())
        .spawn(move || match Voice::start(config) {
            Ok((voice, events)) => {
                // Fails only while the app quits, and then the voice is dropped here.
                let _ = slint::invoke_from_event_loop(move || adopt(generation, voice));
                for event in events {
                    if slint::invoke_from_event_loop(move || heard(generation, event)).is_err() {
                        break;
                    }
                }
            }
            Err(e) => {
                let _ = slint::invoke_from_event_loop(move || {
                    if with(|s| s.generation) == generation {
                        engine(Engine::Failed(e.to_string()));
                    }
                });
            }
        });
    if let Err(e) = spawned {
        engine(Engine::Failed(e.to_string()));
    }
}

/// Stops the engine without waiting: its threads end on their own.
fn halt() {
    let voice = with(|s| {
        s.generation += 1;
        s.heard = None;
        s.ignoring = false;
        s.ticket += 1;
        s.engine = Engine::Off;
        s.voice.take()
    });
    if let Some(voice) = voice {
        let _ = thread::Builder::new()
            .name("nyx-voice-stop".into())
            .spawn(move || drop(voice));
    }
    show(NyxState::Idle, "", false);
    crate::shell::voice_changed();
}

fn engine(engine: Engine) {
    with(|s| s.engine = engine);
    crate::shell::voice_changed();
}

fn adopt(generation: u64, voice: Voice) {
    let stale = with(|s| s.generation != generation || !s.on);
    if stale {
        let _ = thread::Builder::new()
            .name("nyx-voice-stop".into())
            .spawn(move || drop(voice));
        return;
    }
    with(|s| {
        s.voice = Some(voice);
        s.gpu = None;
        s.engine = Engine::Running;
    });
    gpu(!island::covered_now());
    crate::shell::voice_changed();
}

fn heard(generation: u64, event: Event) {
    if with(|s| s.generation) != generation {
        return;
    }
    match event {
        Event::Wake {
            word: WakeWord::Kubra,
            ..
        } => {
            // shortcut: Kübra's privileged mode does not exist yet, so her wake word does nothing.
            with(|s| {
                s.ignoring = true;
                if let Some(voice) = &s.voice {
                    voice.cancel();
                }
            });
            show(NyxState::Error, "Kübra modu henüz hazır değil.", true);
        }
        Event::Wake { .. } => island::jump(),
        Event::State(state) => {
            let ignoring = with(|s| {
                s.heard = Some(state);
                if state == State::Idle {
                    std::mem::take(&mut s.ignoring)
                } else {
                    s.ignoring
                }
            });
            match state {
                _ if ignoring => {}
                State::Listening => {
                    gpu(!island::covered_now());
                    show(NyxState::Listening, "Dinliyorum…", false);
                }
                State::Processing => show(NyxState::Thinking, "Düşünüyorum…", false),
                // A command cancelled before it was said.
                State::Idle if mood() == Some(NyxState::Listening) => {
                    show(NyxState::Idle, "", false);
                }
                State::Idle => {}
            }
        }
        Event::Utterance { text, .. } => {
            if !with(|s| s.ignoring) {
                respond(&text);
            }
        }
        Event::Error(error) => {
            let fatal = matches!(
                error,
                VoiceError::Audio(_)
                    | VoiceError::Decode
                    | VoiceError::Grammar
                    | VoiceError::Thread(_)
                    | VoiceError::ModelMissing(_)
                    | VoiceError::LibraryMissing(_)
                    | VoiceError::ModelLoad(_)
            );
            let note: String = error.to_string().chars().take(MAX_NOTE).collect();
            with(|s| s.note = note);
            crate::shell::voice_changed();
            if fatal && matches!(mood(), Some(NyxState::Listening | NyxState::Thinking)) {
                show(NyxState::Error, "Ses alınamadı.", true);
            }
        }
    }
}

/// Runs what was said and shows the answer.
fn respond(text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return show(NyxState::Error, "Seni duyamadım.", true);
    }
    let scenes = scenes();
    let found = with(|s| {
        let intents = s.intents.get_or_insert_with(Intents::builtin);
        // Values the matcher refuses only keep scenes from being matched by voice.
        let _ = intents.set_query_values("scene.apply", &scenes);
        intents.match_text(text)
    });
    let Some(found) = found else {
        return show(NyxState::Error, "Bunu anlayamadım.", true);
    };
    let action = match command::action(&found) {
        Ok(action) => action,
        Err(why) => return show(NyxState::Error, why, true),
    };
    if action == Action::Stop {
        with(|s| s.ticket += 1);
        return show(NyxState::Idle, "", false);
    }
    let reply = found
        .reply
        .as_deref()
        .map_or_else(|| "Tamam.".to_owned(), command::sentence);
    let ticket = with(|s| {
        s.ticket += 1;
        s.ticket
    });
    // shortcut: replies are only shown; speak them here once the speech player exists.
    match command::run(action, reply, ticket) {
        Outcome::Done(reply) => show(NyxState::Happy, &reply, true),
        Outcome::Failed(why) => show(NyxState::Error, &why, true),
        Outcome::Running => show(NyxState::Thinking, "Düşünüyorum…", false),
    }
}

/// The answer of a command that ran on a thread.
pub fn finish(ticket: u64, result: Result<String, String>) {
    if with(|s| s.ticket) != ticket {
        return;
    }
    match result {
        Ok(reply) => show(NyxState::Happy, &reply, true),
        Err(why) => show(NyxState::Error, &why, true),
    }
}

/// Scene names as the matcher's `alias:id` values; names it would misread are left out.
fn scenes() -> Vec<String> {
    let scenes = app::with(|app| app.light.settings().scenes).unwrap_or_default();
    scenes
        .into_iter()
        .filter(|s| !s.name.contains(':') && s.name.trim() != "*" && !s.name.trim().is_empty())
        .take(64)
        .map(|s| format!("{}:{}", s.name, s.id))
        .collect()
}

fn mood() -> Option<NyxState> {
    with(|s| s.mood)
}

/// Shows `state` and `line` on the island; `timed` returns to idle after [`SHOW`].
fn show(state: NyxState, line: &str, timed: bool) {
    with(|s| s.mood = (state != NyxState::Idle).then_some(state));
    island::voice(state, line);
    AFTER.with(|after| {
        if timed {
            after.start(TimerMode::SingleShot, SHOW, || {
                show(NyxState::Idle, "", false);
            });
        } else {
            after.stop();
        }
    });
}

/// The mascot's listen button: listens, or cancels what it hears or does.
pub fn mic() {
    enum Click {
        Unavailable(&'static str),
        Listen,
        Cancel,
    }
    let click = with(|s| {
        let Some(voice) = &s.voice else {
            return Click::Unavailable(match s.engine {
                _ if !s.on => "Sesli komut kapalı.",
                Engine::Missing => "Ses modeli yok; Ayarlar'dan indir.",
                Engine::Starting => "Ses motoru açılıyor…",
                _ => "Ses motoru çalışmıyor.",
            });
        };
        let busy = matches!(s.heard, Some(State::Listening | State::Processing));
        if busy || matches!(s.mood, Some(NyxState::Thinking)) {
            voice.cancel();
            // A command being transcribed still sends its words; they are dropped.
            s.ignoring = busy;
            s.ticket += 1;
            Click::Cancel
        } else {
            voice.listen();
            Click::Listen
        }
    });
    match click {
        Click::Unavailable(why) => show(NyxState::Error, why, true),
        Click::Cancel => show(NyxState::Idle, "", false),
        Click::Listen => {}
    }
}

/// A full-screen window came or went.
pub fn covered(covered: bool) {
    gpu(!covered);
}

/// Whisper takes the GPU only while no game plays and nothing full-screen is in front.
fn gpu(free: bool) {
    let playing = app::with(|app| app.with_game(|g| g.live().playing))
        .flatten()
        .unwrap_or(false);
    let want = free && !playing;
    with(|s| {
        if let Some(voice) = &s.voice
            && s.gpu != Some(want)
        {
            s.gpu = Some(want);
            voice.set_gpu(want);
        }
    });
}

/// Fetches libvosk, the Turkish model, whisper and Silero on a thread, then starts the engine.
pub fn download() {
    let config = match Config::new() {
        Ok(config) => config,
        Err(e) => {
            with(|s| s.note = e.to_string());
            return crate::shell::voice_changed();
        }
    };
    let busy = with(|s| {
        let busy = s.download.is_some();
        if !busy {
            s.download = Some("İndirme başlıyor…".into());
            s.note.clear();
        }
        busy
    });
    if busy {
        return;
    }
    crate::shell::voice_changed();
    let spawned = thread::Builder::new()
        .name("nyx-voice-download".into())
        .spawn(move || {
            let say = |text: &'static str| {
                let _ = slint::invoke_from_event_loop(move || {
                    with(|s| s.download = Some(text.into()));
                    crate::shell::voice_changed();
                });
            };
            let steps = || {
                say("Ses motoru indiriliyor (1/3)…");
                nyx_voice::ensure_library(&config.library)?;
                say("Türkçe model indiriliyor (2/3)…");
                nyx_voice::ensure_model(&config.model_dir)?;
                if let Some(command) = &config.command {
                    say("Whisper ve Silero indiriliyor (3/3, yaklaşık 1,6 GB)…");
                    command.ensure()?;
                }
                Ok::<(), VoiceError>(())
            };
            let result = steps().map_err(|e| e.to_string());
            let _ = slint::invoke_from_event_loop(move || downloaded(result));
        });
    if let Err(e) = spawned {
        downloaded(Err(e.to_string()));
    }
}

fn downloaded(result: Result<(), String>) {
    let start = with(|s| {
        s.download = None;
        s.note = match &result {
            Ok(()) => String::new(),
            Err(why) => format!("İndirilemedi: {why}")
                .chars()
                .take(MAX_NOTE)
                .collect(),
        };
        s.on && s.voice.is_none()
    });
    if start {
        // A model that was missing is there now; a failed whisper step still leaves Vosk.
        with(|s| {
            if s.engine == Engine::Missing {
                s.engine = Engine::Off;
            }
        });
        launch();
    }
    crate::shell::voice_changed();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_say_why_voice_does_not_run() {
        with(|s| *s = Speech::default());
        assert_eq!(status(), "Kapalı.");
        with(|s| {
            s.on = true;
            s.engine = Engine::Missing;
        });
        assert_eq!(status(), "Ses modeli yok. Modelleri indir.");
        with(|s| {
            s.engine = Engine::Running;
            s.note = "mikrofon: yok".into();
        });
        assert!(status().starts_with("Hazır. Whisper yok"));
        assert!(status().ends_with("\nmikrofon: yok"));
        with(|s| s.download = Some("Türkçe model indiriliyor (2/3)…".into()));
        assert!(status().starts_with("Türkçe model"));
        with(|s| *s = Speech::default());
    }

    #[test]
    fn a_late_answer_of_an_older_command_is_dropped() {
        with(|s| {
            *s = Speech::default();
            s.ticket = 2;
        });
        finish(1, Ok("Ses %50.".into()));
        assert_eq!(mood(), None);
        with(|s| *s = Speech::default());
    }
}
