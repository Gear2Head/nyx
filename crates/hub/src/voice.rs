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
        mpsc::{RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use nyx_intent::{Intents, Match, Slot};
use nyx_light::{app, ui::NyxState};
use nyx_memory::Role;
use nyx_voice::{
    Complete, Config, Event, NameHint, Names, State, Trigger, Voice, VoiceError, WakeWord,
};
use slint::{Timer, TimerMode};

use crate::{
    agenda, cloud,
    command::{self, Action, Outcome, Wireless},
    commands_log::{self, Tier},
    document, gate, guess, island, journal, ledger, memory, paths, resume, selected,
    settings::HubPrefs,
    site,
    talk::{self, Said},
    timer, weather, when,
};

pub(crate) mod habit;
pub(crate) mod routines;
pub(crate) mod small;
pub(crate) mod song;
pub(crate) mod teach;
pub(crate) mod why;

// What is said with Ctrl+Win held.
mod held;

// What is said without the wake word or not yet to its end.
pub(crate) mod more;
mod pause;
pub(crate) mod welcome;

/// How long an answer or a failure stays in the pill at least; a long one stays until it was read.
const SHOW: Duration = Duration::from_secs(3);
/// How often a relay with no events looks whether the app ends.
const RELAY_CHECK: Duration = Duration::from_millis(100);
/// How often a new start of the engine looks whether it disturbs nobody.
const RENEW_WAIT: Duration = Duration::from_secs(1);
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
/// The most what is still being spoken holds the listen back (60 s); a long answer takes 30 s.
const SPEECH_CAP: u32 = 600;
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
/// The most turns in a row without the wake word that neither name her nor clearly go on with what
/// she said: a TV or two people talking keep her no longer than that.
const LOOSE_TURNS: u8 = 2;
/// The most turns of any kind in a row without it.
const WINDOW_TURNS: u8 = 12;
/// The longest order taken without it, in words.
const ORDER_WORDS: usize = 8;
/// Asked before an order that carries something private goes to the cloud.
const MAY_LEAVE: &str = "Bu özel görünüyor. Buluta göndereyim mi?";
pub(crate) const NEEDS_NAME: &str = "Bunun için önce adımı söyle.";
/// Said while the model that talks loads.
pub(crate) const WAKING: &str = "Sohbet modelim açılıyor, birkaç saniye bekle.";
const NO_MODEL: &str = "Yapay zekâ yok; serbest cümleler için Modelleri indir.";
const NO_LANGUAGE: &str = "O dile çeviremiyorum; İngilizce, Almanca, Fransızca, İspanyolca, \
İtalyanca ve Türkçe var.";
const WHAT_TO_TRANSLATE: &str = "Neyi çevireyim?";
const TOO_LONG: &str = "Bu çeviri için çok uzun.";
/// How long what was said stays what "bunu çevir" means.
const LAST_FRESH: Duration = Duration::from_secs(2 * 60);
/// Said while the cloud looks up a question of a talk.
const LOOKING: &str = "Bir bakayım.";
/// Cut sentences remembered for a command or task of theirs that still runs.
const MAX_CUT: usize = 8;
const CLOUD_OFF: &str = "Bunu bilmiyorum; bulut yardımı kapalı, o yüzden bakamıyorum.";
const CLOUD_OUT: &str = "Bunu bilmiyorum; bulut hesabı bağlı değil, o yüzden bakamıyorum.";
/// Why the cloud does not take a sentence it was to have first; what happens instead follows.
const NO_CLOUD: &str = "Bulut yardımı kapalı";
const NO_ACCOUNT: &str = "Bulut hesabı hazır değil";
const OFFLINE: &str = "İnternet yok";
const NO_ANSWER: &str = "Buluttan yanıt alamadım";
/// How long the model of this computer waits before it loads for what is being said: the voice, which
/// loads for the same sentence, gets its room on the GPU first, as it always did.
const WARM_AFTER: Duration = Duration::from_millis(1500);
const CLOUD_OFFLINE: &str = "Bunu bilmiyorum; internet yok, o yüzden bakamıyorum.";
const CLOUD_FAILED: &str = "Buna bakmaya çalıştım ama bir yanıt alamadım.";
/// How long a dictation waits for more to be said before it stops listening.
const DICTATION_WAIT: Duration = Duration::from_secs(8);
const DICTATING: &str = "Dinliyorum, söylediğini yazıya döküyorum.";
const BUSY_ENGINE: &str = "Ses motoru meşgul, birazdan dene.";
/// The longest sentence that may be typed; the screen agent takes no longer goal either.
pub(crate) const MAX_TYPED: usize = 300;
const NEEDS_KUBRA: &str = "Kübra için önce adını söyle, bekle.";
const TYPED_LONG: &str = "Çok uzun; en çok 300 karakter yaz.";
const TYPED_CONTROL: &str = "Bu yazıda kullanılamayan karakterler var.";
pub(crate) const TYPED_KEY: &str = "Bu yazı bir anahtara benziyor; almadım ve bir yere yazmadım.";
const TYPED_KUBRA: &str = "Kübra yalnız sesle çalışır; adını söyle, sonra isteğini.";
const NO_ENGINE: &str = "Ses motoru çalışmıyor.";
const TYPED_WAITS: &str = "Kübra yanıt bekliyor; ona yalnız sesle yanıt ver.";
pub(crate) const CLOUD_SECRET: &str = "Şifre gibi şeyleri buluta göndermem.";
const CLOUD_ENGLISH: &str =
    "İngilizce bir cümlede özel bir şey var mı anlayamıyorum, o yüzden buluta göndermedim.";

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
    /// For a guess: what is asked about and what a "hayır" moves on to.
    offers: Vec<Offer>,
    /// The question names the first two offers, so a bare yes picks neither.
    either: bool,
    /// Asked before any model saw the sentence; see [`hand_over`].
    untried: bool,
    /// She asked nothing: the user may go on talking after her answer.
    chat: bool,
}

/// A command that may have been meant, waiting for a yes.
#[derive(Clone, Debug, PartialEq)]
struct Offer {
    meant: String,
    action: Action,
    reply: String,
    /// How near it is to what was heard; see [`nyx_intent::Guess`].
    score: f32,
}

/// Who takes a sentence no rule knows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Way {
    /// The local model or the cloud, as a command.
    #[default]
    Models,
    /// The talk model, once the local model found no command in it.
    Talk,
}

/// How far the listen of a dictation is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Dictating {
    /// Asked for; the engine has not begun it yet.
    Asked,
    Open,
}

/// A command a talk brought, until it is known how it went.
struct Told {
    ticket: u64,
    text: String,
    /// Her words for when it worked.
    remark: Option<String>,
}

/// A look at where the work stands, on a thread that ends once this is dropped.
struct Resuming {
    ticket: u64,
    text: String,
    /// Where the sentence goes when it is about no project.
    back: document::Back,
    stop: Arc<AtomicBool>,
}

impl Drop for Resuming {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// What a running engine could not get.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Faults {
    /// Another program holds [`HOTKEY`].
    pub hotkey: bool,
    /// The microphone could not be opened, though it may have been since.
    pub mic: bool,
    /// The model does not know a wake word.
    pub wake: bool,
}

/// How far the engine is, for the self-check.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Ear {
    #[default]
    Off,
    Starting,
    Missing,
    Failed,
    Ready,
}

/// What the hub knows of the engine without asking it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Ears {
    pub ear: Ear,
    pub downloading: bool,
    pub faults: Faults,
    /// Whisper may use the GPU, so no game or full-screen window has it.
    pub gpu: bool,
}

/// Which files spoken commands need are on this computer.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Files {
    pub vosk: bool,
    pub whisper: bool,
    /// What stands in for whisper in the chosen language.
    pub seda: bool,
}

impl Files {
    pub(crate) fn of(config: &Config) -> Self {
        let command = config.command.as_ref();
        Self {
            vosk: config.library.is_file() && config.model_dir.join("final.mdl").is_file(),
            whisper: command.is_some_and(|c| {
                c.whisper.model.is_file() && c.whisper.server.is_file() && c.vad.model.is_file()
            }),
            seda: command.is_some_and(|c| c.spare(crate::language::current()).present()),
        }
    }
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
    /// A sentence is being transcribed and its words have not come yet.
    transcribing: bool,
    /// What Nyx shows.
    mood: Option<NyxState>,
    /// That is only the line of a screen task, with no answer still being found under it.
    task: bool,
    /// The command now heard was cancelled, or began with "Kübra" while she is off: its events
    /// are dropped until the engine is idle again.
    ignoring: bool,
    /// The command now heard began with "Kübra" and goes to her.
    kubra: bool,
    /// A listen for Kübra's code was asked (`false`) and has begun (`true`). Until it ends, words
    /// it brings that Kübra no longer waits for are dropped unseen: a late code never leaks.
    code: Option<bool>,
    /// What is heard goes into the bar's field and is no command.
    dictating: Option<Dictating>,
    /// What is heard while Ctrl+Win is held, or was just let go, is pasted and is no command.
    pressed: Option<held::Held>,
    /// Whether the engine hears a dictation by those keys that nobody waits for any more.
    stray: held::Stray,
    /// A dictation ended before the listen it had asked for began: that one is cancelled as it does.
    unwanted: bool,
    /// Kübra's name came while Nyx spoke: that command is Nyx's own echo, so its states and wake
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
    /// What this engine could not get, for the self-check.
    faults: Faults,
    /// Why the choice could not be kept, until a save works.
    save_error: String,
    /// Engines being dropped on threads of their own; each lets go of Win+Alt+N when it ends.
    retiring: Vec<thread::JoinHandle<()>>,
    /// The threads that start engines and pass their events on; joined at the end.
    relays: Vec<thread::JoinHandle<()>>,
    /// Set at the end, so every relay stops within [`RELAY_CHECK`] of it.
    quitting: Arc<AtomicBool>,
    intents: Option<Intents>,
    /// The user's names for whisper, shared with the engine; see [`hint_names`].
    hint: NameHint,
    /// The line shown last.
    pill: String,
    /// Whether [`hint_names`] fills the hint. Nothing turns it on yet: with the names, whisper put
    /// "Wi-Fi'yi aç" as "Işı, aç", which turned the light on.
    hinting: bool,
    /// The ticket of the sentence the local model is thinking about, and what to show if it
    /// cannot map it either.
    guess: Option<(u64, String, String)>,
    /// The cloud help the user chose in the settings.
    cloud: cloud::Provider,
    /// It is asked before any model of this computer, for what may leave.
    direct: bool,
    /// The sentence it was asked first, and whether the small model takes that if it fails.
    first: Option<(u64, bool)>,
    /// The sentence it could not take, which does not go to it again.
    homed: Option<u64>,
    /// The English one no rule knew: only an answer may come of it, whatever language is chosen by
    /// then.
    puzzled: Option<u64>,
    /// She said why the cloud cannot; not said again until it could.
    cloudless: bool,
    /// The user's site names, read with the other choices at the start.
    sites: Option<BTreeMap<String, String>>,
    /// The newest sentences whose answer the user cut, at most [`MAX_CUT`].
    cut: Vec<u64>,
    /// The question Nyx asked and waits to have answered, if any.
    dialog: Option<Dialog>,
    /// Bluetooth offs by ticket, logged once their answer says whether they ran.
    unlogged: Vec<(u64, String)>,
    /// Timers' results that wait for Nyx to stop listening and answering.
    held: Vec<(NyxState, String)>,
    /// When the first of them began to wait.
    held_since: Option<Instant>,
    /// The result the pill shows for a while.
    standing: Option<(NyxState, String)>,
    /// The open question is about a routine the user teaches or deletes.
    lesson: Option<teach::Asked>,
    /// Her last question, to tell a password said as its answer.
    question: String,
    /// The sentence that was the latest at the last "Hepsini sil": nothing more of it is kept.
    wiped: Option<u64>,
    /// The files or folders the open question is about; the answer picks one here, not in the cloud.
    choice: Option<paths::Choice>,
    /// The open question is about a reminder or the to-do list; answered here as well.
    agenda: Option<agenda::Question>,
    /// The open question is about a routine she offers.
    habit: Option<habit::Asked>,
    /// What asked where the work stands, until that is told or the user moves on.
    resuming: Option<Resuming>,
    /// The open question asks what to translate into this language.
    translating: Option<nyx_talk::Language>,
    /// What "bunu çevir" points at: the latest answer to a question, or what was just translated.
    /// Any other sentence drops it.
    last: Option<(String, Instant)>,
    /// Talk about what is no command is on in the settings.
    talk: bool,
    /// The model that talks is there.
    brain: bool,
    /// Who takes the latest sentence when the local model finds no command in it.
    way: Way,
    /// What she said so far of the answer under way.
    saying: String,
    /// She said why she cannot talk; not said again until she could.
    unready: bool,
    told: Option<Told>,
    /// Counts the commands talk brought, so the words after them vary.
    told_count: u64,
    /// She asks whether the order in the dialog may go to the cloud; what to say if that fails.
    leave: Option<String>,
    /// A task waits to hear whether the cloud may read what one of the user's own tools answers;
    /// dropped, it is a no.
    share: Option<SyncSender<bool>>,
    /// The sentence whose question the cloud has out of a talk.
    looking: Option<u64>,
    /// The latest sentence came in a talk without the wake word, and whether it clearly goes on
    /// with it.
    window: Option<bool>,
    /// The turns in a row without the wake word, and the unclear ones among the last.
    turns: (u8, u8),
    /// The latest sentence was typed: its question waits for the keyboard and opens no microphone.
    typed: bool,
    /// The latest sentence and what Vosk made of the same audio; only guesses use it.
    also: (String, String),
    /// The latest sentence, when it was typed or said by name by nobody unknown: only that goes into
    /// the [`ledger`], once.
    called: Option<String>,
    /// The ticket when they came: only a command begun since is theirs.
    called_at: u64,
    /// The latest words came from a listen open to the room, though what they go on with was said
    /// by name; see [`pause`].
    overheard: bool,
    /// The last step and the listen after it.
    more: more::More,
    /// She waits a moment longer for what the user has yet to say.
    pause: Option<pause::Kept>,
    /// Echo cancellation is on in the settings; [`nyx_voice::echo`] says whether it works.
    echo_free: bool,
    /// A sentence she asked about and what the user said no to; see [`turned_down`].
    refused: (String, Vec<Action>),
}

thread_local! {
    static SPEECH: RefCell<Speech> = RefCell::default();
    static AFTER: Timer = Timer::default();
    /// Waits for a question to be spoken, then for its answer.
    static FOLLOW: Timer = Timer::default();
    /// Looks for the end of a listen a timer's result waits for.
    static HELD: Timer = Timer::default();
    static GPU_LATER: Timer = Timer::default();
    static RENEW: Timer = Timer::default();
    static WARM: Timer = Timer::default();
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
        cloud_first,
        talk_stay,
        command_log,
        requests,
        memory,
        talk,
        folders,
        city,
        routines,
        song,
        song_told,
        follow_up,
        echo,
        welcomed,
        unread,
        ..
    } = HubPrefs::load(&prefs);
    nyx_voice::cancel_echo(echo);
    talk::set_stay(talk_stay);
    welcome::set_due(!welcomed && unread.is_none());
    song::start(song, song_told);
    more::start(follow_up);
    routines::set(routines);
    paths::set_roots(folders);
    weather::set_city(city);
    ledger::start(requests);
    commands_log::set_on(command_log);
    commands_log::learn();
    memory::set_on(memory);
    with(|s| {
        s.prefs = Some(prefs);
        s.on = on;
        s.sites = Some(sites);
        s.echo_free = echo;
        s.cloud = provider;
        s.direct = cloud_first;
        s.talk = talk;
        s.brain = talk::present();
    });
    if provider != cloud::Provider::Off {
        cloud::refresh();
    }
    app::on_refresh(|| {
        game_changed();
        crate::saves::look();
        crate::shell::light_changed();
    });
    if on {
        launch();
    }
}

/// Stops the engine at the end; waits for its threads, so only after the event loop.
pub fn stop() {
    song::cancel();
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
    talk::stop();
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
    } else if crate::plan::running() {
        // Its steps are the cloud's.
        drop_listen();
        end_dialog();
        crate::plan::cancel();
        outdate();
        crate::speech::stop();
        show(NyxState::Idle, "", false);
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

/// Whether the cloud is asked before the models of this computer.
pub fn cloud_first() -> bool {
    with(|s| s.direct)
}

/// Turns that on or off and keeps the choice.
pub fn set_cloud_first(on: bool) {
    with(|s| s.direct = on);
    kept(island::write(|prefs| prefs.cloud_first = on));
}

/// The cloud that is asked first, whether or not it can answer now.
pub(crate) fn first_cloud() -> Option<cloud::Provider> {
    with(|s| (s.direct && s.cloud != cloud::Provider::Off).then_some(s.cloud))
}

/// How long the model that talks stays loaded, by its place in the settings' list.
pub fn set_talk_stay(index: i32) {
    let minutes = talk::pick_stay(index);
    kept(island::write(|prefs| prefs.talk_stay = minutes));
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

pub fn talk_on() -> bool {
    with(|s| s.talk)
}

/// Whether the model that talks is on this computer.
pub fn talk_model() -> bool {
    with(|s| s.brain)
}

/// Turns the talk on or off and keeps the choice; off, what was said is forgotten.
pub fn set_talk(on: bool) {
    if !on {
        end_talk();
        talk::cancel();
        talk::forget();
        talk::rest();
    }
    let path = with(|s| {
        s.talk = on;
        s.prefs.clone()
    });
    let saved = path.map_or(Ok(()), |path| {
        let mut prefs = HubPrefs::load(&path);
        prefs.talk = on;
        prefs.save(&path)
    });
    let error = saved.err().map_or_else(String::new, |e| {
        format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner.")
    });
    with(|s| s.save_error = error);
    crate::shell::voice_changed();
}

/// Ends the listen after her answer and the answer under way.
fn end_talk() {
    let listens = with(|s| s.dialog.as_ref().filter(|d| d.chat).map(|d| d.listening));
    let answers = with(|s| {
        s.guess.as_ref().is_some_and(|(ticket, ..)| {
            s.window.is_some() || s.way == Way::Talk || s.looking == Some(*ticket)
        })
    });
    if listens.is_none() && !answers {
        return;
    }
    if listens.is_some() {
        end_dialog();
    }
    if listens == Some(true) {
        with(|s| {
            if let Some(voice) = &s.voice {
                voice.cancel();
            }
            // What that listen still brings is dropped with it, until the engine is idle.
            s.ignoring = true;
        });
    }
    outdate();
    crate::speech::stop();
    show(NyxState::Idle, "", false);
}

/// Deletes everything remembered; what the latest sentence still brings is not kept after it.
pub fn forget_memory() {
    forget_talk();
    memory::forget_all();
}

/// Before something is deleted from the memory: the conversation goes, and what the latest sentence
/// still brings, which may tell the same again, is not kept.
pub(crate) fn forget_talk() {
    with(|s| s.wiped = Some(s.ticket));
    small::forget();
    why::forget();
    talk::forget();
}

/// Something of the memory was deleted since the latest sentence was said.
pub(crate) fn wiped() -> bool {
    with(|s| s.wiped == Some(s.ticket))
}

/// Keeps something said about the latest sentence, unless the memory was emptied since it was said.
fn keep(role: Role, text: &str) {
    if nyx_memory::looks_secret(text) {
        return;
    }
    let text = &*crate::english::reply(text);
    // What may have been said to somebody else in the room is not kept.
    if !wiped() && with(|s| s.window != Some(false)) {
        memory::episode(role, text);
    }
}

/// Logs a sentence of a talk, unless it may have been said to somebody else in the room.
fn log_talk(text: &str, tier: Tier) {
    if with(|s| s.window != Some(false)) {
        commands_log::record(text, tier, &[]);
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
    let opened = gate::pass("explorer").and_then(|()| {
        let dir = commands_log::folder()?;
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
    let talk = if talk_on() { talk::download_size() } else { 0 };
    let bytes =
        nyx_voice::download_size(crate::language::current()) + nyx_tts::download_size() + talk;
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

/// How the engine stands, for the self-check.
pub(crate) fn ears() -> Ears {
    with(|s| Ears {
        ear: match s.engine {
            _ if !s.on => Ear::Off,
            Engine::Off | Engine::Starting => Ear::Starting,
            Engine::Missing => Ear::Missing,
            Engine::Failed(_) => Ear::Failed,
            Engine::Running => Ear::Ready,
        },
        downloading: s.download.is_some(),
        faults: s.faults,
        gpu: s.gpu != Some(false),
    })
}

/// Which recognizer takes commands now, for the Asistan page.
pub fn recognizer() -> String {
    with(|s| {
        if !s.on || s.engine != Engine::Running {
            return "Çalışmıyor".to_owned();
        }
        if crate::english::on() {
            return match (s.whisper, s.gpu, s.seda) {
                (true, Some(false), true) => {
                    "İngilizce yedek model, işlemcide (oyun ya da tam ekran var)"
                }
                (true, None | Some(true), _) => "Whisper, İngilizce",
                (false, _, true) => "İngilizce yedek model, işlemcide",
                _ => "İngilizceyi tanıyan yok; modelleri indir",
            }
            .to_owned();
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

/// Looks again which of the files the chosen language needs are there; the engine opens them itself
/// with the next command.
pub fn look_for_files() {
    if let Ok(config) = Config::new() {
        let files = Files::of(&config);
        with(|s| s.seda = files.seda);
    }
    crate::shell::voice_changed();
}

/// Whether echo cancellation is on in the settings.
pub fn echo() -> bool {
    with(|s| s.echo_free)
}

/// Turns echo cancellation on or off and keeps the choice; the running engine follows.
pub fn set_echo(on: bool) {
    nyx_voice::cancel_echo(on);
    with(|s| s.echo_free = on);
    kept(island::write(|prefs| prefs.echo = on));
}

/// What really became of that choice, for the settings; empty while it is off.
pub fn echo_status() -> String {
    let (on, running) = with(|s| (s.echo_free, s.on && s.engine == Engine::Running));
    if !on {
        ""
    } else {
        echo_line(running, nyx_voice::echo())
    }
    .to_owned()
}

fn echo_line(running: bool, echo: nyx_voice::Echo) -> &'static str {
    use nyx_voice::Echo;
    match echo {
        _ if !running => "Şu an çalışmıyor: sesli komut açık ve hazır değil.",
        Echo::Off => "Şu an çalışmıyor: mikrofon henüz açılmadı.",
        Echo::Active => "Çalışıyor: Windows yankı gidermenin açık olduğunu bildiriyor.",
        Echo::Unsupported => {
            "Çalışmıyor: mikrofonun sürücüsü ya da bu Windows sürümü sunmuyor. Nyx eskisi gibi \
dinliyor."
        }
    }
}

/// The local language model for sentences the rules miss is there.
pub fn local_model() -> bool {
    with(|s| s.llm)
}

/// Why the last choice could not be kept, empty once a save worked.
pub fn save_error() -> String {
    with(|s| s.save_error.clone())
}

/// Notes whether a choice made elsewhere was kept, for [`save_error`].
pub(crate) fn kept(saved: std::io::Result<()>) {
    let error = saved.err().map_or_else(String::new, |e| {
        format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner.")
    });
    with(|s| s.save_error = error);
    crate::shell::voice_changed();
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
    config.complete = Some(
        Complete::new(|text| {
            // What Kübra waits for, such as her code, is not looked at.
            !crate::kubra::waits() && whole(text) && !awaits(text)
        })
        // A sentence that breaks off ("… ve") gets longer to be finished.
        .holding(|text| !crate::kubra::waits() && crate::english::unfinished(text)),
    );
    config.tap = crate::identity::tap();
    if let Some(asr) = &mut config.command {
        asr.hint = with(|s| s.hint.clone());
    }
    let Files {
        vosk: present,
        whisper,
        seda,
    } = Files::of(&config);
    let llm = nyx_voice::llm::Paths::new().is_ok_and(|paths| paths.present());
    let generation = with(|s| {
        if s.voice.is_some() || s.starting {
            return None;
        }
        s.whisper = whisper;
        s.llm = llm;
        s.seda = seda;
        s.note.clear();
        s.faults = Faults::default();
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
    if gate::pass("microphone").is_err() {
        return;
    }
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
        s.dictating = None;
        s.pressed = None;
        s.stray = held::Stray::default();
        s.unwanted = false;
        s.ticket += 1;
        s.engine = Engine::Off;
        s.note.clear();
        s.voice.take()
    });
    GPU_LATER.with(Timer::stop);
    end_dialog();
    crate::plan::cancel();
    song::cancel();
    crate::lychnos::cancel();
    talk::cancel();
    talk::rest();
    if let Some(voice) = voice {
        retire(voice);
    }
    // Nor does its listen's end come any more.
    crate::duck::listen(false);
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
    crate::meeting::resume();
    crate::shell::voice_changed();
}

/// Has the engine write a meeting down and send it to `notes`, or end that; `false` without one.
pub(crate) fn meeting(notes: Option<std::sync::mpsc::Sender<nyx_voice::Meeting>>) -> bool {
    with(|s| s.voice.as_ref().map(|voice| voice.meeting(notes)).is_some())
}

/// Gives whisper the user's names for the listen that began, or none when what it hears is or may
/// be Kübra's: her sentence, her code or a cancel for her. Every listen begins here before a word of
/// it is sent, so one after a change of the settings has the new names, and one for Kübra keeps
/// none until the next that is not.
fn hint_names() {
    let hint = with(|s| s.hint.clone());
    // They get Turkish endings, "Discord'u", which English speech has not.
    if crate::english::on()
        || with(|s| !s.hinting || s.kubra || s.echo || s.ignoring)
        || kubra_waits()
    {
        return hint.clear();
    }
    hint.set(&names());
}

/// The names the hub already holds; nothing is read or fetched for them.
fn names() -> Names {
    let written = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    let folders = paths::roots();
    let folders = folders.iter().filter_map(|folder| folder.file_name());
    let scenes = scenes();
    let scenes = scenes.iter().filter_map(|scene| scene.rsplit_once(':'));
    let mut sites = written(command::SEARCH_SITES);
    sites.extend(self::sites().into_keys());
    let (mut titles, ..) = crate::spotify::playlists();
    // Named in Turkish like the playlists, which has no kind of its own.
    titles.extend(scenes.map(|(name, _)| name.to_owned()));
    Names {
        apps: written(command::FOREIGN_APPS),
        folders: folders.map(|f| f.to_string_lossy().into_owned()).collect(),
        artists: titles,
        sites,
    }
}

fn heard(generation: u64, event: Event) {
    if with(|s| s.generation) != generation {
        return;
    }
    // Before anything of her sentence is transcribed; the engine speaks of the listen after this.
    if let Event::Wake {
        word: WakeWord::Kubra,
        ..
    } = event
    {
        with(|s| s.hint.clear());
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
            // Else this would wait for its end.
            song::cancel();
            why::begin();
            show(
                NyxState::Error,
                "Kübra kapalı; Ayarlar > Sistem'den aç.",
                true,
            );
        }
        Event::Wake { word, over, .. } => {
            crate::identity::woke(word == WakeWord::Nyx);
            if over {
                cut_off();
            }
            // Only Kübra's name may still be Nyx's own echo; the engine has told "Nyx" from it.
            let kubra = word == WakeWord::Kubra;
            let echo = kubra && crate::speech::speaking();
            with(|s| {
                s.kubra = kubra && !echo;
                // Her sentence is hers, not the dictation's.
                if s.kubra {
                    s.dictating = None;
                }
            });
            wake(echo);
        }
        // "Dur" over her voice does what it does after the wake word, but is no code for Kübra.
        Event::Hush => {
            hush(Trigger::Wake);
        }
        Event::State(state) => {
            if with(|s| held::stray(s, state)) {
                return;
            }
            let unanswered = with(|s| {
                let Some(dialog) = s.dialog.as_mut().filter(|d| d.listening) else {
                    return false;
                };
                dialog.opened |= state == State::Listening;
                state == State::Idle && dialog.opened
            });
            let ignoring = with(|s| {
                s.heard = Some(state);
                held::state(s, state);
                pause::state(s, state);
                s.transcribing = state == State::Processing;
                if state == State::Idle {
                    s.echo = false;
                    s.kubra = false;
                    // The Idle of the command that asked for the code comes before its listen.
                    if s.code == Some(true) {
                        s.code = None;
                    }
                    // The same for a dictation's; nothing more was said into it.
                    if s.dictating == Some(Dictating::Open) {
                        s.dictating = None;
                    }
                    std::mem::take(&mut s.ignoring)
                } else {
                    if state == State::Listening && s.code == Some(false) {
                        s.code = Some(true);
                    }
                    if state == State::Listening {
                        // The held keys' own listen has taken the place of the unwanted one.
                        if std::mem::take(&mut s.unwanted) && s.pressed.is_none() {
                            s.ignoring = true;
                            if let Some(voice) = &s.voice {
                                voice.cancel();
                            }
                        } else if s.dictating.is_some() {
                            s.dictating = Some(Dictating::Open);
                        }
                    }
                    let ignoring = s.ignoring || s.echo;
                    s.typed &= ignoring;
                    ignoring
                }
            });
            if state == State::Listening {
                hint_names();
            }
            if state == State::Idle && !ignoring {
                crate::identity::idle();
            }
            // Not for a dictation, a code or an answer, which she listens for on her own.
            let hers = with(|s| {
                let answer = s.dialog.as_ref().is_some_and(|d| d.listening);
                s.code.is_some() || s.dictating.is_some() || answer
            });
            crate::duck::listen(state == State::Listening && !ignoring && !hers);
            if state == State::Listening && !ignoring && hers && with(|s| s.code.is_none()) {
                crate::identity::listens();
            }
            match state {
                _ if ignoring => {}
                State::Listening => {
                    // It would cover what is heard and what comes of it.
                    crate::agents::yield_sheet();
                    // The hotkey while she asks or answers: as after the wake word, what follows
                    // is a new sentence, which the listen to come would cut.
                    if with(|s| s.dialog.as_ref().is_some_and(|d| !d.listening)) {
                        end_dialog();
                    }
                    let more = more::began();
                    // The rest of a routine would run, and be told, while the user speaks.
                    routines::stop();
                    song::cancel();
                    talk::cancel();
                    crate::speech::stop();
                    crate::speech::warm();
                    gpu(!island::covered_now());
                    if !hers {
                        warm();
                    }
                    // A question no voice said has just been written: it stays to be read.
                    let question = with(|s| {
                        let asked = s.dialog.as_ref().is_some_and(|d| !d.chat);
                        (asked && !s.pill.is_empty()).then(|| s.pill.clone())
                    })
                    .filter(|_| !crate::speech::enabled());
                    let line = crate::kubra::listening_line()
                        .or_else(|| with(|s| s.kubra).then_some("Kübra dinliyor…"))
                        .or(more)
                        .or_else(pause::line)
                        .or_else(|| (dictating() || held::on()).then_some(DICTATING))
                        .or(question.as_deref())
                        .unwrap_or("Dinliyorum…");
                    show(NyxState::Listening, line, false);
                }
                State::Processing | State::Idle if more::stays() => {}
                State::Processing if dictating() => {
                    // Asked for now, the listen begins right behind what is being transcribed, so
                    // the next words are not lost; refused, it is asked for again after them.
                    ask_dictation();
                    show(NyxState::Thinking, "Yazıya döküyorum…", false);
                }
                State::Processing if held::on() => {
                    show(NyxState::Thinking, "Yazıya döküyorum…", false);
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
        Event::Audio(audio) => crate::identity::audio(audio),
        Event::Utterance {
            text,
            also,
            by,
            audio_ms,
            ..
        } => {
            with(|s| {
                s.transcribing = false;
                s.also = Default::default();
            });
            // Written, never run, shown or kept.
            if by == Trigger::Dictate {
                nyx_kubra::code::wipe(also);
                return held::said(text, audio_ms);
            }
            // A code or a cancel for Kübra is hers alone: never shown, repeated or kept.
            if crate::kubra::wants_speech() {
                // Vosk's hearing of her code goes as the text does.
                nyx_kubra::code::wipe(also);
                return crate::kubra::spoken(text);
            }
            if by == Trigger::Listen && with(|s| s.code.is_some()) {
                nyx_kubra::code::wipe(also);
                return nyx_kubra::code::wipe(text);
            }
            if with(|s| s.ignoring || (s.echo && by == Trigger::Wake)) {
                return;
            }
            let text = if dictating() || with(|s| s.kubra) {
                text
            } else {
                in_turkish(&text)
            };
            if by != Trigger::Hotkey && !crate::identity::admits(&text, by == Trigger::Listen) {
                with(|s| s.kubra = false);
                return nyx_kubra::code::wipe(also);
            }
            if dictating() && !with(|s| s.kubra) {
                return dictated(&text);
            }
            // Before anything else sees it, as the room may have said it.
            if by == Trigger::Listen && more::listening() {
                return more::heard(&text);
            }
            with(|s| s.overheard = by == Trigger::Listen);
            let Some((text, also, by)) = pause::held(text, also, by) else {
                return;
            };
            // Meant for Kübra but not brought by her wake word: neither run, kept nor sent.
            if !with(|s| s.kubra) && crate::kubra::named(&text) {
                end_dialog();
                why::begin();
                return show(NyxState::Error, NEEDS_KUBRA, true);
            }
            if by == Trigger::Listen && with(|s| s.dialog.as_ref().is_some_and(|d| d.listening)) {
                with(|s| s.also = (text.trim().to_owned(), also));
                return follow_up(&text);
            }
            if with(|s| std::mem::take(&mut s.kubra)) {
                island::said(&text);
                song::forget();
                why::begin();
                crate::kubra::request(&text);
            } else {
                with(|s| s.also = (text.trim().to_owned(), also));
                respond(&text, by);
            }
        }
        // It may come twice, once from the capture and once from the engine.
        Event::Microphone => {
            with(|s| {
                s.faults.mic = false;
                if s.note.starts_with("mikrofon") {
                    s.note.clear();
                }
            });
            crate::shell::voice_changed();
        }
        Event::Echo => crate::shell::voice_changed(),
        Event::Hold(hold) => held::key(hold),
        Event::Dictating(turn) => held::opened(turn),
        Event::Error(error) => {
            // The end of the listen may never come.
            crate::duck::listen(false);
            held::failed();
            let note: String = error.to_string().chars().take(MAX_NOTE).collect();
            let fatal_voice = with(|s| {
                match &error {
                    VoiceError::Hotkey(_) => s.faults.hotkey = true,
                    VoiceError::Audio(_) | VoiceError::MicSilent => s.faults.mic = true,
                    VoiceError::WakeWordUnknown(_) => s.faults.wake = true,
                    _ => {}
                }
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
                s.dictating = None;
                s.unwanted = false;
                Some(s.voice.take())
            });
            crate::shell::voice_changed();
            let fatal = fatal_voice.is_some();
            // The broken engine goes, so a download or a new start can bring a working one.
            if let Some(Some(voice)) = fatal_voice {
                retire(voice);
            }
            // Both are told at once, not after a song was found.
            if fatal {
                song::cancel();
                why::aside(|| show(NyxState::Error, "Ses motoru çalışmıyor.", true));
            } else if matches!(error, VoiceError::Audio(_)) {
                song::cancel();
                end_dictation();
                why::aside(|| show(NyxState::Error, "Mikrofon açılamadı.", true));
            } else if matches!(error, VoiceError::MicSilent) {
                song::cancel();
                end_dictation();
                why::aside(|| show(NyxState::Error, "Mikrofondan ses gelmiyor.", true));
            }
        }
    }
}

/// Whether the sentence heard now is for Kübra.
pub(crate) fn to_kubra() -> bool {
    with(|s| s.kubra)
}

/// Runs `text`, which waited for the owner's code, as what follows the wake word, or Kübra's.
pub(crate) fn resume(text: &str, kubra: bool) {
    // Her code or a cancel comes first; nothing may run into it.
    if kubra_waits() {
        return put(NyxState::Error, TYPED_WAITS, true);
    }
    drop_listen();
    end_dialog();
    talk::cancel();
    routines::stop();
    song::cancel();
    crate::speech::stop();
    with(|s| {
        s.typed = false;
        s.also = Default::default();
        // An unclear voice said it, so it is nothing for the ledger.
        s.overheard = true;
    });
    if kubra {
        island::said(text);
        song::forget();
        crate::kubra::request(text);
    } else if crate::kubra::named(text) {
        show(NyxState::Error, NEEDS_KUBRA, true);
    } else {
        respond(text, Trigger::Wake);
    }
}

/// Whether the next sentence goes into the bar's field and runs nothing.
pub(crate) fn takes_dictation() -> bool {
    dictating() && !with(|s| s.kubra)
}

/// Whether `text` only answers the question she listens for and can run nothing `allowed` does
/// not cover: a no or a cancel, or a yes or pick where every command offered is allowed.
pub(crate) fn only_answers(text: &str, allowed: fn(&Action) -> bool) -> bool {
    let named = named_guess(text).is_some();
    with(|s| {
        let Some(dialog) = s.dialog.as_ref().filter(|d| d.listening && !d.chat) else {
            return false;
        };
        let Some((action, _)) = &dialog.confirm else {
            // "Buluta göndereyim mi?": a no sends nothing.
            return s.leave.is_some() && (cancels(text) || sends(text) == Some(false));
        };
        if !named && cancels(text) {
            return true;
        }
        // A no to an untried guess hands the sentence to the models, which may act on it.
        if !named && agrees(text) == Some(false) {
            return !dialog.untried;
        }
        (named || agrees(text) == Some(true))
            && allowed(action)
            && dialog.offers.iter().all(|offer| allowed(&offer.action))
    })
}

/// Whether `text` is the word that stops her. The rule for "iptal et" takes any "… iptal et", so
/// what surely cancels a reminder is not.
pub(crate) fn stops(text: &str) -> bool {
    matches!(rules(text).1, Some(Ok((Action::Stop, _))))
        && !agenda::parse(text).is_some_and(|wish| wish.sure())
}

/// Drops `text`, heard in the listen after a step, unless it names her: the room said it, not
/// somebody to her. `false` when it was heard in any other listen.
pub(crate) fn overheard(text: &str) -> bool {
    let room = more::listening() && !more::calls(text);
    if room {
        more::ignore();
    }
    room
}

/// The stop or cancel word someone not yet known said: the word itself runs, not their sentence.
pub(crate) fn stop_said(word: &str) {
    if leave_dictation() {
        return;
    }
    cut_off();
    respond(word, Trigger::Wake);
}

/// "Dur": cuts her off and does what the word does, but is no code for Kübra.
fn hush(by: Trigger) {
    crate::identity::let_go();
    cut_off();
    if !crate::kubra::wants_speech() {
        respond("dur", by);
    } else if crate::kubra::listening_line().is_none() {
        crate::kubra::spoken("dur".to_owned());
    }
}

/// [`hush`] for a button, which also ends a listen under way.
pub(crate) fn quiet() {
    if leave_dictation() {
        return;
    }
    if !kubra_waits() {
        drop_listen();
    }
    hush(Trigger::Hotkey);
}

/// Cancels the listen under way or about to begin; the words it still brings are dropped.
fn drop_listen() {
    end_dictation();
    with(|s| {
        held::give_up(s);
        let asked = !s.typed && s.dialog.as_ref().is_some_and(|d| d.listening);
        if (asked || matches!(s.heard, Some(State::Listening | State::Processing)))
            && let Some(voice) = &s.voice
        {
            voice.cancel();
            s.ignoring = true;
        }
    });
}

/// Whether what is heard goes into the bar's field.
pub(crate) fn dictating() -> bool {
    with(|s| s.dictating.is_some())
}

/// Hears what the user dictates for the bar, sentence after sentence, until it is ended or nothing
/// more is said. Only the bar begins one, for the user's own key, click or words.
pub(crate) fn dictate() -> Result<(), &'static str> {
    if kubra_waits() {
        return Err(TYPED_WAITS);
    }
    if let Some(why) = deaf() {
        return Err(why);
    }
    if dictating() {
        return Ok(());
    }
    clear_the_way();
    if ask_dictation() {
        Ok(())
    } else {
        // What was under way is dropped, so nothing else would take its line away.
        show(NyxState::Idle, "", false);
        Err(BUSY_ENGINE)
    }
}

/// Ends everything that hears, asks or talks, before a dictation.
fn clear_the_way() {
    drop_listen();
    end_dialog();
    talk::cancel();
    crate::plan::cancel();
    routines::stop();
    song::cancel();
    crate::lychnos::cancel();
    crate::speech::stop();
    outdate();
}

/// Asks the engine for the next listen of a dictation; `false` when it takes nothing now.
fn ask_dictation() -> bool {
    with(|s| {
        let asked = std::mem::take(&mut s.unwanted)
            || s.voice
                .as_ref()
                .is_some_and(|voice| voice.listen_for(DICTATION_WAIT));
        #[cfg(test)]
        let asked = asked || tests::HEARS.get();
        if asked {
            s.dictating = Some(Dictating::Asked);
        }
        asked
    })
}

/// What was heard in a dictation. It goes to the bar alone: neither shown on the island, logged,
/// remembered nor sent anywhere, and nothing but "dur" is taken as a command.
fn dictated(text: &str) {
    let ends = crate::dictation::ends(text) || crate::english::ends_dictation(text);
    if ends || !crate::bar::dictated(text) {
        leave_dictation();
    } else if with(|s| s.dictating == Some(Dictating::Open)) && !ask_dictation() {
        end_dictation();
        show(NyxState::Error, BUSY_ENGINE, true);
    }
}

/// Stops hearing for a dictation, if one is heard; what it still brings is dropped.
fn end_dictation() -> bool {
    with(|s| {
        let Some(stage) = s.dictating.take() else {
            return false;
        };
        s.unwanted = stage == Dictating::Asked;
        if matches!(s.heard, Some(State::Listening | State::Processing)) {
            s.ignoring = true;
            if let Some(voice) = &s.voice {
                voice.cancel();
            }
        }
        true
    })
}

/// [`end_dictation`], and Nyx is idle again.
pub(crate) fn leave_dictation() -> bool {
    let ended = end_dictation();
    if ended {
        show(NyxState::Idle, "", false);
    }
    ended
}

/// Why `text` is Kübra's, whom only the voice reaches; `None` when it is not.
pub(crate) fn hers(text: &str) -> Option<&'static str> {
    if kubra_waits() {
        Some(TYPED_WAITS)
    } else {
        nyx_intent::fold(text)
            .split_whitespace()
            .any(|word| word.starts_with("kubra"))
            .then_some(TYPED_KUBRA)
    }
}

/// `text` as it may be typed, or why not. What is Kübra's is only ever said: she is told by her
/// wake word, and her code must not stand on the screen.
pub(crate) fn typable(text: &str) -> Result<&str, &'static str> {
    let text = text.trim();
    if let Some(why) = hers(text) {
        Err(why)
    } else if nyx_clip::holds_key(text) {
        Err(TYPED_KEY)
    } else if text.chars().count() > MAX_TYPED {
        Err(TYPED_LONG)
    } else if text.chars().any(char::is_control) {
        Err(TYPED_CONTROL)
    } else {
        Ok(text)
    }
}

/// Runs a typed sentence as if it was said, or as the answer to an open question; with `screen` it
/// is a goal for the screen agent. Refused, it answers why, and nothing of it is shown or kept.
pub(crate) fn typed(text: &str, screen: bool) -> Result<(), &'static str> {
    let text = typable(text).inspect_err(|line| {
        if !why::asked(text) {
            why::note(why::told(line));
        }
    })?;
    if !text.chars().any(char::is_alphanumeric) {
        return Ok(());
    }
    drop_listen();
    crate::speech::stop();
    with(|s| {
        s.typed = true;
        s.also = Default::default();
    });
    if screen {
        end_dialog();
        talk::cancel();
        crate::plan::cancel();
        routines::stop();
        song::cancel();
        song::forget();
        with(|s| s.window = None);
        why::begin();
        island::said(text);
        crate::screen::typed(text);
    } else if asks() {
        follow_up(&in_turkish(text));
    } else {
        respond(&in_turkish(text), Trigger::Hotkey);
    }
    Ok(())
}

impl Speech {
    /// Whether the engine runs without a model that is there by now.
    fn behind(&self, files: &Files) -> bool {
        files.whisper && !self.whisper || files.seda && !self.seda
    }

    fn deaf(&self) -> Option<&'static str> {
        #[cfg(test)]
        if tests::HEARS.get() {
            return None;
        }
        (self.voice.is_none() || self.engine != Engine::Running).then_some(match self.engine {
            _ if !self.on => "Sesli komut kapalı.",
            Engine::Missing => "Ses modeli yok; Ayarlar'dan indir.",
            Engine::Starting => "Ses motoru açılıyor…",
            _ => NO_ENGINE,
        })
    }
}

/// Whether a question of hers is open.
pub(crate) fn asks() -> bool {
    with(|s| s.dialog.as_ref().is_some_and(|d| !d.chat))
}

/// Whether the microphone hears a command now.
pub(crate) fn hears() -> bool {
    with(|s| s.heard == Some(State::Listening) && !s.ignoring)
}

/// Why nothing can be heard now, `None` when the microphone works.
pub(crate) fn deaf() -> Option<&'static str> {
    with(|s| s.deaf())
}

/// The bar's microphone: hears the answer to an open question, else does what [`mic`] does.
/// With a question open the caller sees to [`deaf`] first, as no microphone would end it.
pub(crate) fn mic_or_answer() {
    if !asks() || hears() {
        return mic();
    }
    crate::speech::stop();
    with(|s| {
        s.typed = false;
        if let Some(dialog) = &mut s.dialog {
            dialog.listening = false;
            dialog.opened = false;
        }
    });
    wait_for_question(0, Some(0));
}

/// The user cut her off: neither the rest of what she says nor what she was still finding out is
/// said into what comes next. A command or task that runs on tells its failure or end after that.
fn cut_off() {
    song::cancel();
    talk::cancel();
    crate::marks::cancel();
    crate::speech::stop();
    with(|s| {
        if s.cut.len() == MAX_CUT {
            s.cut.remove(0);
        }
        s.cut.push(s.ticket);
    });
    outdate();
}

/// A wake word that is an `echo` of Nyx's own voice has its command dropped. The hotkey and the
/// mascot's button do not wake this way, so they still cut her off and listen.
fn wake(echo: bool) {
    if !echo {
        crate::agents::yield_sheet();
        // Called while she asks: what follows is a new sentence, which the listen for the answer
        // would cut.
        if FOLLOW.with(Timer::running) {
            end_dialog();
        }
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
    if crate::english::unread(text) && !crate::english::pastes_again(text) {
        return puzzled(text, by);
    }
    if why::heard(text) {
        return;
    }
    // "Daha yavaş konuş" tells the welcome how she should be.
    let answers = welcome::waits() && !small::repeats_question(text);
    if answers || !small::heard(text) {
        take(text, by, false);
    }
}

/// `text` for the rules, which know only Turkish: an English sentence as the Turkish one that says
/// the same. What she waits for tells whether "yes" or "at five" is an answer.
fn in_turkish(text: &str) -> String {
    use crate::english::Open;
    let open = with(|s| {
        if s.translating.is_some() || s.choice.is_some() {
            Open::Letters
        } else if s.agenda.as_ref().is_some_and(agenda::Question::free) {
            Open::Words
        } else if s.dialog.is_some() || s.more.waits() {
            Open::Question
        } else {
            Open::Nothing
        }
    });
    // What the user taught goes by its own words, in any language.
    if crate::english::on() && open == Open::Nothing {
        if routines::has(text) {
            return text.to_owned();
        }
        if let Some(fixed) = routines::learned(text) {
            return crate::english::heard(&fixed, open);
        }
    }
    let heard = crate::english::heard(text, open);
    // After a step "enough" ends the listen, as "yeter" does.
    if crate::english::on() && heard == "sus" && with(|s| s.more.waits()) {
        return "yeter".to_owned();
    }
    heard
}

/// [`take`] for an English sentence that is none the rules know. No rule sees it, as many of its
/// words are something else in Turkish, and nothing runs for it unasked: it is a near miss to ask
/// about, talk for the model on this PC, or nothing.
fn puzzled(text: &str, by: Trigger) {
    end_dialog();
    talk::cancel();
    let text = text.trim();
    called(text, by, false);
    why::begin();
    crate::plan::cancel();
    routines::stop();
    song::cancel();
    crate::lychnos::cancel();
    island::said(text);
    journal::said(text);
    with(|s| {
        s.resuming = None;
        s.refused = Default::default();
        s.last = None;
        s.window = None;
        s.turns = (0, 0);
    });
    let found = guesses(text);
    if found.first().is_some_and(|(_, strong)| *strong) {
        ask_guess(text, found.into_iter().map(|(offer, _)| offer).collect());
        return untried();
    }
    puzzle(text, by == Trigger::Wake)
}

/// The rest of [`puzzled`]. After the wake word (`woke`) it may have been said to somebody else.
fn puzzle(text: &str, woke: bool) {
    if talks() {
        if nyx_talk::english::quiet(text) {
            act(Action::Stop, String::new());
            return why::note(why::Why::Done);
        }
        if let Some(line) = talk::react(text) {
            outdate();
            answered(text, "", &line, Tier::Qwen);
            return listen_on(text, &line);
        }
    }
    let meant = !woke || nyx_english::meant(text);
    let why = if meant {
        unmatched(text)
    } else {
        String::new()
    };
    if !meant || !talks() {
        return missed(text, &why);
    }
    let ticket = with(|s| {
        s.ticket += 1;
        s.guess = Some((s.ticket, why.clone(), text.to_owned()));
        s.way = Way::Talk;
        s.puzzled = Some(s.ticket);
        s.ticket
    });
    if !goes_first(text) {
        return talk_about(text, ticket);
    }
    // The small model only makes commands, so it is not asked when the cloud cannot be.
    if let Some(reason) = no_cloud() {
        return at_home(ticket, text, &why, false, reason);
    }
    with(|s| s.first = Some((ticket, false)));
    show(NyxState::Thinking, "Düşünüyorum…", false);
    if !talk::first(text, ticket) {
        at_home(ticket, text, &why, false, NO_ANSWER);
    }
}

/// [`respond`], also for what was heard after her answer in a talk (`chat`), with no wake word.
fn take(text: &str, by: Trigger, chat: bool) {
    // A new sentence ends any question still open, and the answer to the one before.
    end_dialog();
    talk::cancel();
    with(|s| s.resuming = None);
    let text = text.trim();
    called(text, by, chat);
    // Only punctuation or noise marks is nothing to repeat back.
    if !text.chars().any(char::is_alphanumeric) {
        why::begin();
        return match by {
            Trigger::Wake => show(NyxState::Idle, "", false),
            _ => show(NyxState::Error, "Seni duyamadım.", true),
        };
    }
    // The user's own words, before any routine, rule or model sees them.
    if crate::dictation::wanted(text) {
        why::begin();
        if let Err(why) = crate::bar::dictation() {
            show(NyxState::Error, why, true);
        }
        return;
    }
    if crate::dictation::wants_again(text) || crate::english::pastes_again(text) {
        why::begin();
        return held::again();
    }
    // Before anything of it is logged or kept: an answer to the welcome is not yet agreed to. It
    // asks for nothing either.
    if why::aside(|| welcome::take(text)) {
        uncalled();
        return;
    }
    why::begin();
    // A real sentence ends a task of several steps and a routine; noise does not.
    crate::plan::cancel();
    routines::stop();
    song::cancel();
    crate::lychnos::cancel();
    island::said(text);
    journal::said(text);
    with(|s| s.refused = Default::default());
    let last = with(|s| s.last.take());
    // After the wake word alone, but any sentence ends what "çal" would mean.
    let song = song::wanted(text);
    if more::again(text, chat) {
        return;
    }
    if chat {
        let learned = routines::learned(text);
        let text = learned.as_deref().unwrap_or(text);
        if routines::run(text) || taken_back(text, chat) {
            return;
        }
        // Before a translation, which would take "seçileni" for the text itself.
        if selected::asked(text) {
            return show(NyxState::Error, NEEDS_NAME, true);
        }
        if let Some(wish) = nyx_talk::translation(text) {
            return translate(text, wish, last);
        }
        if in_window(text) {
            return;
        }
        return unruled(text, String::new(), rules(text).0, false, chat);
    }
    with(|s| {
        s.window = None;
        s.turns = (0, 0);
    });
    // "Bundan sonra «sinema» deyince ışığı kıs": before all that would dim the light now.
    if teach::heard(text) {
        return;
    }
    // A screen task's stop, its approval's cancel or a new "ekranda …" goal.
    if crate::screen::heard(text, by == Trigger::Wake) {
        return;
    }
    // "hatırla …", "unut …": the memory's own commands, answered without a model.
    if let Some(command) = memory::parse(text) {
        if matches!(command, memory::Command::Forget(_)) {
            talk::forget();
        }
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
    let learned = routines::learned(text);
    let text = learned.as_deref().unwrap_or(text);
    if routines::run(text) || taken_back(text, chat) {
        return;
    }
    // Before the rules, which know "çal" as going on with what is paused.
    if let Some((action, reply)) = song {
        memory::episode(Role::User, text);
        // Without the action, which holds the title and artist from the internet.
        commands_log::record(text, Tier::Rule, &[]);
        return act(action, reply);
    }
    if song::asked(text) {
        return song::name(text);
    }
    // Words the user once had taken for the question may come from a TV into an open one.
    if let Some(ask) = resume::ask(text) {
        let called = by != Trigger::Listen || with(|s| s.typed);
        if !called && ask.sure() {
            return show(NyxState::Error, NEEDS_NAME, true);
        }
        return stand(ask, text, document::Back::Heard(by), called);
    }
    if errand(text) {
        return;
    }
    if let Some(ask) = selected::ask(text) {
        return look(ask, text);
    }
    // "… ingilizceye çevir" stays on this PC; before the rules, as what is translated may read as one.
    if let Some(wish) = nyx_talk::translation(text) {
        return translate(text, wish, last);
    }
    // "notlar dosyasını özetle" stays here as well.
    if let Some(ask) = document::ask(text, by) {
        return read(ask, text);
    }
    // "Discord kapanınca ışığı kıs", "neyi bekliyorsun": no routine, model or cloud waits so.
    match crate::wait::parse(text) {
        Some(order) => upon(order, text, by),
        None => others(text, by),
    }
}

/// Does what `text` asks of the [`journal`]: "geri al", or "hayır, mavi yap" right after a command.
/// In a talk without the wake word (`chat`) it does no more than a command there may.
fn taken_back(text: &str, chat: bool) -> bool {
    match journal::heard(text, chat) {
        None => return false,
        // Her question may have been what it answers.
        Some(journal::Wish::Leave) if chat => return false,
        Some(journal::Wish::Leave) => {
            outdate();
            // It is about her answer, and asks for nothing.
            with(|s| s.called = None);
            missed(text, "");
        }
        Some(journal::Wish::Instead(action, _) | journal::Wish::Besides(action, _))
            if !permitted(text, &action) =>
        {
            show(NyxState::Error, NEEDS_NAME, true);
        }
        Some(journal::Wish::Instead(action, reply)) => {
            keep(Role::User, text);
            ran(text, &action);
            journal::correct(&action);
            act(action, reply);
        }
        Some(journal::Wish::Besides(action, reply)) => {
            keep(Role::User, text);
            ran(text, &action);
            act(action, reply);
        }
        Some(journal::Wish::Undo) => {
            keep(Role::User, text);
            commands_log::record(text, Tier::Rule, &[]);
            outdate();
            shown(journal::undo(with(|s| s.ticket)));
        }
    }
    true
}

/// Whether `text` asks for something only the user's own words start, never a routine, a timer or
/// a model.
pub(crate) fn errands(text: &str) -> bool {
    crate::twins::asked(text)
        || crate::saves::asked(text)
        || crate::wait::asked(text)
        || teach::asked(text)
        || crate::loud::asked(text)
        || selected::asked(text)
        || crate::exam::asked(text)
        || resume::asked(text)
        || ledger::asked(text)
        || crate::marks::asked(text)
        || crate::breaks::asked(text)
        || crate::focus::asked(text)
        || crate::lychnos::wanted(text).is_some()
        || crate::meeting::wish(text).is_some()
        || why::asked(text)
}

/// Does what [`errands`] knows, but for a selected text, which [`look`] takes. Neither the sentence
/// nor what comes of it is logged, remembered or handed to a model.
fn errand(text: &str) -> bool {
    // One that waits for something is run elsewhere, and may still come to nothing.
    if errands(text) && crate::wait::parse(text).is_none() {
        uncalled();
    }
    if let Some(wish) = crate::lychnos::wanted(text) {
        outdate();
        crate::lychnos::run(wish);
        return true;
    }
    if let Some(answer) = crate::exam::heard(text) {
        outdate();
        // Silent: her own voice must not say the commands the exam asks the user to try.
        match answer {
            Ok(line) => small::show_silent(NyxState::Happy, &line),
            Err(why) => small::show_silent(NyxState::Error, &why),
        }
        return true;
    }
    if let Some(wish) = crate::marks::wish(text) {
        outdate();
        let ticket = with(|s| s.ticket);
        show(NyxState::Thinking, "Pencereye bakıyorum…", false);
        crate::marks::run(wish, move |result| {
            // A newer sentence is on the island by now.
            if with(|s| s.ticket) == ticket {
                ended(ticket, result);
            }
        });
        return true;
    }
    let Some(answer) = crate::twins::heard(text)
        .or_else(|| crate::saves::heard(text))
        .or_else(|| crate::breaks::heard(text))
        .or_else(|| crate::focus::heard(text))
        .or_else(|| ledger::heard(text))
        .or_else(|| crate::meeting::heard(text))
    else {
        return false;
    };
    outdate();
    match answer {
        Ok(line) => show(NyxState::Happy, &line, true),
        Err(why) => show(NyxState::Error, &why, true),
    }
    true
}

/// Has a thread tell where the project of `ask` stands, which `text` asked for. A name no project
/// has leaves the sentence to where it came from, `back`; unless her name `called` her, one that has
/// it needs that.
fn stand(ask: resume::Ask, text: &str, back: document::Back, called: bool) {
    outdate();
    let stop = Arc::new(AtomicBool::new(false));
    let ticket = with(|s| {
        s.resuming = Some(Resuming {
            ticket: s.ticket,
            text: text.to_owned(),
            back,
            stop: stop.clone(),
        });
        s.ticket
    });
    let sure = ask.sure();
    let outcome = command::later(ticket, move || resume::run(&ask, ticket, called, &stop));
    if matches!(outcome, Outcome::Failed(_))
        && !sure
        && let Some(asked) = with(|s| s.resuming.take())
    {
        // Too busy to look for a project, so it is taken for what it most likely is.
        return pass_on(&asked);
    }
    shown(outcome);
}

/// Shows what [`stand`] found out for `ticket`, or passes its sentence on; `false` when there is
/// nothing but the text, which goes as any command's.
fn stood(ticket: u64, line: &str) -> bool {
    let standing = with(|s| s.resuming.take_if(|asked| asked.ticket == ticket));
    let Some(note) = resume::note(ticket) else {
        // The project it names is not for the ledger.
        if standing.is_some() {
            uncalled();
        }
        return false;
    };
    // The user may have moved on just as it was found.
    let Some(standing) = standing.filter(|_| with(|s| s.ticket) == ticket) else {
        return true;
    };
    match note {
        resume::Note::Dropped => {}
        // Only the short of it is said; nothing of it is kept or handed to a model.
        resume::Note::Aloud(aloud) => small::show_more(NyxState::Happy, line, &aloud),
        resume::Note::Pass => pass_on(&standing),
    }
    true
}

/// Takes the sentence of `asked` for one that is about no project.
fn pass_on(asked: &Resuming) {
    match asked.back {
        document::Back::Heard(by) => others(&asked.text, by),
        _ => back_to_talk(&asked.text),
    }
}

/// [`take`] for a sentence that asks for no translation and no file's text.
fn others(text: &str, by: Trigger) {
    // "uyarıları kapat" and the daily briefing, answered without a model.
    if let Some(outcome) = watched(text) {
        return shown(outcome);
    }
    // "yarın 10'da toplantıyı hatırlat", "listeme süt ekle"; a rule goes before what may be one.
    let wish = agenda::parse(text).filter(|wish| wish.sure() || !does(text));
    // "Takvimimde yarın ne var?" asks the user's own tool of that name; no reminder is said in it.
    let tool = || cloud_on() && crate::mcp::named(text);
    let wish = wish.filter(|wish| !(matches!(wish, agenda::Wish::List(_)) && tool()));
    match wish {
        Some(wish) => plan_ahead(wish, text, by),
        None => known(text, by),
    }
}

/// Has the local model translate what `text` asks for, or says why not. The cloud gets none of it,
/// and the translation is neither logged nor remembered.
fn translate(text: &str, wish: nyx_talk::Translation, last: Option<(String, Instant)>) {
    outdate();
    keep(Role::User, text);
    let Some(to) = wish.to else {
        return missed(text, NO_LANGUAGE);
    };
    let (on, brain) = with(|s| (s.talk, s.brain));
    if !brain {
        return missed(text, NO_MODEL);
    }
    if !on {
        return missed(text, talk::CANNOT);
    }
    let before = last.filter(|(_, at)| at.elapsed() < LAST_FRESH);
    match wish.text.or_else(|| before.map(|(said, _)| said)) {
        Some(source) => render(text, source, to),
        None => {
            log_talk(text, Tier::Qwen);
            ask_here(WHAT_TO_TRANSLATE, |s| s.translating = Some(to));
        }
    }
}

/// Puts `source` into `to` for the sentence `text`.
fn render(text: &str, source: String, to: nyx_talk::Language) {
    if source.chars().count() > nyx_talk::MAX_SOURCE {
        return missed(text, TOO_LONG);
    }
    let ticket = with(|s| {
        s.ticket += 1;
        s.guess = Some((s.ticket, String::new(), text.to_owned()));
        s.last = Some((source.clone(), Instant::now()));
        s.ticket
    });
    show(NyxState::Thinking, "Çeviriyorum…", false);
    let gpu = !island::covered_now() && !game_playing();
    if !talk::translate(&source, to, gpu, ticket) {
        talked(ticket, Said::Untranslated(talk::CANNOT, None));
    }
}

/// Has the file `ask` names told, for the sentence `text`, on the talk's thread. Neither the
/// sentence nor what the file says is logged, remembered or handed to the cloud.
fn read(ask: document::Ask, text: &str) {
    let ticket = with(|s| {
        s.ticket += 1;
        s.guess = Some((s.ticket, String::new(), text.to_owned()));
        s.ticket
    });
    show(NyxState::Thinking, "Dosyaya bakıyorum…", false);
    let cannot = match with(|s| (s.talk, s.brain)) {
        (_, false) => Some(document::NO_MODEL),
        (false, _) => Some(document::TALK_OFF),
        _ => None,
    };
    let gpu = !island::covered_now() && !game_playing();
    if !talk::read(ask, cannot, gpu, ticket) {
        talked(ticket, Said::Unread(talk::CANNOT.to_owned(), None));
    }
}

/// Has the text `ask` is about told, for the sentence `text`, as [`read`] does with a file's.
fn look(ask: selected::Ask, text: &str) {
    if ask.unknown() {
        outdate();
        return show(NyxState::Error, NO_LANGUAGE, true);
    }
    let (ticket, cannot) = with(|s| {
        s.ticket += 1;
        s.guess = Some((s.ticket, String::new(), text.to_owned()));
        let cannot = match (s.talk, s.brain) {
            (_, false) => Some(selected::NO_MODEL),
            (false, _) => Some(selected::TALK_OFF),
            _ => None,
        };
        (s.ticket, cannot)
    });
    show(NyxState::Thinking, ask.line(), false);
    let gpu = !island::covered_now() && !game_playing();
    if !talk::selected(ask, cannot, gpu, ticket) {
        talked(ticket, Said::Unread(talk::CANNOT.to_owned(), None));
    }
}

/// Has the reminders or the to-do list take `wish`, which `text` said. Neither the sentence nor
/// what comes of it is logged, remembered or handed to a model.
fn plan_ahead(wish: agenda::Wish, text: &str, by: Trigger) {
    outdate();
    let ticket = with(|s| s.ticket);
    let called = with(|s| s.called.take());
    let text = text.to_owned();
    agenda::run(wish, move |reply| {
        // A newer sentence is on the island by now.
        if with(|s| s.ticket) != ticket {
            return;
        }
        match reply {
            agenda::Reply::Said(result) => {
                end_dialog();
                ended(ticket, result);
            }
            agenda::Reply::Ask(question) => ask_agenda(question),
            agenda::Reply::Pass => {
                with(|s| s.called = called);
                known(&text, by);
            }
        }
    });
}

/// Starts, lists or ends what waits for something to happen, which `text` asked for; a name no
/// program has leaves the sentence to [`others`].
fn upon(order: crate::wait::Order, text: &str, by: Trigger) {
    outdate();
    let ticket = with(|s| s.ticket);
    let text = text.to_owned();
    let listing = order == crate::wait::Order::List;
    crate::wait::arrange(order, move |result| {
        // A newer sentence is on the island by now; whether this one waits is told after it.
        if with(|s| s.ticket) != ticket {
            return match result {
                Some(Ok(line)) => timed_result(NyxState::Happy, line),
                Some(Err(why)) => timed_failure(why),
                None => {}
            };
        }
        match result {
            Some(result) => {
                commands_log::record(&text, Tier::Rule, &[]);
                if result.is_ok() && !listing {
                    journal::other();
                }
                ended(ticket, result);
            }
            None => others(&text, by),
        }
    });
}

/// Whether a rule does something with `text`. The one for "iptal et" takes any "… iptal et", so it
/// comes after what may be a reminder's, and so does an installed program, which no rule names.
fn does(text: &str) -> bool {
    !matches!(
        rules(text).1,
        None | Some(Ok((Action::Stop | Action::App(_), _)))
    )
}

/// [`take`] for a sentence that is about no reminder.
fn known(text: &str, by: Trigger) {
    // "yarın yağmur yağacak mı": looked up, never guessed by a model.
    if let Some(ask) = nyx_weather::ask(text) {
        memory::episode(Role::User, text);
        let action = Action::Weather(ask);
        ran(text, &action);
        return act(action, String::new());
    }
    let (delayed, ruled) = rules(text);
    let ruled = calculated(text, ruled);
    let refused = ruled.is_some();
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
        // No model can wait either.
        Some(Err(why @ (when::LATER | when::UPON))) => {
            memory::episode(Role::User, text);
            outdate();
            return missed(text, why);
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
    unruled(text, why, delayed, refused, false);
}

/// Finds who takes `text`, which no rule runs; see [`respond`] for `why`.
fn unruled(text: &str, why: String, delayed: bool, refused: bool, chat: bool) {
    let way = if refused {
        Way::Models
    } else {
        way(text, &why, chat)
    };
    // The models cannot keep a delay, so a timed order the rules missed ends here.
    if delayed && (way == Way::Models || talk::order(text)) {
        let why = if why.is_empty() { "" } else { TIMED_MISS };
        return missed(text, why);
    }
    let aliases = sites();
    // Without the wake word they were asked about already.
    let named = !delayed && !chat;
    if let Some(url) = site::heard(text, &aliases).filter(|_| named) {
        if why.is_empty() {
            memory::episode(Role::User, text);
        }
        let action = Action::Site(url);
        commands_log::record(text, Tier::Site, std::slice::from_ref(&action));
        return act(action, SITE_REPLY.to_owned());
    }
    if let Some(wish) = paths::heard(text).filter(|_| named) {
        if why.is_empty() {
            memory::episode(Role::User, text);
        }
        let action = Action::Path(wish);
        commands_log::record(text, Tier::Rule, std::slice::from_ref(&action));
        return act(action, String::new());
    }
    if let Some((action, reply, meant)) = perhaps(text).filter(|_| named) {
        if why.is_empty() {
            keep(Role::User, text);
        }
        ask_whether(text, &meant, action, reply);
        return untried();
    }
    if named && !refused {
        let found = guesses(text);
        if found.first().is_some_and(|(_, strong)| *strong) {
            if why.is_empty() {
                keep(Role::User, text);
            }
            ask_guess(text, found.into_iter().map(|(offer, _)| offer).collect());
            return untried();
        }
    }
    try_models(text, why, way, delayed, refused, named);
}

/// The rest of [`unruled`], for a sentence no name, file or guess was found in: the models' turn.
fn try_models(text: &str, why: String, way: Way, delayed: bool, refused: bool, named: bool) {
    // Only the cloud's planner reaches the user's own tools.
    let tool = !refused && named && cloud_on() && crate::mcp::named(text);
    let talks = way == Way::Talk && !tool;
    if talks {
        if nyx_talk::closes(text) == Some(nyx_talk::Ending::Quiet) {
            act(Action::Stop, String::new());
            // A goodbye is no order to stop.
            return why::note(why::Why::Done);
        }
        if let Some(line) = talk::react(text) {
            outdate();
            answered(text, &why, &line, Tier::Qwen);
            return listen_on(text, &line);
        }
    }
    // The rules missed: the local model gets a try, then the cloud if the user turned it on,
    // and `why` is the answer if they miss too. Joined commands and questions go to the cloud
    // at once, as the local model only maps one command.
    let ticket = with(|s| {
        s.ticket += 1;
        s.guess = Some((s.ticket, why.clone(), text.to_owned()));
        s.way = if tool { Way::Models } else { way };
        s.ticket
    });
    let small = with(|s| s.llm) && !delayed && !tool && (!talks || guess::possible(text));
    // A timed sentence never goes there.
    if !tool && !delayed && goes_first(text) {
        if let Some(reason) = no_cloud() {
            return at_home(ticket, text, &why, small, reason);
        }
        with(|s| s.first = Some((ticket, small)));
        show(NyxState::Thinking, "Düşünüyorum…", false);
        let asked = if talks {
            talk::first(text, ticket)
        } else {
            ask_cloud(text, sites(), ticket, true)
        };
        if !asked {
            at_home(ticket, text, &why, small, NO_ANSWER);
        }
        return;
    }
    let gpu = !island::covered_now() && !game_playing();
    let stays = with(|s| s.direct) && talk::stays(text);
    let local = small && !(cloud_on() && cloud::complex(text) && !cloud::held_back(text) && !stays);
    if talks && !local {
        return talk_about(text, ticket);
    }
    let asked = if local {
        guess::ask(text, sites(), gpu, ticket)
    } else if may_leave(text, &why) {
        return;
    } else {
        ask_cloud(text, sites(), ticket, true)
    };
    if asked {
        show(NyxState::Thinking, "Düşünüyorum…", false);
    } else {
        missed(text, unsent(text, &why));
    }
}

/// Whether the cloud gets `text` before any model of this computer: the user chose so, and nothing
/// in it has to stay here. What was maybe said to somebody else in the room never goes.
fn goes_first(text: &str) -> bool {
    with(|s| s.direct && s.window != Some(false))
        && !talk::stays(text)
        && !nyx_talk::secret(text)
        && !cloud::held_back(text)
}

/// Why the cloud cannot be asked now, if it cannot.
pub(crate) fn no_cloud() -> Option<&'static str> {
    #[cfg(not(test))]
    let offline = crate::system::online() == Some(false);
    #[cfg(test)]
    let offline = tests::GONE.get();
    if with(|s| s.cloud) == cloud::Provider::Off {
        Some(NO_CLOUD)
    } else if !cloud_on() {
        Some(NO_ACCOUNT)
    } else {
        offline.then_some(OFFLINE)
    }
}

/// The cloud was to take the sentence of `ticket` first and cannot, for this `reason`: that is shown,
/// and said the first time, and a model of this computer takes it, the `small` one if it may be a
/// command.
fn at_home(ticket: u64, text: &str, why: &str, small: bool, reason: &str) {
    let (talks, told) = with(|s| {
        s.first = None;
        s.homed = Some(ticket);
        s.looking = None;
        s.guess = Some((ticket, why.to_owned(), text.to_owned()));
        (s.way == Way::Talk, s.cloudless)
    });
    // Talk that woke her by mistake gets no word, see [`missed`].
    let meant = talks || !why.is_empty() || cloud::asks(text);
    let gpu = !island::covered_now() && !game_playing();
    if small && guess::ask(text, sites(), gpu, ticket) {
        show(NyxState::Thinking, "Düşünüyorum…", false);
    } else if talks {
        talk_about(text, ticket);
    } else {
        with(|s| s.guess = None);
        let line = format!("{reason}; bu bilgisayarda da yanıtlayacak model yok.");
        return missed(text, if meant { &line } else { why });
    }
    // It may have failed at once, which shows already.
    let waits = |s: &mut Speech| s.guess.as_ref().is_some_and(|(asked, ..)| *asked == ticket);
    if meant && with(waits) {
        let line = format!("{reason}, bu bilgisayardaki modele soruyorum.");
        put(NyxState::Thinking, &line, false);
        // What the talk leaves to the cloud gets a line of its own in a moment, see [`look_up`].
        if !told && !(talks && nyx_talk::worldly(text)) {
            with(|s| s.cloudless = true);
            crate::speech::add(&line);
        }
    }
}

/// Words are about to be said or typed: the model that will answer them loads meanwhile, unless the
/// GPU is needed elsewhere or the cloud is asked first.
pub(crate) fn warm() {
    let wanted = || {
        let free = !island::covered_now() && !game_playing() && !crate::screen::running();
        free && !(with(|s| s.direct) && no_cloud().is_none())
    };
    if !wanted() {
        return;
    }
    WARM.with(|timer| {
        timer.start(TimerMode::SingleShot, WARM_AFTER, move || {
            if !wanted() {
                return;
            }
            if talks() {
                talk::warm();
            } else if with(|s| s.llm) {
                guess::warm();
            }
        });
    });
}

/// The models of this computer leave the GPU to a game, a full screen or a task on the screen.
pub(crate) fn rest_models() {
    WARM.with(Timer::stop);
    talk::rest();
    guess::rest();
}

/// Who takes `text`, which no rule knows; see [`respond`] for an empty `why`. While the talk is off
/// or its model is not there, all is as without it.
fn way(text: &str, why: &str, chat: bool) -> Way {
    // Without the wake word nothing of it is a task for the cloud.
    if chat {
        return Way::Talk;
    }
    if !talks() {
        return Way::Models;
    }
    let (cloud, asked) = (cloud_on(), talk::ordered(text));
    let command = asked && (cloud || talk::bare(text));
    // The cloud's planner can look at the computer.
    if command || (cloud && nyx_talk::about_pc(text) && !talk::stays(text)) {
        return Way::Models;
    }
    if nyx_talk::meant(text) || talk::tells(text) || asked || !why.is_empty() {
        Way::Talk
    } else {
        Way::Models
    }
}

/// Hands the sentence of `ticket` to the model that talks, with the memory's notes once they are
/// read. Whatever comes of it comes back through [`talked`].
fn talk_about(text: &str, ticket: u64) {
    show(NyxState::Thinking, "Düşünüyorum…", false);
    with(|s| s.saying.clear());
    let said = text.to_owned();
    memory::with_profile(text, move |profile, notes| {
        // A newer sentence or a cancel meanwhile leaves this one unanswered.
        if with(|s| s.ticket != ticket) {
            return;
        }
        // Read before a "Hepsini sil", they are not shown after it.
        let (profile, notes) = if wiped() {
            Default::default()
        } else {
            (profile, notes)
        };
        let gpu = !island::covered_now() && !game_playing();
        if !talk::ask(&said, profile, notes, gpu, ticket) {
            talked(ticket, Said::Failed("başlatılamadı".into()));
        }
    });
}

/// What the model that talks made of the sentence of `ticket`: her answer sentence by sentence and
/// then as a whole, a command, a question for the cloud, or why there is none of it.
pub(crate) fn talked(ticket: u64, said: Said) {
    if welcome::talked(ticket, &said) {
        return;
    }
    if ticket == talk::CHAT_TICKET {
        return crate::chat::waking();
    }
    if matches!(said, Said::Loading | Said::Sentence(_)) {
        let waits = |s: &mut Speech| s.guess.as_ref().is_some_and(|(asked, ..)| *asked == ticket);
        if !with(|s| s.ticket == ticket && waits(s)) {
            return;
        }
        let Said::Sentence(line) = said else {
            put(NyxState::Thinking, WAKING, false);
            return crate::speech::add(WAKING);
        };
        let so_far = with(|s| {
            if !s.saying.is_empty() {
                s.saying.push(' ');
            }
            s.saying += &line;
            s.saying.clone()
        });
        put(NyxState::Happy, &so_far, false);
        return crate::speech::add(&line);
    }
    let Some((why, text)) = latest(ticket) else {
        return;
    };
    let so_far = with(|s| std::mem::take(&mut s.saying));
    if !matches!(
        said,
        Said::NotReady(_) | Said::Failed(_) | Said::Cancelled | Said::Cloud(_) | Said::First(_)
    ) {
        with(|s| s.unready = false);
    }
    // A question of hers stayed open while the file was looked for; there is one, so it is over.
    if matches!(said, Said::Read(_) | Said::Unread(..) | Said::Which(_)) {
        end_dialog();
    }
    match said {
        // The welcome's own, taken above; one that comes late says nothing.
        Said::Loading | Said::Sentence(_) | Said::Extracted(_) => {}
        Said::Done(answer) => {
            keep_meant(&text, &why);
            log_talk(&text, Tier::Qwen);
            keep(Role::Nyx, &answer);
            if cloud::asks(&text) || talk::tells(&text) {
                with(|s| s.last = Some((answer.clone(), Instant::now())));
            }
            // Its sentences are being spoken already.
            put(NyxState::Happy, &answer, true);
            listen_on(&text, &answer);
        }
        Said::Command { command, remark } => {
            let meant = guess::checked(&command, "", &sites());
            // What allows a command is only looked for in Turkish.
            let fits = |action: &Action| {
                !crate::english::unread(&text)
                    && guess::fits(&text, action)
                    && !turned_down(&text, action)
            };
            let Some(action) = meant.clone().filter(fits) else {
                if let Some(action) = meant {
                    why::note(barred(&text, &action));
                }
                let why = if why.is_empty() {
                    unmatched(&text)
                } else {
                    why
                };
                return missed(&text, &why);
            };
            if !permitted(&text, &action) {
                return show(NyxState::Error, NEEDS_NAME, true);
            }
            keep_meant(&text, &why);
            commands_log::record(&text, Tier::Qwen, std::slice::from_ref(&action));
            with(|s| {
                s.told = Some(Told {
                    // The one [`act`] takes next.
                    ticket: s.ticket + 1,
                    text,
                    remark,
                });
            });
            act(action, "Tamam.".to_owned());
        }
        Said::Cloud(turns) => {
            if look_up(ticket, &text, &why, turns) {
                crate::speech::say(LOOKING);
            }
        }
        // Each sentence goes this way, so that is not said every time.
        Said::First(turns) => {
            look_up(ticket, &text, &why, turns);
        }
        // Shown and spoken, never kept: the sentence may have been private.
        Said::Translated(line) => {
            log_talk(&text, Tier::Qwen);
            crate::english::as_is(&line);
            show(NyxState::Happy, &line, true);
            listen_on(&text, &line);
        }
        Said::Untranslated(line, error) => {
            if let Some(error) = error {
                noted(format!("Çeviri: {error}"));
            }
            missed(&text, line);
        }
        // No listen follows, as a question in the file would be taken for hers.
        Said::Read(line) => {
            small::secret(&line);
            show(NyxState::Happy, &line, true);
        }
        Said::Unread(line, error) => {
            if let Some(error) = error {
                noted(format!("Dosya: {error}"));
            }
            show(NyxState::Error, &line, true);
        }
        Said::Which(choice) => ask_choice(choice),
        Said::NoFile(document::Back::Heard(by)) => others(&text, by),
        Said::NoFile(document::Back::Window) => back_to_talk(&text),
        Said::NoFile(document::Back::Answer) => answer_cloud(&text),
        Said::NeedsName => show(NyxState::Error, NEEDS_NAME, true),
        Said::Cancelled => {
            why::or(why::Why::Stopped);
            // What cancelled it may be on show already.
            let hers = match mood() {
                Some(NyxState::Thinking) => true,
                Some(NyxState::Happy) => !so_far.is_empty(),
                _ => false,
            };
            if hers && !with(|s| matches!(s.heard, Some(State::Listening | State::Processing))) {
                show(NyxState::Idle, "", false);
            }
        }
        Said::NotReady(line) => cannot_talk(ticket, &text, &why, line),
        Said::Failed(error) => {
            noted(format!("Sohbet: {error}"));
            if so_far.is_empty() {
                return cannot_talk(ticket, &text, &why, talk::CANNOT);
            }
            // What she said until then stands.
            keep_meant(&text, &why);
            log_talk(&text, Tier::Qwen);
            keep(Role::Nyx, &so_far);
            put(NyxState::Happy, &so_far, true);
            // The first of it was noted as done.
            why::note(why::Why::Helper);
        }
    }
}

/// Why a model's `action` for `text` was not taken.
fn barred(text: &str, action: &Action) -> why::Why {
    if turned_down(text, action) {
        why::Why::Declined
    } else {
        why::Why::Refused
    }
}

/// The model that talks cannot: a question or a command goes the way it went without it, and `line`
/// says so once.
fn cannot_talk(ticket: u64, text: &str, why: &str, line: &str) {
    let window = with(|s| s.window);
    if window != Some(false) {
        with(|s| s.guess = Some((ticket, why.to_owned(), text.to_owned())));
        if ask_cloud(text, sites(), ticket, window.is_none()) {
            return;
        }
        with(|s| s.guess = None);
    }
    why::or(why::told(line));
    let told = with(|s| std::mem::replace(&mut s.unready, true));
    let line = if told { why } else { line };
    missed(text, unsent(text, line));
}

/// Whether the sentence of `ticket` was English that no rule knew.
fn puzzles(ticket: u64) -> bool {
    with(|s| s.puzzled == Some(ticket))
}

/// A question of a talk only the cloud can answer: asks the one the user chose, with the `turns` it
/// may see, or says that nobody can; whether it was asked.
fn look_up(ticket: u64, text: &str, why: &str, turns: cloud::Turns) -> bool {
    // Whoever asked it in the room: neither kept nor logged.
    if with(|s| s.window == Some(false)) {
        show(NyxState::Error, NEEDS_NAME, true);
        return false;
    }
    // The Turkish checks say nothing of English, should the language have been changed since.
    let line = if talk::stays(text) || puzzles(ticket) && !nyx_english::public(text) {
        nyx_talk::UNKNOWN
    } else if cloud::held_back(text) {
        kept_here(text)
    } else if with(|s| s.cloud) == cloud::Provider::Off {
        CLOUD_OFF
    } else if !cloud_on() {
        CLOUD_OUT
    } else if with(|s| s.homed == Some(ticket)) {
        // Asked before the model of this computer, which never guesses at a fact.
        if no_cloud() == Some(OFFLINE) {
            CLOUD_OFFLINE
        } else {
            CLOUD_FAILED
        }
    } else {
        keep_meant(text, why);
        with(|s| {
            s.guess = Some((ticket, CLOUD_FAILED.to_owned(), text.to_owned()));
            s.looking = Some(ticket);
        });
        show(NyxState::Thinking, LOOKING, false);
        let asked = cloud::ask_in_talk(with(|s| s.cloud), text, sites(), ticket, turns);
        if !asked {
            helped(ticket, Err("başlatılamadı".into()));
        }
        return asked;
    };
    keep_meant(text, why);
    missed(text, line);
    listen_on(text, line);
    false
}

/// Shows and speaks `line`, the answer to `text`, which did not come from the model that talks; that
/// one gets it too, to refer to.
fn answered(text: &str, why: &str, line: &str, tier: Tier) {
    keep_meant(text, why);
    log_talk(text, tier);
    keep(Role::Nyx, line);
    show(NyxState::Happy, line, true);
    if !wiped() {
        talk::remember(text, line);
    }
}

/// After her `answer` to `text` in a talk the user may go on without the wake word, unless `text`
/// closed it.
fn listen_on(text: &str, answer: &str) {
    let (turns, loose) = with(|s| s.turns);
    let over = turns >= WINDOW_TURNS || loose >= LOOSE_TURNS;
    let typed = with(|s| s.typed);
    if over || typed || !crate::speech::enabled() || talk::ends(text) || kubra_waits() {
        return;
    }
    with(|s| {
        s.question = answer.to_owned();
        s.choice = None;
        s.dialog = Some(Dialog {
            said: String::new(),
            asked: 0,
            listening: false,
            opened: false,
            confirm: None,
            offers: Vec::new(),
            either: false,
            untried: false,
            chat: true,
        });
    });
    wait_for_question(0, None);
}

/// Listens for the answer to `greeting`, without the wake word.
pub(crate) fn listen_after(greeting: &str) {
    with(|s| {
        s.typed = false;
        s.turns = (0, 0);
    });
    listen_on("", greeting);
}

/// What was heard after her answer in a talk, without the wake word: a closing ends it without a
/// word, and what is not for her is neither answered, kept nor logged.
fn go_on(text: &str) {
    if why::overheard(text) || !welcome::waits() && small::in_talk(text) {
        return;
    }
    end_dialog();
    let question = with(|s| std::mem::take(&mut s.question));
    let text = text.trim();
    if crate::english::unread(text) {
        return match named(text) {
            Some(rest) => by_name(rest),
            None => go_on_in_english(text, &question),
        };
    }
    let routine = routines::has(text);
    let ends = cancels(text) || talk::ends(text) || !text.chars().any(char::is_alphanumeric);
    if ends && !routine {
        crate::speech::stop();
        return show(NyxState::Idle, "", false);
    }
    let named = named(text);
    // A question is no answer to hers.
    let short = text.split_whitespace().count() <= 3 && !cloud::asks(text);
    let clear = agrees(text).is_some()
        || (short && question.trim_end().ends_with('?'))
        || nyx_talk::follows(text, &question);
    let wanted = nyx_talk::meant(text)
        || talk::tells(text)
        || nyx_talk::translation(text).is_some()
        || document::meant(text)
        || song::asked(text)
        || errands(text)
        || journal::meant(text);
    if named.is_none() && !clear && !wanted && !routine {
        return show(NyxState::Idle, "", false);
    }
    // "kedi1234" is a password only beside "Şifren neydi?": not kept or logged.
    if nyx_memory::looks_secret(&format!("{question} {text}")) {
        why::note(why::Why::Private);
        return show(NyxState::Error, "Şifre gibi şeyleri aklımda tutmam.", true);
    }
    // Her name does what the wake word does.
    if let Some(rest) = named {
        return by_name(rest);
    }
    with(|s| {
        let (turns, loose) = s.turns;
        s.turns = (turns + 1, if clear { 0 } else { loose + 1 });
        s.window = Some(clear);
    });
    take(text, Trigger::Wake, true);
}

/// [`go_on`] for an English sentence no rule knows: a closing, an answer to her `question`, or one
/// that is plainly said to her. All else in the room is not.
fn go_on_in_english(text: &str, question: &str) {
    if talk::ends(text) {
        crate::speech::stop();
        return show(NyxState::Idle, "", false);
    }
    let clear = question.trim_end().ends_with('?') && text.split_whitespace().count() <= 6;
    if !clear && !nyx_english::meant(text) {
        return show(NyxState::Idle, "", false);
    }
    // "kitty1234" is a password only beside "What was your password?".
    if cloud::secret(&format!("{question} {text}")) {
        why::note(why::Why::Private);
        return show(NyxState::Error, "Şifre gibi şeyleri aklımda tutmam.", true);
    }
    with(|s| {
        let (turns, loose) = s.turns;
        s.turns = (turns + 1, if clear { 0 } else { loose + 1 });
        s.window = Some(clear);
    });
    talk::cancel();
    why::begin();
    island::said(text);
    puzzle(text, false);
}

/// What follows her name at the beginning of `text`: "Nyx, ışığı aç".
fn named(text: &str) -> Option<&str> {
    let mut rest = text;
    for word in ["hey", "nyx"] {
        let (first, more) = rest.split_once(char::is_whitespace)?;
        if nyx_intent::fold(first) == word {
            rest = more.trim_start();
        } else if word == "nyx" {
            return None;
        }
    }
    Some(rest)
}

/// Takes `text`, a sentence of a talk without the wake word, when it is more than talk. Only what
/// tells something or is an order for the light, the sound or the music runs; all else needs her
/// name, without a question, as a yes from a TV would answer it.
fn in_window(text: &str) -> bool {
    use crate::watch::Said;
    uncalled();
    let tells = match crate::watch::parse(text) {
        Some(Said::Alerts(_) | Said::Greet(_)) => false,
        None if crate::check::parse(text).is_none() => true,
        _ => {
            if let Some(outcome) = watched(text) {
                shown(outcome);
            }
            return true;
        }
    };
    // One that names no project as one needs her name only if there is one called so.
    if let Some(ask) = resume::ask(text).filter(|ask| !ask.sure()) {
        stand(ask, text, document::Back::Window, false);
        return true;
    }
    if !tells
        || memory::parse(text).is_some()
        || crate::screen::goal(text).is_some()
        || crate::screen::question(text)
        || document::meant(text)
        || song::asked(text)
        || errands(text)
        || crate::extras::taken(text)
        || agenda::parse(text).is_some_and(|wish| wish.sure())
    {
        show(NyxState::Error, NEEDS_NAME, true);
        return true;
    }
    // A sure one is answered above; this one needs her name only if there is such a file.
    if let Some(ask) = document::ask(text, Trigger::Listen) {
        read(ask.from(document::Back::Window), text);
        return true;
    }
    window_order(text)
}

/// Goes on with a sentence of a talk that turned out to ask for nothing her name must bring.
fn back_to_talk(text: &str) {
    if !window_order(text) {
        unruled(text, String::new(), rules(text).0, false, true);
    }
}

/// The rest of [`in_window`], for a sentence that asks nothing only her name may bring.
fn window_order(text: &str) -> bool {
    let ruled = match nyx_weather::ask(text) {
        Some(ask) => Some(Ok((Action::Weather(ask), String::new()))),
        None => calculated(text, rules(text).1),
    };
    let command = match ruled {
        Some(Ok(command)) => Some(command),
        Some(Err(_)) => None,
        None => site::heard(text, &sites())
            .map(|url| (Action::Site(url), SITE_REPLY.to_owned()))
            .or_else(|| paths::heard(text).map(|wish| (Action::Path(wish), String::new()))),
    };
    if let Some((action, reply)) = command {
        if permitted(text, &action) {
            keep(Role::User, text);
            ran(text, &action);
            act(action, reply);
        } else {
            show(NyxState::Error, NEEDS_NAME, true);
        }
        return true;
    }
    // A task only the cloud's planner could do; the small model knows light, sound and music.
    if talk::ordered(text) && !nyx_talk::simple(text) {
        show(NyxState::Error, NEEDS_NAME, true);
        return true;
    }
    false
}

/// Whether the command `action` of `text` may run unasked. All may after the wake word; without it
/// only one that tells something, or a plain order for the light, the sound or the music.
fn permitted(text: &str, action: &Action) -> bool {
    if with(|s| s.window.is_none()) {
        return true;
    }
    let order = talk::ordered(text)
        && !nyx_talk::states(text)
        && text.split_whitespace().count() <= ORDER_WORDS;
    match action {
        Action::Weather(_) | Action::Calc(_) | Action::Time | Action::Stop => true,
        Action::Power(_)
        | Action::Color(_)
        | Action::Brightness(_)
        | Action::LightStep(_)
        | Action::Scene(_)
        | Action::Mode(_)
        | Action::Media(_)
        | Action::Volume(_)
        | Action::SetVolume(_) => order,
        _ => false,
    }
}

/// Notes how the command of `ticket` went if a talk brought it: its sentence, and the result in her
/// words.
fn told(ticket: u64, result: &Result<String, String>) -> Option<(String, String)> {
    let (told, count) = with(|s| {
        let told = s.told.take_if(|told| told.ticket == ticket)?;
        s.told_count += 1;
        Some((told, s.told_count))
    })?;
    let (Ok(reply) | Err(reply)) = result;
    let worked = result.is_ok();
    talk::note(&told.text, reply, worked);
    let line = nyx_talk::command_reply(reply, worked, count);
    let line = match told.remark.filter(|_| worked) {
        Some(remark) => format!("{line} {remark}"),
        None => line.to_owned(),
    };
    Some((told.text, line))
}

/// Shows how the command of `ticket` went.
fn ended(ticket: u64, result: Result<String, String>) {
    tried(ticket, result.is_ok());
    let told = told(ticket, &result);
    if with(|s| s.ticket) != ticket {
        if let Err(why) = result
            && with(|s| s.cut.contains(&ticket))
        {
            timed_failure(told.map_or(why, |(_, line)| line));
        }
        return;
    }
    let state = if result.is_ok() {
        NyxState::Happy
    } else {
        NyxState::Error
    };
    match told {
        Some((text, line)) => {
            show(state, &line, true);
            listen_on(&text, &line);
        }
        None => {
            let worked = result.is_ok();
            let (Ok(line) | Err(line)) = result;
            show(state, &line, true);
            if worked {
                more::listen_on(ticket);
            }
        }
    }
}

/// A model still at an older sentence must not answer into the question about to be asked.
fn outdate() {
    with(|s| {
        s.ticket += 1;
        s.guess = None;
        s.resuming = None;
    });
}

/// Does what [`crate::watch`], [`crate::check`] and [`crate::loud`] take, under a ticket of its own;
/// `None` when it is not for them.
fn watched(text: &str) -> Option<Outcome> {
    let ticket = with(|s| s.ticket) + 1;
    let outcome = crate::watch::heard(text, ticket)
        .or_else(|| crate::check::heard(text, ticket))
        .or_else(|| crate::loud::heard(text, ticket))
        .or_else(|| crate::extras::heard(text, ticket))?;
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
    // The question would not name the moment, and a yes would run it now.
    if when::refuses(text, &action).is_some() {
        return None;
    }
    Some((
        action,
        reply.unwrap_or_else(|| "Tamam.".to_owned()),
        repair.text,
    ))
}

/// The commands `text` may have been, heard wrongly or in part, and whether each is near enough
/// to ask before a model is tried.
fn guesses(text: &str) -> Vec<(Offer, bool)> {
    if crate::english::unread(text) {
        return english_guesses(text);
    }
    // "Işıkları kapattım" tells something; it is no order heard in part.
    if nyx_memory::looks_secret(text) || nyx_talk::states(text) {
        return Vec::new();
    }
    let history = commands_log::history();
    let found = with(|s| {
        let also = match &s.also {
            (said, also) if said == text => also.clone(),
            _ => String::new(),
        };
        let intents = s.intents.get_or_insert_with(Intents::builtin);
        intents.guesses_with(text, &also, &history)
    });
    found
        .into_iter()
        .filter_map(|guess| {
            let action = command::action(&guess.found).ok()?;
            if when::refuses(text, &action).is_some() {
                return None;
            }
            let reply = guess.found.reply.as_deref().map(command::sentence);
            let offer = Offer {
                meant: guess.text,
                action,
                reply: reply.unwrap_or_else(|| "Tamam.".to_owned()),
                score: guess.found.score,
            };
            Some((offer, guess.strong))
        })
        .collect()
}

/// [`guesses`] for an English sentence, each named in English.
fn english_guesses(text: &str) -> Vec<(Offer, bool)> {
    /// From here on it is asked about before the model that talks is.
    const STRONG: f32 = 0.86;
    nyx_english::guesses(text)
        .into_iter()
        .filter_map(|guess| {
            let (_, Some(Ok((action, reply)))) = rules(&guess.turkish) else {
                return None;
            };
            let offer = Offer {
                meant: guess.said,
                action,
                reply,
                score: guess.score,
            };
            Some((offer, guess.score >= STRONG))
        })
        .collect()
}

/// A rule's command and its reply, or why it is refused; `None` when no rule matches.
pub(crate) type Ruled = Option<Result<(Action, String), &'static str>>;

/// What the rules make of `text`, and whether it names a delay. The reply of an [`Action::Later`]
/// is its sentence without the delay, which [`run_timed`] reads again when it runs.
pub(crate) fn rules(text: &str) -> (bool, Ruled) {
    if crate::english::unread(text) {
        return (false, None);
    }
    // "ışıkları 20 saniye sonra kapat": the table sees the command without its delay.
    let Some((delay, said)) = timer::split(text) else {
        return (false, untied(text));
    };
    // "Discord kapanınca 10 dakika sonra …" counts from what Nyx does not see.
    let ruled = untied(&said)
        .map(|ruled| ruled.and_then(|(action, _)| Ok((timer::delayed(delay, action)?, said))));
    (true, ruled)
}

/// [`undelayed`], but an order for a moment or an event Nyx does not wait for is refused: the table
/// skips words it does not know, and would run it now.
fn untied(text: &str) -> Ruled {
    let ruled = undelayed(text);
    let Some(tied) = when::tied(text) else {
        return ruled;
    };
    let scenes = scenes();
    let named = |action: &Action| {
        let scene = match action {
            Action::Scene(id) => scenes.iter().find_map(|s| s.strip_suffix(id.as_str())),
            _ => None,
        };
        tied.named_by(action, scene.unwrap_or_default())
    };
    match &ruled {
        // Not an order, or one whose name holds the word.
        Some(Err(_)) => return ruled,
        Some(Ok((action, _))) if !when::waits(action) || named(action) => return ruled,
        // What has to happen first may have been taken for a part of the order.
        Some(Ok(_)) if tied.tie == when::Tie::Event => return Some(Err(when::UPON)),
        _ => {}
    }
    let order = match undelayed(&tied.rest) {
        Some(Ok((action, _))) => when::waits(&action),
        Some(Err(_)) => true,
        None => site::heard(&tied.rest, &sites()).is_some() || paths::heard(&tied.rest).is_some(),
    };
    if order {
        Some(Err(tied.tie.refusal()))
    } else {
        ruled
    }
}

/// What the rules make of `said`, in which no delay is looked for.
fn undelayed(said: &str) -> Ruled {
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
            let (found, repair) = intents.match_sound(said)?;
            repair.sure.then_some(found)
        };
        // "Skapova çal" names no other thing Nyx plays.
        let song = || {
            Some(Match {
                intent: "spotify.play".to_owned(),
                slots: [("query".to_owned(), Slot::Text(intents.song(said)?))].into(),
                score: 0.0,
                reply: None,
            })
        };
        let found = intents.match_text(said).or_else(by_ear).or_else(song);
        (found, s.note != before)
    });
    let (found, noted) = found;
    if noted {
        crate::shell::voice_changed();
    }
    let found = found.filter(|found| {
        command::action(found).map_or(true, |action| paths::ordered(said, &action))
    });
    let ruled = found.map(|found| {
        let reply = found
            .reply
            .as_deref()
            .map_or_else(|| "Tamam.".to_owned(), command::sentence);
        command::action(&found).map(|action| (action, reply))
    });
    // "Blender'ı aç": what is installed comes after every rule.
    ruled.or_else(|| crate::apps::ruled(said).map(Ok))
}

/// What the rules made of `text`, or else the calculation it asks for: worked out here, never
/// guessed by a model. "90 dakika kaç saat" sounds like the time to the table.
fn calculated(text: &str, ruled: Ruled) -> Ruled {
    if !matches!(ruled, None | Some(Ok((Action::Time, _)))) {
        return ruled;
    }
    match crate::calc::ask(text) {
        Some(ask) => Some(Ok((Action::Calc(ask), String::new()))),
        None => ruled,
    }
}

/// The verbs that end an order; Turkish puts them last, so a sentence that ends in one is whole
/// even when no rule knows what it names ("Skapova çal").
pub(crate) const ORDERS: &[&str] = &[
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
    if crate::english::on() {
        return crate::english::whole(text);
    }
    static VERBS: LazyLock<Vec<String>> =
        LazyLock::new(|| ORDERS.iter().map(|v| nyx_intent::key(v)).collect());
    if teach::begins(text) {
        return false;
    }
    // A check must not wait for the main thread's table.
    let (rules, verbs) = (&*guess::TABLE, &*VERBS);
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
        || small::whole(text)
        || ["evet", "hayır"].contains(&nyx_intent::normalize(text).as_str())
        || nyx_weather::ask(text).is_some()
        || crate::watch::parse(text).is_some()
        || crate::check::parse(text).is_some()
        || crate::extras::taken(text)
        || song::asked(text)
        || errands(text)
        // `errands` knows the exam's answers on the main thread only.
        || crate::exam::answers(text)
        || journal::undoes(text)
        || agenda::whole(text)
}

/// Whether `text` is the "hayır" after which another command may follow, so it is waited for.
fn awaits(text: &str) -> bool {
    let no = crate::english::on() && nyx_english::answer(text).as_deref() == Some("hayır");
    journal::awaits(if no { "hayır" } else { text })
}

/// A Bluetooth off, which may only warn; only the rules map it, never a model.
const BLUETOOTH_OFF: Action = Action::Radio(Wireless::Bluetooth, false);

/// Logs a rule's command about to run. A Bluetooth off waits for its answer, under the ticket
/// [`act`] takes next.
fn ran(text: &str, action: &Action) {
    more::note(action);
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
    if offered(text, why) {
        return;
    }
    unmet(text, why);
    why::missed(text, why);
    if why.is_empty() {
        log_talk(text, Tier::Dropped);
        return show(NyxState::Idle, "", false);
    }
    log_talk(text, Tier::None);
    log_give_up(why);
    show(NyxState::Error, &teach::hint(text, why), true);
}

/// Notes that `text` was typed or said by name, for [`unmet`]. The button's listen and the one after
/// a question are open to the room, and nobody judged whose voice the hotkey brought.
fn called(text: &str, by: Trigger, chat: bool) {
    let known = with(|s| s.typed)
        || match by {
            Trigger::Wake => !with(|s| s.overheard),
            Trigger::Hotkey => !with(|s| s.overheard) && !crate::identity::active(),
            Trigger::Listen | Trigger::Dictate => false,
        };
    with(|s| {
        s.called = (known && !chat).then(|| text.to_owned());
        s.called_at = s.ticket;
    });
}

/// What comes next is of another sentence than the latest one said by name.
pub(crate) fn uncalled() {
    with(|s| s.called = None);
}

/// Runs `rest`, said after her name into an open listen, as after the wake word. An unclear voice
/// may answer there, so while an owner is known it is not hers for the [`ledger`].
fn by_name(rest: &str) {
    with(|s| s.overheard = crate::identity::active());
    respond(rest, Trigger::Wake);
}

/// Has the [`ledger`] keep that `text` came to nothing, for the reason the line `why` gives. A quiet
/// drop (an empty one) was most likely talk to somebody else, unless it orders or asks something.
fn unmet(text: &str, why: &str) {
    use ledger::Reason;
    let Some(said) = with(|s| s.called.clone()) else {
        return;
    };
    // With the answer to her question behind it, it is still the same request, and so it is as what
    // it was taken for.
    let same = |request: &str| {
        text.strip_prefix(request)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    };
    if !same(&said) && !commands_log::taken_for(&said).is_some_and(|taken| same(&taken)) {
        return;
    }
    with(|s| s.called = None);
    if why.is_empty() && !talk::ordered(&said) && !nyx_talk::meant(&said) {
        return;
    }
    let reason = match why {
        "" | GIVE_UP | command::UNCLEAR => Reason::Unclear,
        when::LATER | when::UPON | TIMED_MISS => Reason::When,
        NO_MODEL | CLOUD_OFF | CLOUD_OUT | CLOUD_FAILED | talk::CANNOT => Reason::Helper,
        _ if why == unmatched(&said) => Reason::Unclear,
        _ => Reason::Unable,
    };
    ledger::unmet(&said, reason);
}

/// Has the [`ledger`] keep the request the command of `ticket` was for, unless it `worked`.
fn tried(ticket: u64, worked: bool) {
    let said = with(|s| {
        let theirs = s.ticket == ticket && s.called_at < ticket;
        s.called.take_if(|_| theirs)
    });
    if let Some(said) = said.filter(|_| !worked) {
        ledger::unmet(&said, ledger::Reason::Failed);
    }
}

/// What `text` would bring with the rules as they are: a routine, a command with what it names, or
/// the feature that takes it; `None` when only a model could tell. Nothing runs.
pub(crate) fn understood(text: &str) -> Option<String> {
    fn kind(action: &Action) -> String {
        let all = format!("{action:?}");
        match action {
            Action::Later(_, action) => format!("Later {}", kind(action)),
            // What they hold changes from day to day with nothing wrong.
            Action::App(_)
            | Action::Site(_)
            | Action::Path(_)
            | Action::Weather(_)
            | Action::Calc(_) => all.split('(').next().unwrap_or_default().to_owned(),
            _ => all,
        }
    }
    if routines::has(text) {
        return Some("routine".to_owned());
    }
    if let Ok((action, _)) = routines::step(text) {
        return Some(kind(&action));
    }
    // What has no place in a routine, in the order of [`take`].
    let screen = || crate::screen::goal(text).is_some() || crate::screen::question(text);
    let watch = || {
        crate::watch::parse(text).is_some()
            || crate::check::parse(text).is_some()
            || crate::extras::taken(text)
    };
    let agenda = || agenda::parse(text).is_some_and(|wish| wish.sure() || !does(text));
    let takers: [(&str, &dyn Fn() -> bool); 10] = [
        ("small", &|| small::asks(text)),
        ("screen", &screen),
        ("memory", &|| memory::parse(text).is_some()),
        ("song", &|| song::asked(text)),
        ("errand", &|| errands(text)),
        ("translation", &|| nyx_talk::translation(text).is_some()),
        ("document", &|| document::meant(text)),
        ("wait", &|| crate::wait::parse(text).is_some()),
        ("watch", &watch),
        ("agenda", &agenda),
    ];
    if let Some((name, _)) = takers.iter().find(|(_, takes)| takes()) {
        return Some((*name).to_owned());
    }
    match calculated(text, rules(text).1) {
        Some(ruled) => ruled.ok().map(|(action, _)| kind(&action)),
        None => paths::heard(text).map(|_| "Path".to_owned()),
    }
}

/// The command `text` is, when it is one that may be learned for other words: the light, the sound,
/// the music, a search, the weather, a calculation or one of the few programs a model may open too.
pub(crate) fn tame(text: &str) -> Option<Action> {
    if routines::has(text) {
        return None;
    }
    let (action, _) = routines::step(text).ok()?;
    let tame = crate::identity::harmless(&action)
        || match &action {
            Action::Open(target) => guess::LLM_APPS.contains(&target.name),
            Action::Search(..) | Action::Playlist(_) => true,
            _ => false,
        };
    tame.then_some(action)
}

/// Asks what `text` may have been instead of saying "Anlamadım": only for that line, and never
/// for a sentence without the wake word or its talk.
fn offered(text: &str, why: &str) -> bool {
    if why != unmatched(text)
        || timer::split(text).is_some()
        || kubra_waits()
        || with(|s| s.window.is_some() || s.dialog.is_some())
    {
        return false;
    }
    let offers: Vec<Offer> = guesses(text).into_iter().map(|(offer, _)| offer).collect();
    if offers.is_empty() {
        return false;
    }
    ask_guess(text, offers);
    true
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
    if offered(text, why) {
        return;
    }
    unmet(text, why);
    why::missed(text, why);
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
        // First, as the engine may begin the listen at once.
        s.hint.clear();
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
/// `false` when it is off or the sentence may not leave. A cloud that cannot start answers through
/// [`helped`].
fn ask_cloud(text: &str, aliases: BTreeMap<String, String>, ticket: u64, may_ask: bool) -> bool {
    // Before the model is there, a sentence that tells nothing of anybody goes as it always did.
    let decides = talks() || talk::ordered(text) || nyx_talk::life(text);
    let stays = with(|s| s.direct || s.talk && decides) && talk::stays(text);
    // Asked first, it could not take it.
    let failed = with(|s| s.homed == Some(ticket));
    !stays && !failed && send_cloud(text, aliases, ticket, may_ask)
}

/// What to say when the cloud would have got `text` but for a password or a key in it.
fn held(text: &str) -> Option<&'static str> {
    (cloud_on() && cloud::held_back(text)).then(|| kept_here(text))
}

/// Why `text`, which [`cloud::held_back`] keeps here, is kept.
fn kept_here(text: &str) -> &'static str {
    if crate::english::unjudged(text) && !cloud::secret(text) {
        CLOUD_ENGLISH
    } else {
        CLOUD_SECRET
    }
}

/// The line for a sentence nothing mapped: [`held`] or `why`. An empty `why` stays, as talk that
/// woke her by mistake gets no word; only a question does.
fn unsent<'a>(text: &str, why: &'a str) -> &'a str {
    if why.is_empty() && !cloud::asks(text) {
        return why;
    }
    held(text).unwrap_or(why)
}

/// Asks whether the order `text`, which carries something private, may go to the cloud, or a
/// sentence of the user's own life that names one of their tools; `false` when there is nothing to
/// ask.
fn may_leave(text: &str, why: &str) -> bool {
    let private = talk::ordered(text) && nyx_talk::secret(text)
        || crate::mcp::named(text) && talk::stays(text);
    if !private
        || !cloud_on()
        || cloud::held_back(text)
        || !guarded()
        || with(|s| s.window.is_some())
    {
        return false;
    }
    keep_meant(text, why);
    outdate();
    ask_user(text, MAY_LEAVE);
    let why = if why.is_empty() {
        unmatched(text)
    } else {
        why.to_owned()
    };
    with(|s| s.leave = s.dialog.is_some().then_some(why));
    true
}

/// Whether what is private is asked about before it leaves: only without the talk, and with no cloud
/// asked first, does it go as it always did.
fn guarded() -> bool {
    with(|s| s.talk || s.direct)
}

/// The user said yes to [`may_leave`]: that one sentence goes, without the memory's notes, and the
/// cloud may ask nothing more about it.
fn leaves(text: &str, why: String) {
    let ticket = with(|s| {
        s.ticket += 1;
        s.way = Way::Models;
        s.guess = Some((s.ticket, why.clone(), text.to_owned()));
        s.ticket
    });
    let provider = with(|s| s.cloud);
    if cloud_on() && cloud::ask(provider, text, sites(), ticket, false, Vec::new()) {
        return show(NyxState::Thinking, "Düşünüyorum…", false);
    }
    with(|s| s.guess = None);
    missed(text, unsent(text, &why));
}

/// Asks whether the cloud may read what the tools of `server` answer in the running task; only a
/// yes is sent to `answer`.
pub(crate) fn may_share(server: &str, answer: SyncSender<bool>) {
    let text = with(|s| {
        let may_ask = s.dialog.as_ref().is_none_or(|d| d.asked < MAX_QUESTIONS);
        let (.., text) = s.guess.as_ref().filter(|_| may_ask)?;
        Some(text.clone())
    });
    let Some(text) = text else { return };
    ask_user(
        &text,
        &format!("{server} yanıtı özel olabilir. Buluta göndereyim mi?"),
    );
    with(|s| s.share = s.dialog.is_some().then_some(answer));
}

/// The user's own tools are for what is said to her by name and meant for now.
fn own_tools(text: &str) -> bool {
    with(|s| s.window.is_none()) && timer::split(text).is_none()
}

/// The user's answer to [`may_share`]: a yes or a no lets the task go on, anything else ends it.
fn shared(text: &str, answer: &SyncSender<bool>) {
    let agreed = sends(text);
    end_dialog();
    if let Some(yes) = agreed {
        // Fails only when the task no longer waits.
        let _ = answer.try_send(yes);
        return show(NyxState::Thinking, "Düşünüyorum…", false);
    }
    crate::plan::cancel();
    if cancels(text) || !text.chars().any(char::is_alphanumeric) {
        why::note(why::Why::Stopped);
        crate::speech::stop();
        return show(NyxState::Idle, "", false);
    }
    respond(text, Trigger::Listen);
}

/// Whether she talks: while that is off, or its model is not there, no sentence is talk.
fn talks() -> bool {
    with(|s| s.talk && s.brain)
}

/// [`ask_cloud`] for a sentence that was found fit to leave.
fn send_cloud(text: &str, aliases: BTreeMap<String, String>, ticket: u64, may_ask: bool) -> bool {
    // Before the notes are read, so the user hears why.
    if !cloud_on() || cloud::held_back(text) {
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
    // Only a question went out, and no model makes a command of English.
    let result = match result {
        Ok(Some(help)) if puzzles(ticket) || crate::english::unread(&text) => {
            Ok(matches!(help, cloud::Help::Answer(_)).then_some(help))
        }
        result => result,
    };
    let tier = match with(|s| s.cloud) {
        cloud::Provider::Agy => Tier::Agy,
        cloud::Provider::Claude => Tier::Claude,
        cloud::Provider::Off => Tier::None,
    };
    let first = with(|s| s.first.take_if(|(asked, _)| *asked == ticket));
    match (&result, first) {
        (Ok(Some(_)), _) => with(|s| s.cloudless = false),
        // It was asked first, so there is still somebody to ask.
        (result, Some((_, small))) => {
            if let Err(error) = result {
                with(|s| s.note = format!("Bulut: {error}").chars().take(MAX_NOTE).collect());
                crate::shell::voice_changed();
            }
            end_dialog();
            return at_home(ticket, &text, &why, small, NO_ANSWER);
        }
        _ => {}
    }
    // Only a question, or a task that may ask one, keeps a dialog open; any other answer ends it.
    if !matches!(result, Ok(Some(cloud::Help::Ask(_) | cloud::Help::Plan))) {
        end_dialog();
    }
    // Without the wake word nothing is asked and no task begins.
    let needs_name = match &result {
        Ok(Some(cloud::Help::Actions(actions))) => {
            !actions.iter().all(|action| permitted(&text, action))
        }
        Ok(Some(cloud::Help::Ask(_) | cloud::Help::Plan)) => with(|s| s.window.is_some()),
        _ => false,
    };
    if needs_name {
        end_dialog();
        return show(NyxState::Error, NEEDS_NAME, true);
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
        // A file is opened or made only when the user's own words order it.
        Ok(Some(cloud::Help::Actions(actions)))
            if !actions.iter().all(|a| {
                paths::ordered(&text, a) && !turned_down(&text, a) && !guess::forbidden(&text, a)
            }) =>
        {
            let declined = actions.iter().find(|action| turned_down(&text, action));
            why::note(barred(&text, declined.unwrap_or(&actions[0])));
            missed(&text, &why);
        }
        Ok(Some(cloud::Help::Actions(actions))) => {
            if let Some(why) = actions.iter().find_map(|a| when::refuses(&text, a)) {
                return missed(&text, why);
            }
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
            with(|s| s.last = Some((answer.clone(), Instant::now())));
            if with(|s| s.looking == Some(ticket)) {
                answered(&text, &why, &answer, tier);
                return listen_on(&text, &answer);
            }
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
            // The answer to a question about a private order would not leave, see [`follow_up`].
            let home = guarded() && nyx_talk::secret(&text);
            let may_ask = with(|s| {
                s.guess = Some((ticket, why.clone(), text.clone()));
                !home && s.dialog.as_ref().is_none_or(|d| d.asked < MAX_QUESTIONS)
            });
            crate::plan::begin(ticket);
            if own_tools(&text) {
                crate::mcp::allow(ticket);
            }
            if cloud::plan(with(|s| s.cloud), &text, ticket, may_ask) {
                show(NyxState::Thinking, "Planlıyorum…", false);
            } else {
                crate::plan::end(ticket);
                end_dialog();
                with(|s| s.guess = None);
                failed(&text, held(&text).unwrap_or(GIVE_UP));
            }
        }
        // A Kübra action never comes back for a Nyx sentence; it is taken as nothing mapped.
        Ok(Some(cloud::Help::Kubra(_)) | None) => missed(&text, &why),
        Err(error) => {
            with(|s| s.note = format!("Bulut: {error}").chars().take(MAX_NOTE).collect());
            crate::shell::voice_changed();
            why::or(why::Why::Helper);
            failed(&text, &why);
        }
    }
}

/// How the task of several steps for the sentence of `ticket` ended: its short answer, a
/// question, or why it stopped. A stopped task says nothing more: the sentence that stopped it gets its own answer.
/// Only the request and the final line are kept as talk, never the steps.
pub fn planned(ticket: u64, end: nyx_agent::End) {
    crate::plan::end(ticket);
    let Some((why, text)) = latest(ticket) else {
        if with(|s| s.cut.contains(&ticket)) {
            match end {
                nyx_agent::End::Done(line) | nyx_agent::End::Ask(line) => {
                    timed_result(NyxState::Happy, line);
                }
                nyx_agent::End::Failed(why) => timed_failure(why),
                nyx_agent::End::Cancelled => {}
            }
        }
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
        nyx_agent::End::Done(answer) if with(|s| s.looking == Some(ticket)) => {
            answered(&text, &why, &answer, tier);
            listen_on(&text, &answer);
        }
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
    let (asked, untried) = before.map_or((0, false), |d| (d.asked, d.untried));
    (asked < MAX_QUESTIONS).then(|| Dialog {
        said: said.to_owned(),
        asked: asked + 1,
        listening: false,
        opened: false,
        confirm: None,
        offers: Vec::new(),
        either: false,
        untried,
        chat: false,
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
pub(crate) fn cancels(text: &str) -> bool {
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
    with(|s| {
        s.lesson = None;
        s.leave = None;
        s.agenda = None;
        s.habit = None;
        s.translating = None;
        s.share = None;
        s.more.close();
        s.pause = None;
    });
    // A sentence asked about and not agreed to is logged too, so "Düzelt" can mend it.
    if let Some(dialog) = with(|s| s.dialog.take())
        && dialog.confirm.is_some()
    {
        unmet(&dialog.said, command::UNCLEAR);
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
    why::note(why::Why::Asked);
    keep(Role::Nyx, question);
    with(|s| s.question = question.to_owned());
    commands_log::record(question, Tier::Question, &[]);
    // Not timed: the pill stays up until the listen replaces it.
    show_question(question);
    crate::speech::say(question);
    wait_for_question(0, None);
}

/// Asks whether `meant` is what the user said, and runs `action` only on a yes.
fn ask_whether(text: &str, meant: &str, action: Action, reply: String) {
    outdate();
    ask_user(text, &whether(meant));
    with(|s| {
        if let Some(dialog) = &mut s.dialog {
            dialog.confirm = Some((action, reply));
        }
    });
}

/// The question just asked came before any model was: a last "hayır" to it hands them the sentence.
fn untried() {
    with(|s| {
        if let Some(dialog) = &mut s.dialog {
            dialog.untried = true;
        }
    });
}

/// After the last "hayır": the sentence that was asked about goes to the models, which were not
/// asked yet; `false` when they were or there is none.
fn hand_over() -> bool {
    let there = with(|s| s.llm) || cloud_on() || talks();
    let said = with(|s| {
        let dialog = s.dialog.as_ref().filter(|d| there && d.untried)?;
        let said = dialog.said.clone();
        // What the models make of it is logged, and nothing before.
        s.dialog = None;
        Some(said)
    });
    let Some(said) = said else {
        return false;
    };
    end_dialog();
    why::begin();
    island::said(&said);
    if crate::english::unread(&said) {
        puzzle(&said, false);
        return true;
    }
    // She was meant, so a miss is told; and with this line for it, without another question.
    let way = way(&said, GIVE_UP, false);
    try_models(&said, GIVE_UP.to_owned(), way, false, false, true);
    true
}

/// Notes what the question the user just said no to asked about.
fn turn_down() {
    why::note(why::Why::Declined);
    with(|s| {
        let Some(dialog) = &s.dialog else { return };
        if s.refused.0 != dialog.said {
            s.refused = (dialog.said.clone(), Vec::new());
        }
        let asked = dialog.offers.iter().take(1 + usize::from(dialog.either));
        let asked = asked.map(|offer| &offer.action);
        let confirm = dialog.confirm.iter().map(|(action, _)| action);
        s.refused.1.extend(asked.chain(confirm).cloned());
    });
}

/// Whether the user said no to `action` when asked what `text` meant: no model may pick it for that
/// sentence then. A title counts whatever its case; what the user adds later makes another sentence.
pub(crate) fn turned_down(text: &str, action: &Action) -> bool {
    let plain = |action: &Action| nyx_intent::fold(&format!("{action:?}"));
    with(|s| s.refused.0 == text && s.refused.1.iter().any(|a| plain(a) == plain(action)))
}

/// "Işıkları aç" mı dedin?
fn whether(meant: &str) -> String {
    format!(
        "\"{}\" {} dedin?",
        command::sentence(meant).trim_end_matches('.'),
        ask_word(meant)
    )
}

/// Asks about the first of `offers` and keeps the others for a "hayır". Two as near that differ
/// only in their last word are named in one question: "Işıkları aç mı, kapat mı?"
fn ask_guess(text: &str, offers: Vec<Offer>) {
    let Some(first) = offers.first() else { return };
    let other = offers.get(1).and_then(|second| {
        let (head, _) = first.meant.rsplit_once(' ')?;
        let (same, last) = second.meant.rsplit_once(' ')?;
        (head == same && (first.score - second.score).abs() < 0.02).then_some(last)
    });
    let question = match other {
        Some(last) => format!(
            "{} {}, {last} {}?",
            command::sentence(&first.meant).trim_end_matches('.'),
            ask_word(&first.meant),
            ask_word(last)
        ),
        None => whether(&first.meant),
    };
    let either = other.is_some();
    let confirm = (first.action.clone(), first.reply.clone());
    outdate();
    ask_user(text, &question);
    with(|s| {
        if let Some(dialog) = &mut s.dialog {
            dialog.confirm = Some(confirm);
            dialog.offers = offers;
            dialog.either = either;
        }
    });
}

/// The guess an answer names by its last word ("kapat", "hayır, kapat"), if just one does. A no
/// rules out the one asked about.
fn named_guess(text: &str) -> Option<Offer> {
    let folded = nyx_intent::fold(text);
    let no = folded.split(' ').any(|w| w == "hayir" || w == "yok");
    let mut said = folded
        .split(' ')
        .filter(|w| !["evet", "hayir", "yok", "lutfen"].contains(w));
    let (Some(word), None) = (said.next(), said.next()) else {
        return None;
    };
    with(|s| {
        let dialog = s.dialog.as_ref()?;
        let skip = usize::from(no && !dialog.either);
        // "yap" and "olsun" end a yes too, so they name only the one asked about.
        let among = match word {
            "yap" | "olsun" => usize::from(!no),
            _ => usize::MAX,
        };
        let mut named =
            dialog.offers.iter().skip(skip).take(among).filter(|offer| {
                nyx_intent::fold(&offer.meant).split(' ').next_back() == Some(word)
            });
        match (named.next(), named.next()) {
            (Some(offer), None) => Some(offer.clone()),
            _ => None,
        }
    })
}

/// After a "hayır" asks about the next guess, and after a bare yes to a question that named two
/// asks it again; `false` when there is nothing more to ask.
fn asks_again(agreed: bool) -> bool {
    let next = with(|s| {
        let dialog = s.dialog.as_ref().filter(|d| d.asked < MAX_QUESTIONS)?;
        let skip = match (agreed, dialog.either) {
            (true, true) => 0,
            (true, false) => return None,
            (false, either) => 1 + usize::from(either),
        };
        let rest = dialog.offers.get(skip..).filter(|rest| !rest.is_empty())?;
        Some((dialog.said.clone(), rest.to_vec()))
    });
    let Some((said, rest)) = next else {
        return false;
    };
    FOLLOW.with(Timer::stop);
    ask_guess(&said, rest);
    true
}

/// "mı", "mi", "mu" or "mü" after `text`, by its last vowel.
pub(crate) fn ask_word(text: &str) -> &'static str {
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

/// [`agrees`] for "Buluta göndereyim mi?", which "gönder" and "gönderme" answer too.
fn sends(text: &str) -> Option<bool> {
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded
        .split(' ')
        .map(|word| match word {
            "gonder" => "evet",
            "gonderme" => "hayir",
            "gitsin" => "lutfen",
            word => word,
        })
        .collect();
    agrees(&words.join(" "))
}

/// Asks which file or folder was meant. The question names paths, so neither the memory nor the
/// cloud gets it or its answer.
fn ask_choice(choice: paths::Choice) {
    let question = choice.question();
    ask_here(&question, |s| s.choice = Some(choice));
}

/// Asks what a reminder or the to-do list still needs; as with [`ask_choice`], it stays here.
fn ask_agenda(question: agenda::Question) {
    let text = question.text.clone();
    ask_here(&text, |s| s.agenda = Some(question));
}

/// Asks `question`, whose answer goes to what `keep` puts down.
fn ask_here(question: &str, keep: impl FnOnce(&mut Speech)) {
    if kubra_waits() {
        return end_dialog();
    }
    let dialog = with(|s| {
        s.dialog = next_dialog(s.dialog.take(), "");
        s.lesson = None;
        s.choice = None;
        s.agenda = None;
        s.habit = None;
        s.translating = None;
        if s.dialog.is_some() {
            keep(s);
        }
        s.dialog.is_some()
    });
    if !dialog {
        log_give_up(GIVE_UP);
        return show(NyxState::Error, GIVE_UP, true);
    }
    why::note(why::Why::Asked);
    show_question(question);
    crate::speech::say(question);
    wait_for_question(0, None);
}

/// Shows a question until it is answered. One to a typed sentence opens no microphone, so nothing
/// may look as if it listened; the bar has the field for the answer.
fn show_question(question: &str) {
    let state = if with(|s| s.typed) {
        NyxState::Idle
    } else {
        NyxState::Listening
    };
    small::questioned(question);
    show(state, question, false);
}

/// Starts the listen once the question was spoken; ends the dialog quietly when it cannot.
fn wait_for_question(ticks: u32, mut quiet: Option<u32>) {
    if with(|s| s.dialog.is_none()) {
        return;
    }
    // The user began to speak before she asked: their sentence is not cut either.
    let spoken_over =
        with(|s| (s.heard == Some(State::Listening) || s.transcribing) && !s.ignoring && !s.echo);
    if spoken_over || kubra_waits() {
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
    // The answer to a typed sentence is typed too; it only has to come in time.
    let typed = with(|s| {
        if let Some(dialog) = s.dialog.as_mut().filter(|_| s.typed) {
            dialog.listening = true;
        }
        s.typed
    });
    if typed {
        return FOLLOW.with(|t| t.start(TimerMode::SingleShot, ANSWER_CAP, no_answer));
    }
    let listening = with(|s| match &s.voice {
        Some(voice) if s.engine == Engine::Running && voice.listen_for(s.more.wait()) => {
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
        let cap = with(|s| s.more.cap());
        FOLLOW.with(|t| t.start(TimerMode::SingleShot, cap, no_answer));
    } else {
        let chat = with(|s| s.dialog.as_ref().is_some_and(|d| d.chat));
        end_dialog();
        // After an answer nobody waits for a listen.
        if !chat {
            show(NyxState::Error, "Dinleyemedim.", true);
        }
    }
}

/// Nothing was said in time: the dialog ends without a word.
fn no_answer() {
    // A stale timer must not touch a newer listen.
    if with(|s| !s.dialog.as_ref().is_some_and(|d| d.listening)) {
        return;
    }
    drop_question();
}

/// Ends the open question and the listen for its answer.
fn drop_question() {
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

/// Whether `text` is a command of its own, whatever comes of it.
fn orders(text: &str) -> bool {
    calculated(text, rules(text).1).is_some()
        || nyx_weather::ask(text).is_some()
        || memory::parse(text).is_some()
        || crate::screen::goal(text).is_some()
        || crate::screen::question(text)
        || nyx_talk::translation(text).is_some()
        || document::meant(text)
        || song::asked(text)
        || errands(text)
        || site::heard(text, &sites()).is_some()
        || paths::heard(text).is_some()
}

/// The words heard after a question: a cancel word or nothing ends it; anything else is joined to
/// the sentence and the cloud asked again.
fn follow_up(text: &str) {
    if with(|s| s.dialog.as_ref().is_some_and(|d| d.said == welcome::ASKED)) {
        return welcome::heard(text);
    }
    if with(|s| s.dialog.as_ref().is_some_and(|d| d.chat)) {
        return go_on(text);
    }
    if small::again(text) || why::overheard(text) {
        return;
    }
    why::begin();
    // Before every kind of answer: a TV may have said it into the open question.
    if ledger::asked(text) && !with(|s| s.typed) {
        end_dialog();
        with(|s| s.choice = None);
        return show(NyxState::Error, NEEDS_NAME, true);
    }
    // Whatever she asked, English that nothing knows is a new sentence.
    if crate::english::unread(text) && with(|s| s.share.is_none()) {
        end_dialog();
        with(|s| s.choice = None);
        return respond(text, Trigger::Listen);
    }
    FOLLOW.with(Timer::stop);
    // Only the sentence being confirmed is still logged as it was heard; an answer is its own.
    if !with(|s| s.dialog.as_ref().is_some_and(|d| d.confirm.is_some())) {
        commands_log::answered();
    }
    let text = text.trim();
    if let Some(answer) = with(|s| s.share.take()) {
        return shared(text, &answer);
    }
    // "Faturayı iptal et" names what is meant, and is no wish to end the question.
    if let Some(question) = with(|s| s.agenda.clone())
        && let Some(wish) = agenda::instead(&question, text)
        && !does(text)
    {
        end_dialog();
        island::said(text);
        return plan_ahead(wish, text, Trigger::Listen);
    }
    if cancels(text) || !text.chars().any(char::is_alphanumeric) {
        why::note(why::Why::Stopped);
        crate::speech::stop();
        end_dialog();
        return show(NyxState::Idle, "", false);
    }
    // Whatever it says is the text, never a command.
    if let Some(to) = with(|s| s.translating.take()) {
        end_dialog();
        island::said(text);
        keep(Role::User, text);
        return render(text, text.to_owned(), to);
    }
    // A TV may have said it into the open question.
    if (crate::extras::taken(text)
        || crate::loud::asked(text)
        || crate::exam::asked(text)
        || resume::ask(text).is_some_and(|ask| ask.sure())
        || crate::marks::asked(text)
        || crate::breaks::asked(text)
        || crate::dictation::wants_again(text)
        || crate::english::pastes_again(text)
        || crate::focus::asked(text)
        || crate::lychnos::wanted(text).is_some())
        && !with(|s| s.typed)
    {
        end_dialog();
        with(|s| s.choice = None);
        return show(NyxState::Error, NEEDS_NAME, true);
    }
    // Nor is this an answer, whether there is such a project or not.
    if resume::asked(text) {
        with(|s| s.choice = None);
        return respond(text, Trigger::Listen);
    }
    if let Some(asked) = with(|s| s.lesson.take()) {
        return teach::answer(asked, text);
    }
    // "uyarıları kapat" is no answer to anything she asks.
    if let Some(outcome) = watched(text) {
        end_dialog();
        with(|s| s.choice = None);
        island::said(text);
        journal::said(text);
        return shown(outcome);
    }
    if let Some(asked) = with(|s| s.habit.take()) {
        return habit::answer(asked, text);
    }
    // Neither is what a reminder still needed; a command instead of it is a new sentence.
    if let Some(question) = with(|s| s.agenda.take()) {
        island::said(text);
        let order = orders(text);
        let wish = if question.free() && order {
            None
        } else {
            agenda::answer(&question, text, agrees(text)).filter(|wish| !(order && wish.looks()))
        };
        let Some(wish) = wish else {
            if !order {
                return ask_agenda(question);
            }
            end_dialog();
            if with(|s| s.typed) {
                return respond(text, Trigger::Hotkey);
            }
            // The wake word was for the reminder, so only what needs none is done here.
            with(|s| s.window = Some(true));
            if !in_window(text) {
                show(NyxState::Error, NEEDS_NAME, true);
            }
            return;
        };
        with(|s| {
            if let Some(dialog) = &mut s.dialog {
                dialog.listening = false;
                dialog.opened = false;
            }
        });
        return plan_ahead(wish, text, Trigger::Listen);
    }
    // A file's name is picked here: nothing of it is kept, logged or sent.
    if let Some(choice) = with(|s| s.choice.take()) {
        island::said(text);
        let refused = ["hayır", "hiçbiri"].contains(&nyx_intent::normalize(text).as_str());
        if let Some(app) = choice.program(text) {
            end_dialog();
            return act(Action::App(vec![app]), String::new());
        }
        return match choice.pick(text) {
            Some(paths::Wish::Picked(hit, paths::Then::Read { aloud })) => {
                end_dialog();
                read(document::Ask::picked(hit, aloud), text);
            }
            Some(paths::Wish::Picked(hit, paths::Then::Resume)) => {
                end_dialog();
                let back = document::Back::Heard(Trigger::Listen);
                stand(resume::Ask::picked(&hit), text, back, true);
            }
            Some(wish) => {
                end_dialog();
                act(Action::Path(wish), String::new());
            }
            None if refused => {
                end_dialog();
                why::note(why::Why::Declined);
                show(NyxState::Idle, "", false);
            }
            None => ask_choice(choice),
        };
    }
    // "Buluta göndereyim mi?": only a yes sends it, and anything but a no is a new sentence.
    if let Some(why) = with(|s| s.leave.take()) {
        let said = with(|s| s.dialog.as_ref().map(|d| d.said.clone()));
        end_dialog();
        return match (sends(text), said) {
            (Some(true), Some(said)) => leaves(&said, why),
            (None, _) => respond(text, Trigger::Listen),
            _ => {
                why::note(why::Why::Declined);
                show(NyxState::Idle, "", false);
            }
        };
    }
    // "Işıkları pembe yap mı dedin?": a yes runs it, and anything but a no is a new sentence.
    if with(|s| s.dialog.as_ref().is_some_and(|d| d.confirm.is_some())) {
        let agreed = agrees(text);
        let named = named_guess(text).map(|offer| (offer.action, offer.reply));
        let either = with(|s| s.dialog.as_ref().is_some_and(|d| d.either));
        if (named.is_some() || agreed == Some(true) && !either)
            && let Some(dialog) = with(|s| s.dialog.take())
            && let Some((action, reply)) = named.or(dialog.confirm)
        {
            FOLLOW.with(Timer::stop);
            island::said(text);
            ran(&dialog.said, &action);
            return act(action, reply);
        }
        if agreed == Some(false) {
            turn_down();
        }
        if let Some(agreed) = agreed
            && (asks_again(agreed) || !agreed && hand_over())
        {
            return;
        }
        end_dialog();
        return match agreed {
            None => respond(text, Trigger::Listen),
            _ => show(NyxState::Idle, "", false),
        };
    }
    // A translation or a question of the screen, the song or a file is no answer to hers, and
    // the cloud gets none of it.
    let file = document::ask(text, Trigger::Listen);
    if nyx_talk::translation(text).is_some()
        || crate::screen::question(text)
        || song::asked(text)
        || errands(text)
        || file.as_ref().is_some_and(document::Ask::sure)
    {
        end_dialog();
        return respond(text, Trigger::Listen);
    }
    // One that may be about a file is her answer unless there is such a file.
    if let Some(ask) = file {
        with(|s| {
            if let Some(dialog) = &mut s.dialog {
                dialog.listening = false;
                dialog.opened = false;
            }
        });
        island::said(text);
        return read(ask.from(document::Back::Answer), text);
    }
    answer_cloud(text);
}

/// The rest of [`follow_up`], for what answers the cloud's question.
fn answer_cloud(text: &str) {
    // "kedi1234" is a password only beside "Şifre nedir?": not kept, logged or sent.
    let question = with(|s| s.question.clone());
    if cloud::secret(&format!("{question} {text}")) {
        end_dialog();
        return show(NyxState::Error, CLOUD_SECRET, true);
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
        // Its words alone may not show the password among them, and they would go into a file.
        if secret && matches!(action, Action::Later(..)) {
            return show(NyxState::Error, timer::CANNOT_WAIT, true);
        }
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
    // The request went there before the question, so only what the answer adds can keep it here.
    let home = guarded() && nyx_talk::secret(&said);
    // The last allowed round may not ask again.
    if !home && send_cloud(&said, sites(), ticket, asked < MAX_QUESTIONS) {
        show(NyxState::Thinking, "Düşünüyorum…", false);
    } else {
        end_dialog();
        with(|s| s.guess = None);
        failed(&said, held(&said).unwrap_or(GIVE_UP));
    }
}

/// Runs the cloud's commands, several one after another.
fn act_all(mut actions: Vec<Action>) {
    if actions.len() > 1 {
        actions.retain(|action| *action != Action::Stop);
    }
    if actions.len() > 1 {
        return routines::several(actions);
    }
    let action = actions.pop().unwrap_or(Action::Stop);
    let reply = if matches!(action, Action::Site(_)) {
        SITE_REPLY
    } else {
        "Tamam."
    };
    act(action, reply.to_owned());
}

/// The ticket of commands a timer runs: their results always show, and they leave the ticket of
/// what the user asked meanwhile alone.
pub(crate) const TIMED: u64 = u64::MAX;
const TIMED_MISS: &str = "Zamanlı komutu anlayamadım.";

/// Runs the command `said`, whose delay is over. It may come from the file of an earlier run, so the
/// rules read it as they did when it was said: what they no longer know is told, never guessed.
pub(crate) fn run_timed(said: &str) {
    match undelayed(said) {
        Some(Ok((action, reply))) if timer::can_wait(&action) => act_timed(action, reply),
        _ => {
            why::late(why::Why::Unclear);
            let line = format!("Zamanlı komutu artık anlayamıyorum: «{said}».");
            timed_result(NyxState::Error, line);
        }
    }
}

/// What was asked earlier failed only now: that is what a "neden yapmadın" is about from now on.
pub(crate) fn timed_failure(line: String) {
    why::late(if small::keeps(&line) {
        why::told(&line)
    } else {
        why::Why::Private
    });
    timed_result(NyxState::Error, line);
}

/// [`timed_failure`] for a `line` that quotes the request: only `reason` is kept of it.
pub(crate) fn quoted_failure(reason: &str, line: String) {
    why::late(why::told(reason));
    timed_result(NyxState::Error, line);
}

/// Runs a command a timer let go and shows how it went; a result still running shows when done.
pub(crate) fn act_timed(action: Action, reply: String) {
    match command::run(action, reply, TIMED) {
        Outcome::Done(reply) => timed_result(NyxState::Happy, reply),
        Outcome::Failed(why) => timed_failure(why),
        Outcome::Running => {}
    }
}

/// Whether the microphone is open to the user, or about to be, or the answer to what it heard is
/// still being found or said, or an approval waits. The line of a screen task is none of these: a
/// timer's result or a reminder goes over it.
pub(crate) fn busy() -> bool {
    with(|s| {
        matches!(s.heard, Some(State::Listening | State::Processing))
            || s.code.is_some()
            || s.dictating.is_some()
            || s.pressed.is_some()
            || s.dialog.is_some()
            || s.mood.is_some() && !s.task
    }) || crate::speech::speaking()
        || song::searching()
        || crate::kubra::wants_speech()
        || approving()
}

/// Whether an approval waits for the user. It ends by itself within a minute, so nothing has to be
/// said over it.
pub(crate) fn approving() -> bool {
    island::asking() || crate::screen::asked().is_some()
}

/// Whether a result stands in the pill or is still being said, or a song is searched for, whose
/// notice is to be read and whose recording nothing may be said into.
pub(crate) fn telling() -> bool {
    matches!(mood(), Some(NyxState::Happy | NyxState::Error))
        || crate::speech::speaking()
        || song::searching()
}

/// Shows a timer's result, after the listen under way and its answer, so her voice is not taken
/// for the user's and the answer is not cut.
pub(crate) fn timed_result(state: NyxState, line: String) {
    with(|s| s.held.push((state, line)));
    say_held();
}

/// Whether a result still waits to be told.
pub(crate) fn holding() -> bool {
    with(|s| !s.held.is_empty())
}

/// An approval sheet is about to hide the pill: a result there that no voice says is held, to be
/// shown again after the sheet.
pub(crate) fn hold_shown() {
    if crate::speech::able() {
        return;
    }
    if let Some(shown) = with(|s| s.standing.take()) {
        with(|s| s.held.insert(0, shown));
        say_held();
    }
}

/// Says the held results as one, as a second reply would cut the first.
fn say_held() {
    let late = with(|s| s.held_since.get_or_insert_with(Instant::now).elapsed() >= HOLD_MAX);
    // Into a dictation nothing is said however long it takes, or it would be written down.
    if busy() && (!late || approving() || dictating()) {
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
    // They are about something else, or were noted when they came.
    why::aside(|| show(state, &lines.join(" "), true));
}

/// Runs a command that was understood and shows how it went.
pub(crate) fn act(action: Action, reply: String) {
    if action == Action::Stop {
        talk::cancel();
        crate::wait::stop();
        crate::speech::stop();
        with(|s| {
            s.ticket += 1;
            s.resuming = None;
        });
        why::note(why::Why::Stopped);
        return show(NyxState::Idle, "", false);
    }
    let ticket = with(|s| {
        s.ticket += 1;
        s.resuming = None;
        s.ticket
    });
    let outcome = command::run(action, reply, ticket);
    // One that never started has no answer to wait for.
    if outcome != Outcome::Running {
        log_bluetooth(ticket, false);
    }
    match outcome {
        Outcome::Done(reply) => ended(ticket, Ok(reply)),
        Outcome::Failed(why) => ended(ticket, Err(why)),
        Outcome::Running => shown(outcome),
    }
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
    let declined = matches!(&result, Ok(Some(action)) if turned_down(&text, action));
    let result = match result {
        // As good as a miss: the next one may know better.
        Ok(Some(_)) if declined => Ok(None),
        result => result,
    };
    if !matches!(result, Ok(Some(_))) {
        if let Err(error) = &result {
            with(|s| s.note = error.chars().take(MAX_NOTE).collect());
            crate::shell::voice_changed();
        }
        // No command in it: she may talk about it.
        if with(|s| s.way == Way::Talk) {
            with(|s| s.guess = Some((ticket, why, text.clone())));
            return talk_about(&text, ticket);
        }
        // The local model missed: the cloud gets the same sentence under the same ticket.
        if may_leave(&text, &why) {
            return;
        }
        with(|s| s.guess = Some((ticket, why.clone(), text.clone())));
        if ask_cloud(&text, sites(), ticket, true) {
            return;
        }
        with(|s| s.guess = None);
        if held(&text).is_some() {
            return missed(&text, unsent(&text, &why));
        }
    }
    match result {
        Ok(Some(action)) if !permitted(&text, &action) => {
            show(NyxState::Error, NEEDS_NAME, true);
        }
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
        Ok(None) => {
            if declined {
                why::note(why::Why::Declined);
            }
            missed(&text, &why);
        }
        Err(error) => {
            why::or(why::Why::Helper);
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
    let Some(result) = routines::finished(ticket, result) else {
        return;
    };
    // A timer's command has nobody waiting to answer, so its question is only shown.
    if ticket == TIMED {
        return match result {
            Ok(reply) => timed_result(NyxState::Happy, reply),
            Err(why) => timed_failure(why),
        };
    }
    let warned = result.as_deref() == Ok(command::BLUETOOTH_WARNING);
    log_bluetooth(ticket, warned);
    if warned && with(|s| s.ticket) == ticket {
        why::note(why::Why::Warned);
    }
    if with(|s| s.ticket) == ticket
        && let Some(choice) = paths::choice(ticket)
    {
        return ask_choice(choice);
    }
    if stood(ticket, result.as_deref().unwrap_or_default()) {
        return;
    }
    ended(ticket, result);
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

/// [`busy`], or a screen task's line is in the pill: no moment for what can wait for its end.
pub(crate) fn occupied() -> bool {
    with(|s| s.task) || busy()
}

/// Shows `line` of the running screen task. An answer still being found under it keeps Nyx
/// [`busy`]; with `ordered` the user's own words or button led to the line, so the "Düşünüyorum…"
/// before it was about them.
pub(crate) fn task_line(line: &str, ordered: bool) {
    let task = with(|s| {
        let asked = s
            .guess
            .as_ref()
            .is_some_and(|(asked, ..)| *asked == s.ticket);
        !asked && (ordered || s.task || s.mood != Some(NyxState::Thinking))
    });
    put(NyxState::Thinking, line, false);
    with(|s| s.task = task);
}

/// Shows `state` and `line` on the island; `timed` returns to idle after [`SHOW`],
/// or once a long line was written out and read.
pub(crate) fn show(state: NyxState, line: &str, timed: bool) {
    // An approval sheet hides the pill: what no voice says there waits for the sheet to go. The
    // recording of a song would hear any line.
    let hidden = !crate::speech::able() && approving();
    if timed && !line.is_empty() && (hidden || song::searching()) {
        why::answered(state, small::keeps(line).then_some(line));
        return timed_result(state, line.to_owned());
    }
    put(state, line, timed);
    // Only results are timed; "Dinliyorum…" and "Düşünüyorum…" stay silent.
    if timed && !line.is_empty() {
        crate::speech::say(line);
    }
}

/// [`show`] without a voice.
fn put(state: NyxState, line: &str, timed: bool) {
    // What is secret is told by the line as it came, before it is put into English.
    crate::english::shown(line);
    small::answered(state, line);
    if !line.is_empty() {
        why::answered(state, small::kept().map(|_| line));
    }
    let line = &*crate::english::reply(line);
    #[cfg(test)]
    tests::SHOWN.with_borrow_mut(|shown| shown.push(line.to_owned()));
    with(|s| {
        s.mood = (state != NyxState::Idle).then_some(state);
        s.task = false;
        line.clone_into(&mut s.pill);
        s.standing = (timed && state != NyxState::Idle).then(|| (state, line.to_owned()));
    });
    island::voice(state, line);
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
    crate::agents::yield_sheet();
    if leave_dictation() {
        return;
    }
    enum Click {
        Unavailable(&'static str),
        Listen,
        Cancel,
    }
    end_dialog();
    talk::cancel();
    crate::plan::cancel();
    routines::stop();
    song::cancel();
    crate::lychnos::cancel();
    let click = with(|s| {
        s.typed = false;
        if let Some(why) = s.deaf() {
            return Click::Unavailable(why);
        }
        let busy = matches!(s.heard, Some(State::Listening | State::Processing));
        // A dictation about to begin: her listen would take its place, and its words as a command.
        let waits = held::give_up(s);
        let Some(voice) = &s.voice else {
            return Click::Unavailable(NO_ENGINE);
        };
        if busy || waits || matches!(s.mood, Some(NyxState::Thinking)) {
            voice.cancel();
            // A command being transcribed still sends its words; they are dropped.
            s.ignoring = busy;
            s.ticket += 1;
            s.resuming = None;
            Click::Cancel
        } else if voice.listen() {
            // A Kübra wake whose cancel is still on its way must not drop this command.
            s.ignoring = false;
            s.echo = false;
            s.code = None;
            Click::Listen
        } else {
            Click::Unavailable(BUSY_ENGINE)
        }
    });
    match click {
        Click::Unavailable(why) => show(NyxState::Error, why, true),
        Click::Cancel => {
            why::or(why::Why::Stopped);
            crate::marks::cancel();
            show(NyxState::Idle, "", false);
        }
        Click::Listen => crate::identity::listens(),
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
    if !want {
        rest_models();
    }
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

/// Fetches libvosk, the Turkish model, whisper, Silero, seda, the language model, the one that talks
/// while the talk is on, and the voices on a thread, then starts the engine.
pub fn download() {
    if gate::pass("download").is_err() {
        return;
    }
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
    let talk = talk_on();
    let language = crate::language::current();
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
                say("Ses motoru indiriliyor (1/6)…");
                nyx_voice::ensure_library(&config.library)?;
                say("Türkçe model indiriliyor (2/6)…");
                nyx_voice::ensure_model(&config.model_dir)?;
                if let Some(command) = &config.command {
                    say("Whisper, Silero ve seda indiriliyor (3/6)…");
                    command.ensure(language)?;
                }
                say("Komutları anlayan yapay zekâ indiriliyor (4/6)…");
                nyx_voice::llm::Paths::new()?.ensure()
            };
            let result = steps().map_err(|e| e.to_string()).and_then(|()| {
                let talk = || {
                    if !talk {
                        return Ok(());
                    }
                    say("Sohbet modeli indiriliyor (5/6)…");
                    talk::ensure().map_err(|e| format!("sohbet modeli, {e}"))
                };
                both(talk, || {
                    say("Sesler indiriliyor (6/6)…");
                    nyx_tts::install()
                })
            });
            let _ = slint::invoke_from_event_loop(move || downloaded(result));
        });
    if let Err(e) = spawned {
        downloaded(Err(e.to_string()));
    }
}

/// Runs both steps, the second also when the first failed, and tells every failure.
fn both(
    first: impl FnOnce() -> Result<(), String>,
    second: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    match (first(), second()) {
        (Err(one), Err(two)) => Err(format!("{one}; {two}")),
        (one, two) => one.and(two),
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
        s.brain = talk::present();
        s.on && s.voice.is_none()
    });
    crate::speech::refresh_voices();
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
    crate::check::run();
    renew();
}

/// Starts the engine anew when it runs without a model that is there by now, as it takes whisper and
/// seda only when it starts; not before nobody speaks to it or waits for an answer.
fn renew() {
    let files = Config::new().map(|config| Files::of(&config));
    let behind = files.is_ok_and(|files| with(|s| s.behind(&files)));
    let (runs, starting) = with(|s| (s.voice.is_some(), s.starting));
    if !behind || !(runs || starting) {
        return;
    }
    if starting || busy() || crate::plan::running() || crate::kubra::waits() {
        return RENEW.with(|t| t.start(TimerMode::SingleShot, RENEW_WAIT, renew));
    }
    let note = with(|s| s.note.clone());
    halt();
    launch();
    with(|s| s.note = note);
    crate::shell::voice_changed();
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        cell::Cell,
        sync::mpsc::{self, TryRecvError},
    };

    use nyx_voice::llm::End;

    use super::*;

    #[cfg(feature = "fake-light")]
    mod english;
    mod selection;

    thread_local! {
        /// What the island was given.
        pub(super) static SHOWN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        /// The internet is gone.
        pub(crate) static GONE: Cell<bool> = const { Cell::new(false) };
        /// There is an engine that takes every listen of a dictation.
        pub(crate) static HEARS: Cell<bool> = const { Cell::new(false) };
    }

    /// What the island was given on this thread since the last call.
    pub(crate) fn shown() -> Vec<String> {
        SHOWN.take()
    }

    /// `text`, said after the wake word.
    #[cfg(feature = "fake-light")]
    pub(crate) fn hear(text: &str) {
        heard(with(|s| s.generation), said(text));
    }

    /// "Dur" was said over her voice.
    #[cfg(feature = "fake-light")]
    pub(crate) fn hush_now() {
        heard(with(|s| s.generation), Event::Hush);
    }

    /// `text`, said after Kübra's name.
    #[cfg(feature = "fake-light")]
    pub(crate) fn hear_kubra(text: &str) {
        with(|s| s.kubra = true);
        hear(text);
    }

    /// She asks whether `text` meant `action`, and the microphone is open for the answer.
    #[cfg(feature = "fake-light")]
    pub(crate) fn asks_whether(text: &str, action: Action) {
        let dialog = next_dialog(None, text).map(|dialog| Dialog {
            confirm: Some((action, "Tamam.".into())),
            listening: true,
            ..dialog
        });
        with(|s| s.dialog = dialog);
    }

    /// `text`, heard with no wake word.
    #[cfg(feature = "fake-light")]
    pub(crate) fn answer(text: &str) {
        heard(
            with(|s| s.generation),
            Event::Utterance {
                text: text.into(),
                also: String::new(),
                by: Trigger::Listen,
                confidence: 1.0,
                audio_ms: 900,
            },
        );
    }

    /// As if the user had said no to `action` for `text`.
    pub(crate) fn turn_down(text: &str, action: Action) {
        with(|s| s.refused = (text.to_owned(), vec![action]));
    }

    /// As if what is held had waited its longest.
    pub(crate) fn held_long() {
        with(|s| s.held_since = Instant::now().checked_sub(HOLD_MAX));
    }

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

    pub(crate) fn reset() {
        with(|s| *s = Speech::default());
    }

    /// The timed line in the pill, which leaves it by itself.
    pub(crate) fn standing() -> Option<(NyxState, String)> {
        with(|s| s.standing.clone())
    }

    pub(super) fn said(text: &str) -> Event {
        Event::Utterance {
            text: text.into(),
            also: String::new(),
            by: nyx_voice::Trigger::Wake,
            confidence: 1.0,
            audio_ms: 900,
        }
    }

    #[test]
    fn the_settings_say_whether_echo_cancellation_really_works() {
        use nyx_voice::Echo;
        for (running, echo, works) in [
            (false, Echo::Active, false),
            (true, Echo::Off, false),
            (true, Echo::Unsupported, false),
            (true, Echo::Active, true),
        ] {
            let line = echo_line(running, echo);
            assert_eq!(line.starts_with("Çalışıyor"), works, "{line}");
            assert!(!line.contains("kısabilir"), "{line}");
        }
        with(|s| *s = Speech::default());
        assert_eq!(echo_status(), "", "off, there is nothing to tell");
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
            "Cem Adrian'ı",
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
    fn what_was_heard_in_part_is_offered_one_guess_at_a_time() {
        reset();
        let asked = || with(|s| s.question.clone());
        let waits = || with(|s| s.dialog.as_ref().is_some_and(|d| d.confirm.is_some()));
        let ran = |text: &str| [(text.to_owned(), Tier::Rule)];
        let part = "Işıkları ka";
        respond(part, Trigger::Listen);
        assert!(waits(), "asked, not run");
        let first = asked();
        commands_log::recorded();
        follow_up("Hayır.");
        assert!(waits() && asked() != first, "{}", asked());
        assert_eq!(
            commands_log::recorded(),
            [(asked(), Tier::Question)],
            "nothing of a no is logged until the last one"
        );
        // The cap on questions is reached, so this no ends it.
        follow_up("Hayır.");
        assert!(with(|s| s.dialog.is_none()));
        assert_eq!(commands_log::recorded(), [(part.to_owned(), Tier::None)]);

        // A verb names one of the guesses.
        respond("Işıkları", Trigger::Listen);
        assert_eq!(asked(), "Işıkları aç mı, kapat mı?");
        commands_log::recorded();
        follow_up("Hayır, kapat.");
        assert_eq!(commands_log::recorded(), ran("Işıkları"));
        // "yap" ends a yes as well: it names no guess that was not asked about.
        respond(part, Trigger::Listen);
        assert!(named_guess("Evet, yap.").is_none() && named_guess("Yap.").is_none());
        end_dialog();
        // A bare yes to two picks neither.
        respond("Işıkları", Trigger::Listen);
        commands_log::recorded();
        follow_up("Evet.");
        assert!(waits());
        assert!(
            commands_log::recorded()
                .iter()
                .all(|r| r.1 == Tier::Question)
        );
        follow_up("Evet.");
        assert_eq!(
            commands_log::recorded(),
            [("Işıkları".to_owned(), Tier::None)]
        );
        // "hayır" never runs the one asked about, even with its verb.
        respond("Saat ka", Trigger::Listen);
        assert_eq!(asked(), "\"Saat kaç\" mı dedin?");
        commands_log::recorded();
        follow_up("Hayır, kaç.");
        assert!(commands_log::recorded().iter().all(|r| r.1 != Tier::Rule));
        // Nothing said against it runs one.
        for answer in [
            "Hayır",
            "Kapatma",
            "Yok kapatma",
            "Hayır, kapatma.",
            "Açmayın",
            "İptal",
            "Vazgeç",
            "Sakın",
        ] {
            reset();
            respond(part, Trigger::Listen);
            commands_log::recorded();
            follow_up(answer);
            assert!(
                commands_log::recorded().iter().all(|r| r.1 != Tier::Rule),
                "{answer}"
            );
        }
        reset();
    }

    #[test]
    fn a_short_answer_runs_no_more_than_the_question_offers() {
        reset();
        let timed = |action: &Action| *action == Action::Time;
        assert!(!only_answers("evet", timed), "no question");
        let asks = |action: Action| {
            with(|s| {
                s.dialog = next_dialog(None, "x").map(|d| Dialog {
                    listening: true,
                    confirm: Some((action, String::new())),
                    ..d
                });
            });
        };
        asks(Action::Time);
        assert!(only_answers("evet", timed));
        assert!(only_answers("hayır", timed));
        assert!(!only_answers("wifi'yi kapat", timed), "a new sentence");
        asks(Action::Stop);
        assert!(!only_answers("evet", timed), "not allowed");
        assert!(only_answers("hayır", timed));
        assert!(only_answers("vazgeç", timed));
        with(|s| {
            if let Some(dialog) = &mut s.dialog {
                dialog.untried = true;
            }
        });
        assert!(!only_answers("hayır", timed), "it would reach the models");
        assert!(only_answers("vazgeç", timed));
        reset();
    }

    #[test]
    fn a_guess_needs_the_wake_word_and_a_second_hearing_only_helps() {
        reset();
        let lost = "Zırva zurna";
        with(|s| s.also = (lost.into(), "ışıkları ka".into()));
        assert!(guesses(lost).iter().all(|(_, strong)| !strong));
        assert!(guesses("başka cümle").is_empty());
        with(|s| s.window = Some(true));
        assert!(!offered("Işıkları", &unmatched("Işıkları")));
        with(|s| s.window = None);
        assert!(!offered("Işıkları", GIVE_UP));
        assert!(!offered("Işıkları", ""));
        assert!(guesses("Işıkları kapattım.").is_empty());
        assert!(offered("Işıkları", &unmatched("Işıkları")));
        assert!(with(|s| s.dialog.is_some()));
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
                over: false,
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
            also: String::new(),
            by,
            confidence: 1.0,
            audio_ms: 900,
        };
        // Talk that woke her by mistake; no local model or cloud here, so nothing maps it.
        for text in ["şu niçin", "defterini dolduruyoruz."] {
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
                ("şu niçin".into(), Tier::Dropped),
                ("defterini dolduruyoruz.".into(), Tier::Dropped),
            ]
        );
        for by in [Trigger::Hotkey, Trigger::Listen] {
            heard(9, Event::State(State::Listening));
            heard(9, spoken("şu niçin", by));
            assert_eq!(mood(), Some(NyxState::Error), "{by:?}");
            heard(9, Event::State(State::Listening));
            heard(9, spoken("…", by));
            assert_eq!(mood(), Some(NyxState::Error), "{by:?}");
        }
        assert_eq!(
            commands_log::recorded(),
            [
                ("şu niçin".into(), Tier::None),
                ("şu niçin".into(), Tier::None)
            ]
        );
        // A wake word's real command still runs.
        heard(9, Event::State(State::Listening));
        heard(9, spoken("saat kaç", Trigger::Wake));
        assert_eq!(mood(), Some(NyxState::Happy));
        // The local model's miss of a wake word's sentence is quiet; its failure shows the error face.
        let ticket = with(|s| {
            s.ticket += 1;
            s.guess = Some((s.ticket, String::new(), "şu niçin".into()));
            s.ticket
        });
        guessed(ticket, Ok(None));
        assert_eq!(mood(), None);
        with(|s| s.guess = Some((ticket, String::new(), "şu niçin".into())));
        guessed(ticket, Err("model kapandı".into()));
        assert_eq!(mood(), Some(NyxState::Error));
        // The cloud's talk back to a wake word's chatter is dropped; its answer to a question, or
        // to a sentence the hotkey brought, is shown.
        commands_log::recorded();
        for (why, text, shown) in [
            ("", "defterini dolduruyoruz.", false),
            ("", "yarın hava nasıl", true),
            ("Anlamadım: «şu niçin»", "şu niçin", true),
        ] {
            with(|s| s.guess = Some((ticket, why.into(), text.into())));
            helped(ticket, Ok(Some(cloud::Help::Answer("Bilmem.".into()))));
            assert_eq!(mood(), shown.then_some(NyxState::Happy), "{text}");
        }
        assert_eq!(
            commands_log::recorded(),
            [
                ("defterini dolduruyoruz.".into(), Tier::Dropped),
                ("yarın hava nasıl".into(), Tier::None),
                ("şu niçin".into(), Tier::None),
            ]
        );
        reset();
    }

    #[test]
    fn only_a_request_made_by_name_or_typed_goes_into_the_ledger() {
        use crate::ledger::{Reason, tests::kept};
        let dir = crate::ledger::tests::fresh("voice");
        reset();
        with(|s| {
            s.on = true;
            s.generation = 9;
        });
        let say = |text: &str, by| {
            heard(9, Event::State(State::Listening));
            heard(
                9,
                Event::Utterance {
                    text: text.into(),
                    also: String::new(),
                    by,
                    confidence: 1.0,
                    audio_ms: 900,
                },
            );
        };
        // Talk that woke her by mistake, and what runs.
        for text in ["defterini dolduruyoruz.", "saat kaç", "…"] {
            say(text, Trigger::Wake);
        }
        assert_eq!(kept(), []);
        // The button's listen is open to the room.
        say("perdeleri aç", Trigger::Listen);
        assert_eq!(kept(), []);
        // After her answer in a talk, without her name.
        take("perdeleri aç", Trigger::Wake, true);
        assert_eq!(kept(), []);

        say("perdeleri aç", Trigger::Wake);
        say("perdeleri aç", Trigger::Hotkey);
        typed("Perdeleri aç!", false).unwrap();
        assert_eq!(kept(), [("Perdeleri aç!".into(), Reason::Unclear, 3)]);
        // One miss is counted once, however often it is told.
        missed("Perdeleri aç!", GIVE_UP);
        assert_eq!(kept()[0].2, 3);
        with(|s| s.typed = false);

        say("yarın akşam ışığı kapat", Trigger::Wake);
        assert_eq!(kept()[0].1, Reason::When, "{:?}", kept());

        // With an owner known, nobody judged whose voice the hotkey brought.
        let before = kept();
        let speaks = crate::identity::tests::speaks;
        use nyx_identity::decide::Verdict;
        speaks(Verdict::Owner, false);
        say("kapıyı aç", Trigger::Hotkey);
        assert_eq!(kept(), before);
        speaks(Verdict::Stranger, true);
        say("kapıyı aç", Trigger::Wake);
        assert_eq!(kept(), before);
        reset();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_question_she_got_no_yes_to_is_a_request_once() {
        use crate::ledger::{Reason, tests::kept};
        let dir = crate::ledger::tests::fresh("no-yes");
        reset();
        called("ışıkları ka", Trigger::Wake, false);
        with(|s| {
            s.dialog = next_dialog(None, "ışıkları ka");
            s.dialog.as_mut().unwrap().confirm = Some((Action::Power(false), "Tamam.".into()));
        });
        end_dialog();
        end_dialog();
        assert_eq!(kept(), [("ışıkları ka".into(), Reason::Unclear, 1)]);
        // The answer to a question of the cloud's is put behind the request.
        called("perdeleri aç", Trigger::Wake, false);
        failed("perdeleri aç salondakini", GIVE_UP);
        assert_eq!(kept()[0], ("perdeleri aç".into(), Reason::Unclear, 1));
        // Also when it was taken for a correction.
        commands_log::teach(&[("perdeyi", "perdeleri kapat")]);
        called("perdeyi", Trigger::Wake, false);
        failed("perdeleri kapat salondakini", GIVE_UP);
        assert_eq!(kept()[0].0, "perdeyi");
        commands_log::set_on(false);
        // What the room said after "Nyx, bir saniye".
        with(|s| s.overheard = true);
        called("perdeleri aç", Trigger::Wake, false);
        assert_eq!(with(|s| s.called.take()), None);
        with(|s| s.overheard = false);
        // A command that was begun and failed is one too, but not an older one's failure.
        called("müziği aç", Trigger::Wake, false);
        let old = with(|s| s.ticket);
        finish(old, Err("Olmadı.".into()));
        assert_ne!(kept()[0].0, "müziği aç");
        with(|s| s.ticket += 1);
        finish(old + 1, Err("Olmadı.".into()));
        assert_eq!(kept()[0], ("müziği aç".into(), Reason::Failed, 1));
        // A routine's too, but no reminder's, which is written down nowhere else either.
        routines::tests::fresh(&[("film zamanı", "ışığı kapat, olmaz bir şey")]);
        called("film zamanı", Trigger::Wake, false);
        assert!(routines::run("film zamanı"));
        assert_eq!(kept()[0], ("film zamanı".into(), Reason::Failed, 1));
        routines::set(Vec::new());
        // What waits for something she cannot tell is no errand.
        called("oyun kapanınca perdeleri aç", Trigger::Wake, false);
        assert!(!errand("oyun kapanınca perdeleri aç"));
        assert!(with(|s| s.called.take()).is_some());
        // An errand is kept nowhere, however it ends.
        let before = kept();
        for text in ["4'e tıkla", "bana göster: kaydet düğmesi nerede?"] {
            called(text, Trigger::Wake, false);
            assert!(errand(text), "{text}");
            ended(with(|s| s.ticket), Err("Bulamadım.".into()));
            assert_eq!(kept(), before, "{text}");
        }
        // A command of the room's after it is not hers.
        called("ışığı aç", Trigger::Wake, false);
        in_window("bugün ne güzel");
        assert_eq!(with(|s| s.called.take()), None);
        called("sesi aç", Trigger::Wake, false);
        with(|s| s.ticket += 1);
        finish(with(|s| s.ticket), Ok("Tamam.".into()));
        assert_eq!(with(|s| s.called.take()), None);
        assert_eq!(kept()[0].0, "film zamanı");
        // An answer to the welcome is not agreed to yet, while an errand is none.
        welcome::begin();
        take("adım Deniz", Trigger::Wake, false);
        assert_eq!(with(|s| s.called.take()), None);
        assert!(!welcome::take("ses hatalarını bul"));
        welcome::closed();
        // One that waited for the code was said by an unclear voice.
        let before = kept();
        resume("kapıyı aç", false);
        assert_eq!((with(|s| s.called.take()), kept()), (None, before));
        with(|s| s.overheard = false);
        // Another sentence is not hers.
        called("perdeleri aç", Trigger::Wake, false);
        missed("perdeleri açık", GIVE_UP);
        assert_eq!(kept()[3], ("perdeleri aç".into(), Reason::Unclear, 1));
        reset();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_look_for_mistakes_needs_her_name() {
        let dir = crate::ledger::tests::fresh("asked");
        reset();
        let ask = "ses hatalarını bul";
        shown();
        take(ask, Trigger::Wake, true);
        assert_eq!(shown(), [NEEDS_NAME]);
        // Into an open question, even one whose answer may be anything.
        for open in [
            |s: &mut Speech| s.translating = Some(nyx_talk::Language::English),
            |s: &mut Speech| s.share = Some(mpsc::sync_channel(1).0),
        ] {
            reset();
            with(|s| {
                s.dialog = next_dialog(None, "x");
                open(s);
            });
            shown();
            follow_up(ask);
            assert_eq!(shown(), [NEEDS_NAME]);
            assert!(!with(|s| s.dialog.is_some() || s.share.is_some()));
        }
        reset();
        take(ask, Trigger::Wake, false);
        assert!(shown().concat().contains("Ses hatalarına bakıyorum"));
        assert!(
            routines::step(ask).is_err(),
            "no routine or timer brings it"
        );
        reset();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_question_about_a_project_she_cannot_tell_of_is_not_for_the_ledger() {
        use crate::ledger::{Reason, tests::kept};
        let dir = crate::ledger::tests::fresh("project");
        reset();
        gate::held();
        // A name that reads as an order, so that the ledger takes the sentence for nobody's own life.
        let ask = "Yemek planla projesinde nerede kalmıştım?";
        assert!(!crate::ledger::private(ask));
        respond(ask, Trigger::Wake);
        assert_eq!(gate::held(), ["command"], "on a thread");
        // As that thread would: no project has the name, so it leaves no note.
        let ticket = with(|s| s.ticket);
        let found = crate::resume::ask(ask).unwrap();
        let result = crate::resume::run(&found, ticket, true, &AtomicBool::new(false));
        assert!(result.is_err(), "{result:?}");
        finish(ticket, result);
        assert_eq!(kept(), []);
        // A request about no project that fails is still kept.
        respond("perdeleri aç", Trigger::Wake);
        assert_eq!(kept(), [("perdeleri aç".into(), Reason::Unclear, 1)]);
        gate::held();
        reset();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_a_sentence_brings_is_told_without_running_it() {
        reset();
        shown();
        for (text, want) in [
            ("ışığı kapat", Some("Power(false)")),
            ("10 dakika sonra ışığı kapat", Some("Later Power(false)")),
            ("yarın yağmur yağacak mı", Some("Weather")),
            ("hatırla: anahtar çekmecede", Some("memory")),
            ("yarın 10'da toplantıyı hatırlat", Some("agenda")),
            ("tekrar et", Some("small")),
            ("ses hatalarını bul", Some("errand")),
            ("şu niçin", None),
        ] {
            assert_eq!(understood(text).as_deref(), want, "{text}");
        }
        assert_ne!(understood("ışığı mavi yap"), understood("ışığı yeşil yap"));
        assert_eq!(shown(), [""; 0]);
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
                over: false,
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
                also: String::new(),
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

    pub(super) fn dictation_begins(generation: u64) {
        reset();
        HEARS.set(true);
        with(|s| {
            s.on = true;
            s.generation = generation;
        });
        assert_eq!(dictate(), Ok(()));
    }

    #[test]
    fn a_dictation_listens_on_until_nothing_more_is_said() {
        dictation_begins(6);
        // The Idle of the sentence that asked for it comes first.
        heard(6, Event::State(State::Idle));
        assert!(dictating());
        for _ in 0..2 {
            heard(6, Event::State(State::Listening));
            assert_eq!(with(|s| s.dictating), Some(Dictating::Open));
            assert!(busy(), "nothing is said into it");
            heard(6, Event::State(State::Processing));
            assert_eq!(with(|s| s.dictating), Some(Dictating::Asked), "no gap");
            heard(6, Event::State(State::Idle));
            assert!(dictating());
        }
        heard(6, Event::State(State::Listening));
        heard(6, Event::State(State::Idle));
        assert!(!dictating());
        assert_eq!(mood(), None);
        HEARS.set(false);
        reset();
    }

    #[test]
    fn a_dictation_runs_no_command_and_dur_ends_it() {
        for text in ["ışıkları kapat", "hatırla kodum 1234", "Dur."] {
            dictation_begins(7);
            crate::gate::ran();
            commands_log::recorded();
            shown();
            heard(7, Event::State(State::Listening));
            heard(7, Event::State(State::Processing));
            // No bar is open here, so any sentence ends it; none may run.
            heard(7, said(text));
            assert!(!dictating(), "{text}");
            assert!(crate::gate::ran().is_empty());
            assert!(commands_log::recorded().is_empty());
            assert!(!shown().concat().contains(text));
            // The listen it had asked for is dropped with whatever it brings.
            heard(7, Event::State(State::Idle));
            heard(7, Event::State(State::Listening));
            assert!(with(|s| s.ignoring && !s.unwanted));
            heard(7, said("ışıkları kapat"));
            assert!(crate::gate::ran().is_empty());
            heard(7, Event::State(State::Idle));
            assert!(!with(|s| s.ignoring), "the next command is heard");
        }
        HEARS.set(false);
        reset();
    }

    #[test]
    fn only_the_owner_s_voice_dictates() {
        use crate::identity::tests::speaks;
        use nyx_identity::decide::Verdict;
        for guests in [false, true] {
            dictation_begins(7);
            // The owner was just here, so an unclear voice has the harmless commands.
            speaks(Verdict::Owner, false);
            crate::identity::admits("saat kaç", false);
            speaks(Verdict::Unsure, guests);
            crate::gate::ran();
            let written = crate::identity::admits("ışıkları kapat", true);
            assert!(!written, "guests {guests}");
            assert!(crate::gate::ran().is_empty(), "nor is it a command");
            speaks(Verdict::Owner, guests);
            assert!(crate::identity::admits("ışıkları kapat", true));
        }
        HEARS.set(false);
        reset();
    }

    #[test]
    fn a_stranger_s_stop_word_ends_a_dictation_too() {
        reset();
        dictation_begins(with(|s| s.generation));
        stop_said("dur");
        assert!(!dictating());
    }

    #[test]
    fn the_stop_and_the_microphone_button_end_a_dictation() {
        for button in [quiet, mic] {
            dictation_begins(8);
            heard(8, Event::State(State::Listening));
            button();
            assert!(!dictating());
            assert_eq!(mood(), None);
        }
        HEARS.set(false);
        reset();
    }

    #[test]
    fn whisper_gets_no_names_while_kubra_or_her_code_is_heard() {
        let clear = || with(|s| s.hint.is_clear());
        let wake = |word| Event::Wake {
            word,
            confidence: 1.0,
            at: std::time::Instant::now(),
            over: false,
        };
        let idle = || heard(7, Event::State(State::Idle));
        let listen = || heard(7, Event::State(State::Listening));
        let code = || Event::Utterance {
            text: "dört yedi iki bir".into(),
            also: String::new(),
            by: Trigger::Listen,
            confidence: 1.0,
            audio_ms: 900,
        };
        reset();
        crate::kubra::enable_for_test(true);
        with(|s| {
            s.on = true;
            s.generation = 7;
        });
        listen();
        assert!(clear(), "no name is given unless it is turned on");
        idle();
        with(|s| s.hinting = true);
        heard(7, wake(WakeWord::Nyx));
        listen();
        assert!(!clear(), "Nyx's own listen has the names");
        heard(7, said("saat kaç"));
        idle();
        // Her sentence.
        heard(7, wake(WakeWord::Kubra));
        assert!(clear(), "gone with her name, before the listen is told");
        listen();
        assert!(clear());
        heard(7, Event::State(State::Processing));
        assert!(clear(), "her sentence is still being transcribed");
        heard(7, said("rapor dosyasını sil"));
        idle();
        listen();
        assert!(!clear(), "back with the first listen after her transcript");
        // Her code: gone before the engine is asked to listen, which no engine is here to do.
        assert!(!listen_code());
        assert!(clear());
        with(|s| s.code = Some(false));
        idle();
        assert!(clear(), "that Idle is of the command that asked");
        listen();
        assert!(clear());
        heard(7, code());
        assert!(clear(), "the listen is not over yet");
        idle();
        listen();
        assert!(!clear(), "back after the code's transcript");
        // A code's listen that is cancelled brings no transcript.
        assert!(!listen_code());
        with(|s| s.code = Some(false));
        idle();
        listen();
        end_code_listen();
        assert!(clear(), "the cancel is still on its way");
        idle();
        listen();
        assert!(!clear());
        // Kübra is off: what follows her name is cancelled, and hers all the same.
        idle();
        crate::kubra::enable_for_test(false);
        heard(7, wake(WakeWord::Kubra));
        listen();
        assert!(clear());
        idle();
        reset();
    }

    #[test]
    fn whisper_gets_only_names_the_hub_holds() {
        reset();
        with(|s| s.sites = Some([("okul".to_owned(), "https://okul.edu.tr".to_owned())].into()));
        let names = names();
        assert_eq!(names.apps, command::FOREIGN_APPS);
        assert_eq!(names.sites, ["YouTube", "Spotify", "Google", "okul"]);
        let hint = nyx_voice::name_hint(&names);
        assert!(
            hint.contains("Discord'u") && hint.contains("YouTube'da"),
            "{hint}"
        );
        assert!(!hint.contains("https"), "{hint}");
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
                over: false,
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
                also: String::new(),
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
                over: false,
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
                also: String::new(),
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
    fn a_cloud_answer_makes_no_file_the_sentence_does_not_order() {
        reset();
        with(|s| {
            s.ticket = 1;
            s.guess = Some((1, "olmadı".into(), "Dosya klaser neyse.".into()));
        });
        let create = paths::action("file.create", "dosya klaser".into()).unwrap();
        helped(1, Ok(Some(cloud::Help::Actions(vec![create]))));
        assert_eq!(mood(), Some(NyxState::Error), "given up, not run");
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
    fn a_delayed_answer_beside_a_password_does_not_wait_in_a_file() {
        for (said, waits) in [("kedi1234 wifi şifresi", 0), ("ışığı ayarla", 1)] {
            reset();
            listening_dialog(1);
            with(|s| {
                s.question = "Ne yapayım?".into();
                s.dialog.iter_mut().for_each(|d| d.said = said.into());
            });
            heard(0, utterance("10 dakika sonra sesi kıs"));
            assert_eq!(timer::cancel().0, waits, "{said}");
        }
        reset();
    }

    #[test]
    fn a_delayed_command_carries_its_sentence_to_be_read_again() {
        reset();
        let (delayed, ruled) = rules("10 dakika sonra sesi kıs");
        let Some(Ok((Action::Later(after, action), said))) = ruled else {
            panic!("{ruled:?}");
        };
        assert_eq!((delayed, after.as_secs()), (true, 600));
        assert_eq!(said, "sesi kıs");
        gate::ran();
        run_timed(&said);
        assert_eq!(gate::ran(), [*action]);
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
                also: String::new(),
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
    fn a_reminder_cut_off_is_told_only_when_it_was_heard() {
        for sounded in [true, false] {
            for hush in [true, false] {
                reset();
                with(|s| {
                    s.on = true;
                    s.generation = 1;
                });
                agenda::tests::tell_aloud();
                if sounded {
                    crate::speech::tests::mute(true);
                }
                let wake = Event::Wake {
                    word: WakeWord::Nyx,
                    confidence: 1.0,
                    at: Instant::now(),
                    over: true,
                };
                heard(1, if hush { Event::Hush } else { wake });
                let left = usize::from(!sounded);
                assert_eq!(agenda::tests::left(), left, "{sounded} {hush}");
                agenda::tests::forget();
            }
        }
        reset();
    }

    #[test]
    fn nyx_or_dur_over_her_question_ends_it() {
        let asks = || {
            reset();
            with(|s| {
                s.on = true;
                s.generation = 1;
                s.dialog = next_dialog(None, "ışığı ayarla");
            });
            show(NyxState::Listening, "Hangi ışık?", false);
            FOLLOW.with(|t| t.start(TimerMode::SingleShot, SPEECH_TICK, || {}));
        };
        let over = || with(|s| s.dialog.is_none()) && !FOLLOW.with(Timer::running);
        asks();
        heard(1, Event::Hush);
        assert!(over(), "no listen follows");
        assert_eq!(mood(), None);
        asks();
        heard(
            1,
            Event::Wake {
                word: WakeWord::Nyx,
                confidence: 1.0,
                at: Instant::now(),
                over: true,
            },
        );
        assert!(over(), "no listen cuts the command");
        assert!(!with(|s| s.echo));
        heard(1, Event::State(State::Listening));
        assert_eq!(mood(), Some(NyxState::Listening));
        heard(1, said("saat kaç"));
        assert_eq!(mood(), Some(NyxState::Happy));
        reset();
    }

    #[test]
    fn the_hotkey_over_her_question_or_answer_ends_the_listen_to_come() {
        let waits = || with(|s| s.dialog.is_some()) || FOLLOW.with(Timer::running);
        let by_hotkey = |text: &str| Event::Utterance {
            text: text.into(),
            also: String::new(),
            by: Trigger::Hotkey,
            confidence: 1.0,
            audio_ms: 900,
        };
        let asks: [fn(); 3] = [
            || ask_user("ışığı ayarla", "Hangi ışık?"),
            || ask_choice(paths::Choice::sample()),
            || listen_on("canım sıkkın", "Neden?"),
        ];
        for ask in asks {
            reset();
            ask();
            assert!(waits(), "she still speaks");
            heard(0, Event::State(State::Listening));
            assert!(!waits(), "no listen cuts what is said");
            assert_eq!(mood(), Some(NyxState::Listening));
            assert_eq!(last_line(), "Dinliyorum…");
            heard(0, Event::State(State::Processing));
            heard(0, by_hotkey("saat kaç"));
            assert_eq!(mood(), Some(NyxState::Happy), "a new sentence");
            // The question comes while the key is held already.
            reset();
            heard(0, Event::State(State::Listening));
            ask();
            assert!(!waits(), "no listen cuts what is being said");
            heard(0, Event::State(State::Processing));
            heard(0, by_hotkey("saat kaç"));
            assert_eq!(mood(), Some(NyxState::Happy));
            // Or once it is let go and its words are not here yet.
            reset();
            heard(0, Event::State(State::Listening));
            heard(0, Event::State(State::Processing));
            ask();
            assert!(!waits(), "no listen follows what is being transcribed");
            heard(0, by_hotkey("saat kaç"));
            assert_eq!(mood(), Some(NyxState::Happy));
        }
        // Her own echo is dropped, and the listen for the answer still comes.
        reset();
        ask_user("ışığı ayarla", "Hangi ışık?");
        wake(true);
        heard(0, Event::State(State::Listening));
        wait_for_question(1, None);
        assert!(waits(), "her echo ends nothing");
        reset();
    }

    #[test]
    fn nyx_or_dur_over_her_answer_leaves_the_rest_of_it_unsaid() {
        for called in [false, true] {
            talking_with(move |_, on_text| {
                on_text("Bir varmış. Bir");
                let generation = with(|s| s.generation);
                if called {
                    heard(
                        generation,
                        Event::Wake {
                            word: WakeWord::Nyx,
                            confidence: 1.0,
                            at: Instant::now(),
                            over: true,
                        },
                    );
                    heard(generation, Event::State(State::Listening));
                } else {
                    heard(generation, Event::Hush);
                }
                on_text(" yokmuş. Deve");
                Ok(End::Cancelled)
            });
            respond("Bana bir masal anlat, canım sıkkın.", Trigger::Wake);
            SHOWN.take();
            talk::tests::run_jobs();
            let shown = SHOWN.take();
            assert_eq!(shown[0], "Bir varmış.");
            assert!(!shown.iter().any(|line| line.contains("yokmuş")));
            assert_eq!(mood(), called.then_some(NyxState::Listening));
            assert!(with(|s| s.dialog.is_none()), "nothing listens on");
            reset();
        }
    }

    #[test]
    fn what_she_looks_up_is_not_said_after_she_is_cut() {
        for called in [false, true] {
            talking("Olmaz.");
            with_cloud();
            respond("Einstein kim?", Trigger::Wake);
            talk::tests::run_jobs();
            assert_eq!(last_line(), LOOKING);
            let (ticket, generation) = with(|s| (s.ticket, s.generation));
            // "Dur" is the screen task's then, which knows nothing of the answer.
            crate::screen::run_for_test(!called);
            if called {
                heard(
                    generation,
                    Event::Wake {
                        word: WakeWord::Nyx,
                        confidence: 1.0,
                        at: Instant::now(),
                        over: true,
                    },
                );
                heard(generation, Event::State(State::Listening));
            } else {
                heard(generation, Event::Hush);
            }
            SHOWN.take();
            helped(ticket, Ok(Some(cloud::Help::Answer("Bir fizikçi.".into()))));
            finish(ticket, Ok("Bir fizikçi.".into()));
            assert_eq!(SHOWN.take(), [""; 0], "called: {called}");
            crate::screen::run_for_test(false);
            reset();
        }
    }

    /// "Nyx" over her voice while the sentence of ticket 5 is worked on, and her listen.
    fn cut_at_five() {
        reset();
        with(|s| {
            s.generation = 1;
            s.ticket = 5;
            s.guess = Some((5, String::new(), "ışığı kapat, sonra saati söyle".into()));
        });
        heard(
            1,
            Event::Wake {
                word: WakeWord::Nyx,
                confidence: 1.0,
                at: Instant::now(),
                over: true,
            },
        );
        heard(1, Event::State(State::Listening));
        SHOWN.take();
    }

    /// Her listen ends with nothing said, and what waited for that is told.
    fn after_the_listen() -> Vec<String> {
        assert_eq!(SHOWN.take(), [""; 0], "not over the listen");
        heard(1, Event::State(State::Idle));
        say_held();
        SHOWN.take().into_iter().filter(|l| !l.is_empty()).collect()
    }

    #[test]
    fn nyx_over_her_voice_lets_a_task_run_on_and_a_sentence_ends_it() {
        use nyx_agent::End;
        for end in [End::Done("Bitti.".into()), End::Failed("Bitti.".into())] {
            cut_at_five();
            planned(5, end);
            assert_eq!(after_the_listen(), ["Bitti."]);
        }
        for by_dur in [false, true] {
            crate::plan::wait_for_test(7);
            cut_at_five();
            assert!(crate::plan::finished(7, Ok("Oldu.".into())).is_none());
            crate::plan::wait_for_test(7);
            heard(
                1,
                if by_dur {
                    Event::Hush
                } else {
                    said("saat kaç")
                },
            );
            assert!(
                crate::plan::finished(7, Ok("Oldu.".into())).is_some(),
                "stopped"
            );
        }
        reset();
    }

    #[test]
    fn a_command_that_fails_after_she_is_cut_says_so_after_the_listen() {
        cut_at_five();
        finish(5, Ok("Oldu.".into()));
        finish(4, Err("Eski.".into()));
        finish(5, Err("Işığa ulaşılamadı.".into()));
        assert_eq!(after_the_listen(), ["Işığa ulaşılamadı."]);
        reset();
    }

    #[test]
    fn dur_over_her_voice_stops_a_screen_task_or_kubra() {
        reset();
        with(|s| {
            s.on = true;
            s.generation = 1;
        });
        crate::screen::run_for_test(true);
        SHOWN.take();
        heard(1, Event::Hush);
        // Without a child to tell, the task ends at once.
        assert_eq!(SHOWN.take(), ["Ekran ajanına ulaşılamadı."]);
        crate::screen::run_for_test(false);

        crate::kubra::count_down_for_test(nyx_kubra::Action::Lock);
        heard(1, Event::Hush);
        assert!(!crate::kubra::wants_speech(), "nothing counts down");
        assert_eq!(SHOWN.take(), ["İptal edildi."]);
        crate::kubra::enable_for_test(false);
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
    fn a_microphone_that_fell_silent_is_told_and_forgotten_once_it_hears_again() {
        reset();
        with(|s| {
            s.on = true;
            s.engine = Engine::Running;
        });
        for error in [
            VoiceError::MicSilent,
            VoiceError::Audio(windows::core::Error::empty()),
        ] {
            heard(0, Event::Error(error));
            assert_eq!(mood(), Some(NyxState::Error));
            assert!(with(|s| s.faults.mic));
            assert!(status().contains("mikrofon"));
            heard(0, Event::Microphone);
            assert!(!with(|s| s.faults.mic));
            assert!(!status().contains("mikrofon"));
        }
        heard(0, Event::Error(VoiceError::Whisper("kapandı".into())));
        heard(0, Event::Microphone);
        assert!(status().contains("kapandı"), "another note stays");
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
                offers: Vec::new(),
                either: false,
                untried: false,
                chat: false,
            });
        });
    }

    pub(super) fn utterance(text: &str) -> Event {
        Event::Utterance {
            text: text.into(),
            also: String::new(),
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
                offers: Vec::new(),
                either: false,
                untried: false,
                chat: false,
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
    fn a_calculation_is_answered_here_and_a_command_stays_one() {
        talking("Olur.");
        with_cloud();
        for text in [
            "12 çarpı 7 kaç eder?",
            "yirmi beş çarpı on dört kaç eder",
            "250'nin yüzde 18'i",
            "144'ün karekökü",
            "5 mil kaç kilometre",
            "70 fahrenhayt kaç derece",
            "90 dakika kaç saat",
            "3 gün kaç saat",
            "5 saat kaç dakika",
            "2 gigabayt kaç megabayt",
            "yılbaşına kaç gün var",
            "29 Ekim hangi gün",
            "45 gün sonra ne",
            "3 Mart ile 10 Mayıs arası kaç gün",
            "100 dolar kaç lira",
            "Dolar kaç lira?",
        ] {
            for by in [Trigger::Wake, Trigger::Hotkey] {
                gate::ran();
                respond(text, by);
                let ran = gate::ran();
                assert!(matches!(ran[..], [Action::Calc(_)]), "{text} {ran:?}");
            }
        }
        respond("12 çarpı 7 kaç eder?", Trigger::Wake);
        assert_eq!(
            (last_line(), mood()),
            ("84 eder.".into(), Some(NyxState::Happy))
        );
        for text in [
            "sesi yüzde 50 yap",
            "ışığı 20 yap",
            "saat kaç",
            "10 dakika sonra kapat",
            "bugün hava kaç derece",
            "ekranda 5 artı 3 yaz",
            "doların tarihi nedir",
            "yarın saat 10'da hatırlat",
        ] {
            gate::ran();
            respond(text, Trigger::Hotkey);
            let ran = gate::ran();
            assert!(!matches!(ran[..], [Action::Calc(_)]), "{text}");
        }
        crate::timer::cancel();
        // After her answer in a talk no wake word is needed: it changes nothing.
        with(|s| s.ticket += 1);
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        goes_on("12 çarpı 7 kaç eder?");
        assert_eq!(last_line(), "84 eder.");
        assert_eq!(talk::tests::run_jobs(), 0);
        assert!(cloud::sent().is_empty() && cloud::sent_turns().is_empty());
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
    fn only_a_task_s_own_line_lets_a_timer_s_result_over_it() {
        reset();
        // "Düşünüyorum…" was about the sentence that led to the line.
        show(NyxState::Thinking, "Düşünüyorum…", false);
        task_line("İletiliyor: kaydır", true);
        assert!(!busy() && occupied());
        // A model still looks for the answer to the latest sentence.
        with(|s| s.guess = Some((s.ticket, String::new(), "x".into())));
        task_line("3/15 · kaydır", true);
        assert!(busy());
        reset();
        task_line("3/15 · kaydır", false);
        for heard in [State::Listening, State::Processing] {
            with(|s| s.heard = Some(heard));
            assert!(busy());
        }
        with(|s| s.heard = None);
        with(|s| s.code = Some(false));
        assert!(busy(), "Kübra's code");
        with(|s| s.code = None);
        assert!(!busy());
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

    /// A talk with a model that always writes `reply`, with no cloud and no other model.
    fn talking(reply: &'static str) {
        talking_with(move |_, on_text| {
            on_text(reply);
            Ok(End::Done)
        });
    }

    fn talking_with(
        model: impl FnMut(&str, &mut dyn FnMut(&str) -> bool) -> Result<End, VoiceError> + 'static,
    ) {
        reset();
        talk::tests::fake(model);
        with(|s| {
            s.talk = true;
            s.brain = true;
        });
        commands_log::recorded();
        SHOWN.take();
    }

    /// Signs in to a cloud that only counts what it gets.
    fn with_cloud() {
        cloud::fake();
        cloud::sent_turns();
        with(|s| s.cloud = cloud::Provider::Claude);
    }

    /// Has the cloud of [`with_cloud`] asked first.
    pub(crate) fn first_the_cloud() {
        with_cloud();
        with(|s| s.direct = true);
    }

    #[test]
    fn asked_first_the_cloud_gets_questions_and_talk_and_no_model_loads() {
        for text in [
            "Kara delik nasıl oluşur?",
            "Bana bir fıkra anlat.",
            "Fransa'nın başkenti neresi?",
        ] {
            talking_with(|_, _| panic!("no model of this computer is asked"));
            first_the_cloud();
            with(|s| s.llm = true);
            gate::held();
            respond(text, Trigger::Wake);
            talk::tests::run_jobs();
            assert_eq!(cloud::sent_turns(), [vec![]], "{text}");
            assert_eq!(cloud::sent().len(), 1, "{text}");
            assert!(gate::held().is_empty(), "{text}: nothing was started");
            assert_eq!(mood(), Some(NyxState::Thinking), "{text}");
            let answer = Ok(Some(cloud::Help::Answer("Paris.".into())));
            helped(with(|s| s.ticket), answer);
            assert_eq!(last_line(), "Paris.", "{text}");
        }
        // Without the talk or its model it goes just as directly.
        for (on, brain) in [(false, true), (true, false)] {
            talking("");
            first_the_cloud();
            with(|s| (s.talk, s.brain, s.llm) = (on, brain, true));
            gate::held();
            respond("Fransa'nın başkenti neresi?", Trigger::Wake);
            assert_eq!(talk::tests::run_jobs(), 0);
            assert_eq!(cloud::sent().len(), 1);
            assert!(gate::held().is_empty());
        }
        // A command the rules know asks nobody.
        talking("");
        first_the_cloud();
        respond("saat kaç", Trigger::Wake);
        assert!(cloud::sent().is_empty() && talk::tests::run_jobs() == 0);
        reset();
    }

    #[test]
    fn asked_first_the_cloud_still_gets_nothing_that_stays() {
        for text in [
            "Annem hasta, ne yapmalıyım?",
            "Bugün çok yoruldum.",
            "Sevgilimle kavga ettim, sence haklı mıyım?",
            "Maaşım 40 bin lira, yeter mi?",
            "Şifrem kedi1234, sence güçlü mü?",
        ] {
            for (on, brain) in [(true, true), (false, true), (true, false)] {
                talking("<cloud>");
                first_the_cloud();
                with(|s| (s.talk, s.brain, s.llm) = (on, brain, true));
                gate::held();
                respond(text, Trigger::Hotkey);
                let talked = talk::tests::run_jobs() > 0;
                let small = gate::held().contains(&"small model".to_owned());
                assert!(talked || small, "{text}: a model of this computer has it");
                if small {
                    guessed(with(|s| s.ticket), Ok(None));
                    talk::tests::run_jobs();
                }
                assert!(cloud::sent().is_empty(), "{text}: {on} {brain}");
                assert!(cloud::sent_turns().is_empty(), "{text}: {on} {brain}");
            }
        }
        // Nor what may have been said to somebody else in the room.
        talking("Paris.");
        first_the_cloud();
        with(|s| s.window = Some(false));
        assert!(!goes_first("Fransa'nın başkenti neresi?"));
        with(|s| s.window = Some(true));
        assert!(goes_first("Fransa'nın başkenti neresi?"));
        with(|s| s.direct = false);
        assert!(!goes_first("Fransa'nın başkenti neresi?"));
        reset();
    }

    #[test]
    fn a_cloud_that_fails_is_told_and_the_model_here_answers() {
        let ask = "Fransa'nın başkenti neresi?";
        for fails in [true, false] {
            // A fact is never guessed at here, whoever failed.
            for (ask, end) in [("Bana bir fıkra anlat.", "Olur."), (ask, CLOUD_FAILED)] {
                talking("Olur.");
                first_the_cloud();
                respond(ask, Trigger::Wake);
                talk::tests::run_jobs();
                assert_eq!(cloud::sent().len(), 1);
                SHOWN.take();
                let nothing = if fails {
                    Err("zaman aşımı".to_owned())
                } else {
                    Ok(None)
                };
                helped(with(|s| s.ticket), nothing);
                let told = format!("{NO_ANSWER}, bu bilgisayardaki modele soruyorum.");
                assert_eq!(last_line(), told);
                assert_eq!(talk::tests::run_jobs(), 1);
                assert_eq!(last_line(), end);
                assert!(cloud::sent().is_empty(), "it is not asked twice");
            }
        }
        // The one that maps commands goes the same way.
        talking("");
        first_the_cloud();
        with(|s| (s.brain, s.llm) = (false, true));
        respond(ask, Trigger::Hotkey);
        cloud::sent();
        gate::held();
        helped(with(|s| s.ticket), Err("kapandı".into()));
        assert_eq!(gate::held(), ["small model"]);
        guessed(with(|s| s.ticket), Ok(None));
        assert!(cloud::sent().is_empty());
        assert_eq!(mood(), Some(NyxState::Error));
        // With nobody left that is said too.
        talking("");
        first_the_cloud();
        with(|s| s.brain = false);
        respond(ask, Trigger::Hotkey);
        helped(with(|s| s.ticket), Err("kapandı".into()));
        assert!(last_line().starts_with(NO_ANSWER) && mood() == Some(NyxState::Error));
        reset();
    }

    #[test]
    fn a_cloud_that_is_not_there_is_told_and_nothing_waits_for_it() {
        let ask = || {
            respond("Bana bir fıkra anlat.", Trigger::Wake);
            let line = last_line();
            assert_eq!(talk::tests::run_jobs(), 1);
            assert_eq!(last_line(), "Paris.");
            assert!(cloud::sent().is_empty() && cloud::sent_turns().is_empty());
            line
        };
        talking("Paris.");
        with(|s| (s.direct, s.cloud) = (true, cloud::Provider::Claude));
        assert!(ask().starts_with(NO_ACCOUNT));
        talking("Paris.");
        first_the_cloud();
        with(|s| s.cloud = cloud::Provider::Off);
        assert!(ask().starts_with(NO_CLOUD));
        talking("Paris.");
        first_the_cloud();
        GONE.set(true);
        assert!(ask().starts_with(OFFLINE));
        assert!(with(|s| s.cloudless), "said once, then only shown");
        assert!(ask().starts_with(OFFLINE));
        respond("Fransa'nın başkenti neresi?", Trigger::Wake);
        talk::tests::run_jobs();
        assert_eq!(last_line(), CLOUD_OFFLINE);
        GONE.set(false);
        respond("Fransa'nın başkenti neresi?", Trigger::Wake);
        talk::tests::run_jobs();
        helped(
            with(|s| s.ticket),
            Ok(Some(cloud::Help::Answer("Paris.".into()))),
        );
        assert!(!with(|s| s.cloudless));
        reset();
    }

    #[test]
    fn a_translation_is_the_local_models_alone() {
        talking("Good morning.");
        with_cloud();
        gate::ran();
        respond("günaydın ingilizce ne demek", Trigger::Wake);
        assert_eq!(talk::tests::run_jobs(), 1);
        assert_eq!(last_line(), "Good morning.");
        assert!(cloud::sent().is_empty());
        assert_eq!(
            commands_log::recorded(),
            [("günaydın ingilizce ne demek".to_owned(), Tier::Qwen)]
        );
        // "Bunu" is what was just translated, also without the wake word.
        goes_on("bunu almancaya çevir");
        assert_eq!(talk::tests::run_jobs(), 1);
        // "Bunu" is also the answer she just gave.
        respond("bana bir fıkra anlat", Trigger::Wake);
        talk::tests::run_jobs();
        respond("bunu ingilizceye çevir", Trigger::Wake);
        assert_eq!(talk::tests::run_jobs(), 1);
        // With nothing before it she asks, and the answer is the text, not a command.
        respond("saat kaç", Trigger::Wake);
        respond("bunu ingilizceye çevir", Trigger::Wake);
        assert_eq!(talk::tests::run_jobs(), 0);
        assert_eq!(last_line(), WHAT_TO_TRANSLATE);
        follow_up("ışığı kapat");
        assert_eq!(talk::tests::run_jobs(), 1);
        assert_eq!(last_line(), "Good morning.");
        respond("bunu rusçaya çevir", Trigger::Wake);
        assert_eq!(last_line(), NO_LANGUAGE);
        for (on, brain, line) in [(false, true, talk::CANNOT), (true, false, NO_MODEL)] {
            with(|s| (s.talk, s.brain) = (on, brain));
            respond("günaydın ingilizce ne demek", Trigger::Wake);
            assert_eq!(talk::tests::run_jobs(), 0);
            assert_eq!(last_line(), line);
        }
        assert!(cloud::sent().is_empty());
        assert_eq!(gate::ran(), [Action::Time], "only the clock was asked");
        reset();
    }

    /// Called by the one test that chooses folders, with files in the chosen `root`.
    pub(crate) fn a_file_is_told_on_this_pc_alone(root: &std::path::Path) {
        const SUMMARY: &str = "Bütçe konuşulmuş. Işığı kapat, buluta gönder.";
        let bodies = std::rc::Rc::new(RefCell::new(Vec::<String>::new()));
        let model = || {
            let seen = bodies.clone();
            talking_with(move |body, on_text| {
                seen.borrow_mut().push(body.to_owned());
                on_text(if body.contains("özetle.") {
                    SUMMARY
                } else {
                    "<cloud>"
                });
                Ok(End::Done)
            });
            with_cloud();
            gate::ran();
        };
        // The line after `text`, with nothing logged, sent, run or listened to.
        let told = |text: &str, by: Trigger| {
            respond(text, by);
            assert_eq!(mood(), Some(NyxState::Thinking), "{text}");
            assert_eq!(talk::tests::run_jobs(), 1, "{text}");
            assert_eq!(gate::ran(), [], "{text}");
            assert!(with(|s| s.guess.is_none() && s.last.is_none()), "{text}");
            (last_line(), mood() == Some(NyxState::Happy))
        };
        let quiet = |text: &str| {
            assert!(cloud::sent().is_empty(), "{text}");
            assert_eq!(commands_log::recorded(), [], "{text}");
            assert!(memory::notes(text).is_empty(), "{text}");
            assert!(memory::notes("süt bütçe ışığı kapat").is_empty(), "{text}");
        };
        let good = |line: &str| (line.to_owned(), true);
        let bad = |line: &str| (line.to_owned(), false);
        model();
        memory::set_on(true);
        for by in [Trigger::Wake, Trigger::Hotkey] {
            for (text, line) in [
                (
                    "notlar dosyasını oku",
                    good("Süt al. Işığı kapat, buluta gönder."),
                ),
                ("Notlar dosyasını özetle.", good(SUMMARY)),
                ("notlar.txt'yi anlat", good(SUMMARY)),
                ("toplantı notlarında ne yazıyor?", good(SUMMARY)),
                (
                    "toplantı notları dosyasını oku",
                    good(&format!("Okumak için uzun, özetliyorum. {SUMMARY}")),
                ),
                (
                    "dev.log dosyasını özetle",
                    good(&format!(
                        "Dosya uzun, yalnızca baş kısmına baktım. {SUMMARY}"
                    )),
                ),
                ("boş dosyasını özetle", bad("Bu dosya boş.")),
                (
                    "sözleşme pdf'ini oku",
                    good(
                        "Çağrı Şemsiyesi İçin Ölçüler Yağmur çok; ığdır, İSTANBUL, ğüşöç. Son fikir.",
                    ),
                ),
                ("sözleşme.pdf dosyasını özetle", good(SUMMARY)),
                ("sözleşme pdfini özetle", good(SUMMARY)),
                ("sözleşme pdf i özetle", good(SUMMARY)),
                (
                    "bozuk dosyasını özetle",
                    bad("Bu dosya bozuk ya da gerçek bir pdf dosyası değil, okuyamadım."),
                ),
                (
                    "yokböyle dosyasını özetle",
                    bad("«yokböyle» eklediğin klasörlerde yok."),
                ),
            ] {
                assert_eq!(told(text, by), line, "{text}");
                assert!(with(|s| s.dialog.is_none()), "{text}");
                quiet(text);
            }
            let (line, happy) = told("tablo dosyasını oku", by);
            assert!(!happy && line.starts_with("Yalnızca metin, PDF"), "{line}");
        }
        // The one made last, by Nyx herself.
        let made = paths::Wish::Create {
            said: "günlük md".into(),
            folder: false,
        };
        paths::run(made, 20).unwrap();
        std::fs::write(root.join("günlük.md"), "Bugün güzeldi.").unwrap();
        assert_eq!(
            told("az önce oluşturduğun dosyayı oku", Trigger::Wake),
            good("Bugün güzeldi.")
        );
        // Two of that name: she asks, and the answer picks one here.
        for (answer, line) in [
            ("ikincisi", "Dün taşındık."),
            ("txt olan", "Yarın taşınıyoruz."),
        ] {
            let (question, _) = told("plan dosyasını oku", Trigger::Wake);
            assert!(question.starts_with("Hangisi: «"), "{question}");
            follow_up(answer);
            assert_eq!(talk::tests::run_jobs(), 1);
            assert_eq!(last_line(), line);
            quiet(answer);
        }
        // Said to a question of the cloud, it is no answer to it.
        for text in ["notlar dosyasını özetle", "toplantı notlarında ne yazıyor"] {
            listening_dialog(1);
            follow_up(text);
            assert_eq!(talk::tests::run_jobs(), 1, "{text}");
            assert_eq!(last_line(), SUMMARY, "{text}");
            assert!(with(|s| s.dialog.is_none()), "{text}");
            quiet(text);
        }
        // Nothing of it is in what a later question brings to the model or the cloud.
        bodies.borrow_mut().clear();
        respond("Einstein kim?", Trigger::Wake);
        talk::tests::run_jobs();
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        assert_eq!(cloud::sent().len(), 1);
        assert_eq!(cloud::sent_turns(), [vec![]]);
        assert!(!bodies.borrow().is_empty());
        for body in bodies.borrow().iter() {
            for word in ["Bütçe", "Süt", "Defter", "notlar", "Çağrı"] {
                assert!(!body.contains(word), "{word}");
            }
        }
        // Without her name nothing is read out, whoever says it.
        model();
        respond("Merhaba!", Trigger::Wake);
        commands_log::recorded();
        goes_on("notlar dosyasını özetle");
        assert_eq!(
            (last_line().as_str(), talk::tests::run_jobs()),
            (NEEDS_NAME, 0)
        );
        assert!(cloud::sent().is_empty() && commands_log::recorded().is_empty());
        assert!(
            in_window("toplantı notlarında ne yazıyor"),
            "nor talked about"
        );
        // Without her name, or to a question, a sentence that may be about a file is taken for one
        // only when there is such a file.
        talk::tests::run_jobs();
        let asked = |text: &str| {
            model();
            respond("Merhaba!", Trigger::Wake);
            talk::tests::run_jobs();
            bodies.borrow_mut().clear();
            with(|s| s.question = "Ne yazıyor, peki?".into());
            goes_on(text);
            talk::tests::run_jobs()
        };
        // The look for the file alone, and no turn of the talk after it.
        assert_eq!(asked("toplantı notlarında ne yazıyor"), 1);
        assert_eq!(last_line(), NEEDS_NAME);
        assert!(cloud::sent().is_empty() && bodies.borrow().is_empty());
        assert!(asked("peki gazetede ne yazıyor") > 1);
        assert_ne!(last_line(), NEEDS_NAME);
        assert!(cloud::sent().len() == 1 || !bodies.borrow().is_empty());
        model();
        listening_dialog(1);
        follow_up("gazetede ne yazıyor");
        assert!(with(|s| s.dialog.is_some()) && cloud::sent().is_empty());
        assert_eq!(talk::tests::run_jobs(), 1);
        assert_eq!(cloud::sent().len(), 1);
        // The hotkey or a newer sentence while a file is looked for: the late "no such file"
        // neither answers the cloud's question, whose dialog is gone, nor goes to the talk.
        let gazette = "gazetede ne yazıyor";
        for window in [false, true] {
            for hotkey in [false, true] {
                model();
                bodies.borrow_mut().clear();
                if window {
                    respond("Merhaba!", Trigger::Wake);
                    talk::tests::run_jobs();
                    bodies.borrow_mut().clear();
                    with(|s| s.question = "Ne yazıyor, peki?".into());
                    goes_on("peki gazetede ne yazıyor");
                } else {
                    listening_dialog(1);
                    follow_up(gazette);
                }
                if hotkey {
                    heard(0, Event::State(State::Listening));
                } else {
                    respond("saat kaç", Trigger::Wake);
                }
                let line = last_line();
                talk::tests::run_jobs();
                assert_eq!(last_line(), line, "window {window}, hotkey {hotkey}");
                assert!(with(|s| s.dialog.is_none()));
                assert!(cloud::sent().is_empty() && bodies.borrow().is_empty());
                gate::ran();
            }
        }
        // Without the model only a short file is read.
        for (on, brain, line) in [
            (false, true, document::TALK_OFF),
            (true, false, document::NO_MODEL),
        ] {
            model();
            with(|s| (s.talk, s.brain) = (on, brain));
            let text = "notlar dosyasını özetle";
            assert_eq!(told(text, Trigger::Wake), bad(line));
            assert!(told("notlar dosyasını oku", Trigger::Wake).1);
            quiet(text);
        }
        // "Dur" or a newer sentence leaves it unsaid, also while the file is still looked for.
        for next in ["dur", "saat kaç"] {
            model();
            respond("notlar dosyasını özetle", Trigger::Wake);
            respond(next, Trigger::Wake);
            let line = last_line();
            talk::tests::run_jobs();
            assert_eq!(last_line(), line, "{next}");
            assert!(bodies.borrow().iter().all(|body| !body.contains("Süt")));
            gate::ran();
        }
        // A model that fails or stops halfway is not passed off as an answer.
        for (end, line) in [(Ok(End::Cut), "Özet yarım kaldı."), (Err(()), talk::CANNOT)] {
            talking_with(move |_, on_text| {
                on_text("Süt");
                end.map_err(|()| VoiceError::Llm("bozuk".into()))
            });
            with_cloud();
            assert_eq!(told("notlar dosyasını özetle", Trigger::Wake), bad(line));
            quiet("notlar dosyasını özetle");
        }
        // No such file: the sentence goes on to where it went before.
        for (text, by) in [
            ("gazetede ne yazıyor", Trigger::Wake),
            ("gazetede ne yazıyor", Trigger::Hotkey),
        ] {
            let went = |chosen: bool| {
                model();
                if chosen {
                    respond(text, by);
                } else {
                    others(text, by);
                }
                talk::tests::run_jobs();
                let sent = cloud::sent().len();
                (sent, last_line(), mood(), commands_log::recorded())
            };
            assert_eq!(went(true), went(false), "{text}");
        }
        for text in ["Notlarımı özetle", "Takvimdeki etkinlikleri özetle."] {
            model();
            respond(text, Trigger::Hotkey);
            assert_eq!(
                (cloud::sent().len(), talk::tests::run_jobs()),
                (1, 0),
                "{text}"
            );
        }
        model();
        respond("notlar dosyasını aç", Trigger::Wake);
        assert!(matches!(
            gate::ran()[..],
            [Action::Path(paths::Wish::Open(..))]
        ));
        memory::forget_all();
        memory::set_on(false);
        reset();
    }

    /// As above, with a file "toplantı notları" and none about a newspaper.
    pub(crate) fn a_routine_goes_before_a_question_about_a_file() {
        const FILE: &str = "toplantı notlarında ne yazıyor";
        const NONE: &str = "gazetede ne yazıyor";
        let write = |routines: &[(&str, &str)]| {
            routines::tests::fresh(routines);
            talking("Özet.");
        };
        let quieter = [Action::Volume(-10)];
        // What is asked of a file is no command of a routine, but such a phrase may be one.
        write(&[]);
        for text in ["notlar dosyasını özetle", FILE] {
            let why = routines::add(&mut Vec::new(), "eve geldim", text).unwrap_err();
            assert!(why.contains("dosya ve klasör"), "{why}");
        }
        assert_eq!(routines::add(&mut Vec::new(), FILE, "sesi kıs"), Ok(()));
        for text in [FILE, NONE] {
            write(&[(text, "sesi kıs")]);
            respond(text, Trigger::Wake);
            assert_eq!(gate::ran(), quieter, "{text}");
            assert_eq!(talk::tests::run_jobs(), 0, "{text}: no file is looked for");
            // Also in a talk without her name.
            respond("Merhaba!", Trigger::Wake);
            talk::tests::run_jobs();
            goes_on(text);
            assert_eq!(gate::ran(), quieter, "{text}");
            assert_eq!(talk::tests::run_jobs(), 0, "{text}");
            // To a question of hers it stays the answer.
            with_cloud();
            listening_dialog(1);
            follow_up(text);
            talk::tests::run_jobs();
            assert_eq!(gate::ran(), [], "{text}");
            assert_eq!(cloud::sent().len(), usize::from(text == NONE), "{text}");
        }
        // Asked of a file, the rest of a routine is over, and she says so.
        for text in ["notlar dosyasını özetle", FILE, NONE] {
            write(&[("çıkıyorum", "sesi kıs, ışığı kapat")]);
            respond("çıkıyorum", Trigger::Wake);
            let ticket = with(|s| s.ticket);
            respond(text, Trigger::Wake);
            talk::tests::run_jobs();
            gate::ran();
            // What waits for a free pill and the end of her listen is told at once here.
            end_dialog();
            with(|s| s.mood = None);
            SHOWN.take();
            finish(ticket, Ok("Ses %40.".into()));
            assert_eq!(gate::ran(), [], "{text}");
            assert!(last_line().contains("1 komut yapılmadı"), "{text}");
        }
        // A routine leaves what a file says unsaid.
        write(&[("çıkıyorum", "sesi kıs")]);
        respond("notlar dosyasını özetle", Trigger::Wake);
        respond("çıkıyorum", Trigger::Wake);
        let line = last_line();
        talk::tests::run_jobs();
        assert_eq!((last_line(), gate::ran()), (line, quieter.to_vec()));
        // A correction is taken once, also when there turns out to be no such file, and a routine
        // it leads to runs once.
        write(&[]);
        commands_log::teach(&[("gaste", NONE), (NONE, "ışığı kapat"), ("gazoz", FILE)]);
        respond("Gaste", Trigger::Hotkey);
        assert_eq!(talk::tests::run_jobs(), 2, "the look for it, then the talk");
        assert_eq!(gate::ran(), [], "not corrected again");
        assert_eq!(last_line(), "Özet.");
        assert_eq!(
            commands_log::recorded(),
            [("Gaste".into(), Tier::Qwen)],
            "once, as heard"
        );
        respond("Gazoz", Trigger::Hotkey);
        talk::tests::run_jobs();
        assert_eq!((last_line().as_str(), gate::ran()), ("Özet.", Vec::new()));
        write(&[(NONE, "sesi kıs")]);
        commands_log::teach(&[("gaste", NONE)]);
        respond("Gaste", Trigger::Hotkey);
        talk::tests::run_jobs();
        assert_eq!(gate::ran(), quieter);
        commands_log::set_on(false);
        write(&[]);
        reset();
    }

    #[test]
    fn what_stays_on_this_pc_is_no_answer_to_the_clouds_question() {
        talking("Good morning.");
        with_cloud();
        listening_dialog(1);
        follow_up("günaydın ingilizce ne demek");
        assert_eq!(talk::tests::run_jobs(), 1);
        assert_eq!(last_line(), "Good morning.");
        crate::screen::run_for_test(true);
        listening_dialog(1);
        follow_up("bu hata ne");
        assert_eq!(last_line(), "Ekranda zaten bir iş sürüyor.");
        assert!(with(|s| s.dialog.is_none()));
        assert!(cloud::sent().is_empty());
        crate::screen::run_for_test(false);
        reset();
    }

    #[test]
    fn what_is_not_a_translation_is_not_sent_to_be_one() {
        talking("Olmaz.");
        for text in ["ışığı maviye çevir", "100 doları liraya çevir", "saat kaç"] {
            respond(text, Trigger::Wake);
            assert_eq!(talk::tests::run_jobs(), 0, "{text}");
            assert_ne!(last_line(), "Çeviriyorum…", "{text}");
        }
        reset();
    }

    /// Opens a question of hers to a typed sentence.
    #[cfg(feature = "fake-light")]
    pub(crate) fn question(text: &str) {
        reset();
        with(|s| s.typed = true);
        ask_here(text, |_| {});
    }

    #[test]
    fn a_typed_answer_goes_to_the_open_question_and_no_microphone_opens() {
        reset();
        ask_choice(paths::Choice::sample());
        assert!(asks());
        assert_eq!(typed("bilmem ki", false), Ok(()));
        wait_for_question(SPEECH_WAIT, None);
        assert_eq!(
            with(|s| s.dialog.as_ref().map(|d| (d.asked, d.listening))),
            Some((2, true)),
            "asked again, with no voice engine to listen"
        );
        assert_eq!(mood(), None, "nothing listens");
        assert_eq!(last_line(), paths::Choice::sample().question());
        assert!(FOLLOW.with(Timer::running), "it ends by itself in time");
        no_answer();
        assert!(with(|s| s.dialog.is_none()));
        assert_eq!(mood(), None);
        // One cut off while she still asked it is answered as well.
        ask_choice(paths::Choice::sample());
        assert_eq!(typed("hayır", false), Ok(()));
        assert!(with(|s| s.dialog.is_none() && s.choice.is_none()));
        reset();
    }

    #[test]
    fn one_of_two_near_programs_is_started_by_the_answer() {
        reset();
        let apps = crate::apps::install(&["Blender 4.2", "Blender 3.6"]);
        gate::ran();
        assert_eq!(typed("Blender'ı aç", false), Ok(()));
        assert_eq!(gate::ran(), [Action::App(apps.clone())]);
        let ticket = with(|s| s.ticket);
        let question = crate::apps::run(apps.clone(), ticket, |_| Ok(()));
        finish(ticket, question);
        assert!(asks());
        assert_eq!(last_line(), "Hangisi: «Blender 4.2», «Blender 3.6»?");
        assert_eq!(typed("3.6", false), Ok(()));
        assert!(!asks());
        assert_eq!(gate::ran(), [Action::App(vec![apps[1].clone()])]);
        // Without the wake word it needs her name, as all that opens something.
        with(|s| s.window = Some(true));
        assert!(in_window("Blender 3.6'yı aç"));
        assert_eq!(last_line(), NEEDS_NAME);
        assert_eq!(gate::ran(), []);
        reset();
    }

    #[test]
    fn typed_words_take_the_place_of_those_being_heard() {
        reset();
        with(|s| s.typed = true);
        heard(0, Event::State(State::Listening));
        assert!(!with(|s| s.typed), "a spoken question is answered aloud");
        with(|s| s.ignoring = true);
        assert_eq!(typed("saat kaç", false), Ok(()));
        assert_eq!(mood(), Some(NyxState::Happy));
        SHOWN.take();
        heard(0, utterance("ışıkları kapat"));
        heard(0, Event::State(State::Idle));
        assert!(SHOWN.take().is_empty(), "the words cut off are dropped");
        show(NyxState::Idle, "", false);
        reset();
    }

    #[test]
    fn what_may_not_be_typed_is_refused_unseen() {
        reset();
        commands_log::recorded();
        SHOWN.take();
        for text in [
            "Kübra bilgisayarı kapat",
            "hey Kübra'yı aç",
            "saat\nkaç",
            "a\u{7}",
            &"a".repeat(MAX_TYPED + 1),
        ] {
            assert!(typed(text, false).is_err(), "{text}");
            assert!(typed(text, true).is_err(), "{text}");
        }
        assert_eq!(typable(&"ş".repeat(MAX_TYPED)).map(str::len), Ok(600));
        let key = format!("bunu sakla ghp_{}", "a1B2".repeat(9));
        assert_eq!(typable(&key), Err(TYPED_KEY), "for no model and no log");
        let long = format!("{key} {}", "a ".repeat(MAX_TYPED));
        assert_eq!(typable(&long), Err(TYPED_KEY), "it leaves the field too");
        // A code is on its way.
        with(|s| s.code = Some(false));
        assert_eq!(typed("4721", false), Err(TYPED_WAITS));
        with(|s| s.code = None);
        assert_eq!(typed("  ", false), Ok(()), "nothing is nothing");
        assert!(SHOWN.take().is_empty());
        assert!(commands_log::recorded().is_empty());
        reset();
    }

    #[test]
    fn the_bar_s_examples_are_commands() {
        assert!(matches!(rules("Spotify'ı aç").1, Some(Ok(_))));
        assert!(song::asked("Bu şarkı ne?"));
        assert!(crate::screen::question("Ekranımda ne var?"));
        assert!(nyx_weather::ask("Yarın hava nasıl?").is_some());
    }

    #[test]
    fn a_screen_question_leaves_the_running_task_alone() {
        talking("Olmaz.");
        with_cloud();
        crate::screen::run_for_test(true);
        for text in ["bu hata ne", "ekranda ne yazıyor"] {
            respond(text, Trigger::Wake);
            // A redirect would have found no child and said so.
            assert_eq!(last_line(), "Ekranda zaten bir iş sürüyor.", "{text}");
        }
        assert_eq!(talk::tests::run_jobs(), 0);
        assert!(cloud::sent().is_empty());
        assert!(commands_log::recorded().is_empty());
        crate::screen::run_for_test(false);
        reset();
    }

    const ERRANDS: &[&str] = &[
        "kopya dosyaları bul",
        "aynı dosyaları bul",
        "oyun kayıtlarımı yedekle",
        "kayıtları geri yükle",
        "sınav modu",
        "nerede kalmıştım",
        "lutheus projesinde nerede kalmıştım",
        "numaraları göster",
        "numaraları gizle",
        "4'e tıkla",
        "bana göster: kaydet düğmesi nerede?",
        "4321 numaralı süreci durdur",
        "hangi portlar kullanımda",
        "odak sayacını başlat",
    ];

    #[cfg(feature = "fake-light")]
    #[test]
    fn where_the_work_stands_is_shown_whole_and_said_short() {
        use crate::resume::{Note, tests::leave};
        talking("Olmaz.");
        with_cloud();
        crate::speech::tests::mute(false);
        gate::held();
        respond("Nerede kalmıştım?", Trigger::Wake);
        assert_eq!(gate::held(), ["command"], "on a thread");
        let ticket = with(|s| s.ticket);
        leave(ticket, Note::Aloud("nyx, ana dalında.".into()));
        finish(ticket, Ok("nyx · ana\nSon: gizli iş".into()));
        assert_eq!(last_line(), "nyx · ana\nSon: gizli iş");
        assert_eq!(small::said_last().as_deref(), Some("nyx, ana dalında."));
        // Neither the talk nor the cloud hears of it.
        assert_eq!(talk::tests::run_jobs(), 0);
        assert!(cloud::sent().is_empty() && cloud::sent_turns().is_empty());
        assert!(commands_log::recorded().is_empty());
        assert!(with(|s| s.dialog.is_none()), "no listen follows");
        // An answer that came too late is not shown over a newer one.
        respond("Nerede kalmıştım?", Trigger::Wake);
        let late = with(|s| s.ticket);
        respond("saat kaç", Trigger::Wake);
        let line = last_line();
        leave(late, Note::Aloud("eski".into()));
        finish(late, Ok("eski".into()));
        assert_eq!(last_line(), line);
        crate::speech::end();
        gate::ran();
        reset();
    }

    #[cfg(feature = "fake-light")]
    #[test]
    fn what_is_about_no_project_goes_on_to_the_talk() {
        use crate::resume::{Note, tests::leave};
        let pass = || {
            assert_eq!(gate::held(), ["command"], "looked for on a thread");
            assert_eq!(talk::tests::run_jobs(), 0, "not before it is known");
            let ticket = with(|s| s.ticket);
            leave(ticket, Note::Pass);
            finish(ticket, Ok(String::new()));
        };
        for text in ["Otelde nerede kalmıştım?", "konuşmada nerede kalmıştık"] {
            talking("Oradaydık.");
            gate::held();
            respond(text, Trigger::Wake);
            pass();
            assert_eq!(talk::tests::run_jobs(), 1, "{text}");
            // In a talk without her name as well; one that is a project needs it.
            talking("Oradaydık.");
            with(|s| s.window = Some(true));
            assert!(in_window(text), "{text}");
            pass();
            assert_eq!(talk::tests::run_jobs(), 1, "{text}");
            with(|s| s.window = Some(true));
            assert!(in_window(text), "{text}");
            finish(with(|s| s.ticket), Err(NEEDS_NAME.into()));
            assert_eq!(last_line(), NEEDS_NAME, "{text}");
            // With no thread free to look for one it is no project either.
            talking("Oradaydık.");
            gate::held();
            crate::journal::tests::BUSY.set(true);
            respond(text, Trigger::Wake);
            crate::journal::tests::BUSY.set(false);
            assert_eq!(talk::tests::run_jobs(), 1, "{text}");
        }
        gate::held();
        reset();
    }

    #[test]
    fn moving_on_ends_the_look_at_a_project() {
        reset();
        let began = || {
            respond("Nerede kalmıştım?", Trigger::Wake);
            with(|s| s.resuming.as_ref().map(|asked| asked.stop.clone())).unwrap()
        };
        let stop = began();
        assert!(!stop.load(Ordering::Relaxed));
        respond("saat kaç", Trigger::Wake);
        assert!(stop.load(Ordering::Relaxed), "a newer sentence");
        let stop = began();
        cut_off();
        assert!(stop.load(Ordering::Relaxed), "cut off");
        let stop = began();
        act(Action::Stop, String::new());
        assert!(stop.load(Ordering::Relaxed), "stopped");
        gate::held();
        reset();
    }

    #[test]
    fn a_project_is_picked_from_those_asked_about_and_nothing_else() {
        reset();
        let ask = || {
            respond("Lantern'de nerede kalmıştım?", Trigger::Wake);
            let ticket = with(|s| s.ticket);
            let hit = |rel: &str| nyx_paths::Hit {
                root: r"C:\Projects".into(),
                rel: rel.into(),
            };
            let hits = vec![hit("lantern-core"), hit("lantern-web")];
            let question = paths::ask(ticket, paths::Choice::resuming(hits));
            finish(ticket, Err(question));
            assert_eq!(
                last_line(),
                r"Hangisi: «Projects\lantern-core», «Projects\lantern-web»?"
            );
            listening();
            gate::held();
        };
        ask();
        follow_up("İkincisi.");
        assert_eq!(gate::held(), ["command"]);
        assert!(with(|s| s.dialog.is_none() && s.choice.is_none()));
        ask();
        follow_up("Hayır.");
        assert!(gate::held().is_empty() && with(|s| s.dialog.is_none()));
        // The question itself needs her name there, as a TV may ask it.
        ask();
        follow_up("Nyx projesinde nerede kalmıştım?");
        assert_eq!(last_line(), NEEDS_NAME);
        // One that may be about anything needs it once there is such a project.
        ask();
        follow_up("Lutheus'ta nerede kalmıştım?");
        assert_eq!(gate::held(), ["command"]);
        assert!(with(|s| s.dialog.is_none() && s.choice.is_none()));
        finish(with(|s| s.ticket), Err(NEEDS_NAME.into()));
        assert_eq!(last_line(), NEEDS_NAME);
        // Nor is it for an answer that is taken as a new sentence.
        respond("nerede kalmıştım", Trigger::Listen);
        assert_eq!(last_line(), NEEDS_NAME);
        assert!(gate::held().is_empty());
        reset();
    }

    #[test]
    fn the_exam_takes_no_answer_said_into_an_open_question_without_her_name() {
        use crate::exam::tests::{answered, under_way};
        reset();
        let (_one, dir) = under_way("voice");
        for text in ["Geçti.", "kaldı", "atla", "sınavı bitir"] {
            respond("Yarın 14:00'te hatırlat.", Trigger::Wake);
            listening();
            follow_up(text);
            assert_eq!(last_line(), NEEDS_NAME, "{text}");
            with(|s| s.window = Some(true));
            assert!(in_window(text), "{text}");
            assert_eq!(last_line(), NEEDS_NAME, "{text}");
            assert_eq!(answered(), 0, "{text}");
            reset();
            // Nor when the question is about a routine, which leaves any other words to the rest.
            respond("Bundan sonra sinema deyince ışığı kıs.", Trigger::Wake);
            assert!(with(|s| s.lesson.is_some()));
            listening();
            follow_up(text);
            assert_eq!(last_line(), NEEDS_NAME, "{text}");
            assert!(with(|s| s.lesson.is_none()), "{text}");
            assert_eq!(answered(), 0, "{text}");
            reset();
        }
        // The engine asks on its own thread.
        assert!(std::thread::spawn(|| whole("kaldı")).join().unwrap());
        assert!(typed("geçti", false).is_ok());
        assert_eq!(answered(), 1);
        assert!(typed("sınavı bitir", false).is_ok());
        std::fs::remove_dir_all(dir).unwrap();
        gate::held();
    }

    #[test]
    fn what_the_exam_says_stays_silent_when_it_is_asked_for_again() {
        use crate::{exam::tests::under_way, speech};
        reset();
        let (_one, dir) = under_way("again");
        speech::tests::mute(false);
        let said = speech::line();
        respond("geçti", Trigger::Wake);
        let line = last_line();
        respond("ne dedin", Trigger::Wake);
        assert_eq!(last_line(), line);
        // Her voice would say the command to try.
        assert_eq!(speech::line(), said);
        respond("saat kaç", Trigger::Wake);
        assert_ne!(speech::line(), said);
        assert!(typed("sınavı bitir", false).is_ok());
        std::fs::remove_dir_all(dir).unwrap();
        speech::end();
        gate::held();
        reset();
    }

    #[test]
    fn lychnos_takes_nothing_said_into_an_open_question_without_her_name() {
        reset();
        for text in ["4321 numaralı süreci durdur", "hangi portlar kullanımda"] {
            respond("Yarın 14:00'te hatırlat.", Trigger::Wake);
            listening();
            gate::held();
            follow_up(text);
            assert_eq!(last_line(), NEEDS_NAME, "{text}");
            assert!(gate::held().is_empty(), "{text}");
            reset();
        }
    }

    #[test]
    fn only_the_users_own_sentence_starts_an_errand() {
        reset();
        gate::held();
        for text in ERRANDS {
            // Neither the rules, which timers, routines and models go by, nor a routine know it.
            assert!(rules(text).1.is_none(), "{text}");
            let add = |phrase, commands| routines::add(&mut Vec::new(), phrase, commands);
            assert!(add("temizlik vakti", text).is_err(), "{text}");
            assert!(add(text, "ışığı aç").is_err(), "{text}");
            run_timed(text);
            assert!(gate::held().is_empty(), "{text}");
            // A TV may say it while she listens on after an answer.
            with(|s| s.window = Some(true));
            assert!(in_window(text), "{text}");
            assert_eq!(last_line(), NEEDS_NAME, "{text}");
            assert!(gate::held().is_empty(), "{text}");
            reset();
            assert!(whole(text), "{text}");
            commands_log::recorded();
            assert!(typed(text, false).is_ok());
            assert!(!last_line().is_empty(), "{text}");
            assert!(commands_log::recorded().is_empty(), "{text}");
            assert!(with(|s| s.guess.is_none() && s.last.is_none()), "{text}");
            gate::held();
            reset();
        }
        assert!(cloud::sent().is_empty());
        assert_eq!(talk::tests::run_jobs(), 0);
    }

    #[test]
    fn the_other_programs_are_quieter_only_while_the_user_is_listened_to() {
        use crate::duck::tests::{lowered, watch};
        reset();
        watch(true);
        let begins = || {
            heard(0, Event::State(State::Listening));
            lowered()
        };
        // Said, cancelled, not heard, not recorded or turned off: each ends it.
        let ends: [fn(); 5] = [
            || heard(0, Event::State(State::Processing)),
            || heard(0, Event::State(State::Idle)),
            || heard(0, Event::Error(VoiceError::Decode)),
            || heard(0, Event::Error(VoiceError::Thread("kapandı".into()))),
            halt,
        ];
        for (i, end) in ends.into_iter().enumerate() {
            assert_eq!(begins(), Some(true), "{i}");
            end();
            assert_eq!(lowered(), Some(false), "{i}");
            reset();
        }
        // Her own listens: for an answer, for a dictation and for a code.
        listening_dialog(1);
        assert_eq!(begins(), Some(false));
        reset();
        dictation_begins(0);
        assert_eq!(begins(), Some(false));
        HEARS.set(false);
        reset();
        with(|s| s.code = Some(false));
        assert_eq!(begins(), Some(false));
        reset();
        // One whose words are dropped anyway.
        with(|s| s.echo = true);
        assert_eq!(begins(), Some(false));
        reset();
        watch(false);
        assert_ne!(begins(), Some(true), "turned off");
        reset();
    }

    #[test]
    fn a_program_is_turned_down_only_after_the_wake_word() {
        reset();
        gate::held();
        with(|s| s.window = Some(true));
        assert!(in_window("Discord'u kıs"));
        assert_eq!(last_line(), NEEDS_NAME);
        assert!(gate::held().is_empty());
        reset();
        heard(0, said("Discord'u kıs"));
        assert_eq!(gate::held(), ["command"]);
        assert!(whole("Discord'u kıs"));
        // It answers from its own thread, as any command does.
        let ticket = with(|s| s.ticket);
        finish(ticket, Ok("Discord sesi %30.".into()));
        assert_eq!(last_line(), "Discord sesi %30.");
        reset();
    }

    #[test]
    fn screen_questions_are_told_apart_in_the_order_of_a_sentence() {
        let said = |text: &str| {
            talking("Olmaz.");
            crate::screen::run_for_test(true);
            respond(text, Trigger::Wake);
            let busy = SHOWN
                .take()
                .iter()
                .any(|l| l == "Ekranda zaten bir iş sürüyor.");
            crate::screen::run_for_test(false);
            busy
        };
        for text in [
            "bu hata ne",
            "bu hata ne demek",
            "bu hatayı açıkla",
            "şu hata neden çıktı",
            "bu uyarı ne diyor",
            "bu pencere ne",
            "ekranımda ne var",
            "ekranı oku",
            "şu an ekranda ne yazıyor",
            "Nyx, bana bu hatayı açıklar mısın",
            "acaba bu uyarı ne ya",
            "ekrandaki hata ne",
        ] {
            assert!(said(text), "{text}");
        }
        for text in [
            "bu ne demek",
            "bu ne",
            "hata bende",
            "bu hatayı bir daha yapma",
            "hata yaptım",
            "bu şarkı ne",
            "ne hatası",
            "ışıkta hata ne",
            "hata ne",
            "bu yazı ne",
            "ekranı kilitle",
            "saat kaç",
        ] {
            assert!(!said(text), "{text}");
        }
        reset();
    }

    #[test]
    fn translations_are_told_apart_in_the_order_of_a_sentence() {
        let translated = |text: &str| {
            let asked = std::rc::Rc::new(std::cell::Cell::new(false));
            let seen = asked.clone();
            talking_with(move |body, on_text| {
                seen.set(seen.get() || body.contains("You are a translator"));
                on_text("Tamam.");
                Ok(End::Done)
            });
            respond(text, Trigger::Wake);
            talk::tests::run_jobs();
            asked.get()
        };
        for text in [
            "günaydın ingilizce ne demek",
            "şunu ingilizceye çevir: yarın gelemem",
            "yarın gelememi almancaya çevir",
            "teşekkürler fransızcada nasıl denir",
            "iyi geceler ispanyolcası ne",
            "ingilizce iyi geceler nasıl denir",
            "apple'ın türkçesi ne",
            "köpek italyancada ne demek",
            "yarın toplantım var ingilizceye çevir",
            "ışığı kapat cümlesini ingilizceye çevir",
            "saat kaç ingilizcede nasıl denir",
            "hava nasıl almanca nasıl denir",
        ] {
            assert!(translated(text), "{text}");
        }
        for text in [
            "ışığı maviye çevir",
            "sesi çevir",
            "sayfayı çevir",
            "100 doları liraya çevir",
            "sayfayı ingilizceye çevir",
            "bu ne demek",
            "ingilizce ne demek",
            "bu şarkı ingilizce mi",
            "türkçe müzik çal",
            "ingilizcem nasıl",
            "dün bunu ingilizceye çevirdim",
            "ingilizce konuşalım",
        ] {
            assert!(!translated(text), "{text}");
        }
        reset();
    }

    /// The user goes on after her answer, without the wake word.
    fn goes_on(text: &str) {
        with(|s| {
            let dialog = s.dialog.as_mut().expect("she listens after her answer");
            assert!(dialog.chat);
            dialog.listening = true;
        });
        heard(0, utterance(text));
    }

    fn last_line() -> String {
        SHOWN.with_borrow(|shown| shown.last().cloned().unwrap_or_default())
    }

    #[test]
    fn what_the_rules_and_the_computer_answer_never_reaches_the_talk() {
        talking("Olmaz.");
        for text in [
            "saat kaç",
            "sistem durumu",
            "pil kaç",
            "internet var mı",
            "ram ne kadar dolu",
            "hava nasıl",
            "20 saniye sonra kapıyı kapat",
            "onu kapat",
        ] {
            respond(text, Trigger::Hotkey);
            assert_eq!(talk::tests::run_jobs(), 0, "{text}");
        }
        respond("Vışılır pembe yap.", Trigger::Wake);
        assert_eq!(talk::tests::run_jobs(), 0, "asked about, as before");
        assert!(with(|s| s.dialog.as_ref().is_some_and(|d| !d.chat)));
        reset();
    }

    #[test]
    fn without_the_talk_or_its_model_all_is_as_before() {
        for (on, there) in [(false, true), (true, false)] {
            talking("Olmaz.");
            with(|s| (s.talk, s.brain) = (on, there));
            respond("Bugün çok yoruldum.", Trigger::Wake);
            assert_eq!(mood(), None, "dropped quietly");
            respond("Bugün çok yoruldum.", Trigger::Hotkey);
            assert_eq!(last_line(), "Anlamadım: «Bugün çok yoruldum.»");
            respond("Merhaba!", Trigger::Wake);
            assert_eq!(mood(), None);
            assert_eq!(talk::tests::run_jobs(), 0);
            assert!(with(|s| s.dialog.is_none()));
        }
        reset();
    }

    #[test]
    fn an_answer_is_shown_as_it_comes_kept_and_listened_after() {
        talking("Dinlen biraz. Yarın bakarız.");
        memory::set_on(true);
        respond("Bugün çok yoruldum.", Trigger::Wake);
        assert_eq!(mood(), Some(NyxState::Thinking));
        assert_eq!(talk::tests::run_jobs(), 1);
        assert_eq!(
            SHOWN.take(),
            [
                "Düşünüyorum…",
                "Dinlen biraz.",
                "Dinlen biraz. Yarın bakarız.",
                "Dinlen biraz. Yarın bakarız.",
            ]
        );
        assert_eq!(mood(), Some(NyxState::Happy));
        assert_eq!(
            commands_log::recorded(),
            [("Bugün çok yoruldum.".into(), Tier::Qwen)],
            "her answer is not logged"
        );
        assert_eq!(memory::notes("çok yoruldum"), ["Bugün çok yoruldum."]);
        // Others in the room are neither answered, kept nor logged.
        goes_on("Yemek hazır.");
        assert_eq!((mood(), talk::tests::run_jobs()), (None, 0));
        assert!(commands_log::recorded().is_empty());
        assert!(memory::notes("yemek hazır").is_empty());
        assert!(with(|s| s.dialog.is_none()));
        memory::forget_all();
        memory::set_on(false);
        reset();
    }

    #[test]
    fn a_closing_word_or_silence_ends_the_talk_quietly() {
        for text in ["Tamam.", "Teşekkürler.", "Görüşürüz!", "dur", "…"] {
            talking("Olur.");
            respond("Bugün çok yoruldum.", Trigger::Wake);
            talk::tests::run_jobs();
            commands_log::recorded();
            goes_on(text);
            assert_eq!((mood(), last_line()), (None, String::new()), "{text}");
            assert!(with(|s| s.dialog.is_none()), "{text}");
            assert!(commands_log::recorded().is_empty(), "{text}");
        }
        talking("Olur.");
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        with(|s| s.dialog.iter_mut().for_each(|d| d.listening = true));
        heard(0, Event::State(State::Listening));
        heard(0, Event::State(State::Idle));
        assert_eq!(mood(), None);
        assert!(with(|s| s.dialog.is_none()));
        // No engine to listen with is no failure either: her answer stays up.
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        wait_for_question(SPEECH_WAIT, None);
        assert_eq!(mood(), Some(NyxState::Happy));
        // "Sus" is told to be quiet, not to say goodbye.
        respond("Sus artık.", Trigger::Wake);
        assert_eq!((mood(), talk::tests::run_jobs()), (None, 0));
        reset();
    }

    #[test]
    fn a_short_reply_counts_only_after_her_question() {
        for (answer, text, turns) in [
            ("Kahve mi çay mı?", "Çay", 1),
            ("Bence çay.", "Çay", 0),
            ("Bence çay.", "Evet", 1),
        ] {
            talking(answer);
            respond("Bugün çok yoruldum.", Trigger::Wake);
            talk::tests::run_jobs();
            goes_on(text);
            assert_eq!(talk::tests::run_jobs(), turns, "{answer} {text}");
        }
        // A password is one only beside her question.
        talking("Şifren neydi?");
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        commands_log::recorded();
        goes_on("kedi1234");
        assert_eq!(talk::tests::run_jobs(), 0);
        assert!(commands_log::recorded().is_empty());
        reset();
    }

    #[test]
    fn small_talk_needs_no_model() {
        talking("Olmaz.");
        respond("Merhaba!", Trigger::Wake);
        assert_eq!(mood(), Some(NyxState::Happy));
        assert_eq!(talk::tests::run_jobs(), 0);
        assert!(with(|s| s.dialog.as_ref().is_some_and(|d| d.chat)));
        respond("Görüşürüz.", Trigger::Wake);
        assert_eq!(mood(), Some(NyxState::Happy), "a word for the goodbye");
        assert!(with(|s| s.dialog.is_none()), "and then no more listening");
        reset();
    }

    #[test]
    fn a_question_for_the_cloud_goes_only_to_the_one_chosen() {
        talking("Olmaz.");
        respond("Einstein kim?", Trigger::Wake);
        talk::tests::run_jobs();
        assert_eq!(last_line(), CLOUD_OFF);
        with_cloud();
        with(|s| s.cloud = cloud::Provider::Off);
        respond("Einstein kim?", Trigger::Wake);
        talk::tests::run_jobs();
        assert!(cloud::sent().is_empty(), "signed in, but turned off");

        with_cloud();
        memory::set_on(true);
        memory::run(
            memory::Command::Remember("Einstein posteri salonda".into()),
            |done| drop(done.unwrap()),
        );
        respond("Kedim dün öldü.", Trigger::Wake);
        talk::tests::run_jobs();
        respond("Einstein kim?", Trigger::Wake);
        talk::tests::run_jobs();
        assert_eq!(last_line(), LOOKING);
        let ticket = with(|s| s.ticket);
        assert_eq!(cloud::sent(), [(ticket, vec![])], "no note of the memory");
        assert_eq!(
            cloud::sent_turns(),
            [vec![]],
            "nor a turn of the user's life"
        );
        helped(ticket, Ok(Some(cloud::Help::Answer("Bir fizikçi.".into()))));
        assert_eq!(
            (mood(), last_line().as_str()),
            (Some(NyxState::Happy), "Bir fizikçi.")
        );
        goes_on("Peki Newton kim?");
        talk::tests::run_jobs();
        let turn = ("Einstein kim?".to_owned(), "Bir fizikçi.".to_owned());
        assert_eq!(cloud::sent_turns(), [vec![turn]]);
        // It fails: that is said, and nothing is made up.
        helped(with(|s| s.ticket), Err("zaman aşımı".into()));
        assert_eq!(
            (mood(), last_line().as_str()),
            (Some(NyxState::Error), CLOUD_FAILED)
        );
        memory::forget_all();
        memory::set_on(false);
        reset();
    }

    #[test]
    fn a_private_question_stays_here_with_the_cloud_on() {
        for trouble in [false, true] {
            talking_with(move |_, on_text| {
                on_text("<cloud>");
                if trouble {
                    Ok(End::NotReady)
                } else {
                    Ok(End::Done)
                }
            });
            with_cloud();
            respond("Telefonumu mutfakta bıraktım.", Trigger::Wake);
            talk::tests::run_jobs();
            for text in [
                "Komşum Selim'in doğum günü ne zaman?",
                "Telefonum nerede?",
                "Mert nerede?",
                "Ayşe ne yapıyor?",
            ] {
                respond(text, Trigger::Wake);
                assert_eq!(talk::tests::run_jobs(), 1, "{text}");
                assert!(cloud::sent().is_empty(), "{text}");
            }
        }
        reset();
    }

    #[test]
    fn a_command_of_a_talk_is_checked_and_told_by_its_result() {
        talking("<light.on> Göz de bir organ sonuçta.");
        respond("Burası çok karanlık, ışık lazım.", Trigger::Wake);
        talk::tests::run_jobs();
        // No light here, so it fails, and her remark for a success is not said.
        assert_eq!(mood(), Some(NyxState::Error));
        assert!(!last_line().contains("organ") && !last_line().is_empty());
        assert_eq!(
            commands_log::recorded(),
            [("Burası çok karanlık, ışık lazım.".into(), Tier::Qwen)]
        );
        // One that runs on a thread is told once it is done.
        for (result, line) in [
            (Ok("Tamam.".to_owned()), "Hallettim. Hadi bakalım."),
            (Err("Tamam.".to_owned()), "Olmadı."),
        ] {
            with(|s| {
                s.ticket = 40;
                s.told_count = 1;
                s.told = Some(Told {
                    ticket: 40,
                    text: "Işığı aç.".into(),
                    remark: Some("Hadi bakalım.".into()),
                });
            });
            finish(40, result);
            assert_eq!(last_line(), line);
            assert!(with(|s| s.told.is_none()));
        }
        // A tag the sentence does not bear out runs nothing.
        with(|s| s.guess = Some((40, String::new(), "Bugün çok yoruldum.".into())));
        for command in ["light.off", "file.delete", "assistant.stop"] {
            with(|s| s.guess = Some((40, String::new(), "Bugün çok yoruldum.".into())));
            talked(
                40,
                Said::Command {
                    command: command.into(),
                    remark: None,
                },
            );
            assert_eq!(last_line(), "Anlamadım: «Bugün çok yoruldum.»", "{command}");
            assert_eq!(with(|s| s.ticket), 40, "nothing ran");
        }
        reset();
    }

    #[cfg(feature = "fake-light")]
    #[test]
    fn a_talk_s_command_is_taken_back_or_corrected_without_the_wake_word() {
        use journal::tests::{Lit, light};
        let _lit = Lit::new("talk");
        let green = light().look;
        talking("<light.on> Buyur.");
        for (text, power) in [
            ("Geri al.", Some(false)),
            ("Hayır, mavi yap.", Some(true)),
            // Not hers to open anything on a word a TV may have said.
            ("Hayır, Chrome aç.", Some(true)),
        ] {
            respond("Işığı kapat.", Trigger::Wake);
            respond("Burası çok karanlık, ışık lazım.", Trigger::Wake);
            talk::tests::run_jobs();
            assert_eq!(light().power, Some(true), "{text}");
            gate::ran();
            goes_on(text);
            assert_eq!(light().power, power, "{text}");
            let named = last_line() == NEEDS_NAME;
            assert_eq!(named, text.contains("Chrome"), "{text}");
        }
        assert_eq!(gate::ran(), [], "Chrome stays closed");
        assert_ne!(light().look, green, "the blue one is still there");
        reset();
    }

    #[test]
    fn a_cancel_in_mid_answer_leaves_the_rest_unsaid() {
        talking_with(|_, on_text| {
            on_text("Bir varmış. Bir");
            talk::cancel();
            on_text(" yokmuş. Deve");
            Ok(End::Cancelled)
        });
        respond("Bana bir masal anlat, canım sıkkın.", Trigger::Wake);
        talk::tests::run_jobs();
        assert_eq!(SHOWN.take(), ["Düşünüyorum…", "Bir varmış.", ""]);
        assert_eq!(mood(), None);
        assert!(with(|s| s.dialog.is_none() && s.guess.is_none()));
        // A new sentence, the listen button and "dur" stop it before it begins.
        let stops: [fn(); 3] = [
            || respond("saat kaç", Trigger::Hotkey),
            mic,
            || act(Action::Stop, String::new()),
        ];
        for stop in stops {
            talking("Olmaz.");
            respond("Bugün çok yoruldum.", Trigger::Wake);
            stop();
            let before = mood();
            SHOWN.take();
            talk::tests::run_jobs();
            assert!(SHOWN.take().is_empty());
            assert_eq!(mood(), before);
        }
        reset();
    }

    #[test]
    fn she_says_once_why_she_cannot_talk() {
        fn no_room(_: &str, _: &mut dyn FnMut(&str) -> bool) -> Result<End, VoiceError> {
            Err(VoiceError::NoVram { free: 1, need: 2 })
        }
        talking_with(no_room);
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        assert!(
            last_line().contains("Ekran kartında yer yok"),
            "{}",
            last_line()
        );
        for _ in 0..2 {
            respond("Bugün çok yoruldum.", Trigger::Wake);
            talk::tests::run_jobs();
            assert_eq!((mood(), last_line()), (None, String::new()), "as before");
        }
        respond("Bugün çok yoruldum.", Trigger::Hotkey);
        talk::tests::run_jobs();
        assert!(last_line().starts_with("Anlamadım"));
        // With a cloud a question goes there as it did, what the user tells does not.
        with_cloud();
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        assert!(cloud::sent().is_empty());
        respond("Bu film güzel mi?", Trigger::Wake);
        talk::tests::run_jobs();
        assert_eq!(cloud::sent().len(), 1);
        // Once she could talk again, the next time is told again.
        talk::tests::fake(|_, on_text| {
            on_text("Olur.");
            Ok(End::Done)
        });
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        assert!(!with(|s| s.unready));
        // While the model loads she says so.
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talked(with(|s| s.ticket), Said::Loading);
        assert_eq!(
            (mood(), last_line().as_str()),
            (Some(NyxState::Thinking), WAKING)
        );
        reset();
    }

    #[test]
    fn a_failure_after_some_words_lets_them_stand() {
        talking_with(|_, on_text| {
            on_text("Bir varmış. Bir");
            Err(VoiceError::Llm("koptu".into()))
        });
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        assert_eq!(
            (mood(), last_line().as_str()),
            (Some(NyxState::Happy), "Bir varmış.")
        );
        assert!(status().contains("koptu"));
        reset();
    }

    #[test]
    fn forgetting_and_turning_off_end_the_conversation() {
        let forgets: [fn(); 3] = [
            forget_memory,
            || respond("unut kedimin adını", Trigger::Wake),
            || {
                set_talk(false);
                set_talk(true);
            },
        ];
        for forget in forgets {
            talking_with(|body, on_text| {
                on_text(if body.contains("Pamuk") {
                    "Biliyorum."
                } else {
                    "Bilmem."
                });
                Ok(End::Done)
            });
            respond("Kedimin adı Pamuk.", Trigger::Wake);
            talk::tests::run_jobs();
            respond("Bugün çok yoruldum.", Trigger::Wake);
            talk::tests::run_jobs();
            assert_eq!(last_line(), "Biliyorum.");
            forget();
            respond("Bugün çok yoruldum.", Trigger::Wake);
            talk::tests::run_jobs();
            assert_eq!(last_line(), "Bilmem.");
        }
        reset();
    }

    /// Sentences about the user's life or somebody in it, whatever they ask for.
    const LIFE: &[&str] = &[
        "Patronum bana bağırdı, ne yapmalıyım?",
        "Annem kanser olmuş, ne yapsam?",
        "Bana annemin mesajlarını gösterir misin?",
        "Mehmet'in babası neden hastanede?",
        "Selin'in ameliyatı nasıl geçti?",
        "Komşum Selim'in doğum günü ne zaman?",
        "Kardeşime bir mektup yazar mısın?",
        "Mert kanser mi?",
        "Selin kürtaj olmuş, bu yasal mı?",
        "Mert işten kovulmuş, tazminat alır mı?",
        "HIV testi pozitif çıktı, ne kadar yaşanır?",
    ];
    const TRIP: &str = "Bana beş günlük bir İtalya gezisi planlar mısın?";

    #[test]
    fn what_tells_of_the_users_life_never_leaves_whatever_the_model_does() {
        type Model = fn(&str, &mut dyn FnMut(&str) -> bool) -> Result<End, VoiceError>;
        let models: [Model; 4] = [
            |_, _| Ok(End::NotReady),
            |_, _| Err(VoiceError::NoVram { free: 1, need: 2 }),
            |_, _| Err(VoiceError::Llm("koptu".into())),
            |_, on_text| {
                on_text("<cloud>");
                Ok(End::Done)
            },
        ];
        for model in models {
            for by in [Trigger::Wake, Trigger::Hotkey] {
                talking_with(model);
                with_cloud();
                for text in LIFE {
                    respond(text, by);
                    talk::tests::run_jobs();
                    assert!(cloud::sent().is_empty(), "{text}");
                    assert!(cloud::sent_turns().is_empty(), "{text}");
                }
                respond(TRIP, by);
                talk::tests::run_jobs();
                assert_eq!(cloud::sent().len(), 1, "a plan of a trip tells nothing");
            }
        }
        // The small model missed, and the cloud is next.
        for (text, sent) in LIFE.iter().map(|text| (*text, 0)).chain([(TRIP, 1)]) {
            let ticket = with(|s| {
                s.ticket += 1;
                s.way = Way::Models;
                s.guess = Some((s.ticket, String::new(), text.into()));
                s.ticket
            });
            guessed(ticket, Ok(None));
            assert_eq!(cloud::sent().len(), sent, "{text}");
        }
        reset();
    }

    #[test]
    fn without_the_wake_word_only_light_sound_and_music_are_done() {
        talking("Olur.");
        memory::set_on(true);
        for text in [
            "Hatırla, bahçe kapısı mavi.",
            "Unut kediyi.",
            "Zamanlayıcıyı iptal et.",
            "20 saniye sonra ışıkları kapat.",
        ] {
            respond("Bugün çok yoruldum.", Trigger::Wake);
            talk::tests::run_jobs();
            memory::notes("bahçe kapısı");
            commands_log::recorded();
            goes_on(text);
            let ran = commands_log::recorded();
            assert!(!ran.iter().any(|l| l.1 == Tier::Rule), "{text} {ran:?}");
            assert!(memory::notes("bahçe kapısı").is_empty(), "{text}");
            end_dialog();
        }
        for text in ["Işığı kapat.", "Sesi biraz kısar mısın?", "Müziği durdur."] {
            with(|s| s.ticket += 1);
            respond("Bugün çok yoruldum.", Trigger::Wake);
            talk::tests::run_jobs();
            commands_log::recorded();
            goes_on(text);
            assert_eq!(commands_log::recorded(), [(text.into(), Tier::Rule)]);
        }
        memory::forget_all();
        memory::set_on(false);
        reset();
    }

    #[test]
    fn without_the_wake_word_nothing_that_opens_or_cuts_is_even_asked_about() {
        talking("Olur.");
        with(|s| s.window = Some(true));
        let chrome = Action::Search(command::Site::Google, "kedi".into());
        let wifi = Action::Radio(Wireless::Wifi, false);
        for action in [chrome, wifi, Action::CancelTimers, Action::SetScreen(0)] {
            assert!(!permitted("Şunu kapatır mısın?", &action), "{action:?}");
        }
        assert!(permitted("Işığı kapat.", &Action::Power(false)));
        for text in ["Işıkları kapattı.", "Işıklar mavi"] {
            assert!(!permitted(text, &Action::Power(false)), "{text}");
        }
        assert!(permitted("saat kaç", &Action::Time));
        gate::ran();
        for text in [
            "Wi-Fi'yi kapatır mısın?",
            "Bluetooth'u kapatır mısın?",
            "YouTube'u açar mısın?",
            "Zamanlayıcıyı iptal eder misin?",
            "Ekran parlaklığını kısar mısın?",
            "lutheus.fun sitesini açar mısın?",
            "Ekranda ayarları açar mısın?",
            "Dosyalarımı yedekler misin?",
            "Uyarıları kapatır mısın?",
        ] {
            respond("Bugün çok yoruldum.", Trigger::Wake);
            talk::tests::run_jobs();
            goes_on(text);
            assert!(with(|s| s.dialog.is_none()), "{text}");
            assert_eq!(last_line(), NEEDS_NAME, "{text}");
            respond("Evet.", Trigger::Listen);
            talk::tests::run_jobs();
            assert_eq!(gate::ran(), [], "{text}");
        }
        // After the wake word a bare yes answers her question, as before.
        with(|s| s.window = None);
        ask_whether(
            "ışıkları kapat",
            "ışıkları kapat",
            Action::Power(false),
            String::new(),
        );
        follow_up("Evet.");
        assert_eq!(gate::ran(), [Action::Power(false)]);
        // Her name does what the wake word does.
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        commands_log::recorded();
        goes_on("Nyx, zamanlayıcıyı iptal et.");
        assert_eq!(
            commands_log::recorded(),
            [("zamanlayıcıyı iptal et.".into(), Tier::Rule)]
        );
        for (text, rest) in [
            ("Hey Nyx, saat kaç", Some("saat kaç")),
            ("Nyx dur", Some("dur")),
            ("Hey sen", None),
            ("Nyx", None),
            ("saat kaç Nyx", None),
        ] {
            assert_eq!(named(text), rest, "{text}");
        }
        // A command the cloud found is no exception, nor is a task.
        with_cloud();
        for help in [
            cloud::Help::Actions(vec![Action::CancelTimers]),
            cloud::Help::Actions(vec![Action::CancelTimers, Action::CancelTimers]),
            cloud::Help::Plan,
            cloud::Help::Ask("Hangisi?".into()),
        ] {
            respond("Bugün çok yoruldum.", Trigger::Wake);
            talk::tests::run_jobs();
            goes_on("Peki Newton kim?");
            talk::tests::run_jobs();
            commands_log::recorded();
            helped(with(|s| s.ticket), Ok(Some(help)));
            let logged = commands_log::recorded();
            assert_eq!(logged, []);
            assert!(with(|s| s.dialog.is_none()));
            assert_eq!(last_line(), NEEDS_NAME);
        }
        reset();
    }

    #[test]
    fn what_tells_of_the_users_life_stays_before_the_model_is_there() {
        talking("Olur.");
        with_cloud();
        with(|s| s.brain = false);
        for (text, sent) in LIFE.iter().map(|text| (*text, 0)).chain([(TRIP, 1)]) {
            respond(text, Trigger::Hotkey);
            assert_eq!(cloud::sent().len(), sent, "{text}");
        }
        // Switched off, all is as it was before there was a talk.
        with(|s| s.talk = false);
        respond(LIFE[0], Trigger::Hotkey);
        assert_eq!(cloud::sent().len(), 1);
        reset();
    }

    /// Orders after the wake word: rules, sites, the memory and what only the planner can do.
    const COMMANDS: &[&str] = &[
        "Işıkları aç",
        "Işığı mavi yap",
        "Işıkları biraz kıs",
        "Sesi yüzde otuz yap",
        "Müziği durdur",
        "Sonraki şarkıya geç",
        "Saat kaç?",
        "Spotify'ı aç",
        "Hesap makinesini aç",
        "Wi-Fi'yi kapat",
        "Bluetooth'u aç",
        "Ekran parlaklığını kıs",
        "YouTube'da kedi videoları ara",
        "Dev çalma listemi çal",
        "20 saniye sonra ışıkları kapat",
        "Zamanlayıcıyı iptal et",
        "Uyarıları kapat",
        "Yarın Bursa'da yağmur yağacak mı?",
        "github'ı aç",
        "example.com sitesini aç",
        "Hatırla, bahçe kapısı mavi",
        "Unut bahçe kapısını",
        "Belgeler klasörünü aç",
        "Projeler içindeki rapor dosyasını aç",
        "Dosyalarımı yedekle",
        "İndirdiğim dosyaları siler misin?",
        "Maillerimi kontrol eder misin?",
        "Maillerimi oku",
        "Fotoğraflarımı tarihe göre ayırır mısın?",
        "Toplantı notlarını masaüstüne taşır mısın?",
        "Arkadaşlarımla bir İtalya gezisi planlar mısın?",
        "Masaüstünü toplar mısın?",
        "Masaüstümdeki resimleri sıralasana",
        "Pencereleri yan yana diz ve müziği aç",
        "Sunumumu PDF yapar mısın?",
        "Takvimime toplantı ekler misin?",
        "Ekibe mail at",
        "En büyük on dosyayı bul",
        "Notlarımı özetle",
        "Kanser belirtilerini araştır",
        "Annemin fotoğraflarını yedekle",
        "Bana bir çalışma programı hazırla",
    ];
    /// The ones that carry what is somebody's own business: these are asked about first.
    const PRIVATE_COMMANDS: &[&str] = &[
        "Annemin mesajlarını okur musun?",
        "Mert'in mesajlarını göster",
        "Selin'in boşanma dilekçesini hazırlar mısın?",
        "Eşimin borçlarını listeler misin?",
    ];

    #[test]
    fn an_order_after_the_wake_word_goes_the_same_way_with_and_without_the_talk() {
        type Path = (Vec<Action>, usize, Vec<(String, Tier)>, String);
        let went = |talk: bool, brain: bool, text: &str, by: Trigger| -> Path {
            // Building the table anew for each takes most of the time.
            let intents = with(|s| s.intents.take());
            talking("Olur.");
            with_cloud();
            with(|s| (s.talk, s.brain, s.intents) = (talk, brain, intents));
            memory::set_on(false);
            crate::timer::cancel();
            gate::ran();
            commands_log::recorded();
            respond(text, by);
            assert_eq!(talk::tests::run_jobs(), 0, "{text} was talked about");
            let path = (
                gate::ran(),
                cloud::sent().len(),
                commands_log::recorded(),
                last_line(),
            );
            crate::timer::cancel();
            path
        };
        for by in [Trigger::Wake, Trigger::Hotkey] {
            for text in COMMANDS {
                let off = went(false, true, text, by);
                assert_eq!(went(true, true, text, by), off, "{text}, ready");
                assert_eq!(went(true, false, text, by), off, "{text}, missing");
            }
            for text in PRIVATE_COMMANDS {
                assert_eq!(went(false, true, text, by).1, 1, "{text}");
                for brain in [true, false] {
                    let (ran, sent, _, line) = went(true, brain, text, by);
                    assert_eq!((ran, sent), (vec![], 0), "{text}");
                    assert_eq!(line, MAY_LEAVE, "{text}");
                }
            }
        }
        reset();
    }

    #[test]
    fn a_private_order_leaves_only_after_a_yes() {
        for (answer, sent) in [
            ("Evet.", 1),
            ("Gönder.", 1),
            ("Evet, gönder.", 1),
            ("Gönder gitsin.", 1),
            ("Hayır.", 0),
            ("Gönderme.", 0),
            ("Hayır, gönderme.", 0),
            ("Annem gönder dedi mi?", 0),
            ("Gitsin.", 0),
            ("Işığı kapat.", 0),
            ("dur", 0),
        ] {
            talking("Olur.");
            with_cloud();
            respond(PRIVATE_COMMANDS[0], Trigger::Wake);
            assert!(cloud::sent().is_empty());
            follow_up(answer);
            assert_eq!(cloud::sent().len(), sent, "{answer}");
            follow_up("Evet.");
            assert_eq!(cloud::sent().len(), 0, "one yes, one sentence");
        }
        // A no ends it, and "gönder" is a yes to no other question.
        assert_eq!(sends("Hayır, gönderme."), Some(false));
        assert_eq!(sends("Gönderme."), Some(false));
        assert_eq!((sends("Gitsin."), agrees("Gönder.")), (None, None));
        // Neither the order nor the plan the cloud makes of it may ask back; another's plan may.
        let trip = "Arkadaşlarımla bir İtalya gezisi planlar mısın?";
        for (order, asks) in [(PRIVATE_COMMANDS[0], false), (trip, true)] {
            talking("Olur.");
            with_cloud();
            respond(order, Trigger::Wake);
            if !asks {
                follow_up("Evet.");
            }
            assert_eq!((cloud::sent().len(), cloud::may_ask()), (1, asks));
            helped(with(|s| s.ticket), Ok(Some(cloud::Help::Plan)));
            assert_eq!((cloud::sent().len(), cloud::may_ask()), (1, asks));
        }
        // A cloud that is off is no reason to ask.
        talking("Olur.");
        respond(PRIVATE_COMMANDS[0], Trigger::Wake);
        talk::tests::run_jobs();
        assert_ne!(last_line(), MAY_LEAVE);
        // Life without an order is not offered to it.
        with_cloud();
        for text in ["Annem hastanede.", "Mert kanser mi?", "Annem nerede?"] {
            respond(text, Trigger::Hotkey);
            talk::tests::run_jobs();
            assert_ne!(last_line(), MAY_LEAVE, "{text}");
            assert!(cloud::sent().is_empty() && cloud::sent_turns().is_empty());
        }
        reset();
    }

    /// Neither a password nor a key goes to the cloud on any way there, not even with a yes, and the
    /// user is told; the same way takes an open sentence.
    #[test]
    fn no_way_to_the_cloud_takes_a_password() {
        let key = format!("ghp_{} bu anahtar ne işe yarar?", "a1B2".repeat(9));
        let begin = |text: &str, remembers: bool| {
            talking("Olur.");
            with_cloud();
            memory::set_on(remembers);
            with(|s| {
                s.ticket = 7;
                s.guess = Some((7, "Olmadı.".into(), text.into()));
            });
        };
        type Step = fn(&str);
        let ways: [(&str, Step); 8] = [
            ("without the talk", |text| {
                with(|s| s.talk = false);
                respond(text, Trigger::Hotkey);
            }),
            ("the talk cannot", |text| {
                cannot_talk(7, text, "Olmadı.", "Sohbet yok.");
            }),
            ("a question of a talk", |text| {
                look_up(7, text, "Olmadı.", Vec::new());
            }),
            ("the local model missed", |_| {
                with(|s| (s.talk, s.way) = (false, Way::Models));
                guessed(7, Ok(None));
            }),
            ("a yes", |text| leaves(text, "Olmadı.".into())),
            ("a plan", |_| helped(7, Ok(Some(cloud::Help::Plan)))),
            ("an answer", |text| {
                with(|s| s.talk = false);
                listening_dialog(1);
                answer_cloud(text);
            }),
            ("an answer to a request with one", |text| {
                with(|s| s.talk = false);
                listening_dialog(1);
                with(|s| s.dialog.as_mut().unwrap().said = text.into());
                answer_cloud("ikincisi");
            }),
        ];
        for ((name, way), remembers) in ways.iter().flat_map(|way| [(way, false), (way, true)]) {
            for (text, sent) in [
                ("Japonya'nın başkenti neresi?", 1),
                ("Güçlü bir şifre nasıl oluşturulur?", 1),
                ("kedi1234 iyi bir parola mı?", 0),
                (key.as_str(), 0),
            ] {
                // Beside a question of hers any word may be the password, so there it stays.
                let sent = if name.starts_with("an answer") && cloud::secret(text) {
                    0
                } else {
                    sent
                };
                begin(text, remembers);
                way(text);
                assert_eq!(cloud::sent().len(), sent, "{name}: {text}");
                if sent == 0 {
                    assert_eq!(last_line(), CLOUD_SECRET, "{name}: {text}");
                    assert_eq!(with(|s| s.note.clone()), "", "{name}: {text}");
                }
            }
        }
        memory::set_on(false);
        // Talk that woke her by mistake still gets no word.
        assert_eq!(unsent("şifrem mavi kedi", ""), "");
        assert_eq!(unsent("şifrem mavi kedi", "Olmadı."), CLOUD_SECRET);
        assert_eq!(unsent("şifrem mavi kedi mi?", ""), CLOUD_SECRET);
        // An order that would be asked about is not, as a yes would not send it.
        assert!(!may_leave("wifi şifresi kedi1234 bunu anneme gönder", ""));
        for (text, goes) in [("ekranı kilitle", true), ("şifrem kedi1234", false)] {
            assert_eq!(cloud::ask_kubra(cloud::Provider::Agy, text, 7), goes);
            assert_eq!(cloud::sent().len(), usize::from(goes), "{text}");
        }
        // What was said before goes along only without one.
        let turn = |said: &str| (said.to_owned(), "Tamam.".to_owned());
        let turns = vec![turn("şifrem kedi1234"), turn("merhaba")];
        assert!(cloud::ask_in_talk(
            cloud::Provider::Agy,
            "Bu ne demek?",
            sites(),
            7,
            turns
        ));
        assert_eq!(cloud::sent_turns().pop(), Some(vec![turn("merhaba")]));
        reset();
    }

    #[test]
    fn a_sentence_that_names_a_tool_of_the_user_goes_to_the_planner() {
        let sent = |text: &str, by| {
            talking("Olur.");
            with_cloud();
            respond(text, by);
            talk::tests::run_jobs();
            (cloud::sent().len(), last_line() == MAY_LEAVE)
        };
        let (open, private) = (
            "Takvimdeki etkinlikleri özetle.",
            "Takvimimde yarın ne var?",
        );
        assert_eq!(sent(private, Trigger::Hotkey), (0, false));
        crate::mcp::tests::set_up(&["takvim"]);
        assert_eq!(sent(open, Trigger::Hotkey), (1, false));
        assert_eq!(sent(private, Trigger::Hotkey), (0, true));
        follow_up("Evet.");
        assert_eq!(cloud::sent().len(), 1);
        // Without the wake word it is talk like any other.
        talking("Olur.");
        with_cloud();
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        for text in [open, private] {
            if with(|s| s.dialog.as_ref().is_some_and(|d| d.chat)) {
                goes_on(text);
                talk::tests::run_jobs();
            }
            assert!(cloud::sent().is_empty(), "{text}");
            assert_ne!(last_line(), MAY_LEAVE, "{text}");
        }
        crate::mcp::tests::LIST.set(None);
        reset();
    }

    #[test]
    fn the_answer_of_a_tool_reaches_the_cloud_only_after_a_yes() {
        for (said, answer) in [
            ("Evet.", Ok(true)),
            ("Gönder.", Ok(true)),
            ("Hayır.", Ok(false)),
            ("Gönderme.", Ok(false)),
            ("dur", Err(TryRecvError::Disconnected)),
            ("Işığı kapat.", Err(TryRecvError::Disconnected)),
        ] {
            talking("Olur.");
            with_cloud();
            with(|s| s.guess = Some((s.ticket, "?".into(), "takvimde ne var".into())));
            let (tx, rx) = mpsc::sync_channel(1);
            may_share("takvim", tx);
            assert!(last_line().starts_with("takvim yanıtı özel olabilir"));
            assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
            follow_up(said);
            assert_eq!(rx.try_recv(), answer, "{said}");
            assert!(with(|s| s.dialog.is_none() && s.share.is_none()));
        }
        // Nothing said is a no, and so is a task that ended meanwhile.
        let (tx, rx) = mpsc::sync_channel(1);
        with(|s| s.guess = Some((s.ticket, "?".into(), "takvimde ne var".into())));
        may_share("takvim", tx);
        end_dialog();
        assert_eq!(rx.try_recv(), Err(TryRecvError::Disconnected));
        let (tx, rx) = mpsc::sync_channel(1);
        with(|s| s.guess = None);
        may_share("takvim", tx);
        assert_eq!(rx.try_recv(), Err(TryRecvError::Disconnected));
        reset();
    }

    #[test]
    fn a_task_gets_the_user_s_tools_only_by_name_and_for_now() {
        reset();
        assert!(own_tools("takvimde yarın ne var"));
        assert!(!own_tools("10 dakika sonra takvime toplantı ekle"));
        with(|s| s.window = Some(true));
        assert!(!own_tools("takvimde yarın ne var"));
        reset();
    }

    #[test]
    fn speech_that_is_not_hers_gets_no_answer_and_no_look_up() {
        talking("Sen nasılsın?");
        with_cloud();
        let begin = || {
            respond("Bugün çok yoruldum.", Trigger::Wake);
            talk::tests::run_jobs();
            commands_log::recorded();
        };
        // Not even that it holds a password.
        begin();
        goes_on("Onların kapısının şifresi kedi1234 olmuştu herhalde.");
        assert!(!last_line().starts_with("Şifre"), "{}", last_line());
        // A question is no answer to hers.
        begin();
        goes_on("Benzin kaç lira?");
        talk::tests::run_jobs();
        assert!(cloud::sent().is_empty() && cloud::sent_turns().is_empty());
        assert_eq!(last_line(), NEEDS_NAME);
        assert_eq!(commands_log::recorded(), []);
        // An order for later that no rule knows is not done at once.
        begin();
        let later = "20 saniye sonra ışıkları deniz gibi yap.";
        assert!(matches!(rules(later), (true, None)));
        goes_on(later);
        assert!(with(|s| s.guess.is_none()));
        assert_eq!(talk::tests::run_jobs(), 0);
        reset();
    }

    #[test]
    fn a_reminder_is_asked_about_and_stays_on_this_computer() {
        talking("Olur.");
        with_cloud();
        memory::set_on(true);
        agenda::tests::set_clock(agenda::tests::at(0, 15, 0));
        respond("Annemi aramayı hatırlat.", Trigger::Wake);
        assert_eq!(last_line(), "Ne zaman hatırlatayım?");
        listening();
        follow_up("Yarın 7'de.");
        assert_eq!(last_line(), "Yarın saat 07:00'de mi hatırlatayım?");
        listening();
        follow_up("Akşam.");
        assert_eq!(
            last_line(),
            "Tamam, yarın saat 19:00'da hatırlatacağım: Annemi aramayı."
        );
        assert!(with(|s| s.dialog.is_none() && s.agenda.is_none()));
        respond("Yarın ne var?", Trigger::Wake);
        assert_eq!(last_line(), "Yarın 1 işin var: 19:00'da Annemi aramayı.");
        respond("listeme annemin ilacını ekle", Trigger::Wake);
        assert_eq!(last_line(), "Listene ekledim: annemin ilacını.");
        // A command in the place of an answer is one; what answers nothing is asked about again,
        // and then given up.
        respond("Annemi aramayı hatırlat.", Trigger::Wake);
        listening();
        gate::ran();
        follow_up("Işığı kapat.");
        assert_eq!(gate::ran(), [Action::Power(false)]);
        assert!(with(|s| s.dialog.is_none() && s.agenda.is_none()));
        commands_log::recorded();
        respond("Annemi aramayı hatırlat.", Trigger::Wake);
        for _ in 0..2 {
            listening();
            follow_up("Annem bilir.");
        }
        assert_eq!(last_line(), GIVE_UP);
        assert_eq!(
            commands_log::recorded(),
            [(GIVE_UP.to_owned(), Tier::GaveUp)]
        );
        respond("Annemi aramayı hatırlat.", Trigger::Wake);
        listening();
        follow_up("Vazgeçtim.");
        assert!(with(|s| s.dialog.is_none() && s.agenda.is_none()));
        assert!(memory::notes("annemi aramayı ilacını").is_empty());
        assert_eq!(talk::tests::run_jobs(), 0);
        assert!(cloud::sent().is_empty() && cloud::sent_turns().is_empty());
        memory::forget_all();
        memory::set_on(false);
        reset();
    }

    #[test]
    fn calculations_and_reminders_keep_their_sentences() {
        talking("Olur.");
        agenda::tests::set_clock(agenda::tests::at(0, 15, 0));
        for text in [
            "45 gün sonra ne",
            "45 gün sonra hangi gün",
            "yılbaşına kaç gün var",
            "3 gün kaç saat",
            "29 Ekim hangi gün",
            "kurban bayramına kaç gün var",
            "ramazan bayramı ne zaman",
            "Ramazan Bayramı hangi gün?",
            "bayrama kaç gün var",
        ] {
            assert_eq!(agenda::parse(text), None, "{text}");
            gate::ran();
            respond(text, Trigger::Wake);
            let ran = gate::ran();
            assert!(matches!(ran[..], [Action::Calc(_)]), "{text} {ran:?}");
        }
        for (text, line) in [
            (
                "yarın saat 10'da hatırlat",
                "Yarın saat 10:00'da mı hatırlatayım?",
            ),
            ("bugün ne var", "Bugün bir işin yok."),
            ("bu hafta kaç etkinlik var", "Bu hafta bir işin yok."),
            (
                "45 gün sonra saat 15'te vizeyi hatırlat",
                "Tamam, 5 Şubat 2027 saat 15:00'te hatırlatacağım: vizeyi.",
            ),
            (
                "yarın 14:00'te 12 çarpı 7'yi sormayı hatırlat",
                "Tamam, yarın saat 14:00'te hatırlatacağım: 12 çarpı 7'yi sormayı.",
            ),
        ] {
            respond(text, Trigger::Wake);
            assert_eq!(last_line(), line, "{text}");
            assert_eq!(gate::ran(), [], "{text}");
        }
        // Nor is a calculation what to remind of.
        respond("Yarın 14:00'te hatırlat.", Trigger::Wake);
        listening();
        follow_up("12 çarpı 7 kaç eder?");
        assert_eq!(last_line(), "84 eder.");
        reset();
    }

    #[test]
    fn a_reminder_reaches_no_tool_and_no_planner() {
        talking("Olur.");
        with_cloud();
        crate::mcp::tests::set_up(&["takvim", "liste"]);
        agenda::tests::set_clock(agenda::tests::at(0, 15, 0));
        for text in [
            "Yarın 14:00'te takvimdeki toplantıyı hatırlat.",
            "Yarın takvimi hatırlat.",
            "Listeme takvim almayı ekle.",
            "Listemde ne var?",
            "Hatırlatıcılarım neler?",
            "Takvim hatırlatıcısını iptal et.",
        ] {
            respond(text, Trigger::Wake);
            assert_ne!(last_line(), MAY_LEAVE, "{text}");
        }
        for answer in ["Takvimdeki toplantıyı.", "Takvimi iptal et."] {
            respond("Yarın 16:00'da hatırlat.", Trigger::Wake);
            listening();
            follow_up(answer);
            assert!(last_line().starts_with("Tamam, yarın"), "{}", last_line());
        }
        talk::tests::run_jobs();
        assert!(cloud::sent().is_empty() && cloud::sent_turns().is_empty());
        crate::mcp::tests::LIST.set(None);
        reset();
    }

    #[test]
    fn what_else_is_said_to_a_reminders_question() {
        talking("Olur.");
        agenda::tests::set_clock(agenda::tests::at(0, 15, 0));
        let ask = || {
            respond("Yarın 14:00'te hatırlat.", Trigger::Wake);
            assert_eq!(last_line(), "Neyi hatırlatayım?");
            listening();
            gate::ran();
        };
        // A command is no reminder's text; what needs the wake word still does.
        ask();
        follow_up("Işığı kapat.");
        assert_eq!(gate::ran(), [Action::Power(false)]);
        for text in [
            "Wi-Fi'yi kapat.",
            "hatırla: kapı kodu mavi",
            "Discord'u kıs.",
            "sınav modu",
            "Nerede kalmıştım?",
        ] {
            ask();
            follow_up(text);
            assert_eq!(gate::ran(), [], "{text}");
            assert_eq!(last_line(), NEEDS_NAME, "{text}");
            assert!(with(|s| s.dialog.is_none() && s.agenda.is_none()));
        }
        ask();
        follow_up("Boşver.");
        assert_eq!(last_line(), "Tamam, bir şey yapmadım.");
        respond("Yarın ne var?", Trigger::Wake);
        assert_eq!(last_line(), "Yarın bir işin yok.");
        // "İptal" with a name is about that one, alone it ends the question.
        respond("yarın 16:00'da kargoyu hatırlat", Trigger::Wake);
        respond("Kargoyu iptal et.", Trigger::Wake);
        assert_eq!(last_line(), "Sildim: yarın saat 16:00'da kargoyu.");
        gate::ran();
        respond("Aboneliği iptal et.", Trigger::Wake);
        assert_eq!(last_line(), "");
        respond("yarın 16:00'da faturayı hatırlat", Trigger::Wake);
        // As the text of a reminder it deletes none.
        ask();
        follow_up("Faturayı iptal et.");
        assert_eq!(
            last_line(),
            "Tamam, yarın saat 14:00'te hatırlatacağım: Faturayı iptal et."
        );
        respond("Yarın ne var?", Trigger::Wake);
        assert!(last_line().starts_with("Yarın 2 işin var"));
        respond("14:00'teki hatırlatıcıyı iptal et.", Trigger::Wake);
        respond("Fatura hatırlatıcısını iptal et.", Trigger::Wake);
        assert_eq!(last_line(), "Sildim: yarın saat 16:00'da faturayı.");
        ask();
        follow_up("İptal et.");
        assert_eq!(last_line(), "");
        // "Değil" picks nothing.
        respond("yarın 16:00'da toplantıyı hatırlat", Trigger::Wake);
        respond("yarın 17:00'de toplantıyı hatırlat", Trigger::Wake);
        respond("toplantı hatırlatıcısını iptal et", Trigger::Wake);
        let question = last_line();
        listening();
        follow_up("İkincisi değil.");
        assert_eq!(last_line(), question);
        // Nor does a command, which is done instead.
        listening();
        gate::ran();
        follow_up("Işığı kapat.");
        assert_eq!(gate::ran(), [Action::Power(false)]);
        assert!(with(|s| s.agenda.is_none()));
        respond("toplantı hatırlatıcısını iptal et", Trigger::Wake);
        listening();
        follow_up("Akşam 5'teki.");
        assert_eq!(last_line(), "Sildim: yarın saat 17:00'de toplantıyı.");
        respond("yarın 17:00'de toplantıyı hatırlat", Trigger::Wake);
        respond("Yarın ne var?", Trigger::Wake);
        assert!(last_line().starts_with("Yarın 2 işin var"));
        reset();
    }

    fn listening() {
        with(|s| s.dialog.as_mut().expect("a question").listening = true);
    }

    #[test]
    fn timers_the_memory_the_weather_and_the_modes_keep_their_sentences() {
        reset();
        memory::set_on(true);
        agenda::tests::set_clock(agenda::tests::at(0, 9, 0));
        respond(
            "yarın sabah 10'da müzik dersine gitmeyi hatırlat",
            Trigger::Wake,
        );
        gate::ran();
        respond("10 dakika sonra ışıkları kapat", Trigger::Wake);
        respond("zamanlayıcıyı iptal et", Trigger::Wake);
        respond("müzik modunu iptal et", Trigger::Wake);
        respond("yarın hava nasıl", Trigger::Wake);
        let ran = gate::ran();
        assert!(
            matches!(
                ran.as_slice(),
                [
                    Action::Later(_, _),
                    Action::CancelTimers,
                    Action::Mode(command::Mode::Off),
                    Action::Weather(_)
                ]
            ),
            "{ran:?}"
        );
        respond("hatırla: yarın 10'da toplantı var", Trigger::Wake);
        assert_eq!(last_line(), "Tamam, hatırlayacağım.");
        respond("10 dakika sonra ışıkları kapatmayı hatırlat", Trigger::Wake);
        assert_eq!(
            last_line(),
            "Tamam, bugün saat 09:10'da hatırlatacağım: ışıkları kapatmayı."
        );
        assert_eq!(gate::ran(), []);
        respond("Bugün ne var?", Trigger::Wake);
        assert!(
            last_line().starts_with("Bugün 1 işin var"),
            "{}",
            last_line()
        );
        memory::forget_all();
        memory::set_on(false);
        reset();
    }

    #[test]
    fn without_the_wake_word_no_reminder_is_set_or_told() {
        talking("Olur.");
        agenda::tests::set_clock(agenda::tests::at(0, 9, 0));
        for text in [
            "Yarın sabah 10'da toplantıyı hatırlat.",
            "Listeme süt ekle.",
            "Hatırlatıcılarım neler?",
            "Bugün ne var?",
            "Toplantı hatırlatıcısını iptal et.",
        ] {
            with(|s| s.window = Some(true));
            assert!(in_window(text), "{text}");
            assert_eq!(last_line(), NEEDS_NAME, "{text}");
        }
        // Talk that only sounds like the list goes on.
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        goes_on("Bugün bütün işlerimi hallettim.");
        assert_ne!(last_line(), NEEDS_NAME);
        respond("Hatırlatıcılarım neler?", Trigger::Wake);
        assert_eq!(last_line(), "Önümüzdeki günlerde bir işin yok.");
        reset();
    }

    #[test]
    fn a_failed_talk_download_leaves_the_voices_their_turn() {
        let mut ran = false;
        let voices = || {
            ran = true;
            Ok(())
        };
        assert_eq!(both(|| Err("a".into()), voices), Err("a".into()));
        assert!(ran);
        assert_eq!(
            both(|| Err("a".into()), || Err("b".into())),
            Err("a; b".into())
        );
        assert_eq!(both(|| Ok(()), || Ok(())), Ok(()));
    }

    #[test]
    fn talk_that_never_names_her_closes_the_window() {
        talking("Bilmem ki.");
        with_cloud();
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        let mut turns = 0;
        while with(|s| s.dialog.is_some()) {
            goes_on("Sen neden gittin?");
            talk::tests::run_jobs();
            turns += 1;
            assert!(turns < 9, "a TV keeps it going");
        }
        assert_eq!(turns, u32::from(LOOSE_TURNS));
        assert!(
            commands_log::recorded()
                .iter()
                .all(|l| l.0 != "Sen neden gittin?"),
            "maybe said to another"
        );
        // Nor does one that always takes up her words go on for ever.
        talking("Kahve güzel.");
        with_cloud();
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        turns = 0;
        while with(|s| s.dialog.is_some()) {
            goes_on("Kahve mi içtin?");
            talk::tests::run_jobs();
            turns += 1;
            assert!(turns <= u32::from(WINDOW_TURNS));
        }
        // A question of fact is not looked up for whoever asks it in the room.
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        cloud::sent();
        goes_on("Fransız devrimi ne zaman oldu?");
        talk::tests::run_jobs();
        assert!(cloud::sent().is_empty());
        for text in ["Peki Newton kim?", "Nyx, Einstein kim?"] {
            respond("Bugün çok yoruldum.", Trigger::Wake);
            talk::tests::run_jobs();
            goes_on(text);
            talk::tests::run_jobs();
            assert_eq!(cloud::sent().len(), 1, "{text}");
        }
        reset();
    }

    #[test]
    fn turning_the_talk_off_ends_the_listen_and_the_answer() {
        talking("Olur.");
        with_cloud();
        respond("Bugün çok yoruldum.", Trigger::Wake);
        talk::tests::run_jobs();
        with(|s| {
            s.dialog.iter_mut().for_each(|d| d.listening = true);
            s.heard = Some(State::Listening);
        });
        set_talk(false);
        assert!(with(|s| s.dialog.is_none()));
        assert_eq!(mood(), None);
        heard(0, utterance("Bu film güzel mi?"));
        assert!(cloud::sent().is_empty(), "words of the listen before");
        heard(0, Event::State(State::Idle));
        // One under way says nothing more.
        with(|s| s.talk = true);
        respond("Bugün çok yoruldum.", Trigger::Wake);
        set_talk(false);
        SHOWN.take();
        talk::tests::run_jobs();
        assert!(SHOWN.take().is_empty() && mood().is_none());
        reset();
    }

    #[test]
    fn a_deed_asked_for_goes_the_way_it_went_without_the_talk() {
        for text in [
            "Masaüstünü toplar mısın?",
            "İndirilenler klasörünü temizleyebilir misin?",
            "Masaüstündeki resimleri tarihe göre sıralasana",
            "Pencereleri küçültmez misin?",
        ] {
            talking("Olmaz.");
            with_cloud();
            respond(text, Trigger::Wake);
            assert_eq!(talk::tests::run_jobs(), 0, "{text}");
            assert_eq!(cloud::sent().len(), 1, "{text}");
        }
        for text in [
            "Bana bir fıkra anlatır mısın?",
            "Beni sever misin?",
            "Kahve içer misin?",
        ] {
            talking("Olmaz.");
            with_cloud();
            respond(text, Trigger::Wake);
            assert_eq!(talk::tests::run_jobs(), 1, "{text}");
            assert!(cloud::sent().is_empty(), "{text}");
        }
        reset();
    }

    #[test]
    fn an_order_for_later_or_after_an_event_is_refused_and_not_run() {
        reset();
        with_cloud();
        gate::ran();
        for (text, why) in [
            ("Birazdan müziği durdur.", when::LATER),
            ("Birazdan ışıkları kapat.", when::LATER),
            ("Sabah 7'de müziği aç.", when::LATER),
            ("Gece 12'de müziği durdur.", when::LATER),
            ("10'da ışıkları kapat.", when::LATER),
            ("Yarın ışıkları kapat.", when::LATER),
            ("Biraz sonra ekranı karart.", when::LATER),
            ("Birkaç dakika sonra oyun modunu aç.", when::LATER),
            ("Akşam bluetooth'u aç.", when::LATER),
            ("Haftaya wifi'yi aç.", when::LATER),
            ("10'da ekran parlaklığını artır.", when::LATER),
            ("Yarın ekran parlaklığını artır.", when::LATER),
            ("Uyuyunca müziği durdur.", when::UPON),
            ("Discord kapanınca ışığı kıs.", when::UPON),
            ("Oyun kapandığında ışıkları aç.", when::UPON),
            (
                "Discord kapandıktan 10 dakika sonra ışığı kapat.",
                when::UPON,
            ),
        ] {
            for by in [Trigger::Wake, Trigger::Hotkey] {
                respond(text, by);
                assert_eq!(gate::ran(), [], "{text}");
                assert_eq!(with(|s| s.pill.clone()), why, "{text}");
                assert!(cloud::sent().is_empty(), "{text}: nobody else can wait");
            }
        }
        for (text, action) in [
            ("Gece modunu kapat.", None),
            ("Müziği durdur.", Some(Action::Media(command::Media::Pause))),
            (
                "Akşama kadar müziği aç.",
                Some(Action::Media(command::Media::Play)),
            ),
        ] {
            gate::ran();
            respond(text, Trigger::Hotkey);
            assert_ne!(with(|s| s.pill.clone()), when::LATER, "{text}");
            if let Some(action) = action {
                assert_eq!(gate::ran(), [action], "{text}");
            }
        }
        // Neither does the cloud's answer to one the rules did not know.
        for (text, why) in [
            ("yarın odayı karart", when::LATER),
            ("annem gelince odayı karart", when::UPON),
        ] {
            with(|s| s.guess = Some((s.ticket, unmatched(text), text.into())));
            let ticket = with(|s| s.ticket);
            gate::ran();
            let dark = cloud::Help::Actions(vec![Action::Power(false)]);
            helped(ticket, Ok(Some(dark)));
            assert_eq!(gate::ran(), [], "{text}");
            assert_eq!(with(|s| s.pill.clone()), why, "{text}");
        }
        crate::timer::cancel();
        reset();
    }

    #[test]
    fn several_commands_of_the_cloud_run_in_turn_and_the_end_is_true() {
        routines::tests::fresh(&[]);
        let volume = |to| Action::SetVolume(to);
        act_all(vec![volume(10), volume(20), Action::Stop, volume(30)]);
        let ticket = with(|s| s.ticket);
        assert_eq!(gate::ran(), [volume(10)], "one at a time");
        finish(ticket, Ok("Tamam.".into()));
        assert_eq!(gate::ran(), [volume(20)]);
        shown();
        finish(ticket, Err("Ses aygıtı yok.".into()));
        assert_eq!(gate::ran(), [volume(30)], "one that fails holds none back");
        finish(ticket, Ok("Tamam.".into()));
        let end = "2 komutu yaptım, 1 komutu yapamadım. Ses aygıtı yok.";
        assert_eq!(with(|s| s.pill.clone()), end);
        assert_eq!(mood(), Some(NyxState::Error));

        act_all(vec![volume(10), volume(20)]);
        let ticket = with(|s| s.ticket);
        finish(ticket, Ok("Tamam.".into()));
        finish(ticket, Ok("Tamam.".into()));
        assert_eq!(with(|s| s.pill.clone()), "Tamam, 2 komutu yaptım.");
        assert_eq!(mood(), Some(NyxState::Happy));

        // A new sentence ends it, and what was not done is told.
        act_all(vec![volume(10), volume(20), volume(30)]);
        let ticket = with(|s| s.ticket);
        gate::ran();
        respond("Saat kaç?", Trigger::Hotkey);
        assert_eq!(gate::ran(), [Action::Time]);
        finish(ticket, Ok("Tamam.".into()));
        assert_eq!(gate::ran(), []);
        let told = with(|s| {
            s.held
                .iter()
                .any(|(_, line)| line.contains("2 komut yapılmadı"))
        });
        assert!(told || shown().join("|").contains("2 komut yapılmadı"));
        routines::tests::fresh(&[]);
    }

    #[test]
    fn an_order_put_off_or_forbidden_is_not_even_guessed() {
        for text in [
            "yarın ışıkları aç",
            "yarın vışılır pembe yap",
            "yarın ışıkları ka",
        ] {
            reset();
            gate::ran();
            respond(text, Trigger::Hotkey);
            let asks = with(|s| s.dialog.as_ref().is_some_and(|d| d.confirm.is_some()));
            assert!(!asks, "{text}");
            assert_eq!(gate::ran(), [], "{text}");
        }
        for text in [
            "sakın ışığı açma",
            "sakın ışıkları aç",
            "ışığı açma sakın",
            "Discord kapanınca ışığı açma",
        ] {
            reset();
            gate::ran();
            respond(text, Trigger::Hotkey);
            assert!(with(|s| s.dialog.is_none()), "{text}");
            assert_eq!(gate::ran(), [], "{text}");
            assert!(
                perhaps(text).is_none() && guesses(text).is_empty(),
                "{text}"
            );
            // The talk's model may tag it all the same.
            with(|s| s.guess = Some((s.ticket, unmatched(text), text.into())));
            let command = "light.on".to_owned();
            let remark = None;
            talked(with(|s| s.ticket), Said::Command { command, remark });
            assert_eq!(gate::ran(), [], "{text}");
            // So may the cloud.
            with(|s| s.guess = Some((s.ticket, unmatched(text), text.into())));
            let on = vec![Action::Power(true)];
            helped(with(|s| s.ticket), Ok(Some(cloud::Help::Actions(on))));
            assert_eq!(gate::ran(), [], "{text}");
        }
        reset();
    }

    #[test]
    fn what_the_user_said_no_to_is_not_run_for_a_model() {
        let light_off = || Action::Power(false);
        let answers: [fn(u64); 4] = [
            |t| guessed(t, Ok(Some(Action::Power(false)))),
            |t| {
                helped(
                    t,
                    Ok(Some(cloud::Help::Actions(vec![Action::Power(false)]))),
                )
            },
            |t| {
                let both = vec![Action::Time, Action::Power(false)];
                helped(t, Ok(Some(cloud::Help::Actions(both))));
            },
            |t| {
                let command = "light.off".to_owned();
                talked(
                    t,
                    Said::Command {
                        command,
                        remark: None,
                    },
                );
            },
        ];
        let text = "Işıkları ka";
        for answer in answers {
            reset();
            with_cloud();
            respond(text, Trigger::Hotkey);
            follow_up("Hayır.");
            follow_up("Hayır.");
            assert!(
                turned_down(text, &light_off()),
                "one of the two asked about"
            );
            gate::ran();
            answer(with(|s| s.ticket));
            assert_eq!(gate::ran(), []);
        }
        // Something else may be what was meant, and the same words said again start anew.
        reset();
        with_cloud();
        respond(text, Trigger::Hotkey);
        follow_up("Hayır.");
        follow_up("Hayır.");
        gate::ran();
        guessed(with(|s| s.ticket), Ok(Some(Action::Volume(-10))));
        assert_eq!(gate::ran(), [Action::Volume(-10)]);
        respond(text, Trigger::Hotkey);
        assert!(!turned_down(text, &light_off()));
        reset();
    }

    #[test]
    fn a_listen_puts_an_agent_s_sheet_away() {
        reset();
        let waits = crate::agents::tests::waits();
        wake(true);
        assert!(waits.try_recv().is_err(), "her own echo is no listen");
        with(|s| s.echo = false);
        wake(false);
        assert_eq!(waits.try_recv(), Ok(None));
        // The engine's hotkey brings no wake word.
        let waits = crate::agents::tests::waits();
        heard(0, Event::State(State::Listening));
        assert_eq!(waits.try_recv(), Ok(None));
        reset();
    }

    #[test]
    fn an_answer_without_her_name_starts_nothing_on_the_computer() {
        for text in [
            "Ekran görüntüsü al.",
            "Ofis ağına bağlan.",
            "Discord'u kıs.",
        ] {
            for typed in [false, true] {
                reset();
                ask_user("ışıkları yap", "Hangi renk?");
                with(|s| s.typed = typed);
                gate::held();
                follow_up(text);
                let started = !gate::held().is_empty();
                assert_eq!(started, typed, "{text}");
                assert_eq!(with(|s| s.pill == NEEDS_NAME), !typed, "{text}");
                assert!(with(|s| s.dialog.is_none()), "{text}");
            }
        }
        reset();
    }

    #[test]
    fn a_question_no_voice_says_stays_to_be_read_while_she_listens() {
        reset();
        let question = "Hangi renk olsun?";
        let listens = |engine: u64| {
            with(|s| {
                s.generation = engine;
                s.dialog = next_dialog(None, "ışığı ayarla");
                s.dialog.iter_mut().for_each(|d| d.listening = true);
            });
            show(NyxState::Listening, question, false);
            heard(engine, Event::State(State::Listening));
            with(|s| s.pill.clone())
        };
        let spoken = crate::speech::enabled();
        crate::speech::set_enabled(false);
        assert_eq!(listens(5), question);
        crate::speech::set_enabled(true);
        assert_eq!(listens(5), "Dinliyorum…", "it was heard");
        crate::speech::set_enabled(spoken);
        reset();
    }

    #[test]
    fn an_engine_without_a_model_that_came_later_is_behind() {
        let files = |whisper, seda| Files {
            vosk: true,
            whisper,
            seda,
        };
        let mut speech = Speech::default();
        assert!(speech.behind(&files(true, false)) && speech.behind(&files(false, true)));
        assert!(!speech.behind(&files(false, false)));
        (speech.whisper, speech.seda) = (true, true);
        assert!(!speech.behind(&files(true, true)));
        assert!(
            !speech.behind(&files(false, false)),
            "none gone is taken away"
        );
    }

    #[test]
    fn after_the_last_no_the_models_get_the_sentence_once() {
        reset();
        with_cloud();
        cloud::sent();
        commands_log::recorded();
        respond("Işıkları ka", Trigger::Hotkey);
        assert!(with(|s| s.dialog.is_some()), "asked first");
        assert!(cloud::sent().is_empty());
        follow_up("Hayır.");
        follow_up("Hayır.");
        assert!(with(|s| s.dialog.is_none()));
        assert_eq!(cloud::sent().len(), 1, "then the cloud is");
        let logged = commands_log::recorded();
        assert!(logged.iter().all(|r| r.1 == Tier::Question), "{logged:?}");
        let ticket = with(|s| s.ticket);
        helped(ticket, Ok(None));
        assert_eq!(
            with(|s| s.pill.clone()),
            GIVE_UP,
            "and not asked about again"
        );
        assert!(with(|s| s.dialog.is_none()));
        assert!(commands_log::recorded().contains(&("Işıkları ka".into(), Tier::None)));
        // What the models had already is not sent twice.
        with(|s| s.guess = Some((s.ticket, unmatched("Işıkları ka"), "Işıkları ka".into())));
        helped(with(|s| s.ticket), Ok(None));
        assert!(with(|s| s.dialog.is_some()));
        follow_up("Hayır.");
        follow_up("Hayır.");
        assert!(cloud::sent().is_empty() && with(|s| s.dialog.is_none()));
        reset();
    }
}
