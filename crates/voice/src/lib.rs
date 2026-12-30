//! Always-on wake words ("Nyx", "Kübra") and push-to-talk speech input, decoded locally.
//! Vosk listens for the wake word; Silero VAD ends a command and whisper transcribes it, with seda
//! on the CPU and then Vosk as fallbacks.

mod capture;
mod endpoint;
mod engine;
mod gate;
pub mod hers;
mod hold;
mod hotkey;
pub mod job;
pub mod llm;
mod meeting;
pub mod model;
mod names;
mod resample;
mod seda;
mod silero;
mod speaker;
mod tap;
mod vosk;
mod wake;
mod whisper;

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, LazyLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nyx_lang::Language;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

pub use capture::{Echo, cancel_echo, echo};
pub use endpoint::Complete;
pub use hold::{Chord, Hold, hands_free, hold_with};
pub use hotkey::{Hotkey, HotkeyError};
pub use model::{MODEL_URL, ensure_library, ensure_model};
pub use names::{NameHint, Names, name_hint};
pub use seda::Paths as SedaPaths;
pub use silero::Paths as VadPaths;
pub use silero::ensure as ensure_sherpa;
pub use speaker::Voiceprint;
pub use tap::Tap;
pub use wake::{Thresholds, WakeWord};
pub use whisper::{
    Paths as WhisperPaths, VRAM_NEEDED as WHISPER_VRAM, failed as whisper_failed, free_vram,
    loaded as whisper_loaded,
};

/// The most of one command or dictation that is heard, in milliseconds.
pub const LONGEST_MS: u32 = (whisper::MAX_AUDIO / 16) as u32;

/// 2.56 s of 20 ms frames between capture and recognition.
const RING: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Wake,
    Hotkey,
    /// [`Voice::listen`]: like a wake word, the command ends when the speech does.
    Listen,
    /// [`Voice::hold`]: words to be written, never a command.
    Dictate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Idle,
    Listening,
    Processing,
}

#[derive(Debug, Clone)]
pub enum Event {
    Wake {
        word: WakeWord,
        confidence: f32,
        at: Instant,
        /// Said over Nyx's own voice, which it cuts.
        over: bool,
    },
    /// "Dur" said alone over Nyx's own voice.
    Hush,
    /// The audio of the sentence that follows, or of a wake word nothing followed. Sent only
    /// while [`Tap`] is armed.
    Audio(Vec<i16>),
    Utterance {
        text: String,
        /// What Vosk heard when `text` is another model's and they differ; else empty.
        also: String,
        by: Trigger,
        confidence: f32,
        audio_ms: u32,
    },
    State(State),
    /// The user's own keys of the [`Chord`]; nothing is heard for it until [`Voice::hold`].
    Hold(Hold),
    /// The listen that [`Voice::hold`] gave this number begins: up to the next one, a dictation's
    /// states and words are its.
    Dictating(u32),
    Error(VoiceError),
    /// The microphone hears again after a [`VoiceError::Audio`] or [`VoiceError::MicSilent`].
    Microphone,
    /// [`echo`] changed.
    Echo,
}

/// What comes of a meeting that is written down, see [`Voice::meeting`].
#[derive(Debug, Clone)]
pub enum Meeting {
    /// What was said from `at` until a pause.
    Text { at: Instant, text: String },
    /// What was said from then until a pause could not be written.
    Lost(Instant),
    /// All that was heard until its end is written.
    Over,
    /// It could not begin.
    Failed(VoiceError),
}

#[derive(Debug, Clone)]
pub enum VoiceError {
    LibraryMissing(PathBuf),
    Library(String),
    ModelMissing(PathBuf),
    ModelLoad(PathBuf),
    WakeWordUnknown(WakeWord),
    Grammar,
    Audio(windows::core::Error),
    /// Nothing came from the microphone while a command was to be heard; the command is dropped.
    MicSilent,
    Hotkey(HotkeyError),
    /// The keys of the [`Chord`] cannot be watched; everything else still works.
    Hold(String),
    Download(String),
    Thread(String),
    NoAppData(windows::core::Error),
    /// libvosk rejected audio it was given.
    Decode,
    /// The whisper server failed; the command falls back to seda, else Vosk.
    Whisper(String),
    /// The language model's server failed; the sentence stays not understood.
    Llm(String),
    /// The language model needs more bytes of VRAM than are free; a smaller one, fewer layers on the
    /// GPU or a closed game may help.
    NoVram {
        free: u64,
        need: u64,
    },
}

impl fmt::Display for VoiceError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::LibraryMissing(path) => write!(f, "ses motoru yok: {}", path.display()),
            Self::Library(error) => write!(f, "ses motoru yüklenemedi: {error}"),
            Self::ModelMissing(path) => write!(f, "ses modeli yok: {}", path.display()),
            Self::ModelLoad(path) => write!(f, "ses modeli açılamadı: {}", path.display()),
            Self::WakeWordUnknown(word) => {
                write!(f, "modelin sözlüğünde uyandırma kelimesi yok: {word:?}")
            }
            Self::Grammar => f.write_str("tanıyıcı kurulamadı"),
            Self::Audio(error) => write!(f, "mikrofon: {error}"),
            Self::MicSilent => f.write_str("mikrofondan ses gelmiyor"),
            Self::Hotkey(error) => write!(f, "kısayol: {error}"),
            Self::Hold(error) => write!(f, "yazdırma kısayolu: {error}"),
            Self::Download(error) => write!(f, "model indirilemedi: {error}"),
            Self::Thread(error) => write!(f, "iş parçacığı başlatılamadı: {error}"),
            Self::NoAppData(error) => write!(f, "LocalAppData klasörü bulunamadı: {error}"),
            Self::Decode => f.write_str("ses çözümlenemedi"),
            Self::Whisper(error) => {
                write!(f, "whisper kullanılamadı, yedek tanıyıcı devrede: {error}")
            }
            Self::Llm(error) => write!(f, "yapay zekâ kullanılamadı: {error}"),
            Self::NoVram { free, need } => write!(
                f,
                "yapay zekâ ekran kartına sığmıyor: {} MB boş, {} MB gerekli",
                free >> 20,
                need >> 20
            ),
        }
    }
}

impl std::error::Error for VoiceError {}

#[derive(Debug, Clone)]
pub struct Config {
    pub model_dir: PathBuf,
    pub library: PathBuf,
    pub hotkey: Hotkey,
    pub thresholds: Thresholds,
    /// `None` keeps commands on Vosk and the energy gate.
    pub command: Option<CommandAsr>,
    /// Ends a command that is whole at a short pause and gives any other a longer one; `None`
    /// ends every command at the short pause.
    pub complete: Option<Complete>,
    /// Audio for telling who spoke; unarmed, nothing is held.
    pub tap: Tap,
}

/// The place in [`Language::ALL`] of the language commands are spoken in.
static LANGUAGE: AtomicU8 = AtomicU8::new(0);

/// Takes commands and dictation in `language` from the next one on. The wake words, and all that is
/// said to Kübra, stay Turkish.
pub fn speak(language: Language) {
    LANGUAGE.store(language.index() as u8, Ordering::Relaxed);
}

pub(crate) fn language() -> Language {
    let at = usize::from(LANGUAGE.load(Ordering::Relaxed));
    Language::ALL.get(at).copied().unwrap_or_default()
}

/// Silero VAD ends a command and a `whisper-server` child transcribes it.
#[derive(Debug, Clone)]
pub struct CommandAsr {
    pub whisper: whisper::Paths,
    pub vad: silero::Paths,
    /// Decodes commands on the CPU while whisper cannot.
    pub seda: seda::Paths,
    /// The same while English is spoken.
    pub seda_english: seda::Paths,
    /// Whisper runs on the GPU only; while this is off or VRAM is short, commands fall back to seda.
    /// The hub turns it off while a game runs.
    pub gpu: bool,
    /// The server and VAD are unloaded after this long without a command.
    pub idle_unload: Duration,
    /// The user's own names, read for each command. The hub keeps a clone, sets it at any time and
    /// clears it while Kübra's code is spoken.
    pub hint: NameHint,
}

impl CommandAsr {
    pub fn under(models: &std::path::Path) -> Self {
        Self {
            whisper: whisper::Paths::under(models),
            vad: silero::Paths::under(models),
            seda: seda::Paths::under(models),
            seda_english: seda::Paths::english(models),
            gpu: true,
            idle_unload: Duration::from_secs(10 * 60),
            hint: NameHint::default(),
        }
    }

    /// Downloads and verifies the whisper model, the CUDA server build, sherpa-onnx, Silero and
    /// what stands in for whisper in `language`; seda always, as Kübra hears only Turkish.
    pub fn ensure(&self, language: Language) -> Result<(), VoiceError> {
        silero::ensure(&self.vad)?;
        seda::ensure(&self.seda)?;
        if language == Language::English {
            seda::ensure_english(&self.seda_english)?;
        }
        whisper::ensure(&self.whisper)
    }

    /// What stands in for whisper in `language`.
    pub fn spare(&self, language: Language) -> &seda::Paths {
        match language {
            Language::Turkish => &self.seda,
            Language::English => &self.seda_english,
        }
    }
}

impl Config {
    /// Default paths under `%LOCALAPPDATA%\GearTech\Nyx\models`, resolved through the shell, never relative.
    pub fn new() -> Result<Self, VoiceError> {
        let models = local_app_data()?.join(r"GearTech\Nyx\models");
        Ok(Self {
            model_dir: models.join("vosk-model-small-tr-0.3"),
            library: models.join(r"vosk\libvosk.dll"),
            hotkey: Hotkey::default(),
            thresholds: Thresholds::default(),
            command: Some(CommandAsr::under(&models)),
            complete: None,
            tap: Tap::default(),
        })
    }
}

/// The screen agent's models, as the weights and the projector under the models folder: the one it
/// loads, and the smaller one it takes when that does not fit. nyxfall.exe loads them and the hub
/// looks whether they are there.
pub const SCREEN_MODEL: [&str; 2] = [
    r"nyxfall\UI-TARS-1.5-7B.Q4_K_M.gguf",
    r"nyxfall\UI-TARS-1.5-7B.mmproj-Q8_0.gguf",
];
pub const SCREEN_MODEL_SMALL: [&str; 2] = [
    r"nyxfall\Holo2-4B.Q4_K_M.gguf",
    r"nyxfall\Holo2-4B.mmproj-Q8_0.gguf",
];
/// VRAM their context and image encoder need on top of the files.
pub const SCREEN_VRAM_MARGIN: u64 = 1 << 30;

/// The bytes "Modelleri indir" fetches for spoken commands in `language` when none of it is
/// there yet.
pub fn download_size(language: Language) -> u64 {
    let artifacts = [
        model::LIBRARY,
        model::VOSK,
        silero::LIBRARY,
        silero::MODEL,
        whisper::MODEL,
        whisper::SERVER_GPU,
        llm::MODEL,
        llm::SERVER,
    ];
    artifacts
        .iter()
        .chain(seda::FILES.iter().map(|(_, artifact)| artifact))
        .chain((language == Language::English).then_some(&seda::ENGLISH))
        .map(|artifact| artifact.size)
        .sum()
}

pub fn local_app_data() -> Result<PathBuf, VoiceError> {
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None)
            .map_err(VoiceError::NoAppData)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        text.map(PathBuf::from)
            .map_err(|_| VoiceError::NoAppData(windows::core::Error::empty()))
    }
}

#[allow(
    clippy::large_enum_variant,
    reason = "frames fill the ring; boxing them would allocate 50 times a second"
)]
pub(crate) enum Input {
    Frame([i16; gate::FRAME]),
    HotkeyDown,
    HotkeyUp,
    /// `turn` counts the presses, so that the end of one never ends another.
    Dictate {
        turn: u32,
        /// It goes on over pauses, see [`Voice::hold`].
        free: bool,
    },
    /// Whether what was said since the [`Input::Dictate`] of `turn` is wanted.
    DictateEnd {
        turn: u32,
        keep: bool,
    },
    /// How long to wait for speech to begin, and whether it is Kübra's code.
    Listen {
        wait: Duration,
        code: bool,
    },
    Cancel,
    Phrases(Vec<String>),
    Gpu(bool),
    /// Where the words of a meeting go from now on; `None` ends it.
    Meeting(Option<Sender<Meeting>>),
    Stop,
}

/// The microphone's loudness while a command is heard, as 32 bits.
static MIC: AtomicU32 = AtomicU32::new(0);

fn set_mic_level(level: f32) {
    MIC.store(level.to_bits(), Ordering::Relaxed);
}

/// When the engine last took a frame of the microphone, and when one last held any sound, in
/// milliseconds since [`BEGAN`]; 0 is never.
static FRAME_AT: AtomicU64 = AtomicU64::new(0);
static SOUND_AT: AtomicU64 = AtomicU64::new(0);
static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Notes that a frame came. A muted or blocked microphone sends zeros, a quiet room does not.
fn note_frame(frame: &[i16]) {
    let now = BEGAN.elapsed().as_millis() as u64 + 1;
    FRAME_AT.store(now, Ordering::Relaxed);
    if frame.iter().any(|sample| sample.unsigned_abs() > 1) {
        SOUND_AT.store(now, Ordering::Relaxed);
    }
}

/// A stopped engine hears nothing, so what it heard is no news of the next one.
fn forget_frames() {
    FRAME_AT.store(0, Ordering::Relaxed);
    SOUND_AT.store(0, Ordering::Relaxed);
}

/// How long ago the running engine got a frame of the microphone, and one with any sound in it;
/// `None` while it got none.
pub fn mic_heard() -> (Option<Duration>, Option<Duration>) {
    let ago = |at: &AtomicU64| match at.load(Ordering::Relaxed) {
        0 => None,
        at => Some(BEGAN.elapsed().saturating_sub(Duration::from_millis(at))),
    };
    (ago(&FRAME_AT), ago(&SOUND_AT))
}

/// How loud the microphone hears, 0 to 1, while a command is heard; 0 otherwise. The engine
/// writes it at every 20 ms frame, so a reader polls it at its own frame rate.
pub fn mic_level() -> f32 {
    f32::from_bits(MIC.load(Ordering::Relaxed))
}

/// Runs capture, recognition and the hotkey on their own threads until dropped.
pub struct Voice {
    input: SyncSender<Input>,
    engine: Option<JoinHandle<()>>,
    hotkey: hotkey::Listener,
    /// `None` when the keys of the [`Chord`] could not be watched, which was told.
    _hold: Option<hold::Listener>,
    /// Counts the calls of [`Voice::hold`].
    turn: AtomicU32,
    cancelled: Arc<AtomicBool>,
}

impl Voice {
    /// Missing libvosk or model arrive as `Event::Error`; the hotkey then reports the same error.
    pub fn start(config: Config) -> Result<(Self, Receiver<Event>), VoiceError> {
        let (events_tx, events) = mpsc::channel();
        let (input, inputs) = mpsc::sync_channel(RING);
        let hotkey = hotkey::Listener::start(config.hotkey, input.clone(), events_tx.clone())?;
        let hold = hold::Listener::start(events_tx.clone())
            .inspect_err(|error| {
                let _ = events_tx.send(Event::Error(error.clone()));
            })
            .ok();
        let engine_input = input.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let engine = thread::Builder::new()
            .name("nyx-voice".into())
            .spawn(move || engine::run(config, inputs, engine_input, events_tx, flag))
            .map_err(|error| VoiceError::Thread(error.to_string()))?;
        Ok((
            Self {
                input,
                engine: Some(engine),
                hotkey,
                _hold: hold,
                turn: AtomicU32::new(0),
                cancelled,
            },
            events,
        ))
    }

    /// Restricts utterance recognition to these phrases; an empty list returns to free decoding.
    pub fn set_phrases(&self, phrases: Vec<String>) {
        // Fails only once the engine has stopped, when phrases no longer matter.
        let _ = self.input.send(Input::Phrases(phrases));
    }

    /// Keeps commands off whisper, on seda and the CPU, and frees the GPU while `false`, e.g. while
    /// a game runs.
    pub fn set_gpu(&self, gpu: bool) {
        // Fails only once the engine has stopped.
        let _ = self.input.send(Input::Gpu(gpu));
    }

    /// Starts a command as the wake word would, for a button; missing models arrive as `Event::Error`.
    /// Never blocks: `false` when the engine is busy transcribing or has stopped.
    pub fn listen(&self) -> bool {
        self.listen_for(engine::WAIT_FOR_COMMAND)
    }

    /// [`Voice::listen`] that waits `wait` for speech to begin.
    pub fn listen_for(&self, wait: Duration) -> bool {
        self.input
            .try_send(Input::Listen { wait, code: false })
            .is_ok()
    }

    /// [`Voice::listen`] for a spoken code: at most 8 s, ended by silence alone, and its words are
    /// never handed to [`Config::complete`].
    pub fn listen_code(&self) -> bool {
        let wait = engine::WAIT_FOR_COMMAND;
        self.input
            .try_send(Input::Listen { wait, code: true })
            .is_ok()
    }

    /// Hears words to be written until [`Voice::let_go`], as for the held hotkey. Never blocks:
    /// `None` when the engine is busy transcribing or has stopped, else its number for
    /// [`Event::Dictating`]. A `free` one is written piece by piece at each pause, so it may be longer
    /// than [`LONGEST_MS`]; its words still come together, once it is let go.
    pub fn hold(&self, free: bool) -> Option<u32> {
        let turn = self.turn.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        let taken = self.input.try_send(Input::Dictate { turn, free });
        taken.is_ok().then_some(turn)
    }

    /// Ends [`Voice::hold`], with an utterance if `keep`. Never blocks, and never gets lost.
    pub fn let_go(&self, keep: bool) {
        let turn = self.turn.load(Ordering::Relaxed);
        self.surely(Input::DictateEnd { turn, keep });
    }

    /// Writes down what is said from now on as a meeting and sends it to `notes`, or ends that
    /// with `None`. Commands go on as before. A stopped engine closes `notes` without
    /// [`Meeting::Over`]. Never blocks, and never gets lost.
    pub fn meeting(&self, notes: Option<Sender<Meeting>>) {
        self.surely(Input::Meeting(notes));
    }

    fn surely(&self, input: Input) {
        if let Err(TrySendError::Full(input)) = self.input.try_send(input) {
            // Behind the frames that wait, so the last words are heard first.
            let sender = self.input.clone();
            let _ = thread::Builder::new()
                .name("nyx-voice-let-go".into())
                .spawn(move || {
                    // Fails only once the engine has stopped.
                    let _ = sender.send(input);
                });
        }
    }

    /// Drops the command being heard or transcribed, if any, without an utterance. Never blocks,
    /// and a busy engine still sees it once it is free.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        // A full ring means frames are queued, and the next one already wakes the engine.
        let _ = self.input.try_send(Input::Cancel);
    }

    /// [`Voice::set_gpu`] for a thread that must not wait; `false` when it did not get through.
    pub fn try_set_gpu(&self, gpu: bool) -> bool {
        self.input.try_send(Input::Gpu(gpu)).is_ok()
    }

    pub fn set_hotkey(&self, hotkey: Hotkey) -> Result<(), HotkeyError> {
        self.hotkey.set(hotkey)
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        let _ = self.input.send(Input::Stop);
        if let Some(engine) = self.engine.take() {
            let _ = engine.join();
        }
    }
}
