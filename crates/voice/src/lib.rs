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

impl Default for Config {
    fn default() -> Self {
        let models = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(r"GearTech\Nyx\models");
        Self {
            model_dir: models.join("vosk-model-small-tr-0.3"),
            library: models.join(r"vosk\libvosk.dll"),
            hotkey: Hotkey::default(),
            thresholds: Thresholds::default(),
        }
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    use super::*;

    fn cpu_and_rss() -> (Duration, f64) {
        let (mut created, mut exited, mut kernel, mut user) = Default::default();
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
            .expect("process times");
            assert!(K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size).as_bool());
        }
        let ticks =
            |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        let cpu = Duration::from_nanos((ticks(kernel) + ticks(user)) * 100);
        (cpu, counters.WorkingSetSize as f64 / 1_048_576.0)
    }

    #[test]
    #[ignore = "listens to the real microphone for 30 s"]
    fn idle_cost() {
        let (_, before) = cpu_and_rss();
        let (voice, events) = Voice::start(Config::default()).expect("start");
        std::thread::sleep(Duration::from_secs(5));
        let (cpu_start, rss) = cpu_and_rss();
        std::thread::sleep(Duration::from_secs(30));
        let (cpu_end, rss_end) = cpu_and_rss();
        drop(voice);
        let heard: Vec<Event> = events.try_iter().collect();
        println!("events {heard:?}");
        println!(
            "idle cpu {:.3} % of one core, rss {before:.1} -> {rss:.1} -> {rss_end:.1} MB",
            (cpu_end - cpu_start).as_secs_f64() / 30.0 * 100.0
        );
    }
}
