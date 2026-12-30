//! Coding agents ask through the island: a permission request on the approval sheet, where only
//! a held "Onayla" of the user's own allows, and a question as its options, where only the
//! user's own click picks. Whatever else happens, nothing is decided and the agent asks in its
//! own terminal. Requests that come meanwhile wait their turn, each no longer than its own time.
//! See [`nyx_bridge`].

use std::{
    cell::{Cell, RefCell},
    fs,
    io::Write,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use nyx_bridge::{
    agent,
    hook::{self, Question, Request},
    limits::{self, Asked, Provider},
    pages::Pages,
    queue::Queue,
    remote,
    sessions::{self, News, Sessions},
    setup::{self, Link},
    wire,
};
use nyx_kubra::approval::Verdict;
use serde_json::Value;
use slint::{Timer, TimerMode};

use crate::{
    bar, cloud, hold,
    hold::Hold,
    island::{self, clock},
    kubra, mcp, screen, settings, voice, watch,
};

const TICK: Duration = Duration::from_millis(50);
/// The most a request waits, all its sheets together; shorter than the hook's own wait.
const WAIT: Duration = Duration::from_secs(115);
/// A new sheet takes no click this long: one already on its way, or the second of a double
/// click, was not meant for it. Longer than Windows' double-click time.
const ARM: Duration = Duration::from_millis(700);
/// How long a question waits on the island: its terminal asks nothing meanwhile.
const QUESTION: Duration = Duration::from_secs(20);
const CALL_WAIT: Duration = Duration::from_secs(120);
/// How long an asked quota is believed before the CLIs are asked again, and the least between two
/// asks the user wants.
const QUOTA_EVERY: Duration = Duration::from_secs(5 * 60);
const QUOTA_AGAIN: Duration = Duration::from_secs(20);
/// How long Claude Code's settings are taken to be as last read.
const LINK_EVERY: Duration = Duration::from_secs(5);
/// How often a quota that only got older is written again.
const SAVE_EVERY: Duration = Duration::from_secs(60);
/// The most lines of a permission request; a longer one is read in the terminal.
const MAX_LINES: usize = 400;
/// Lines of a question above its options, as `island.slint` lays them out.
const QUESTION_LINES: usize = 2;

type Answer = SyncSender<Option<Value>>;

/// A request on its way to the sheet.
struct Waiting {
    project: String,
    input: Value,
    request: Request,
    /// The caller no longer waits.
    gone: Arc<AtomicBool>,
    answer: Answer,
    /// When the request came.
    came: Instant,
}

/// The request on the sheet.
struct Asking {
    of: Waiting,
    /// The options picked for each question answered so far, and for the one on show.
    picks: Vec<Vec<usize>>,
    picking: Vec<usize>,
    /// A permission request's text.
    pages: Pages,
    hold: Hold,
    /// When the sheet on show came up.
    shown: Instant,
    /// When the user last did something on it.
    touched: Instant,
    folded: bool,
    /// The option the user's own press went down on.
    armed: Option<i32>,
}

thread_local! {
    static ASKING: RefCell<Option<Asking>> = const { RefCell::new(None) };
    static QUEUE: RefCell<Queue<Waiting>> = const { RefCell::new(Queue::new()) };
    static TICKER: Timer = Timer::default();
    /// When the CLIs were last asked for the quota.
    static ASKED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Where the quotas are kept; not set in a test.
static QUOTA_FILE: OnceLock<PathBuf> = OnceLock::new();
static SESSIONS: std::sync::LazyLock<Arc<Mutex<Sessions>>> = std::sync::LazyLock::new(Arc::default);

/// Run as an agent's hook or status line when the arguments say so, and exit. Such a run is no
/// second Nyx: it asks the running one, and prints nothing unless that one decided.
pub fn child(mut args: impl Iterator<Item = std::ffi::OsString>) {
    let Some(arg) = args.next() else { return };
    let status = match arg.to_str() {
        Some(setup::HOOK_ARG) => false,
        Some(setup::STATUS_ARG) => true,
        _ => return,
    };
    let raw = hook::read(std::io::stdin()).unwrap_or_default();
    let input: Value = serde_json::from_slice(&raw).unwrap_or_default();
    let dir = settings::app_folder("Nyx").ok();
    // Another agent's hook names it and the event; Claude Code's says neither.
    let other = args.next().filter(|_| !status).map(|id| {
        let agent = id.to_str().and_then(agent::find);
        (agent, args.next())
    });
    let slim = match &other {
        None => hook::slim(&input),
        Some((agent, event)) => agent
            .zip(event.as_ref().and_then(|e| e.to_str()))
            .and_then(|(agent, event)| hook::slim(&agent.normalize(event, &input)?)),
    };
    let sent = dir.zip(slim.as_ref());
    let line = if status {
        // Only told: the line is made here, so no reply is waited for.
        if let Some((dir, slim)) = sent {
            wire::tell(&dir, slim);
        }
        let own = setup::settings_path().and_then(|path| setup::own_status_line(&path, &raw));
        let used = sessions::quota_line(sessions::quota(&input), 0);
        let used = if used.is_empty() {
            used
        } else {
            format!("kullanılan {used}")
        };
        Some(status_line(own, &used))
    } else {
        sent.and_then(|(dir, slim)| {
            // Nothing but a request is ever answered.
            if hook::request(slim).is_none() {
                wire::tell(&dir, slim);
                return None;
            }
            wire::call(&dir, slim, CALL_WAIT).map(|v| v.to_string())
        })
        .or_else(|| Some(other?.0?.silent?.to_owned()))
    };
    if let Some(line) = line {
        // Nothing to do when the agent stopped listening.
        let _ = writeln!(std::io::stdout(), "{line}");
    }
    std::process::exit(0);
}

/// The status line: the user's `own` as it is, and the quota on a line of its own.
fn status_line(own: Option<String>, quota: &str) -> String {
    match own {
        Some(own) if quota.is_empty() => own,
        Some(own) => format!("{own}\nNyx {quota}"),
        None => format!("Nyx {quota}"),
    }
}

impl Waiting {
    fn question(&self) -> bool {
        matches!(self.request, Request::Questions(_))
    }

    /// Until when it may wait for its turn.
    fn until(&self) -> Instant {
        self.came + if self.question() { QUESTION } else { WAIT }
    }

    fn gone(&self) -> bool {
        self.gone.load(Ordering::SeqCst)
    }
}

impl Asking {
    fn new(of: Waiting) -> Self {
        let now = Instant::now();
        let text = match &of.request {
            Request::Permission { tool, detail } => permission_text(&of.project, tool, detail),
            Request::Questions(_) => None,
        };
        Self {
            of,
            picks: Vec::new(),
            picking: Vec::new(),
            pages: Pages::new(&text.unwrap_or_default()),
            hold: Hold::new(now),
            shown: now,
            touched: now,
            folded: false,
            armed: None,
        }
    }

    fn takes_clicks(&self) -> bool {
        !self.folded && self.shown.elapsed() >= ARM
    }

    /// Whether "Onayla" may be held: all of the text was on show.
    fn holds(&self) -> bool {
        self.takes_clicks() && !self.of.question() && self.pages.read()
    }

    /// The question on show.
    fn asked(&self) -> Option<&Question> {
        match &self.of.request {
            Request::Questions(list) => list.get(self.picks.len()),
            Request::Permission { .. } => None,
        }
    }

    /// What the sheet shows, with `more` requests waiting behind it.
    fn look(&self, more: usize) -> Option<island::AgentSheet> {
        // The machine is the one whose key was proved, not one the request names.
        let session = self.of.input["session_id"].as_str().unwrap_or_default();
        let mut title = match (remote::machine(session), self.of.question()) {
            (Some(machine), true) => format!("UZAK {machine} · SORU"),
            (Some(machine), false) => format!("UZAK {machine} · ONAY"),
            (None, true) => format!("AJAN · SORU · {}", self.of.project),
            (None, false) => "AJAN · ONAY".to_owned(),
        };
        if let Some(place) = self.pages.place() {
            title = format!("{title} · {place}");
        }
        if more > 0 {
            title = format!("{title} · +{more} sırada");
        }
        if !self.of.question() {
            return Some(island::AgentSheet {
                title,
                text: self.pages.shown(),
                scrolls: self.pages.scrolls(),
                unread: !self.pages.read(),
                options: Vec::new(),
                multi: false,
            });
        }
        let question = self.asked()?;
        let (text, mut options) = question_text(question)?;
        if question.multi {
            for (i, option) in options.iter_mut().enumerate() {
                let mark = if self.picking.contains(&i) { "x" } else { " " };
                *option = format!("[{mark}] {option}");
            }
        }
        Some(island::AgentSheet {
            title,
            text,
            scrolls: false,
            unread: false,
            options,
            multi: question.multi,
        })
    }
}

/// Whether the user is at something of Nyx's that a sheet would push aside.
fn busy() -> bool {
    voice::busy() || bar::in_use() || screen::running() || kubra::waits()
}

/// The user or another asker comes first: the sheet goes and the agents, those in line too, ask
/// in their terminals.
pub fn yield_sheet() {
    QUEUE.with_borrow_mut(Queue::clear);
    close(None);
}

/// Opens the endpoint for this run; without it the agents ask in their terminals.
pub fn start() {
    if cfg!(test) {
        return;
    }
    let Ok(dir) = settings::app_folder("Nyx") else {
        return;
    };
    let file = dir.join("quota.json");
    match fs::read_to_string(&file) {
        Ok(text) => {
            if let Err(e) = known().restore(&text, limits::now()) {
                // Only a copy of what is told again soon, so the next one takes its place.
                eprintln!("quota: {} is not readable: {e}", file.display());
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("quota: {} is not readable: {e}", file.display()),
    }
    let _ = QUOTA_FILE.set(file);
    let _ = wire::serve(&dir, hear);
}

/// Takes in a hook's `input` and, when it asks something, waits for the user's answer.
pub(crate) fn hear(input: Value, caller: &wire::Caller) -> Option<Value> {
    let (changed, news) = {
        let mut known = known();
        let changed = known.hear_at(&input, limits::now());
        (changed, known.news.take())
    };
    if changed {
        let _ = slint::invoke_from_event_loop(changed_quota);
    }
    if let Some(news) = news {
        let _ = slint::invoke_from_event_loop(move || tell(&news));
    }
    if let Some(id) = moved_on(&input).map(str::to_owned) {
        let _ = slint::invoke_from_event_loop(move || leave(|of| of == id));
    }
    if input.get("rate_limits").is_some() {
        save(false);
    }
    put(input, caller)
}

/// Puts what `input` asks to the user and waits for the answer; `None` when there is none.
pub(crate) fn put(input: Value, caller: &wire::Caller) -> Option<Value> {
    let request = hook::request(&input)?;
    let gone = Arc::new(AtomicBool::new(false));
    let (answer, answers) = mpsc::sync_channel(1);
    let asked = gone.clone();
    slint::invoke_from_event_loop(move || open(input, request, asked, answer)).ok()?;
    let started = Instant::now();
    loop {
        match answers.recv_timeout(TICK) {
            Ok(out) => return out,
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => {
                if caller.gone() || started.elapsed() >= WAIT {
                    gone.store(true, Ordering::SeqCst);
                    return None;
                }
            }
        }
    }
}

/// Another machine is let in no more, or none when `machine` names none: its sessions and what
/// it asks go, undecided.
pub(crate) fn drop_remote(machine: Option<&str>) {
    let of = |id: &str| remote::machine(id).is_some_and(|m| machine.is_none_or(|name| name == m));
    known().list.retain(|s| !of(&s.id));
    leave(of);
    changed_quota();
}

pub fn stop() {
    yield_sheet();
    save(true);
    if let Ok(dir) = settings::app_folder("Nyx") {
        wire::stop(&dir);
    }
}

/// The open agent sessions of this computer, the newest heard of last.
pub(crate) fn sessions() -> Vec<sessions::Session> {
    let mut list = known().list.clone();
    list.retain(|s| remote::machine(&s.id).is_none());
    list
}

fn known() -> MutexGuard<'static, Sessions> {
    SESSIONS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The sessions, Claude's two windows, and every provider's quota in words.
pub(crate) fn snapshot() -> (Vec<sessions::Session>, sessions::Quota, Vec<limits::Card>) {
    let (link, now) = (link(), limits::now());
    let mut known = known();
    known.drop_over(now);
    let cards = limits::cards(&known, link, now);
    (known.list.clone(), known.quota, cards)
}

/// How Nyx stands in Claude Code's settings, read again only once in a while.
pub(crate) fn link() -> Link {
    static LINK: Mutex<Option<(Instant, Link)>> = Mutex::new(None);
    let mut last = LINK.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, link)) = *last
        && at.elapsed() < LINK_EVERY
    {
        return link;
    }
    let link = setup::settings_path().map_or(Link::Off, |path| setup::link(&path));
    *last = Some((Instant::now(), link));
    link
}

/// Asks the installed CLIs what is left, each on a thread of its own, unless they were asked a
/// moment ago; `again` when the user wants it now. Runs on the UI thread.
pub(crate) fn ask_quota(again: bool) {
    let every = if again { QUOTA_AGAIN } else { QUOTA_EVERY };
    if ASKED.get().is_some_and(|at| at.elapsed() < every) || crate::gate::pass("quota").is_err() {
        return;
    }
    ASKED.set(Some(Instant::now()));
    for provider in Provider::ALL {
        known().note(provider, Asked::Asking);
        let spawned = thread::Builder::new()
            .name("nyx-quota".into())
            .spawn(move || {
                ask(provider);
                let _ = slint::invoke_from_event_loop(changed_quota);
            });
        if let Err(e) = spawned {
            known().note(provider, Asked::Failed(e.to_string()));
        }
    }
    changed_quota();
}

fn ask(provider: Provider) {
    let said = cloud::quota(match provider {
        Provider::Claude => cloud::Provider::Claude,
        Provider::Agy => cloud::Provider::Agy,
    });
    let now = limits::now();
    let asked = match said {
        None => Asked::Missing,
        Some(Err(why)) => Asked::Failed(why),
        Some(Ok(out)) => {
            let told = match provider {
                Provider::Claude => limits::claude(&out),
                Provider::Agy => limits::agy(&out, now),
            };
            // Without one, what the status line told stays.
            match told {
                Some(told) => {
                    known().told(provider, told, now);
                    save(true);
                    Asked::Told
                }
                None => Asked::Nothing,
            }
        }
    };
    known().note(provider, asked);
}

/// Writes what is known of the quotas when it is not what the file holds; what only got older
/// waits for a while, unless `now`.
fn save(now: bool) {
    static SAVED: Mutex<(Option<Instant>, String)> = Mutex::new((None, String::new()));
    let Some(file) = QUOTA_FILE.get() else { return };
    // Held until it is written, so an older state never lands on a newer one.
    let mut saved = SAVED.lock().unwrap_or_else(PoisonError::into_inner);
    if !now && saved.0.is_some_and(|at| at.elapsed() < SAVE_EVERY) {
        return;
    }
    let text = known().saved();
    if text == saved.1 {
        return;
    }
    let new = file.with_extension("tmp");
    match fs::write(&new, &text).and_then(|()| fs::rename(&new, file)) {
        Ok(()) => *saved = (Some(Instant::now()), text),
        Err(e) => eprintln!("quota: {} is not written: {e}", file.display()),
    }
}

/// The quota or the sessions changed; whatever shows them follows.
fn changed_quota() {
    island::agents_changed();
    nyx_bridge::window::changed(&SESSIONS);
    crate::usage::limits_changed();
}

/// The "Ajanlar" window.
pub fn show() {
    if let Err(e) = nyx_bridge::window::show(&SESSIONS, ask_quota) {
        nyx_light::win::error_box(&format!("Ajanlar penceresi açılamadı: {e}"));
    }
}

/// A command with its real line breaks marked, apart from those the sheet makes; `None` when it
/// is too long to be read on the sheet.
fn permission_text(project: &str, tool: &str, detail: &str) -> Option<String> {
    let detail = detail.replace('\t', "    ").replace('\n', " ⏎\n");
    let text = mcp::wrap(&format!("{project} · {tool}\n{detail}"));
    (text.split('\n').count() <= MAX_LINES).then_some(text)
}

/// The question and one line per option, or `None` when the sheet cannot show them whole.
fn question_text(question: &Question) -> Option<(String, Vec<String>)> {
    let fits = |text: &str, lines| mcp::lay_out(text).filter(|t| t.lines().count() <= lines);
    let text = fits(&question.text, QUESTION_LINES)?;
    let options = question
        .options
        .iter()
        .map(|(label, about)| {
            // A label is what gets answered, so it is never cut; its description may be.
            fits(label, 1)?;
            Some(if about.is_empty() {
                label.clone()
            } else {
                format!("{label} — {}", about.replace(['\n', '\t'], " "))
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some((text, options))
}

/// Whether every sheet of `request` can be shown whole, so none is left halfway.
fn fits(project: &str, request: &Request) -> bool {
    match request {
        Request::Permission { tool, detail } => permission_text(project, tool, detail).is_some(),
        Request::Questions(list) => list.iter().all(|q| question_text(q).is_some()),
    }
}

fn open(input: Value, request: Request, gone: Arc<AtomicBool>, answer: Answer) {
    let text = |key: &str| input[key].as_str().unwrap_or_default();
    let project = agent::label(text("session_id"), sessions::project(text("cwd")));
    // A dropped `answer` leaves the request to its terminal.
    if remote::machine(text("session_id")).is_some_and(|m| !crate::remote::admits(m)) {
        return;
    }
    if !fits(&project, &request) {
        return;
    }
    let waiting = Waiting {
        project,
        input,
        request,
        gone,
        answer,
        came: Instant::now(),
    };
    if ASKING.with_borrow(Option::is_some) {
        QUEUE.with_borrow_mut(|queue| queue.push(waiting.until(), waiting));
        shows();
    } else if !busy() {
        put_up(waiting);
    }
}

/// The island tells for a moment that a turn ended, unless the user wants no warnings now.
fn tell(news: &News) {
    let alerts = watch::alerts();
    if alerts.on && !alerts.hushed(clock::now().hour) {
        let project = agent::label(&news.id, sessions::project(&news.cwd));
        island::agent_news(&project, news.failed);
    }
}

/// The session whose turn `input` starts or ends: what it asked before is settled. A tool's end
/// says nothing, as another of the same turn may still wait.
fn moved_on(input: &Value) -> Option<&str> {
    let event = input["hook_event_name"].as_str()?;
    matches!(
        event,
        "UserPromptSubmit" | "Stop" | "StopFailure" | "Interrupt" | "SessionEnd"
    )
    .then(|| input["session_id"].as_str())?
}

/// Takes down what the sessions `whose` ids are meant asked; nothing is decided.
fn leave(whose: impl Fn(&str) -> bool) {
    let of = |waiting: &Waiting| waiting.input["session_id"].as_str().is_some_and(&whose);
    QUEUE.with_borrow_mut(|queue| queue.expire(Instant::now(), of));
    if ASKING.with_borrow(|a| a.as_ref().is_some_and(|a| of(&a.of))) {
        finish(None);
    } else {
        shows();
    }
}

/// Puts `waiting` on the sheet; dropped when it cannot show.
fn put_up(waiting: Waiting) -> bool {
    if !island::agent_sheet() {
        return false;
    }
    ASKING.set(Some(Asking::new(waiting)));
    shows();
    TICKER.with(|timer| timer.start(TimerMode::Repeated, TICK, tick));
    true
}

/// Fills the sheet with where the request on it stands.
fn shows() {
    let more = QUEUE.with_borrow(Queue::len);
    if let Some(look) = ASKING.with_borrow(|a| a.as_ref().and_then(|a| a.look(more))) {
        island::agent_shows(look);
    }
}

/// Drops those in line that no longer wait.
fn expire() {
    let fewer = QUEUE.with_borrow_mut(|queue| {
        let were = queue.len();
        queue.expire(Instant::now(), Waiting::gone);
        queue.len() < were
    });
    if fewer {
        shows();
    }
}

fn tick() {
    let now = Instant::now();
    expire();
    let covered = island::covered_now();
    let next = ASKING.with_borrow_mut(|asking| {
        asking.as_mut().map(|a| {
            let left = if a.of.question() {
                QUESTION.saturating_sub(a.touched.elapsed())
            } else {
                WAIT.saturating_sub(a.of.came.elapsed())
            };
            (a.of.gone(), a.hold.at(now), left)
        })
    });
    match next {
        None => TICKER.with(Timer::stop),
        Some(_) if covered => yield_sheet(),
        Some((true, ..) | (.., Duration::ZERO) | (_, Verdict::TimedOut, _)) => finish(None),
        // No button has the keyboard's mark, as the sheet takes no key.
        Some((_, Verdict::Waiting { held, left }, own)) => {
            island::sheet_shows(held, left.min(own.as_secs_f32().ceil() as u64), -1);
        }
        Some((_, Verdict::Approved, _)) => finish(Some(hook::decision(true))),
    }
}

/// Takes the sheet down and answers; `None` leaves it to the terminal.
fn close(out: Option<Value>) {
    let Some(asking) = ASKING.take() else { return };
    TICKER.with(Timer::stop);
    island::sheet_closed();
    // Fails only when the caller no longer waits.
    let _ = asking.of.answer.try_send(out);
}

/// [`close`]s the sheet and puts the next in line on it. The next starts afresh: whatever was
/// held or pressed was for the one before.
fn finish(out: Option<Value>) {
    close(out);
    expire();
    if let Some(next) = QUEUE.with_borrow_mut(Queue::pop)
        && (busy() || !put_up(next))
    {
        QUEUE.with_borrow_mut(Queue::clear);
    }
}

/// Folds the sheet, which answers nothing and stops no clock, or opens it again.
pub fn fold(folded: bool) {
    let changed = ASKING.with_borrow_mut(|asking| {
        asking.as_mut().is_some_and(|a| {
            let changed = a.folded != folded;
            a.hold.release();
            a.armed = None;
            a.folded = folded;
            // The click that opened it is not for what it shows.
            a.shown = Instant::now();
            changed
        })
    });
    if changed {
        island::agent_folds(folded);
    }
}

/// Moves a long text by `lines`, down when positive.
pub fn scroll(lines: i32) {
    ASKING.with_borrow_mut(|asking| {
        if let Some(a) = asking.as_mut().filter(|a| !a.folded && a.pages.scrolls()) {
            a.pages.scroll(lines);
        }
    });
    shows();
}

/// "İptal" on a permission request says no; a new display only puts the sheets away.
pub fn cancel(why: &str) {
    let Some((question, armed)) =
        ASKING.with_borrow(|a| a.as_ref().map(|a| (a.of.question(), a.takes_clicks())))
    else {
        return;
    };
    if why != "İptal" {
        return yield_sheet();
    }
    if armed {
        finish((!question).then(|| hook::decision(false)));
    }
}

pub fn press() {
    ASKING.with_borrow_mut(|asking| {
        if let Some(a) = asking.as_mut().filter(|a| a.holds()) {
            a.hold.press(Instant::now());
        }
    });
}

pub fn release() {
    with_hold(Hold::release);
}

/// The button went down on option `row`; only the user's own click on a sheet that has been
/// up a while counts.
pub fn arm(row: i32) {
    let real = hold::clicked();
    ASKING.with_borrow_mut(|asking| {
        if let Some(a) = asking {
            a.armed = (real && a.takes_clicks()).then_some(row);
        }
    });
}

/// The button was let go on option `row`: picked if it also went down there.
pub fn pick(row: i32) {
    let armed = ASKING.with_borrow_mut(|asking| asking.as_mut().and_then(|a| a.armed.take()));
    if armed == Some(row) {
        picked(row);
    }
}

/// Takes option `row` of the question on show; where several may be picked it only marks it, and
/// the row after the last sends those marked.
fn picked(row: i32) {
    let done = ASKING.with_borrow_mut(|asking| {
        let a = asking.as_mut()?;
        let row = usize::try_from(row).ok()?;
        let (count, multi) = a.asked().map(|q| (q.options.len(), q.multi))?;
        a.touched = Instant::now();
        if multi && row < count {
            if let Some(at) = a.picking.iter().position(|&i| i == row) {
                a.picking.remove(at);
            } else {
                a.picking.push(row);
            }
            return None;
        }
        if multi {
            if row != count || a.picking.is_empty() {
                return None;
            }
            a.picking.sort_unstable();
        } else {
            a.picking = vec![row];
        }
        a.picks.push(std::mem::take(&mut a.picking));
        let Request::Questions(list) = &a.of.request else {
            return None;
        };
        if a.picks.len() == list.len() {
            return Some(Some(hook::answers(&a.of.input, list, &a.picks)));
        }
        a.hold = Hold::new(Instant::now());
        a.shown = Instant::now();
        Some(None)
    });
    match done {
        Some(Some(out)) => finish(out),
        // The next question has a sheet of its own.
        Some(None) if !island::agent_sheet() => finish(None),
        _ => shows(),
    }
}

fn with_hold<R>(f: impl FnOnce(&mut Hold) -> R) -> Option<R> {
    ASKING.with_borrow_mut(|asking| asking.as_mut().map(|a| f(&mut a.hold)))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::mpsc::Receiver;

    use serde_json::json;

    use super::*;

    fn waiting(request: Request) -> (Waiting, Receiver<Option<Value>>) {
        let (answer, answers) = mpsc::sync_channel(1);
        let waiting = Waiting {
            project: "nyx".into(),
            input: json!({"tool_input": {}}),
            request,
            gone: Arc::default(),
            answer,
            came: Instant::now(),
        };
        (waiting, answers)
    }

    /// A request on the sheet, without the island.
    fn asked(request: Request) -> Receiver<Option<Value>> {
        let (waiting, answers) = waiting(request);
        ASKING.set(Some(Asking::new(waiting)));
        answers
    }

    fn with<R>(f: impl FnOnce(&mut Asking) -> R) -> R {
        ASKING.with_borrow_mut(|a| f(a.as_mut().unwrap()))
    }

    /// An agent's permission request on the sheet.
    pub(crate) fn waits() -> Receiver<Option<Value>> {
        asked(permission())
    }

    fn permission() -> Request {
        Request::Permission {
            tool: "Bash".into(),
            detail: "ls".into(),
        }
    }

    /// The sheet has been up long enough to take clicks.
    fn settle() {
        ASKING.with_borrow_mut(|a| {
            if let Some(a) = a {
                a.shown -= ARM;
            }
        });
    }

    fn question() -> Request {
        Request::Questions(vec![Question {
            text: "?".into(),
            options: vec![("A".into(), String::new())],
            multi: false,
        }])
    }

    #[test]
    fn another_machines_request_is_marked_and_goes_with_its_machine() {
        let far = |id: &str| {
            let (mut waiting, answers) = waiting(permission());
            waiting.input["session_id"] = json!(id);
            ASKING.set(Some(Asking::new(waiting)));
            answers
        };
        let title = || with(|a| a.look(0).unwrap().title);
        let _own = far("ev:1");
        assert_eq!(title(), "AJAN · ONAY");
        drop_remote(None);
        assert!(ASKING.with_borrow(Option::is_some), "this computer's stays");
        let answers = far("uzak:ev:1");
        assert_eq!(title(), "UZAK ev · ONAY");
        drop_remote(Some("iş"));
        assert!(answers.try_recv().is_err());
        drop_remote(Some("ev"));
        assert_eq!(answers.recv(), Ok(None), "nothing is decided");
        // None is let in before the user turned it on.
        let (answer, answers) = mpsc::sync_channel(1);
        let input = json!({"cwd": "uzak ev · p", "session_id": "uzak:ev:1"});
        open(input, permission(), Arc::default(), answer);
        assert!(answers.recv().is_err());
        assert!(ASKING.with_borrow(Option::is_none));
    }

    #[test]
    fn only_iptal_denies_and_nothing_else_allows() {
        for why in ["Esc", "ekran değişti"] {
            let answers = asked(permission());
            cancel(why);
            assert_eq!(answers.recv(), Ok(None), "{why}");
        }
        let answers = asked(permission());
        cancel("İptal");
        assert!(
            answers.try_recv().is_err(),
            "a click in flight denies nothing"
        );
        settle();
        cancel("İptal");
        assert_eq!(answers.recv(), Ok(Some(hook::decision(false))));
    }

    #[test]
    fn a_click_that_is_not_the_users_own_picks_nothing() {
        let answers = asked(question());
        settle();
        arm(0);
        pick(0);
        assert!(answers.try_recv().is_err());
        picked(0);
        let out = answers.recv().unwrap().unwrap();
        assert_eq!(
            out["hookSpecificOutput"]["updatedInput"]["answers"]["?"],
            "A"
        );
    }

    #[test]
    fn what_does_not_fit_the_sheet_is_left_to_the_terminal() {
        let long = "x\n".repeat(MAX_LINES);
        assert!(permission_text("p", "Bash", &long).is_none());
        assert!(
            permission_text("p", "Bash", "a\nb")
                .unwrap()
                .contains("a ⏎\nb")
        );
        let question = Question {
            text: "?".into(),
            options: vec![("y".repeat(80), String::new())],
            multi: false,
        };
        assert!(question_text(&question).is_none());
    }

    #[test]
    fn a_long_command_is_held_only_after_its_end_was_shown() {
        let answers = asked(Request::Permission {
            tool: "Bash".into(),
            detail: format!("{}; rm -rf son", "x".repeat(2000)),
        });
        settle();
        let look = with(|a| a.look(0)).unwrap();
        assert!(look.scrolls && look.unread && !look.text.contains("son"));
        assert!(with(|a| !a.holds()), "its end was not shown");
        while with(|a| !a.pages.read()) {
            scroll(6);
        }
        let look = with(|a| a.look(2)).unwrap();
        assert!(!look.unread && look.text.ends_with("rm -rf son"));
        assert!(look.title.ends_with("+2 sırada"), "{}", look.title);
        assert!(with(|a| a.holds()));
        assert!(answers.try_recv().is_err(), "reading it answers nothing");
    }

    #[test]
    fn folding_answers_nothing_and_takes_no_click() {
        let answers = asked(permission());
        settle();
        fold(true);
        settle();
        assert!(with(|a| !a.holds() && !a.takes_clicks()));
        cancel("İptal");
        assert!(answers.try_recv().is_err());
        fold(false);
        assert!(
            with(|a| !a.holds()),
            "the click that opened it holds nothing"
        );
        settle();
        assert!(with(|a| a.holds()));
        assert!(answers.try_recv().is_err());
    }

    #[test]
    fn a_second_request_waits_its_turn_and_is_never_answered_by_the_first() {
        let first = asked(permission());
        let gone = Arc::<AtomicBool>::default();
        let (answer, second) = mpsc::sync_channel(1);
        open(json!({"cwd": "/p"}), permission(), gone, answer);
        assert_eq!(QUEUE.with_borrow(Queue::len), 1);
        assert_eq!(second.try_recv(), Err(mpsc::TryRecvError::Empty));
        // Without an island here the second cannot show, which must leave it to its terminal.
        finish(Some(hook::decision(true)));
        assert_eq!(first.recv(), Ok(Some(hook::decision(true))));
        assert!(second.recv().is_err(), "no decision");
    }

    #[test]
    fn a_full_line_and_a_yield_leave_requests_to_their_terminals() {
        let first = asked(permission());
        let line: Vec<_> = (0..=nyx_bridge::queue::MAX)
            .map(|_| {
                let (answer, answers) = mpsc::sync_channel(1);
                open(json!({}), permission(), Arc::default(), answer);
                answers
            })
            .collect();
        assert!(line.last().unwrap().recv().is_err(), "no room for it");
        assert_eq!(line[0].try_recv(), Err(mpsc::TryRecvError::Empty));
        yield_sheet();
        assert_eq!(first.recv(), Ok(None));
        assert!(line.iter().all(|answers| answers.recv().is_err()));
    }

    #[test]
    fn a_question_waits_a_shorter_time_than_a_permission() {
        let (question, _q) = waiting(question());
        let (permission, _p) = waiting(permission());
        assert_eq!(question.until() - question.came, QUESTION);
        assert_eq!(permission.until() - permission.came, WAIT);
    }

    #[test]
    fn several_options_are_marked_and_sent_together() {
        let option = |label: &str| (label.to_owned(), String::new());
        let answers = asked(Request::Questions(vec![Question {
            text: "?".into(),
            options: vec![option("A"), option("B"), option("C")],
            multi: true,
        }]));
        picked(3);
        assert!(answers.try_recv().is_err(), "nothing is marked yet");
        for row in [2, 1, 0, 1] {
            picked(row);
        }
        let look = with(|a| a.look(0)).unwrap();
        assert_eq!(look.options, ["[x] A", "[ ] B", "[x] C"]);
        picked(4);
        assert!(answers.try_recv().is_err(), "no such row");
        picked(3);
        let out = answers.recv().unwrap().unwrap();
        let updated = &out["hookSpecificOutput"]["updatedInput"];
        assert_eq!(updated["answers"]["?"], "A, C");
    }

    #[test]
    fn the_users_status_line_comes_first() {
        assert_eq!(status_line(None, "5 saat %2"), "Nyx 5 saat %2");
        assert_eq!(status_line(Some("a\nb".into()), "q"), "a\nb\nNyx q");
        assert_eq!(status_line(Some("a".into()), ""), "a");
    }
}
