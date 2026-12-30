//! The written chat of the command bar: several turns with a model the user picks, on this computer,
//! through the two signed-in CLIs, or at a service that speaks OpenAI's chat completions. It runs no
//! command and knows nothing of the computer. The conversation is only in memory.
//!
//! What leaves the computer passes [`Gate`]: a text, an earlier turn or an answer that looks like a
//! secret stays here, also when only two messages together make one. The keys of the services are in
//! `chat.bin`, sealed for this Windows user as Spotify's tokens are, each under the address it was
//! given for; `chat.json` holds what was picked and no secret. No error of a service is shown in its
//! own words, as those may repeat the key, and nothing here is logged.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    fmt, fs, io,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nyx_chat::{
    Address, End, Source, Turn,
    history::{self, question},
    local as server,
    markdown::{self, Kind},
    source,
    sse::{Events, MAX_STREAM},
};
use nyx_light::ui::{BarWindow, ChatLine, ChatPart};
use serde::{Deserialize, Serialize};
use slint::{Model, ModelRc, SharedString, StyledText, VecModel};

use crate::{bar, cloud, island, talk, voice};

/// The longest message, in characters; `bar.slint` cuts there too.
pub const MAX_TEXT: usize = 4_000;
/// How many turns are kept, and how many of the models that fit the search are listed.
const MAX_TURNS: usize = 60;
const MAX_LISTED: usize = 100;
/// The longest key taken, in bytes.
const MAX_KEY: usize = 4_096;
/// The largest list of models read, in bytes.
const MAX_LIST: usize = 8 << 20;
/// How much of the conversation goes along, in characters: the context of Nyx's own model is small,
/// and a server of this computer cuts silently what is over its own.
const ROOM_LOCAL: usize = 7_500;
const ROOM_HERE: usize = 12_000;
const ROOM_AWAY: usize = 48_000;
/// An answer is drawn anew this often while it grows.
const FRAME: Duration = Duration::from_millis(80);
/// A model that loads first is silent for long.
const SILENCE: Duration = Duration::from_secs(120);
const TOTAL: Duration = Duration::from_secs(10 * 60);
const LIST_TIME: Duration = Duration::from_secs(15);

const BUSY: &str = "Yanıt sürüyor; bitince ya da durdurunca yaz.";
const SECRET: &str =
    "Bu, şifreye ya da anahtara benziyor; buluta göndermedim. Yerel bir model seçebilirsin.";
const NO_MODEL: &str = "Önce bir model seç.";
const NO_KEY: &str = "Bu servis için önce API anahtarını kaydet.";
const NO_ADDRESS: &str = "Önce sunucunun adresini yaz.";
const NO_LOCAL: &str =
    "Yerel sohbet modeli kurulu değil; Asistan sayfasından indir ya da başka birini seç.";
const NO_ACCOUNT: &str = "Bu hesaba giriş yapılmamış; Asistan sayfasından giriş yap.";
const CHECKING: &str = "Hesaba bakıyorum; birazdan yeniden dene.";
const PRIVATE: &str = "Bu özel görünüyor ve yerel sohbet modeli kurulu değil; buluta göndermedim. \
Göndermek istersen sohbette o hesabı kendin seç.";
/// Said while Nyx's own model answers though the cloud was to be asked first.
const HOME: &str = "Bu özel görünüyor; buluta göndermedim, yerel model yanıtlıyor.";
const NO_REPLY: &str = "Yanıt gelmedi.";
const UNREACHED: &str = "Servise ulaşılamadı ya da bağlantı koptu.";
const STOPPED: &str = "Durduruldu.";
const CUT: &str = "Yanıt uzunluk sınırında kesildi.";

/// A key as it is held; it never shows in a message, a log or a panic.
#[derive(Clone, PartialEq, Eq)]
struct Key(String);

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(…)")
    }
}

/// The keys, by [`Address::text`]: another address never gets one that was given for this one.
type Keys = BTreeMap<String, String>;

/// What was picked, in `chat.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    source: Source,
    /// The user picked it; else the cloud that is asked first may stand in for Nyx's own model.
    picked: bool,
    models: BTreeMap<Source, String>,
    /// The address of [`Source::Custom`].
    address: String,
}

/// An answer under way.
struct Running {
    user: String,
    answer: String,
    private: bool,
    /// Nyx's own model gets it if the cloud, which the user did not pick for the chat, fails.
    again: bool,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    file: Option<PathBuf>,
    kept: Kept,
    keys: Option<Keys>,
    turns: Vec<Turn>,
    /// How each of `turns` ended, where that is worth telling.
    ends: Vec<&'static str>,
    /// Which of `turns` stay here: a secret was in one, or its answer was written by a model of this
    /// computer that had read such a turn and may have repeated it.
    private: Vec<bool>,
    running: Option<Running>,
    /// The number of the last request, so a late piece of an older one is left out.
    ticket: u64,
    /// The messages just kept from the cloud, as one: the next one may be its other half.
    held: Option<String>,
    /// Every word of the secret messages that may be the secret itself.
    values: Vec<String>,
    note: Option<String>,
    /// Nyx's own model loads for the answer under way.
    waking: bool,
    picking: bool,
    models: Vec<String>,
    filter: String,
    /// The number of the last look for models, and whether it is under way.
    look: u64,
    looking: bool,
    lines: Rc<VecModel<ChatLine>>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

/// Uses the `chat.json` beside `prefs`.
pub fn start(prefs: &Path) {
    let file = prefs.with_file_name("chat.json");
    let kept = fs::read(&file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    with(|s| {
        s.kept = kept;
        s.file = Some(file);
    });
}

fn save() {
    let (file, kept) = with(|s| (s.file.clone(), s.kept.clone()));
    let Some(file) = file else { return };
    let saved = serde_json::to_vec_pretty(&kept)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            lantern_core::store::write_atomic(&file, &bytes).map_err(|e| e.to_string())
        });
    if let Err(why) = saved {
        tell(&format!("Seçimin kaydedilemedi: {why}"));
    }
}

// --- Keys -----------------------------------------------------------------------------------

fn keys_file() -> Option<PathBuf> {
    // A test never meets the user's own.
    if cfg!(test) {
        return None;
    }
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join(r"GearTech\Nyx\chat.bin"))
}

/// Only a file that is not there holds no keys; one that cannot be read may still hold them.
fn unseal(file: &Path) -> Result<Keys, String> {
    let sealed = match fs::read(file) {
        Ok(sealed) => sealed,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Keys::new()),
        Err(e) => return Err(e.to_string()),
    };
    let plain = nyx_spotify::win::unprotect(&sealed)?;
    // The parser's own words may quote a key.
    serde_json::from_slice(&plain).map_err(|_| "içeriği bozuk".to_owned())
}

/// The keys, read once. An unreadable `file` is an error, so nothing is written over it, and it
/// is tried again the next time.
fn keys(file: Option<&Path>) -> Result<Keys, String> {
    if let Some(keys) = with(|s| s.keys.clone()) {
        return Ok(keys);
    }
    let keys = match file {
        Some(file) => unseal(file).map_err(|why| {
            let file = file.display();
            format!("Kayıtlı anahtarlar okunamadı, üzerine yazmadım ({file}): {why}")
        })?,
        None => Keys::new(),
    };
    with(|s| s.keys = Some(keys.clone()));
    Ok(keys)
}

fn seal(file: &Path, keys: &Keys) -> Result<(), String> {
    let plain = serde_json::to_vec(keys).map_err(|e| e.to_string())?;
    lantern_core::store::write_atomic(file, &nyx_spotify::win::protect(&plain)?)
        .map_err(|e| e.to_string())
}

fn key(address: &Address) -> Option<Key> {
    let keys = keys(keys_file().as_deref()).ok()?;
    keys.get(&address.text()).cloned().map(Key)
}

/// Keeps `typed` for the source that is picked, or forgets its key when it is empty.
fn set_key(typed: &str) -> Result<(), String> {
    let source = with(|s| s.kept.source);
    let address = address(source).ok_or(NO_ADDRESS)?;
    let typed = typed.trim();
    if typed.len() > MAX_KEY || !typed.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Anahtar geçersiz; boşluk ya da Türkçe harf içermez.".into());
    }
    // Read first, so the keys of the others are kept.
    let mut keys = keys(keys_file().as_deref())?;
    if typed.is_empty() {
        keys.remove(&address.text());
    } else {
        keys.insert(address.text(), typed.to_owned());
    }
    if let Some(file) = keys_file() {
        seal(&file, &keys).map_err(|e| format!("Anahtar saklanamadı: {e}"))?;
    } else if !cfg!(test) {
        return Err("Anahtar saklanamadı: LOCALAPPDATA yok".into());
    }
    with(|s| s.keys = Some(keys));
    Ok(())
}

// --- What may leave -------------------------------------------------------------------------

/// Decides what a cloud may see. Each test is one of the assistant's own for cloud help.
struct Gate;

impl Gate {
    /// Whether `text` stays here, seen with what stood right before it.
    fn holds(text: &str, before: Option<&Turn>) -> bool {
        if cloud::held_back(text) {
            return true;
        }
        let Some(before) = before else { return false };
        // "Şifren ne?", and then only the password.
        let asked = question(&before.answer);
        if !asked.is_empty() && !cloud::asks(text) && cloud::secret(&format!("{asked} {text}")) {
            return true;
        }
        Self::completes(&before.user, text)
    }

    /// Whether `text` is the rest of a secret that `first` began.
    fn completes(first: &str, text: &str) -> bool {
        if cloud::held_back(first) {
            // Anything after one would do; what looks like a value by itself is taken for one.
            return text.split_whitespace().count() <= 2
                && text.contains(|c: char| c.is_ascii_digit());
        }
        let both = format!("{first} {text}");
        // Two English questions about the world are none together; each was judged by itself.
        if crate::english::on() {
            return cloud::secret(&both);
        }
        cloud::held_back(&both)
    }

    /// The words of `text` that look like a value: a name or a wish has no digit in it.
    fn values(text: &str) -> impl Iterator<Item = &str> {
        text.split_whitespace()
            .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()))
            .filter(|word| word.len() >= 4 && word.contains(|c: char| c.is_ascii_digit()))
    }

    /// Whether `text` says one of `values` again.
    fn repeats(text: &str, values: &[String]) -> bool {
        values.iter().any(|value| text.contains(value.as_str()))
    }

    /// The turns that may go along, without those known to be `private`.
    fn open(turns: &[Turn], private: &[bool], values: &[String]) -> Vec<Turn> {
        turns
            .iter()
            .enumerate()
            .filter(|(at, turn)| {
                let before = at.checked_sub(1).and_then(|at| turns.get(at));
                !private.get(*at).copied().unwrap_or_default()
                    && !Self::holds(&turn.user, before)
                    && !cloud::secret(&turn.answer)
                    && !Self::repeats(&turn.user, values)
                    && !Self::repeats(&turn.answer, values)
            })
            .map(|(_, turn)| turn.clone())
            .collect()
    }
}

// --- Sending --------------------------------------------------------------------------------

/// Why a message did not go out, and whether it must leave the field too.
#[derive(Debug, PartialEq, Eq)]
pub struct Refused {
    pub wipe: bool,
}

/// Everything a request needs, for a thread of its own.
struct Job {
    source: Source,
    model: String,
    address: Option<Address>,
    key: Option<Key>,
    turns: Vec<Turn>,
    text: String,
    gpu: bool,
    ticket: u64,
    stop: Arc<AtomicBool>,
}

/// Sends what the user wrote. What is wrong with it stands in the note, and it stays in the field
/// unless it may be a key or Kübra's code.
pub fn send(typed: &str) -> Result<(), Refused> {
    let text: String = typed
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_TEXT)
        .collect();
    let text = text.trim();
    let refuse = |why: &str, wipe| {
        tell(why);
        Err(Refused { wipe })
    };
    // While Kübra waits for her code nothing is typed, and a key is for no model at all.
    if let Err(why) = voice::typable("") {
        return refuse(why, true);
    }
    if nyx_clip::holds_key(text) {
        return refuse(voice::TYPED_KEY, true);
    }
    if !text.chars().any(|c| !c.is_whitespace()) {
        return Err(Refused { wipe: false });
    }
    if with(|s| s.running.is_some()) {
        return refuse(BUSY, false);
    }
    let (mut source, mut model) = picked();
    let stands_in = with(|s| s.kept.source != source);
    // The account that would be asked first is not there now: Nyx's own model answers, and says so.
    let mut told = (voice::cloud_first() && free() && !stands_in)
        .then(voice::no_cloud)
        .flatten()
        .map(|why| format!("{why}; yerel model yanıtlıyor."));
    if let Err(why) = ready(source, &model) {
        with(|s| s.picking = true);
        look();
        return refuse(why, false);
    }
    let (turns, private) = with(|s| (s.turns.clone(), s.private.clone()));
    let values = with(|s| s.values.clone());
    let open = Gate::open(&turns, &private, &values);
    let halves = with(|s| {
        s.held
            .as_ref()
            .is_some_and(|held| Gate::completes(held, text))
    });
    let secret = halves || Gate::holds(text, turns.last()) || Gate::repeats(text, &values);
    // The user picked no cloud for this chat, so what is private goes to Nyx's own model.
    let home = stands_in && (secret || talk::private(text) || nyx_talk::secret(text));
    if home && ready(Source::Local, "").is_ok() {
        (source, model) = (Source::Local, String::new());
        told = Some(HOME.to_owned());
    }
    let leaves = source.leaves(&model);
    // Remembered whoever takes it: a cloud picked later must not get it either.
    if secret {
        with(|s| s.values.extend(Gate::values(text).map(str::to_owned)));
    }
    if leaves && secret {
        with(|s| {
            s.held = Some(match s.held.take() {
                Some(held) => format!("{held} {text}"),
                None => text.to_owned(),
            });
        });
        return refuse(SECRET, false);
    }
    if leaves && home {
        return refuse(PRIVATE, false);
    }
    let private = secret || home || !leaves && open.len() < turns.len();
    let turns = if leaves { open } else { turns };
    let again = leaves && stands_in;
    ask_source(source, model, text, turns, private, again).map_err(|why| {
        tell(&why);
        Refused { wipe: false }
    })?;
    if told.is_some() {
        with(|s| s.note = told);
        push();
    }
    Ok(())
}

/// Has `source` answer `text` after `turns`; see [`Running`] for the rest.
fn ask_source(
    source: Source,
    model: String,
    text: &str,
    turns: Vec<Turn>,
    private: bool,
    again: bool,
) -> Result<(), String> {
    let leaves = source.leaves(&model);
    let address = address(source);
    let job = Job {
        source,
        model,
        key: address.as_ref().and_then(key),
        address,
        turns,
        text: text.to_owned(),
        gpu: !island::covered_now() && !voice::game_playing(),
        ticket: with(|s| {
            s.ticket += 1;
            s.ticket
        }),
        stop: Arc::new(AtomicBool::new(false)),
    };
    let running = Running {
        user: text.to_owned(),
        answer: String::new(),
        private,
        again,
        stop: job.stop.clone(),
    };
    with(|s| {
        s.held = None;
        s.note = None;
        s.waking = false;
        s.picking = false;
        s.running = Some(running);
    });
    if let Err(why) = begin(job) {
        with(|s| s.running = None);
        return Err(why);
    }
    crate::usage::model(leaves);
    push();
    Ok(())
}

/// The account that is asked first while the user picked nobody for the chat, whether or not it can
/// answer now.
fn first() -> Option<Source> {
    match voice::first_cloud().filter(|_| free())? {
        cloud::Provider::Agy => Some(Source::Agy),
        cloud::Provider::Claude => Some(Source::Claude),
        cloud::Provider::Off => None,
    }
}

/// Whether the user picked nobody for the chat.
fn free() -> bool {
    with(|s| !s.kept.picked && s.kept.source == Source::Local)
}

fn picked() -> (Source, String) {
    let first = first().filter(|_| voice::no_cloud().is_none());
    with(|s| {
        let source = first.unwrap_or(s.kept.source);
        let model = s.kept.models.get(&source).cloned().unwrap_or_default();
        (source, model)
    })
}

/// The name of who would answer, and whether what is written would leave the computer.
pub fn picked_now() -> (&'static str, bool) {
    // One that is only not there now gets what is written once it is.
    if let Some(source) = first() {
        return (source.name(), true);
    }
    let (source, model) = picked();
    (source.name(), source.leaves(&model))
}

fn address(from: Source) -> Option<Address> {
    if from == Source::Custom {
        source::address(&with(|s| s.kept.address.clone())).ok()
    } else {
        from.address()
    }
}

/// What still has to be chosen or done before `source` can answer.
fn ready(source: Source, model: &str) -> Result<(), &'static str> {
    match source {
        Source::Local => (cfg!(test) || talk::present())
            .then_some(())
            .ok_or(NO_LOCAL),
        Source::Agy | Source::Claude => {
            let slot = usize::from(source == Source::Claude);
            match cloud::accounts()[slot] {
                cloud::Account::SignedIn => Ok(()),
                cloud::Account::Unknown | cloud::Account::Checking => {
                    cloud::refresh();
                    Err(CHECKING)
                }
                cloud::Account::Missing | cloud::Account::SignedOut => Err(NO_ACCOUNT),
            }
        }
        _ => {
            let address = address(source).ok_or(NO_ADDRESS)?;
            if source.needs_key() && key(&address).is_none() {
                Err(NO_KEY)
            } else if model.is_empty() {
                Err(NO_MODEL)
            } else {
                Ok(())
            }
        }
    }
}

/// Hands the pieces of an answer to the window, not more often than it can draw them.
struct Pieces {
    ticket: u64,
    stop: Arc<AtomicBool>,
    held: String,
    /// When the last ones went, none before the first.
    sent: Option<Instant>,
}

impl Pieces {
    fn new(job: &Job) -> Self {
        Self {
            ticket: job.ticket,
            stop: job.stop.clone(),
            held: String::new(),
            sent: None,
        }
    }

    /// Takes one more piece; `false` once the answer is no longer wanted.
    fn push(&mut self, text: &str) -> bool {
        self.held.push_str(text);
        if self.sent.is_none_or(|at| at.elapsed() >= FRAME) {
            self.flush();
        }
        !self.stop.load(Ordering::Acquire)
    }

    fn flush(&mut self) {
        self.sent = Some(Instant::now());
        let (ticket, text) = (self.ticket, std::mem::take(&mut self.held));
        if !text.is_empty() {
            deliver(move || grown(ticket, &text));
        }
    }

    fn end(&mut self, end: Result<End, String>) {
        self.flush();
        let ticket = self.ticket;
        deliver(move || ended(ticket, end));
    }
}

#[cfg(not(test))]
fn deliver(f: impl FnOnce() + Send + 'static) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(f);
}

/// Has Nyx's own model answer, on its thread.
fn local(job: &Job) -> bool {
    let messages = history::messages(&job.turns, &job.text, ROOM_LOCAL, &|_| false);
    let mut pieces = Pieces::new(job);
    let steps = move |step: talk::Step<'_>| match step {
        talk::Step::Text(text) => pieces.push(text),
        talk::Step::End(end) => {
            pieces.end(end);
            false
        }
    };
    let body = job.source.body("", &messages);
    talk::chat(body, job.gpu, job.stop.clone(), Box::new(steps))
}

#[cfg(not(test))]
fn begin(job: Job) -> Result<(), String> {
    crate::gate::pass("chat")?;
    if job.source == Source::Local {
        return local(&job).then_some(()).ok_or_else(|| talk::CANNOT.into());
    }
    thread::Builder::new()
        .name("nyx-chat".into())
        .spawn(move || {
            let mut pieces = Pieces::new(&job);
            let end = ask(&job, &mut |text| pieces.push(text));
            pieces.end(end);
        })
        .map(drop)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
use tests::{begin, deliver};

/// Asks whoever `job` is for and hands on the answer as it comes; on a thread of its own.
fn ask(job: &Job, on_text: &mut dyn FnMut(&str) -> bool) -> Result<End, String> {
    let stop = || job.stop.load(Ordering::Acquire);
    let provider = match job.source {
        Source::Agy => Some(cloud::Provider::Agy),
        Source::Claude => Some(cloud::Provider::Claude),
        _ => None,
    };
    if let Some(provider) = provider {
        let prompt = history::prompt(&job.turns, &job.text, ROOM_AWAY, &|_| false);
        return cloud::chat(provider, &prompt, &stop, on_text);
    }
    let address = job.address.as_ref().ok_or(NO_ADDRESS)?;
    let room = match address {
        Address::Here { .. } => ROOM_HERE,
        Address::Away { .. } => ROOM_AWAY,
    };
    let messages = history::messages(&job.turns, &job.text, room, &|_| false);
    let body = job.source.body(&job.model, &messages);
    let mut events = Events::default();
    let mut end = None;
    let mut read = |data: &[u8]| {
        end = events.push(data, on_text).transpose();
        end.is_none() && !stop()
    };
    let status = post(address, job.key.as_ref(), &body, &stop, &mut read)?;
    if stop() {
        return Ok(End::Stopped);
    }
    if status != 200 {
        return Err(source::refusal(status));
    }
    end.unwrap_or_else(|| events.closed(on_text))
}

/// Posts `body` for a streamed answer. Only what comes with a 200 goes to `read`; the status is told.
fn post(
    address: &Address,
    key: Option<&Key>,
    body: &str,
    stop: &dyn Fn() -> bool,
    read: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<u16, String> {
    let key = key.map(|key| key.0.as_str());
    match address {
        Address::Here { port, path } => {
            let limits = server::Limits {
                silence: SILENCE,
                total: TOTAL,
                body: MAX_STREAM,
            };
            let path = format!("{path}/chat/completions");
            let read = &mut |status, data: &[u8]| status == 200 && read(data);
            server::request(
                "POST",
                *port,
                &path,
                key,
                body.as_bytes(),
                limits,
                stop,
                read,
            )
        }
        Address::Away { host, path } => {
            let limits = nyx_http::Limits {
                silence: SILENCE,
                total: TOTAL,
                body: MAX_STREAM as u64,
            };
            let path = format!("{path}/chat/completions");
            let head = nyx_http::stream(
                "POST",
                host,
                &path,
                &headers(key),
                body.as_bytes(),
                limits,
                &mut |head| head.status == 200 && !stop(),
                read,
            );
            head.map(|head| head.status).map_err(|_| UNREACHED.into())
        }
    }
}

fn headers(key: Option<&str>) -> String {
    let key = key.map_or(String::new(), |key| {
        format!("Authorization: Bearer {key}\r\n")
    });
    format!("{key}Content-Type: application/json\r\n")
}

// --- What comes back ------------------------------------------------------------------------

/// One more piece of answer `ticket`.
fn grown(ticket: u64, text: &str) {
    let ours = with(|s| match &mut s.running {
        Some(running) if s.ticket == ticket => {
            running.answer.push_str(text);
            Some(std::mem::take(&mut s.waking))
        }
        _ => None,
    });
    match ours {
        Some(true) => push(),
        Some(false) => push_lines(false),
        None => {}
    }
}

/// Nyx's own model has to load before it answers.
pub(crate) fn waking() {
    if with(|s| std::mem::replace(&mut s.waking, s.running.is_some()) != s.waking) {
        push();
    }
}

/// Has Nyx's own model answer what the cloud, which the user did not pick, gave no word to.
fn answer_here(running: &Running) -> bool {
    if ready(Source::Local, "").is_err() {
        return false;
    }
    let (turns, private) = with(|s| (s.turns.clone(), s.private.clone()));
    let values = with(|s| s.values.clone());
    let open = Gate::open(&turns, &private, &values).len();
    let private = running.private || open < turns.len();
    let model = String::new();
    let asked = ask_source(Source::Local, model, &running.user, turns, private, false);
    if asked.is_ok() {
        tell("Buluttan yanıt alamadım; yerel model yanıtlıyor.");
    }
    asked.is_ok()
}

/// Answer `ticket` is over.
fn ended(ticket: u64, end: Result<End, String>) {
    let Some(running) = with(|s| s.running.take_if(|_| s.ticket == ticket)) else {
        return;
    };
    let answer = nyx_chat::shown(&running.answer).trim().to_owned();
    let failed = matches!(end, Ok(End::Done) | Err(_)) && answer.is_empty();
    if failed && running.again && answer_here(&running) {
        return;
    }
    let (told, note) = match end {
        Ok(End::Done) if answer.is_empty() => ("", Some(NO_REPLY.to_owned())),
        Ok(End::Done) => ("", None),
        Ok(End::Cut) => (CUT, answer.is_empty().then(|| CUT.to_owned())),
        Ok(End::Stopped) => (STOPPED, None),
        Err(why) => ("Yarıda kaldı.", Some(why)),
    };
    with(|s| {
        s.note = note;
        s.waking = false;
    });
    if answer.is_empty() {
        // Nothing came of it, so it can be sent again.
        bar::chat_back(&running.user);
    } else {
        with(|s| {
            s.turns.push(Turn {
                user: running.user,
                answer,
            });
            s.ends.push(told);
            s.private.push(running.private);
            if s.turns.len() > MAX_TURNS {
                s.turns.remove(0);
                s.ends.remove(0);
                s.private.remove(0);
            }
        });
    }
    push();
}

/// Ends the answer under way; what came of it stays.
pub fn stop() {
    let ticket = with(|s| {
        s.running.as_ref().map(|running| {
            running.stop.store(true, Ordering::Release);
            s.ticket
        })
    });
    if let Some(ticket) = ticket {
        // Its thread may still wait for the service; what it says then is left out.
        ended(ticket, Ok(End::Stopped));
    }
}

/// Whether an answer is under way.
pub fn busy() -> bool {
    with(|s| s.running.is_some())
}

/// Forgets the conversation.
fn fresh() {
    stop();
    with(|s| {
        s.turns.clear();
        s.ends.clear();
        s.private.clear();
        s.held = None;
        s.values.clear();
        s.note = None;
    });
    push();
}

/// Closes what is being picked; `false` when nothing was.
pub fn picked_enough() -> bool {
    let picking = with(|s| std::mem::take(&mut s.picking));
    if picking {
        push();
    }
    picking
}

/// The bar shows something else or goes; the conversation stays for the next time.
pub fn leave() {
    stop();
    with(|s| {
        s.picking = false;
        s.note = None;
    });
}

// --- Who answers ----------------------------------------------------------------------------

/// Looks for the models of the source that is picked, if it has a list.
fn look() {
    let (source, _) = picked();
    let ticket = with(|s| {
        s.look += 1;
        s.looking = false;
        s.models.clear();
        s.filter.clear();
        s.look
    });
    let Some(address) = address(source) else {
        return;
    };
    let key = key(&address);
    if source.needs_key() && key.is_none() || crate::gate::pass("chat models").is_err() {
        return;
    }
    let spawned = thread::Builder::new()
        .name("nyx-chat-models".into())
        .spawn(move || {
            let found = list(&address, key.as_ref()).and_then(|answer| {
                source
                    .models(&answer)
                    .ok_or_else(|| "Model listesi okunamadı.".to_owned())
            });
            deliver(move || found_models(ticket, found));
        });
    with(|s| s.looking = spawned.is_ok());
}

/// The answer of a service to the question for its models.
fn list(address: &Address, key: Option<&Key>) -> Result<Vec<u8>, String> {
    let mut answer = Vec::new();
    let key = key.map(|key| key.0.as_str());
    let status = match address {
        Address::Here { port, path } => {
            let limits = server::Limits {
                silence: LIST_TIME,
                total: LIST_TIME,
                body: MAX_LIST,
            };
            let path = format!("{path}/models");
            server::request(
                "GET",
                *port,
                &path,
                key,
                &[],
                limits,
                &|| false,
                &mut |_, data| {
                    answer.extend_from_slice(data);
                    true
                },
            )?
        }
        Address::Away { host, path } => {
            let path = format!("{path}/models");
            let got = nyx_http::https("GET", host, &path, &headers(key), &[], MAX_LIST)
                .map_err(|_| UNREACHED)?;
            answer = got.body;
            got.status
        }
    };
    if status == 200 {
        Ok(answer)
    } else {
        Err(source::refusal(status))
    }
}

fn found_models(ticket: u64, found: Result<Vec<String>, String>) {
    if with(|s| s.look != ticket) {
        return;
    }
    let only = with(|s| {
        s.looking = false;
        match found {
            Ok(models) if models.is_empty() => {
                s.note = Some("Bu serviste sohbet modeli bulunamadı.".into());
                None
            }
            Ok(models) => {
                s.models = models;
                let model = s.kept.models.get(&s.kept.source);
                // With a single one there is nothing to pick.
                (s.models.len() == 1 && model.is_none_or(String::is_empty))
                    .then(|| s.models[0].clone())
            }
            Err(why) => {
                s.note = Some(why);
                None
            }
        }
    });
    match only {
        Some(model) => set_model(&model),
        None => push(),
    }
}

fn set_source(index: i32) {
    let Some(source) = usize::try_from(index)
        .ok()
        .and_then(|at| Source::ALL.get(at))
    else {
        return;
    };
    // An answer goes on being that of the one that was asked.
    stop();
    with(|s| {
        s.kept.source = *source;
        s.kept.picked = true;
        s.note = None;
    });
    save();
    let model = picked().1;
    if let Err(why) = ready(*source, &model)
        && ![NO_MODEL, NO_KEY, NO_ADDRESS].contains(&why)
    {
        tell(why);
    }
    look();
    push();
}

fn set_model(name: &str) {
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    if name.is_empty() || nyx_clip::holds_key(&name) {
        return;
    }
    stop();
    with(|s| {
        s.kept.models.insert(s.kept.source, name);
        s.note = None;
    });
    save();
    push();
}

fn set_address(typed: &str) {
    match source::address(typed) {
        Ok(address) => {
            stop();
            with(|s| {
                if s.kept.address != address.text() {
                    s.kept.models.remove(&Source::Custom);
                }
                s.kept.address = address.text();
                s.note = None;
            });
            save();
            look();
        }
        Err(why) => with(|s| s.note = Some(why.to_owned())),
    }
    push();
}

fn pick(open: bool) {
    with(|s| {
        s.picking = open;
        s.note = None;
    });
    if open {
        look();
    }
    push();
}

// --- The window -----------------------------------------------------------------------------

/// Puts `why` below the conversation until something else happens.
fn tell(why: &str) {
    with(|s| s.note = Some(why.to_owned()));
    push();
}

pub fn bind(window: &BarWindow) {
    let names = Source::ALL.map(|source| SharedString::from(source.name()));
    window.set_chat_sources(ModelRc::new(VecModel::from(names.to_vec())));
    window.set_chat_lines(ModelRc::from(with(|s| s.lines.clone())));
    window.on_chat_copy(copy);
    window.on_chat_fresh(fresh);
    window.on_chat_pick(pick);
    window.on_chat_set_source(set_source);
    window.on_chat_set_model(|name| set_model(&name));
    window.on_chat_filter(|text| {
        with(|s| s.filter = text.to_lowercase());
        push();
    });
    window.on_chat_set_key(|typed| {
        match set_key(&typed) {
            Ok(()) => {
                let forgot = typed.trim().is_empty();
                with(|s| s.note = forgot.then(|| "Anahtar silindi.".to_owned()));
                look();
            }
            Err(why) => with(|s| s.note = Some(why)),
        }
        push();
    });
    window.on_chat_set_address(|typed| set_address(&typed));
}

fn copy(row: i32) {
    let line = usize::try_from(row)
        .ok()
        .and_then(|row| with(|s| s.lines.row_data(row)));
    let Some(line) = line else { return };
    let text = if line.part == ChatPart::Code {
        line.text.to_string()
    } else {
        let turn = usize::try_from(line.turn).unwrap_or(usize::MAX);
        with(|s| s.turns.get(turn).map(|turn| turn.answer.clone())).unwrap_or_default()
    };
    let copied = crate::gate::pass("clipboard").and_then(|()| nyx_clip::copy(&text));
    match copied {
        Ok(()) => tell("Kopyalandı."),
        Err(why) => tell(&format!("Kopyalanamadı: {why}")),
    }
}

/// Shows all of it, if the bar has the chat open.
pub fn push() {
    push_lines(true);
    let Some(window) = bar::chat_window() else {
        return;
    };
    let (source, model) = picked();
    let has_key = source.takes_key() && address(source).is_some_and(|a| key(&a).is_some());
    let title = if source.serves() && !model.is_empty() {
        let short: String = model.chars().take(40).collect();
        format!("{} · {short}", source.name())
    } else {
        source.name().to_owned()
    };
    let (note, waking, models, typed, picking, looking) = with(|s| {
        let fits = |name: &&String| name.to_lowercase().contains(&s.filter);
        let models: Vec<SharedString> = s
            .models
            .iter()
            .filter(fits)
            .take(MAX_LISTED)
            .map(SharedString::from)
            .collect();
        (
            s.note.clone(),
            s.waking,
            models,
            s.kept.address.clone(),
            s.picking,
            s.looking,
        )
    });
    window.set_chat_alert(note.is_some());
    let note = note.map(|note| match waking {
        true => format!("{note} {}", voice::WAKING),
        false => note,
    });
    let note = note.unwrap_or_else(|| {
        if waking {
            voice::WAKING.into()
        } else if looking && picking {
            "Modellere bakıyorum…".into()
        } else {
            goes(source, &model)
        }
    });
    window.set_chat_note(note.into());
    window.set_chat_title(title.into());
    window.set_chat_source(source as i32);
    window.set_chat_model(model.into());
    // A new list would lose where it was scrolled to.
    if !window.get_chat_models().iter().eq(models.iter().cloned()) {
        window.set_chat_models(ModelRc::new(VecModel::from(models)));
    }
    window.set_chat_many(source.serves());
    window.set_chat_takes_key(source.takes_key());
    window.set_chat_has_key(has_key);
    window.set_chat_own_address(source == Source::Custom);
    window.set_chat_address(typed.into());
    window.set_chat_picking(picking);
    window.set_chat_busy(busy());
}

/// Where what is written goes.
fn goes(source: Source, model: &str) -> String {
    match source {
        Source::Local | Source::LmStudio => "Yazdıkların bu bilgisayarda kalır.".into(),
        Source::Ollama if !source.leaves(model) => "Yazdıkların bu bilgisayarda kalır.".into(),
        Source::Ollama => "Bu model bulutta çalışır; yazdıkların Ollama'ya gider.".into(),
        Source::Agy => "Yazdıkların Google'a gider.".into(),
        Source::Claude => "Yazdıkların Anthropic'e gider.".into(),
        Source::Google => "Yazdıkların Google'a gider.".into(),
        Source::OpenAi => "Yazdıkların OpenAI'a gider.".into(),
        Source::OpenRouter => "Yazdıkların OpenRouter'a ve seçtiğin modelin sahibine gider.".into(),
        Source::Custom => match address(source) {
            Some(Address::Away { host, .. }) => format!("Yazdıkların {host} adresine gider."),
            Some(Address::Here { .. }) => {
                "Yazdıkların kendi sunucuna gider; oradan nereye gittiğini bilemem.".into()
            }
            None => NO_ADDRESS.into(),
        },
    }
}

/// Brings the rows in line with the conversation, touching only those that changed; only those of the
/// answer under way unless it is `all`.
fn push_lines(all: bool) {
    let (from, rows, lines) = with(|s| {
        let last = s.turns.len();
        let mut rows = Vec::new();
        let mut from = 0;
        if all {
            for (at, turn) in s.turns.iter().enumerate() {
                show(&mut rows, at, &turn.user, &turn.answer);
                rows.push(row(ChatPart::Tail, s.ends[at], at));
            }
        } else {
            let before = |line: &ChatLine| usize::try_from(line.turn).is_ok_and(|at| at < last);
            from = s.lines.iter().take_while(before).count();
        }
        if let Some(running) = &s.running {
            show(
                &mut rows,
                last,
                &running.user,
                nyx_chat::shown(&running.answer),
            );
        }
        (from, rows, s.lines.clone())
    });
    while lines.row_count() > from + rows.len() {
        lines.remove(lines.row_count() - 1);
    }
    for (at, row) in rows
        .into_iter()
        .enumerate()
        .map(|(at, row)| (from + at, row))
    {
        if at == lines.row_count() {
            lines.push(row);
        } else if lines.row_data(at).as_ref() != Some(&row) {
            lines.set_row_data(at, row);
        }
    }
}

fn show(rows: &mut Vec<ChatLine>, turn: usize, user: &str, answer: &str) {
    rows.push(row(ChatPart::User, user, turn));
    for block in markdown::blocks(answer) {
        let part = match block.kind {
            Kind::Text => ChatPart::Text,
            Kind::Heading => ChatPart::Heading,
            Kind::Code => ChatPart::Code,
            Kind::Quote => ChatPart::Quote,
            Kind::Rule => ChatPart::Rule,
        };
        let mut line = row(part, "", turn);
        if part == ChatPart::Code {
            line.text = block.text.into();
            line.label = block.label.into();
        } else {
            line.styled = styled(&block.text);
        }
        rows.push(line);
    }
}

/// `text` as the window draws it; what it cannot draw is shown as it was written.
fn styled(text: &str) -> StyledText {
    StyledText::from_markdown(text)
        .unwrap_or_else(|_| StyledText::from_plain_text(&text.replace("\\<", "<")))
}

fn row(part: ChatPart, text: &str, turn: usize) -> ChatLine {
    ChatLine {
        part,
        text: text.into(),
        styled: StyledText::default(),
        label: SharedString::default(),
        turn: i32::try_from(turn).unwrap_or(-1),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        cell::RefCell,
        io::{Read, Write},
        net::TcpListener,
    };

    use super::*;

    thread_local! {
        /// What would have gone out.
        static JOBS: RefCell<Vec<Job>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn begin(job: Job) -> Result<(), String> {
        if job.source == Source::Local {
            return local(&job).then_some(()).ok_or_else(String::new);
        }
        JOBS.with_borrow_mut(|jobs| jobs.push(job));
        Ok(())
    }

    pub(super) fn deliver(f: impl FnOnce()) {
        f();
    }

    /// Picks `source` as the user would, with a key if it needs one.
    pub(crate) fn choose(source: Source, model: &str) {
        with(|s| {
            s.kept.source = source;
            s.kept.models.insert(source, model.to_owned());
        });
        if source.needs_key() {
            set_key("anahtar-1").unwrap();
        }
    }

    /// Has what was sent last answered with `text`; what was asked, and what went along.
    pub(crate) fn answered(text: &str) -> (String, Vec<Turn>) {
        let job = JOBS.with_borrow_mut(Vec::pop).expect("a message was sent");
        let mut pieces = Pieces::new(&job);
        for piece in text.split_inclusive(' ') {
            pieces.push(piece);
        }
        pieces.end(Ok(End::Done));
        (job.text, job.turns)
    }

    pub(crate) fn sent() -> usize {
        JOBS.with_borrow(Vec::len)
    }

    pub(crate) fn note() -> String {
        with(|s| s.note.clone()).unwrap_or_default()
    }

    fn keys_of(file: &Path) -> Result<Keys, String> {
        super::keys(Some(file))
    }

    fn turn(user: &str, answer: &str) -> Turn {
        Turn {
            user: user.into(),
            answer: answer.into(),
        }
    }

    /// A chat for which the user picked nobody, with the cloud asked first and Nyx's own model faked.
    fn first_the_cloud() {
        voice::tests::reset();
        voice::tests::first_the_cloud();
        with(|s| *s = State::default());
        talk::tests::fake(|_, on_text| {
            on_text("Buradan.");
            Ok(nyx_voice::llm::End::Done)
        });
    }

    fn last_turn() -> (String, bool) {
        with(|s| {
            (
                s.turns.last().unwrap().answer.clone(),
                s.private[s.turns.len() - 1],
            )
        })
    }

    #[test]
    fn asked_first_the_cloud_answers_the_chat_until_somebody_is_picked() {
        first_the_cloud();
        assert_eq!(picked_now(), ("Claude", true));
        assert!(send("Kara delik nedir?").is_ok());
        assert_eq!(sent(), 1);
        answered("Bir yıldız kalıntısı.");
        assert_eq!(last_turn(), ("Bir yıldız kalıntısı.".to_owned(), false));
        // The user's own choice stands, also when it is Nyx's own model.
        set_source(0);
        assert_eq!(picked().0, Source::Local);
        assert!(!picked_now().1);
        assert!(send("Kara delik nedir?").is_ok());
        talk::tests::run_jobs();
        assert_eq!((sent(), last_turn().0.as_str()), (0, "Buradan."));
        // A file from before the setting still loads.
        let old: Kept = serde_json::from_str(r#"{"source":"claude"}"#).unwrap();
        assert!(old.source == Source::Claude && !old.picked);
        voice::tests::reset();
    }

    #[test]
    fn what_is_private_in_the_chat_stays_unless_a_cloud_was_picked_for_it() {
        for text in [
            "Annem hasta, ne yapmalıyım?",
            "Bugün çok yoruldum.",
            "Şifrem kedi1234, sence güçlü mü?",
        ] {
            first_the_cloud();
            assert!(send(text).is_ok(), "{text}");
            assert_eq!((sent(), note().as_str()), (0, HOME), "{text}");
            talk::tests::run_jobs();
            assert_eq!(last_turn(), ("Buradan.".to_owned(), true), "{text}");
            // Nor does it go along later.
            assert!(send("Kara delik nedir?").is_ok());
            assert_eq!(answered("Bir yıldız.").1, [], "{text}");
        }
        voice::tests::reset();
    }

    #[test]
    fn a_cloud_that_gives_the_chat_no_word_is_told_and_the_model_here_answers() {
        for end in [Err("hata".to_owned()), Ok(End::Done)] {
            first_the_cloud();
            assert!(send("Kara delik nedir?").is_ok());
            let job = JOBS.with_borrow_mut(Vec::pop).unwrap();
            Pieces::new(&job).end(end);
            assert!(note().starts_with("Buluttan yanıt alamadım"));
            waking();
            assert!(with(|s| s.waking), "the model opens");
            talk::tests::run_jobs();
            assert_eq!(last_turn(), ("Buradan.".to_owned(), false));
            assert!(sent() == 0 && !busy() && !with(|s| s.waking));
        }
        // What was written of an answer stands, and a stopped one stays stopped.
        first_the_cloud();
        assert!(send("Kara delik nedir?").is_ok());
        stop();
        assert!(!busy());
        JOBS.take();
        first_the_cloud();
        voice::tests::GONE.set(true);
        assert!(send("Kara delik nedir?").is_ok());
        assert!(note().starts_with("İnternet yok"));
        voice::tests::GONE.set(false);
        talk::tests::run_jobs();
        assert_eq!((sent(), last_turn().0.as_str()), (0, "Buradan."));
        voice::tests::reset();
    }

    #[test]
    fn a_secret_stays_here_also_in_halves() {
        assert!(Gate::holds("şifrem hunter2024", None));
        assert!(!Gate::holds("Rust'ta trait nedir?", None));
        let first = turn("wifi şifrem", "Tamam.");
        assert!(Gate::holds("hunter2024", Some(&first)));
        let asked = turn("Bağlanamıyorum", "Bakalım. Şifren ne?");
        assert!(Gate::holds("hunter2024", Some(&asked)));
        assert!(!Gate::holds("Neden soruyorsun?", Some(&asked)));
        let plain = turn("Merhaba", "Merhaba, nasılsın?");
        assert!(!Gate::holds("İyiyim, 3 elma aldım", Some(&plain)));
    }

    #[test]
    fn earlier_turns_with_a_secret_do_not_go_along() {
        let turns = [
            turn("Merhaba", "Merhaba."),
            turn("şifrem hunter2024", "Güçlü değil."),
            turn("Bir tane üret", "Parola: Kx9!vb27Qm"),
            turn("Teşekkürler", "Rica ederim."),
        ];
        let open: Vec<_> = Gate::open(&turns, &[], &[])
            .into_iter()
            .map(|t| t.user)
            .collect();
        assert_eq!(open, ["Merhaba", "Teşekkürler"]);
    }

    #[test]
    fn a_cloud_gets_no_secret_and_a_model_of_this_computer_may() {
        choose(Source::OpenAi, "gpt-x");
        assert_eq!(send("şifrem hunter2024"), Err(Refused { wipe: false }));
        assert_eq!(note(), SECRET);
        // Said again without the word that gave it away.
        assert_eq!(send("hunter2024"), Err(Refused { wipe: false }));
        assert_eq!(send("Şu: (hunter2024)"), Err(Refused { wipe: false }));
        assert_eq!(send("hunter2024"), Err(Refused { wipe: false }), "again");
        assert_eq!(sent(), 0);
        choose(Source::Ollama, "gemma");
        assert_eq!(send("hunter2024"), Ok(()));
        answered("Tamam.");
        assert_eq!(send("Güçlü mü?"), Ok(()));
        assert_eq!(
            answered("hunter2024 zayıf.").1.len(),
            1,
            "it knows all of it"
        );
        // Back in the cloud the turn with it stays out.
        choose(Source::OpenAi, "gpt-x");
        assert_eq!(send("Bir fıkra anlat"), Ok(()));
        let (text, turns) = answered("Temel bir gün…");
        assert_eq!(text, "Bir fıkra anlat");
        assert!(turns.is_empty(), "nor what was told of it: {turns:?}");
        // A model that Ollama only passes on is a cloud too.
        choose(Source::Ollama, "gpt-oss:120b-cloud");
        assert_eq!(send("şifrem hunter2024"), Err(Refused { wipe: false }));
    }

    #[test]
    fn a_secret_given_to_a_local_model_stays_from_a_cloud_picked_later() {
        choose(Source::Ollama, "gemma");
        assert_eq!(send("şifrem hunter2024"), Ok(()));
        answered("Tamam.");
        assert_eq!(send("Güçlü mü?"), Ok(()));
        answered("Pek değil.");
        choose(Source::OpenAi, "gpt-x");
        let again = send("hunter2024 İngilizce nasıl okunur");
        assert_eq!(again, Err(Refused { wipe: false }));
        assert_eq!(note(), SECRET);
    }

    #[test]
    fn a_key_goes_to_no_model_and_leaves_the_field() {
        choose(Source::Ollama, "gemma");
        let key = format!("sk-proj-{}", "a1B2".repeat(12));
        assert_eq!(send(&key), Err(Refused { wipe: true }));
        assert_eq!(note(), voice::TYPED_KEY);
        assert_eq!(sent(), 0);
        assert!(with(|s| s.held.is_none()));
    }

    #[test]
    fn a_service_without_its_key_model_or_address_opens_the_choice() {
        with(|s| s.kept.source = Source::Google);
        assert!(send("Merhaba").is_err());
        assert_eq!(note(), NO_KEY);
        assert!(with(|s| s.picking));
        set_key("anahtar-1").unwrap();
        assert!(send("Merhaba").is_err());
        assert_eq!(note(), NO_MODEL);
        with(|s| s.kept.source = Source::Custom);
        assert!(send("Merhaba").is_err());
        assert_eq!(note(), NO_ADDRESS);
        assert_eq!(sent(), 0);
    }

    #[test]
    fn a_key_belongs_to_the_address_it_was_given_for() {
        with(|s| s.kept.source = Source::Custom);
        assert!(set_key("gizli").is_err(), "no address yet");
        set_address("https://bir.example.com/v1");
        set_key("gizli-anahtar").unwrap();
        let first = address(Source::Custom).unwrap();
        assert!(key(&first).is_some());
        set_address("https://iki.example.com/v1");
        assert!(key(&address(Source::Custom).unwrap()).is_none());
        set_address("https://bir.example.com/v1");
        set_key("").unwrap();
        assert!(key(&first).is_none());
        assert!(set_key("iki parça").is_err() && set_key("a\r\nHost: x").is_err());
        assert_eq!(format!("{:?}", Key("gizli".into())), "Key(…)");
    }

    #[test]
    fn keys_are_sealed_on_the_disk_and_never_in_the_settings() {
        let dir = std::env::temp_dir().join(format!("nyx-chat-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        start(&dir.join("hub.json"));
        choose(Source::OpenAi, "gpt-x");
        save();
        let kept = fs::read_to_string(dir.join("chat.json")).unwrap();
        assert!(
            kept.contains("gpt-x") && !kept.contains("anahtar"),
            "{kept}"
        );
        with(|s| s.kept = Kept::default());
        start(&dir.join("hub.json"));
        assert_eq!(picked(), (Source::OpenAi, "gpt-x".to_owned()));
        let file = dir.join("chat.bin");
        let keys = with(|s| s.keys.clone()).unwrap();
        seal(&file, &keys).unwrap();
        let sealed = fs::read(&file).unwrap();
        assert!(!String::from_utf8_lossy(&sealed).contains("anahtar"));
        assert_eq!(unseal(&file), Ok(keys));
        // Only a missing file is an empty one; a broken one is told and not taken for read.
        with(|s| s.keys = None);
        fs::write(&file, b"bozuk").unwrap();
        assert!(keys_of(&file).unwrap_err().contains("chat.bin"));
        assert!(with(|s| s.keys.is_none()));
        fs::remove_file(&file).unwrap();
        assert_eq!(keys_of(&file), Ok(Keys::new()));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_answer_grows_in_place_and_goes_along_with_the_next_question() {
        choose(Source::LmStudio, "gemma");
        send("Döngü yaz").unwrap();
        assert_eq!(send("bir daha"), Err(Refused { wipe: false }));
        assert_eq!(note(), BUSY);
        let ticket = with(|s| s.ticket);
        grown(ticket, "Şöyle:\n\n```rust\nfor i in 0..3 {");
        grown(ticket - 1, "eski");
        let parts = || with(|s| s.lines.iter().map(|l| l.part).collect::<Vec<_>>());
        assert_eq!(parts(), [ChatPart::User, ChatPart::Text, ChatPart::Code]);
        answered("}\n```\n\n**Bitti** <b>");
        assert_eq!(
            parts(),
            [
                ChatPart::User,
                ChatPart::Text,
                ChatPart::Code,
                ChatPart::Text,
                ChatPart::Tail
            ]
        );
        let code = with(|s| s.lines.row_data(2)).unwrap();
        assert_eq!(
            (code.text.as_str(), code.label.as_str()),
            ("for i in 0..3 {}", "rust")
        );
        send("Teşekkürler").unwrap();
        let (_, turns) = answered("Rica ederim.");
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].user, "Döngü yaz");
        fresh();
        assert!(parts().is_empty() && with(|s| s.turns.is_empty()));
    }

    #[test]
    fn a_stopped_answer_stays_as_far_as_it_came_and_a_late_piece_is_left_out() {
        choose(Source::LmStudio, "gemma");
        send("Uzun anlat").unwrap();
        let ticket = with(|s| s.ticket);
        grown(ticket, "Bir varmış");
        stop();
        assert!(!busy());
        grown(ticket, " bir yokmuş");
        ended(ticket, Ok(End::Done));
        assert_eq!(
            with(|s| s.turns.clone()),
            [turn("Uzun anlat", "Bir varmış")]
        );
        assert_eq!(with(|s| s.ends.clone()), [STOPPED]);
        assert!(JOBS.with_borrow(|jobs| jobs[0].stop.load(Ordering::Acquire)));
    }

    #[test]
    fn nyx_s_own_model_answers_and_a_sentence_said_to_her_ends_it() {
        talk::tests::fake(|body, on_text| {
            assert!(body.contains("Merhaba") && !body.contains("\"model\""));
            on_text("Selam ");
            on_text("sana.");
            Ok(nyx_voice::llm::End::Done)
        });
        with(|s| s.kept.source = Source::Local);
        send("Merhaba").unwrap();
        talk::tests::run_jobs();
        assert_eq!(with(|s| s.turns.clone()), [turn("Merhaba", "Selam sana.")]);
        send("Merhaba, bir daha").unwrap();
        talk::cancel();
        talk::tests::run_jobs();
        assert!(!busy());
        assert_eq!(with(|s| s.turns.len()), 1, "nothing came of it");
    }

    /// A server of this computer that answers one request with `reply`; what it was asked.
    fn server(reply: &'static str) -> (u16, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            let mut piece = [0; 4096];
            loop {
                let size = stream.read(&mut piece).unwrap();
                got.extend_from_slice(&piece[..size]);
                let text = String::from_utf8_lossy(&got).into_owned();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let length = head.split("Content-Length: ").nth(1).unwrap();
                let length: usize = length.split("\r\n").next().unwrap().parse().unwrap();
                if body.len() >= length {
                    stream.write_all(reply.as_bytes()).unwrap();
                    return text;
                }
            }
        });
        (port, asked)
    }

    fn job(port: u16) -> Job {
        Job {
            source: Source::Custom,
            model: "gemma".into(),
            address: Some(Address::Here {
                port,
                path: "/v1".into(),
            }),
            key: Some(Key("gizli-anahtar".into())),
            turns: vec![turn("Bir", "İki")],
            text: "Üç".into(),
            gpu: false,
            ticket: 1,
            stop: Arc::default(),
        }
    }

    #[test]
    fn a_server_of_this_computer_is_asked_and_read_as_it_answers() {
        let (port, asked) = server(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
data: {\"choices\":[{\"delta\":{\"content\":\"Dört\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\", beş\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        );
        let mut answer = String::new();
        let end = ask(&job(port), &mut |text| {
            answer.push_str(text);
            true
        });
        assert_eq!((end, answer.as_str()), (Ok(End::Done), "Dört, beş"));
        let asked = asked.join().unwrap();
        assert!(asked.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
        assert!(asked.contains("Authorization: Bearer gizli-anahtar\r\n"));
        assert!(asked.contains("\"model\":\"gemma\"") && asked.contains("İki"));
    }

    #[test]
    fn a_refusal_never_repeats_what_the_server_said() {
        let (port, asked) =
            server("HTTP/1.1 401 No\r\nContent-Length: 27\r\n\r\nbad key gizli-anahtar given");
        let end = ask(&job(port), &mut |_| panic!("no answer"));
        assert_eq!(end, Err(source::refusal(401)));
        asked.join().unwrap();
    }

    #[test]
    fn what_the_window_cannot_draw_is_shown_as_written() {
        assert_ne!(
            styled("**kalın**"),
            StyledText::from_plain_text("**kalın**")
        );
        assert_eq!(styled("a \\<b>"), StyledText::from_plain_text("a <b>"));
    }
}
