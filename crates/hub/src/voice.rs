//! Spoken commands. While "Sesli komut" is on, the voice engine hears the wake word, the
//! push-to-talk hotkey and the mascot's listen button on threads of its own; its events come to
//! the main thread, where Nyx shows them and the command runs. No audio is kept; transcripts are
//! written only to the command log, and only while the user has turned it on.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
        mpsc::RecvTimeoutError,
    },
    thread,
    time::{Duration, Instant},
};

use nyx_intent::{Intents, Match, Slot};
use nyx_light::{app, ui::NyxState};
use nyx_memory::Role;
use nyx_voice::{Complete, Config, Event, State, Trigger, Voice, VoiceError, WakeWord};
use slint::{Timer, TimerMode};

use crate::{
    cloud,
    command::{self, Action, Outcome, Wireless},
    commands_log::{self, Tier},
    guess, island, memory, paths,
    settings::HubPrefs,
    site, timer, weather,
};

/// How long an answer or a failure stays in the pill at least; a long one stays until it was read.
const SHOW: Duration = Duration::from_secs(3);
/// How often a relay with no events looks whether the app ends.
const RELAY_CHECK: Duration = Duration::from_millis(100);
/// How long nothing may cover the screen before whisper takes the GPU back.
const GPU_BACK: Duration = Duration::from_secs(2);
const SCENE_NOTE: &str = "Sahneler sesle seçilemiyor: ";
/// The longest engine message the settings page shows, in characters.
const MAX_NOTE: usize = 300;
/// The most of an unmatched sentence the island repeats, in characters.
const MAX_HEARD: usize = 40;
/// How long Nyx waits for the answer to her question to begin, no wake word needed.
const FOLLOW_UP: Duration = Duration::from_secs(8);
/// The engine ends the listen itself; this only closes a dialog whose listen never reports back.
const ANSWER_CAP: Duration = Duration::from_secs(60);
/// How often the end of her spoken question is looked for.
const SPEECH_TICK: Duration = Duration::from_millis(100);
/// How long her question may take to begin before the listen starts anyway (10 s with the tick).
const SPEECH_WAIT: u32 = 100;
/// The most a question still being spoken holds the listen back (30 s).
const SPEECH_CAP: u32 = 300;
/// Quiet ticks after her question before the listen, so the room's echo of it is over.
const ECHO_GAP: u32 = 3;
/// The most a timer's result waits for its turn, so a state that never ends cannot hold it.
const HOLD_MAX: Duration = Duration::from_secs(120);
/// The most questions Nyx asks for one request.
const MAX_QUESTIONS: u8 = 2;
/// The most of a request and its answers the cloud gets, in characters.
const MAX_JOINED: usize = 300;
const MAX_ANSWER_PART: usize = 100;
const GIVE_UP: &str = "Tam anlayamadım, sonra tekrar söyle.";
pub const HOTKEY: &str = "Win+Alt+N";
const SITE_REPLY: &str = "Site açılıyor.";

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

/// A request Nyx asks questions about: the sentence so far and how many she asked.
#[derive(Debug, PartialEq)]
struct Dialog {
    said: String,
    asked: u8,
    /// The listen for the answer has begun; the words it brings are the answer.
    listening: bool,
    /// The engine reported that listen; its next idle ends it.
    opened: bool,
    /// What a yes to "… mi dedin?" runs, and its reply.
    confirm: Option<(Action, String)>,
}

#[derive(Default)]
struct Speech {
    prefs: Option<PathBuf>,
    on: bool,
    voice: Option<Voice>,
    /// Counts engine starts, so events of a stopped engine are dropped.
    generation: u64,
    engine: Engine,
    /// A `Voice::start` runs on its thread; no second one may start until it answers.
    starting: bool,
    /// libvosk and the model folder the engine runs on; errors about them stop it for good.
    vosk: Option<(PathBuf, PathBuf)>,
    /// A game was playing when the light last refreshed.
    playing: bool,
    /// What the engine last said it does.
    heard: Option<State>,
    /// What Nyx shows.
    mood: Option<NyxState>,
    /// The command now heard was cancelled, or began with "Kübra" while she is off: its events
    /// are dropped until the engine is idle again.
    ignoring: bool,
    /// The command now heard began with "Kübra" and goes to her.
    kubra: bool,
    /// A listen for Kübra's code was asked (`false`) and has begun (`true`). Until it ends, words
    /// it brings that Kübra no longer waits for are dropped unseen: a late code never leaks.
    code: Option<bool>,
    /// A wake word came while Nyx spoke: that command is her own echo, so its states and wake
    /// words are dropped until the engine is idle. Words of the hotkey or the button still run.
    echo: bool,
    /// Counts commands, so the late answer of an older one is dropped.
    ticket: u64,
    gpu: Option<bool>,
    /// Whisper is there; without it Vosk recognises commands.
    whisper: bool,
    /// The language model for sentences the rules miss is there.
    llm: bool,
    /// seda is there to take commands on the CPU while whisper cannot have the GPU.
    seda: bool,
    /// What a running download does.
    download: Option<String>,
    /// The last problem the engine or a download reported.
    note: String,
    /// Why the choice could not be kept, until a save works.
    save_error: String,
    /// Engines being dropped on threads of their own; each lets go of Win+Alt+N when it ends.
    retiring: Vec<thread::JoinHandle<()>>,
    /// The threads that start engines and pass their events on; joined at the end.
    relays: Vec<thread::JoinHandle<()>>,
    /// Set at the end, so every relay stops within [`RELAY_CHECK`] of it.
    quitting: Arc<AtomicBool>,
    intents: Option<Intents>,
    /// The ticket of the sentence the local model is thinking about, and what to show if it
    /// cannot map it either.
    guess: Option<(u64, String, String)>,
    /// The cloud help the user chose in the settings.
    cloud: cloud::Provider,
    /// The user's site names, read with the other choices at the start.
    sites: Option<BTreeMap<String, String>>,
    /// The question Nyx asked and waits to have answered, if any.
    dialog: Option<Dialog>,
    /// Bluetooth offs by ticket, logged once their answer says whether they ran.
    unlogged: Vec<(u64, String)>,
    /// Timers' results that wait for Nyx to stop listening and answering.
    held: Vec<(NyxState, String)>,
    /// When the first of them began to wait.
    held_since: Option<Instant>,
    /// Her last question, to tell a password said as its answer.
    question: String,
    /// The sentence that was the latest at the last "Hepsini sil": nothing more of it is kept.
    wiped: Option<u64>,
    /// The files or folders the open question is about; the answer picks one here, not in the cloud.
    choice: Option<paths::Choice>,
}

thread_local! {
    static SPEECH: RefCell<Speech> = RefCell::default();
    static AFTER: Timer = Timer::default();
    /// Waits for a question to be spoken, then for its answer.
    static FOLLOW: Timer = Timer::default();
    /// Looks for the end of a listen a timer's result waits for.
    static HELD: Timer = Timer::default();
    static GPU_LATER: Timer = Timer::default();
}

fn with<R>(f: impl FnOnce(&mut Speech) -> R) -> R {
    SPEECH.with_borrow_mut(f)
}

/// Reads the choice kept at `prefs` and starts the engine when it is on.
pub fn start(prefs: PathBuf) {
    let HubPrefs {
        voice: on,
        sites,
        cloud: provider,
        command_log,
        memory,
        folders,
        city,
        ..
    } = HubPrefs::load(&prefs);
    paths::set_roots(folders);
    weather::set_city(city);
    commands_log::set_on(command_log);
    commands_log::learn();
    memory::set_on(memory);
    with(|s| {
        s.prefs = Some(prefs);
        s.on = on;
        s.sites = Some(sites);
        s.cloud = provider;
    });
    if provider != cloud::Provider::Off {
        cloud::refresh();
    }
    app::on_refresh(|| {
        game_changed();
        crate::shell::light_changed();
    });
    if on {
        launch();
    }
}

/// Stops the engine at the end; waits for its threads, so only after the event loop.
pub fn stop() {
    let (voice, threads) = with(|s| {
        s.generation += 1;
        s.quitting.store(true, Ordering::Release);
        let mut threads = std::mem::take(&mut s.retiring);
        threads.append(&mut s.relays);
        (s.voice.take(), threads)
    });
    drop(voice);
    for thread in threads {
        let _ = thread.join();
    }
    guess::stop();
    cloud::stop();
}

/// The cloud help chosen in the settings, as their list's index.
pub fn cloud_index() -> i32 {
    with(|s| s.cloud.index())
}

/// Chooses the cloud help and keeps the choice; turning it on checks the accounts again.
pub fn set_cloud(index: i32) {
    let provider = cloud::Provider::from_index(index);
    let path = with(|s| {
        s.cloud = provider;
        s.prefs.clone()
    });
    if provider != cloud::Provider::Off {
        cloud::refresh();
    }
    let saved = path.map_or(Ok(()), |path| {
        let mut prefs = HubPrefs::load(&path);
        prefs.cloud = provider;
        prefs.save(&path)
    });
    let error = saved.err().map_or_else(String::new, |e| {
        format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner.")
    });
    with(|s| s.save_error = error);
    crate::shell::voice_changed();
}

pub fn enabled() -> bool {
    with(|s| s.on)
}

pub fn command_log() -> bool {
    commands_log::on()
}

/// Turns the command log on or off and keeps the choice; what it holds stays until "Kaydı sil".
pub fn set_command_log(on: bool) {
    commands_log::set_on(on);
    commands_log::learn();
    let saved = with(|s| s.prefs.clone()).map_or(Ok(()), |path| {
        let mut prefs = HubPrefs::load(&path);
        prefs.command_log = on;
        prefs.save(&path)
    });
    let error = saved.err().map_or_else(String::new, |e| {
        format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner.")
    });
    with(|s| s.save_error = error);
    crate::shell::voice_changed();
}

pub fn memory() -> bool {
    memory::on()
}

/// Turns the memory on or off and keeps the choice; what it holds stays until "Hepsini sil".
pub fn set_memory(on: bool) {
    memory::set_on(on);
    let saved = with(|s| s.prefs.clone()).map_or(Ok(()), |path| {
        let mut prefs = HubPrefs::load(&path);
        prefs.memory = on;
        prefs.save(&path)
    });
    let error = saved.err().map_or_else(String::new, |e| {
        format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner.")
    });
    with(|s| s.save_error = error);
    crate::shell::voice_changed();
}

/// Deletes everything remembered; what the latest sentence still brings is not kept after it.
pub fn forget_memory() {
    with(|s| s.wiped = Some(s.ticket));
    memory::forget_all();
}

/// Keeps something said about the latest sentence, unless the memory was emptied since it was said.
fn keep(role: Role, text: &str) {
    if with(|s| s.wiped != Some(s.ticket)) {
        memory::episode(role, text);
    }
}

/// Keeps a wake word's sentence (an empty `why`, see [`respond`]) once it was surely meant for
/// Nyx; any other was kept when it was said.
fn keep_meant(text: &str, why: &str) {
    if why.is_empty() {
        keep(Role::User, text);
    }
}

/// Deletes the command log.
pub fn clear_command_log() {
    commands_log::clear();
}

/// Opens the command log's folder in Explorer.
pub fn open_command_log() {
    let opened = commands_log::folder().and_then(|dir| {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let explorer = std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
            .join("explorer.exe");
        std::process::Command::new(explorer)
            .arg(&dir)
            .spawn()
            .map(drop)
            .map_err(|e| e.to_string())
    });
    if let Err(why) = opened {
        noted(format!("Klasör açılamadı: {why}"));
    }
}

/// Shows `text` under the voice status in the settings.
pub fn noted(text: String) {
    with(|s| s.note = text.chars().take(MAX_NOTE).collect());
    crate::shell::voice_changed();
}

pub fn downloading() -> bool {
    with(|s| s.download.is_some())
}

/// How much "Modelleri indir" fetches when nothing is there yet, such as "6,1 GB".
pub fn download_size() -> String {
    let bytes = nyx_voice::download_size() + nyx_tts::download_size();
    let tenths = (bytes + (1 << 30) / 20) / ((1 << 30) / 10);
    format!("{},{} GB", tenths / 10, tenths % 10)
}

/// Turns spoken commands on or off and keeps the choice; [`save_error`] says if it was not kept.
pub fn set_enabled(on: bool) {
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
    let error = saved.err().map_or_else(String::new, |e| {
        format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner.")
    });
    with(|s| s.save_error = error);
}

/// Which recognizer takes commands now, for the Asistan page.
pub fn recognizer() -> String {
    with(|s| {
        if !s.on || s.engine != Engine::Running {
            return "Çalışmıyor".to_owned();
        }
        match (s.whisper, s.gpu, s.seda) {
            (true, Some(false), true) => "seda, işlemcide (oyun ya da tam ekran var)".to_owned(),
            (true, Some(false), false) => "Vosk (oyun ya da tam ekran var)".to_owned(),
            (true, Some(true), _) => "Whisper, ekran kartında".to_owned(),
            (true, None, _) => "Whisper".to_owned(),
            (false, _, _) => "Vosk".to_owned(),
        }
    })
}

/// The local language model for sentences the rules miss is there.
pub fn local_model() -> bool {
    with(|s| s.llm)
}

/// Why the last choice could not be kept, empty once a save worked.
pub fn save_error() -> String {
    with(|s| s.save_error.clone())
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
                Engine::Running if s.whisper && !s.llm => {
                    "Hazır. Yapay zekâ yok; serbest cümleler için Modelleri indir.".to_owned()
                }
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
    let mut config = match Config::new() {
        Ok(config) => config,
        Err(e) => return engine(Engine::Failed(e.to_string())),
    };
    config.complete = Some(Complete::new(|text| {
        // What Kübra waits for, such as her code, is not looked at.
        !crate::kubra::waits() && whole(text)
    }));
    let present = config.library.is_file() && config.model_dir.join("final.mdl").is_file();
    let whisper = config.command.as_ref().is_some_and(|c| {
        c.whisper.model.is_file() && c.whisper.server.is_file() && c.vad.model.is_file()
    });
    let llm = nyx_voice::llm::Paths::new().is_ok_and(|paths| paths.present());
    let seda = config
        .command
        .as_ref()
        .is_some_and(|c| c.seda.library.is_file() && c.seda.model.join("tokens.txt").is_file());
    let generation = with(|s| {
        if s.voice.is_some() || s.starting {
            return None;
        }
        s.whisper = whisper;
        s.llm = llm;
        s.seda = seda;
        s.note.clear();
        s.retiring.retain(|engine| !engine.is_finished());
        s.relays.retain(|relay| !relay.is_finished());
        s.generation += 1;
        s.starting = present;
        s.vosk = Some((config.library.clone(), config.model_dir.clone()));
        // Without models nothing starts, and the engines still being dropped stay listed.
        let retiring = if present {
            std::mem::take(&mut s.retiring)
        } else {
            Vec::new()
        };
        Some((s.generation, retiring, s.quitting.clone()))
    });
    let Some((generation, retiring, quitting)) = generation else {
        // The start under way is taken once it answers, if voice is still on then.
        if with(|s| s.starting) {
            engine(Engine::Starting);
        }
        return;
    };
    if !present {
        return engine(Engine::Missing);
    }
    engine(Engine::Starting);
    // Starting registers the hotkey and waits for its thread, so it stays off the main thread.
    let spawned = thread::Builder::new()
        .name("nyx-voice-relay".into())
        .spawn(move || {
            // An engine still being dropped holds Win+Alt+N; the new one registers it after.
            for engine in retiring {
                let _ = engine.join();
            }
            if !quitting.load(Ordering::Acquire) {
                relay(generation, config, &quitting);
            }
        });
    match spawned {
        Ok(relay) => with(|s| s.relays.push(relay)),
        Err(e) => {
            with(|s| s.starting = false);
            engine(Engine::Failed(e.to_string()));
        }
    }
}

/// Starts the engine and hands its events to the main thread until it stops or the app ends.
fn relay(generation: u64, config: Config, quitting: &AtomicBool) {
    match Voice::start(config) {
        // The app ended while it started: nobody would take it.
        Ok((voice, _)) if quitting.load(Ordering::Acquire) => drop(voice),
        Ok((voice, events)) => {
            // Fails only while the app quits, and then the voice is dropped here.
            let _ = slint::invoke_from_event_loop(move || adopt(generation, voice));
            // shortcut: a voice handed over just as the loop ended lives on in its unrun
            // closure until the process exits; whisper's job object still ends with it.
            while !quitting.load(Ordering::Acquire) {
                match events.recv_timeout(RELAY_CHECK) {
                    Ok(event) => {
                        if slint::invoke_from_event_loop(move || heard(generation, event)).is_err()
                        {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        }
        Err(e) => {
            let _ = slint::invoke_from_event_loop(move || {
                let on = with(|s| {
                    s.starting = false;
                    s.on
                });
                engine(if on {
                    Engine::Failed(e.to_string())
                } else {
                    Engine::Off
                });
            });
        }
    }
}

/// Stops the engine without waiting: its threads end on their own.
fn halt() {
    let voice = with(|s| {
        // A start under way keeps its number: turned on again before it answers, it is taken.
        if !s.starting {
            s.generation += 1;
        }
        s.heard = None;
        s.ignoring = false;
        s.echo = false;
        // Its events are dropped from here on, so the listen for a code never reports its end.
        s.code = None;
        s.ticket += 1;
        s.engine = Engine::Off;
        s.note.clear();
        s.voice.take()
    });
    GPU_LATER.with(Timer::stop);
    end_dialog();
    if let Some(voice) = voice {
        retire(voice);
    }
    show(NyxState::Idle, "", false);
    crate::shell::voice_changed();
}

/// Drops an engine on a thread of its own, since dropping waits for its threads.
fn retire(voice: Voice) {
    // Without a thread the closure, and the voice in it, is dropped here and waits.
    let dropping = thread::Builder::new()
        .name("nyx-voice-stop".into())
        .spawn(move || drop(voice));
    if let Ok(engine) = dropping {
        with(|s| {
            s.retiring.retain(|engine| !engine.is_finished());
            s.retiring.push(engine);
        });
    }
}

fn engine(engine: Engine) {
    with(|s| s.engine = engine);
    crate::shell::voice_changed();
}

/// Takes the engine a start brought, unless voice was turned off meanwhile. Turned off and on
/// again, this start counts as the new one.
fn adopt(generation: u64, voice: Voice) {
    let stale = with(|s| {
        s.starting = false;
        !s.on || s.voice.is_some() || s.generation != generation
    });
    if stale {
        return retire(voice);
    }
    with(|s| {
        s.voice = Some(voice);
        s.gpu = None;
        s.heard = None;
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
        } if !crate::kubra::usable() => {
            with(|s| {
                s.ignoring = true;
                s.kubra = false;
                if let Some(voice) = &s.voice {
                    voice.cancel();
                }
            });
            show(
                NyxState::Error,
                "Kübra kapalı; Ayarlar > Sistem'den aç.",
                true,
            );
        }
        Event::Wake { word, .. } => {
            let speaking = crate::speech::speaking();
            with(|s| s.kubra = word == WakeWord::Kubra && !speaking);
            wake(speaking);
        }
        Event::State(state) => {
            let unanswered = with(|s| {
                let Some(dialog) = s.dialog.as_mut().filter(|d| d.listening) else {
                    return false;
                };
                dialog.opened |= state == State::Listening;
                state == State::Idle && dialog.opened
            });
            let ignoring = with(|s| {
                s.heard = Some(state);
                if state == State::Idle {
                    s.echo = false;
                    s.kubra = false;
                    // The Idle of the command that asked for the code comes before its listen.
                    if s.code == Some(true) {
                        s.code = None;
                    }
                    std::mem::take(&mut s.ignoring)
                } else {
                    if state == State::Listening && s.code == Some(false) {
                        s.code = Some(true);
                    }
                    s.ignoring || s.echo
                }
            });
            match state {
                _ if ignoring => {}
                State::Listening => {
                    crate::speech::stop();
                    crate::speech::warm();
                    gpu(!island::covered_now());
                    let line = crate::kubra::listening_line()
                        .or_else(|| with(|s| s.kubra).then_some("Kübra dinliyor…"))
                        .unwrap_or("Dinliyorum…");
                    show(NyxState::Listening, line, false);
                }
                State::Processing => show(NyxState::Thinking, "Düşünüyorum…", false),
                // A command cancelled before it was said.
                State::Idle if mood() == Some(NyxState::Listening) => {
                    show(NyxState::Idle, "", false);
                }
                State::Idle => {}
            }
            // Nothing was said: the dialog ends without a word.
            if unanswered {
                end_dialog();
                show(NyxState::Idle, "", false);
            }
        }
        Event::Utterance { text, by, .. } => {
            // A code or a cancel for Kübra is hers alone: never shown, repeated or kept.
            if crate::kubra::wants_speech() {
                return crate::kubra::spoken(text);
            }
            if by == Trigger::Listen && with(|s| s.code.is_some()) {
                return nyx_kubra::code::wipe(text);
            }
            if with(|s| s.ignoring || (s.echo && by == Trigger::Wake)) {
                return;
            }
            // Meant for Kübra but not brought by her wake word: neither run, kept nor sent.
            if !with(|s| s.kubra) && crate::kubra::named(&text) {
                end_dialog();
                return show(NyxState::Error, "Kübra için önce adını söyle, bekle.", true);
            }
            if by == Trigger::Listen && with(|s| s.dialog.as_ref().is_some_and(|d| d.listening)) {
                return follow_up(&text);
            }
            if with(|s| std::mem::take(&mut s.kubra)) {
                island::said(&text);
                crate::kubra::request(&text);
            } else {
                respond(&text, by);
            }
        }
        Event::Error(error) => {
            let note: String = error.to_string().chars().take(MAX_NOTE).collect();
            let fatal_voice = with(|s| {
                let vosk = |path: &PathBuf| {
                    s.vosk
                        .as_ref()
                        .is_some_and(|(library, model)| path == library || path == model)
                };
                // Whisper and Silero only fall back to Vosk, and the microphone is reopened. Before
                // its first state the engine has only loaded Vosk, so a library error then is
                // libvosk's; Silero loads only once a command begins.
                let fatal = match &error {
                    VoiceError::Grammar | VoiceError::Thread(_) => true,
                    VoiceError::Library(_) => s.heard.is_none(),
                    VoiceError::ModelMissing(path)
                    | VoiceError::LibraryMissing(path)
                    | VoiceError::ModelLoad(path) => vosk(path),
                    _ => false,
                };
                if !fatal {
                    s.note = note;
                    return None;
                }
                s.engine = Engine::Failed(note);
                s.dialog = None;
                s.generation += 1;
                s.heard = None;
                s.ignoring = false;
                s.echo = false;
                s.code = None;
                Some(s.voice.take())
            });
            crate::shell::voice_changed();
            let fatal = fatal_voice.is_some();
            // The broken engine goes, so a download or a new start can bring a working one.
            if let Some(Some(voice)) = fatal_voice {
                retire(voice);
            }
            if fatal {
                show(NyxState::Error, "Ses motoru çalışmıyor.", true);
            } else if matches!(error, VoiceError::Audio(_)) {
                show(NyxState::Error, "Mikrofon açılamadı.", true);
            }
        }
    }
}

/// A wake word heard while Nyx speaks is most likely her own voice: its command is dropped. The
/// hotkey and the mascot's button do not wake this way, so they still cut her off and listen.
fn wake(speaking: bool) {
    if !speaking {
        return island::jump();
    }
    with(|s| {
        s.echo = true;
        if let Some(voice) = &s.voice {
            voice.cancel();
        }
    });
}

/// Runs what was said and shows the answer. A sentence the wake word brought that nothing maps
/// was most likely talk to someone else, so it is dropped quietly instead of answered.
fn respond(text: &str, by: Trigger) {
    // A new sentence ends any question still open.
    end_dialog();
    let text = text.trim();
    // Only punctuation or noise marks is nothing to repeat back.
    if !text.chars().any(char::is_alphanumeric) {
        return match by {
            Trigger::Wake => show(NyxState::Idle, "", false),
            _ => show(NyxState::Error, "Seni duyamadım.", true),
        };
    }
    // A real sentence ends a task of several steps; noise does not.
    crate::plan::cancel();
    island::said(text);
    // A screen task's stop, its approval's cancel or a new "ekranda …" goal.
    if crate::screen::heard(text, by == Trigger::Wake) {
        return;
    }
    // "hatırla …", "unut …": the memory's own commands, answered without a model.
    if let Some(command) = memory::parse(text) {
        let ticket = with(|s| {
            s.ticket += 1;
            s.ticket
        });
        return memory::run(command, move |done| {
            // A newer sentence is on the island by now.
            if with(|s| s.ticket) != ticket {
                return;
            }
            match done {
                Ok(reply) => show(NyxState::Happy, &reply, true),
                Err(why) => show(NyxState::Error, &why, true),
            }
        });
    }
    // What the user wrote for the same words with "Düzelt" is taken as said from here on.
    let learned = commands_log::learned(text);
    let text = learned.as_deref().unwrap_or(text);
    // "uyarıları kapat" and the daily briefing, answered without a model.
    if let Some(outcome) = watched(text) {
        return shown(outcome);
    }
    // "yarın yağmur yağacak mı": looked up, never guessed by a model.
    if let Some(ask) = nyx_weather::ask(text) {
        memory::episode(Role::User, text);
        let action = Action::Weather(ask);
        ran(text, &action);
        return act(action, String::new());
    }
    let (delayed, ruled) = rules(text);
    let why = match ruled {
        Some(Ok((action, reply))) => {
            memory::episode(Role::User, text);
            ran(text, &action);
            return act(action, reply);
        }
        Some(Err(command::WHICH_LIST)) => {
            memory::episode(Role::User, text);
            outdate();
            return ask_user(text, command::WHICH_LIST);
        }
        // An empty answer is the quiet drop; see [`missed`].
        Some(Err(command::UNCLEAR)) | None if by == Trigger::Wake => String::new(),
        Some(Err(why)) => why.to_owned(),
        None => unmatched(text),
    };
    // A wake word's sentence nothing maps yet may be talk to someone else: see [`keep_meant`].
    if !why.is_empty() {
        memory::episode(Role::User, text);
    }
    // The models cannot keep a delay, so a timed sentence the rules missed ends here.
    if delayed {
        let why = if why.is_empty() { "" } else { TIMED_MISS };
        return missed(text, why);
    }
    let aliases = sites();
    if let Some(url) = site::heard(text, &aliases) {
        if why.is_empty() {
            memory::episode(Role::User, text);
        }
        let action = Action::Site(url);
        commands_log::record(text, Tier::Site, std::slice::from_ref(&action));
        return act(action, SITE_REPLY.to_owned());
    }
    if let Some(wish) = paths::heard(text) {
        if why.is_empty() {
            memory::episode(Role::User, text);
        }
        let action = Action::Path(wish);
        commands_log::record(text, Tier::Rule, std::slice::from_ref(&action));
        return act(action, String::new());
    }
    if let Some((action, reply, meant)) = perhaps(text) {
        if why.is_empty() {
            memory::episode(Role::User, text);
        }
        return ask_whether(text, &meant, action, reply);
    }
    // The rules missed: the local model gets a try, then the cloud if the user turned it on,
    // and `why` is the answer if they miss too. Joined commands and questions go to the cloud
    // at once, as the local model only maps one command.
    let ticket = with(|s| {
        s.ticket += 1;
        s.guess = Some((s.ticket, why.clone(), text.to_owned()));
        s.ticket
    });
    let gpu = !island::covered_now() && !game_playing();
    let local = with(|s| s.llm) && !(cloud_on() && cloud::complex(text));
    let asked = if local {
        guess::ask(text, aliases, gpu, ticket)
    } else {
        ask_cloud(text, aliases, ticket, true)
    };
    if asked {
        show(NyxState::Thinking, "Düşünüyorum…", false);
    } else {
        missed(text, &why);
    }
}

/// A model still at an older sentence must not answer into the question about to be asked.
fn outdate() {
    with(|s| {
        s.ticket += 1;
        s.guess = None;
    });
}

/// Does what [`crate::watch`] takes, under a ticket of its own; `None` when it is not for it.
fn watched(text: &str) -> Option<Outcome> {
    let ticket = with(|s| s.ticket) + 1;
    let outcome = crate::watch::heard(text, ticket)?;
    with(|s| s.ticket = ticket);
    Some(outcome)
}

/// The command `text` may have meant, its reply and the sentence it would be, when one name
/// was heard too far off to run it unasked.
fn perhaps(text: &str) -> Option<(Action, String, String)> {
    let (found, repair) = with(|s| {
        let intents = s.intents.get_or_insert_with(Intents::builtin);
        intents.match_sound(text)
    })?;
    let reply = found.reply.as_deref().map(command::sentence);
    let action = command::action(&found).ok()?;
    Some((
        action,
        reply.unwrap_or_else(|| "Tamam.".to_owned()),
        repair.text,
    ))
}

/// A rule's command and its reply, or why it is refused; `None` when no rule matches.
type Ruled = Option<Result<(Action, String), &'static str>>;

/// What the rules make of `text`, and whether it names a delay.
fn rules(text: &str) -> (bool, Ruled) {
    // "ışıkları 20 saniye sonra kapat": the table sees the command without its delay.
    let (delay, said) =
        timer::split(text).map_or((None, text.to_owned()), |(s, rest)| (Some(s), rest));
    let scenes = scenes();
    let found = with(|s| {
        let intents = s.intents.get_or_insert_with(Intents::builtin);
        // Only more than its limit of values is refused; scenes() stays far below it.
        let before = s.note.clone();
        match intents.set_query_values("scene.apply", &scenes) {
            Err(e) => s.note = format!("{SCENE_NOTE}{e}"),
            Ok(()) if s.note.starts_with(SCENE_NOTE) => s.note.clear(),
            Ok(()) => {}
        }
        // A name written by ear ("bülü tutaç") counts only when it is surely the one meant.
        let by_ear = || {
            let (found, repair) = intents.match_sound(&said)?;
            repair.sure.then_some(found)
        };
        // "Skapova çal" names no other thing Nyx plays.
        let song = || {
            Some(Match {
                intent: "spotify.play".to_owned(),
                slots: [("query".to_owned(), Slot::Text(intents.song(&said)?))].into(),
                score: 0.0,
                reply: None,
            })
        };
        let found = intents.match_text(&said).or_else(by_ear).or_else(song);
        (found, s.note != before)
    });
    let (found, noted) = found;
    if noted {
        crate::shell::voice_changed();
    }
    let ruled = found.map(|found| {
        let reply = found
            .reply
            .as_deref()
            .map_or_else(|| "Tamam.".to_owned(), command::sentence);
        command::action(&found)
            .and_then(|action| timer::delayed(delay, action))
            .map(|action| (action, reply))
    });
    (delay.is_some(), ruled)
}

/// The verbs that end an order; Turkish puts them last, so a sentence that ends in one is whole
/// even when no rule knows what it names ("Skapova çal").
const ORDERS: &[&str] = &[
    "aç",
    "kapat",
    "çal",
    "oynat",
    "durdur",
    "yap",
    "ara",
    "arat",
    "izle",
    "dinle",
    "başlat",
    "çalıştır",
    "geç",
    "git",
    "gir",
    "getir",
    "göster",
    "kıs",
    "artır",
    "azalt",
    "söndür",
    "yak",
    "ayarla",
    "değiştir",
    "döndür",
    "söyle",
    "anlat",
    "oku",
    "oluştur",
];

/// Whether `text` is a whole order, question or bare yes or no, so the engine need not wait for
/// more of it; on the engine's thread.
fn whole(text: &str) -> bool {
    /// The rules' table and the verbs' keys; a check must not wait for the main thread's table.
    static RULES: LazyLock<(Intents, Vec<String>)> = LazyLock::new(|| {
        let verbs = ORDERS.iter().map(|v| nyx_intent::key(v)).collect();
        (Intents::builtin(), verbs)
    });
    let (rules, verbs) = &*RULES;
    let said = timer::split(text).map_or_else(|| text.to_owned(), |(_, rest)| rest);
    let keys = nyx_intent::key(&said);
    let several = said.split_whitespace().nth(1).is_some();
    let ends = keys
        .rsplit(' ')
        .next()
        .is_some_and(|last| verbs.iter().any(|v| v == last));
    (several && (ends || said.trim_end().ends_with('?')))
        || rules.match_text(&said).is_some()
        || rules.match_sound(&said).is_some()
        || ["evet", "hayır"].contains(&nyx_intent::normalize(text).as_str())
        || nyx_weather::ask(text).is_some()
        || crate::watch::parse(text).is_some()
}

/// A Bluetooth off, which may only warn; only the rules map it, never a model.
const BLUETOOTH_OFF: Action = Action::Radio(Wireless::Bluetooth, false);

/// Logs a rule's command about to run. A Bluetooth off waits for its answer, under the ticket
/// [`act`] takes next.
fn ran(text: &str, action: &Action) {
    if *action == BLUETOOTH_OFF {
        with(|s| s.unlogged.push((s.ticket + 1, text.to_owned())));
    } else {
        commands_log::record(text, Tier::Rule, std::slice::from_ref(action));
    }
}

/// Logs the Bluetooth off of `ticket`, if it was one, by whether it only warned.
fn log_bluetooth(ticket: u64, warned: bool) {
    let text = with(|s| {
        let at = s.unlogged.iter().position(|(t, _)| *t == ticket)?;
        Some(s.unlogged.remove(at).1)
    });
    if let Some(text) = text {
        let tier = if warned { Tier::Warned } else { Tier::Rule };
        commands_log::record(&text, tier, &[BLUETOOTH_OFF]);
    }
}

/// Nothing mapped `text`: shows and speaks `why`, or, when it is empty, drops back to idle
/// without a word and logs the sentence as dropped, not as a command.
fn missed(text: &str, why: &str) {
    if why.is_empty() {
        commands_log::record(text, Tier::Dropped, &[]);
        return show(NyxState::Idle, "", false);
    }
    commands_log::record(text, Tier::None, &[]);
    log_give_up(why);
    show(NyxState::Error, why, true);
}

/// Nyx's give-up line is logged beside the sentence she gave up on.
fn log_give_up(why: &str) {
    if why == GIVE_UP {
        commands_log::record(why, Tier::GaveUp, &[]);
    }
}

/// The local model or the cloud failed on `text`: `why` is shown and spoken, or, for a sentence
/// the wake word brought, the island only shows the error face, as it may have been chatter.
fn failed(text: &str, why: &str) {
    commands_log::record(text, Tier::None, &[]);
    log_give_up(why);
    show(NyxState::Error, why, true);
}

/// What Kübra may ask when her rules miss: whether the local model is there and may use the
/// GPU, and the cloud help in use, if any.
pub(crate) fn helpers() -> (bool, bool, Option<cloud::Provider>) {
    let gpu = !island::covered_now() && !game_playing();
    (with(|s| s.llm), gpu, cloud_on().then(|| with(|s| s.cloud)))
}

/// Listens for Kübra's spoken code without a wake word; `false` when the engine is not running.
pub(crate) fn listen_code() -> bool {
    crate::speech::stop();
    with(|s| {
        let running = s.engine == Engine::Running;
        match &s.voice {
            Some(voice) if running && voice.listen_code() => {
                s.ignoring = false;
                s.echo = false;
                s.kubra = false;
                s.code = Some(false);
                true
            }
            _ => false,
        }
    })
}

/// Kübra stopped waiting for her code: the listen for it is cancelled, and whatever it still
/// brings is dropped.
pub(crate) fn end_code_listen() {
    with(|s| {
        if let (Some(_), Some(voice)) = (s.code, &s.voice) {
            voice.cancel();
        }
    });
}

/// The cloud help the user chose, if its CLI is signed in.
fn cloud_on() -> bool {
    cloud::usable(with(|s| s.cloud), cloud::accounts())
}

/// Hands the sentence to the cloud when it is on, with the memory's notes once they are read;
/// `false` when it is off. A cloud that cannot start answers through [`helped`].
fn ask_cloud(text: &str, aliases: BTreeMap<String, String>, ticket: u64, may_ask: bool) -> bool {
    if !cloud_on() {
        return false;
    }
    if !memory::on() {
        return cloud::ask(
            with(|s| s.cloud),
            text,
            aliases,
            ticket,
            may_ask,
            Vec::new(),
        );
    }
    let said = text.to_owned();
    memory::with_notes(text, move |notes| {
        // A newer sentence or a cancel meanwhile leaves this one unsent.
        if with(|s| s.ticket != ticket) {
            return;
        }
        // Read before a "Hepsini sil", they are not sent after it.
        let wiped = with(|s| s.wiped == Some(ticket));
        let notes = if wiped { Vec::new() } else { notes };
        let provider = with(|s| s.cloud);
        if !cloud_on() || !cloud::ask(provider, &said, aliases, ticket, may_ask, notes) {
            helped(ticket, Err("başlatılamadı".into()));
        }
    });
    true
}

/// The sentence of `ticket` when it is still the latest, with what to show if nothing maps it;
/// a newer sentence or a cancel leaves it unanswered.
fn latest(ticket: u64) -> Option<(String, String)> {
    with(|s| match s.guess.take() {
        Some((asked, why, text)) if asked == ticket && s.ticket == ticket => Some((why, text)),
        other => {
            s.guess = other;
            None
        }
    })
}

/// The cloud's answer to the sentence of `ticket`: commands to run in order, a short answer to
/// show and speak, nothing it could map, or why it did not run.
pub fn helped(ticket: u64, result: Result<Option<cloud::Help>, String>) {
    let Some((why, text)) = latest(ticket) else {
        return;
    };
    let tier = match with(|s| s.cloud) {
        cloud::Provider::Agy => Tier::Agy,
        cloud::Provider::Claude => Tier::Claude,
        cloud::Provider::Off => Tier::None,
    };
    // Only a question, or a task that may ask one, keeps a dialog open; any other answer ends it.
    if !matches!(result, Ok(Some(cloud::Help::Ask(_) | cloud::Help::Plan))) {
        end_dialog();
    }
    match result {
        // Talk that woke her by mistake gets no question, as with an answer.
        Ok(Some(cloud::Help::Ask(_))) if why.is_empty() && !cloud::asks(&text) => {
            missed(&text, &why);
        }
        Ok(Some(cloud::Help::Ask(question))) => {
            keep_meant(&text, &why);
            ask_user(&text, &question);
        }
        Ok(Some(cloud::Help::Actions(actions))) => {
            keep_meant(&text, &why);
            commands_log::record(&text, tier, &actions);
            act_all(actions);
        }
        // Talk that woke her by mistake gets no spoken reply, only a question does; an empty
        // `why` marks a wake word's sentence, see [`respond`].
        Ok(Some(cloud::Help::Answer(_))) if why.is_empty() && !cloud::asks(&text) => {
            missed(&text, &why);
        }
        // The answer itself is not logged, only that the cloud answered.
        Ok(Some(cloud::Help::Answer(answer))) => {
            keep_meant(&text, &why);
            commands_log::record(&text, tier, &[]);
            keep(Role::Nyx, &answer);
            show(NyxState::Happy, &answer, true);
        }
        // Several steps that hang on each other: the planner runs them under the same ticket.
        // Talk that woke her by mistake starts no task, as it gets no answer.
        Ok(Some(cloud::Help::Plan)) if why.is_empty() && !cloud::asks(&text) => {
            missed(&text, &why);
        }
        Ok(Some(cloud::Help::Plan)) => {
            keep_meant(&text, &why);
            let may_ask = with(|s| {
                s.guess = Some((ticket, why.clone(), text.clone()));
                s.dialog.as_ref().is_none_or(|d| d.asked < MAX_QUESTIONS)
            });
            crate::plan::begin(ticket);
            if cloud::plan(with(|s| s.cloud), &text, ticket, may_ask) {
                show(NyxState::Thinking, "Planlıyorum…", false);
            } else {
                crate::plan::end(ticket);
                end_dialog();
                with(|s| s.guess = None);
                failed(&text, GIVE_UP);
            }
        }
        // A Kübra action never comes back for a Nyx sentence; it is taken as nothing mapped.
        Ok(Some(cloud::Help::Kubra(_)) | None) => missed(&text, &why),
        Err(error) => {
            with(|s| s.note = format!("Bulut: {error}").chars().take(MAX_NOTE).collect());
            crate::shell::voice_changed();
            failed(&text, &why);
        }
    }
}

/// How the task of several steps for the sentence of `ticket` ended: its short answer, a
/// question, or why it stopped. A stopped task says nothing more: the sentence that stopped it gets its own answer.
/// Only the request and the final line are kept as talk, never the steps.
pub fn planned(ticket: u64, end: nyx_agent::End) {
    crate::plan::end(ticket);
    let Some((_, text)) = latest(ticket) else {
        return;
    };
    let tier = match with(|s| s.cloud) {
        cloud::Provider::Agy => Tier::Agy,
        cloud::Provider::Claude => Tier::Claude,
        cloud::Provider::Off => Tier::None,
    };
    if !matches!(end, nyx_agent::End::Ask(_)) {
        end_dialog();
    }
    match end {
        nyx_agent::End::Done(answer) => {
            commands_log::record(&text, tier, &[]);
            keep(Role::Nyx, &answer);
            show(NyxState::Happy, &answer, true);
        }
        nyx_agent::End::Ask(question) => ask_user(&text, &question),
        nyx_agent::End::Failed(why) => {
            keep(Role::Nyx, &why);
            failed(&text, &why);
        }
        nyx_agent::End::Cancelled => {}
    }
}

/// The dialog after one more question about `said`, or `None` when [`MAX_QUESTIONS`] were asked.
fn next_dialog(before: Option<Dialog>, said: &str) -> Option<Dialog> {
    let asked = before.map_or(0, |d| d.asked);
    (asked < MAX_QUESTIONS).then(|| Dialog {
        said: said.to_owned(),
        asked: asked + 1,
        listening: false,
        opened: false,
        confirm: None,
    })
}

/// `said` and the answer to the question about it as one sentence for the cloud, kept inside
/// [`MAX_JOINED`] with the answer whole first and the oldest words cut.
fn joined(said: &str, answer: &str) -> String {
    let answer: String = answer.trim().chars().take(MAX_ANSWER_PART).collect();
    let room = MAX_JOINED - answer.chars().count() - 1;
    let skip = said.chars().count().saturating_sub(room);
    let said: String = said.chars().skip(skip).collect();
    format!("{said} {answer}")
}

/// A short utterance with a cancel word ends the dialog: "dur" itself, not "durum"; a long
/// answer that happens to hold one is an answer.
fn cancels(text: &str) -> bool {
    let folded = nyx_intent::fold(text);
    let mut words = folded.split_whitespace();
    let short = words.clone().count() <= 3;
    short && words.any(|w| w == "dur" || w.starts_with("iptal") || w.starts_with("vazgec"))
}

/// Whether the spoken question is over: no voice, or it was heard and then stayed quiet for
/// [`ECHO_GAP`], or it never began in time. `quiet` counts the quiet ticks once it was heard.
fn question_over(voice: bool, speaking: bool, quiet: &mut Option<u32>, ticks: u32) -> bool {
    if !voice {
        return true;
    }
    if speaking {
        *quiet = Some(0);
        return ticks >= SPEECH_CAP;
    }
    match quiet {
        Some(n) => {
            *n += 1;
            *n > ECHO_GAP
        }
        None => ticks >= SPEECH_WAIT,
    }
}

/// Kübra waits for words or her code is being heard: Nyx asks nothing then, or the code would be
/// taken for the answer.
fn kubra_waits() -> bool {
    crate::kubra::wants_speech() || with(|s| s.code.is_some())
}

fn end_dialog() {
    FOLLOW.with(Timer::stop);
    // A sentence asked about and not agreed to is logged too, so "Düzelt" can mend it.
    if let Some(dialog) = with(|s| s.dialog.take())
        && dialog.confirm.is_some()
    {
        commands_log::record(&dialog.said, Tier::None, &[]);
    }
}

/// The cloud needs more to go on: asks `question` aloud, then listens for the answer. After the
/// last allowed question Nyx gives up with one line.
fn ask_user(text: &str, question: &str) {
    if kubra_waits() {
        return end_dialog();
    }
    let dialog = with(|s| {
        s.dialog = next_dialog(s.dialog.take(), text);
        s.choice = None;
        s.dialog.is_some()
    });
    if !dialog {
        return failed(text, GIVE_UP);
    }
    keep(Role::Nyx, question);
    with(|s| s.question = question.to_owned());
    commands_log::record(question, Tier::Question, &[]);
    // Not timed: the pill stays up until the listen replaces it.
    show(NyxState::Listening, question, false);
    crate::speech::say(question);
    wait_for_question(0, None);
}

/// Asks whether `meant` is what the user said, and runs `action` only on a yes.
fn ask_whether(text: &str, meant: &str, action: Action, reply: String) {
    outdate();
    ask_user(
        text,
        &format!(
            "\"{}\" {} dedin?",
            command::sentence(meant).trim_end_matches('.'),
            ask_word(meant)
        ),
    );
    with(|s| {
        if let Some(dialog) = &mut s.dialog {
            dialog.confirm = Some((action, reply));
        }
    });
}

/// "mı", "mi", "mu" or "mü" after `text`, by its last vowel.
fn ask_word(text: &str) -> &'static str {
    match text.chars().rev().find(|c| "aeıioöuü".contains(*c)) {
        Some('a' | 'ı') => "mı",
        Some('o' | 'u') => "mu",
        Some('ö' | 'ü') => "mü",
        _ => "mi",
    }
}

/// Whether `text` is only a yes or only a no; any word more makes it a sentence of its own
/// ("tamam sesi kıs", "olur mu").
fn agrees(text: &str) -> Option<bool> {
    const YES: &[&str] = &[
        "evet", "aynen", "olur", "tamam", "dogru", "tabii", "tabi", "he", "hihi",
    ];
    const NO: &[&str] = &["hayir", "yok", "degil", "istemiyorum", "yanlis", "demedim"];
    const FILLER: &[&str] = &[
        "lutfen",
        "oyle",
        "onu",
        "bunu",
        "dedim",
        "ya",
        "nyx",
        "ki",
        "yap",
        "tesekkurler",
        "tesekkur",
        "ederim",
    ];
    let folded = nyx_intent::fold(text);
    let said = |list: &[&str]| folded.split(' ').any(|w| list.contains(&w));
    let only = folded
        .split(' ')
        .all(|w| [YES, NO, FILLER].iter().any(|list| list.contains(&w)));
    (only && (said(YES) || said(NO))).then(|| !said(NO))
}

/// Asks which file or folder was meant. The question names paths, so neither the memory nor the
/// cloud gets it or its answer.
fn ask_choice(choice: paths::Choice) {
    if kubra_waits() {
        return end_dialog();
    }
    let question = choice.question();
    let dialog = with(|s| {
        s.dialog = next_dialog(s.dialog.take(), "");
        s.choice = Some(choice);
        s.dialog.is_some()
    });
    if !dialog {
        log_give_up(GIVE_UP);
        return show(NyxState::Error, GIVE_UP, true);
    }
    show(NyxState::Listening, &question, false);
    crate::speech::say(&question);
    wait_for_question(0, None);
}

/// Starts the listen once the question was spoken; ends the dialog quietly when it cannot.
fn wait_for_question(ticks: u32, mut quiet: Option<u32>) {
    if with(|s| s.dialog.is_none()) {
        return;
    }
    if kubra_waits() {
        return end_dialog();
    }
    if !question_over(
        crate::speech::enabled(),
        crate::speech::speaking(),
        &mut quiet,
        ticks,
    ) {
        return FOLLOW.with(|t| {
            t.start(TimerMode::SingleShot, SPEECH_TICK, move || {
                wait_for_question(ticks + 1, quiet);
            });
        });
    }
    let listening = with(|s| match &s.voice {
        Some(voice) if s.engine == Engine::Running && voice.listen_for(FOLLOW_UP) => {
            s.ignoring = false;
            s.echo = false;
            s.kubra = false;
            s.code = None;
            if let Some(dialog) = &mut s.dialog {
                dialog.listening = true;
            }
            true
        }
        _ => false,
    });
    if listening {
        FOLLOW.with(|t| t.start(TimerMode::SingleShot, ANSWER_CAP, no_answer));
    } else {
        end_dialog();
        show(NyxState::Error, "Dinleyemedim.", true);
    }
}

/// Nothing was said in time: the dialog ends without a word.
fn no_answer() {
    // A stale timer must not touch a newer listen.
    if with(|s| !s.dialog.as_ref().is_some_and(|d| d.listening)) {
        return;
    }
    end_dialog();
    with(|s| {
        if let Some(voice) = &s.voice {
            voice.cancel();
        }
        // A command half said or being transcribed is dropped with it.
        s.ignoring = matches!(s.heard, Some(State::Listening | State::Processing));
    });
    show(NyxState::Idle, "", false);
}

/// A bare "devam et" or "sonraki" is a media command on its own, but after a question it most
/// likely answers it, so only one that names what plays runs without the cloud.
fn needs_question(text: &str, action: &Action) -> bool {
    const PLAYED: &[&str] = &["muzi", "sarki", "parca", "video", "medya"];
    let folded = nyx_intent::fold(text);
    matches!(action, Action::Media(_))
        && !folded
            .split_whitespace()
            .any(|w| PLAYED.iter().any(|p| w.starts_with(p)))
}

/// The words heard after a question: a cancel word or nothing ends it; anything else is joined to
/// the sentence and the cloud asked again.
fn follow_up(text: &str) {
    FOLLOW.with(Timer::stop);
    // Only the sentence being confirmed is still logged as it was heard; an answer is its own.
    if !with(|s| s.dialog.as_ref().is_some_and(|d| d.confirm.is_some())) {
        commands_log::answered();
    }
    let text = text.trim();
    if cancels(text) || !text.chars().any(char::is_alphanumeric) {
        crate::speech::stop();
        end_dialog();
        return show(NyxState::Idle, "", false);
    }
    // "uyarıları kapat" is no answer to anything she asks.
    if let Some(outcome) = watched(text) {
        end_dialog();
        with(|s| s.choice = None);
        island::said(text);
        return shown(outcome);
    }
    // A file's name is picked here: nothing of it is kept, logged or sent.
    if let Some(choice) = with(|s| s.choice.take()) {
        island::said(text);
        let refused = ["hayır", "hiçbiri"].contains(&nyx_intent::normalize(text).as_str());
        return match choice.pick(text) {
            Some(wish) => {
                end_dialog();
                act(Action::Path(wish), String::new());
            }
            None if refused => {
                end_dialog();
                show(NyxState::Idle, "", false);
            }
            None => ask_choice(choice),
        };
    }
    // "Işıkları pembe yap mı dedin?": a yes runs it, and anything but a no is a new sentence.
    if with(|s| s.dialog.as_ref().is_some_and(|d| d.confirm.is_some())) {
        let agreed = agrees(text);
        if agreed == Some(true)
            && let Some(dialog) = with(|s| s.dialog.take())
            && let Some((action, reply)) = dialog.confirm
        {
            FOLLOW.with(Timer::stop);
            island::said(text);
            ran(&dialog.said, &action);
            return act(action, reply);
        }
        end_dialog();
        return match agreed {
            None => respond(text, Trigger::Listen),
            _ => show(NyxState::Idle, "", false),
        };
    }
    // "kedi1234" is a password only beside "Şifre nedir?": not kept, logged or sent.
    let question = with(|s| s.question.clone());
    if nyx_memory::looks_secret(&format!("{question} {text}")) {
        end_dialog();
        return show(
            NyxState::Error,
            "Şifre gibi şeyleri buluta göndermem.",
            true,
        );
    }
    island::said(text);
    let Some((said, asked)) = with(|s| s.dialog.as_ref().map(|d| (d.said.clone(), d.asked))) else {
        return;
    };
    let said = joined(&said, text);
    let secret = nyx_memory::looks_secret(&said);
    if !secret {
        memory::episode(Role::User, text);
    }
    // An answer that is a command by itself needs no cloud.
    if let (_, Some(Ok((action, reply)))) = rules(text)
        && !needs_question(text, &action)
    {
        end_dialog();
        // The log hides a password only when it sees the words that make it one.
        ran(if secret { &said } else { text }, &action);
        return act(action, reply);
    }
    // "Çalma listemi çal" and "Dev" name the list together.
    if question == command::WHICH_LIST
        && let (_, Some(Ok((action @ Action::Playlist(_), reply)))) = rules(&said)
    {
        end_dialog();
        ran(&said, &action);
        return act(action, reply);
    }
    let ticket = with(|s| {
        s.ticket += 1;
        s.guess = Some((s.ticket, GIVE_UP.to_owned(), said.clone()));
        if let Some(dialog) = &mut s.dialog {
            dialog.listening = false;
            dialog.opened = false;
        }
        s.ticket
    });
    // The last allowed round may not ask again.
    if ask_cloud(&said, sites(), ticket, asked < MAX_QUESTIONS) {
        show(NyxState::Thinking, "Düşünüyorum…", false);
    } else {
        end_dialog();
        with(|s| s.guess = None);
        failed(&said, GIVE_UP);
    }
}

/// Runs the cloud's commands in order and stops at the first that fails.
fn act_all(actions: Vec<Action>) {
    let count = actions.len();
    if count == 1 {
        let reply = if matches!(actions[0], Action::Site(_)) {
            SITE_REPLY
        } else {
            "Tamam."
        };
        return act(
            actions.into_iter().next().unwrap_or(Action::Stop),
            reply.to_owned(),
        );
    }
    let ticket = with(|s| {
        s.ticket += 1;
        s.ticket
    });
    let summary = format!("Tamam, {count} komutu yaptım.");
    for action in actions {
        if action == Action::Stop {
            continue;
        }
        // Commands on threads report under the same ticket, so they repeat the summary.
        if let Outcome::Failed(why) = command::run(action, summary.clone(), ticket) {
            return show(NyxState::Error, &why, true);
        }
    }
    show(NyxState::Happy, &summary, true);
}

/// The ticket of commands a timer runs: their results always show, and they leave the ticket of
/// what the user asked meanwhile alone.
pub(crate) const TIMED: u64 = u64::MAX;
const TIMED_MISS: &str = "Zamanlı komutu anlayamadım.";

/// Runs a command a timer let go and shows how it went; a result still running shows when done.
pub(crate) fn act_timed(action: Action, reply: String) {
    match command::run(action, reply, TIMED) {
        Outcome::Done(reply) => timed_result(NyxState::Happy, reply),
        Outcome::Failed(why) => timed_result(NyxState::Error, why),
        Outcome::Running => {}
    }
}

/// Whether the microphone is open to the user, or about to be, or the answer to what it heard is
/// still being found or said.
fn busy() -> bool {
    with(|s| {
        s.voice.is_some()
            && (matches!(s.heard, Some(State::Listening | State::Processing)) || s.code.is_some())
            || s.dialog.is_some()
            || s.mood.is_some()
    }) || crate::speech::speaking()
}

/// Shows a timer's result, after the listen under way and its answer, so her voice is not taken
/// for the user's and the answer is not cut.
fn timed_result(state: NyxState, line: String) {
    with(|s| s.held.push((state, line)));
    say_held();
}

/// Says the held results as one, as a second reply would cut the first.
fn say_held() {
    let late = with(|s| s.held_since.get_or_insert_with(Instant::now).elapsed() >= HOLD_MAX);
    if busy() && !late {
        return HELD.with(|t| t.start(TimerMode::SingleShot, SPEECH_TICK, say_held));
    }
    let held = with(|s| {
        s.held_since = None;
        std::mem::take(&mut s.held)
    });
    let Some(&(mut state, _)) = held.first() else {
        return;
    };
    if held.iter().any(|(s, _)| *s == NyxState::Error) {
        state = NyxState::Error;
    }
    let lines: Vec<String> = held.into_iter().map(|(_, line)| line).collect();
    show(state, &lines.join(" "), true);
}

/// Runs a command that was understood and shows how it went.
fn act(action: Action, reply: String) {
    if action == Action::Stop {
        crate::speech::stop();
        with(|s| s.ticket += 1);
        return show(NyxState::Idle, "", false);
    }
    let ticket = with(|s| {
        s.ticket += 1;
        s.ticket
    });
    let outcome = command::run(action, reply, ticket);
    // One that never started has no answer to wait for.
    if outcome != Outcome::Running {
        log_bluetooth(ticket, false);
    }
    shown(outcome);
}

/// Shows how a command went, or that it still runs.
fn shown(outcome: Outcome) {
    match outcome {
        Outcome::Done(reply) => show(NyxState::Happy, &reply, true),
        Outcome::Failed(why) => show(NyxState::Error, &why, true),
        Outcome::Running => show(NyxState::Thinking, "Düşünüyorum…", false),
    }
}

/// The local model's answer to the sentence of `ticket`: a checked command, nothing it could
/// map, or why the model did not run.
pub fn guessed(ticket: u64, result: Result<Option<Action>, String>) {
    let Some((why, text)) = latest(ticket) else {
        return;
    };
    if !matches!(result, Ok(Some(_))) {
        if let Err(error) = &result {
            with(|s| s.note = error.chars().take(MAX_NOTE).collect());
            crate::shell::voice_changed();
        }
        // The local model missed: the cloud gets the same sentence under the same ticket.
        with(|s| s.guess = Some((ticket, why.clone(), text.clone())));
        if ask_cloud(&text, sites(), ticket, true) {
            return;
        }
        with(|s| s.guess = None);
    }
    match result {
        Ok(Some(action)) => {
            keep_meant(&text, &why);
            commands_log::record(&text, Tier::Qwen, std::slice::from_ref(&action));
            let reply = if matches!(action, Action::Site(_)) {
                SITE_REPLY
            } else {
                "Tamam."
            };
            act(action, reply.to_owned());
        }
        Ok(None) => missed(&text, &why),
        Err(error) => {
            with(|s| s.note = error.chars().take(MAX_NOTE).collect());
            crate::shell::voice_changed();
            failed(&text, &why);
        }
    }
}

/// The user's site names from `hub.json`, as read at the start and changed on the settings page;
/// no disk is touched on the UI thread while a command runs.
pub fn sites() -> BTreeMap<String, String> {
    with(|s| s.sites.clone()).unwrap_or_else(site::default_aliases)
}

/// The settings page changed the site names; the next command uses them.
pub fn set_sites(sites: BTreeMap<String, String>) {
    with(|s| s.sites = Some(sites));
}

/// Repeats what was heard, so a misheard command shows why it failed.
fn unmatched(text: &str) -> String {
    let mut heard: String = text.chars().take(MAX_HEARD).collect();
    if text.chars().nth(MAX_HEARD).is_some() {
        heard.push('…');
    }
    format!("Anlamadım: «{heard}»")
}

/// The answer of a command that ran on a thread.
pub fn finish(ticket: u64, result: Result<String, String>) {
    // A step of a running task waits for its own result.
    let Some(result) = crate::plan::finished(ticket, result) else {
        return;
    };
    // A timer's command has nobody waiting to answer, so its question is only shown.
    if ticket == TIMED {
        return match result {
            Ok(reply) => timed_result(NyxState::Happy, reply),
            Err(why) => timed_result(NyxState::Error, why),
        };
    }
    log_bluetooth(ticket, result.as_deref() == Ok(command::BLUETOOTH_WARNING));
    if with(|s| s.ticket) != ticket {
        return;
    }
    if let Some(choice) = paths::choice(ticket) {
        return ask_choice(choice);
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

/// Listening, thinking, answering or asking: no moment to speak up on her own.
pub(crate) fn occupied() -> bool {
    with(|s| {
        s.mood.is_some()
            || s.dialog.is_some()
            || matches!(s.heard, Some(State::Listening | State::Processing))
    }) || crate::speech::speaking()
        || crate::kubra::wants_speech()
}

/// Shows `state` and `line` on the island; `timed` returns to idle after [`SHOW`],
/// or once a long line was written out and read.
pub(crate) fn show(state: NyxState, line: &str, timed: bool) {
    with(|s| s.mood = (state != NyxState::Idle).then_some(state));
    island::voice(state, line);
    // Only results are timed; "Dinliyorum…" and "Düşünüyorum…" stay silent.
    if timed && !line.is_empty() {
        crate::speech::say(line);
    }
    AFTER.with(|after| {
        if timed {
            after.start(
                TimerMode::SingleShot,
                SHOW.max(island::reading(line)),
                || {
                    show(NyxState::Idle, "", false);
                },
            );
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
    end_dialog();
    crate::plan::cancel();
    let click = with(|s| {
        let voice = match (&s.voice, &s.engine) {
            (Some(voice), Engine::Running) => voice,
            _ => {
                return Click::Unavailable(match s.engine {
                    _ if !s.on => "Sesli komut kapalı.",
                    Engine::Missing => "Ses modeli yok; Ayarlar'dan indir.",
                    Engine::Starting => "Ses motoru açılıyor…",
                    _ => "Ses motoru çalışmıyor.",
                });
            }
        };
        let busy = matches!(s.heard, Some(State::Listening | State::Processing));
        if busy || matches!(s.mood, Some(NyxState::Thinking)) {
            voice.cancel();
            // A command being transcribed still sends its words; they are dropped.
            s.ignoring = busy;
            s.ticket += 1;
            Click::Cancel
        } else if voice.listen() {
            // A Kübra wake whose cancel is still on its way must not drop this command.
            s.ignoring = false;
            s.echo = false;
            s.code = None;
            Click::Listen
        } else {
            Click::Unavailable("Ses motoru meşgul, birazdan dene.")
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

/// The light refreshed; a game that started or ended moves whisper off or back on the GPU.
fn game_changed() {
    if with(|s| s.voice.is_none()) {
        return;
    }
    let playing = game_playing();
    if with(|s| std::mem::replace(&mut s.playing, playing)) != playing {
        gpu(!island::covered_now());
    }
}

pub(crate) fn game_playing() -> bool {
    app::with(|app| app.with_game(|g| g.live().playing))
        .flatten()
        .unwrap_or(false)
}

/// Whisper takes the GPU only while no game plays and nothing full-screen is in front. It gives
/// the GPU up at once but takes it back only after [`GPU_BACK`], so an Alt+Tab out of a game does
/// not restart whisper.
fn gpu(free: bool) {
    let want = free && !game_playing();
    crate::speech::gpu(want);
    GPU_LATER.with(Timer::stop);
    let wait = with(|s| {
        let voice = s.voice.as_ref()?;
        if s.gpu == Some(want) {
            return None;
        }
        if want && s.gpu.is_some() {
            return Some(());
        }
        // Not waiting on a busy engine; the next listen or change tries again.
        if voice.try_set_gpu(want) {
            s.gpu = Some(want);
        }
        None
    });
    if wait.is_some() {
        GPU_LATER.with(|later| {
            later.start(TimerMode::SingleShot, GPU_BACK, || {
                let free = !island::covered_now();
                let want = free && !game_playing();
                with(|s| {
                    if let Some(voice) = &s.voice
                        && want
                        && s.gpu != Some(true)
                        && voice.try_set_gpu(true)
                    {
                        s.gpu = Some(true);
                    }
                });
            });
        });
    }
}

/// Fetches libvosk, the Turkish model, whisper, Silero, seda, the language model and the voices on
/// a thread, then starts the engine.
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
                say("Ses motoru indiriliyor (1/5)…");
                nyx_voice::ensure_library(&config.library)?;
                say("Türkçe model indiriliyor (2/5)…");
                nyx_voice::ensure_model(&config.model_dir)?;
                if let Some(command) = &config.command {
                    say("Whisper, Silero ve seda indiriliyor (3/5)…");
                    command.ensure()?;
                }
                say("Komutları anlayan yapay zekâ indiriliyor (4/5)…");
                nyx_voice::llm::Paths::new()?.ensure()?;
                Ok::<(), VoiceError>(())
            };
            let result = steps().map_err(|e| e.to_string()).and_then(|()| {
                say("Sesler indiriliyor (5/5)…");
                nyx_tts::install()
            });
            let _ = slint::invoke_from_event_loop(move || downloaded(result));
        });
    if let Err(e) = spawned {
        downloaded(Err(e.to_string()));
    }
}

fn downloaded(result: Result<(), String>) {
    let note: String = match &result {
        Ok(()) => String::new(),
        Err(why) => format!("İndirilemedi: {why}")
            .chars()
            .take(MAX_NOTE)
            .collect(),
    };
    let llm = nyx_voice::llm::Paths::new().is_ok_and(|paths| paths.present());
    let start = with(|s| {
        s.download = None;
        s.llm = llm;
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
    // After the start, which clears older notes.
    with(|s| s.note = note);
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
        with(|s| s.whisper = true);
        assert!(status().starts_with("Hazır. Yapay zekâ yok"));
        with(|s| s.llm = true);
        assert!(status().starts_with("Hazır.\n"));
        with(|s| s.download = Some("Türkçe model indiriliyor (2/4)…".into()));
        assert!(status().starts_with("Türkçe model"));
        with(|s| *s = Speech::default());
    }

    fn reset() {
        with(|s| *s = Speech::default());
    }

    fn said(text: &str) -> Event {
        Event::Utterance {
            text: text.into(),
            by: nyx_voice::Trigger::Wake,
            confidence: 1.0,
            audio_ms: 900,
        }
    }

    #[test]
    fn only_a_whole_sentence_ends_at_a_short_pause() {
        for text in [
            "Müziği durdur.",
            "Saat kaç?",
            "Sonraki şarkı.",
            "Işıkları 20 saniye sonra kapat.",
            "Parlaklığı yüzde elli yap.",
            "Skapova çal.",
            "Sitemi açar mısın?",
            "Epic Games'i aç.",
            "Oyun modu.",
            "dur",
            "Evet.",
            "hayır",
            "Yarın yağmur yağacak mı?",
            "Türkiye'nin başkenti neresi?",
            "Günlük brifing.",
        ] {
            assert!(whole(text), "{text:?}");
        }
        for text in [
            "",
            "…",
            "Spotify'dan.",
            "Enes Batur'u",
            "YouTube'da",
            "Bilgisayarın bluetooth bağlantısını.",
            "Işıkları",
            "Işıkları 20 saniye sonra...",
            "Beş dakika sonra.",
            "Ekran parlaklığını",
            "Sesi",
            "Google üzerinden.",
            "Dev isimli",
            "Zakkum.",
            "aç",
        ] {
            assert!(!whole(text), "{text:?}");
        }
    }

    #[test]
    fn what_is_not_sure_is_asked_and_runs_only_on_a_yes() {
        reset();
        commands_log::recorded();
        respond("Vışılır pembe yap.", Trigger::Wake);
        let waits = |s: &mut Speech| s.dialog.as_ref().is_some_and(|d| d.confirm.is_some());
        assert!(with(waits), "asked, not run");
        let pink = Action::Color([255, 105, 180]);
        with(|s| {
            let asked = s.dialog.as_ref().and_then(|d| d.confirm.clone());
            assert_eq!(asked.map(|(action, _)| action), Some(pink));
        });
        assert_eq!(
            commands_log::recorded(),
            [("\"Işıkları pembe yap\" mı dedin?".into(), Tier::Question)]
        );
        follow_up("Hayır.");
        assert!(with(|s| s.dialog.is_none()));
        let missed = [("Vışılır pembe yap.".into(), Tier::None)];
        assert_eq!(commands_log::recorded(), missed, "a no runs nothing");
        respond("Vışılır pembe yap.", Trigger::Listen);
        commands_log::recorded();
        follow_up("Evet.");
        assert_eq!(
            commands_log::recorded(),
            [("Vışılır pembe yap.".into(), Tier::Rule)]
        );
        assert!(with(|s| s.dialog.is_none()));
        // Anything else is a new sentence.
        respond("Vışılır pembe yap.", Trigger::Listen);
        commands_log::recorded();
        follow_up("Saat kaç?");
        assert_eq!(
            commands_log::recorded(),
            [missed[0].clone(), ("Saat kaç?".into(), Tier::Rule)]
        );
        // Neither is a question left unanswered lost.
        respond("Vışılır pembe yap.", Trigger::Listen);
        with(|s| s.dialog.iter_mut().for_each(|d| d.listening = true));
        commands_log::recorded();
        no_answer();
        assert_eq!(commands_log::recorded(), missed);
        for (text, yes) in [
            ("aynen öyle", Some(true)),
            ("evet değil", Some(false)),
            ("yok", Some(false)),
            ("mavi", None),
            ("evet, onu dedim", Some(true)),
            ("öyle demedim", Some(false)),
            ("sesi aç tamam", None),
            ("tamam sesi kıs", None),
            ("yok sesi aç", None),
            ("tabii ki", Some(true)),
            ("evet yap", Some(true)),
            ("hayır teşekkürler", Some(false)),
            ("yok, teşekkür ederim", Some(false)),
            ("yap", None),
            ("teşekkür ederim", None),
            ("evet ışığı yap", None),
            ("olur mu", None),
            ("dedim", None),
            ("", None),
        ] {
            assert_eq!(agrees(text), yes, "{text}");
        }
        for (text, word) in [
            ("müziği aç", "mı"),
            ("sesi kıs", "mı"),
            ("sustur", "mu"),
            ("", "mi"),
        ] {
            assert_eq!(ask_word(text), word, "{text}");
        }
        reset();
    }

    #[test]
    fn a_list_without_a_name_is_asked_for_and_a_title_goes_to_spotify() {
        reset();
        respond("Çalma listemi çal.", Trigger::Listen);
        assert_eq!(with(|s| s.question.clone()), command::WHICH_LIST);
        let said = joined("Çalma listemi çal.", "Dev");
        let (_, Some(Ok((action, _)))) = rules(&said) else {
            panic!("{said}");
        };
        assert_eq!(action, Action::Playlist("dev".into()));
        let (_, Some(Ok((action, _)))) = rules("Skapova çal.") else {
            panic!("a title");
        };
        let title = Action::Search(command::Site::Spotify, "skapova".into());
        assert_eq!(action, title);
        reset();
    }

    #[test]
    fn a_correction_runs_the_next_time_with_the_checks_of_any_command() {
        reset();
        commands_log::teach(&[
            ("Sarkat kaç", "saat kaç"),
            ("Bulu tut kapat", "bilgisayarı kapat"),
            ("Zurna", "Sarkat kaç"),
            ("Zırva", "Vışılır pembe yap"),
        ]);
        commands_log::recorded();
        respond("Sarkat, kaç?", Trigger::Listen);
        // The log keeps what was heard, so a wrong correction can be mended there.
        assert_eq!(
            commands_log::recorded(),
            [("Sarkat, kaç?".into(), Tier::Rule)]
        );
        respond("saat kaç", Trigger::Listen);
        assert_eq!(commands_log::recorded(), [("saat kaç".into(), Tier::Rule)]);
        // The answer to a later question is logged as itself, not as what was once heard.
        respond("Sarkat kaç", Trigger::Listen);
        ask_user("ışıkları yap", "Hangi renk?");
        commands_log::recorded();
        follow_up("saat kaç");
        assert_eq!(commands_log::recorded(), [("saat kaç".into(), Tier::Rule)]);
        // A corrected sentence that is asked about is logged as heard, whatever the answer.
        for answer in ["Hayır", "Evet"] {
            respond("Zırva", Trigger::Listen);
            commands_log::recorded();
            follow_up(answer);
            let logged = commands_log::recorded();
            assert_eq!(logged.len(), 1, "{answer}");
            assert_eq!(logged[0].0, "Zırva", "{answer}");
        }
        // What no rule takes does nothing more for being written in, and a correction is used once.
        for text in ["Bulu tut kapat.", "Zurna."] {
            respond(text, Trigger::Wake);
            assert!(
                !commands_log::recorded().iter().any(|l| l.1 == Tier::Rule),
                "{text}"
            );
        }
        commands_log::set_on(false);
        respond("Sarkat kaç", Trigger::Wake);
        let ran = commands_log::recorded();
        assert!(!ran.iter().any(|l| l.1 == Tier::Rule), "gone with the log");
        reset();
    }

    #[test]
    fn a_name_written_by_ear_opens_the_app_or_site_and_never_cuts_a_radio() {
        for (text, app) in [("Epic Arch.", "epic"), ("Stime aç.", "steam")] {
            let (_, Some(Ok((Action::Open(target), _)))) = rules(text) else {
                panic!("{text}");
            };
            assert_eq!(target.name, app);
        }
        for text in ["Bu lütutu kapat", "Bulu tut, kapat", "Fifi kapat"] {
            assert!(rules(text).1.is_none(), "{text}");
        }
    }

    #[test]
    fn an_ordinary_sentence_opens_searches_and_asks_nothing() {
        let mine = site::default_aliases();
        for text in [
            "Kitabı aç.",
            "Kitaba geç.",
            "Bu kitabı aç",
            "Tivi aç",
            "Teyzeyi getir",
            "Sistemi aç",
            "Resmi göster",
            "Kapıyı aç",
            "Camı aç",
            "Kapıyı çal.",
            "Kapının zilini çal",
            "Gitarı çal",
            "Baştan çal",
            "Hoparlörden çal",
            "Daha yüksek çal",
            "Güzel bir şeyler çal",
        ] {
            assert!(rules(text).1.is_none(), "{text}");
            assert_eq!(site::heard(text, &mine), None, "{text}");
            assert!(perhaps(text).is_none(), "{text}");
        }
    }

    #[test]
    fn a_late_answer_to_an_older_sentence_leaves_the_question_alone() {
        for (text, confirms) in [("Vışılır pembe yap", true), ("Çalma listemi çal", false)] {
            reset();
            with(|s| {
                s.ticket += 1;
                s.guess = Some((s.ticket, "eski".into(), "ışığı aç".into()));
            });
            let old = with(|s| s.ticket);
            respond(text, Trigger::Listen);
            commands_log::recorded();
            guessed(old, Ok(Some(Action::Power(true))));
            helped(old, Ok(Some(cloud::Help::Answer("eski".into()))));
            assert_eq!(commands_log::recorded(), [], "{text}");
            let open = with(|s| s.dialog.as_ref().map(|d| d.confirm.is_some()));
            assert_eq!(open, Some(confirms), "{text}");
        }
        reset();
    }

    #[test]
    fn kubra_is_refused_and_her_command_dropped() {
        reset();
        with(|s| {
            s.on = true;
            s.generation = 3;
        });
        heard(2, Event::State(State::Listening));
        assert_eq!(mood(), None, "a stopped engine's event");
        heard(
            3,
            Event::Wake {
                word: WakeWord::Kubra,
                confidence: 1.0,
                at: std::time::Instant::now(),
            },
        );
        assert_eq!(mood(), Some(NyxState::Error));
        heard(3, Event::State(State::Listening));
        heard(3, said("saat kaç"));
        assert_eq!(mood(), Some(NyxState::Error), "her command never runs");
        heard(3, Event::State(State::Idle));
        assert!(!with(|s| s.ignoring));
        heard(3, Event::State(State::Listening));
        assert_eq!(mood(), Some(NyxState::Listening));
        heard(3, said("saat kaç"));
        assert_eq!(mood(), Some(NyxState::Happy));
        heard(3, said("bugün ne yapsak acaba"));
        assert_eq!(
            mood(),
            None,
            "a wake word's sentence nothing maps is dropped quietly"
        );
        reset();
    }

    #[test]
    fn only_a_wake_word_s_miss_is_dropped_quietly() {
        reset();
        with(|s| {
            s.on = true;
            s.generation = 9;
        });
        commands_log::recorded();
        let spoken = |text: &str, by| Event::Utterance {
            text: text.into(),
            by,
            confidence: 1.0,
            audio_ms: 900,
        };
        // Talk that woke her in the command log; no local model or cloud here, so nothing maps it.
        for text in ["bu niye", "sayısını veriyoruz."] {
            heard(9, Event::State(State::Listening));
            heard(9, spoken(text, Trigger::Wake));
            assert_eq!(mood(), None, "{text}");
        }
        heard(9, Event::State(State::Listening));
        heard(9, spoken("…", Trigger::Wake));
        assert_eq!(mood(), None, "noise marks");
        assert_eq!(
            commands_log::recorded(),
            [
                ("bu niye".into(), Tier::Dropped),
                ("sayısını veriyoruz.".into(), Tier::Dropped),
            ]
        );
        for by in [Trigger::Hotkey, Trigger::Listen] {
            heard(9, Event::State(State::Listening));
            heard(9, spoken("bu niye", by));
            assert_eq!(mood(), Some(NyxState::Error), "{by:?}");
            heard(9, Event::State(State::Listening));
            heard(9, spoken("…", by));
            assert_eq!(mood(), Some(NyxState::Error), "{by:?}");
        }
        assert_eq!(
            commands_log::recorded(),
            [
                ("bu niye".into(), Tier::None),
                ("bu niye".into(), Tier::None)
            ]
        );
        // A wake word's real command still runs.
        heard(9, Event::State(State::Listening));
        heard(9, spoken("saat kaç", Trigger::Wake));
        assert_eq!(mood(), Some(NyxState::Happy));
        // The local model's miss of a wake word's sentence is quiet; its failure shows the error face.
        let ticket = with(|s| {
            s.ticket += 1;
            s.guess = Some((s.ticket, String::new(), "bu niye".into()));
            s.ticket
        });
        guessed(ticket, Ok(None));
        assert_eq!(mood(), None);
        with(|s| s.guess = Some((ticket, String::new(), "bu niye".into())));
        guessed(ticket, Err("model kapandı".into()));
        assert_eq!(mood(), Some(NyxState::Error));
        // The cloud's talk back to a wake word's chatter is dropped; its answer to a question, or
        // to a sentence the hotkey brought, is shown.
        commands_log::recorded();
        for (why, text, shown) in [
            ("", "sayısını veriyoruz.", false),
            ("", "yarın hava nasıl", true),
            ("Anlamadım: «bu niye»", "bu niye", true),
        ] {
            with(|s| s.guess = Some((ticket, why.into(), text.into())));
            helped(ticket, Ok(Some(cloud::Help::Answer("Bilmem.".into()))));
            assert_eq!(mood(), shown.then_some(NyxState::Happy), "{text}");
        }
        assert_eq!(
            commands_log::recorded(),
            [
                ("sayısını veriyoruz.".into(), Tier::Dropped),
                ("yarın hava nasıl".into(), Tier::None),
                ("bu niye".into(), Tier::None),
            ]
        );
        reset();
    }

    #[test]
    fn kubra_hears_her_command_when_on() {
        reset();
        crate::kubra::enable_for_test(true);
        with(|s| {
            s.on = true;
            s.generation = 4;
        });
        heard(
            4,
            Event::Wake {
                word: WakeWord::Kubra,
                confidence: 1.0,
                at: std::time::Instant::now(),
            },
        );
        heard(4, Event::State(State::Listening));
        assert_eq!(mood(), Some(NyxState::Listening));
        // No island in tests, so no approval can show: she refuses and Nyx's command never runs.
        heard(4, said("saat kaç"));
        assert_eq!(
            mood(),
            Some(NyxState::Error),
            "the time is not Nyx's to tell here"
        );
        heard(4, Event::State(State::Idle));
        assert!(!with(|s| s.kubra));
        heard(4, Event::State(State::Listening));
        heard(4, said("saat kaç"));
        assert_eq!(
            mood(),
            Some(NyxState::Happy),
            "the next command is Nyx's again"
        );
        crate::kubra::enable_for_test(false);
        reset();
    }

    #[test]
    fn a_code_said_after_kubra_stopped_waiting_is_dropped() {
        reset();
        with(|s| {
            s.on = true;
            s.generation = 5;
            s.code = Some(false);
        });
        // The Idle of the command that asked comes first and does not end the code's listen.
        heard(5, Event::State(State::Idle));
        heard(5, Event::State(State::Listening));
        assert!(!crate::kubra::wants_speech(), "Kübra gave up waiting");
        heard(
            5,
            Event::Utterance {
                text: "dört yedi iki bir".into(),
                by: Trigger::Listen,
                confidence: 1.0,
                audio_ms: 900,
            },
        );
        assert_ne!(mood(), Some(NyxState::Error), "never answered as a command");
        assert_eq!(mood(), Some(NyxState::Listening));
        heard(5, Event::State(State::Idle));
        assert_eq!(with(|s| s.code), None);
        heard(5, Event::State(State::Listening));
        heard(5, said("saat kaç"));
        assert_eq!(mood(), Some(NyxState::Happy), "the next command runs");
        reset();
    }

    #[test]
    fn nothing_said_to_kubra_reaches_the_command_log() {
        reset();
        commands_log::recorded();
        crate::kubra::enable_for_test(true);
        with(|s| {
            s.on = true;
            s.generation = 6;
        });
        // Her sentence, which she refuses without an island.
        heard(
            6,
            Event::Wake {
                word: WakeWord::Kubra,
                confidence: 1.0,
                at: std::time::Instant::now(),
            },
        );
        heard(6, Event::State(State::Listening));
        heard(6, said("rapor dosyasını sil"));
        heard(6, Event::State(State::Idle));
        // A code said after she stopped waiting.
        with(|s| s.code = Some(false));
        heard(6, Event::State(State::Listening));
        heard(
            6,
            Event::Utterance {
                text: "dört yedi iki bir".into(),
                by: Trigger::Listen,
                confidence: 1.0,
                audio_ms: 900,
            },
        );
        heard(6, Event::State(State::Idle));
        assert!(commands_log::recorded().is_empty());
        // Nyx's own command still reaches it.
        heard(6, Event::State(State::Listening));
        heard(6, said("saat kaç"));
        assert_eq!(commands_log::recorded(), [("saat kaç".into(), Tier::Rule)]);
        crate::kubra::enable_for_test(false);
        reset();
    }

    #[test]
    fn nothing_said_to_kubra_reaches_the_memory() {
        reset();
        memory::set_on(true);
        crate::kubra::enable_for_test(true);
        with(|s| {
            s.on = true;
            s.generation = 6;
        });
        heard(
            6,
            Event::Wake {
                word: WakeWord::Kubra,
                confidence: 1.0,
                at: std::time::Instant::now(),
            },
        );
        heard(6, Event::State(State::Listening));
        heard(6, said("rapor dosyasını sil"));
        heard(6, Event::State(State::Idle));
        with(|s| s.code = Some(false));
        heard(6, Event::State(State::Listening));
        heard(
            6,
            Event::Utterance {
                text: "dört yedi iki bir".into(),
                by: Trigger::Listen,
                confidence: 1.0,
                audio_ms: 900,
            },
        );
        heard(6, Event::State(State::Idle));
        memory::run(memory::Command::Status, |reply| {
            assert_eq!(reply, Ok("Henüz bir şey hatırlamıyorum.".into()));
        });
        assert!(memory::notes("rapor dosyasını sil dört yedi iki bir").is_empty());
        // Nyx's own sentence is kept, and a spoken "hatırla" is a fact, not a model call.
        heard(6, Event::State(State::Listening));
        heard(6, said("saat kaç"));
        assert_eq!(
            memory::notes("saat kaç"),
            Vec::<String>::new(),
            "only the question itself"
        );
        heard(6, said("hatırla: kedimin adı Pamuk"));
        assert_eq!(mood(), Some(NyxState::Happy));
        assert_eq!(memory::notes("kedimin adı"), ["kedimin adı Pamuk"]);
        assert_eq!(memory::notes("saat nedir"), ["saat kaç"]);
        // Talk that woke her by mistake is not kept.
        respond("balkonda hava güzelmiş", Trigger::Wake);
        assert!(memory::notes("balkonda").is_empty());
        memory::forget_all();
        memory::set_on(false);
        crate::kubra::enable_for_test(false);
        reset();
    }

    #[test]
    fn the_cloud_gets_only_the_latest_sentence_once_its_notes_are_read() {
        reset();
        cloud::fake();
        memory::set_on(true);
        memory::run(
            memory::Command::Remember("kedimin adı Pamuk".into()),
            |done| drop(done.unwrap()),
        );
        let latest = |ticket: u64| {
            with(|s| {
                s.cloud = cloud::Provider::Agy;
                s.ticket = ticket;
                s.guess = Some((ticket, "Anlamadım.".into(), "kedim nerede".into()));
            });
        };
        let ask = |ticket| ask_cloud("kedim nerede", sites(), ticket, true);
        memory::pause();
        latest(1);
        assert!(ask(1));
        assert!(cloud::sent().is_empty(), "the notes are not read yet");
        // A new sentence takes the place of the first before its notes came.
        latest(2);
        assert!(ask(2));
        memory::resume();
        let notes = vec!["kedimin adı Pamuk".to_owned()];
        assert_eq!(cloud::sent(), [(2, notes)]);
        // The first one's answer comes late and shows nothing.
        helped(1, Ok(Some(cloud::Help::Answer("eski".into()))));
        assert_eq!(mood(), None);
        // "Dur" while the notes are read.
        memory::pause();
        latest(3);
        assert!(ask(3));
        act(Action::Stop, String::new());
        memory::resume();
        assert!(cloud::sent().is_empty());
        // Notes read before a "Hepsini sil" are not sent after it.
        memory::pause();
        latest(5);
        assert!(ask(5));
        with(|s| s.wiped = Some(5));
        memory::resume();
        assert_eq!(cloud::sent(), [(5, Vec::new())]);
        // The cloud turned off meanwhile: the sentence fails instead of waiting for ever.
        memory::pause();
        latest(6);
        assert!(ask(6));
        with(|s| s.cloud = cloud::Provider::Off);
        memory::resume();
        assert_eq!(mood(), Some(NyxState::Error));
        assert!(with(|s| s.guess.is_none()));
        memory::forget_all();
        memory::set_on(false);
        reset();
    }

    #[test]
    fn a_late_memory_reply_does_not_cover_a_newer_sentence() {
        reset();
        memory::set_on(true);
        memory::pause();
        respond("hatırla kedimin adı Pamuk", Trigger::Hotkey);
        respond("saat kaç", Trigger::Hotkey);
        show(NyxState::Idle, "", false);
        memory::resume();
        assert_eq!(mood(), None);
        assert_eq!(memory::notes("kedimin adı"), ["kedimin adı Pamuk"]);
        memory::forget_all();
        memory::set_on(false);
        reset();
    }

    #[test]
    fn a_wake_word_s_sentence_is_kept_only_once_it_was_meant_for_nyx() {
        reset();
        memory::set_on(true);
        let asked = |ticket: u64, text: &str| {
            with(|s| {
                s.ticket = ticket;
                s.guess = Some((ticket, String::new(), text.into()));
            });
        };
        asked(1, "balkonda hava güzelmiş");
        helped(1, Ok(Some(cloud::Help::Answer("Evet.".into()))));
        asked(2, "balkonda hava bozuk");
        helped(2, Err("zaman aşımı".into()));
        assert!(memory::notes("balkonda hava").is_empty());
        asked(3, "balkonda hava nasıl");
        helped(3, Ok(Some(cloud::Help::Answer("Güneşli.".into()))));
        assert_eq!(memory::notes("balkonda"), ["balkonda hava nasıl"]);
        // An answer that comes after "Hepsini sil" brings nothing back.
        asked(4, "balkonda hava kaç derece");
        forget_memory();
        helped(4, Ok(Some(cloud::Help::Answer("Balkonda yirmi.".into()))));
        assert_eq!(mood(), Some(NyxState::Happy));
        assert!(memory::notes("balkonda").is_empty());
        respond("saat kaç", Trigger::Wake);
        assert_eq!(memory::notes("saat nedir"), ["saat kaç"], "said after it");
        memory::forget_all();
        memory::set_on(false);
        reset();
    }

    #[test]
    fn a_password_said_as_an_answer_is_not_kept_logged_or_sent() {
        reset();
        cloud::fake();
        memory::set_on(true);
        with(|s| {
            s.cloud = cloud::Provider::Agy;
            s.question = "Wi-Fi şifresi nedir?".into();
        });
        listening_dialog(1);
        commands_log::recorded();
        heard(0, utterance("kedi1234"));
        assert!(with(|s| s.dialog.is_none()));
        assert!(cloud::sent().is_empty() && commands_log::recorded().is_empty());
        assert!(memory::notes("kedi1234").is_empty());
        memory::set_on(false);
        reset();
    }

    #[test]
    fn a_command_answer_beside_a_password_is_logged_with_what_hides_it() {
        reset();
        memory::set_on(true);
        listening_dialog(1);
        with(|s| {
            s.question = "Ne yapayım?".into();
            s.dialog
                .iter_mut()
                .for_each(|d| d.said = "kedi1234 wifi şifresi".into());
        });
        commands_log::recorded();
        heard(0, utterance("saat kaç"));
        assert_eq!(mood(), Some(NyxState::Happy));
        let logged = commands_log::recorded();
        assert_eq!(logged.len(), 1);
        assert!(nyx_memory::looks_secret(&logged[0].0), "{logged:?}");
        assert!(memory::notes("saat kaç").is_empty());
        memory::set_on(false);
        reset();
    }

    #[test]
    fn a_wake_word_heard_while_nyx_speaks_is_her_echo() {
        reset();
        with(|s| {
            s.on = true;
            s.generation = 1;
        });
        wake(true);
        heard(1, Event::State(State::Listening));
        heard(1, said("saat kaç"));
        assert_eq!(mood(), None, "her own voice runs nothing");
        heard(1, Event::State(State::Idle));
        assert!(!with(|s| s.echo || s.ignoring));
        // A hotkey pressed before the echo's command ended is the user's: its words run.
        wake(true);
        heard(1, Event::State(State::Listening));
        heard(
            1,
            Event::Utterance {
                text: "saat kaç".into(),
                by: Trigger::Hotkey,
                confidence: 1.0,
                audio_ms: 900,
            },
        );
        assert_eq!(mood(), Some(NyxState::Happy));
        heard(1, Event::State(State::Idle));
        wake(false);
        heard(1, Event::State(State::Listening));
        assert_eq!(mood(), Some(NyxState::Listening));
        heard(1, said("saat kaç"));
        assert_eq!(mood(), Some(NyxState::Happy));
        reset();
    }

    #[test]
    fn engine_errors_stop_it_only_when_vosk_is_gone() {
        reset();
        let (library, model) = (
            PathBuf::from(r"C:\m\libvosk.dll"),
            PathBuf::from(r"C:\m\model"),
        );
        with(|s| {
            s.on = true;
            s.engine = Engine::Running;
            s.vosk = Some((library, model.clone()));
        });
        heard(0, Event::Error(VoiceError::Whisper("kapandı".into())));
        assert_eq!(with(|s| s.engine.clone()), Engine::Running);
        assert_eq!(mood(), None);
        assert!(status().contains("kapandı"));
        heard(0, Event::Error(VoiceError::ModelLoad(model)));
        assert!(matches!(with(|s| s.engine.clone()), Engine::Failed(_)));
        assert_eq!(mood(), Some(NyxState::Error));
        assert!(status().starts_with("Başlatılamadı"));
        assert_eq!(
            with(|s| s.generation),
            1,
            "the broken engine's events stop counting"
        );
        heard(0, Event::State(State::Listening));
        assert_eq!(mood(), Some(NyxState::Error));
        reset();
    }

    #[test]
    fn a_library_error_is_vosk_s_before_the_first_state_and_silero_s_after() {
        reset();
        with(|s| {
            s.on = true;
            s.engine = Engine::Running;
        });
        heard(0, Event::State(State::Idle));
        heard(0, Event::Error(VoiceError::Library("onnxruntime".into())));
        assert_eq!(
            with(|s| s.engine.clone()),
            Engine::Running,
            "Silero falls back"
        );
        with(|s| s.heard = None);
        heard(0, Event::Error(VoiceError::Library("libvosk".into())));
        assert!(matches!(with(|s| s.engine.clone()), Engine::Failed(_)));
        reset();
    }

    #[test]
    fn turning_off_during_a_start_keeps_the_numbers_going_forward() {
        reset();
        with(|s| {
            s.on = true;
            s.starting = true;
            s.generation = 4;
            s.note = "eski".into();
        });
        set_enabled(false);
        assert_eq!(with(|s| (s.generation, s.note.is_empty())), (4, true));
        set_enabled(true);
        assert_eq!(
            with(|s| s.generation),
            4,
            "the start under way is the new one"
        );
        reset();
    }

    #[test]
    fn the_listen_button_says_why_it_cannot_listen() {
        reset();
        mic();
        assert_eq!(mood(), Some(NyxState::Error), "voice is off");
        with(|s| {
            s.on = true;
            s.engine = Engine::Missing;
        });
        mic();
        assert_eq!(mood(), Some(NyxState::Error));
        assert!(scenes().is_empty(), "no light, no scenes");
        reset();
    }

    #[test]
    fn the_end_waits_for_engines_still_being_dropped() {
        reset();
        let done = Arc::new(AtomicBool::new(false));
        let flag = done.clone();
        let engine = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            flag.store(true, Ordering::Release);
        });
        with(|s| s.retiring.push(engine));
        stop();
        assert!(done.load(Ordering::Acquire));
        assert!(with(|s| s.retiring.is_empty()));
        reset();
    }

    #[test]
    fn the_end_stops_and_waits_for_the_relays() {
        reset();
        let quitting = with(|s| s.quitting.clone());
        let relay = thread::spawn(move || {
            while !quitting.load(Ordering::Acquire) {
                thread::sleep(RELAY_CHECK);
            }
        });
        with(|s| s.relays.push(relay));
        stop();
        assert!(with(|s| s.relays.is_empty()));
        reset();
    }

    #[test]
    fn only_the_latest_sentence_takes_the_model_s_answer() {
        reset();
        with(|s| {
            s.ticket = 5;
            s.guess = Some((5, "Anlamadım: «x»".into(), "x".into()));
        });
        guessed(4, Ok(Some(Action::Time)));
        assert_eq!(mood(), None, "an older sentence's answer");
        assert!(with(|s| s.guess.is_some()));
        guessed(5, Ok(None));
        assert_eq!(mood(), Some(NyxState::Error));
        assert!(with(|s| s.guess.is_none()));
        guessed(5, Ok(Some(Action::Time)));
        assert_eq!(mood(), Some(NyxState::Error), "answered only once");
        with(|s| s.guess = Some((s.ticket, "Anlamadım: «y»".into(), "y".into())));
        let ticket = with(|s| s.ticket);
        guessed(ticket, Ok(Some(Action::Time)));
        assert_eq!(mood(), Some(NyxState::Happy));
        with(|s| s.guess = Some((s.ticket, "Anlamadım: «z»".into(), "z".into())));
        let ticket = with(|s| s.ticket);
        guessed(ticket, Err("yapay zekâ kullanılamadı: kapandı".into()));
        assert_eq!(mood(), Some(NyxState::Error));
        assert!(
            status().ends_with("kapandı"),
            "the failure shows in the settings"
        );
        reset();
    }

    #[test]
    fn the_cloud_answers_only_the_latest_sentence_once() {
        reset();
        with(|s| {
            s.ticket = 3;
            s.guess = Some((3, "Anlamadım: «x»".into(), "x".into()));
        });
        helped(2, Ok(Some(cloud::Help::Answer("eski".into()))));
        assert_eq!(mood(), None, "an older sentence's answer");
        helped(3, Ok(Some(cloud::Help::Answer("Ankara.".into()))));
        assert_eq!(mood(), Some(NyxState::Happy));
        helped(3, Err("zaman aşımı".into()));
        assert_eq!(mood(), Some(NyxState::Happy), "answered only once");
        with(|s| s.guess = Some((s.ticket, "Anlamadım: «y»".into(), "y".into())));
        let ticket = with(|s| s.ticket);
        helped(ticket, Ok(None));
        assert_eq!(mood(), Some(NyxState::Error));
        reset();
    }

    #[test]
    fn an_unmatched_sentence_is_repeated_short() {
        assert_eq!(unmatched("Dur dur."), "Anlamadım: «Dur dur.»");
        let long = "ı".repeat(MAX_HEARD + 1);
        assert_eq!(
            unmatched(&long),
            format!("Anlamadım: «{}…»", "ı".repeat(MAX_HEARD))
        );
        assert_eq!(
            unmatched(&"ı".repeat(MAX_HEARD)),
            format!("Anlamadım: «{}»", "ı".repeat(MAX_HEARD))
        );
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

    fn listening_dialog(asked: u8) {
        with(|s| {
            s.dialog = Some(Dialog {
                said: "ışığı ayarla".into(),
                asked,
                listening: true,
                opened: false,
                confirm: None,
            });
        });
    }

    fn utterance(text: &str) -> Event {
        Event::Utterance {
            text: text.into(),
            by: Trigger::Listen,
            confidence: 1.0,
            audio_ms: 900,
        }
    }

    #[test]
    fn at_most_two_questions_are_asked_then_nyx_gives_up() {
        let first = next_dialog(None, "ışığı ayarla");
        assert_eq!(first.as_ref().map(|d| d.asked), Some(1));
        let second = next_dialog(first, "ışığı ayarla mor");
        assert_eq!(second.as_ref().map(|d| d.asked), Some(2));
        assert_eq!(next_dialog(second, "ışığı ayarla mor"), None);

        reset();
        with(|s| {
            s.ticket = 4;
            s.guess = Some((4, "Anlamadım: «x»".into(), "ışığı ayarla".into()));
            s.dialog = Some(Dialog {
                said: "ışığı ayarla".into(),
                asked: MAX_QUESTIONS,
                listening: false,
                opened: false,
                confirm: None,
            });
        });
        helped(4, Ok(Some(cloud::Help::Ask("Hangi renk?".into()))));
        assert_eq!(mood(), Some(NyxState::Error), "gave up");
        assert!(with(|s| s.dialog.is_none()));
        reset();
    }

    #[test]
    fn an_answer_about_files_stays_here_and_is_asked_again_at_most_once() {
        reset();
        ask_choice(paths::Choice::sample());
        assert_eq!(mood(), Some(NyxState::Listening), "the question is up");
        follow_up("bilmem ki");
        assert_eq!(with(|s| s.dialog.as_ref().map(|d| d.asked)), Some(2));
        follow_up("bilmem ki");
        assert_eq!(mood(), Some(NyxState::Error), "gave up");
        assert!(
            with(|s| s.dialog.is_none() && s.guess.is_none()),
            "nothing went to a model"
        );
        ask_choice(paths::Choice::sample());
        follow_up("hayır");
        assert_eq!(mood(), None);
        assert!(with(|s| s.dialog.is_none() && s.choice.is_none()));
        reset();
    }

    #[test]
    fn a_warning_command_is_taken_from_an_answer_too() {
        reset();
        cloud::fake();
        with(|s| s.cloud = cloud::Provider::Agy);
        for about_files in [true, false] {
            listening_dialog(1);
            with(|s| s.choice = about_files.then(paths::Choice::sample));
            follow_up("Uyarıları kapat.");
            assert_eq!(mood(), Some(NyxState::Happy), "{about_files}");
            assert!(with(|s| s.dialog.is_none()
                && s.choice.is_none()
                && s.guess.is_none()));
        }
        assert!(cloud::sent().is_empty());
        reset();
    }

    #[test]
    fn a_weather_question_is_looked_up_and_a_late_answer_dropped() {
        reset();
        commands_log::recorded();
        memory::set_on(true);
        respond("Ankara'da hava kaç derece", Trigger::Wake);
        assert_eq!(mood(), Some(NyxState::Thinking));
        let first = with(|s| s.ticket);
        assert_eq!(
            commands_log::recorded(),
            [("Ankara'da hava kaç derece".into(), Tier::Rule)]
        );
        assert_eq!(memory::notes("Ankara nerede").len(), 1);
        respond("yarın yağmur yağacak mı", Trigger::Hotkey);
        finish(first, Ok("Ankara'da 6 derece.".into()));
        assert_eq!(mood(), Some(NyxState::Thinking), "the newer one waits");
        finish(with(|s| s.ticket), Err("ağ yok".into()));
        assert_eq!(mood(), Some(NyxState::Error));
        // A new question's answer never comes over a command.
        respond("hava nasıl", Trigger::Hotkey);
        let asked = with(|s| s.ticket);
        respond("uyarıları aç", Trigger::Hotkey);
        finish(asked, Err("ağ yok".into()));
        assert_eq!(mood(), Some(NyxState::Happy));
        for other in ["havalı bir şarkı aç", "hava durumunu youtube'da aç"] {
            assert_eq!(nyx_weather::ask(other), None, "{other}");
        }
        memory::forget_all();
        memory::set_on(false);
        reset();
    }

    #[test]
    fn an_answer_about_files_is_not_taken_for_a_password() {
        reset();
        with(|s| s.question = "Şifre nedir?".into());
        ask_choice(paths::Choice::sample());
        follow_up("kedi1234");
        assert_eq!(with(|s| s.dialog.as_ref().map(|d| d.asked)), Some(2));
        reset();
    }

    #[test]
    fn no_warning_starts_while_she_listens_answers_or_asks() {
        reset();
        assert!(!occupied());
        for heard in [State::Listening, State::Processing] {
            with(|s| s.heard = Some(heard));
            assert!(occupied());
        }
        reset();
        with(|s| s.mood = Some(NyxState::Thinking));
        assert!(occupied());
        reset();
        with(|s| s.dialog = next_dialog(None, "ışığı"));
        assert!(occupied());
        reset();
    }

    #[test]
    fn a_question_that_cannot_be_listened_to_ends_the_dialog() {
        reset();
        with(|s| {
            s.ticket = 1;
            s.guess = Some((1, "Anlamadım: «x»".into(), "ışığı ayarla".into()));
        });
        helped(1, Ok(Some(cloud::Help::Ask("Hangi renk?".into()))));
        assert_eq!(with(|s| s.dialog.as_ref().map(|d| d.asked)), Some(1));
        assert_eq!(mood(), Some(NyxState::Listening), "the question is up");
        wait_for_question(SPEECH_WAIT, None);
        assert!(with(|s| s.dialog.is_none()), "no engine to listen with");
        assert_eq!(mood(), Some(NyxState::Error));
        reset();
    }

    #[test]
    fn a_task_s_end_is_shown_once_and_only_for_the_latest_sentence() {
        use nyx_agent::End;
        let task = |ticket: u64| {
            with(|s| {
                s.ticket = ticket;
                s.guess = Some((
                    ticket,
                    String::new(),
                    "ışığı kapat sonra saati söyle".into(),
                ));
            });
        };
        reset();
        task(3);
        planned(3, End::Done("Işığı kapattım, saat 14:05.".into()));
        assert_eq!(mood(), Some(NyxState::Happy));
        // A second end of the same task, or one the user moved past, shows nothing.
        reset();
        planned(3, End::Failed("Süre doldu.".into()));
        assert_eq!(mood(), None);
        task(4);
        with(|s| s.ticket = 5);
        planned(4, End::Done("eski".into()));
        assert_eq!(mood(), None);
        // A stop says nothing more; a failure says why.
        reset();
        task(6);
        planned(6, End::Cancelled);
        assert_eq!(mood(), None);
        task(7);
        planned(7, End::Failed("Süre doldu, görevi bıraktım.".into()));
        assert_eq!(mood(), Some(NyxState::Error));
        // A question opens the dialog that counts toward the limit.
        reset();
        task(8);
        planned(8, End::Ask("Kaç olsun?".into()));
        assert_eq!(with(|s| s.dialog.as_ref().map(|d| d.asked)), Some(1));
        assert_eq!(mood(), Some(NyxState::Listening));
        // Talk the wake word brought and the cloud took for a task starts nothing.
        reset();
        task(9);
        with(|s| s.guess = Some((9, String::new(), "sonra şuna bakarız".into())));
        helped(9, Ok(Some(cloud::Help::Plan)));
        assert_eq!(mood(), None);
        assert!(with(|s| s.guess.is_none()));
        reset();
    }

    #[test]
    fn a_cancel_word_or_silence_ends_the_dialog_quietly() {
        for said in ["dur", "Nyx dur", "iptal et", "vazgeçtim", "..."] {
            reset();
            listening_dialog(1);
            heard(0, utterance(said));
            assert!(with(|s| s.dialog.is_none()), "{said}");
            assert_eq!(mood(), None, "{said}");
        }
        assert!(!cancels("durumu söyle"));
        assert!(!cancels("mor"));
        assert!(!cancels("ışığı boş bırak ve dur diyene kadar mor yap"));
        reset();
        listening_dialog(1);
        no_answer();
        assert!(with(|s| s.dialog.is_none()));
        assert_eq!(mood(), None);
        reset();
    }

    #[test]
    fn the_answer_is_joined_to_the_sentence_and_the_cloud_asked_again() {
        assert_eq!(joined("ışığı ayarla", " mor "), "ışığı ayarla mor");
        let long = joined(&"a".repeat(500), &"b".repeat(500));
        assert_eq!(long.chars().count(), MAX_JOINED);
        assert_eq!(joined("bir iki üç", "x"), "bir iki üç x");
        assert!(
            long.ends_with(&"b".repeat(MAX_ANSWER_PART)),
            "the answer stays whole"
        );
        // With no cloud to ask, the follow-up fails loudly and the dialog is over.
        reset();
        listening_dialog(1);
        heard(0, utterance("mor"));
        assert!(with(|s| s.dialog.is_none()));
        assert_eq!(mood(), Some(NyxState::Error));
        reset();
    }

    #[test]
    fn the_listen_waits_for_her_question_and_its_echo_to_end() {
        assert!(question_over(false, false, &mut None, 0), "no voice");
        let mut quiet = None;
        assert!(
            !question_over(true, false, &mut quiet, 3),
            "not started yet"
        );
        assert!(!question_over(true, true, &mut quiet, 4), "speaking");
        for tick in 0..ECHO_GAP {
            assert!(!question_over(true, false, &mut quiet, 5 + tick), "echo");
        }
        assert!(question_over(true, false, &mut quiet, 9), "stayed quiet");
        assert!(
            question_over(true, false, &mut None, SPEECH_WAIT),
            "gave up waiting"
        );
        assert!(
            !question_over(true, true, &mut None, SPEECH_WAIT),
            "a long question is not cut into"
        );
        assert!(question_over(true, true, &mut None, SPEECH_CAP));
    }

    #[test]
    fn a_listen_that_heard_nothing_ends_the_dialog() {
        reset();
        listening_dialog(1);
        heard(0, Event::State(State::Idle));
        assert!(with(|s| s.dialog.is_some()), "an older command's idle");
        heard(0, Event::State(State::Listening));
        heard(0, Event::State(State::Processing));
        assert!(with(|s| s.dialog.is_some()), "a long answer is not cut");
        heard(0, Event::State(State::Idle));
        assert!(with(|s| s.dialog.is_none()));
        assert_eq!(mood(), None);
        reset();
    }

    #[test]
    fn an_answer_that_is_a_command_needs_no_cloud() {
        reset();
        commands_log::recorded();
        listening_dialog(1);
        heard(0, utterance("saat kaç"));
        assert_eq!(mood(), Some(NyxState::Happy));
        assert!(with(|s| s.dialog.is_none()));
        assert_eq!(commands_log::recorded(), [("saat kaç".into(), Tier::Rule)]);
        reset();
    }

    #[test]
    fn her_question_and_her_give_up_line_are_logged() {
        reset();
        commands_log::recorded();
        ask_user("ışığı ayarla", "Hangi renk?");
        with(|s| s.dialog.iter_mut().for_each(|d| d.asked = MAX_QUESTIONS));
        ask_user("ışığı ayarla", "Hangi renk?");
        end_dialog();
        missed("mor gibi", GIVE_UP);
        assert_eq!(
            commands_log::recorded(),
            [
                ("Hangi renk?".into(), Tier::Question),
                ("ışığı ayarla".into(), Tier::None),
                (GIVE_UP.into(), Tier::GaveUp),
                ("mor gibi".into(), Tier::None),
                (GIVE_UP.into(), Tier::GaveUp),
            ]
        );
        reset();
    }

    #[test]
    fn only_an_answer_that_is_surely_a_command_runs_by_the_rules() {
        for free in ["evet", "hayır", "kırmızı olan", "Ahmet", "wifi", "kapat"] {
            assert!(rules(free).1.is_none(), "{free}");
        }
        for (text, bare) in [
            ("devam et", true),
            ("sonraki", true),
            ("müziği durdur", false),
            ("sonraki şarkı", false),
            ("saat kaç", false),
        ] {
            let (_, Some(Ok((action, _)))) = rules(text) else {
                panic!("{text}");
            };
            assert_eq!(needs_question(text, &action), bare, "{text}");
        }
    }

    #[test]
    fn nothing_for_kubra_reaches_the_log_or_memory_through_a_question() {
        reset();
        memory::set_on(true);
        commands_log::recorded();
        // Said to her in the listen for Nyx's answer, which hears no wake word.
        listening_dialog(1);
        heard(0, utterance("Kübra, rapor dosyasını sil."));
        assert!(with(|s| s.dialog.is_none()));
        // A question that comes while her code is awaited is not asked.
        with(|s| s.code = Some(false));
        ask_user("ışığı ayarla", "Hangi renk?");
        assert!(with(|s| s.dialog.is_none()));
        // One already being spoken gives way: a late code finds no dialog to answer.
        listening_dialog(1);
        with(|s| s.dialog.iter_mut().for_each(|d| d.listening = false));
        wait_for_question(0, None);
        assert!(with(|s| s.dialog.is_none()));
        assert_eq!(with(|s| s.code), Some(false));
        heard(0, utterance("dört yedi iki bir"));
        assert_eq!(commands_log::recorded(), []);
        assert!(memory::notes("rapor dosyasını dört yedi hangi renk").is_empty());
        memory::set_on(false);
        assert!(!crate::kubra::named("Kübra"), "a name may be the answer");
        reset();
    }

    #[test]
    fn a_state_that_never_ends_does_not_hold_a_timer_s_result() {
        reset();
        show(NyxState::Thinking, "Düşünüyorum…", false);
        finish(TIMED, Ok("Ses %50.".into()));
        assert_eq!(mood(), Some(NyxState::Thinking));
        with(|s| s.held_since = Instant::now().checked_sub(HOLD_MAX));
        say_held();
        assert_eq!(mood(), Some(NyxState::Happy));
        assert!(with(|s| s.held.is_empty() && s.held_since.is_none()));
        reset();
    }

    #[test]
    fn a_bluetooth_off_is_logged_by_what_it_did() {
        reset();
        commands_log::recorded();
        for (answer, tier) in [
            (command::BLUETOOTH_WARNING, Tier::Warned),
            ("Bluetooth kapatıldı.", Tier::Rule),
        ] {
            ran("bluetooth'u kapat", &BLUETOOTH_OFF);
            assert!(commands_log::recorded().is_empty(), "not known yet");
            let ticket = with(|s| {
                s.ticket += 1;
                s.ticket
            });
            // A newer sentence drops the answer from the pill, not from the log.
            with(|s| s.ticket += 1);
            finish(ticket, Ok(answer.into()));
            assert_eq!(
                commands_log::recorded(),
                [("bluetooth'u kapat".into(), tier)]
            );
        }
        reset();
    }

    #[test]
    fn a_timer_s_result_waits_for_the_listen_to_end() {
        reset();
        listening_dialog(1);
        finish(TIMED, Ok("Ses %50.".into()));
        assert_eq!(mood(), None, "she is listening");
        finish(TIMED, Err("Olmadı.".into()));
        end_dialog();
        show(NyxState::Thinking, "Düşünüyorum…", false);
        say_held();
        assert_eq!(mood(), Some(NyxState::Thinking), "the answer comes first");
        show(NyxState::Idle, "", false);
        say_held();
        assert_eq!(mood(), Some(NyxState::Error));
        assert!(with(|s| s.held.is_empty()));
        reset();
    }
}
