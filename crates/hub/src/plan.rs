//! Requests of several steps ("ışığı kapat, sonra sisteme bak ve söyle"): the cloud thread runs
//! [`nyx_agent`]'s loop with the cloud model the user chose and the tools below, and no others.
//! Reading tools look at the time, the system, the memory, the weather, file names and what plays; changing
//! ones are the file, light, screen brightness, media and volume commands, each checked through
//! [`guess::checked`] like any model's answer, held to the plan made before a title, a note or a
//! file name was read, and run by [`command::run`] on the main thread, as a spoken one is.
//! The user's own tools join them, see [`crate::mcp`].
//! Kübra, screen tasks and shutdown are listed as forbidden and never run. A new sentence, "dur"
//! or the listen button stops a task between steps.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};

use nyx_agent::{Class, End, Fault, Limits, Model, Task, Tool};
use nyx_light::ui::NyxState;

use crate::{
    cloud,
    command::{self, Action, Outcome},
    commands_log::{self, Tier},
    guess, island, memory, weather,
};

/// The ticket of the running task, 0 for none; the cloud thread reads it between steps.
static LIVE: AtomicU64 = AtomicU64::new(0);
/// Tickets of the commands a task runs, far above the voice's own, so a late result never shows
/// as the answer to something the user said.
static STEPS: AtomicU64 = AtomicU64::new(FIRST_STEP);
const FIRST_STEP: u64 = 1 << 62;
/// How long a command on its own thread is waited for; Spotify's retries can take over ten
/// seconds. One still running then ends the task, as it may yet land.
const STEP_WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(50);
/// How long the memory's notes are waited for; its file may keep it waiting for 2 s.
const NOTES_WAIT: Duration = Duration::from_secs(5);
const STOPPED: &str = "görev durduruldu";
const NOT_ALLOWED: &str = "bu komuta izin yok";

/// A step's command result, sent back to the task that waits for it.
type Reply = SyncSender<Result<String, String>>;

/// Every tool a task has: its name, class, the line the model reads and the line the user sees.
/// Changing tools are intents of [`guess::INTENTS`]; nothing else reaches [`command::run`].
const TOOLS: &[(&str, Class, &str, &str)] = &[
    (
        "saat",
        Class::Read,
        "bugünün tarihi ve saat; girdi boş",
        "Saate bakılıyor…",
    ),
    (
        "sistem",
        Class::Read,
        "işlemci yükü, bellek ve disk doluluğu, ekran kartı sıcaklığı, pil, internet; girdi boş",
        "Sisteme bakılıyor…",
    ),
    (
        "hafiza",
        Class::Read,
        "kullanıcının hatırlattığı notlarda arar; girdi aranacak sözcükler",
        "Hafızaya bakılıyor…",
    ),
    (
        "calan",
        Class::Read,
        "şu an çalan şarkı; girdi boş",
        "Çalan şarkıya bakılıyor…",
    ),
    (
        "dosya_bul",
        Class::Read,
        "kullanıcının eklediği klasörlerde dosya ya da klasör arar, yalnızca yolunu söyler; girdi adı",
        "Dosyalara bakılıyor…",
    ),
    (
        "hava",
        Class::Read,
        "7 güne kadar hava durumu; girdi \"yarın\", \"cuma Ankara\" ya da boş; şehir yalnızca kullanıcı adını söylediyse",
        "Havaya bakılıyor…",
    ),
    (
        "file.open",
        Class::Change,
        "dosyayı aç; girdi yeri ve adı",
        "Dosya açılıyor…",
    ),
    (
        "folder.open",
        Class::Change,
        "klasörü aç; girdi yeri ve adı",
        "Klasör açılıyor…",
    ),
    (
        "file.create",
        Class::Change,
        "boş dosya oluştur; girdi yeri ve adı (\"src içinde notlar.md\")",
        "Dosya oluşturuluyor…",
    ),
    (
        "folder.create",
        Class::Change,
        "klasör oluştur; girdi yeri ve adı (\"masaüstünde raporlar\")",
        "Klasör oluşturuluyor…",
    ),
    ("light.on", Class::Change, "ışığı aç", "Işık açılıyor…"),
    (
        "light.off",
        Class::Change,
        "ışığı kapat",
        "Işık kapatılıyor…",
    ),
    (
        "light.color",
        Class::Change,
        "ışığın rengi; girdi renk adı",
        "Işığın rengi değişiyor…",
    ),
    (
        "light.brightness",
        Class::Change,
        "ışığın parlaklığı; girdi 0-100",
        "Işık ayarlanıyor…",
    ),
    (
        "light.up",
        Class::Change,
        "ışığı biraz parlat",
        "Işık ayarlanıyor…",
    ),
    (
        "light.down",
        Class::Change,
        "ışığı biraz kıs",
        "Işık ayarlanıyor…",
    ),
    (
        "screen.brightness",
        Class::Change,
        "ekran parlaklığı; girdi 0-100",
        "Ekran ayarlanıyor…",
    ),
    (
        "screen.up",
        Class::Change,
        "ekranı parlat",
        "Ekran ayarlanıyor…",
    ),
    (
        "screen.down",
        Class::Change,
        "ekranı karart",
        "Ekran ayarlanıyor…",
    ),
    (
        "mode.game",
        Class::Change,
        "ışığın oyun modu",
        "Işık modu değişiyor…",
    ),
    (
        "mode.music",
        Class::Change,
        "ışığın müzik modu",
        "Işık modu değişiyor…",
    ),
    (
        "mode.screen",
        Class::Change,
        "ışığın ekran modu",
        "Işık modu değişiyor…",
    ),
    (
        "mode.off",
        Class::Change,
        "ışık modlarını kapat",
        "Işık modu kapanıyor…",
    ),
    (
        "media.play",
        Class::Change,
        "müziği çal",
        "Müzik başlatılıyor…",
    ),
    (
        "media.pause",
        Class::Change,
        "müziği durdur",
        "Müzik durduruluyor…",
    ),
    (
        "media.next",
        Class::Change,
        "sonraki şarkı",
        "Sonraki şarkıya geçiliyor…",
    ),
    (
        "media.prev",
        Class::Change,
        "önceki şarkı",
        "Önceki şarkıya dönülüyor…",
    ),
    ("volume.up", Class::Change, "sesi aç", "Ses ayarlanıyor…"),
    ("volume.down", Class::Change, "sesi kıs", "Ses ayarlanıyor…"),
    (
        "volume.set",
        Class::Change,
        "ses seviyesi; girdi 0-100",
        "Ses ayarlanıyor…",
    ),
    (
        "kubra",
        Class::Forbidden,
        "Kübra'nın dosya ve bilgisayar işleri; kullanıcı \"Kübra …\" diye kendisi söyler",
        "",
    ),
    (
        "ekran",
        Class::Forbidden,
        "ekranda bir iş yaptırmak; kullanıcı \"ekranda …\" diye kendisi söyler",
        "",
    ),
    (
        "kapat",
        Class::Forbidden,
        "bilgisayarı kapatmak ya da yeniden başlatmak",
        "",
    ),
];

thread_local! {
    /// A task's command that runs on a thread of its own, waiting for [`finished`].
    static WAIT: RefCell<Option<(u64, Reply)>> = const { RefCell::new(None) };
}

/// The task of `ticket` starts; main thread.
pub fn begin(ticket: u64) {
    LIVE.store(ticket, Ordering::SeqCst);
}

/// Stops the running task, if any, before its next step; main thread.
pub fn cancel() {
    LIVE.store(0, Ordering::SeqCst);
    // The waiting step sees its channel close.
    WAIT.take();
}

/// Whether a task runs.
pub fn running() -> bool {
    LIVE.load(Ordering::SeqCst) != 0
}

/// Whether `ticket` is a task's command, whose result a model reads.
pub fn is_step(ticket: u64) -> bool {
    ticket >= FIRST_STEP && ticket != crate::voice::TIMED
}

/// The ticket a command of `ticket` counts for: that of its task when it is a step of one.
pub fn task(ticket: u64) -> u64 {
    if is_step(ticket) {
        LIVE.load(Ordering::SeqCst)
    } else {
        ticket
    }
}

/// The task of `ticket` ended.
pub fn end(ticket: u64) {
    if LIVE
        .compare_exchange(ticket, 0, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        WAIT.take();
    }
}

pub(crate) fn live(ticket: u64) -> bool {
    ticket != 0 && LIVE.load(Ordering::SeqCst) == ticket
}

/// Hands the result of a task's command that ran on a thread to the waiting task; any other
/// result comes back for [`crate::voice::finish`] to show.
pub fn finished(ticket: u64, result: Result<String, String>) -> Option<Result<String, String>> {
    let waiting = WAIT.with_borrow_mut(|wait| {
        wait.as_ref()
            .is_some_and(|(step, _)| *step == ticket)
            .then(|| wait.take())
            .flatten()
    });
    match waiting {
        Some((_, tx)) => {
            let _ = tx.send(result);
            None
        }
        None => Some(result),
    }
}

/// Runs the task of `ticket` on the cloud thread until it ends, is stopped or a newer cloud job
/// waits.
pub fn run(
    provider: cloud::Provider,
    goal: &str,
    ticket: u64,
    may_ask: bool,
    waiting: impl Fn() -> bool,
) -> End {
    let cancel = || !live(ticket) || waiting();
    let mut tools = tools(ticket, goal);
    let started = Instant::now();
    let own = crate::mcp::tools(ticket, goal);
    let mut limits = Limits::default();
    if !own.tools.is_empty() {
        // The time the user takes to approve a call counts too.
        limits.budget += crate::mcp::WAIT;
        tools.extend(own.tools);
    }
    limits.budget = limits.budget.saturating_sub(started.elapsed());
    let mut model = Cloud {
        provider,
        schema: nyx_agent::schema(&tools),
        cancel: &cancel,
    };
    let task = Task {
        goal,
        may_ask,
        limits,
        cancel: &cancel,
    };
    let end = nyx_agent::run(&task, &mut tools, &mut model, &mut |line| {
        let line = line.to_owned();
        // Fails only while the app quits.
        let _ = slint::invoke_from_event_loop(move || {
            if live(ticket) {
                crate::voice::show(NyxState::Thinking, &line, false);
            }
        });
    });
    without(end, &own.missed)
}

/// `end` with the user's own tools it had to do without.
fn without(end: End, missed: &[String]) -> End {
    if missed.is_empty() {
        return end;
    }
    let add = |said: String| format!("{said} Kullanılamadı: {}.", missed.join(", "));
    match end {
        End::Done(answer) => End::Done(add(answer)),
        End::Failed(why) => End::Failed(add(why)),
        end => end,
    }
}

/// The cloud model, one short prompt a round.
struct Cloud<'a> {
    provider: cloud::Provider,
    schema: serde_json::Value,
    cancel: &'a dyn Fn() -> bool,
}

impl Model for Cloud<'_> {
    fn next(&mut self, prompt: &str, left: Duration) -> Result<serde_json::Value, String> {
        cloud::call(
            self.provider,
            &self.schema,
            prompt.to_owned(),
            left,
            self.cancel,
        )?
        .ok_or_else(|| "bulut boş yanıt verdi".to_owned())
    }

    fn fault(&mut self, why: &str) {
        let tier = match self.provider {
            cloud::Provider::Agy => Tier::Agy,
            cloud::Provider::Claude => Tier::Claude,
            cloud::Provider::Off => Tier::None,
        };
        let why = why.to_owned();
        // The log's switch lives on the main thread. Fails only while the app quits.
        let _ = slint::invoke_from_event_loop(move || commands_log::fault(tier, &why));
    }
}

fn tools(ticket: u64, goal: &str) -> Vec<Box<dyn Tool>> {
    // The user's yes to a private order was for that sentence, not for the memory's notes.
    let private = nyx_talk::secret(goal);
    let goal: Rc<str> = goal.into();
    TOOLS
        .iter()
        .filter(|(name, ..)| !private || *name != "hafiza")
        .map(|&(name, class, about, status)| {
            Box::new(HubTool {
                name,
                class,
                about,
                status,
                ticket,
                goal: goal.clone(),
                left: Duration::MAX,
            }) as Box<dyn Tool>
        })
        .collect()
}

struct HubTool {
    name: &'static str,
    class: Class,
    about: &'static str,
    status: &'static str,
    ticket: u64,
    /// The user's own words, the only ones that may name a city to look up.
    goal: Rc<str>,
    /// The task's time left when the call starts.
    left: Duration,
}

impl Tool for HubTool {
    fn name(&self) -> &str {
        self.name
    }

    fn class(&self) -> Class {
        self.class
    }

    fn about(&self) -> &str {
        self.about
    }

    fn status(&self) -> &str {
        self.status
    }

    /// A command that passes the check with no value is one that takes none.
    fn takes_input(&self) -> bool {
        match self.class {
            Class::Change => action(self.name, "").is_none(),
            _ => matches!(self.name, "hafiza" | "dosya_bul" | "hava"),
        }
    }

    /// A command passes the same checks as a model's answer for a spoken sentence, and a spoken
    /// one runs without approval.
    fn safe(&self, input: &str) -> bool {
        self.class == Class::Change && action(self.name, input).is_some()
    }

    /// Notes, titles and file names hold others' words; the clock, the system and a command's
    /// reply are Nyx's own.
    fn untrusted(&self) -> bool {
        self.class == Class::Read && !matches!(self.name, "saat" | "sistem")
    }

    fn within(&mut self, left: Duration) {
        self.left = left;
    }

    fn run(&mut self, input: &str) -> Result<String, Fault> {
        Ok(match (self.class, self.name) {
            (Class::Read, "saat") => clock(),
            (Class::Read, "sistem") => system()?,
            (Class::Read, "hafiza") => recall(self.ticket, input, self.left)?,
            (Class::Read, "dosya_bul") => crate::paths::look_up(input)?,
            (Class::Read, "hava") => forecast(self.ticket, input, &self.goal, self.left)?,
            (Class::Read, "calan") => on_main(self.ticket, self.left, playing)?,
            (Class::Change, name) => {
                let action = action(name, input)
                    .filter(|action| {
                        crate::paths::ordered(&self.goal, action)
                            && !crate::guess::forbidden(&self.goal, action)
                    })
                    .ok_or_else(|| NOT_ALLOWED.to_owned())?;
                // The task runs now, whatever moment or event the user tied the order to.
                if let Some(why) = crate::when::refuses(&self.goal, &action) {
                    return Err(why.to_owned().into());
                }
                execute(self.ticket, &self.goal, action, self.left)?
            }
            _ => return Err(NOT_ALLOWED.to_owned().into()),
        })
    }
}

/// The command a changing tool stands for, checked like a model's answer; `None` for anything
/// not in [`TOOLS`] or not allowed.
fn action(intent: &str, slot: &str) -> Option<Action> {
    let listed = TOOLS
        .iter()
        .any(|&(name, class, ..)| name == intent && class == Class::Change);
    listed.then(|| guess::checked(intent, slot, &BTreeMap::new()))?
}

/// "Sal, 22 Aralık 2026, saat 14:05."
pub(crate) fn clock() -> String {
    let now = island::clock::now();
    let (_, weekday) = island::clock::week(now.year, now.month, now.day);
    format!(
        "{} {}, saat {}.",
        island::clock::date(now.month, now.day, weekday),
        now.year,
        island::clock::hhmm(now)
    )
}

/// The processor load needs two readings a moment apart; the graphics counters stay closed.
fn system() -> Result<String, String> {
    use island::system::{Sampler, disk, memory, percent};
    let mut sampler = Sampler::new().map_err(|e| e.to_string())?;
    sampler.full();
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    let now = sampler.full();
    let mut text = format!(
        "İşlemci {}, bellek {}, disk {}",
        percent(now.cpu),
        memory(now.ram),
        disk(sampler.drive(), now.disk)
    );
    if let Some(heat) = crate::nvidia::temperature() {
        text += &format!(", ekran kartı {heat} derece");
    }
    if let Some(battery) = crate::system::battery() {
        let plug = if battery.mains { "prizde" } else { "pilde" };
        text += &format!(", pil %{} ({plug})", battery.percent);
    }
    if let Some(online) = crate::system::online() {
        text += if online {
            ", internet var"
        } else {
            ", internet yok"
        };
    }
    Ok(text + ".")
}

/// The memory's notes on `query`; nothing while it is off. The main thread knows whether it is on,
/// and the memory's own thread reads them.
fn recall(ticket: u64, query: &str, left: Duration) -> Result<String, Fault> {
    let (tx, rx) = mpsc::sync_channel(1);
    let query = query.to_owned();
    slint::invoke_from_event_loop(move || {
        if !live(ticket) {
            return;
        }
        if !memory::on() {
            let _ = tx.send(Ok("Hafıza kapalı.".to_owned()));
            return;
        }
        // An unread memory is not one with no note.
        if memory::busy() {
            let _ = tx.send(Err("Hafıza şu an meşgul, bakamadım.".to_owned()));
            return;
        }
        memory::with_notes(&query, move |notes| {
            let _ = tx.send(Ok(if notes.is_empty() {
                "Bununla ilgili bir not yok.".to_owned()
            } else {
                notes.join("; ")
            }));
        });
    })
    .map_err(|e| e.to_string())?;
    match wait(&rx, NOTES_WAIT, left, || live(ticket)) {
        // Only a reading, so nothing is left half done.
        Err(Fault::Unfinished) => Err("Hafıza geç yanıt verdi.".to_owned().into()),
        result => result,
    }
}

/// The weather the model asks about; a stopped task does not wait for it.
fn forecast(ticket: u64, input: &str, goal: &str, left: Duration) -> Result<String, Fault> {
    let answer = weather::look_up(weather::asked(input, goal)?);
    match wait(&answer, weather::WAIT, left, || live(ticket)) {
        // Only a reading, so nothing is left half done.
        Err(Fault::Unfinished) => Err(weather::LATE.to_owned().into()),
        result => result,
    }
}

/// What the island shows playing.
fn playing() -> String {
    let now = island::with_island(|island| {
        (
            island.get_title().to_string(),
            island.get_artist().to_string(),
            island.get_playing(),
        )
    });
    match now {
        None => "Bilinmiyor: ada kapalı.".to_owned(),
        Some((title, ..)) if title.trim().is_empty() => "Bir şey çalmıyor.".to_owned(),
        Some((title, artist, playing)) => {
            let state = if playing {
                "çalıyor"
            } else {
                "duraklatıldı"
            };
            format!("{artist} - {title} ({state}).")
        }
    }
}

/// Runs `f` on the main thread while the task of `ticket` runs, and waits for it.
fn on_main<T: Send + 'static>(
    ticket: u64,
    left: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::sync_channel(1);
    slint::invoke_from_event_loop(move || {
        if live(ticket) {
            let _ = tx.send(f());
        }
    })
    .map_err(|e| e.to_string())?;
    // A stopped task drops the sender unused; so does the app at its end.
    rx.recv_timeout(left).map_err(|_| STOPPED.to_owned())
}

/// Runs a checked command on the main thread as a spoken one runs, and waits for its result,
/// also when it goes on on a thread of its own.
fn execute(ticket: u64, goal: &str, action: Action, left: Duration) -> Result<String, Fault> {
    let step = STEPS.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::sync_channel(1);
    let goal = goal.to_owned();
    slint::invoke_from_event_loop(move || {
        if live(ticket) {
            take_step(&goal, action, step, tx);
        }
    })
    .map_err(|e| e.to_string())?;
    wait(&rx, STEP_WAIT, left, || live(ticket))
}

/// Runs the `step` of the task for `goal` and answers `tx`; main thread.
fn take_step(goal: &str, action: Action, step: u64, tx: Reply) {
    if crate::voice::turned_down(goal, &action) {
        let _ = tx.send(Err(NOT_ALLOWED.to_owned()));
        return;
    }
    match command::run(action, "Tamam.".to_owned(), step) {
        Outcome::Done(reply) => {
            let _ = tx.send(Ok(reply));
        }
        Outcome::Failed(why) => {
            let _ = tx.send(Err(why));
        }
        Outcome::Running => WAIT.set(Some((step, tx))),
    }
}

/// The result a command sends to `rx` while `live`, or [`Fault::Unfinished`] after `limit` or
/// the `left` of the task's time, whichever ends first.
fn wait(
    rx: &Receiver<Result<String, String>>,
    limit: Duration,
    left: Duration,
    live: impl Fn() -> bool,
) -> Result<String, Fault> {
    let limit = limit.min(left);
    let started = Instant::now();
    loop {
        match rx.recv_timeout(POLL) {
            Ok(result) => return result.map_err(Fault::Failed),
            Err(RecvTimeoutError::Disconnected) => return Err(STOPPED.to_owned().into()),
            Err(RecvTimeoutError::Timeout) if !live() => return Err(STOPPED.to_owned().into()),
            Err(RecvTimeoutError::Timeout) if started.elapsed() > limit => {
                return Err(Fault::Unfinished);
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

/// A task that waits for its command `step`, for tests elsewhere in the hub; [`finished`] takes
/// the result while it does.
#[cfg(test)]
pub fn wait_for_test(step: u64) {
    WAIT.set(Some((step, std::sync::mpsc::sync_channel(1).0)));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    #[test]
    fn every_changing_tool_is_a_model_intent_and_refused_ones_are_none() {
        for &(name, class, about, _) in TOOLS {
            assert!(!about.is_empty(), "{name}");
            if class == Class::Change {
                assert!(guess::INTENTS.contains(&name), "{name}");
            }
        }
        for intent in [
            "wifi.off",
            "bluetooth.off",
            "wifi.on",
            "app.open",
            "site.open",
            "spotify.play",
            "assistant.stop",
            "timer.cancel",
            "shell.run",
            "kubra.shutdown",
            "saat",
            "kubra",
        ] {
            assert_eq!(action(intent, "terminal"), None, "{intent}");
            assert_eq!(action(intent, ""), None, "{intent}");
        }
    }

    #[test]
    fn junk_passes_as_a_value_only_where_one_is_taken() {
        let takes: Vec<String> = tools(7, "")
            .iter()
            .filter(|t| t.class() != Class::Forbidden && t.takes_input())
            .map(|t| t.name().to_owned())
            .collect();
        assert_eq!(
            takes,
            [
                "hafiza",
                "dosya_bul",
                "hava",
                "file.open",
                "folder.open",
                "file.create",
                "folder.create",
                "light.color",
                "light.brightness",
                "screen.brightness",
                "volume.set",
            ]
        );
        // The single command of a sentence still takes an answer with a stray value.
        assert!(guess::checked("media.next", "x", &BTreeMap::new()).is_some());
    }

    #[test]
    fn a_change_passes_only_the_checked_path() {
        let tools = tools(7, "");
        let tool = |name: &str| tools.iter().find(|t| t.name() == name).unwrap();
        assert!(tool("light.color").safe("mor"));
        assert!(!tool("light.color").safe("gökkuşağı tozu"));
        assert!(tool("volume.set").safe("40"));
        assert!(!tool("volume.set").safe("400"));
        assert!(!tool("light.off").safe("x\u{7}"));
        for name in ["saat", "hafiza", "hava", "kubra", "ekran", "kapat"] {
            assert!(!tool(name).safe(""), "{name}");
        }
        assert_eq!(
            action("light.color", "mor"),
            Some(Action::Color(nyx_intent::color("mor").unwrap()))
        );
    }

    /// A model that answers from a script.
    struct Script(Vec<serde_json::Value>);

    impl Model for Script {
        fn next(&mut self, _prompt: &str, _left: Duration) -> Result<serde_json::Value, String> {
            if self.0.is_empty() {
                return Err("bitti".into());
            }
            Ok(self.0.remove(0))
        }
    }

    fn call(tool: &str, input: &str) -> serde_json::Value {
        json!({"dusunce": "", "adim": "arac", "arac": tool, "girdi": input, "soru": "", "cevap": ""})
    }

    #[test]
    fn the_model_reaches_no_command_outside_the_checked_tools() {
        // Nothing here touches the main thread: every call below is refused before it runs.
        let run = |steps: Vec<serde_json::Value>| {
            let mut tools = tools(0, "");
            let task = Task {
                goal: "ışığı kapat ve kübraya bilgisayarı kapattır",
                may_ask: false,
                limits: Limits::default(),
                cancel: &|| false,
            };
            let mut shown = Vec::new();
            let end = nyx_agent::run(&task, &mut tools, &mut Script(steps), &mut |s| {
                shown.push(s.to_owned())
            });
            (end, shown)
        };
        for unknown in ["wifi.off", "shell.run", "app.open", "assistant.stop"] {
            let (end, shown) = run(vec![call(unknown, "")]);
            assert!(matches!(end, End::Failed(_)), "{unknown}");
            assert!(shown.is_empty(), "{unknown}");
        }
        let done = json!({"dusunce": "", "adim": "bitti", "arac": "", "girdi": "", "soru": "", "cevap": "Yapamadım."});
        let (end, shown) = run(vec![
            call("kubra", "bilgisayarı kapat"),
            call("kapat", ""),
            call("light.color", "gökkuşağı tozu"),
            done,
        ]);
        assert_eq!(end, End::Done("Yapamadım.".into()));
        assert!(shown.is_empty(), "nothing ran: {shown:?}");
    }

    #[test]
    fn a_task_makes_no_file_its_goal_does_not_order() {
        // Refused before it would reach the main thread, so no event loop is needed.
        let mut tools = tools(0, "notlar dosyası nerede");
        let tool = tools
            .iter_mut()
            .find(|t| t.name() == "file.create")
            .unwrap();
        let answer = format!("{:?}", tool.run("notlar"));
        assert!(answer.contains(NOT_ALLOWED), "{answer}");
    }

    #[test]
    fn a_task_changes_nothing_its_goal_puts_off() {
        use crate::when::{LATER, UPON};
        for (goal, why) in [
            ("annem gelince odayı karart", UPON),
            ("yarın odayı karart", LATER),
        ] {
            let mut tools = tools(0, goal);
            let tool = tools.iter_mut().find(|t| t.name() == "light.off").unwrap();
            assert_eq!(tool.run(""), Err(Fault::Failed(why.into())), "{goal}");
        }
    }

    #[test]
    fn a_task_does_nothing_its_goal_forbids() {
        // Refused before it would reach the main thread, so no event loop is needed.
        let mut tools = tools(0, "sakın ışığı aç");
        let tool = tools.iter_mut().find(|t| t.name() == "light.on").unwrap();
        let answer = format!("{:?}", tool.run(""));
        assert!(answer.contains(NOT_ALLOWED), "{answer}");
    }

    #[test]
    fn a_step_is_not_what_the_user_just_said_no_to() {
        let goal = "Işıkları ka";
        crate::gate::ran();
        crate::voice::tests::turn_down(goal, Action::Power(false));
        let run = |action: Action| {
            let (tx, rx) = mpsc::sync_channel(1);
            take_step(goal, action, FIRST_STEP, tx);
            rx.try_recv()
        };
        assert_eq!(run(Action::Power(false)), Ok(Err(NOT_ALLOWED.into())));
        assert_eq!(crate::gate::ran(), []);
        let _ = run(Action::Time);
        assert_eq!(crate::gate::ran(), [Action::Time]);
        crate::voice::tests::turn_down("", Action::Stop);
    }

    #[test]
    fn an_ordinary_error_is_kept_with_the_planner_s_prompt() {
        struct Failing;
        impl Model for Failing {
            fn next(&mut self, prompt: &str, _: Duration) -> Result<serde_json::Value, String> {
                cloud::check_ordinary_errors(prompt);
                Err("bitti".into())
            }
        }
        let task = Task {
            goal: "ışığı kapat, sonra saate bak ve söyle",
            may_ask: true,
            limits: Limits::default(),
            cancel: &|| false,
        };
        let end = nyx_agent::run(&task, &mut tools(0, ""), &mut Failing, &mut |_| {});
        assert!(matches!(end, End::Failed(_)), "{end:?}");
    }

    #[test]
    fn only_the_clock_and_the_system_are_trusted_reads() {
        for tool in tools(7, "") {
            let outside = matches!(tool.name(), "hafiza" | "calan" | "dosya_bul" | "hava");
            if tool.class() == Class::Read {
                assert_eq!(tool.untrusted(), outside, "{}", tool.name());
            }
        }
    }

    #[test]
    fn the_answer_names_the_tools_a_task_did_without() {
        let missed = ["takvim".to_owned(), "posta".to_owned()];
        let done = || End::Done("Işığı kapattım.".into());
        assert_eq!(without(done(), &[]), done());
        assert_eq!(
            without(done(), &missed),
            End::Done("Işığı kapattım. Kullanılamadı: takvim, posta.".into())
        );
        assert_eq!(without(End::Cancelled, &missed), End::Cancelled);
    }

    #[test]
    fn the_plan_of_a_private_order_reads_no_notes() {
        let notes = |goal: &str| tools(7, goal).iter().any(|t| t.name() == "hafiza");
        assert!(notes("Bir İtalya gezisi planlar mısın?"));
        assert!(!notes("Annemin mesajlarını okur musun?"));
        assert_eq!(tools(7, "Annemin mesajları").len(), TOOLS.len() - 1);
    }

    #[test]
    fn a_slow_command_is_unfinished_not_failed() {
        const TIME: Duration = nyx_agent::BUDGET;
        let (tx, rx) = mpsc::sync_channel(1);
        // The task's last moment ends a command's own longer wait.
        assert_eq!(
            wait(&rx, STEP_WAIT, Duration::ZERO, || true),
            Err(Fault::Unfinished)
        );
        assert_eq!(
            wait(&rx, Duration::ZERO, TIME, || true),
            Err(Fault::Unfinished)
        );
        assert_eq!(
            wait(&rx, STEP_WAIT, TIME, || false),
            Err(Fault::Failed(STOPPED.into()))
        );
        tx.send(Ok("Ses %40.".into())).unwrap();
        assert_eq!(
            wait(&rx, Duration::ZERO, TIME, || true),
            Ok("Ses %40.".into())
        );
        tx.send(Err("olmadı".into())).unwrap();
        assert_eq!(
            wait(&rx, STEP_WAIT, TIME, || true),
            Err(Fault::Failed("olmadı".into()))
        );
        drop(tx);
        assert_eq!(
            wait(&rx, STEP_WAIT, TIME, || true),
            Err(Fault::Failed(STOPPED.into()))
        );
    }

    #[test]
    fn only_the_waiting_step_takes_a_thread_s_result() {
        let (tx, rx) = mpsc::sync_channel(1);
        WAIT.set(Some((STEPS.load(Ordering::Relaxed), tx)));
        let step = STEPS.load(Ordering::Relaxed);
        assert_eq!(finished(5, Ok("x".into())), Some(Ok("x".into())));
        assert_eq!(finished(step, Ok("Ses %40.".into())), None);
        assert_eq!(rx.recv(), Ok(Ok("Ses %40.".into())));
        assert_eq!(finished(step, Ok("geç".into())), Some(Ok("geç".into())));
        // `LIVE` is shared with the voice tests running alongside, so only the step is looked at.
        let (tx, rx) = mpsc::sync_channel::<Result<String, String>>(1);
        WAIT.set(Some((step, tx)));
        cancel();
        assert!(rx.recv().is_err(), "a cancel closes the waiting step");
        assert!(!live(0));
    }
}
