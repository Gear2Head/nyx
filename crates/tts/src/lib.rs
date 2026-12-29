//! Nyx speaks: local neural voices through `audiocpp_server` children, the Windows voice as the
//! last fallback. One thread synthesises and plays; a new reply or [`Speaker::stop`] cuts the
//! current one within a few milliseconds. Servers load on demand and go after two idle minutes.

mod english;
mod play;
mod sapi;
mod server;
mod store;
mod stretch;
pub mod text;

use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

use nyx_lang::Language;
use nyx_voice::hers::HERS;
use play::Output;
pub use server::Paths;
use server::{Key, Model, Sidecar};
use stretch::Stretch;

/// A server unused this long is stopped, so nothing stays in RAM or VRAM while Nyx is quiet.
pub const IDLE_UNLOAD: Duration = Duration::from_secs(120);
/// A voice whose server failed is skipped this long, so each reply does not wait on it again.
const BROKEN_PAUSE: Duration = Duration::from_secs(60);
const IDLE_CHECK: Duration = Duration::from_secs(5);
/// Windows takes a moment to name another speaker once one is gone.
const REOPEN_AFTER: Duration = Duration::from_millis(300);
const MAX_REFERENCE_TEXT: u64 = 2048;
const NO_TURKISH: &str = "Windows'ta Türkçe ses yok, başka dilin sesi okuyor. Windows Ayarları > Zaman ve dil > Konuşma'dan Türkçe sesi ekle.";
const NO_ENGLISH: &str = "Windows'ta İngilizce ses yok, başka dilin sesi okuyor. Windows Ayarları > Zaman ve dil > Konuşma'dan İngilizce sesi ekle.";
/// After the last sound, the room may still carry it to the microphone this long.
pub const ECHO_TAIL: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// VoxCPM2 cloning a reference recording with its transcript.
    Vox {
        model: Model,
        reference: &'static str,
    },
    /// Pocket with a reference recording under `refs`.
    Pocket {
        reference: &'static str,
    },
    /// Pocket with one of the voices its Turkish model ships.
    PocketBuiltin {
        file: &'static str,
    },
    Windows,
}

impl Kind {
    /// Whether it can read `language`. The model of Pocket knows only Turkish; VoxCPM2 is taught in
    /// thirty languages and keeps the voice of its reference in each.
    fn speaks(self, language: Language) -> bool {
        match self {
            Kind::Vox { .. } | Kind::Windows => true,
            Kind::Pocket { .. } | Kind::PocketBuiltin { .. } => language == Language::Turkish,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub detail: &'static str,
    kind: Kind,
}

pub const DEFAULT_VOICE: &str = "nyx";
/// Nyx's own recording; the one that a public stand-in may replace.
const NYX: &str = "designB_ref";
/// What is said in the stand-in, as its publisher writes it.
const STAND_IN_TEXT: &str = "Merhaba, ben bir Türkçe konuşma sentezleme modeliyim. Metinleri bilgisayarınızda, internet bağlantısı olmadan seslendirebilirim.";
const WINDOWS: &str = "windows";

/// Every voice, in the order the picker shows them.
pub const VOICES: [VoiceSpec; 8] = [
    VoiceSpec {
        id: DEFAULT_VOICE,
        name: "Nyx Doğal",
        detail: "En doğal ses; ekran kartında çalışır",
        kind: Kind::Vox {
            model: Model::VoxQ8,
            reference: NYX,
        },
    },
    VoiceSpec {
        id: "nyx-light",
        name: "Nyx Doğal (hafif)",
        detail: "Daha az ekran kartı belleği",
        kind: Kind::Vox {
            model: Model::VoxQ4,
            reference: NYX,
        },
    },
    VoiceSpec {
        id: "ahenk",
        name: "Ahenk",
        detail: "Sakin bir kadın sesi",
        kind: Kind::Vox {
            model: Model::VoxQ8,
            reference: "f_ahenk_ref",
        },
    },
    VoiceSpec {
        id: "nyx-fast",
        name: "Nyx Hızlı",
        detail: "En çabuk yanıt; oyunda işlemcide çalışır",
        kind: Kind::Pocket {
            reference: "f_v01_cut24k.wav",
        },
    },
    VoiceSpec {
        id: "pocket-1",
        name: "Pocket Kadın 1",
        detail: "Hızlı",
        kind: Kind::PocketBuiltin {
            file: "female_1.wav",
        },
    },
    VoiceSpec {
        id: "pocket-2",
        name: "Pocket Kadın 2",
        detail: "Hızlı",
        kind: Kind::PocketBuiltin {
            file: "female_2.wav",
        },
    },
    VoiceSpec {
        id: "pocket-3",
        name: "Pocket Kadın 3",
        detail: "Hızlı",
        kind: Kind::PocketBuiltin {
            file: "female_3.wav",
        },
    },
    VoiceSpec {
        id: WINDOWS,
        name: "Windows sesi",
        detail: "Her zaman var, daha yapay",
        kind: Kind::Windows,
    },
];

/// Where a failed voice falls to: the fast local ones first, Windows last.
const FALLBACK: [&str; 8] = [
    "nyx-fast",
    "pocket-1",
    "pocket-2",
    "pocket-3",
    "nyx-light",
    DEFAULT_VOICE,
    "ahenk",
    WINDOWS,
];

/// What the user chose; kept in the hub's settings file.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Replies are spoken, not only shown.
    pub on: bool,
    pub voice: String,
    /// Percent of normal tempo.
    pub speed: u16,
    /// Percent of normal pitch.
    pub pitch: u16,
}

pub const SPEED: (u16, u16) = (70, 150);
pub const PITCH: (u16, u16) = (80, 125);

impl Default for Prefs {
    fn default() -> Self {
        Self {
            on: true,
            voice: DEFAULT_VOICE.into(),
            speed: 100,
            pitch: 100,
        }
    }
}

impl Prefs {
    fn speed(&self) -> f64 {
        f64::from(self.speed.clamp(SPEED.0, SPEED.1)) / 100.0
    }

    fn pitch(&self) -> f64 {
        f64::from(self.pitch.clamp(PITCH.0, PITCH.1)) / 100.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    Server(Key),
    Windows,
}

/// How `voice` can run now, if at all: VoxCPM only on a free GPU with room, Pocket on the CPU
/// when the GPU is off or full.
fn route(kind: Kind, gpu: bool, vram: Option<u64>, loaded: &[Key]) -> Option<Route> {
    let fits = |model: Model| {
        let key = Key { model, gpu: true };
        gpu && (loaded.contains(&key) || vram.is_none_or(|free| free >= model.vram()))
    };
    match kind {
        Kind::Vox { model, .. } => fits(model).then_some(Route::Server(Key { model, gpu: true })),
        Kind::Pocket { .. } | Kind::PocketBuiltin { .. } => Some(Route::Server(Key {
            model: Model::Pocket,
            gpu: fits(Model::Pocket),
        })),
        Kind::Windows => Some(Route::Windows),
    }
}

/// The voices to try for one reply, in order: the chosen one, then [`FALLBACK`], skipping voices
/// whose files are missing, that cannot run now, or whose server failed lately.
fn plan(
    chosen: &str,
    present: &[bool],
    gpu: bool,
    vram: Option<u64>,
    loaded: &[Key],
    broken: &[Key],
) -> Vec<(usize, Route)> {
    let index = |id: &str| VOICES.iter().position(|v| v.id == id);
    let first = index(chosen).or_else(|| index(DEFAULT_VOICE));
    let mut order = Vec::new();
    for i in first
        .into_iter()
        .chain(FALLBACK.iter().filter_map(|id| index(id)))
    {
        if order.iter().any(|(seen, _)| *seen == i) || !present.get(i).copied().unwrap_or(false) {
            continue;
        }
        match route(VOICES[i].kind, gpu, vram, loaded) {
            Some(Route::Server(key)) if broken.contains(&key) => {}
            Some(route) => order.push((i, route)),
            None => {}
        }
    }
    order
}

impl Paths {
    /// `%LOCALAPPDATA%\GearTech\Nyx\models\tts`, or the old bench folder until [`migrate`] has
    /// copied the voices over.
    pub fn new() -> Result<Self, String> {
        let local = nyx_voice::local_app_data().map_err(|e| e.to_string())?;
        Ok(store::choose(&local))
    }

    /// What a VoxCPM voice clones: its own recording with the file of its transcript, or for Nyx
    /// the stand-in, whose transcript is [`STAND_IN_TEXT`].
    fn recording(&self, reference: &str) -> Option<(PathBuf, Option<PathBuf>)> {
        let [wav, text] = ["wav", "txt"].map(|end| self.reference(&format!("{reference}.{end}")));
        if wav.is_file() && text.is_file() {
            return Some((wav, Some(text)));
        }
        let stand_in = self.stand_in();
        (reference == NYX && stand_in.is_file()).then_some((stand_in, None))
    }

    fn reference_wav(&self, kind: Kind) -> Option<PathBuf> {
        match kind {
            Kind::Vox { reference, .. } => self.recording(reference).map(|(wav, _)| wav),
            Kind::Pocket { reference } => Some(self.reference(reference)),
            Kind::PocketBuiltin { file } => self.pocket_voice(file),
            Kind::Windows => None,
        }
    }

    /// Whether every file `voice` needs is on disk.
    fn present(&self, voice: &VoiceSpec) -> bool {
        let model = match voice.kind {
            Kind::Vox { model, .. } => model,
            Kind::Pocket { .. } | Kind::PocketBuiltin { .. } => Model::Pocket,
            Kind::Windows => return true,
        };
        self.server().is_file()
            && self.model(model).is_file()
            && self.reference_wav(voice.kind).is_some_and(|p| p.is_file())
    }
}

/// Copies the voices from the old bench folder to `models\tts` once; a later start uses them
/// there. Slow (gigabytes), so never on the UI thread. Returns how many files it copied.
pub fn migrate() -> Result<usize, String> {
    let local = nyx_voice::local_app_data().map_err(|e| e.to_string())?;
    store::migrate(&local).map_err(|e| e.to_string())
}

/// Copies the voices from the bench folder, then downloads the missing ones that have a public
/// source; minutes to hours, so never on the UI thread.
pub fn install() -> Result<(), String> {
    let local = nyx_voice::local_app_data().map_err(|e| e.to_string())?;
    store::install(&local)
}

pub use store::download_size;

/// The voices whose files are there, for the picker.
pub fn voices(paths: &Paths) -> Vec<&'static VoiceSpec> {
    VOICES.iter().filter(|v| paths.present(v)).collect()
}

/// Why the chosen voice does not speak on this computer and which one does instead; `None` while
/// nothing is in its way.
pub fn explain(paths: &Paths, chosen: &str) -> Option<String> {
    explained(paths, chosen, cuda())
}

fn explained(paths: &Paths, chosen: &str, cuda: bool) -> Option<String> {
    let find = |id: &str| VOICES.iter().find(|v| v.id == id);
    let voice = find(chosen).or_else(|| find(DEFAULT_VOICE))?;
    let why = if matches!(voice.kind, Kind::Vox { .. }) && !cuda {
        "NVIDIA ekran kartı ve sürücüsü ister"
    } else if paths.present(voice) {
        return None;
    } else if store::downloadable(paths, voice) {
        "henüz inmedi; Modelleri indir"
    } else {
        "bu bilgisayarda yok ve açık bir indirme adresi de yok"
    };
    let present: Vec<bool> = VOICES.iter().map(|v| paths.present(v)).collect();
    let (next, _) = *plan(voice.id, &present, cuda, None, &[], &[]).first()?;
    Some(format!(
        "{} {why}. Yerine {} konuşur.",
        voice.name, VOICES[next].name
    ))
}

/// Whether NVIDIA's driver is there, without which the servers have no graphics card.
fn cuda() -> bool {
    nyx_voice::model::system_tool("nvcuda.dll").is_file()
}

enum Job {
    Say {
        text: String,
        language: Language,
        prefs: Prefs,
        generation: u64,
    },
    Warm(Prefs, Language),
    Gpu(bool),
}

#[derive(Default)]
struct Shared {
    /// Bumped by every new reply and stop; work of an older number ends.
    generation: AtomicU64,
    /// [`Speaker::level`] as `f32` bits.
    level: AtomicU32,
    /// The last reply that was heard, by its generation; 0 before the first.
    heard: AtomicU64,
    /// The last reply that ran to its end without being heard, by its generation.
    failed: AtomicU64,
    speaking: AtomicBool,
    /// When the last reply went quiet, in ms after `epoch`; 0 before the first.
    quiet_at: AtomicU64,
    epoch: Option<Instant>,
    /// The socket of the running request, shut down to interrupt it.
    socket: Mutex<Option<TcpStream>>,
}

impl Shared {
    fn interrupt(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        if let Ok(slot) = self.socket.lock()
            && let Some(socket) = slot.as_ref()
        {
            // Already closed is fine; the request ends either way.
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    /// The reply `generation` is over; neither heard nor cut, it could not be played.
    fn ended(&self, generation: u64) {
        if self.generation.load(Ordering::Acquire) == generation
            && self.heard.load(Ordering::Relaxed) != generation
        {
            self.failed.store(generation, Ordering::Relaxed);
        }
    }

    /// A piece of the reply `generation` is `level` loud; `running` once the device plays.
    fn sounds(&self, generation: u64, level: f32, running: bool) {
        self.level.store(level.to_bits(), Ordering::Relaxed);
        if running && level > 0.0 {
            self.heard.store(generation, Ordering::Relaxed);
        }
    }
}

pub struct Speaker {
    jobs: Option<mpsc::Sender<Job>>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

type Notice = Box<dyn Fn(String) + Send>;

impl Speaker {
    /// Starts the speech thread. `notice` hears why a voice was skipped, once per reason.
    pub fn new(paths: Paths, notice: impl Fn(String) + Send + 'static) -> std::io::Result<Self> {
        let (jobs, inbox) = mpsc::channel();
        let shared = Arc::new(Shared {
            epoch: Some(Instant::now()),
            ..Shared::default()
        });
        let worker = Worker {
            paths,
            speaker: Box::new(Output::open),
            shared: shared.clone(),
            servers: Vec::new(),
            broken: Vec::new(),
            gpu: true,
            notice: Box::new(notice),
            told: String::new(),
        };
        let thread = thread::Builder::new()
            .name("nyx-tts".into())
            .spawn(move || worker.run(inbox))?;
        Ok(Self {
            jobs: Some(jobs),
            shared,
            thread: Some(thread),
        })
    }

    /// One without a voice, for tests.
    pub fn mute() -> Self {
        Self {
            jobs: None,
            shared: Arc::default(),
            thread: None,
        }
    }

    /// The line handed over last begins to sound, for tests of a [`Speaker::mute`].
    pub fn sound(&self) {
        self.shared.sounds(self.line(), 0.5, true);
    }

    /// Speaks `text`, which is in `language`, cutting whatever is being said.
    pub fn say(&self, text: &str, language: Language, prefs: &Prefs) {
        self.shared.interrupt();
        let generation = self.shared.generation.load(Ordering::Acquire);
        self.send(Job::Say {
            text: text.to_owned(),
            language,
            prefs: prefs.clone(),
            generation,
        });
    }

    /// Stops speaking at once.
    pub fn stop(&self) {
        self.shared.interrupt();
    }

    /// Loads the chosen voice's server, for a reply that is about to come.
    pub fn warm(&self, prefs: &Prefs, language: Language) {
        self.send(Job::Warm(prefs.clone(), language));
    }

    /// With the GPU off (a game or a full-screen window), only Pocket on the CPU and Windows speak.
    pub fn set_gpu(&self, on: bool) {
        self.send(Job::Gpu(on));
    }

    /// The loudness of what is heard now, 0..1, for a mouth to follow.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level.load(Ordering::Relaxed))
    }

    /// The reply handed over last, or the stop after it, for [`Speaker::heard`].
    pub fn line(&self) -> u64 {
        self.shared.generation.load(Ordering::Acquire)
    }

    /// Whether `line` itself was heard last, and not what it cut or what cut it.
    pub fn heard(&self, line: u64) -> bool {
        line > 0 && self.shared.heard.load(Ordering::Relaxed) == line
    }

    /// Whether `line` is over and none of it was heard, though nothing cut it.
    pub fn failed(&self, line: u64) -> bool {
        line > 0 && self.shared.failed.load(Ordering::Relaxed) == line
    }

    /// The line handed over last ends without a sound, for tests of a [`Speaker::mute`].
    pub fn fail(&self) {
        self.shared.ended(self.line());
    }

    /// Speaking now, or quiet for less than [`ECHO_TAIL`], so the microphone may still hear it.
    pub fn speaking(&self) -> bool {
        let quiet_at = self.shared.quiet_at.load(Ordering::Relaxed);
        let quiet_for = self.shared.epoch.map(|epoch| {
            epoch
                .elapsed()
                .saturating_sub(Duration::from_millis(quiet_at))
        });
        audible(
            self.shared.speaking.load(Ordering::Relaxed),
            (quiet_at > 0).then_some(quiet_for).flatten(),
        )
    }

    fn send(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            // Fails only once the thread ended, and then nothing can speak anyway.
            let _ = jobs.send(job);
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.shared.interrupt();
        drop(self.jobs.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Why a sentence was not said.
enum Fault {
    /// The voice or its server; another voice may do.
    Voice(String),
    /// The speaker, which no other voice can help.
    Speaker(windows::core::Error),
}

impl From<String> for Fault {
    fn from(why: String) -> Self {
        Self::Voice(why)
    }
}

impl From<&str> for Fault {
    fn from(why: &str) -> Self {
        Self::Voice(why.into())
    }
}

impl From<windows::core::Error> for Fault {
    fn from(error: windows::core::Error) -> Self {
        Self::Speaker(error)
    }
}

type OpenOutput = Box<dyn Fn(u32) -> windows::core::Result<Output> + Send>;

struct Worker {
    paths: Paths,
    /// [`Output::open`], but in tests.
    speaker: OpenOutput,
    shared: Arc<Shared>,
    servers: Vec<Sidecar>,
    broken: Vec<(Key, Instant)>,
    gpu: bool,
    notice: Notice,
    /// The last reason given, so it is said once.
    told: String,
}

struct Com;

impl Com {
    fn init() -> Option<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .is_ok()
            .then_some(Com)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

impl Worker {
    fn run(mut self, inbox: mpsc::Receiver<Job>) {
        let com = Com::init();
        if com.is_none() {
            self.tell("Konuşma başlatılamadı: COM açılmadı.".into());
            return;
        }
        loop {
            match inbox.recv_timeout(IDLE_CHECK) {
                Ok(Job::Say {
                    text,
                    language,
                    prefs,
                    generation,
                }) => self.say(&text, language, &prefs, generation),
                Ok(Job::Warm(prefs, language)) => self.warm(&prefs, language),
                Ok(Job::Gpu(on)) => {
                    self.gpu = on;
                    if !on {
                        self.servers.retain(|s| !s.key.gpu);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            let now = Instant::now();
            self.servers
                .retain_mut(|s| s.alive() && !server::idle(s.last_used, now, IDLE_UNLOAD));
            self.broken
                .retain(|(_, at)| now.saturating_duration_since(*at) < BROKEN_PAUSE);
        }
        self.servers.clear();
        drop(com);
    }

    fn tell(&mut self, reason: String) {
        if reason != self.told {
            self.told.clone_from(&reason);
            (self.notice)(reason);
        }
    }

    fn plan(&self, chosen: &str, language: Language) -> Vec<(usize, Route)> {
        let present: Vec<bool> = VOICES.iter().map(|v| self.paths.present(v)).collect();
        let loaded: Vec<Key> = self.servers.iter().map(|s| s.key).collect();
        let broken: Vec<Key> = self.broken.iter().map(|(k, _)| *k).collect();
        let gpu = self.gpu && cuda();
        let vram = if gpu { nyx_voice::free_vram() } else { None };
        let mut order = plan(chosen, &present, gpu, vram, &loaded, &broken);
        order.retain(|(voice, _)| VOICES[*voice].kind.speaks(language));
        order
    }

    /// The running server for `key`, started and awaited if needed; `None` once interrupted.
    fn server(&mut self, key: Key, generation: u64) -> Result<Option<&mut Sidecar>, String> {
        let shared = self.shared.clone();
        let stopped = move || shared.generation.load(Ordering::Acquire) != generation;
        // A server that dies at once most likely lost its port to another program; one more try
        // gets a fresh port.
        for attempt in 0..2 {
            let (at, fresh) = match self.servers.iter().position(|s| s.key == key) {
                Some(at) => (at, false),
                None => {
                    // At most one VoxCPM (2.4-3.6 GB of RAM) and one Pocket (0.7 GB) at once.
                    let pocket = key.model == Model::Pocket;
                    self.servers
                        .retain(|s| (s.key.model == Model::Pocket) != pocket);
                    let sidecar =
                        Sidecar::spawn(key, &self.paths.server(), &self.paths.model(key.model))?;
                    self.servers.push(sidecar);
                    (self.servers.len() - 1, true)
                }
            };
            match self.servers[at].wait_ready(&stopped) {
                Ok(true) => {
                    let sidecar = &mut self.servers[at];
                    sidecar.last_used = Instant::now();
                    return Ok(Some(sidecar));
                }
                Ok(false) => return Ok(None),
                Err(why) => {
                    let died = !self.servers[at].alive();
                    self.servers.remove(at);
                    if !(fresh && died && attempt == 0) {
                        return Err(why);
                    }
                }
            }
        }
        Err("ses sunucusu açılamadı".into())
    }

    fn body(&self, kind: Kind, sentence: &str) -> Result<Vec<u8>, String> {
        let path = |p: PathBuf| p.to_string_lossy().replace('\\', "/");
        let wav = self.paths.reference_wav(kind).ok_or("referans ses yok")?;
        let value = match kind {
            Kind::Vox { reference, .. } => {
                let (_, file) = self.paths.recording(reference).ok_or("referans ses yok")?;
                let mut transcript = String::new();
                if let Some(file) = file {
                    std::io::Read::read_to_string(
                        &mut std::io::Read::take(
                            std::fs::File::open(&file).map_err(|e| e.to_string())?,
                            MAX_REFERENCE_TEXT,
                        ),
                        &mut transcript,
                    )
                    .map_err(|e| e.to_string())?;
                } else {
                    transcript.push_str(STAND_IN_TEXT);
                }
                serde_json::json!({
                    "model": "m",
                    "input": sentence,
                    "response_format": "pcm",
                    "stream_format": "audio",
                    "voice_ref": path(wav),
                    "reference_text": transcript.trim(),
                    "options": {
                        "num_inference_steps": 10,
                        "guidance_scale": 2.0,
                        "ultimate_clone": true,
                        "retry_badcase": false,
                        "seed": 1234,
                    },
                })
            }
            _ => serde_json::json!({
                "model": "m",
                "input": text::for_pocket(sentence),
                "response_format": "pcm",
                "stream_format": "audio",
                "voice_ref": path(wav),
                "options": { "seed": 1, "temperature": 0.3 },
            }),
        };
        serde_json::to_vec(&value).map_err(|e| e.to_string())
    }

    fn warm(&mut self, prefs: &Prefs, language: Language) {
        let generation = self.shared.generation.load(Ordering::Acquire);
        let Some(&(voice, Route::Server(key))) = self.plan(&prefs.voice, language).first() else {
            return;
        };
        if self.servers.iter().any(|s| s.key == key) {
            return;
        }
        let Ok(body) = self.body(VOICES[voice].kind, "Merhaba.") else {
            return;
        };
        let shared = self.shared.clone();
        let stopped = move || shared.generation.load(Ordering::Acquire) != generation;
        // The first request loads the model; its audio is thrown away. Errors show on the reply.
        if let Ok(Some(sidecar)) = self.server(key, generation) {
            let port = sidecar.port;
            let socket = &self.shared.socket;
            let _ = server::speak(port, &body, &mut |s| hold(socket, s, &stopped), &mut |_| {
                !stopped()
            });
            release(socket);
        }
    }

    fn say(&mut self, raw: &str, language: Language, prefs: &Prefs, generation: u64) {
        let shared = self.shared.clone();
        let stopped = move || shared.generation.load(Ordering::Acquire) != generation;
        if stopped() {
            return;
        }
        let sentences = match language {
            Language::Turkish => text::prepare(raw),
            Language::English => english::prepare(raw),
        };
        if sentences.is_empty() {
            return;
        }
        self.shared.speaking.store(true, Ordering::Relaxed);
        let order = self.plan(&prefs.voice, language);
        let mut output: Option<Output> = None;
        let mut reopened = false;
        let mut at = 0;
        'reply: for sentence in &sentences {
            // The engine tells the user's words over her voice from these.
            HERS.saying(sentence);
            loop {
                let Some(&(voice, route)) = order.get(at) else {
                    self.tell("Hiçbir ses çalışmadı.".into());
                    break 'reply;
                };
                match self.sentence(
                    voice,
                    route,
                    (sentence, language),
                    prefs,
                    &mut output,
                    generation,
                ) {
                    Ok(()) => break,
                    Err(_) if stopped() => break 'reply,
                    // Unplugged, most likely: the same voice goes on through what is there now.
                    Err(Fault::Speaker(_)) if !reopened => {
                        reopened = true;
                        output = None;
                        let since = Instant::now();
                        while since.elapsed() < REOPEN_AFTER && !stopped() {
                            thread::sleep(Duration::from_millis(5));
                        }
                    }
                    Err(Fault::Speaker(e)) => {
                        self.tell(format!("Hoparlör: {e}"));
                        output = None;
                        break 'reply;
                    }
                    Err(Fault::Voice(why)) => {
                        if let Route::Server(key) = route {
                            self.broken.push((key, Instant::now()));
                        }
                        let broken: Vec<Key> = self.broken.iter().map(|(k, _)| *k).collect();
                        at = next_try(&order, at, &broken);
                        let next = order.get(at).map_or("hiçbiri", |(i, _)| VOICES[*i].name);
                        self.tell(format!(
                            "{} konuşamadı ({why}); yerine {next}.",
                            VOICES[voice].name
                        ));
                    }
                }
            }
        }
        match output.as_mut().map(|output| output.drain(&stopped)) {
            // A short one only begins to sound here.
            Some(Ok(true)) => self.shared.heard.store(generation, Ordering::Relaxed),
            Some(Err(e)) => self.tell(format!("Hoparlör: {e}")),
            _ => {}
        }
        drop(output);
        self.shared.ended(generation);
        self.shared.level.store(0, Ordering::Relaxed);
        let since = self
            .shared
            .epoch
            .map_or(1, |e| e.elapsed().as_millis().max(1) as u64);
        self.shared.quiet_at.store(since, Ordering::Relaxed);
        HERS.silent();
        self.shared.speaking.store(false, Ordering::Relaxed);
    }

    fn sentence(
        &mut self,
        voice: usize,
        route: Route,
        (sentence, language): (&str, Language),
        prefs: &Prefs,
        output: &mut Option<Output>,
        generation: u64,
    ) -> Result<(), Fault> {
        let shared = self.shared.clone();
        let stopped = &move || shared.generation.load(Ordering::Acquire) != generation;
        let shared = self.shared.clone();
        let heard = &move |level: f32, running: bool| shared.sounds(generation, level, running);
        let (speed, pitch) = (prefs.speed(), prefs.pitch());
        let Route::Server(key) = route else {
            let (samples, rate) = sapi::synthesize(sentence, language, speed, pitch, stopped)?;
            if !sapi::has(language) {
                self.tell(
                    match language {
                        Language::Turkish => NO_TURKISH,
                        Language::English => NO_ENGLISH,
                    }
                    .into(),
                );
            }
            if stopped() {
                return Err("durduruldu".into());
            }
            open(output, rate, &self.speaker, stopped)?.write(&samples, heard, stopped)?;
            return Ok(());
        };
        let body = self.body(VOICES[voice].kind, sentence)?;
        let rate = key.model.rate();
        // Pitch plays the audio faster or slower; the stretch then sets the tempo back to `speed`.
        let declared = (f64::from(rate) * pitch).round() as u32;
        let tempo = speed / pitch;
        let mut stretch = ((tempo - 1.0).abs() > 0.02).then(|| Stretch::new(rate, tempo));
        // Before the server, whose model takes seconds to load only to find no speaker.
        let out = open(output, declared, &self.speaker, stopped)?;
        let Some(sidecar) = self.server(key, generation)? else {
            return Err("durduruldu".into());
        };
        let port = sidecar.port;
        let socket = &self.shared.socket;
        let mut failed = None;
        let mut sink = |pcm: &[i16]| {
            let written = match &mut stretch {
                None => out.write(pcm, heard, stopped),
                Some(stretch) => {
                    let floats: Vec<f32> = pcm.iter().map(|&s| f32::from(s) / 32768.0).collect();
                    out.write(&to_i16(&stretch.push(&floats)), heard, stopped)
                }
            };
            match written {
                Ok(go_on) => go_on,
                Err(e) => {
                    failed = Some(e);
                    false
                }
            }
        };
        let result = server::speak(port, &body, &mut |s| hold(socket, s, stopped), &mut sink);
        release(socket);
        if let Some(error) = failed {
            return Err(error.into());
        }
        result?;
        if stopped() {
            return Err("durduruldu".into());
        }
        if let Some(stretch) = &mut stretch {
            out.write(&to_i16(&stretch.finish()), heard, stopped)?;
        }
        if let Some(sidecar) = self.servers.iter_mut().find(|s| s.key == key) {
            sidecar.last_used = Instant::now();
        }
        Ok(())
    }
}

/// Keeps the request's socket where [`Shared::interrupt`] finds it. A stop that came while it
/// connected found nothing to shut down, so that is done here.
fn hold(slot: &Mutex<Option<TcpStream>>, socket: &TcpStream, stopped: &dyn Fn() -> bool) {
    if let Ok(mut slot) = slot.lock() {
        *slot = socket.try_clone().ok();
    }
    if stopped() {
        let _ = socket.shutdown(Shutdown::Both);
    }
}

fn release(slot: &Mutex<Option<TcpStream>>) {
    if let Ok(mut slot) = slot.lock() {
        *slot = None;
    }
}

/// The next entry of `order` after `at` whose server has not failed.
fn next_try(order: &[(usize, Route)], at: usize, broken: &[Key]) -> usize {
    let mut next = at + 1;
    while let Some((_, Route::Server(key))) = order.get(next)
        && broken.contains(key)
    {
        next += 1;
    }
    next
}

/// Whether the microphone may still hear Nyx: while speaking and [`ECHO_TAIL`] after.
fn audible(speaking: bool, quiet_for: Option<Duration>) -> bool {
    speaking || quiet_for.is_some_and(|quiet| quiet < ECHO_TAIL)
}

/// The output at `rate`, reopened when the rate changes.
fn open<'a>(
    output: &'a mut Option<Output>,
    rate: u32,
    speaker: &OpenOutput,
    stopped: &dyn Fn() -> bool,
) -> windows::core::Result<&'a mut Output> {
    if output.as_ref().is_some_and(|o| o.rate != rate) {
        if let Some(old) = output.as_mut() {
            // What is still buffered is heard before the new rate starts.
            let _ = old.drain(stopped);
        }
        *output = None;
    }
    Ok(match output {
        Some(output) => output,
        None => output.insert(speaker(rate)?),
    })
}

fn to_i16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|s| (s * 32768.0).clamp(-32768.0, 32767.0) as i16)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<bool> {
        vec![true; VOICES.len()]
    }

    fn ids(order: &[(usize, Route)]) -> Vec<&'static str> {
        order.iter().map(|(i, _)| VOICES[*i].id).collect()
    }

    const POCKET_GPU: Key = Key {
        model: Model::Pocket,
        gpu: true,
    };
    const Q8: Key = Key {
        model: Model::VoxQ8,
        gpu: true,
    };

    #[test]
    fn the_chosen_voice_comes_first_then_fast_ones_then_windows() {
        let order = plan("ahenk", &all(), true, None, &[], &[]);
        assert_eq!(
            ids(&order),
            [
                "ahenk",
                "nyx-fast",
                "pocket-1",
                "pocket-2",
                "pocket-3",
                "nyx-light",
                "nyx",
                "windows"
            ]
        );
        assert_eq!(order[0].1, Route::Server(Q8));
        assert_eq!(order[1].1, Route::Server(POCKET_GPU));
        assert_eq!(order.last().map(|o| o.1), Some(Route::Windows));
        // An unknown choice is the default voice.
        assert_eq!(ids(&plan("emel", &all(), true, None, &[], &[]))[0], "nyx");
    }

    #[test]
    fn without_the_gpu_only_pocket_on_the_cpu_and_windows_speak() {
        let order = plan("nyx", &all(), false, None, &[], &[]);
        assert_eq!(
            ids(&order),
            ["nyx-fast", "pocket-1", "pocket-2", "pocket-3", "windows"]
        );
        assert!(order[..4].iter().all(|(_, r)| *r
            == Route::Server(Key {
                model: Model::Pocket,
                gpu: false
            })));
    }

    #[test]
    fn short_vram_skips_voxcpm_unless_it_is_loaded() {
        let free = Some(1 << 30);
        let order = plan("nyx", &all(), true, free, &[], &[]);
        assert_eq!(ids(&order)[0], "nyx-fast");
        assert!(!ids(&order).contains(&"nyx-light"));
        let order = plan("nyx", &all(), true, free, &[Q8], &[]);
        assert_eq!(ids(&order)[0], "nyx");
        // Too little even for Pocket on the GPU: it runs on the CPU.
        let order = plan("nyx-fast", &all(), true, Some(100 << 20), &[], &[]);
        assert_eq!(
            order[0].1,
            Route::Server(Key {
                model: Model::Pocket,
                gpu: false
            })
        );
    }

    #[test]
    fn missing_files_and_broken_servers_are_skipped() {
        let mut present = all();
        present[0] = false;
        let order = plan("nyx", &present, true, None, &[], &[Q8, POCKET_GPU]);
        assert_eq!(ids(&order), ["nyx-light", "windows"]);
        // Windows is always the end of the line.
        let nothing = vec![false; VOICES.len() - 1]
            .into_iter()
            .chain([true])
            .collect::<Vec<_>>();
        assert_eq!(
            ids(&plan("nyx", &nothing, true, None, &[], &[])),
            ["windows"]
        );
    }

    #[test]
    fn a_failed_server_is_not_tried_again_for_the_next_voices() {
        let order = plan("nyx", &all(), true, None, &[], &[]);
        assert_eq!(
            ids(&order),
            [
                "nyx",
                "nyx-fast",
                "pocket-1",
                "pocket-2",
                "pocket-3",
                "nyx-light",
                "ahenk",
                "windows"
            ]
        );
        // Pocket failing skips its three other voices; VoxCPM q8 failing still tries q4, not Ahenk.
        assert_eq!(
            ids(&order)[next_try(&order, 1, &[Q8, POCKET_GPU])],
            "nyx-light"
        );
        assert_eq!(ids(&order)[next_try(&order, 0, &[Q8])], "nyx-fast");
        assert_eq!(
            ids(&order)[next_try(&order, 5, &[Q8, POCKET_GPU])],
            "windows"
        );
        assert_eq!(next_try(&order, 7, &[]), 8);
        let pockets = plan("pocket-3", &all(), false, None, &[], &[]);
        let cpu = Key {
            model: Model::Pocket,
            gpu: false,
        };
        assert_eq!(ids(&pockets)[next_try(&pockets, 0, &[cpu])], "windows");
    }

    #[test]
    fn a_voice_that_cannot_speak_is_explained_with_the_one_that_does() {
        let root = std::env::temp_dir().join(format!("nyx-tts-why-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = store::models(&root);
        let why = |chosen: &str, cuda: bool| explained(&paths, chosen, cuda);
        let put = |file: PathBuf| {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "x").unwrap();
        };
        assert_eq!(
            why("nyx", true).unwrap(),
            "Nyx Doğal henüz inmedi; Modelleri indir. Yerine Windows sesi konuşur."
        );
        assert_eq!(why("emel", true), why("nyx", true), "an unknown one is she");
        for lost in ["nyx-light", "ahenk", "nyx-fast", "pocket-1"] {
            let said = why(lost, true).unwrap();
            assert!(said.contains("indirme adresi de yok"), "{said}");
        }
        assert_eq!(why("windows", false), None);
        for file in [paths.server(), paths.model(Model::VoxQ8), paths.stand_in()] {
            put(file);
        }
        assert_eq!(why("nyx", true), None);
        assert!(why("nyx-fast", true).unwrap().contains("Yerine Nyx Doğal"));
        // Her files are of no use without the card.
        let said = why("nyx", false).unwrap();
        assert!(
            said.contains("NVIDIA") && said.contains("Windows sesi"),
            "{said}"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nyx_clones_the_stand_in_with_its_own_words() {
        let root = std::env::temp_dir().join(format!("nyx-tts-body-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = store::models(&root);
        let refs = paths.reference("");
        std::fs::create_dir_all(&refs).unwrap();
        std::fs::write(paths.stand_in(), "x").unwrap();
        let worker = Worker {
            paths,
            speaker: Box::new(|_| Err(windows::core::Error::empty())),
            shared: Arc::default(),
            servers: Vec::new(),
            broken: Vec::new(),
            gpu: false,
            notice: Box::new(|_| {}),
            told: String::new(),
        };
        let asked = || -> serde_json::Value {
            serde_json::from_slice(&worker.body(VOICES[0].kind, "Merhaba.").unwrap()).unwrap()
        };
        let stand_in = asked();
        assert_eq!(stand_in["reference_text"], STAND_IN_TEXT);
        let wav = stand_in["voice_ref"].as_str().unwrap();
        assert!(wav.ends_with("/refs/nyx_stand_in.wav"), "{wav}");
        std::fs::write(refs.join("designB_ref.wav"), "x").unwrap();
        std::fs::write(refs.join("designB_ref.txt"), "Kendi sözüm.\n").unwrap();
        let own = asked();
        assert_eq!(own["reference_text"], "Kendi sözüm.");
        assert!(
            own["voice_ref"]
                .as_str()
                .unwrap()
                .ends_with("/refs/designB_ref.wav")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Says `lines` with a fast voice on disk and a speaker that never opens: how often it was asked
    /// for, what was told and what is left of the worker.
    fn without_a_speaker(tag: &str, lines: usize) -> (usize, Vec<String>, Worker) {
        let root = std::env::temp_dir().join(format!("nyx-tts-{tag}-{}", std::process::id()));
        let paths = store::models(&root);
        for file in [
            paths.server(),
            paths.model(Model::Pocket),
            paths.reference("f_v01_cut24k.wav"),
        ] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "x").unwrap();
        }
        let (asked, asks) = mpsc::channel();
        let (told, tells) = mpsc::channel();
        let mut worker = Worker {
            paths,
            speaker: Box::new(move |_| {
                let _ = asked.send(());
                Err(windows::core::Error::empty())
            }),
            shared: Arc::default(),
            servers: Vec::new(),
            broken: Vec::new(),
            gpu: false,
            notice: Box::new(move |why| {
                let _ = told.send(why);
            }),
            told: String::new(),
        };
        assert!(
            worker.plan(DEFAULT_VOICE, Language::Turkish).len() > 1,
            "voices to fall to"
        );
        for _ in 0..lines {
            worker.say(
                "Merhaba. Nasılsın?",
                Language::Turkish,
                &Prefs::default(),
                0,
            );
        }
        let _ = std::fs::remove_dir_all(root);
        (asks.try_iter().count(), tells.try_iter().collect(), worker)
    }

    #[test]
    fn a_turkish_model_reads_no_english() {
        let speaks = |language| {
            VOICES
                .iter()
                .filter(move |v| v.kind.speaks(language))
                .map(|v| v.id)
        };
        assert_eq!(speaks(Language::Turkish).count(), VOICES.len());
        let english: Vec<_> = speaks(Language::English).collect();
        assert_eq!(english, ["nyx", "nyx-light", "ahenk", WINDOWS]);
        assert!(FALLBACK.contains(&WINDOWS), "something always speaks");
    }

    #[test]
    fn a_missing_speaker_is_no_fault_of_the_voice() {
        let (asked, told, worker) = without_a_speaker("one", 1);
        assert_eq!(asked, 2, "tried again once, with no other voice");
        assert!(
            matches!(told.as_slice(), [why] if why.starts_with("Hoparlör: ")),
            "{told:?}"
        );
        assert!(worker.broken.is_empty(), "the voice stays");
        assert!(worker.servers.is_empty(), "nothing was loaded for it");
        assert!(!worker.shared.speaking.load(Ordering::Relaxed));
    }

    #[test]
    fn a_speaker_still_missing_at_the_next_line_is_told_once() {
        let (asked, told, _) = without_a_speaker("two", 2);
        assert_eq!((asked, told.len()), (4, 1));
    }

    #[test]
    fn the_microphone_may_hear_nyx_until_the_echo_dies() {
        assert!(audible(true, None));
        assert!(!audible(false, None));
        assert!(audible(false, Some(Duration::from_millis(100))));
        assert!(!audible(false, Some(ECHO_TAIL)));
    }

    #[test]
    fn prefs_default_on_and_clamp() {
        let prefs: Prefs = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs, Prefs::default());
        assert!(prefs.on);
        let wild = Prefs {
            speed: 999,
            pitch: 1,
            ..Prefs::default()
        };
        assert_eq!(wild.speed(), 1.5);
        assert_eq!(wild.pitch(), 0.8);
    }

    #[test]
    fn only_the_sound_of_a_line_itself_is_that_line_heard() {
        let speaker = Speaker::mute();
        assert!(!speaker.heard(speaker.line()), "nothing was said");
        let prefs = Prefs::default();
        speaker.say("Hatırlatma.", Language::Turkish, &prefs);
        let first = speaker.line();
        speaker.shared.sounds(first, 0.4, false);
        speaker.shared.sounds(first, 0.0, true);
        assert!(!speaker.heard(first), "written or silent is not heard");
        speaker.say("Işığı kapattım.", Language::Turkish, &prefs);
        let second = speaker.line();
        speaker.shared.sounds(second, 0.4, true);
        assert!(!speaker.heard(first), "cut before it sounded");
        assert!(speaker.heard(second));
        speaker.stop();
        assert!(speaker.heard(second) && !speaker.heard(speaker.line()));
    }

    #[test]
    fn a_line_that_ends_without_a_sound_has_failed() {
        let speaker = Speaker::mute();
        let prefs = Prefs::default();
        speaker.say("Bir.", Language::Turkish, &prefs);
        let first = speaker.line();
        assert!(!speaker.failed(first), "still to come");
        speaker.say("İki.", Language::Turkish, &prefs);
        speaker.shared.ended(first);
        assert!(!speaker.failed(first), "cut, not failed");
        speaker.sound();
        speaker.fail();
        assert!(!speaker.failed(speaker.line()), "it was heard");
        speaker.say("Üç.", Language::Turkish, &prefs);
        speaker.fail();
        assert!(speaker.failed(speaker.line()));
    }

    #[test]
    fn every_fallback_names_a_voice() {
        for id in FALLBACK {
            assert!(VOICES.iter().any(|v| v.id == id), "{id}");
        }
        assert_eq!(FALLBACK.len(), VOICES.len());
    }

    /// Speaks through the real servers and speaker; run by hand, one at a time:
    /// `cargo test -p nyx-tts --target-dir target/test -- --ignored --test-threads 1 live`.
    #[test]
    #[ignore = "needs the voices, a GPU and a speaker"]
    fn live_every_present_voice_speaks() {
        let paths = Paths::new().expect("paths");
        let notices = Arc::new(Mutex::new(Vec::new()));
        let heard = notices.clone();
        let speaker = Speaker::new(paths.clone(), move |n| heard.lock().unwrap().push(n)).unwrap();
        for voice in voices(&paths) {
            let prefs = Prefs {
                voice: voice.id.into(),
                ..Prefs::default()
            };
            for round in ["soğuk", "sıcak"] {
                let started = Instant::now();
                speaker.say(
                    "Tamamdır, ışıkları yüzde kırka kıstım.",
                    Language::Turkish,
                    &prefs,
                );
                let mut first = None;
                let mut peak = 0f32;
                while started.elapsed() < Duration::from_secs(60) {
                    let level = speaker.level();
                    if level > 0.0 && first.is_none() {
                        first = Some(started.elapsed());
                    }
                    peak = peak.max(level);
                    if first.is_some() && !speaker.speaking() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                println!(
                    "{} ({round}): first audio {first:?}, peak level {peak:.2}",
                    voice.name
                );
                assert!(first.is_some(), "{} said nothing", voice.name);
            }
        }
        println!("notices: {:?}", notices.lock().unwrap());
    }
}
