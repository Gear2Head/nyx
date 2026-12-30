//! The user's own tools in a task of several steps: the MCP servers written in `mcp.json` beside
//! `hub.json`, none by default. They run on the cloud thread while tasks need them, see
//! [`nyx_mcp`]. A call the user has not marked read-only for that very definition is approved on
//! the island's sheet, which shows the server, the tool and what is sent, and so is a marked one
//! once the task read anything else it could carry off; the answer of a marked one goes to the
//! cloud model only after a yes to "Buluta göndereyim mi?". A task gets only the servers its
//! sentence names, and none without the wake word or for a sentence with a delay.
//!
//! `[{"id": "takvim", "program": "C:\\araclar\\takvim.exe", "args": [], "env": ["TOKEN"], "on": true}]`
//! is one server; the value of `TOKEN` is asked for on the settings page, never written here.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant, SystemTime},
};

use nyx_agent::Tool;
use nyx_kubra::approval::Verdict;
use nyx_light::ui::NyxState;
use nyx_mcp::{Ask, Entry, Limits, MAX_TOOLS, Round, Secrets, Server, Slot, Use, check};
use slint::{Timer, TimerMode};

use crate::{hold::Hold, island, plan, voice};

/// The largest `mcp.json` read, in bytes.
const MAX_FILE: u64 = 256 << 10;
/// The longest secret taken, in bytes.
const MAX_KEY: usize = 8_192;
/// The servers end this long after the last task.
const IDLE: Duration = Duration::from_secs(5 * 60);
const TICK: Duration = Duration::from_millis(50);
/// The most a call waits for the user; the sheet and the question end by themselves before.
pub const WAIT: Duration = Duration::from_secs(90);
/// How long servers are started for one task; one under way then takes at most as long again.
const STARTS: Duration = Duration::from_secs(30);
/// The width of the sheet's text and its lines, as `island.slint` lays them out.
const LINE: f32 = 380.0;
const LINES: usize = 7;

/// The values of the servers' variables, by server and name.
type Keys = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Default)]
struct List {
    /// When the file read last was written.
    seen: Option<SystemTime>,
    slots: Vec<Slot>,
    /// Why the file could not be used.
    error: String,
}

/// `mcp.json`; none until [`start`].
static FILE: Mutex<Option<PathBuf>> = Mutex::new(None);
static LIST: Mutex<Option<List>> = Mutex::new(None);
static KEYS: Mutex<Option<Keys>> = Mutex::new(None);
/// What each server said of itself when it was last started.
static NOTES: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
/// The task that may use the tools.
static ALLOWED: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The running servers; on the cloud thread only.
    static SERVERS: RefCell<Vec<Server>> = const { RefCell::new(Vec::new()) };
    /// The call the sheet asks about; on the main thread.
    static ASKING: RefCell<Option<Asking>> = const { RefCell::new(None) };
    static TICKER: Timer = Timer::default();
}

struct Asking {
    /// Whether what asks still wants the answer.
    live: Box<dyn Fn() -> bool>,
    hold: Hold,
    /// Dropped unused, it is a no.
    answer: Box<dyn FnOnce(bool)>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Uses the `mcp.json` beside `prefs`.
pub fn start(prefs: &Path) {
    *lock(&FILE) = Some(prefs.with_file_name("mcp.json"));
}

/// Where the user writes the servers.
pub fn file() -> String {
    lock(&FILE)
        .as_ref()
        .map_or(String::new(), |file| file.display().to_string())
}

fn read(file: &Path) -> Result<Vec<Slot>, String> {
    let size = fs::metadata(file).map_err(|e| e.to_string())?.len();
    if size > MAX_FILE {
        return Err("dosya çok büyük".to_owned());
    }
    let bytes = fs::read(file).map_err(|e| e.to_string())?;
    // An error of the reader names a place, never what stands there.
    serde_json::from_slice(&bytes)
        .map_err(|e| format!("satır {}, sütun {} bozuk", e.line(), e.column()))
}

fn replace(file: &Path, bytes: &[u8]) -> Result<(), String> {
    lantern_core::store::write_atomic(file, bytes).map_err(|e| e.to_string())
}

/// The user's list and why it could not be read, read again once the file changed.
fn list() -> (Vec<Slot>, String) {
    #[cfg(test)]
    if let Some(slots) = tests::LIST.with_borrow(Clone::clone) {
        return (slots, String::new());
    }
    let Some(file) = lock(&FILE).clone() else {
        return Default::default();
    };
    let seen = fs::metadata(&file).and_then(|m| m.modified()).ok();
    let mut list = lock(&LIST);
    if list.as_ref().is_none_or(|list| list.seen != seen) {
        let (slots, error) = match seen.map(|_| read(&file)) {
            None => Default::default(),
            Some(Ok(slots)) => (slots, String::new()),
            Some(Err(why)) => (Vec::new(), format!("mcp.json okunamadı: {why}.")),
        };
        *list = Some(List { seen, slots, error });
    }
    list.as_ref()
        .map(|list| (list.slots.clone(), list.error.clone()))
        .unwrap_or_default()
}

/// The entries that are right and turned on.
fn on(slots: &[Slot]) -> Vec<&Entry> {
    check(slots)
        .into_iter()
        .flatten()
        .filter(|e| e.on)
        .collect()
}

/// The names the user gave the servers that are on, for the cloud to know what a task may use.
pub fn ids() -> Vec<String> {
    on(&list().0).iter().map(|entry| entry.id.clone()).collect()
}

/// Whether `text` names a server that is on: "takvimimde yarın ne var" names "takvim".
pub fn named(text: &str) -> bool {
    ids().iter().any(|id| names(text, id))
}

/// Whether `text` says `id`: its parts as words in a row ("google takvimimde" for
/// "google-takvim"), the last one with any ending, also one that softens it ("kitabımda").
fn names(text: &str, id: &str) -> bool {
    let folded = nyx_intent::fold(text);
    let words: Vec<&str> = folded.split_whitespace().collect();
    let parts: Vec<&str> = id.split(['-', '_']).filter(|p| !p.is_empty()).collect();
    let Some((last, first)) = parts.split_last() else {
        return false;
    };
    let ends = |word: &str| {
        let soft = |hard, soft| {
            let rest = last.strip_suffix(hard).and_then(|s| word.strip_prefix(s));
            let rest = rest.and_then(|rest| rest.strip_prefix(soft));
            rest.is_some_and(|rest| rest.starts_with(['a', 'e', 'i', 'o', 'u']))
        };
        word == *last
            || (last.len() >= 4
                && (word.starts_with(last) || soft('p', 'b') || soft('t', 'd') || soft('k', 'g')))
    };
    words
        .windows(parts.len())
        .any(|said| said.starts_with(first) && ends(said[first.len()]))
}

fn keys_file() -> Option<PathBuf> {
    // A test never meets the user's own.
    if cfg!(test) {
        return None;
    }
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join(r"GearTech\Nyx\mcp.bin"))
}

/// A missing, foreign or broken file holds no secrets.
fn unseal(file: &Path) -> Option<Keys> {
    let sealed = fs::read(file).ok()?;
    serde_json::from_slice(&nyx_spotify::win::unprotect(&sealed).ok()?).ok()
}

/// Only for this Windows user, as Spotify's tokens are kept.
fn seal(file: &Path, keys: &Keys) -> Result<(), String> {
    let plain = serde_json::to_vec(keys).map_err(|e| e.to_string())?;
    replace(file, &nyx_spotify::win::protect(&plain)?)
}

fn keys(id: &str) -> Secrets {
    lock(&KEYS)
        .get_or_insert_with(|| keys_file().and_then(|f| unseal(&f)).unwrap_or_default())
        .get(id)
        .into_iter()
        .flatten()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

fn change_keys(change: impl FnOnce(&mut Keys)) -> Result<(), String> {
    let file = keys_file().ok_or("LOCALAPPDATA yok")?;
    let mut kept = lock(&KEYS);
    let mut keys = kept.clone().or_else(|| unseal(&file)).unwrap_or_default();
    change(&mut keys);
    seal(&file, &keys)?;
    *kept = Some(keys);
    Ok(())
}

/// Keeps the secret `value` of the variable `name` for server `id`.
pub fn set_key(id: &str, name: &str, value: &str) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() || value.len() > MAX_KEY || value.chars().any(char::is_control) {
        return Err("Anahtar boş, çok uzun ya da geçersiz.".to_owned());
    }
    change_keys(|keys| {
        keys.entry(id.to_owned())
            .or_default()
            .insert(name.to_owned(), value.to_owned());
    })
    .map_err(|e| format!("Anahtar saklanamadı: {e}"))
}

/// Forgets the secrets of server `id`.
pub fn forget_keys(id: &str) -> Result<(), String> {
    change_keys(|keys| {
        keys.remove(id);
    })
    .map_err(|e| format!("Anahtarlar silinemedi: {e}"))?;
    // Its running program holds them too.
    crate::cloud::rest();
    Ok(())
}

/// Turns server `id` on or off in the file; one turned off ends at once.
pub fn set_on(id: &str, on: bool) -> Result<(), String> {
    let path = lock(&FILE).clone().ok_or("mcp.json yok")?;
    let mut slots = read(&path).map_err(|e| format!("mcp.json okunamadı: {e}."))?;
    turn(&mut slots, id, on);
    let bytes = serde_json::to_vec_pretty(&slots).map_err(|e| e.to_string())?;
    replace(&path, &bytes).map_err(|e| format!("mcp.json yazılamadı: {e}"))?;
    if !on {
        crate::cloud::rest();
    }
    Ok(())
}

fn turn(slots: &mut [Slot], id: &str, on: bool) {
    // Of several with the same name one is used. That one is turned on, but all are turned off.
    let used = check(slots)
        .iter()
        .position(|entry| entry.as_ref().is_ok_and(|e| e.id == id));
    for (place, slot) in slots.iter_mut().enumerate() {
        if let Slot::Entry(entry) = slot
            && entry.id == id
            && (!on || used == Some(place))
        {
            entry.on = on;
        }
    }
}

/// A server for the settings page.
pub struct Row {
    pub name: String,
    pub detail: String,
    pub on: bool,
    /// Whether it can be turned on.
    pub usable: bool,
    /// The variable that still needs its secret.
    pub missing: String,
    pub has_keys: bool,
}

/// Every entry of the file, and what is wrong with the file as a whole.
pub fn rows() -> (Vec<Row>, String) {
    let (slots, error) = list();
    let rows = slots
        .iter()
        .zip(check(&slots))
        .enumerate()
        .map(|(place, (slot, checked))| match checked {
            Ok(entry) => {
                let kept = if entry.env.is_empty() {
                    Secrets::default()
                } else {
                    keys(&entry.id)
                };
                let missing = kept.missing(entry).unwrap_or_default();
                let note = lock(&NOTES).get(&entry.id).cloned();
                Row {
                    name: entry.id.clone(),
                    detail: match note {
                        _ if !entry.on => "Kapalı.".to_owned(),
                        _ if !missing.is_empty() => format!("{missing} anahtarı girilmemiş."),
                        Some(note) => note,
                        None => "Açık; ilk görevde başlar.".to_owned(),
                    },
                    on: entry.on,
                    usable: true,
                    missing: missing.to_owned(),
                    has_keys: kept != Secrets::default(),
                }
            }
            Err(why) => Row {
                name: match slot {
                    Slot::Entry(entry) => entry.id.chars().take(24).collect(),
                    Slot::Broken(_) => format!("{}. kayıt", place + 1),
                },
                detail: why,
                on: false,
                usable: false,
                missing: String::new(),
                has_keys: false,
            },
        })
        .collect();
    (rows, error)
}

/// Lets the task of `ticket` use the tools; main thread.
pub fn allow(ticket: u64) {
    ALLOWED.store(ticket, Ordering::SeqCst);
}

/// The tools of the servers that are on and named in `goal`, for the task of `ticket`, started if
/// they do not run, and the names of those that could not be used; cloud thread. The settings
/// page says why.
pub fn tools(ticket: u64, goal: &str) -> Found {
    if ALLOWED.load(Ordering::SeqCst) != ticket {
        return Found::default();
    }
    let slots = list().0;
    let wanted = on(&slots);
    let user = User::new(
        move |ask| match sheet_text(ask) {
            Some(text) => ask_on_main(ticket, move |answer| open(ticket, &text, answer)),
            None => false,
        },
        move |server| {
            let server = server.to_owned();
            ask_on_main(ticket, move |answer| voice::may_share(&server, answer))
        },
    );
    let round = Round::new(
        move |ask| user.permits(ask),
        move || !plan::live(ticket),
        crate::cloud::secret,
    );
    SERVERS.with_borrow_mut(|servers| {
        servers.retain(|server| wanted.iter().any(|e| server.fits(e, &keys(&e.id))));
        let live = || plan::live(ticket);
        let found = gather(&needed(&wanted, goal), STARTS, live, |entry| {
            add(servers, entry, &round)
        });
        if let Some(file) = lock(&FILE).as_ref().filter(|_| !servers.is_empty()) {
            // Only for the user to read, so a failure costs nothing else.
            let _ = replace(
                &file.with_file_name("mcp-tools.txt"),
                listing(servers).as_bytes(),
            );
        }
        // Fails only while the app quits.
        let _ = slint::invoke_from_event_loop(crate::shell::voice_changed);
        found
    })
}

/// The tools a task got, and the servers it named but could not use.
#[derive(Default)]
pub struct Found {
    pub tools: Vec<Box<dyn Tool>>,
    pub missed: Vec<String>,
}

/// Starts each of `entries` until `limit` is spent, and notes how it went.
fn gather(
    entries: &[&Entry],
    limit: Duration,
    live: impl Fn() -> bool,
    mut start: impl FnMut(&Entry) -> Result<Vec<Box<dyn Tool>>, String>,
) -> Found {
    let mut found = Found::default();
    let mut spent = Duration::ZERO;
    for entry in entries {
        if !live() {
            break;
        }
        let began = Instant::now();
        let started = if spent > limit {
            Err("sıra gelmedi, önceki sunucu çok bekletti.".to_owned())
        } else {
            start(entry)
        };
        spent += began.elapsed();
        let note = match started {
            Ok(tools) => {
                let note = format!("Hazır, {} araç.", tools.len());
                found.tools.extend(tools);
                note
            }
            Err(why) => {
                found.missed.push(entry.id.clone());
                format!("Kullanılamıyor: {why}")
            }
        };
        lock(&NOTES).insert(entry.id.clone(), note);
    }
    found.tools.truncate(MAX_TOOLS);
    found
}

/// Those of the servers `on` that a task for `goal` starts: a mute one holds up no other task.
fn needed<'a>(on: &[&'a Entry], goal: &str) -> Vec<&'a Entry> {
    let named = |entry: &&Entry| names(goal, &entry.id);
    on.iter().copied().filter(named).collect()
}

fn add(
    servers: &mut Vec<Server>,
    entry: &Entry,
    round: &Rc<Round>,
) -> Result<Vec<Box<dyn Tool>>, String> {
    crate::gate::pass("mcp")?;
    let place = match servers.iter().position(|s| s.id() == entry.id) {
        Some(place) => place,
        None => {
            servers.push(Server::new(entry, keys(&entry.id), Limits::default())?);
            servers.len() - 1
        }
    };
    servers[place].tools(round)
}

/// The definitions as the servers gave them, each under the line that marks it read-only.
fn listing(servers: &[Server]) -> String {
    let mut text = "Bağlı sunucuların araçları. Bir araç sormadan çalışsın istiyorsan tanımını oku ve \
satırını mcp.json içindeki sunucunun \"read_only\" alanına ekle: {\"ad\": \"özet\"}. Tanım, program ya \
da argümanlar değişirse Nyx yeniden sorar. Tanımları sunucular yazar; doğru oldukları kesin değildir.\n"
        .to_owned();
    for server in servers {
        for tool in server.listed() {
            let usable = match &tool.usable {
                Use::ReadOnly => "sormadan çalışır",
                Use::Asks => "her seferinde sorar",
                Use::Denied => "kapalı",
                Use::Unusable(why) => why,
            };
            text += &format!(
                "\n== {}: {usable}\n{}: \"{}\"\n{}\n",
                server.id(),
                serde_json::json!(tool.name),
                tool.hash,
                tool.definition
            );
        }
    }
    text
}

/// How long the cloud thread waits before [`rest`]; for ever while no server runs.
pub fn idle() -> Option<Duration> {
    SERVERS.with_borrow(|servers| (!servers.is_empty()).then_some(IDLE))
}

/// Ends the servers; cloud thread.
pub fn rest() {
    SERVERS.take();
}

/// What the user answered in one task.
struct User<S, Q> {
    /// Shows the sheet for a call.
    sheet: S,
    /// Asks whether the answer of this server may go to the cloud.
    question: Q,
    /// After one no the task asks nothing more.
    refused: Cell<bool>,
    shared: Cell<bool>,
}

impl<S: Fn(&Ask) -> bool, Q: Fn(&str) -> bool> User<S, Q> {
    fn new(sheet: S, question: Q) -> Self {
        Self {
            sheet,
            question,
            refused: Cell::new(false),
            shared: Cell::new(false),
        }
    }

    fn permits(&self, ask: &Ask) -> bool {
        // The settings as they are now: nothing for a server turned off or a tool denied during
        // the task, else whether the tool still goes without the sheet.
        let now = || {
            let slots = list().0;
            let entry = on(&slots).into_iter().find(|e| e.id == ask.server)?;
            let denied = entry.denied.iter().any(|tool| tool == ask.tool);
            let marked = entry.read_only.get(ask.tool);
            (!denied).then(|| ask.read_only && marked.is_some_and(|hash| hash == ask.hash))
        };
        let Some(free) = now().filter(|_| !self.refused.get()) else {
            return false;
        };
        let yes = if !free {
            // The sheet says that the answer goes to the cloud.
            (self.sheet)(ask)
        } else {
            // Only one server is read without the sheet in a task, so one yes is for that one.
            self.shared.get() || (self.question)(ask.server)
        };
        self.shared.set(self.shared.get() || (yes && free));
        self.refused.set(!yes);
        yes && now().is_some_and(|still| still || !free)
    }
}

/// What the sheet shows of a call, or `None` when it would not show all of it.
fn sheet_text(ask: &Ask) -> Option<String> {
    lay_out(&format!(
        "{} · {} (yanıtı buluta gider)\n{}",
        ask.server, ask.tool, ask.arguments
    ))
}

/// [`wrap`]ped `text`; `None` when its lines are too many for the sheet. A line break in what is
/// sent is written as an escape, so one made here is not taken for it.
pub(crate) fn lay_out(text: &str) -> Option<String> {
    let out = wrap(text);
    (out.split('\n').count() <= LINES).then_some(out)
}

/// `text` broken into lines that fit the sheet as they are, by widths no smaller than those of the
/// island's font at 12 px, so the sheet itself breaks none.
pub(crate) fn wrap(text: &str) -> String {
    let width = |c: char| match c {
        'W' | 'M' | 'm' | 'w' | '@' | '%' => 12.0,
        ' '..='~' | 'ç' | 'ğ' | 'ı' | 'ö' | 'ş' | 'ü' | 'Ç' | 'Ğ' | 'İ' | 'Ö' | 'Ş' | 'Ü' => {
            9.0
        }
        _ => 18.0,
    };
    let mut out = String::with_capacity(text.len() + LINES);
    let mut used = 0.0;
    for c in text.chars() {
        if c == '\n' {
            used = 0.0;
        } else {
            if used + width(c) > LINE {
                out.push('\n');
                used = 0.0;
            }
            used += width(c);
        }
        out.push(c);
    }
    out
}

/// Has the main thread ask the user, and waits for the answer while the task of `ticket` runs.
fn ask_on_main(ticket: u64, ask: impl FnOnce(SyncSender<bool>) + Send + 'static) -> bool {
    let (answer, answers) = mpsc::sync_channel(1);
    let asked = slint::invoke_from_event_loop(move || {
        if plan::live(ticket) {
            ask(answer);
        }
    });
    asked.is_ok() && answered(&answers, WAIT, || plan::live(ticket))
}

/// The answer while `live` for at most `limit`; none is a no.
fn answered(answers: &Receiver<bool>, limit: Duration, live: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    loop {
        match answers.recv_timeout(TICK) {
            Ok(yes) => return yes && live(),
            Err(RecvTimeoutError::Timeout) if live() && started.elapsed() < limit => {}
            Err(_) => return false,
        }
    }
}

fn open(ticket: u64, text: &str, answer: SyncSender<bool>) {
    let shown = confirm(
        text,
        move || plan::live(ticket),
        // Fails only when the task no longer waits.
        move |yes| {
            let _ = answer.try_send(yes);
        },
    );
    if !shown {
        // The task goes on and tells its end over this.
        voice::show(
            NyxState::Error,
            "Onay gösterilemedi; aracı çalıştırmadım.",
            false,
        );
    }
}

/// Shows `text` on the sheet and hands `answer` what the user did, a no when `live` ends first;
/// main thread. `false` when it cannot show or one is already open: then `answer` is dropped and
/// nothing is said.
#[must_use]
pub fn confirm(
    text: &str,
    live: impl Fn() -> bool + 'static,
    answer: impl FnOnce(bool) + 'static,
) -> bool {
    if ASKING.with_borrow(Option::is_some) || !island::tool_sheet(text) {
        return false;
    }
    ASKING.set(Some(Asking {
        live: Box::new(live),
        hold: Hold::new(Instant::now()),
        answer: Box::new(answer),
    }));
    voice::show(NyxState::Idle, "", false);
    TICKER.with(|timer| timer.start(TimerMode::Repeated, TICK, tick));
    true
}

fn tick() {
    let now = Instant::now();
    let covered = island::covered_now();
    let next = ASKING.with_borrow_mut(|asking| {
        asking
            .as_mut()
            .map(|a| ((a.live)(), a.hold.at(now), a.hold.focus))
    });
    match next {
        None => TICKER.with(Timer::stop),
        // What stopped the task is on show already.
        Some((false, ..)) => close(false, None),
        Some(_) if covered => close(false, Some("Tam ekran: onay iptal edildi.")),
        Some((_, Verdict::Waiting { held, left }, focus)) => island::sheet_shows(held, left, focus),
        Some((_, Verdict::Approved, _)) => close(true, Some("Onaylandı.")),
        Some((_, Verdict::TimedOut, _)) => close(false, Some("Onay süresi doldu.")),
    }
}

fn close(yes: bool, said: Option<&str>) {
    let Some(asking) = ASKING.take() else { return };
    TICKER.with(Timer::stop);
    island::sheet_closed();
    if let Some(said) = said {
        voice::show(NyxState::Thinking, said, false);
    }
    (asking.answer)(yes);
}

/// Refuses the call on the sheet: a button, a key or Esc.
pub fn cancel() {
    close(false, Some("Reddedildi."));
}

pub fn press() {
    with_hold(|hold| hold.press(Instant::now()));
}

pub fn release() {
    with_hold(Hold::release);
}

/// A key on the sheet: Tab, or Enter or Space on a button.
pub fn key(key: u16) {
    if with_hold(|hold| hold.key(key, Instant::now())) == Some(true) {
        cancel();
    }
}

fn with_hold<R>(f: impl FnOnce(&mut Hold) -> R) -> Option<R> {
    ASKING.with_borrow_mut(|asking| asking.as_mut().map(|a| f(&mut a.hold)))
}

#[cfg(test)]
pub mod tests {
    use serde_json::json;

    use super::*;

    thread_local! {
        /// The list of a test in place of the file.
        pub static LIST: RefCell<Option<Vec<Slot>>> = const { RefCell::new(None) };
    }

    fn slots(value: serde_json::Value) -> Vec<Slot> {
        serde_json::from_value(value).unwrap()
    }

    /// Sets up servers of these names, all on, for this test's thread.
    pub fn set_up(ids: &[&str]) {
        let list = ids
            .iter()
            .map(|id| {
                json!({
                    "id": id,
                    "program": r"C:\yok\sunucu.exe",
                    "read_only": {"ekle": "özet"},
                    "on": true,
                })
            })
            .collect();
        LIST.set(Some(slots(list)));
    }

    fn ask(read_only: bool) -> Ask<'static> {
        Ask {
            server: "takvim",
            tool: "ekle",
            hash: "özet",
            arguments: "{}".into(),
            read_only,
        }
    }

    #[test]
    fn nothing_is_set_up_by_default_and_a_test_starts_nothing() {
        assert!(ids().is_empty() && !named("takvimimde ne var"));
        allow(5);
        assert!(tools(5, "takvime bak").tools.is_empty());
        set_up(&["takvim"]);
        assert!(tools(5, "takvime bak").tools.is_empty());
        assert!(SERVERS.with_borrow(Vec::is_empty) && idle().is_none());
        let entry = json!([{"id": "takvim", "program": r"C:\yok\sunucu.exe", "on": true}]);
        let slots = slots(entry);
        let round = Round::new(|_| true, || false, |_| false);
        assert!(add(&mut Vec::new(), on(&slots)[0], &round).is_err());
        assert_eq!(crate::gate::held(), ["mcp"]);
    }

    #[test]
    fn a_sentence_names_a_server_that_is_on() {
        set_up(&["takvim", "ev"]);
        assert_eq!(ids(), ["takvim", "ev"]);
        for yes in [
            "Takvimimde yarın ne var?",
            "bir takvime bak",
            "ev ne durumda",
        ] {
            assert!(named(yes), "{yes}");
        }
        for no in ["evet", "yarın ne var", "evde misin"] {
            assert!(!named(no), "{no}");
        }
        for (text, id) in [
            ("Google takvimimde ne var?", "google-takvim"),
            ("google-takvim boş mu", "google_takvim"),
            ("kitabımda ne yazıyor", "kitap"),
            ("kitaplarımı listele", "kitap"),
            ("sol kanadıma bak", "sol-kanat"),
            ("mutfağıma bak", "mutfak"),
        ] {
            assert!(names(text, id), "{text} {id}");
        }
        for (text, id) in [
            ("takvimimde ne var", "google-takvim"),
            ("google'da bir takvim ara", "google-takvim"),
            ("google", "google-takvim"),
            ("kitabe nedir", "kitabet"),
            ("bir şey", "--"),
        ] {
            assert!(!names(text, id), "{text} {id}");
        }
        LIST.with_borrow_mut(|list| turn(list.as_mut().unwrap(), "takvim", false));
        assert!(!named("takvimimde yarın ne var"));
    }

    #[test]
    fn a_task_starts_only_the_servers_it_names() {
        set_up(&["takvim", "posta"]);
        let slots = LIST.take().unwrap();
        let started = |goal: &str| -> Vec<String> {
            let needed = needed(&on(&slots), goal);
            needed.iter().map(|e| e.id.clone()).collect()
        };
        assert_eq!(started("takvime bak ve özetle"), ["takvim"]);
        assert!(started("ışığı kapat, sonra sisteme bak").is_empty());
    }

    #[test]
    fn off_turns_off_whichever_entry_of_the_name_is_used() {
        let mut slots = slots(json!([
            {"id": "takvim", "program": "node", "on": false},
            {"id": "takvim", "program": r"C:\a\node.exe", "on": true},
            {"id": "posta", "program": r"C:\a\node.exe", "on": true},
        ]));
        turn(&mut slots, "takvim", false);
        let ids =
            |slots: &[Slot]| -> Vec<String> { on(slots).iter().map(|e| e.id.clone()).collect() };
        assert_eq!(ids(&slots), ["posta"]);
        turn(&mut slots, "takvim", true);
        assert_eq!(ids(&slots), ["takvim", "posta"]);
        // Only the one in use, not one that would come into use once it is mended.
        assert!(matches!(&slots[0], Slot::Entry(entry) if !entry.on));
    }

    #[test]
    fn no_server_can_pose_as_one_of_nyx_s_own_tools() {
        for name in crate::guess::INTENTS.iter().filter(|i| i.contains('.')) {
            let id = name.split('.').next().unwrap();
            let list = slots(json!([{"id": id, "program": r"C:\a\b.exe", "on": true}]));
            assert!(on(&list).is_empty(), "{id}");
        }
    }

    #[test]
    fn the_file_keeps_what_it_cannot_read_and_a_broken_one_is_never_written_over() {
        let dir = std::env::temp_dir().join(format!("nyx-mcp-hub-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let file = dir.join("mcp.json");
        let list = json!([
            {"id": "takvim", "program": r"C:\a\b.exe"},
            {"id": "posta", "sebep": "bilinmeyen alan"},
        ]);
        replace(&file, list.to_string().as_bytes()).unwrap();
        let mut slots = read(&file).unwrap();
        assert!(on(&slots).is_empty());
        turn(&mut slots, "takvim", true);
        replace(&file, &serde_json::to_vec_pretty(&slots).unwrap()).unwrap();
        let again = read(&file).unwrap();
        assert_eq!(on(&again)[0].id, "takvim");
        assert_eq!(serde_json::to_value(&again).unwrap()[1], list[1]);
        fs::write(&file, "[{\"id\": \"gizli\",]").unwrap();
        let why = read(&file).unwrap_err();
        assert!(why.contains("satır 1") && !why.contains("gizli"), "{why}");
        fs::write(&file, vec![b' '; MAX_FILE as usize + 1]).unwrap();
        assert!(read(&file).unwrap_err().contains("büyük"));

        let sealed = dir.join("mcp.bin");
        let keys: Keys = [(
            "takvim".to_owned(),
            [("TOKEN".to_owned(), "gizli-anahtar".to_owned())].into(),
        )]
        .into();
        seal(&sealed, &keys).unwrap();
        let bytes = fs::read(&sealed).unwrap();
        assert!(!bytes.windows(5).any(|w| w == b"gizli" || w == b"TOKEN"));
        assert_eq!(unseal(&sealed), Some(keys));
        fs::write(&sealed, "bozuk").unwrap();
        assert_eq!(unseal(&sealed), None);
        let _ = fs::remove_dir_all(&dir);
        assert!(set_key("takvim", "TOKEN", " ").is_err());
        assert!(
            set_key("takvim", "TOKEN", "x").is_err(),
            "a test keeps no secret"
        );
    }

    #[test]
    fn a_marked_tool_asks_once_for_the_cloud_and_any_other_every_time() {
        set_up(&["takvim"]);
        let asked = Rc::new(RefCell::new(Vec::new()));
        let user = |sheet: bool, question: bool| {
            let (a, b) = (asked.clone(), asked.clone());
            User::new(
                move |_: &Ask| {
                    a.borrow_mut().push("sheet");
                    sheet
                },
                move |_: &str| {
                    b.borrow_mut().push("question");
                    question
                },
            )
        };
        let both = user(true, true);
        for read_only in [false, true, true, false] {
            assert!(both.permits(&ask(read_only)));
        }
        assert_eq!(asked.take(), ["sheet", "question", "sheet"]);
        // A yes on the sheet is for that call alone.
        let one = user(true, false);
        assert!(one.permits(&ask(false)) && !one.permits(&ask(true)));
        assert!(
            !one.permits(&ask(false)),
            "nothing more is asked after a no"
        );
        assert_eq!(asked.take(), ["sheet", "question"]);
        let none = user(false, true);
        assert!(!none.permits(&ask(false)) && !none.permits(&ask(true)));
        assert_eq!(asked.take(), ["sheet"]);
    }

    /// Changes the first server of the list, as the user may during a task.
    fn edit(change: impl FnOnce(&mut Entry)) {
        LIST.with_borrow_mut(|list| match &mut list.as_mut().unwrap()[0] {
            Slot::Entry(entry) => change(entry),
            Slot::Broken(_) => unreachable!(),
        });
    }

    #[test]
    fn a_tool_denied_or_unmarked_during_a_task_is_so_from_the_next_call_on() {
        set_up(&["takvim"]);
        let sheets = Rc::new(Cell::new(0));
        let count = sheets.clone();
        let user = User::new(
            move |_: &Ask| {
                count.set(count.get() + 1);
                true
            },
            |_: &str| true,
        );
        assert!(user.permits(&ask(true)) && sheets.get() == 0);
        edit(|entry| entry.read_only.clear());
        assert!(user.permits(&ask(true)) && sheets.get() == 1);
        // A mark for another definition of the tool is none for this one.
        edit(|entry| {
            entry.read_only.insert("ekle".into(), "başka".into());
        });
        assert!(user.permits(&ask(true)) && sheets.get() == 2);
        sheets.set(1);
        edit(|entry| entry.denied.push("ekle".into()));
        assert!(!user.permits(&ask(true)) && !user.permits(&ask(false)));
        assert_eq!(sheets.get(), 1);
        // The mark is gone while the question is up: that yes was not for the sheet's words.
        set_up(&["takvim"]);
        let user = User::new(
            |_: &Ask| true,
            |_: &str| {
                edit(|entry| entry.read_only.clear());
                true
            },
        );
        assert!(!user.permits(&ask(true)));
    }

    #[test]
    fn a_server_a_mute_one_left_no_time_for_is_named() {
        set_up(&["takvim", "posta"]);
        let slots = LIST.take().unwrap();
        let mut asked = Vec::new();
        let mut start = |limit| {
            gather(
                &on(&slots),
                limit,
                || true,
                |entry| {
                    asked.push(entry.id.clone());
                    std::thread::sleep(Duration::from_millis(2));
                    match entry.id.as_str() {
                        "takvim" => Err("yanıt yok".to_owned()),
                        _ => Ok(Vec::new()),
                    }
                },
            )
            .missed
        };
        assert_eq!(start(Duration::ZERO), ["takvim", "posta"]);
        assert_eq!(start(WAIT), ["takvim"]);
        assert_eq!(asked, ["takvim", "takvim", "posta"]);
    }

    #[test]
    fn a_server_turned_off_during_a_task_is_out_from_the_next_call_on() {
        set_up(&["takvim", "posta"]);
        let off = || edit(|entry| entry.on = false);
        let user = User::new(|_: &Ask| true, |_: &str| true);
        assert!(user.permits(&ask(true)) && user.permits(&ask(false)));
        off();
        assert!(!user.permits(&ask(true)) && !user.permits(&ask(false)));
        // The others go on.
        assert!(user.permits(&Ask {
            server: "posta",
            ..ask(false)
        }));
        // Also while the sheet is up.
        set_up(&["takvim"]);
        let user = User::new(
            move |_: &Ask| {
                off();
                true
            },
            |_: &str| true,
        );
        assert!(!user.permits(&ask(false)));
    }

    #[test]
    fn the_sheet_shows_the_whole_call_or_none_of_it() {
        let shown = |arguments: String| {
            sheet_text(&Ask {
                arguments,
                ..ask(false)
            })
        };
        let text = shown(r#"{"ad":"Diş hekimi"}"#.into()).unwrap();
        assert_eq!(
            text,
            "takvim · ekle (yanıtı buluta gider)\n{\"ad\":\"Diş hekimi\"}"
        );
        assert!(shown("ş".repeat(200)).is_some());
        assert!(shown("W".repeat(400)).is_none());
        // The sheet gets lines it need not break, whatever it would keep together.
        let full = (LINE / 9.0) as usize;
        for c in ["a", "?", "}", " ", "(", "/"] {
            let most = lay_out(&c.repeat(full * LINES)).unwrap();
            assert!(most.lines().all(|line| line.len() == full) && most.lines().count() == LINES);
            assert_eq!(most.replace('\n', ""), c.repeat(full * LINES));
            assert!(lay_out(&c.repeat(full * LINES + 1)).is_none());
        }
        assert!(lay_out(&"a\n".repeat(LINES - 1)).is_some());
        assert!(lay_out(&"a\n".repeat(LINES)).is_none());
    }

    #[test]
    fn only_a_yes_in_time_from_a_running_task_counts() {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(true).unwrap();
        assert!(answered(&rx, WAIT, || true));
        tx.send(true).unwrap();
        assert!(!answered(&rx, WAIT, || false), "stopped meanwhile");
        assert!(!answered(&rx, Duration::ZERO, || true), "late");
        tx.send(false).unwrap();
        assert!(!answered(&rx, WAIT, || true));
        drop(tx);
        assert!(!answered(&rx, WAIT, || true), "closed without an answer");
    }

    #[test]
    fn a_stopped_task_closes_its_sheet_as_a_no() {
        let (answer, answers) = mpsc::sync_channel(1);
        let asking = |ticket| {
            let answer = answer.clone();
            Asking {
                live: Box::new(move || plan::live(ticket)),
                hold: Hold::new(Instant::now()),
                answer: Box::new(move |yes| {
                    let _ = answer.try_send(yes);
                }),
            }
        };
        ASKING.set(Some(asking(u64::MAX)));
        tick();
        assert_eq!(answers.try_recv(), Ok(false));
        ASKING.set(Some(asking(u64::MAX)));
        cancel();
        assert_eq!(answers.try_recv(), Ok(false));
        assert!(ASKING.with_borrow(Option::is_none));
    }
}
