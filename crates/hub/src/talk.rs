//! Talk about what is no command: a model on this computer answers on a thread of its own, sentence
//! by sentence, through [`crate::voice::talked`]. It runs nothing: a command comes back as text for
//! [`crate::voice`] to check like any model's answer, and what needs the cloud comes back as such.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nyx_light::app;
use nyx_talk::{Brain, Config, LIMITS, Language, Outcome, Reactions, Talk};
use nyx_voice::{
    VoiceError,
    llm::{End, Limits, Llm, Paths},
    model::{self, Artifact},
};

use crate::{
    cloud::{self, Turns},
    document, guess, island, paths, plan, selected, speech, system,
};

/// The model that talks.
const BRAIN: Brain = nyx_talk::GEMMA_4_E4B;
/// Where "Modelleri indir" gets it.
const SOURCE: Artifact = Artifact {
    url: "https://huggingface.co/unsloth/gemma-4-E4B-it-GGUF/resolve/bfc15c382204943c3a8fff0c750b94ae2364d7a3/gemma-4-E4B-it-Q4_K_M.gguf",
    size: 4_977_171_584,
    sha256: "85a896a047553e842f25297ee5b031d64ff30147d9c4af17b1e4b394cd1fab87",
    archive: false,
    root: None,
};

/// How many minutes without a word before the model leaves the GPU, as the settings offer them. A load
/// takes over ten seconds, so it stays for as long as a conversation does.
const STAYS: [u16; 3] = [10, 30, 60];
/// The one chosen.
static IDLE: AtomicU16 = AtomicU16::new(STAYS[0]);

/// How long the smaller model gets to leave the GPU, looked at every [`ROOM_WAIT`].
const ROOM_TRIES: u32 = 10;
const ROOM_WAIT: Duration = Duration::from_millis(200);

/// The written chat's: no sentence said has it, and the chat shows by itself that the model loads.
pub(crate) const CHAT_TICKET: u64 = u64::MAX - 2;

/// What a written answer may take: it is longer than a spoken one, and nobody waits to hear it.
const WRITTEN: Limits = Limits {
    load: Duration::from_secs(60),
    first: Duration::from_secs(30),
    total: Duration::from_secs(180),
};

const COVERED: &str = "Oyun ya da tam ekran açıkken sohbet edemiyorum.";
const LOADING: &str = "Sohbet için henüz hazır değilim, birazdan yine dene.";
const NO_ROOM: &str = "Ekran kartında yer yok, şimdilik sohbet edemiyorum.";
const HALF: &str = "Çeviri yarım kaldı.";
/// The line for a model that failed, whose reason the settings keep.
pub(crate) const CANNOT: &str = "Sohbet edemedim; nedeni ayarlarda.";

/// What comes back of a sentence.
#[derive(Debug, PartialEq)]
pub(crate) enum Said {
    /// The model has to load first, which takes a while.
    Loading,
    /// One more sentence of her answer; the end follows.
    Sentence(String),
    /// The whole answer, after its sentences.
    Done(String),
    /// A command by its name, not checked yet, and what she says once it worked.
    Command {
        command: String,
        remark: Option<String>,
    },
    /// Only the cloud can tell; these turns may go along.
    Cloud(Turns),
    /// The cloud is asked first, and no model was; these turns may go along.
    First(Turns),
    Translated(String),
    /// Why there is no translation, and the model's error if it failed. The cloud gets none of it.
    Untranslated(&'static str, Option<String>),
    /// What a file says; as with a translation, the cloud gets none of it.
    Read(String),
    /// Why a file is not told, and the model's error if it failed.
    Unread(String, Option<String>),
    /// Several files fit.
    Which(paths::Choice),
    /// The sentence, which came from there, is about no file after all.
    NoFile(document::Back),
    /// It is about one, which only her name may have told.
    NeedsName,
    Cancelled,
    /// She cannot talk now, for this reason.
    NotReady(&'static str),
    Failed(String),
    /// What the model read out of an answer of the welcome; none if it came to no whole reading.
    Extracted(Option<String>),
}

/// Why the model gave no whole answer outside the conversation.
pub(crate) enum Trouble {
    Cancelled,
    /// What to say, and the model's error if it failed.
    Failed(&'static str, Option<String>),
}

/// What she knows as the sentence comes.
struct Facts {
    now: String,
    playing: String,
    system: String,
    notes: Vec<String>,
    profile: Vec<String>,
}

struct Turn {
    text: String,
    /// The answer is to be in English.
    english: bool,
    facts: Facts,
    gpu: bool,
    ticket: u64,
    cancel: Arc<AtomicBool>,
    /// Asks the smaller model to leave the GPU.
    room: Box<dyn Fn() + Send>,
    limits: Limits,
}

/// What comes of a request of the written chat.
pub(crate) enum Step<'a> {
    Text(&'a str),
    /// The last of it: how the answer ended, or why there is none.
    End(Result<nyx_chat::End, String>),
}

/// Takes each [`Step`] on the model's thread; `false` ends the answer.
pub(crate) type Steps = Box<dyn FnMut(Step<'_>) -> bool + Send>;

enum Job {
    Turn(Box<Turn>),
    /// The turn's text into that language, outside the conversation.
    Translate(Box<Turn>, Language),
    /// A file is to be told, outside the conversation; without the model for this reason.
    Read(Box<Turn>, document::Ask, Option<&'static str>),
    /// The same for a text that is selected.
    Selected(Box<Turn>, selected::Ask, Option<&'static str>),
    /// The turn's text is a whole request, outside the conversation.
    Extract(Box<Turn>),
    /// An answer from elsewhere to a sentence, which was English or not.
    Remember {
        user: String,
        reply: String,
        english: bool,
    },
    Note {
        user: String,
        result: String,
        worked: bool,
    },
    Forget,
    /// The cloud is asked the turn's text first: only the turns before it are looked up.
    First(Box<Turn>),
    /// Words are about to come: the model loads meanwhile.
    Warm,
    /// How long the model stays was changed.
    Stay,
    /// The GPU is needed elsewhere.
    Rest,
    /// A line of a song's words into that language; the answer goes to the function given, not
    /// into the conversation.
    Lyric(Box<Turn>, Language, Box<dyn FnOnce(Option<String>) + Send>),
    /// The turn's text is a whole request of the written chat, which is a conversation of its own.
    Chat(Box<Turn>, Steps),
}

/// Posts a request to the model and hands on each piece of its reply, as [`Llm::stream`] does.
type Model<'a> =
    dyn FnMut(&Turn, &str, &mut dyn FnMut(&str) -> bool) -> Result<End, VoiceError> + 'a;

/// The most jobs that wait for the model. A control job is never dropped.
const MAX_WAITING: usize = 32;

struct Worker {
    jobs: Sender<Job>,
    /// How many of them the thread has not taken yet.
    waiting: Arc<AtomicUsize>,
    thread: JoinHandle<()>,
}

thread_local! {
    static WORKER: RefCell<Option<Worker>> = const { RefCell::new(None) };
    /// Stops the latest answer.
    static CANCEL: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
    /// Stops the answers of the written chat that wait or run; a meeting's summary is one too.
    static CHAT: RefCell<Vec<Arc<AtomicBool>>> = const { RefCell::new(Vec::new()) };
    /// Counts the English ones, whose lines come in turn.
    static ENGLISH_REACTIONS: Cell<usize> = const { Cell::new(0) };
    static REACTIONS: RefCell<Reactions> = RefCell::new(Reactions::new(
        u64::from(island::clock::now().millis) << 6 | u64::from(island::clock::now().second),
    ));
}

fn models() -> Result<PathBuf, VoiceError> {
    Ok(nyx_voice::local_app_data()?.join(r"GearTech\Nyx\models"))
}

/// Whether the model and its server are on this computer.
pub(crate) fn present() -> bool {
    models().is_ok_and(|models| {
        models.join(BRAIN.file).is_file() && Paths::under(&models).server.is_file()
    })
}

/// How much [`ensure`] fetches when nothing is there yet, in bytes.
pub(crate) fn download_size() -> u64 {
    SOURCE.size
}

/// Fetches the model unless it is there; a part of "Modelleri indir" and of nothing else.
pub(crate) fn ensure() -> Result<(), VoiceError> {
    let file = models()?.join(BRAIN.file);
    model::ensure(&SOURCE, &file, &file)
}

/// Has the model answer `text`, with the memory's `notes` in view. What comes of it goes to
/// [`crate::voice::talked`] with `ticket`, the end always and last; `false` when no thread can
/// start, and nothing comes.
pub(crate) fn ask(
    text: &str,
    profile: Vec<String>,
    notes: Vec<String>,
    gpu: bool,
    ticket: u64,
) -> bool {
    cancel();
    let flag = Arc::new(AtomicBool::new(false));
    CANCEL.set(Some(flag.clone()));
    put(Job::Turn(Box::new(Turn {
        // In English as it was said, not as the rules read it.
        text: crate::english::original(text),
        english: crate::english::on(),
        facts: facts(profile, notes),
        gpu,
        ticket,
        cancel: flag,
        room: Box::new(guess::room()),
        limits: LIMITS,
    })))
}

/// The turns the cloud may see before `text`, which it is asked first: they come back with `ticket` as
/// [`Said::First`], and no model loads. `false` as for [`ask`].
pub(crate) fn first(text: &str, ticket: u64) -> bool {
    put(Job::First(alone(text, false, ticket)))
}

/// Loads the model for what is about to be said; without room for it nothing happens.
pub(crate) fn warm() {
    put(Job::Warm);
}

/// The minutes the model stays loaded without a word, as [`STAYS`] has them: anything else is the
/// first.
pub(crate) fn set_stay(minutes: u16) {
    let known = STAYS.contains(&minutes);
    IDLE.store(if known { minutes } else { STAYS[0] }, Ordering::Relaxed);
    if running() {
        put(Job::Stay);
    }
}

/// The same by its place in [`STAYS`], the settings' list; the minutes chosen.
pub(crate) fn pick_stay(index: i32) -> u16 {
    let at = usize::try_from(index).unwrap_or_default();
    set_stay(STAYS.get(at).copied().unwrap_or(STAYS[0]));
    IDLE.load(Ordering::Relaxed)
}

pub(crate) fn stay_index() -> i32 {
    let chosen = IDLE.load(Ordering::Relaxed);
    (0..)
        .zip(STAYS)
        .find(|(_, stay)| *stay == chosen)
        .map_or(0, |(at, _)| at)
}

/// [`ask`] for a translation of `text`, which the conversation neither sees nor keeps.
pub(crate) fn translate(text: &str, to: Language, gpu: bool, ticket: u64) -> bool {
    put(Job::Translate(alone(text, gpu, ticket), to))
}

/// Translates one line of a song's words without touching the conversation or what is being
/// said; `done` gets the translation on the model's thread, `None` when there is none.
pub(crate) fn lyric(
    text: &str,
    to: Language,
    gpu: bool,
    done: Box<dyn FnOnce(Option<String>) + Send>,
) -> bool {
    let turn = Turn {
        text: text.to_owned(),
        english: false,
        facts: Facts {
            now: String::new(),
            playing: String::new(),
            system: String::new(),
            notes: Vec::new(),
            profile: Vec::new(),
        },
        gpu,
        // No command has this ticket, so a "loading" from the model is not shown.
        ticket: u64::MAX - 1,
        cancel: Arc::new(AtomicBool::new(false)),
        room: Box::new(guess::room()),
        limits: LIMITS,
    };
    put(Job::Lyric(Box::new(turn), to, done))
}

/// Has the model stream the answer to the request `body` of the written chat until `stop` is set; a
/// sentence said to Nyx ends it too, as she has one model for both. `false` when no thread can start,
/// and nothing comes.
pub(crate) fn chat(body: String, gpu: bool, stop: Arc<AtomicBool>, steps: Steps) -> bool {
    CHAT.with_borrow_mut(|flags| {
        // The job holds the other end until it is done.
        flags.retain(|flag| Arc::strong_count(flag) > 1);
        flags.push(stop.clone());
    });
    let turn = Turn {
        text: body,
        english: false,
        facts: Facts {
            now: String::new(),
            playing: String::new(),
            system: String::new(),
            notes: Vec::new(),
            profile: Vec::new(),
        },
        gpu,
        ticket: CHAT_TICKET,
        cancel: stop,
        room: Box::new(guess::room()),
        limits: WRITTEN,
    };
    put(Job::Chat(Box::new(turn), steps))
}

/// [`translate`] for what a file says; why the model `cannot` tell it is said once it is needed.
pub(crate) fn read(
    ask: document::Ask,
    cannot: Option<&'static str>,
    gpu: bool,
    ticket: u64,
) -> bool {
    put(Job::Read(alone("", gpu, ticket), ask, cannot))
}

/// [`read`] for what is selected in the program in front.
pub(crate) fn selected(
    ask: selected::Ask,
    cannot: Option<&'static str>,
    gpu: bool,
    ticket: u64,
) -> bool {
    put(Job::Selected(alone("", gpu, ticket), ask, cannot))
}

/// Has the model answer the request `body` once, outside the conversation; what comes of it goes
/// to [`crate::voice::talked`] with `ticket`.
pub(crate) fn extract(body: &str, gpu: bool, ticket: u64) -> bool {
    put(Job::Extract(alone(body, gpu, ticket)))
}

/// A turn outside the conversation; the one before it is stopped.
fn alone(text: &str, gpu: bool, ticket: u64) -> Box<Turn> {
    cancel();
    let flag = Arc::new(AtomicBool::new(false));
    CANCEL.set(Some(flag.clone()));
    let facts = Facts {
        now: String::new(),
        playing: String::new(),
        system: String::new(),
        notes: Vec::new(),
        profile: Vec::new(),
    };
    Box::new(Turn {
        text: text.to_owned(),
        english: crate::english::on(),
        facts,
        gpu,
        ticket,
        cancel: flag,
        room: Box::new(guess::room()),
        limits: LIMITS,
    })
}

/// Stops the answer under way, the model and the voice alike; nothing more of it is said.
pub(crate) fn cancel() {
    for flag in CHAT.take() {
        flag.store(true, Ordering::Release);
    }
    if let Some(flag) = CANCEL.take() {
        flag.store(true, Ordering::Release);
        speech::stop();
    }
}

/// Her reply to small talk, which needs no model.
pub(crate) fn react(text: &str) -> Option<String> {
    let hour = u8::try_from(island::clock::now().hour).unwrap_or_default();
    if crate::english::on() {
        let turn = ENGLISH_REACTIONS.get();
        let line = nyx_talk::english::react(&crate::english::original(text), hour, turn)?;
        ENGLISH_REACTIONS.set(turn.wrapping_add(1));
        return Some(line.to_owned());
    }
    REACTIONS.with_borrow_mut(|reactions| reactions.react(text, hour, ""))
}

/// Whether `text` ends a talk under way.
pub(crate) fn ends(text: &str) -> bool {
    crate::english::on() && nyx_talk::english::ends(&crate::english::original(text))
        || nyx_talk::ends(text)
}

/// Notes an answer that came from elsewhere. The cloud may see it again, so nothing private.
pub(crate) fn remember(user: &str, reply: &str) {
    put(Job::Remember {
        user: crate::english::original(user),
        reply: crate::english::reply(reply).into_owned(),
        english: crate::english::on(),
    });
}

/// Notes a command of hers once it is known how it went.
pub(crate) fn note(user: &str, result: &str, worked: bool) {
    put(Job::Note {
        user: crate::english::original(user),
        result: crate::english::reply(result).into_owned(),
        worked,
    });
}

/// Forgets the conversation.
pub(crate) fn forget() {
    if running() {
        put(Job::Forget);
    }
}

/// Takes the model off the GPU after the answer under way.
pub(crate) fn rest() {
    if running() {
        put(Job::Rest);
    }
}

/// Ends the thread and its server at the end, as [`guess::stop`] does.
pub(crate) fn stop() {
    cancel();
    if let Some(worker) = WORKER.take() {
        drop(worker.jobs);
        guess::finish(worker.thread, guess::STOP_WAIT);
    }
}

fn facts(profile: Vec<String>, notes: Vec<String>) -> Facts {
    let (playing, volume) = island::with_island(|island| {
        let playing = if island.get_playing() {
            format!("{}, {}", island.get_artist(), island.get_title())
        } else {
            String::new()
        };
        (playing, island.get_volume())
    })
    .unwrap_or((String::new(), -1));
    let mut state = Vec::new();
    if let Some(light) = app::with(nyx_light::glance) {
        let mode = if light.on { "açık" } else { &light.mode };
        state.push(format!("ışık {mode}"));
    }
    if volume >= 0 {
        state.push(format!("ses yüzde {volume}"));
    }
    if let Some(battery) = system::battery() {
        state.push(format!("pil yüzde {}", battery.percent));
    }
    if let Some(online) = system::online() {
        let there = if online { "var" } else { "yok" };
        state.push(format!("internet {there}"));
    }
    Facts {
        now: plan::clock(),
        playing,
        system: state.join(", "),
        notes,
        profile,
    }
}

fn running() -> bool {
    #[cfg(test)]
    if tests::faked() {
        return true;
    }
    WORKER.with_borrow(Option::is_some)
}

fn put(job: Job) -> bool {
    #[cfg(test)]
    let Some(job) = tests::keep(job) else {
        return true;
    };
    WORKER.with_borrow_mut(|worker| {
        if worker.as_ref().is_some_and(|w| w.thread.is_finished()) {
            *worker = None;
        }
        let worker = match worker {
            Some(worker) => worker,
            None => match start() {
                Some(started) => worker.insert(started),
                None => return false,
            },
        };
        hand_in(&worker.jobs, &worker.waiting, job)
    })
}

/// Queues `job` without ever blocking; `false` when it is not taken.
fn hand_in(jobs: &Sender<Job>, waiting: &AtomicUsize, job: Job) -> bool {
    let control = matches!(job, Job::Forget | Job::Rest | Job::Stay);
    if !control && waiting.load(Ordering::Acquire) >= MAX_WAITING {
        return false;
    }
    waiting.fetch_add(1, Ordering::AcqRel);
    jobs.send(job).is_ok()
}

fn start() -> Option<Worker> {
    crate::gate::pass("talk model").ok()?;
    let (jobs, inbox) = mpsc::channel();
    let waiting = Arc::new(AtomicUsize::new(0));
    let taken = waiting.clone();
    let thread = thread::Builder::new()
        .name("nyx-talk".into())
        .spawn(move || work(&inbox, &taken))
        .ok()?;
    Some(Worker {
        jobs,
        waiting,
        thread,
    })
}

/// The thread's work until the end; the server ends with the model it owns.
fn work(jobs: &Receiver<Job>, waiting: &AtomicUsize) {
    let mut talk = Talk::new(Config::default());
    let mut llm = models().map(|models| BRAIN.llm(&models));
    loop {
        let wait = llm.as_ref().ok().filter(|llm| llm.loaded()).map(|llm| {
            let stay = Duration::from_secs(60 * u64::from(IDLE.load(Ordering::Relaxed)));
            stay.saturating_sub(llm.idle())
        });
        let next = match wait {
            None => jobs.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(wait) => jobs.recv_timeout(wait),
        };
        if next.is_ok() {
            waiting.fetch_sub(1, Ordering::AcqRel);
        }
        match next {
            Ok(Job::Rest) | Err(RecvTimeoutError::Timeout) => {
                llm.as_mut().map(Llm::stop).ok();
            }
            Ok(Job::Warm) => {
                llm.as_mut().map(|llm| llm.warm(true)).ok();
            }
            Ok(job) => run(&mut talk, job, &mut |turn, body, on_text| match &mut llm {
                Ok(llm) => stream(llm, turn, body, on_text),
                Err(error) => Err(VoiceError::Llm(error.to_string())),
            }),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// [`Llm::stream`] for `turn`; a GPU without room is tried again once the smaller model left it.
fn stream(
    llm: &mut Llm,
    turn: &Turn,
    body: &str,
    on_text: &mut dyn FnMut(&str) -> bool,
) -> Result<End, VoiceError> {
    if turn.gpu && (llm.loading() || llm.loads()) {
        hand(turn, Said::Loading);
    }
    for tried in 0..ROOM_TRIES {
        match llm.stream(body, turn.gpu, turn.limits, &turn.cancel, on_text) {
            Err(VoiceError::NoVram { .. }) => {}
            end => return end,
        }
        if tried == 0 {
            (turn.room)();
        }
        thread::sleep(ROOM_WAIT);
    }
    llm.stream(body, turn.gpu, turn.limits, &turn.cancel, on_text)
}

fn run(talk: &mut Talk, job: Job, model: &mut Model) {
    let now = Instant::now();
    match job {
        Job::Turn(turn) => {
            let said = if turn.cancel.load(Ordering::Acquire) {
                Said::Cancelled
            } else {
                answer(talk, &turn, now, model)
            };
            hand(&turn, said);
        }
        Job::Translate(turn, to) => {
            let said = if turn.cancel.load(Ordering::Acquire) {
                Said::Cancelled
            } else {
                translated(&turn, to, model)
            };
            hand(&turn, said);
        }
        Job::Read(turn, ask, cannot) => {
            let said = if turn.cancel.load(Ordering::Acquire) {
                Said::Cancelled
            } else {
                document::tell(ask, cannot, &turn.cancel, &mut |body, half| {
                    whole(&turn, body, half, model)
                })
            };
            hand(&turn, said);
        }
        Job::Selected(turn, ask, cannot) => {
            let said = if turn.cancel.load(Ordering::Acquire) {
                Said::Cancelled
            } else {
                selected::tell(&ask, cannot, &turn.cancel, &mut |body, half| {
                    whole(&turn, body, half, model)
                })
            };
            hand(&turn, said);
        }
        Job::Extract(turn) => {
            let said = if turn.cancel.load(Ordering::Acquire) {
                Said::Cancelled
            } else {
                match whole(&turn, &turn.text, HALF, model) {
                    Ok(reply) => Said::Extracted(Some(reply)),
                    Err(Trouble::Cancelled) => Said::Cancelled,
                    Err(Trouble::Failed(HALF, _)) => Said::Extracted(None),
                    Err(Trouble::Failed(why, _)) => Said::NotReady(why),
                }
            };
            hand(&turn, said);
        }
        Job::Remember {
            user,
            reply,
            english,
        } => {
            // What may be shared of it is judged in its own language.
            talk.speak_english(english);
            talk.remember(&user, &reply, now);
        }
        Job::Note {
            user,
            result,
            worked,
        } => talk.note_command(&user, &result, worked, now),
        Job::Forget => talk.forget(),
        Job::First(turn) => {
            let said = if turn.cancel.load(Ordering::Acquire) {
                Said::Cancelled
            } else {
                Said::First(talk.shared(now))
            };
            hand(&turn, said);
        }
        // The thread's own matter.
        Job::Rest | Job::Warm | Job::Stay => {}
        Job::Lyric(turn, to, done) => done(match translated(&turn, to, model) {
            Said::Translated(line) => Some(line),
            _ => None,
        }),
        Job::Chat(turn, mut steps) => {
            let end = written(&turn, &mut steps, model);
            steps(Step::End(end));
        }
    }
}

/// Streams a written answer; what was written until a limit stands.
fn written(turn: &Turn, steps: &mut Steps, model: &mut Model) -> Result<nyx_chat::End, String> {
    use nyx_chat::End as Ended;
    if turn.cancel.load(Ordering::Acquire) {
        return Ok(Ended::Stopped);
    }
    let end = model(turn, &turn.text, &mut |piece| steps(Step::Text(piece)));
    match end {
        Ok(End::Done) => Ok(Ended::Done),
        Ok(End::Cancelled) => Ok(Ended::Stopped),
        Ok(End::NotReady) if !turn.gpu => Err(COVERED.to_owned()),
        Ok(End::NotReady) => Err(LOADING.to_owned()),
        Ok(_) => Ok(Ended::Cut),
        Err(VoiceError::NoVram { .. }) => Err(NO_ROOM.to_owned()),
        // Its own words may name files of this computer.
        Err(_) => Err("Yerel model yanıt veremedi.".to_owned()),
    }
}

fn translated(turn: &Turn, to: Language, model: &mut Model) -> Said {
    let body = nyx_talk::translate_body(&turn.text, to);
    match whole(turn, &body, HALF, model) {
        Ok(line) => Said::Translated(line),
        Err(Trouble::Cancelled) => Said::Cancelled,
        Err(Trouble::Failed(line, error)) => Said::Untranslated(line, error),
    }
}

/// The model's whole answer to `body`; `half` is said when it was cut.
fn whole(
    turn: &Turn,
    body: &str,
    half: &'static str,
    model: &mut Model,
) -> Result<String, Trouble> {
    let mut out = String::new();
    let end = model(turn, body, &mut |piece| {
        out.push_str(piece);
        true
    });
    let out = out.trim();
    match end {
        Ok(End::Done) if !out.is_empty() => Ok(out.to_owned()),
        Ok(End::Cancelled) => Err(Trouble::Cancelled),
        Ok(End::NotReady) if !turn.gpu => Err(Trouble::Failed(COVERED, None)),
        Ok(End::NotReady) => Err(Trouble::Failed(LOADING, None)),
        // Cut in the middle, or nothing: not passed off as the whole.
        Ok(_) => Err(Trouble::Failed(half, None)),
        Err(VoiceError::NoVram { .. }) => Err(Trouble::Failed(NO_ROOM, None)),
        Err(error) => Err(Trouble::Failed(CANNOT, Some(error.to_string()))),
    }
}

fn answer(talk: &mut Talk, turn: &Turn, now: Instant, model: &mut Model) -> Said {
    let facts = nyx_talk::Facts {
        now: &turn.facts.now,
        playing: &turn.facts.playing,
        system: &turn.facts.system,
        notes: &turn.facts.notes,
    };
    talk.set_profile(turn.facts.profile.clone());
    talk.speak_english(turn.english);
    let outcome = talk.turn(
        &turn.text,
        &facts,
        now,
        |body, on_text| model(turn, body, on_text),
        &mut |sentence| hand(turn, Said::Sentence(sentence.to_owned())),
    );
    match outcome {
        Ok(Outcome::Talk(answer)) => Said::Done(answer),
        Ok(Outcome::Command { command, remark }) => Said::Command { command, remark },
        Ok(Outcome::Cloud) => Said::Cloud(talk.shared(now)),
        Ok(Outcome::Cancelled(_)) => Said::Cancelled,
        Ok(Outcome::NotReady) if !turn.gpu => Said::NotReady(COVERED),
        Ok(Outcome::NotReady) => Said::NotReady(LOADING),
        Err(VoiceError::NoVram { .. }) => Said::NotReady(NO_ROOM),
        Err(error) => Said::Failed(error.to_string()),
    }
}

/// Hands `said` to the main thread. Of an answer cancelled by then only the end arrives, as such.
fn hand(turn: &Turn, said: Said) {
    let (ticket, cancel) = (turn.ticket, turn.cancel.clone());
    if matches!(said, Said::Done(_) | Said::Cloud(_) | Said::First(_)) {
        crate::usage::talk();
    }
    if matches!(said, Said::Done(_) | Said::Command { .. } | Said::Cloud(_)) {
        crate::usage::model(false);
    }
    deliver(move || {
        let said = match (cancel.load(Ordering::Acquire), said) {
            (true, Said::Sentence(_) | Said::Loading) => return,
            (true, _) => Said::Cancelled,
            (false, said) => said,
        };
        crate::voice::talked(ticket, said);
    });
}

#[cfg(not(test))]
fn deliver(f: impl FnOnce() + Send + 'static) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(f);
}

#[cfg(test)]
fn deliver(f: impl FnOnce() + Send + 'static) {
    f();
}

/// Verbs that ask her to say something, not to do it.
const TELL: &[&str] = &["söyle", "anlat", "oku"];
/// Verbs a user also says of themselves or to others; they order nothing here.
const LOOSE: &[&str] = &["ara", "arat", "izle", "dinle"];

/// The words in small letters of each part of `text` between commas, "ve" and the like.
fn clauses(text: &str) -> Vec<Vec<String>> {
    let mut all = Vec::new();
    for part in text.split([',', '.', ';', ':', '!', '?', '…']) {
        let words = nyx_intent::normalize(part);
        let words: Vec<&str> = words.split_whitespace().collect();
        for clause in words.split(|word| ["ve", "sonra", "ardından"].contains(word)) {
            let clause = clause.strip_suffix(&["lütfen"]).unwrap_or(clause);
            if !clause.is_empty() {
                all.push(clause.iter().map(|word| (*word).to_owned()).collect());
            }
        }
    }
    all
}

/// Whether `words` end in one of `verbs` as an order: "aç", "açsana", "açın" or "açar mısın".
fn ends_in(words: &[String], verbs: &[&str]) -> bool {
    let Some((last, before)) = words.split_last() else {
        return false;
    };
    let told = |verb: &str| {
        last.strip_prefix(verb)
            .is_some_and(|rest| ["", "sana", "sene", "ın", "in", "un", "ün"].contains(&rest))
    };
    let asked = |verb: &str| {
        // "git" softens: "gider misin".
        let stem = if verb == "git" { "gid" } else { verb };
        ["mısın", "misin", "musun", "müsün"].contains(&last.as_str())
            && before.last().is_some_and(|word| {
                word.strip_prefix(stem)
                    .is_some_and(|rest| ["r", "ar", "er", "ır", "ir", "ur", "ür"].contains(&rest))
            })
    };
    verbs.iter().any(|verb| told(verb) || asked(verb))
}

fn does(words: &[String]) -> bool {
    let verbs = crate::voice::ORDERS.iter().copied();
    let verbs: Vec<&str> = verbs
        .filter(|verb| !TELL.contains(verb) && !LOOSE.contains(verb))
        .collect();
    ends_in(words, &verbs)
}

/// Whether `text` orders something done, so the ways for commands come first.
pub(crate) fn order(text: &str) -> bool {
    clauses(text).iter().any(|words| does(words))
}

/// Whether `text` asks for something to be done or planned, so it goes where it went before there
/// was a talk.
pub(crate) fn ordered(text: &str) -> bool {
    order(text) || nyx_talk::deed(text) || nyx_talk::plans(text)
}

/// Whether `text` must stay on this PC: it tells of the user's own life or of somebody in it, or it
/// asks for nothing at all; an order stays only for what is really private. While the talk is on,
/// this decides for every way to the cloud.
pub(crate) fn stays(text: &str) -> bool {
    if crate::english::unread(text) {
        return !nyx_english::public(text);
    }
    // Not `touchy`: "dolar kaç lira" is the cloud's to answer. What the cloud's own rule knows as a
    // secret is left to it, which says why it is not sent.
    if nyx_talk::secret_word(text) && !cloud::secret(text) {
        return true;
    }
    if self::ordered(text) {
        return nyx_talk::secret(text);
    }
    if private(text) {
        return true;
    }
    let ordered = || {
        let words = nyx_intent::normalize(text);
        words
            .split_whitespace()
            .any(|word| crate::voice::ORDERS.contains(&word))
    };
    !(cloud::asks(text) || nyx_talk::worldly(text) || ordered() || guess::possible(text))
}

/// The part of [`stays`] that is private; the rest only asks for nothing.
pub(crate) fn private(text: &str) -> bool {
    if self::ordered(text) {
        return nyx_talk::secret(text);
    }
    nyx_talk::life(text) || nyx_talk::states(text)
}

/// Whether `text` asks her to tell something ("bir fıkra anlat").
pub(crate) fn tells(text: &str) -> bool {
    clauses(text)
        .last()
        .is_some_and(|words| ends_in(words, TELL))
}

/// Whether an order names nothing but "it" ("onu kapat"), which no talk may guess at.
pub(crate) fn bare(text: &str) -> bool {
    const POINTS: &[&str] = &[
        "onu",
        "bunu",
        "şunu",
        "onları",
        "bunları",
        "şunları",
        "hepsini",
        "hadi",
        "lütfen",
        "nyx",
        "şimdi",
        "tekrar",
        "yine",
        "de",
        "da",
        "bi",
        "bir",
    ];
    let clauses = clauses(text);
    !clauses.is_empty()
        && clauses.iter().all(|words| {
            let named = words
                .iter()
                .filter(|word| !POINTS.contains(&word.as_str()))
                .count();
            let polite = words.last().is_some_and(|last| last.starts_with('m'));
            named == 0 || (does(words) && named == 1 + usize::from(polite))
        })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::VecDeque;

    use super::*;

    type Fake = Box<dyn FnMut(&str, &mut dyn FnMut(&str) -> bool) -> Result<End, VoiceError>>;

    thread_local! {
        static FAKE: RefCell<Option<Fake>> = const { RefCell::new(None) };
        /// What waits for the fake model; `None` without one.
        static JOBS: RefCell<Option<VecDeque<Job>>> = const { RefCell::new(None) };
        static TALK: RefCell<Option<Talk>> = const { RefCell::new(None) };
    }

    /// Puts `model` in the real one's place on this thread, with a new conversation. It gets the
    /// request and hands out its reply once [`run_jobs`] lets it work.
    pub(crate) fn fake(
        model: impl FnMut(&str, &mut dyn FnMut(&str) -> bool) -> Result<End, VoiceError> + 'static,
    ) {
        CANCEL.set(None);
        JOBS.set(Some(VecDeque::new()));
        TALK.set(Some(Talk::new(Config::default())));
        FAKE.set(Some(Box::new(model)));
    }

    pub(super) fn faked() -> bool {
        JOBS.with_borrow(Option::is_some)
    }

    /// Keeps `job` for [`run_jobs`] while there is a fake model, else gives it back.
    pub(super) fn keep(job: Job) -> Option<Job> {
        JOBS.with_borrow_mut(|jobs| match jobs {
            Some(jobs) => {
                jobs.push_back(job);
                None
            }
            None => Some(job),
        })
    }

    /// Runs what waits for the thread, here; how many sentences were among it.
    pub(crate) fn run_jobs() -> usize {
        let mut turns = 0;
        while let Some(job) = JOBS.with_borrow_mut(|jobs| jobs.as_mut()?.pop_front()) {
            turns += usize::from(matches!(
                job,
                Job::Turn(_)
                    | Job::Translate(..)
                    | Job::Read(..)
                    | Job::Selected(..)
                    | Job::Extract(_)
            ));
            let mut talk = TALK.take().expect("a fake model");
            let mut model = FAKE.take().expect("a fake model");
            run(&mut talk, job, &mut |_, body, on_text| model(body, on_text));
            TALK.set(Some(talk));
            FAKE.set(Some(model));
        }
        turns
    }

    #[test]
    fn a_full_queue_still_takes_what_must_not_be_lost() {
        let (jobs, inbox) = mpsc::channel();
        let waiting = AtomicUsize::new(MAX_WAITING);
        assert!(!hand_in(&jobs, &waiting, Job::Warm));
        for job in [Job::Forget, Job::Rest, Job::Stay] {
            assert!(hand_in(&jobs, &waiting, job));
        }
        assert_eq!(inbox.try_iter().count(), 3);
    }

    #[test]
    fn a_password_stays_and_a_price_does_not() {
        assert!(stays("kart no neydi?"));
        assert!(stays("IBAN nasıl okunur?"));
        assert!(!stays("Güçlü bir şifre nasıl oluşturulur?"));
        assert!(!stays("Dolar kaç lira?"));
    }

    #[test]
    fn an_order_is_told_from_talk() {
        for text in [
            "Skapova'yı kapat.",
            "Işığı aç ve müziği değiştir.",
            "Şunu açar mısın?",
            "Lambayı söndürsene",
            "Şu siteye gider misin?",
            "Perdeyi kapatır mısın lütfen, gözüm ağrıdı",
        ] {
            assert!(order(text), "{text}");
        }
        for text in [
            "",
            "Bugün çok yoruldum.",
            "Bana bir fıkra anlat.",
            "Annemi ara.",
            "Kapı açıldı.",
            "Ne yapıyorsun?",
            "Akşam film izle dediler.",
        ] {
            assert!(!order(text), "{text}");
        }
        assert!(tells("Bir fıkra anlat.") && tells("Bir hikaye anlatır mısın?"));
        assert!(!tells("Bana anlattı.") && !tells("Işığı aç."));
    }

    #[test]
    fn an_order_that_names_nothing_is_bare() {
        for text in ["Onu kapat.", "Hadi bunu aç", "Kapat.", "Onu açar mısın?"] {
            assert!(bare(text), "{text}");
        }
        for text in [
            "",
            "Işığı kapat.",
            "Onu merak ediyorum.",
            "Bunu kapat, ışığı aç.",
        ] {
            assert!(!bare(text), "{text}");
        }
    }
}
