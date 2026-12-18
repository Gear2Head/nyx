//! Always-on wake words ("Nyx", "Kübra") and push-to-talk speech input, decoded locally with Vosk.

mod capture;
mod engine;
mod gate;
mod hotkey;
mod model;
mod resample;
mod vosk;
mod wake;

use std::fmt;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

pub use hotkey::{Hotkey, HotkeyError};
pub use model::{MODEL_URL, ensure_model};
pub use wake::{Thresholds, WakeWord};

/// 2.56 s of 20 ms frames between capture and recognition.
const RING: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Wake,
    Hotkey,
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
    },
    Utterance {
        text: String,
        by: Trigger,
        confidence: f32,
        audio_ms: u32,
    },
    State(State),
    Error(VoiceError),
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
    Hotkey(HotkeyError),
    Download(String),
    Thread(String),
    NoAppData(windows::core::Error),
    /// libvosk rejected audio it was given.
    Decode,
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
            Self::Hotkey(error) => write!(f, "kısayol: {error}"),
            Self::Download(error) => write!(f, "model indirilemedi: {error}"),
            Self::Thread(error) => write!(f, "iş parçacığı başlatılamadı: {error}"),
            Self::NoAppData(error) => write!(f, "LocalAppData klasörü bulunamadı: {error}"),
            Self::Decode => f.write_str("ses çözümlenemedi"),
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
        })
    }
}

fn local_app_data() -> Result<PathBuf, VoiceError> {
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
    Phrases(Vec<String>),
    Stop,
}

/// Runs capture, recognition and the hotkey on their own threads until dropped.
pub struct Voice {
    input: SyncSender<Input>,
    engine: Option<JoinHandle<()>>,
    hotkey: hotkey::Listener,
}

impl Voice {
    /// Missing libvosk or model arrive as `Event::Error`; the hotkey then reports the same error.
    pub fn start(config: Config) -> Result<(Self, Receiver<Event>), VoiceError> {
        let (events_tx, events) = mpsc::channel();
        let (input, inputs) = mpsc::sync_channel(RING);
        let hotkey = hotkey::Listener::start(config.hotkey, input.clone(), events_tx.clone())?;
        let engine_input = input.clone();
        let engine = thread::Builder::new()
            .name("nyx-voice".into())
            .spawn(move || engine::run(config, inputs, engine_input, events_tx))
            .map_err(|error| VoiceError::Thread(error.to_string()))?;
        Ok((
            Self {
                input,
                engine: Some(engine),
                hotkey,
            },
            events,
        ))
    }

    /// Restricts utterance recognition to these phrases; an empty list returns to free decoding.
    pub fn set_phrases(&self, phrases: Vec<String>) {
        // Fails only once the engine has stopped, when phrases no longer matter.
        let _ = self.input.send(Input::Phrases(phrases));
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
