//! Telling the owner from others, on this PC alone: nothing here reaches the cloud, agy, the
//! command log or the memory. The rules are in `nyx-identity`; here they meet the voice, the
//! camera and the windows. Typed commands and Win+Alt+N need hands on this PC and are not judged,
//! and nothing here can approve anything.

use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use image::{RgbImage, codecs::jpeg::JpegEncoder, imageops};
use nyx_identity::{
    average,
    code::CodeHash,
    cosine,
    decide::{ENOUGH_SAMPLES, Scores, VOICE_NEAR, Verdict, decide},
    face::Faces,
    session::{Admit, CodeResult, Level, Session},
    store::{Meta, Profile, Vault},
    win::{Camera, Dpapi},
};
use nyx_light::ui::{AttemptRow, Identity, IdentityWindow, NyxState};
use nyx_voice::{Tap, Voiceprint, model::Artifact};
use slint::{
    ComponentHandle, Image, ModelRc, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel,
};

use crate::{
    command::Action,
    island,
    voice::{
        self,
        why::{self, Why},
    },
};

const SPEAKER: Artifact = Artifact {
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/wespeaker_en_voxceleb_CAM++.onnx",
    size: 29_281_675,
    sha256: "00eddc01af58afef93d870df1138e41711619b4b7c1c505b48106ee003daa833",
    archive: false,
    root: None,
};
const DETECTOR: Artifact = Artifact {
    url: "https://media.githubusercontent.com/media/opencv/opencv_zoo/main/models/face_detection_yunet/face_detection_yunet_2023mar.onnx",
    size: 232_589,
    sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
    archive: false,
    root: None,
};
const RECOGNIZER: Artifact = Artifact {
    url: "https://media.githubusercontent.com/media/opencv/opencv_zoo/main/models/face_recognition_sface/face_recognition_sface_2021dec.onnx",
    size: 38_696_353,
    sha256: "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79",
    archive: false,
    root: None,
};

const GREETING: &str = "Hoş geldin, bugün ne yapıyoruz?";
const UNSURE: &str = "Seni tanıyamadım, kodunu yaz.";
const UNSEEN: &str = "Yüzünü göremedim, kodunu yaz.";
const NO_CODE: &str = "Önce bir kod belirle.";
/// The window says more than the voice does.
const UNSURE_WINDOW: &str = "Seni tanıyamadım, kodunu yaz. Sesini tanımadıkça kod yalnız ışık, ses \
     ve müzik gibi basit komutları açar.";
const OLD: &str = "Cümlen eskidi; koddan sonra yeniden söyle.";
const TOO_OLD: &str = "Kod doğru ama cümlen eskidi; yeniden söyle.";
const INTRUDER: &str = "Yetkisiz erişim. Adını ve gizli kodu yaz.";
const WAITING: &str = "Önce kodu yaz.";
const GUEST_ONLY: &str = "Misafir modunda yalnız ışık, müzik, ses, saat ve hava durumu var.";
const NEEDS_CODE: &str = "Önce gizli kodu gir.";
const NOT_WRITTEN: &str = "Seni tanıyamadım, bu cümle yazılmadı; yeniden söyle.";
/// Said while the profile cannot be read; the settings page says [`UNREADABLE`].
const BROKEN: &str = "Kimlik ayarı okunamadı; yalnız basit komutlar açık. Nyx'i yeniden aç, olmazsa \
     Ayarlar'da \"Her şeyi sıfırla\" de.";
/// How long a typed code opens the recordings and the settings of this feature.
const TYPED_FOR: Duration = Duration::from_secs(5 * 60);
/// How long an unanswered question stands before the next sentence is judged anew.
const PENDING_FOR: Duration = Duration::from_secs(5 * 60);
/// How long the sentence the code is asked for waits for it.
const HELD_FOR: Duration = Duration::from_secs(60);
/// The longest one that waits, as the window shows it whole.
const MAX_HELD: usize = 200;
const RECORD_FOR: Duration = Duration::from_secs(30);
const PICTURE_EVERY: Duration = Duration::from_millis(200);
/// Pictures sealed and written together.
const PIECE: usize = 25;
/// The longest a sentence waits for the camera's answer.
const FACE_WAIT: Duration = Duration::from_millis(1500);
const PURGE_EVERY: Duration = Duration::from_secs(60 * 60);
const TAKES: usize = 3;
/// An enrollment left unfinished ends, so another voice cannot finish it.
const ENROLL_FOR: Duration = Duration::from_secs(90);
/// How old the camera's look may be when its sentence comes: the wait for speech, the longest
/// dictated sentence and its transcription.
const FACE_FRESH: Duration = Duration::from_secs(60);
/// An older look when a listen begins is left from a listen that was cancelled.
const LOOK_AGAIN: Duration = Duration::from_secs(2);
const UNREADABLE: &str = "Kimlik ayarı okunamadı; sesle yalnız basit komutlar açık. Nyx'i yeniden \
     aç, olmazsa \"Her şeyi sıfırla\".";

type Shared<T> = Arc<Mutex<Option<T>>>;

fn lock<T>(shared: &Shared<T>) -> std::sync::MutexGuard<'_, Option<T>> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The sentence the code is asked for: typed in time, it runs once. Only here and in the window.
struct Held {
    text: String,
    /// It was said to Kübra.
    kubra: bool,
    at: Instant,
}

impl Held {
    fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        (!text.is_empty() && text.chars().count() <= MAX_HELD).then(|| Self {
            text: text.to_owned(),
            kubra: voice::to_kubra(),
            at: Instant::now(),
        })
    }

    fn left(&self) -> Duration {
        HELD_FOR.saturating_sub(self.at.elapsed())
    }

    fn line(&self) -> String {
        format!(
            "Seni tanıyamadım, kodunu yaz. {} saniye içinde yazarsan şu cümle bir kez çalışır: \
             \"{}\". Sonra sesini tanımadıkça yalnız ışık, ses ve müzik gibi basit komutlar açık.",
            self.left().as_millis().div_ceil(1000),
            self.text
        )
    }
}

#[derive(Default)]
struct State {
    vault: Option<Arc<Vault<Dpapi>>>,
    profile: Profile,
    session: Session,
    speaker: Shared<Voiceprint>,
    faces: Shared<Faces>,
    /// The wake word was heard and its sentence has not come.
    woke: bool,
    /// The camera's score for that wake word.
    face: Option<(Instant, Receiver<Option<f32>>)>,
    /// The audio the engine sent ahead of the sentence it belongs to.
    audio: Vec<i16>,
    /// The camera's thread, until it ends.
    filming: Option<thread::JoinHandle<()>>,
    /// Everything is being deleted: nothing opens, records or saves until that ends.
    resetting: bool,
    /// The saved profile cannot be read: a voice gets the harmless alone until a reset.
    unreadable: bool,
    /// Until when the typed code opens the guarded actions.
    typed: Option<Instant>,
    recording: Option<Arc<AtomicBool>>,
    /// The attempt a typed name belongs to.
    attempt: Option<u64>,
    takes: Option<Vec<Vec<f32>>>,
    busy: bool,
    status: String,
    /// Why the last count of wrong codes is not on the disk; stays in sight until one is.
    unsaved: Option<String>,
    held: Option<Held>,
    window: Option<IdentityWindow>,
    mode: i32,
    line: String,
    rows: Vec<u64>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static TAP: Tap = Tap::default();
    static PURGE: Timer = Timer::default();
    static FORGET: Timer = Timer::default();
    static PLAY: Timer = Timer::default();
    static NEXT_TAKE: Timer = Timer::default();
    static ENROLL_END: Timer = Timer::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Milliseconds from the first call, for the session.
fn clock() -> u64 {
    static START: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64
}

fn folder() -> Option<PathBuf> {
    Some(nyx_voice::local_app_data().ok()?.join(r"GearTech\Nyx"))
}

struct Files {
    library: nyx_voice::VadPaths,
    speaker: PathBuf,
    detector: PathBuf,
    recognizer: PathBuf,
}

fn files() -> Option<Files> {
    let models = folder()?.join("models");
    Some(Files {
        library: nyx_voice::VadPaths::under(&models),
        speaker: models.join(r"identity\wespeaker-campplus.onnx"),
        detector: models.join(r"identity\yunet.onnx"),
        recognizer: models.join(r"identity\sface.onnx"),
    })
}

fn models_ready() -> bool {
    files().is_some_and(|f| {
        [&f.library.library, &f.speaker, &f.detector, &f.recognizer]
            .iter()
            .all(|path| path.is_file())
    })
}

/// The tap the voice engine fills; unarmed until the feature is on.
pub(crate) fn tap() -> Tap {
    TAP.with(Tap::clone)
}

pub(crate) fn start() {
    let Some(dir) = folder() else { return };
    let vault = Arc::new(Vault::new(dir.join("identity"), Dpapi));
    let profile = vault.profile();
    let penalty = vault.penalty(unix_ms());
    with(|s| {
        s.session = Session::after(penalty, clock());
        match profile {
            Ok(profile) => s.profile = profile,
            // Not off, or breaking the file would open everything; a reset needs no code then.
            Err(e) => {
                s.unreadable = true;
                s.status = format!("{UNREADABLE} ({e})");
            }
        }
        s.vault = Some(vault);
    });
    purge();
    PURGE.with(|t| t.start(TimerMode::Repeated, PURGE_EVERY, purge));
    arm();
}

pub(crate) fn stop() {
    stop_recording();
    TAP.with(|tap| tap.arm(false));
    with(|s| s.window = None);
}

fn vault() -> Option<Arc<Vault<Dpapi>>> {
    with(|s| s.vault.clone())
}

fn purge() {
    if let Some(vault) = vault()
        && let Err(e) = vault.purge(unix_ms())
    {
        with(|s| s.status = format!("Eski kayıtlar silinemedi: {e}"));
    }
    changed();
}

pub(crate) fn active() -> bool {
    with(|s| s.profile.active())
}

/// Holds audio only while it is used, and loads the models off the main thread.
fn arm() {
    let (on, speaker, faces, face) = with(|s| {
        (
            s.profile.active() || s.takes.is_some(),
            s.speaker.clone(),
            s.faces.clone(),
            s.profile.face.is_some(),
        )
    });
    TAP.with(|tap| tap.arm(on));
    if !on {
        *lock(&speaker) = None;
        *lock(&faces) = None;
        return;
    }
    let Some(files) = files() else { return };
    // A model that fails to load leaves its score out, and the code is asked.
    let _ = thread::Builder::new()
        .name("nyx-identity-load".into())
        .spawn(move || {
            load_speaker(&speaker, &files);
            if face {
                load_faces(&faces, &files);
            }
        });
}

fn load_speaker(speaker: &Shared<Voiceprint>, files: &Files) {
    let mut slot = lock(speaker);
    if slot.is_none() {
        *slot = Voiceprint::load(&files.library.library, &files.speaker).ok();
    }
}

fn load_faces(faces: &Shared<Faces>, files: &Files) {
    let mut slot = lock(faces);
    if slot.is_none() {
        *slot = Faces::load(&files.detector, &files.recognizer).ok();
    }
}

/// The camera's score for the enrolled face, on a thread.
fn look(enrolled: Vec<f32>, faces: Shared<Faces>) -> Receiver<Option<f32>> {
    let (send, receive) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("nyx-identity-look".into())
        .spawn(move || {
            let score = || {
                let mut camera = Camera::open().ok()?;
                // The first pictures are dark while the camera sets itself.
                for _ in 0..3 {
                    camera.frame().ok()?;
                }
                let picture = camera.frame().ok()?;
                drop(camera);
                let embedding = lock(&faces).as_ref()?.embed(&picture).ok()??;
                Some(cosine(&embedding, &enrolled))
            };
            // Nobody waits any more when this fails.
            let _ = send.send(score());
        });
    receive
}

/// A wake word was heard; `nyx` for Nyx's own.
pub(crate) fn woke(nyx: bool) {
    let look_for = with(|s| {
        s.face = None;
        if !s.profile.active() || s.takes.is_some() {
            return None;
        }
        s.woke = nyx;
        let greet = nyx && !s.session.owner(clock()) && s.session.pending().is_none();
        TAP.with(|tap| tap.hurry(greet));
        Some((s.profile.face.clone()?, s.faces.clone()))
    });
    if let Some((enrolled, faces)) = look_for {
        let receive = look(enrolled, faces);
        with(|s| s.face = Some((Instant::now(), receive)));
    }
}

/// A listen without the wake word began: the camera looks again, as its first look is used up.
pub(crate) fn listens() {
    let look_for = with(|s| {
        let looks = matches!(&s.face, Some((at, _)) if at.elapsed() < LOOK_AGAIN);
        let judged = s.profile.active() && s.takes.is_none() && !looks;
        judged.then(|| Some((s.profile.face.clone()?, s.faces.clone())))?
    });
    if let Some((enrolled, faces)) = look_for {
        let receive = look(enrolled, faces);
        with(|s| s.face = Some((Instant::now(), receive)));
    }
}

/// The audio of what comes next from the engine.
pub(crate) fn audio(samples: Vec<i16>) {
    with(|s| s.audio = samples);
}

/// Whose voice the latest audio is.
fn verdict() -> Verdict {
    #[cfg(test)]
    if let Some(verdict) = tests::SPEAKS.get() {
        return verdict;
    }
    let audio = with(|s| std::mem::take(&mut s.audio));
    let (enrolled, speaker, face) =
        with(|s| (s.profile.voice.clone(), s.speaker.clone(), s.face.take()));
    let voice = enrolled.and_then(|enrolled| {
        let embedding = lock(&speaker).as_mut()?.embed(&audio)?;
        Some(cosine(&embedding, &enrolled))
    });
    let known = with(|s| s.profile.face.is_some());
    let face = face
        .filter(|(at, _)| at.elapsed() < FACE_FRESH)
        .and_then(|(_, r)| r.recv_timeout(FACE_WAIT).ok().flatten());
    decide(Scores {
        voice,
        long: audio.len() >= ENOUGH_SAMPLES,
        face,
        enrolled: known,
    })
}

/// What `verdict` may do now.
fn judge(verdict: Verdict) -> Admit {
    with(|s| s.session.heard(verdict, s.profile.guests, clock()))
}

/// Whether the sentence the microphone brought may go on as usual. When not, all that happens to
/// it has happened here. `answer` when it was listened for without the wake word.
pub(crate) fn admits(text: &str, answer: bool) -> bool {
    if with(|s| s.takes.is_some()) {
        take_voice();
        return false;
    }
    with(|s| s.woke = false);
    let unreadable = with(|s| s.unreadable);
    if !unreadable && !active() {
        return true;
    }
    // Stopping is always heard, whoever says it: only the stop word itself runs, and nobody is
    // judged by it.
    let cancel = voice::approving() && voice::cancels(text);
    if cancel || voice::stops(text) {
        discard();
        let_go();
        voice::stop_said(if cancel { "iptal" } else { "dur" });
        return false;
    }
    if unreadable {
        if answer && voice::overheard(text) {
            return false;
        }
        if answer && voice::only_answers(text, harmless) {
            return true;
        }
        if voice::takes_dictation() || !run_harmless(text) {
            deny(text, Why::Voice, || {
                voice::show(NyxState::Error, BROKEN, true);
            });
        }
        return false;
    }
    let verdict = verdict();
    // The listen after a step is open to the room: what a TV says there was not said to Nyx, so
    // nobody is asked for a code, let alone recorded.
    if answer && verdict != Verdict::Owner && voice::overheard(text) {
        return false;
    }
    // An answer means nothing without its question, and a voice unlike the owner's opens no more.
    let near = matches!(verdict, Verdict::Unsure | Verdict::Unseen);
    let held = || Held::new(text).filter(|_| near && !answer);
    match judge(verdict) {
        Admit::Owner { greet } => {
            let_go();
            if greet {
                welcomed();
            }
            return true;
        }
        Admit::Grace => {
            // A harmless question's answer needs no code.
            if answer && voice::only_answers(text, harmless) {
                return true;
            }
            // Only the owner writes; a dictated sentence is no command either.
            if voice::takes_dictation() {
                let line = || voice::show(NyxState::Error, NOT_WRITTEN, true);
                deny(text, Why::Voice, line);
                return false;
            }
            if !run_harmless(text) {
                with(|s| s.session.challenge());
                deny(text, Why::Voice, || ask(held(), verdict));
            }
        }
        Admit::Guest => {
            if voice::takes_dictation() || !run_harmless(text) {
                let only = || voice::show(NyxState::Error, GUEST_ONLY, true);
                deny(text, Why::Guest, only);
            }
        }
        Admit::AskCode => deny(text, Why::Voice, || ask(held(), verdict)),
        Admit::Intrude => deny(text, Why::Voice, intrude),
        Admit::Refuse => deny(text, Why::Voice, refuse),
    }
    false
}

/// Turns `text` away with `how` and notes `why`, for the owner to ask about, unless a request of the
/// owner is still under way. That question itself, turned away, leaves what it asks about as it was.
fn deny(text: &str, why: Why, how: impl FnOnce()) {
    if why::asked(text) {
        return why::aside(how);
    }
    why::aside(how);
    why::late(why);
}

/// Audio and a look nobody will judge are not held.
fn discard() {
    with(|s| {
        s.audio.clear();
        s.face = None;
    });
}

/// The engine is idle again: a wake word with nothing after it is greeted.
pub(crate) fn idle() {
    let woke = with(|s| std::mem::take(&mut s.woke));
    // In the owner's grace a bare wake word, too short to judge well, asks nothing.
    if !woke || !active() || with(|s| s.session.owner(clock())) {
        if with(|s| s.takes.is_none()) {
            discard();
        }
        return;
    }
    let verdict = verdict();
    match judge(verdict) {
        Admit::Owner { greet: true } => {
            welcomed();
            voice::show(NyxState::Happy, GREETING, true);
            voice::listen_after(GREETING);
        }
        Admit::AskCode => ask(None, verdict),
        Admit::Intrude => intrude(),
        Admit::Refuse => refuse(),
        Admit::Owner { greet: false } | Admit::Grace | Admit::Guest => {}
    }
}

/// The owner is here: what strangers did meanwhile is pointed out.
fn welcomed() {
    FORGET.with(Timer::stop);
    // The question for a code is answered; a recording's sign stays.
    if with(|s| s.mode != 2 && s.recording.is_none()) {
        close();
    }
    changed();
}

/// Runs `text` if it asks only for what anyone may.
fn run_harmless(text: &str) -> bool {
    // "Sınav modunu kapat" is the owner's to say, and no rule for "modu kapat" may take it.
    if voice::errands(text) {
        return false;
    }
    voice::uncalled();
    match voice::rules(text).1 {
        Some(Ok((action, reply))) if harmless(&action) => {
            why::begin();
            voice::act(action, reply);
        }
        _ => match nyx_weather::ask(text) {
            Some(weather) => {
                why::begin();
                voice::act(Action::Weather(weather), String::new());
            }
            None => return false,
        },
    }
    true
}

/// A code is still awaited; a closed window comes back, without a new recording.
fn refuse() {
    let closed = with(|s| s.window.is_none());
    if closed {
        let stranger = with(|s| s.session.pending()) == Some(Level::Stranger);
        let (mode, line) = if stranger {
            (1, INTRUDER)
        } else {
            (0, UNSURE_WINDOW)
        };
        open(mode, line);
    }
    voice::show(NyxState::Error, WAITING, true);
}

/// What a guest may ask for.
pub(crate) fn harmless(action: &Action) -> bool {
    matches!(
        action,
        Action::Weather(_)
            | Action::Calc(_)
            | Action::Time
            | Action::Power(_)
            | Action::Color(_)
            | Action::Brightness(_)
            | Action::LightStep(_)
            | Action::Scene(_)
            | Action::Mode(_)
            | Action::Media(_)
            | Action::Volume(_)
            | Action::SetVolume(_)
    )
}

fn forget_later() {
    FORGET.with(|t| {
        t.start(TimerMode::SingleShot, PENDING_FOR, || {
            with(|s| s.session.forget_pending());
            let_go();
        });
    });
}

/// The held sentence will not run any more, and the open window no longer says so.
pub(crate) fn let_go() {
    let told = with(|s| s.held.take().is_some() && s.mode == 0);
    if told {
        with(|s| UNSURE_WINDOW.clone_into(&mut s.line));
        fill();
    }
}

/// Someone not known is here: what the typed code had opened closes again.
fn revoke() {
    with(|s| s.typed = None);
    PLAY.with(Timer::stop);
}

/// Asks for the code; `held` runs once it is typed.
fn ask(held: Option<Held>, verdict: Verdict) {
    revoke();
    forget_later();
    // The voice was the owner's; only the camera saw nobody.
    let (said, window) = if verdict == Verdict::Unseen {
        (UNSEEN, UNSEEN)
    } else {
        (UNSURE, UNSURE_WINDOW)
    };
    voice::show(NyxState::Error, said, true);
    let line = held.as_ref().map_or_else(|| window.to_owned(), Held::line);
    // What was being typed into an open window was for something else.
    close();
    if open(0, &line) {
        with(|s| s.held = held);
    }
}

fn intrude() {
    revoke();
    with(|s| s.held = None);
    forget_later();
    voice::show(NyxState::Error, INTRUDER, true);
    // The camera records only with its sign on the screen.
    if open(1, INTRUDER) {
        record();
        fill();
    }
}

fn record() {
    let Some(vault) = vault() else { return };
    if with(|s| s.resetting) {
        return;
    }
    stop_recording();
    let id = match vault.begin(unix_ms()) {
        Ok(id) => id,
        Err(e) => return with(|s| s.status = format!("Kayıt başlatılamadı: {e}")),
    };
    let stop = Arc::new(AtomicBool::new(false));
    with(|s| {
        s.recording = Some(stop.clone());
        s.attempt = Some(id);
    });
    island::identity_recording(true);
    let flag = stop.clone();
    let spawned = thread::Builder::new()
        .name("nyx-identity-record".into())
        .spawn(move || {
            let result = film(&vault, id, &flag);
            let _ = slint::invoke_from_event_loop(move || recorded(&flag, result));
        });
    match spawned {
        Ok(thread) => with(|s| s.filming = Some(thread)),
        Err(e) => recorded(&stop, Err(e.to_string())),
    }
}

fn film(vault: &Vault<Dpapi>, id: u64, stop: &AtomicBool) -> Result<(), String> {
    let mut camera = Camera::open()?;
    let start = Instant::now();
    let mut piece = Vec::new();
    let mut first = true;
    while start.elapsed() < RECORD_FOR && !stop.load(Ordering::Acquire) {
        let next = Instant::now() + PICTURE_EVERY;
        piece.push(jpeg(&camera.frame()?)?);
        // The photo is on the disk at once, the rest in pieces.
        if first || piece.len() >= PIECE {
            vault.append(id, &piece)?;
            piece.clear();
            first = false;
        }
        thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    if piece.is_empty() {
        Ok(())
    } else {
        vault.append(id, &piece)
    }
}

/// The height of a `width` by `height` picture made 640 wide.
fn shrunk(width: u32, height: u32) -> u32 {
    let height = u64::from(height) * 640 / u64::from(width.max(1));
    u32::try_from(height).unwrap_or(u32::MAX).max(1)
}

fn jpeg(picture: &RgbImage) -> Result<Vec<u8>, String> {
    let (width, height) = picture.dimensions();
    let small;
    let picture = if width > 640 {
        small = imageops::thumbnail(picture, 640, shrunk(width, height));
        &small
    } else {
        picture
    };
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 70)
        .encode_image(picture)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn stop_recording() {
    if let Some(stop) = with(|s| s.recording.take()) {
        stop.store(true, Ordering::Release);
        island::identity_recording(false);
    }
}

fn recorded(stop: &Arc<AtomicBool>, result: Result<(), String>) {
    let current = with(|s| {
        let current = s.recording.as_ref().is_some_and(|r| Arc::ptr_eq(r, stop));
        if current {
            s.recording = None;
        }
        if let Err(e) = result {
            s.status = format!("Kayıt yapılamadı: {e}");
        }
        current
    });
    if current {
        island::identity_recording(false);
    }
    changed();
}

/// Checks a typed code. `None` when it opened, else what to say.
fn enter(code: &str) -> Option<String> {
    // Without a code to compare with, nothing typed is a wrong one.
    if with(|s| s.profile.code.is_none()) {
        let broken = with(|s| s.unreadable);
        return Some(if broken { UNREADABLE } else { NO_CODE }.into());
    }
    let now = clock();
    if let Some(wait) = with(|s| s.session.waits(now)) {
        return Some(format!(
            "Çok yanlış deneme; {} sn bekle.",
            wait.div_ceil(1000)
        ));
    }
    let right = with(|s| s.profile.code.clone()).is_some_and(|hash| hash.matches(code));
    let result = with(|s| s.session.code(right, clock()));
    keep_penalty();
    match result {
        CodeResult::Opened { .. } => {
            stop_recording();
            FORGET.with(Timer::stop);
            with(|s| s.typed = Some(Instant::now() + TYPED_FOR));
            None
        }
        CodeResult::Wrong => Some("Kod yanlış.".into()),
        CodeResult::Wait(wait) => Some(format!("Kod yanlış; {} sn bekle.", wait.div_ceil(1000))),
    }
}

/// Writes down what the wrong codes brought, so that a restart gives no new tries.
fn keep_penalty() {
    let (penalty, vault) = with(|s| (s.session.penalty(clock()), s.vault.clone()));
    if let Some(vault) = vault.filter(|_| with(|s| !s.resetting)) {
        let result = vault.save_penalty(penalty, unix_ms());
        with(|s| {
            s.unsaved = result
                .err()
                .map(|e| format!("Kod denemeleri kaydedilemedi: {e}"));
        });
    }
}

/// The code was typed lately, or none is set yet.
fn unlocked() -> bool {
    with(|s| {
        !s.unreadable
            && !s.resetting
            && (s.profile.code.is_none() || s.typed.is_some_and(|until| Instant::now() < until))
    })
}

fn submit(name: &str, code: &str) {
    let (mode, attempt) = with(|s| (s.mode, s.attempt));
    // Whether this code answers the question the sentence is held for.
    let asked = mode == 0 && with(|s| s.session.pending() == Some(Level::Guest));
    if mode == 1
        && !name.trim().is_empty()
        && let (Some(vault), Some(id)) = (vault(), attempt)
    {
        let mut meta = vault.meta(id);
        name.trim().clone_into(&mut meta.name);
        // Deleted meanwhile; nothing to name.
        let _ = vault.set_meta(id, &meta);
    }
    if let Some(why) = enter(code) {
        let waits = with(|s| s.held.take()).filter(|_| asked);
        with(|s| {
            s.line = match &waits {
                None => why,
                Some(held) if held.left().is_zero() => format!("{why} {OLD}"),
                // What the next try will run stays in sight.
                Some(held) => format!("{why} {}", held.line()),
            };
            s.held = waits.filter(|held| !held.left().is_zero());
        });
        return fill();
    }
    let held = with(|s| s.held.take()).filter(|_| asked);
    if mode == 2 {
        with(|s| s.line = list_line());
        return fill();
    }
    if mode == 1
        && let (Some(vault), Some(id)) = (vault(), attempt)
    {
        let meta = Meta {
            opened: true,
            ..vault.meta(id)
        };
        let _ = vault.set_meta(id, &meta);
    }
    close();
    welcomed();
    match held {
        Some(held) if !held.left().is_zero() => voice::resume(&held.text, held.kubra),
        Some(_) => voice::show(NyxState::Error, TOO_OLD, true),
        None => voice::show(NyxState::Happy, GREETING, true),
    }
}

fn list_line() -> String {
    "Son 7 günün denemeleri.".to_owned()
}

/// Opens the window in `mode`, or changes the open one.
fn open(mode: i32, line: &str) -> bool {
    with(|s| {
        s.mode = mode;
        line.clone_into(&mut s.line);
    });
    PLAY.with(Timer::stop);
    if with(|s| s.window.is_none()) {
        let window = match IdentityWindow::new() {
            Ok(window) => window,
            Err(e) => {
                with(|s| s.status = format!("Kimlik penceresi açılamadı: {e}"));
                return false;
            }
        };
        window.on_submit(|name, code| submit(&name, &code));
        window.on_play(|row| play(row as usize));
        window.on_remove(|row| remove(row as usize));
        window.window().on_close_requested(|| {
            // The recording's sign stays up as long as the recording.
            if with(|s| s.recording.is_some()) {
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            Timer::single_shot(Duration::ZERO, close);
            slint::CloseRequestResponse::HideWindow
        });
        with(|s| s.window = Some(window));
    }
    fill();
    let Some(window) = with(|s| s.window.as_ref().map(ComponentHandle::clone_strong)) else {
        return false;
    };
    window.set_playing(false);
    window.set_typed_name("".into());
    let shown = window.show().is_ok();
    if shown {
        // Once Windows made it: no screenshot, the screen agent's included, sees it.
        Timer::single_shot(Duration::from_millis(100), hide_from_capture);
    }
    shown
}

fn hide_from_capture() {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
    };
    let hwnd = with(|s| s.window.as_ref().and_then(|w| nyx_clip::hwnd(w.window())));
    if let Some(hwnd) = hwnd {
        // SAFETY: the window is this thread's own.
        unsafe {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn close() {
    PLAY.with(Timer::stop);
    with(|s| s.held = None);
    if let Some(window) = with(|s| s.window.take()) {
        let _ = window.hide();
    }
}

fn ago(id: u64) -> String {
    let minutes = unix_ms().saturating_sub(id) / 60_000;
    match minutes {
        0 => "az önce".into(),
        1..=59 => format!("{minutes} dk önce"),
        60..=1439 => format!("{} saat önce", minutes / 60),
        _ => format!("{} gün önce", minutes / 1440),
    }
}

/// Fills the open window. The attempts show only after the code.
fn fill() {
    let Some(window) = with(|s| s.window.as_ref().map(ComponentHandle::clone_strong)) else {
        return;
    };
    let (mode, line, recording) = with(|s| (s.mode, s.line.clone(), s.recording.is_some()));
    let attempts = match vault() {
        Some(vault) if mode == 2 && unlocked() => vault.list(),
        _ => Vec::new(),
    };
    with(|s| s.rows = attempts.iter().map(|a| a.id).collect());
    let rows: Vec<AttemptRow> = attempts
        .iter()
        .map(|a| {
            let mut name = if a.meta.name.is_empty() {
                "adsız".to_owned()
            } else {
                a.meta.name.clone()
            };
            if a.meta.opened {
                name.push_str(" (kodu bildi)");
            }
            AttemptRow {
                when: ago(a.id).into(),
                name: name.into(),
            }
        })
        .collect();
    window.set_mode(mode);
    window.set_line(line.into());
    window.set_recording(recording);
    window.set_locked(!unlocked());
    window.set_rows(ModelRc::new(VecModel::from(rows)));
}

/// Shows the recorded attempts, asking for the code first.
pub(crate) fn show_attempts() {
    let line = if unlocked() {
        list_line()
    } else {
        NEEDS_CODE.to_owned()
    };
    open(2, &line);
}

fn play(row: usize) {
    let Some(vault) = vault() else { return };
    let Some(id) = with(|s| s.rows.get(row).copied()) else {
        return;
    };
    if !unlocked() {
        return;
    }
    let frames = vault.frames(id);
    if frames.is_empty() {
        with(|s| s.line = "Bu denemede görüntü yok.".into());
        return fill();
    }
    let mut at = 0;
    PLAY.with(|timer| {
        timer.start(TimerMode::Repeated, PICTURE_EVERY, move || {
            let window = with(|s| s.window.as_ref().map(ComponentHandle::clone_strong));
            let (Some(window), Some(frame)) = (window, frames.get(at)) else {
                return PLAY.with(Timer::stop);
            };
            at += 1;
            if let Ok(picture) = image::load_from_memory(frame) {
                let picture = picture.to_rgb8();
                let mut buffer =
                    SharedPixelBuffer::<Rgb8Pixel>::new(picture.width(), picture.height());
                buffer.make_mut_bytes().copy_from_slice(picture.as_raw());
                window.set_picture(Image::from_rgb8(buffer));
                window.set_playing(true);
            }
        });
    });
}

fn remove(row: usize) {
    let Some(vault) = vault() else { return };
    let Some(id) = with(|s| s.rows.get(row).copied()) else {
        return;
    };
    if !unlocked() {
        return;
    }
    PLAY.with(Timer::stop);
    if let Err(e) = vault.delete(id) {
        with(|s| s.line = format!("Silinemedi: {e}"));
    }
    if let Some(window) = with(|s| s.window.as_ref().map(ComponentHandle::clone_strong)) {
        window.set_playing(false);
    }
    changed();
}

/// The island's count, the open window and the settings page follow what changed.
fn changed() {
    let count = vault().map_or(0, |v| v.list().len());
    island::identity_attempts(count);
    fill();
    crate::shell::identity_changed();
}

/// What the settings page says: the last result, and a count of wrong codes that was not saved.
fn status_line() -> String {
    with(|s| match &s.unsaved {
        Some(why) => format!("{} {why}", s.status).trim_start().to_owned(),
        None => s.status.clone(),
    })
}

/// Fills the settings page's part.
pub(crate) fn fill_settings(page: &Identity) {
    let (profile, busy) = with(|s| (s.profile.clone(), s.busy));
    page.set_on(profile.enabled);
    page.set_guests(profile.guests);
    page.set_has_code(profile.code.is_some());
    page.set_has_voice(profile.voice.is_some());
    page.set_has_face(profile.face.is_some());
    page.set_models_ready(models_ready());
    let bytes = SPEAKER.size + DETECTOR.size + RECOGNIZER.size;
    page.set_models_label(format!("Modelleri indir ({} MB)", bytes / 1_000_000).into());
    page.set_status(status_line().into());
    page.set_busy(busy);
}

pub(crate) fn bind(page: &Identity) {
    page.on_set_on(|on| {
        guarded(move |profile| {
            if on && !(profile.code.is_some() && profile.voice.is_some() && models_ready()) {
                return Err("Açmadan önce modelleri indir, kod belirle ve sesini kaydet.");
            }
            profile.enabled = on;
            Ok(())
        });
    });
    page.on_set_guests(|on| {
        guarded(move |profile| {
            profile.guests = on;
            Ok(())
        });
    });
    page.on_set_code(|code| {
        guarded(move |profile| {
            profile.code = Some(CodeHash::new(&code)?);
            Ok(())
        });
    });
    page.on_unlock(|code| {
        let said = enter(&code).unwrap_or_else(|| {
            // This code was typed for the settings, not for the sentence.
            let_go();
            "Kod doğru; bu ayarlar 5 dakika açık.".into()
        });
        say(&said);
    });
    page.on_download(download);
    page.on_enroll_voice(enroll_voice);
    page.on_enroll_face(enroll_face);
    page.on_show_attempts(show_attempts);
    page.on_reset(reset);
    fill_settings(page);
}

fn say(status: &str) {
    with(|s| status.clone_into(&mut s.status));
    crate::shell::identity_changed();
}

fn refusal() -> &'static str {
    if with(|s| s.unreadable) {
        UNREADABLE
    } else {
        NEEDS_CODE
    }
}

/// A change of the choices, after the code.
fn guarded(change: impl FnOnce(&mut Profile) -> Result<(), &'static str>) {
    if !unlocked() {
        return say(refusal());
    }
    end_enrollment();
    let mut profile = with(|s| s.profile.clone());
    let result = change(&mut profile)
        .map_err(str::to_owned)
        .and_then(|()| save(profile));
    say(result.err().as_deref().unwrap_or("Kaydedildi."));
}

fn save(profile: Profile) -> Result<(), String> {
    if with(|s| s.resetting) {
        return Err("Sıfırlanıyor; biraz bekle.".into());
    }
    let vault = vault().ok_or("Kimlik klasörü bulunamadı.")?;
    vault
        .save_profile(&profile)
        .map_err(|e| format!("Kaydedilemedi: {e}"))?;
    with(|s| {
        s.profile = profile;
        // A choice changed: nobody is owner or asked from before. A wait for wrong codes stays.
        s.session = Session::after(s.session.penalty(clock()), clock());
    });
    arm();
    Ok(())
}

/// Needs the code, but not when the profile that holds it is broken. It takes every recording too.
/// The deleting runs on a thread, as a stuck camera must not freeze the windows.
fn reset() {
    if with(|s| s.resetting) {
        return;
    }
    if !with(|s| s.unreadable) && !unlocked() {
        return say(NEEDS_CODE);
    }
    with(|s| s.resetting = true);
    stop_recording();
    end_enrollment();
    close();
    say("Siliniyor…");
    let (filming, vault) = with(|s| (s.filming.take(), s.vault.clone()));
    let spawned = thread::Builder::new()
        .name("nyx-identity-reset".into())
        .spawn(move || {
            // Its last pictures are written before the folder goes.
            if let Some(thread) = filming {
                let _ = thread.join();
            }
            let result = vault.map_or(Ok(()), |v| v.wipe().map_err(|e| e.to_string()));
            let _ = slint::invoke_from_event_loop(move || reset_done(result));
        });
    if let Err(e) = spawned {
        reset_done(Err(e.to_string()));
    }
}

fn reset_done(result: Result<(), String>) {
    with(|s| s.resetting = false);
    // What could not be deleted stays behind the code it had.
    if let Err(e) = result {
        changed();
        return say(&format!("Silinemedi: {e}"));
    }
    with(|s| {
        s.profile = Profile::default();
        s.session = Session::default();
        s.typed = None;
        s.unreadable = false;
        s.unsaved = None;
    });
    arm();
    changed();
    say("Sıfırlandı.");
}

/// Only from the settings page's button.
fn download() {
    if crate::gate::pass("download").is_err() || with(|s| std::mem::replace(&mut s.busy, true)) {
        return;
    }
    say("İndiriliyor…");
    let done = |result: Result<(), String>| {
        with(|s| s.busy = false);
        say(&result.err().map_or_else(
            || "Modeller hazır.".to_owned(),
            |e| format!("İndirilemedi: {e}"),
        ));
    };
    let spawned = thread::Builder::new()
        .name("nyx-identity-download".into())
        .spawn(move || {
            let steps = || -> Result<(), String> {
                let files = files().ok_or("Model klasörü bulunamadı.")?;
                nyx_voice::ensure_sherpa(&files.library).map_err(|e| e.to_string())?;
                for (artifact, path) in [
                    (&SPEAKER, &files.speaker),
                    (&DETECTOR, &files.detector),
                    (&RECOGNIZER, &files.recognizer),
                ] {
                    nyx_voice::model::ensure(artifact, path, path).map_err(|e| e.to_string())?;
                }
                Ok(())
            };
            let result = steps();
            let _ = slint::invoke_from_event_loop(move || done(result));
        });
    if let Err(e) = spawned {
        done(Err(e.to_string()));
    }
}

fn enroll_voice() {
    if !unlocked() {
        return say(NEEDS_CODE);
    }
    if let Some(why) = voice::deaf() {
        return say(why);
    }
    with(|s| s.takes = Some(Vec::new()));
    ENROLL_END.with(|t| {
        t.start(TimerMode::SingleShot, ENROLL_FOR, || {
            end_enrollment();
            say("Ses kaydı yarıda kaldı; yeniden başlat.");
        });
    });
    arm();
    say("1/3: birkaç saniyelik bir cümle söyle.");
    voice::mic();
}

fn end_enrollment() {
    ENROLL_END.with(Timer::stop);
    NEXT_TAKE.with(Timer::stop);
    if with(|s| s.takes.take()).is_some() {
        arm();
    }
}

/// One sentence of the enrollment arrived.
fn take_voice() {
    let audio = with(|s| std::mem::take(&mut s.audio));
    let speaker = with(|s| s.speaker.clone());
    let embedding = (audio.len() >= ENOUGH_SAMPLES)
        .then(|| lock(&speaker).as_mut()?.embed(&audio))
        .flatten();
    let done = with(|s| {
        let takes = s.takes.as_mut()?;
        // Another speaker's sentence is not mixed in.
        takes.extend(embedding.filter(|new| takes.iter().all(|t| cosine(t, new) >= VOICE_NEAR)));
        (takes.len() >= TAKES).then(|| s.takes.take()).flatten()
    });
    match done {
        Some(takes) => {
            ENROLL_END.with(Timer::stop);
            let mut profile = with(|s| s.profile.clone());
            profile.voice = average(&takes);
            let result = save(profile);
            say(result.err().as_deref().unwrap_or("Sesin kaydedildi."));
        }
        None => {
            let next = with(|s| s.takes.as_ref().map_or(0, Vec::len)) + 1;
            say(&format!(
                "{next}/{TAKES}: birkaç saniyelik bir cümle daha söyle."
            ));
            NEXT_TAKE.with(|t| {
                t.start(TimerMode::SingleShot, Duration::from_millis(1200), || {
                    if with(|s| s.takes.is_some()) {
                        voice::mic();
                    }
                });
            });
        }
    }
}

fn enroll_face() {
    if !unlocked() {
        return say(NEEDS_CODE);
    }
    if with(|s| std::mem::replace(&mut s.busy, true)) {
        return;
    }
    say("Kamera açık: kameraya bak.");
    let faces = with(|s| s.faces.clone());
    let done = |result: Result<Vec<f32>, String>| {
        with(|s| s.busy = false);
        let result = result.and_then(|face| {
            let mut profile = with(|s| s.profile.clone());
            profile.face = Some(face);
            save(profile)
        });
        say(result.err().as_deref().unwrap_or("Yüzün kaydedildi."));
    };
    let spawned = thread::Builder::new()
        .name("nyx-identity-face".into())
        .spawn(move || {
            let takes = || -> Result<Vec<f32>, String> {
                let files = files().ok_or("Model klasörü bulunamadı.")?;
                load_faces(&faces, &files);
                let mut camera = Camera::open()?;
                let mut takes = Vec::new();
                for _ in 0..25 {
                    let picture = camera.frame()?;
                    let found = lock(&faces)
                        .as_ref()
                        .ok_or("Yüz modeli yüklenemedi.")?
                        .embed(&picture)?;
                    takes.extend(found);
                    if takes.len() >= 5 {
                        break;
                    }
                    thread::sleep(PICTURE_EVERY);
                }
                average(&takes)
                    .filter(|_| takes.len() >= 3)
                    .ok_or_else(|| "Yüz bulunamadı; ışığı artırıp yeniden dene.".into())
            };
            let result = takes();
            let _ = slint::invoke_from_event_loop(move || done(result));
        });
    if let Err(e) = spawned {
        done(Err(e.to_string()));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::gate;

    thread_local! {
        /// Whose voice every sentence is.
        pub(super) static SPEAKS: Cell<Option<Verdict>> = const { Cell::new(None) };
    }

    /// The owner is known, and every sentence from now on is said in `verdict`'s voice.
    pub(crate) fn speaks(verdict: Verdict, guests: bool) {
        with(|s| {
            s.profile = Profile {
                enabled: true,
                guests,
                // Made once, as it takes a while.
                code: s
                    .profile
                    .code
                    .take()
                    .or_else(|| CodeHash::new("1234-abcd").ok()),
                voice: Some(vec![1.0]),
                ..Profile::default()
            };
        });
        SPEAKS.set(Some(verdict));
    }

    /// Whether somebody is asked for a code.
    pub(crate) fn suspects() -> bool {
        with(|s| s.session.pending().is_some() || s.window.is_some())
    }

    #[test]
    fn a_guest_gets_light_and_sound_and_nothing_that_opens_or_cuts() {
        let ruled = |text: &str| match voice::rules(text).1 {
            Some(Ok((action, _))) => Some(harmless(&action)),
            _ => None,
        };
        assert_eq!(ruled("ışıkları aç"), Some(true));
        assert_eq!(ruled("saat kaç"), Some(true));
        assert_ne!(ruled("wifi'yi kapat"), Some(true));
        assert_ne!(ruled("youtube'u aç"), Some(true));
    }

    #[test]
    fn a_reset_needs_the_code_unless_the_profile_is_broken() {
        let locked = || {
            with(|s| {
                s.profile.code = CodeHash::new("1234-abcd").ok();
                s.typed = None;
            });
        };
        locked();
        reset();
        assert!(with(|s| !s.resetting && s.status == NEEDS_CODE));
        with(|s| s.typed = Some(Instant::now() + TYPED_FOR));
        reset();
        assert!(with(|s| s.resetting));
        reset_done(Err("dolu".into()));
        locked();
        with(|s| s.unreadable = true);
        reset();
        assert!(with(|s| s.resetting));
        reset_done(Ok(()));
        assert!(with(|s| !s.unreadable));
    }

    #[test]
    fn a_broken_profile_leaves_a_voice_the_harmless_alone() {
        voice::tests::reset();
        with(|s| s.unreadable = true);
        gate::ran();
        assert!(!admits("wifi'yi kapat", false));
        assert_eq!(gate::ran(), []);
        assert!(voice::tests::shown().contains(&BROKEN.to_owned()));
        assert!(!admits("ışıkları aç", false));
        assert_eq!(gate::ran(), [Action::Power(true)]);
        // Stopping still works for anyone, and nobody is asked for a code nobody can check.
        voice::tests::shown();
        assert!(!admits("dur", false));
        assert!(!voice::tests::shown().contains(&BROKEN.to_owned()));
        assert!(!suspects());
        with(|s| s.unreadable = false);
    }

    #[test]
    fn a_code_typed_before_one_is_set_is_no_wrong_one() {
        with(|s| {
            s.profile.code = None;
            s.session = Session::default();
        });
        for _ in 0..5 {
            assert_eq!(enter("1234-abcd").as_deref(), Some(NO_CODE));
        }
        assert_eq!(with(|s| s.session.waits(clock())), None);
    }

    #[test]
    fn a_changed_setting_keeps_the_wait_for_wrong_codes() {
        let dir = std::env::temp_dir().join(format!("nyx-hub-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        with(|s| {
            s.vault = Some(Arc::new(Vault::new(dir.clone(), Dpapi)));
            s.profile.code = CodeHash::new("1234-abcd").ok();
        });
        for _ in 0..3 {
            assert!(enter("yanlış").is_some());
        }
        save(with(|s| s.profile.clone())).unwrap();
        assert!(enter("1234-abcd").unwrap().contains("bekle"));
        // And so does a restart.
        let kept = vault().unwrap().penalty(unix_ms());
        assert!(kept.wrong == 3 && kept.left > 0, "{kept:?}");
        with(|s| *s = State::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_count_that_was_not_saved_stays_in_sight_of_the_settings() {
        let dir = std::env::temp_dir().join(format!("nyx-hub-unsaved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // A file where the folder should be.
        std::fs::write(&dir, "").unwrap();
        with(|s| {
            s.vault = Some(Arc::new(Vault::new(dir.clone(), Dpapi)));
            s.profile.code = CodeHash::new("1234-abcd").ok();
        });
        say(&enter("yanlış").unwrap());
        let line = status_line();
        assert!(
            line.starts_with("Kod yanlış.") && line.contains("kaydedilemedi"),
            "{line}"
        );
        std::fs::remove_file(&dir).unwrap();
        say(&enter("yanlış").unwrap());
        assert_eq!(status_line(), "Kod yanlış.");
        with(|s| *s = State::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_large_picture_is_shrunk_without_overflow() {
        assert_eq!(shrunk(1280, 720), 360);
        assert_eq!(shrunk(641, 10_000_000), 9_984_399);
        assert_eq!(shrunk(5_000, 1), 1);
    }

    #[test]
    fn a_reset_locks_until_it_ends_and_a_failed_one_keeps_the_code() {
        with(|s| {
            s.profile.code = CodeHash::new("1234-abcd").ok();
            s.typed = Some(Instant::now() + TYPED_FOR);
            s.resetting = true;
        });
        assert!(!unlocked());
        assert!(save(Profile::default()).is_err());
        reset_done(Err("dolu".into()));
        assert!(with(|s| !s.resetting && s.profile.code.is_some()));
        reset_done(Ok(()));
        assert!(with(|s| s.profile.code.is_none()));
    }

    #[test]
    fn an_action_not_listed_is_not_harmless() {
        use crate::command::Wireless;
        for action in [
            Action::Stop,
            Action::CancelTimers,
            Action::Screen(10),
            Action::SetScreen(10),
            Action::Radio(Wireless::Wifi, true),
            Action::Later(Duration::from_secs(1), Box::new(Action::Time)),
            Action::App(Vec::new()),
            Action::Site(String::new()),
            Action::Playlist(String::new()),
        ] {
            assert!(!harmless(&action), "{action:?}");
        }
    }

    #[test]
    fn off_admits_everything() {
        assert!(admits("wifi'yi kapat", false));
    }

    #[test]
    fn a_guest_does_not_have_a_rule_take_what_only_the_owner_starts() {
        voice::tests::reset();
        speaks(Verdict::Stranger, true);
        gate::ran();
        assert!(!admits("sınav modunu kapat", false));
        assert_eq!(gate::ran(), []);
        gate::held();
        assert!(!admits("nerede kalmıştım", false));
        assert!(gate::held().is_empty(), "the work is the owner's");
        assert!(!admits("modu kapat", false));
        assert_eq!(gate::ran().len(), 1, "the light's mode is anybody's");
    }

    #[test]
    fn a_stranger_neither_asks_lychnos_nor_has_a_process_stopped() {
        voice::tests::reset();
        gate::held();
        // What `admits` runs for a voice it does not know.
        for text in ["4321 numaralı süreci durdur", "hangi portlar kullanımda"] {
            assert!(!run_harmless(text), "{text}");
            assert!(!gate::held().contains(&"lychnos".to_owned()), "{text}");
        }
    }

    #[test]
    fn a_cancelled_reminder_is_no_stop_word_and_dur_is_anybody_s() {
        voice::tests::reset();
        speaks(Verdict::Owner, false);
        for text in [
            "toplantı hatırlatıcısını iptal et",
            "Hatırlatıcıyı iptal et.",
        ] {
            assert!(admits(text, false), "{text}");
        }
        speaks(Verdict::Stranger, false);
        for text in ["dur", "Yeter.", "iptal et"] {
            assert!(!admits(text, false), "{text}");
            assert!(!suspects(), "{text}");
        }
    }

    #[cfg(feature = "fake-light")]
    mod after_the_code {
        use std::rc::Rc;

        use slint::{
            PlatformError,
            platform::{
                Platform, WindowAdapter,
                software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
            },
        };

        use super::*;
        use crate::command::Wireless;

        /// Windows without a screen, for the one that asks the code.
        struct Offscreen;

        impl Platform for Offscreen {
            fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
                Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
            }
        }

        const CODE: &str = "1234-abcd";
        const WIFI: &str = "wifi'yi kapat";

        /// Nobody has spoken yet, and the next sentences are said in `verdict`'s voice.
        fn fresh(verdict: Verdict) {
            // The second time on a thread it is there already.
            let _ = slint::platform::set_platform(Box::new(Offscreen));
            voice::tests::reset();
            with(|s| {
                s.session = Session::default();
                s.held = None;
                s.window = None;
            });
            speaks(verdict, false);
            gate::ran();
            voice::tests::shown();
        }

        fn wifi_off() -> [Action; 1] {
            [Action::Radio(Wireless::Wifi, false)]
        }

        /// As if the sentence had been held for `time`.
        fn age(time: Duration) {
            with(|s| {
                let held = s.held.as_mut().expect("a sentence is held");
                held.at = held.at.checked_sub(time).unwrap();
            });
        }

        #[test]
        fn after_the_code_only_the_owner_s_own_voice_does_more_than_the_harmless() {
            for (verdict, typed, harmless, more) in [
                (Verdict::Owner, false, true, true),
                (Verdict::Owner, true, true, true),
                (Verdict::Unseen, false, false, false),
                (Verdict::Unseen, true, true, true),
                (Verdict::Unsure, false, false, false),
                (Verdict::Unsure, true, true, false),
                (Verdict::Unknown, false, false, false),
                (Verdict::Unknown, true, true, false),
                (Verdict::Stranger, false, false, false),
                (Verdict::Stranger, true, false, false),
            ] {
                for (text, runs) in [("ışıkları aç", harmless), (WIFI, more)] {
                    fresh(verdict);
                    if typed {
                        assert_eq!(enter(CODE), None);
                    }
                    voice::tests::hear(text);
                    assert_eq!(
                        gate::ran().len(),
                        usize::from(runs),
                        "{verdict:?} {typed} {text}"
                    );
                    assert_eq!(suspects(), !runs, "{verdict:?} {typed} {text}");
                }
            }
        }

        #[test]
        fn the_sentence_the_code_was_asked_for_runs_once() {
            // Outside the owner's time, and inside it.
            for known in [false, true] {
                fresh(Verdict::Unsure);
                if known {
                    assert_eq!(enter(CODE), None);
                }
                voice::tests::hear(WIFI);
                assert_eq!(gate::ran(), []);
                assert!(with(|s| s.line.contains(WIFI)), "it is shown what will run");
                submit("", "yanlış");
                assert_eq!(gate::ran(), [], "a wrong code runs nothing");
                assert!(with(|s| s.line.contains(WIFI)), "and still shows it");
                assert!(with(|s| s.held.is_some()));
                submit("", CODE);
                assert_eq!(gate::ran(), wifi_off());
                assert!(!suspects());
                submit("", CODE);
                assert_eq!(gate::ran(), [], "only once");
                // Neither it nor another runs on the same code.
                for text in [WIFI, "youtube'u aç"] {
                    voice::tests::hear(text);
                    assert_eq!(gate::ran(), [], "{text}");
                    assert!(suspects(), "{text}");
                }
            }
        }

        #[test]
        fn a_held_sentence_grows_old() {
            fresh(Verdict::Unsure);
            voice::tests::hear(WIFI);
            age(HELD_FOR);
            voice::tests::shown();
            submit("", CODE);
            assert_eq!(gate::ran(), []);
            assert!(voice::tests::shown().contains(&TOO_OLD.to_owned()));
            assert!(with(|s| s.held.is_none()));
            // Nor does a wrong code promise it anew.
            fresh(Verdict::Unsure);
            voice::tests::hear(WIFI);
            age(HELD_FOR);
            submit("", "yanlış");
            assert!(with(|s| s.line.ends_with(OLD) && s.held.is_none()));
            submit("", CODE);
            assert_eq!(gate::ran(), []);
        }

        #[test]
        fn a_code_being_typed_for_something_else_runs_no_sentence() {
            fresh(Verdict::Unsure);
            show_attempts();
            let before = with(|s| s.window.as_ref().unwrap().as_weak());
            voice::tests::hear(WIFI);
            assert!(before.upgrade().is_none(), "what was typed went with it");
            assert!(with(|s| s.window.is_some() && s.held.is_some()));
        }

        #[test]
        fn a_known_owner_s_voice_or_dur_over_hers_ends_it() {
            for hush in [false, true] {
                fresh(Verdict::Owner);
                voice::tests::hear("saat kaç");
                speaks(Verdict::Unsure, false);
                voice::tests::hear(WIFI);
                assert!(with(|s| s.held.is_some()));
                if hush {
                    voice::tests::hush_now();
                } else {
                    speaks(Verdict::Owner, false);
                    voice::tests::hear("saat kaç");
                }
                gate::ran();
                assert!(
                    with(|s| s.held.is_none() && !s.line.contains(WIFI)),
                    "{hush}"
                );
                submit("", CODE);
                assert_eq!(gate::ran(), [], "{hush}");
            }
        }

        #[test]
        fn what_is_heard_meanwhile_never_takes_the_held_sentence_s_place() {
            for verdict in [Verdict::Unsure, Verdict::Unknown] {
                fresh(Verdict::Unsure);
                voice::tests::hear(WIFI);
                speaks(verdict, false);
                voice::tests::hear("youtube'u aç");
                submit("", CODE);
                assert_eq!(gate::ran(), wifi_off(), "{verdict:?}");
            }
        }

        #[test]
        fn a_held_sentence_goes_with_its_question() {
            let ends: [(&str, fn()); 6] = [
                ("a stranger", || {
                    speaks(Verdict::Stranger, false);
                    voice::tests::hear("youtube'u aç");
                }),
                ("the owner", || {
                    speaks(Verdict::Owner, false);
                    voice::tests::hear("saat kaç");
                }),
                ("dur", || voice::tests::hear("dur")),
                ("the window closed", close),
                ("the code for the recordings", || {
                    show_attempts();
                }),
                ("the code in the settings", || {
                    assert_eq!(enter(CODE), None);
                }),
            ];
            for (what, end) in ends {
                fresh(Verdict::Unsure);
                voice::tests::hear(WIFI);
                assert!(with(|s| s.held.is_some()), "{what}");
                end();
                gate::ran();
                submit("", CODE);
                assert_eq!(gate::ran(), [], "{what}");
            }
        }

        #[test]
        fn a_voice_unlike_the_owner_s_has_no_sentence_held() {
            for typed in [false, true] {
                fresh(Verdict::Unknown);
                if typed {
                    assert_eq!(enter(CODE), None);
                }
                voice::tests::hear(WIFI);
                assert!(suspects());
                submit("", CODE);
                assert_eq!(gate::ran(), [], "{typed}");
            }
        }

        #[test]
        fn an_answer_is_not_held_and_runs_only_the_harmless() {
            for (text, meant, runs) in [
                ("ışıkları aç", Action::Power(true), true),
                (WIFI, Action::Radio(Wireless::Wifi, false), false),
            ] {
                fresh(Verdict::Unsure);
                assert_eq!(enter(CODE), None);
                voice::tests::asks_whether(text, meant);
                voice::tests::answer("evet");
                assert_eq!(gate::ran().len(), usize::from(runs), "{text}");
                assert_eq!(suspects(), !runs, "{text}");
                submit("", CODE);
                assert_eq!(gate::ran(), [], "{text}");
            }
        }

        #[test]
        fn the_code_gives_an_unclear_voice_no_exam_and_no_routine() {
            let (_exam, dir) = crate::exam::tests::under_way("unclear");
            for text in ["geçti", "sınavı bitir"] {
                fresh(Verdict::Unsure);
                assert_eq!(enter(CODE), None);
                voice::tests::hear(text);
                assert!(suspects(), "{text}");
                assert_eq!(crate::exam::tests::answered(), 0, "{text}");
            }
            let _ = std::fs::remove_dir_all(dir);
            fresh(Verdict::Unsure);
            assert_eq!(enter(CODE), None);
            for text in [
                "bundan sonra sinema deyince wifi'yi kapat",
                "biraz daha",
                "5 dakika sonra ışığı kapat",
                "Işığı, bir saniye",
            ] {
                voice::tests::hear(text);
                assert_eq!(gate::ran(), [], "{text}");
                assert!(suspects(), "{text}");
                with(|s| s.session.forget_pending());
                close();
            }
        }

        #[test]
        fn a_sentence_for_kubra_is_held_for_her() {
            fresh(Verdict::Unsure);
            crate::kubra::enable_for_test(true);
            voice::tests::hear_kubra(WIFI);
            submit("", CODE);
            assert_eq!(gate::ran(), [], "Nyx does not run what was said to Kübra");
            // Her own gates still stand.
            let shown = voice::tests::shown();
            // A full screen in front of this PC is the gate she meets first.
            let why = crate::island::line_for_test(
                "Tam ekranda Kübra çalışmaz.",
                "Onay için dinamik adayı aç.",
            );
            assert_eq!(shown.last().unwrap(), why);
            crate::kubra::enable_for_test(false);
            voice::tests::reset();
        }
    }

    #[test]
    fn a_stranger_does_not_hear_why_the_owner_s_request_failed() {
        let asked = |by: &dyn Fn()| {
            voice::tests::shown();
            by();
            voice::tests::shown().join("|")
        };
        let typed = || voice::typed("neden yapmadın", false).unwrap();
        voice::tests::reset();
        speaks(Verdict::Stranger, true);
        why::note(Why::Refused);
        let said = asked(&|| assert!(!admits("neden yapmadın", false)));
        assert_eq!(said, GUEST_ONLY);
        // The owner still learns it, not that the stranger was turned away.
        assert!(asked(&typed).contains("güvenli"));
        // What the stranger wanted done is told by its kind alone.
        assert!(!admits("notlar klasörünü aç", false));
        let said = asked(&typed);
        assert!(
            said.contains("Misafir") && !said.contains("notlar"),
            "{said}"
        );
    }

    #[test]
    fn a_voice_not_known_is_the_reason_unless_it_asked_for_one() {
        voice::tests::reset();
        let line = || {
            voice::tests::shown();
            voice::typed("neden yapmadın", false).unwrap();
            voice::tests::shown().join("|")
        };
        // Without the window and the camera of the real refusal.
        let refuse = || voice::show(NyxState::Error, UNSURE, true);
        deny("wifi'yi kapat", Why::Voice, refuse);
        assert!(line().contains("tanıyamadım"));
        why::note(Why::Refused);
        deny("neden yapmadın", Why::Voice, refuse);
        assert!(line().contains("güvenli"));
        // The owner's own is still under way: who else spoke is no reason for it.
        why::begin();
        deny("wifi'yi kapat", Why::Voice, refuse);
        assert!(line().contains("henüz bilmiyorum"));
    }
}
