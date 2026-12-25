//! Kübra in the hub. The sentence said after her wake word goes through her rules, then the local
//! model and the cloud help through the same checked path; a destructive action first asks for
//! the spoken code, checked off the UI thread; then the island's sheet asks for a held
//! "Onayla", and only voice's cancel or a timeout ends it otherwise. The action runs on a thread
//! through [`Machine`], and every step goes to the audit log. She is off until a code is set.

use std::{
    cell::RefCell,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use nyx_kubra::{
    Action, Plan,
    approval::{self, Verdict},
    audit::{Audit, Step},
    code, root, rules,
    run::{self, Power, System},
    store::{Config, Lost},
};
use nyx_light::ui::{Kubra as Page, NyxState};
use slint::{Timer, TimerMode};
#[cfg(test)]
use windows::Win32::UI::Input::KeyboardAndMouse::VK_TAB;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_RETURN, VK_SPACE};

use crate::{cloud, guess, hold::Hold, island, voice};

/// How often the sheet and the countdown look at the clock and the keys.
const TICK: Duration = Duration::from_millis(50);
/// How long the spoken code is waited for.
const CODE_WAIT: Duration = Duration::from_secs(20);
/// How long one model is waited for; the cloud, the slower one, has 20 s. A job that a newer one
/// replaced before it started never answers.
const ASK_WAIT: Duration = Duration::from_secs(30);
/// How long a PowerShell script may run.
const PS_LIMIT: Duration = Duration::from_secs(15);
/// How many audit entries the settings page shows.
const LOG_LINES: usize = 40;
/// Words that cancel; voice can do nothing else while Kübra waits.
const CANCEL: &[&str] = &["iptal", "vazgec", "dur", "hayir"];

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    /// A model maps the sentence of `ticket`; `text` is kept, in memory only, while the cloud
    /// may still get it.
    Asking {
        ticket: u64,
        text: String,
        cloud_next: bool,
        since: Instant,
    },
    Code {
        plan: Plan,
        since: Instant,
    },
    Checking {
        plan: Plan,
        ticket: u64,
    },
    Sheet {
        plan: Plan,
        hold: Hold,
    },
    Countdown {
        plan: Plan,
        start: Instant,
    },
    Running,
}

impl Stage {
    fn action(&self) -> &'static str {
        match self {
            Self::Code { plan, .. }
            | Self::Checking { plan, .. }
            | Self::Sheet { plan, .. }
            | Self::Countdown { plan, .. } => plan.action.name(),
            _ => "?",
        }
    }
}

#[derive(Default)]
struct State {
    path: Option<PathBuf>,
    config: Config,
    audit: Option<Audit>,
    stage: Stage,
    ticket: u64,
    /// What the settings page should say: a save, a search or a failure.
    note: String,
    /// A code is being hashed or the root looked for.
    busy: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static TICKER: Timer = Timer::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(|s| {
        let result = f(s);
        WAITS.store(!matches!(s.stage, Stage::Idle), Ordering::Release);
        result
    })
}

/// [`wants_speech`] for the voice engine's thread.
static WAITS: AtomicBool = AtomicBool::new(false);

pub fn waits() -> bool {
    WAITS.load(Ordering::Acquire)
}

/// Reads Kübra's settings next to `prefs`; her log lives in the local app data.
pub fn start(prefs: &Path) {
    let path = prefs.with_file_name("kubra.json");
    let config = Config::load(&path);
    let note = match &config.lost {
        None => String::new(),
        Some(Lost::Broken) => "kubra.json bozuk olduğu için Kübra kapalı: kodu ve klasörü yeniden \
kaydet. Eski dosya kubra.json.bad olarak saklanır."
            .to_owned(),
        Some(Lost::Unread(why)) => {
            format!("kubra.json okunamadığı için Kübra kapalı ({why}); Nyx'i yeniden aç.")
        }
    };
    let audit = nyx_voice::local_app_data()
        .ok()
        .map(|dir| Audit::new(dir.join(r"GearTech\Nyx\log\kubra.jsonl")));
    with(|s| {
        s.path = Some(path);
        s.config = config;
        s.audit = audit;
        s.note = note;
    });
}

/// Drops whatever waits at the end; nothing runs after.
pub fn stop() {
    TICKER.with(Timer::stop);
    let stage = with(|s| std::mem::take(&mut s.stage));
    left(&stage);
}

/// Undoes what a stage being left still shows or hears: the sheet, or the listen for the code.
fn left(stage: &Stage) {
    match stage {
        Stage::Sheet { .. } | Stage::Countdown { .. } => island::sheet_closed(),
        Stage::Code { .. } => voice::end_code_listen(),
        _ => {}
    }
}

/// On, with a code set.
pub fn usable() -> bool {
    with(|s| s.config.on && s.config.code.is_some())
}

/// Something of Kübra's waits, so the next words are hers: her code, or a cancel.
pub fn wants_speech() -> bool {
    with(|s| !matches!(s.stage, Stage::Idle))
}

/// A sentence that begins with her name though no wake word brought it, as in the answer to Nyx's
/// question. The name alone may be an answer.
pub fn named(text: &str) -> bool {
    let folded = nyx_intent::fold(text);
    let mut words = folded.split_whitespace();
    words.next() == Some("kubra") && words.next().is_some()
}

/// What the voice pill says while she listens for her code.
pub fn listening_line() -> Option<&'static str> {
    with(|s| matches!(s.stage, Stage::Code { .. }).then_some("Güvenlik kodunu söyle…"))
}

fn ticket() -> u64 {
    with(|s| {
        s.ticket += 1;
        s.ticket
    })
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_secs())
}

fn log(step: Step, action: &str, detail: &str) {
    let written = with(|s| s.audit.as_ref().map(|a| a.write(step, action, detail)));
    if let Some(Err(e)) = written {
        with(|s| s.note = format!("Denetim günlüğü yazılamadı: {e}"));
    }
    crate::shell::kubra_changed();
}

fn say(state: NyxState, line: &str) {
    voice::small::secret(line);
    voice::show(state, line, true);
}

/// A sentence said after "Kübra".
pub fn request(text: &str) {
    if !usable() {
        return say(NyxState::Error, "Kübra kapalı; Ayarlar > Sistem'den aç.");
    }
    let locked = with(|s| s.config.guard.locked(unix_now(), Instant::now()));
    if let Some(left) = locked {
        log(Step::Decision, "?", "kilitli");
        let minutes = left.div_ceil(60);
        return say(NyxState::Error, &format!("Kübra kilitli: {minutes} dk."));
    }
    if island::covered_now() {
        log(Step::Decision, "?", "reddedildi: tam ekran");
        return say(NyxState::Error, "Tam ekranda Kübra çalışmaz.");
    }
    if !island::enabled() {
        log(Step::Decision, "?", "reddedildi: ada kapalı");
        return say(NyxState::Error, "Onay için dinamik adayı aç.");
    }
    if let Some(action) = rules::parse(text) {
        return proceed(action, "kural");
    }
    let (local, gpu, cloud) = voice::helpers();
    let ticket = ticket();
    let cloud_next = if local && guess::ask_kubra(text, gpu, ticket) {
        cloud.is_some()
    } else if cloud.is_some_and(|provider| cloud::ask_kubra(provider, text, ticket)) {
        false
    } else {
        return unknown(cloud.is_some() && cloud::held_back(text));
    };
    let text = if cloud_next {
        text.to_owned()
    } else {
        String::new()
    };
    with(|s| {
        s.stage = Stage::Asking {
            ticket,
            text,
            cloud_next,
            since: Instant::now(),
        }
    });
    voice::show(NyxState::Thinking, "Kübra düşünüyor…", false);
    ticking();
}

/// With `held` the sentence could have gone to the cloud but for a password in it.
fn unknown(held: bool) {
    log(Step::Request, "bilinmiyor", "");
    let line = if held {
        voice::CLOUD_SECRET
    } else {
        "Kübra bunu yapamaz."
    };
    say(NyxState::Error, line);
}

/// The sentence of `ticket` if it is still the one being asked about; the stage goes idle.
fn asked(ticket: u64) -> Option<(String, bool)> {
    with(|s| match std::mem::take(&mut s.stage) {
        Stage::Asking {
            ticket: asked,
            text,
            cloud_next,
            ..
        } if asked == ticket => Some((text, cloud_next)),
        other => {
            s.stage = other;
            None
        }
    })
}

/// The local model's answer for the sentence of `ticket`.
pub fn guessed(ticket: u64, result: Result<Option<Action>, String>) {
    let Some((text, cloud_next)) = asked(ticket) else {
        return;
    };
    if let Ok(Some(action)) = result {
        return proceed(action, "yerel model");
    }
    let (_, _, cloud) = voice::helpers();
    let provider = cloud.filter(|_| cloud_next);
    if provider.is_some_and(|provider| cloud::ask_kubra(provider, &text, ticket)) {
        with(|s| {
            s.stage = Stage::Asking {
                ticket,
                text: String::new(),
                cloud_next: false,
                since: Instant::now(),
            }
        });
        return ticking();
    }
    unknown(provider.is_some() && cloud::held_back(&text));
}

/// The cloud's answer for the sentence of `ticket`.
pub fn helped(ticket: u64, result: Result<Option<Action>, String>) {
    if asked(ticket).is_none() {
        return;
    }
    match result {
        Ok(Some(action)) => proceed(action, "bulut"),
        _ => unknown(false),
    }
}

/// Plans a mapped action: a destructive one waits for the code, any other goes to the sheet.
fn proceed(action: Action, source: &str) {
    let name = action.name();
    let root = with(|s| s.config.root.clone());
    let plan = match nyx_kubra::plan(action, root.as_deref()) {
        Ok(plan) => plan,
        Err(why) => {
            log(Step::Request, name, &format!("{source}; reddedildi: {why}"));
            return say(NyxState::Error, &why);
        }
    };
    log(Step::Request, name, &format!("{source}; {}", plan.text));
    if !plan.action.sensitive() {
        return open_sheet(plan);
    }
    with(|s| {
        s.stage = Stage::Code {
            plan,
            since: Instant::now(),
        }
    });
    if !voice::listen_code() {
        with(|s| s.stage = Stage::Idle);
        log(Step::Decision, name, "reddedildi: ses motoru çalışmıyor");
        return say(NyxState::Error, "Kodu duymak için sesli komut çalışmalı.");
    }
    voice::show(NyxState::Listening, "Güvenlik kodunu söyle…", false);
    ticking();
}

/// Words said while Kübra waits: her code when she asked for it, else only a cancel counts.
pub fn spoken(text: String) {
    let stage = with(|s| std::mem::take(&mut s.stage));
    let Stage::Code { plan, .. } = stage else {
        let cancel = is_cancel(&text);
        with(|s| s.stage = stage);
        if cancel {
            self::cancel("ses");
        }
        return;
    };
    // Nothing but a cancel is no code, and must not count as a wrong one.
    if only_cancel(&text) {
        code::wipe(text);
        with(|s| {
            s.stage = Stage::Code {
                plan,
                since: Instant::now(),
            }
        });
        return cancel("ses");
    }
    let ticket = ticket();
    let hashed = with(|s| s.config.code.clone());
    let name = plan.action.name();
    with(|s| s.stage = Stage::Checking { plan, ticket });
    voice::show(NyxState::Thinking, "Kod denetleniyor…", false);
    let Some(hashed) = hashed else {
        code::wipe(text);
        return checked(ticket, false);
    };
    // The transcript moves into the thread, which wipes it once checked.
    let spawned = thread::Builder::new()
        .name("nyx-kubra-code".into())
        .spawn(move || {
            let ok = code::verify(&text, &hashed);
            code::wipe(text);
            let _ = slint::invoke_from_event_loop(move || checked(ticket, ok));
        });
    if spawned.is_err() {
        with(|s| s.stage = Stage::Idle);
        log(Step::Decision, name, "reddedildi: kod denetlenemedi");
        say(NyxState::Error, "Kod denetlenemedi.");
    }
}

fn is_cancel(text: &str) -> bool {
    nyx_intent::fold(text)
        .split_whitespace()
        .any(|word| CANCEL.iter().any(|c| word.starts_with(c)))
}

/// Whether every word of `text` cancels: "iptal", "hayır vazgeç", "iptal et".
fn only_cancel(text: &str) -> bool {
    let folded = nyx_intent::fold(text);
    let mut words = folded
        .split_whitespace()
        .filter(|w| !["et", "lutfen"].contains(w))
        .peekable();
    words.peek().is_some() && words.all(is_cancel)
}

/// The code check of `ticket` came back.
fn checked(ticket: u64, ok: bool) {
    let plan = with(|s| match std::mem::take(&mut s.stage) {
        Stage::Checking {
            plan,
            ticket: asked,
        } if asked == ticket => Some(plan),
        other => {
            s.stage = other;
            None
        }
    });
    let Some(plan) = plan else { return };
    let name = plan.action.name();
    let now = unix_now();
    let locked = with(|s| {
        let locked = if ok {
            s.config.guard.passed();
            false
        } else {
            s.config.guard.failed(now, Instant::now())
        };
        if let Err(e) = save(s) {
            s.note = e;
        }
        locked
    });
    if ok {
        log(Step::Decision, name, "kod doğru");
        return open_sheet(plan);
    }
    if locked {
        log(Step::Decision, name, "kilitlendi: 3 yanlış kod");
        say(NyxState::Error, "Üç yanlış kod: Kübra 5 dakika kilitli.");
    } else {
        log(Step::Decision, name, "reddedildi: yanlış kod");
        say(NyxState::Error, "Kod yanlış.");
    }
}

fn open_sheet(plan: Plan) {
    let name = plan.action.name();
    if !island::sheet(&plan.text, false) {
        log(
            Step::Decision,
            name,
            "reddedildi: ada gösterilemedi ya da tam ekran",
        );
        return say(
            NyxState::Error,
            "Onay gösterilemedi; Kübra bir şey yapmadı.",
        );
    }
    with(|s| {
        s.stage = Stage::Sheet {
            plan,
            hold: Hold::new(Instant::now()),
        }
    });
    voice::show(NyxState::Idle, "", false);
    ticking();
}

fn ticking() {
    TICKER.with(|timer| {
        if !timer.running() {
            timer.start(TimerMode::Repeated, TICK, tick);
        }
    });
}

enum Next {
    Nothing,
    Unanswered,
    Show(f32, u64, i32),
    Approved,
    Deny(&'static str),
    Run,
    Stop,
}

fn tick() {
    let now = Instant::now();
    let covered = island::covered_now();
    let next = with(|s| match &mut s.stage {
        Stage::Asking { since, .. } if now.duration_since(*since) >= ASK_WAIT => Next::Unanswered,
        Stage::Asking { .. } => Next::Nothing,
        Stage::Code { since, .. } if now.duration_since(*since) >= CODE_WAIT => {
            Next::Deny("kod söylenmedi")
        }
        Stage::Code { .. } | Stage::Checking { .. } => Next::Nothing,
        Stage::Sheet { .. } | Stage::Countdown { .. } if covered => Next::Deny("tam ekran"),
        Stage::Sheet { hold, .. } => match hold.at(now) {
            Verdict::Waiting { held, left } => Next::Show(held, left, hold.focus),
            Verdict::Approved => Next::Approved,
            Verdict::TimedOut => Next::Deny("60 saniye doldu"),
        },
        Stage::Countdown { start, .. } => match approval::countdown(*start, now) {
            Some(left) => Next::Show(0.0, left, 0),
            None => Next::Run,
        },
        _ => Next::Stop,
    });
    match next {
        Next::Nothing => {}
        Next::Unanswered => {
            with(|s| s.stage = Stage::Idle);
            log(Step::Request, "bilinmiyor", "yanıt gelmedi");
            say(NyxState::Error, "Kübra yanıt alamadı, yeniden söyle.");
        }
        Next::Show(held, left, focus) => island::sheet_shows(held, left, focus),
        Next::Approved => approved(),
        Next::Deny(why) => deny(why),
        Next::Run => {
            if let Stage::Countdown { plan, .. } = with(|s| std::mem::take(&mut s.stage)) {
                execute(plan);
            }
        }
        Next::Stop => TICKER.with(Timer::stop),
    }
}

fn approved() {
    let Stage::Sheet { plan, .. } = with(|s| std::mem::take(&mut s.stage)) else {
        return;
    };
    log(Step::Decision, plan.action.name(), "onaylandı");
    if !plan.action.countdown() {
        return execute(plan);
    }
    let text = format!("{} Durdurmak için İptal, Esc ya da \"iptal\".", plan.text);
    // The countdown must be seen to be cancellable; unseen, nothing runs.
    with(|s| {
        s.stage = Stage::Countdown {
            plan,
            start: Instant::now(),
        }
    });
    if !island::sheet(&text, true) {
        return deny("geri sayım gösterilemedi");
    }
    island::sheet_shows(0.0, approval::COUNTDOWN.as_secs(), 0);
}

fn deny(why: &str) {
    let stage = with(|s| std::mem::take(&mut s.stage));
    left(&stage);
    log(
        Step::Decision,
        stage.action(),
        &format!("reddedildi: {why}"),
    );
    say(NyxState::Error, "Onay gelmedi; Kübra bir şey yapmadı.");
}

/// Cancels what Kübra waits for, by `why`: a button, a key or voice.
pub fn cancel(why: &str) {
    let stage = with(|s| std::mem::take(&mut s.stage));
    match stage {
        Stage::Idle | Stage::Running => {
            with(|s| s.stage = stage);
            return;
        }
        _ => left(&stage),
    }
    log(Step::Decision, stage.action(), &format!("iptal: {why}"));
    say(NyxState::Happy, "İptal edildi.");
}

/// A pointer went down on "Onayla".
pub fn press() {
    with(|s| {
        if let Stage::Sheet { hold, .. } = &mut s.stage {
            hold.press(Instant::now());
        }
    });
}

pub fn release() {
    with(|s| {
        if let Stage::Sheet { hold, .. } = &mut s.stage {
            hold.release();
        }
    });
}

/// Tab moves between the buttons; Enter or Space on "İptal" cancels, held on "Onayla" holds.
pub fn key(key: u16) {
    let cancel = with(|s| match &mut s.stage {
        Stage::Sheet { hold, .. } => hold.key(key, Instant::now()),
        Stage::Countdown { .. } => key == VK_RETURN.0 || key == VK_SPACE.0,
        _ => false,
    });
    if cancel {
        self::cancel("klavye");
    }
}

fn execute(plan: Plan) {
    island::sheet_closed();
    let name = plan.action.name();
    if let Err(why) = crate::gate::pass(name) {
        return finished(name, Err(why));
    }
    let root = with(|s| {
        s.stage = Stage::Running;
        s.config.root.clone()
    });
    voice::show(NyxState::Thinking, "Kübra çalışıyor…", false);
    let spawned = thread::Builder::new()
        .name("nyx-kubra-run".into())
        .spawn(move || {
            let result = run::execute(&plan, root.as_deref(), &Machine);
            let _ = slint::invoke_from_event_loop(move || finished(name, result));
        });
    if spawned.is_err() {
        finished(name, Err("iş parçacığı başlatılamadı".into()));
    }
}

fn finished(name: &'static str, result: Result<String, String>) {
    with(|s| s.stage = Stage::Idle);
    match result {
        Ok(text) => {
            log(Step::Result, name, &text);
            say(NyxState::Happy, &text);
        }
        Err(why) => {
            log(Step::Result, name, &format!("hata: {why}"));
            say(NyxState::Error, &why);
        }
    }
}

/// The real machine.
struct Machine;

impl System for Machine {
    fn power(&self, power: Power) -> Result<(), String> {
        run::power(power)
    }

    fn powershell(&self, mut command: Command) -> Result<String, String> {
        let output = cloud::run(&mut command, None, PS_LIMIT, || false)?;
        if output.ok {
            return Ok(output.out);
        }
        let first = output
            .err
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        Err(format!(
            "PowerShell: {}",
            first.chars().take(120).collect::<String>()
        ))
    }

    fn open(&self, path: &Path) -> Result<(), String> {
        let windows = run::system_dir()
            .parent()
            .map_or_else(|| PathBuf::from(r"C:\Windows"), Path::to_owned);
        explorer_command(&windows.join("explorer.exe"), path)
            .spawn()
            .map(drop)
            .map_err(|e| e.to_string())
    }

    fn start(&self, path: &Path, dir: &Path) -> Result<(), String> {
        Command::new(path)
            .current_dir(dir)
            .spawn()
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

/// As in [`crate::paths`]: Explorer splits an unquoted argument at commas, which Rust leaves
/// unquoted; a Windows path never holds a quote, so quoting it is safe.
fn explorer_command(explorer: &Path, path: &Path) -> Command {
    let mut command = Command::new(explorer);
    let mut quoted = std::ffi::OsString::from("\"");
    quoted.push(path);
    quoted.push("\"");
    command.raw_arg(quoted);
    command
}

fn save(s: &State) -> Result<(), String> {
    let Some(path) = &s.path else { return Ok(()) };
    s.config
        .save(path)
        .map_err(|e| format!("Kübra ayarı kaydedilemedi: {e}"))
}

/// Fills the settings page and hands its buttons to Kübra.
pub fn bind(page: &Page) {
    fill(page);
    page.on_set_on(set_on);
    page.on_set_code(|text| set_code(text.as_str().to_owned()));
    page.on_set_root(|text| set_root(&text));
    page.on_find_root(find_root);
    page.on_clear_log(clear_log);
}

pub fn fill(page: &Page) {
    let (on, has_code, status, root, note, busy) = with(|s| {
        let has_code = s.config.code.is_some();
        let mut status = match (has_code, s.config.guard.locked(unix_now(), Instant::now())) {
            (_, Some(left)) => format!("Kilitli, {} dk daha.", left.div_ceil(60)),
            (true, None) => "Güvenlik kodu kayıtlı.".to_owned(),
            (false, None) => "Güvenlik kodu yok.".to_owned(),
        };
        status.push_str(if s.config.on {
            " Kübra açık."
        } else {
            " Kübra kapalı."
        });
        let root = s
            .config
            .root
            .as_ref()
            .map_or_else(String::new, |r| r.display().to_string());
        (s.config.on, has_code, status, root, s.note.clone(), s.busy)
    });
    let log = with(|s| s.audit.as_ref().map(|a| a.recent(LOG_LINES)))
        .unwrap_or_default()
        .iter()
        .map(|entry| entry.line())
        .collect::<Vec<_>>()
        .join("\n");
    page.set_on(on);
    page.set_has_code(has_code);
    page.set_status(status.into());
    page.set_root(root.into());
    page.set_note(note.into());
    page.set_busy(busy);
    page.set_log(log.into());
}

fn changed(note: impl Into<String>) {
    with(|s| s.note = note.into());
    crate::shell::kubra_changed();
}

fn set_on(on: bool) {
    let refused = on && with(|s| s.config.code.is_none());
    let result = with(|s| {
        s.config.on = on && !refused;
        save(s)
    });
    if refused {
        let why = "Kübra'yı açmak için önce bir güvenlik kodu kaydet.";
        return changed(result.err().unwrap_or_else(|| why.into()));
    }
    log(Step::Result, if on { "kubra.on" } else { "kubra.off" }, "");
    changed(result.err().unwrap_or_default());
}

/// Hashes a typed code off the UI thread and keeps only the hash; the text is wiped after.
fn set_code(text: String) {
    if with(|s| std::mem::replace(&mut s.busy, true)) {
        return code::wipe(text);
    }
    crate::shell::kubra_changed();
    let spawned = thread::Builder::new()
        .name("nyx-kubra-hash".into())
        .spawn(move || {
            let hashed = code::hash(&text, code::ROUNDS);
            code::wipe(text);
            let _ = slint::invoke_from_event_loop(move || code_hashed(hashed));
        });
    if spawned.is_err() {
        with(|s| s.busy = false);
        changed("Kod kaydedilemedi.");
    }
}

fn code_hashed(hashed: Result<code::Hashed, String>) {
    let note = with(|s| {
        s.busy = false;
        let hashed = match hashed {
            Ok(hashed) => hashed,
            Err(why) => return why,
        };
        s.config.code = Some(hashed);
        s.config.guard = code::Guard::default();
        save(s)
            .err()
            .unwrap_or_else(|| "Güvenlik kodu kaydedildi.".into())
    });
    log(Step::Result, "code.set", "");
    changed(note);
}

fn set_root(text: &str) {
    let text = text.trim();
    let root = if text.is_empty() {
        None
    } else {
        // Kept as its real path, so a junction swapped in later cannot move the root.
        match root::real_root(Path::new(text)).and_then(|real| root::plain(&real)) {
            Ok(plain) => Some(plain),
            Err(why) => return changed(why),
        }
    };
    let result = with(|s| {
        s.config.root = root;
        save(s)
    });
    let shown = with(|s| s.config.root.as_ref().map(|r| r.display().to_string()));
    log(Step::Result, "root.set", shown.as_deref().unwrap_or(""));
    changed(
        result
            .err()
            .unwrap_or_else(|| "Kök klasör kaydedildi.".into()),
    );
}

fn find_root() {
    if with(|s| std::mem::replace(&mut s.busy, true)) {
        return;
    }
    crate::shell::kubra_changed();
    let spawned = thread::Builder::new()
        .name("nyx-kubra-find".into())
        .spawn(|| {
            let found = root::locate();
            let _ = slint::invoke_from_event_loop(move || {
                with(|s| s.busy = false);
                match found {
                    Some(path) => set_root(&path.to_string_lossy()),
                    None => changed("Lutheus Manage klasörü bulunamadı; yolu elle yaz."),
                }
            });
        });
    if spawned.is_err() {
        with(|s| s.busy = false);
        changed("Arama başlatılamadı.");
    }
}

/// Clears the log, leaving one entry that says it was cleared, so a wipe is never silent.
/// shortcut: clearing asks for no code or hold; gate it behind the sheet if the log must survive
/// someone at the keyboard.
fn clear_log() {
    let result = with(|s| s.audit.as_ref().map(Audit::clear));
    if let Some(Err(e)) = result {
        return changed(format!("Günlük silinemedi: {e}"));
    }
    log(Step::Result, "log.cleared", "");
    changed("Günlük temizlendi.");
}

/// Turns Kübra on with the code "4721", or off, for tests elsewhere in the hub.
#[cfg(test)]
pub fn enable_for_test(on: bool) {
    with(|s| {
        *s = State::default();
        s.config.on = on;
        s.config.code = on.then(|| code::hash("4721", 1_000).unwrap());
    });
}

/// Kübra about to do `action`, for tests elsewhere in the hub.
#[cfg(test)]
pub fn count_down_for_test(action: Action) {
    let plan = nyx_kubra::plan(action, None).unwrap();
    with(|s| {
        s.stage = Stage::Countdown {
            plan,
            start: Instant::now(),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reset() {
        with(|s| *s = State::default());
    }

    #[test]
    fn kubra_is_off_until_a_code_is_set() {
        reset();
        assert!(!usable());
        with(|s| s.config.on = true);
        assert!(!usable(), "on without a code");
        let log = std::env::temp_dir().join(format!("nyx-kubra-on-{}.jsonl", std::process::id()));
        with(|s| s.audit = Some(Audit::new(log.clone())));
        set_on(true);
        assert!(!with(|s| s.config.on), "the switch needs a code");
        assert!(with(|s| s.note.contains("güvenlik kodu")), "and says so");
        assert!(!log.exists(), "nothing was turned on, so nothing is logged");
        reset();
    }

    #[test]
    fn a_broken_settings_file_leaves_kubra_off_and_says_so() {
        let dir = std::env::temp_dir().join(format!("nyx-kubra-broken-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("kubra.json"), r#"{"on": true, "code": {"#).unwrap();
        start(&dir.join("hub.json"));
        assert!(!usable());
        assert!(with(|s| s.note.contains("kubra.json.bad")));
        reset();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sentence_no_model_answers_ends_after_the_wait() {
        reset();
        let asking = |since| Stage::Asking {
            ticket: 7,
            text: String::new(),
            cloud_next: false,
            since,
        };
        with(|s| s.stage = asking(Instant::now()));
        tick();
        assert!(wants_speech(), "still waiting");
        with(|s| s.stage = asking(Instant::now() - ASK_WAIT));
        tick();
        assert!(!wants_speech(), "given up");
        helped(7, Ok(Some(Action::Lock)));
        assert!(!wants_speech(), "a late answer runs nothing");
        reset();
    }

    #[test]
    fn explorer_gets_one_quoted_path() {
        let command = explorer_command(Path::new("explorer.exe"), Path::new(r"C:\a, b\c,d"));
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args, [r#""C:\a, b\c,d""#]);
    }

    #[test]
    fn only_cancel_words_reach_a_waiting_sheet() {
        assert!(is_cancel("iptal"));
        assert!(is_cancel("Vazgeç!"));
        assert!(is_cancel("dur dur"));
        assert!(!is_cancel("onayla"));
        assert!(!is_cancel("evet bilgisayarı kapat onaylıyorum"));
        reset();
        let plan = nyx_kubra::plan(Action::Lock, None).unwrap();
        with(|s| {
            s.stage = Stage::Sheet {
                plan,
                hold: Hold::new(Instant::now()),
            }
        });
        assert!(wants_speech());
        spoken("onayla evet".into());
        assert!(
            with(|s| matches!(s.stage, Stage::Sheet { .. })),
            "voice never approves"
        );
        key(VK_RETURN.0);
        assert!(
            with(|s| matches!(s.stage, Stage::Idle)),
            "Enter on İptal cancels"
        );
        reset();
    }

    #[test]
    fn the_keyboard_holds_only_on_onayla() {
        reset();
        let plan = nyx_kubra::plan(Action::Lock, None).unwrap();
        with(|s| {
            s.stage = Stage::Sheet {
                plan,
                hold: Hold::new(Instant::now()),
            }
        });
        // The user's own keys, as the hooks would see them.
        // Tab is let go before the sheet hears of it, as in a quick tap.
        crate::hold::note_key(VK_TAB.0, true, false);
        crate::hold::note_key(VK_TAB.0, false, false);
        crate::hold::note_key(VK_SPACE.0, true, false);
        key(VK_TAB.0);
        key(VK_SPACE.0);
        let holding = with(|s| match &s.stage {
            Stage::Sheet { hold, .. } => (hold.focus, hold.key),
            _ => (-1, None),
        });
        assert_eq!(holding, (1, Some(VK_SPACE.0)));
        release();
        assert!(with(
            |s| matches!(&s.stage, Stage::Sheet { hold, .. } if hold.key.is_none())
        ));
        reset();
    }

    #[test]
    fn leaving_the_code_stage_keeps_later_words_from_kubra() {
        reset();
        let plan = nyx_kubra::plan(Action::Lock, None).unwrap();
        with(|s| {
            s.stage = Stage::Code {
                plan,
                since: Instant::now() - CODE_WAIT,
            }
        });
        tick();
        assert!(!wants_speech(), "denied after the wait");
        reset();
    }

    #[test]
    fn a_sentence_without_the_island_runs_nothing() {
        reset();
        with(|s| {
            s.config.on = true;
            s.config.code = Some(code::hash("4721", 1_000).unwrap());
        });
        request("ekranı kilitle");
        assert!(with(|s| matches!(s.stage, Stage::Idle)));
        reset();
    }
}
