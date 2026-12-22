//! One goal: screenshot, one checked action from the model, the safety checks, the input; again
//! until done, failed, stopped or out of steps or time.

use std::net::Shutdown;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;

use crate::action::{LIMITS, Step};
use crate::guard::{self, Uia};
use crate::overlay::Overlay;
use crate::screen;
use crate::server::Server;

/// The longest wait for one answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// Time for the screen to react before the next screenshot.
const SETTLE: Duration = Duration::from_millis(700);
const POLL: Duration = Duration::from_millis(30);

#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Done,
    Failed(String),
    /// By the user (Esc, the mouse, a refused approval) or a safety rule.
    Stopped(String),
}

impl End {
    /// Whether the goal was reached, and what the user is told.
    pub fn told(self) -> (bool, String) {
        match self {
            Self::Done => (true, "Hedefe ulaşıldı.".into()),
            Self::Failed(why) => (false, format!("Başarısız: {why}")),
            Self::Stopped(why) => (false, format!("Durduruldu: {why}")),
        }
    }
}

/// Time for a started app to show its window.
const APP_SETTLE: Duration = Duration::from_millis(2500);

/// Where a run shows its steps and asks the user.
pub trait Host {
    /// Step `n` of at most [`LIMITS`]`.steps` is about to happen.
    fn step(&mut self, n: u32, text: &str);
    /// Asks the user; true only for an approval. Esc still stops the run meanwhile.
    fn approve(&mut self, question: &str) -> bool;
    /// The process that started nyxfall, whose windows it never touches.
    fn owner(&self) -> Option<u32> {
        None
    }
}

/// Runs `goal` while the overlay watches for the user's stop; the caller shows and hides it.
pub fn run(
    goal: &str,
    server: &mut Server,
    overlay: &Overlay,
    uia: &Uia,
    host: &mut dyn Host,
) -> End {
    let started = Instant::now();
    let mut asked = Duration::ZERO;
    let mut target: Option<guard::Win> = None;
    let mut history: Vec<String> = Vec::new();
    // Text typed without asking since the last approval.
    let mut typed: Option<String> = None;
    let stopped = || End::Stopped("kullanıcı durdurdu".into());
    loop {
        let done = history.len() as u32;
        let active = started.elapsed().saturating_sub(asked);
        if let Some(why) = LIMITS.exceeded(done, active) {
            return End::Stopped(why);
        }
        if overlay.stopped() {
            return stopped();
        }
        if let Err(why) = guard::environment() {
            return End::Stopped(why);
        }
        let shot = match screen::capture() {
            Ok(shot) => shot,
            Err(why) => return End::Failed(why),
        };
        let prepared = screen::prepare(&shot, server.model.coords);
        drop(shot);
        let (jpeg, frame) = match prepared {
            Ok(p) => p,
            Err(why) => return End::Failed(why),
        };
        let body = screen::request(&server.model, goal, &history, &jpeg, &frame);
        drop(jpeg);
        let wait = ANSWER_TIMEOUT.min(LIMITS.time.saturating_sub(active));
        let reply = match ask(server, body, wait, overlay) {
            Some(Ok(reply)) => reply,
            Some(Err(why)) => return End::Failed(why),
            None => return stopped(),
        };
        let step = match crate::action::parse(&reply, &frame) {
            Ok(step) => step,
            Err(why) => return End::Failed(why),
        };
        // The end is told by itself; only a step that does something is shown.
        if !matches!(step, Step::Done | Step::Fail(_)) {
            host.step(done + 1, &describe(&step));
        }
        match &step {
            Step::Done => return End::Done,
            Step::Fail(why) => return End::Failed(format!("model başaramadı: {why}")),
            Step::Open(name) => {
                if let Err(end) = open(name, overlay, host, &mut asked) {
                    return end;
                }
                history.push(format!("opened {name:?}"));
                if !settle(APP_SETTLE, overlay) {
                    return stopped();
                }
                continue;
            }
            _ => {}
        }
        let Some(window) = place(&step) else {
            return End::Stopped("eylemin gideceği pencere yok".into());
        };
        // Never a console (typed text there is a command) nor the starter's own windows.
        if let Err(why) = guard::allowed(window, host.owner()) {
            return End::Stopped(why);
        }
        // Only clicks and typing in the approved window go without asking.
        let free = matches!(step, Step::Click { .. } | Step::Type(_)) && target == Some(window);
        if !free {
            // Short, so the island's two lines hold it.
            let question = match &step {
                Step::Click { .. } => format!(
                    "\"{}\" penceresine tıklayıp yazsın mı? Bu pencere için bir daha sorulmaz.",
                    title(window.hwnd)
                ),
                // A key such as Enter acts on what was typed without asking; that text is shown.
                other => {
                    let typed = typed
                        .as_deref()
                        .map_or_else(String::new, |t| format!(" (yazılan: \"{t}\")"));
                    format!(
                        "\"{}\": {}{typed} yapılsın mı?",
                        title(window.hwnd),
                        describe(other)
                    )
                }
            };
            let asking = Instant::now();
            let yes = host.approve(&question);
            asked += asking.elapsed();
            if overlay.stopped() {
                return stopped();
            }
            if !yes {
                return End::Stopped("onay verilmedi".into());
            }
            typed = None;
            if matches!(step, Step::Click { .. }) {
                target = Some(window);
            }
            // The dialog took the keyboard focus; keys go back to the window they were meant for.
            if matches!(step, Step::Type(_) | Step::Key(_)) {
                guard::bring_to_front(window);
            }
        }
        // Checked again right before the input: the screen may have changed while asking.
        let checked = guard::environment().and_then(|()| match &step {
            Step::Click { x, y } | Step::Scroll { x, y, .. } => uia.no_password_at(*x, *y),
            _ => uia.no_password_focused(),
        });
        if let Err(why) = checked {
            return End::Stopped(why);
        }
        if overlay.stopped() {
            return stopped();
        }
        // Last check before the input: still the same, live window that was approved or decided.
        if place(&step) != Some(window) || !guard::is_live(window) {
            return End::Stopped("eylemin penceresi değişti".into());
        }
        let size = frame.screen;
        let sent = match &step {
            Step::Click { x, y } => guard::click(*x, *y, size),
            Step::Type(text) => guard::type_text(text),
            Step::Key(combo) => guard::press(combo),
            Step::Scroll { x, y, notches } => guard::scroll(*x, *y, *notches, size),
            Step::Open(_) | Step::Done | Step::Fail(_) => Ok(()),
        };
        if let Err(why) = sent {
            return End::Failed(why);
        }
        if let Step::Type(text) = &step {
            typed = Some(text.chars().take(60).collect());
        }
        history.push(model_note(&step, &frame));
        if !settle(SETTLE, overlay) {
            return stopped();
        }
    }
}

/// Waits `time` for the screen to react; false once the user stopped.
fn settle(time: Duration, overlay: &Overlay) -> bool {
    let start = Instant::now();
    while start.elapsed() < time {
        if overlay.stopped() {
            return false;
        }
        std::thread::sleep(POLL);
    }
    true
}

/// Starts the app the model named, once resolved to an allowed one and approved.
fn open(
    name: &str,
    overlay: &Overlay,
    host: &mut dyn Host,
    asked: &mut Duration,
) -> Result<(), End> {
    let app = crate::apps::resolve(name).map_err(End::Failed)?;
    let asking = Instant::now();
    let yes = host.approve(&app.question());
    *asked += asking.elapsed();
    if overlay.stopped() {
        return Err(End::Stopped("kullanıcı durdurdu".into()));
    }
    if !yes {
        return Err(End::Stopped("onay verilmedi".into()));
    }
    guard::environment().map_err(End::Stopped)?;
    crate::apps::launch(&app).map_err(End::Failed)
}

/// The window an input step lands in now: under the point, or with the keyboard focus.
fn place(step: &Step) -> Option<guard::Win> {
    match step {
        Step::Click { x, y } | Step::Scroll { x, y, .. } => guard::root_at(*x, *y),
        _ => guard::foreground_root(),
    }
}

/// The model's answer, or `None` once the user stopped; the connection is then closed, so the
/// server drops the request and its only slot is free for the next goal.
fn ask(
    server: &mut Server,
    body: Vec<u8>,
    wait: Duration,
    overlay: &Overlay,
) -> Option<Result<String, String>> {
    let connected = server.endpoint().and_then(|endpoint| {
        let stream = endpoint.connect()?;
        let closer = stream.try_clone().map_err(|e| e.to_string())?;
        Ok((endpoint, stream, closer))
    });
    let (endpoint, stream, closer) = match connected {
        Ok(connected) => connected,
        Err(why) => return Some(Err(why)),
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(endpoint.chat(stream, &body, wait));
    });
    loop {
        let reply = rx.recv_timeout(POLL);
        if overlay.stopped() {
            // Fails only when the server closed it first. The thread ends as the server lets go.
            let _ = closer.shutdown(Shutdown::Both);
            return None;
        }
        match reply {
            Ok(reply) => return Some(reply),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Some(Err("yanıt gelmedi".into())),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

fn describe(step: &Step) -> String {
    match step {
        Step::Click { x, y } => format!("tıkla ({x}, {y})"),
        Step::Type(text) => format!("yaz \"{text}\""),
        Step::Key(combo) => format!("tuşa bas {}", combo.name),
        Step::Scroll { notches, .. } => format!("kaydır {notches}"),
        Step::Open(name) => format!("aç: {name}"),
        Step::Done => "bitti".into(),
        Step::Fail(why) => format!("başaramadı: {why}"),
    }
}

/// The step as the model wrote it, in its own coordinates, for its history.
fn model_note(step: &Step, frame: &crate::action::Frame) -> String {
    match step {
        Step::Click { x, y } => {
            let (mx, my) = back(*x, *y, frame);
            format!("clicked ({mx}, {my})")
        }
        Step::Type(text) => format!("typed {text:?}"),
        Step::Key(combo) => format!("pressed {}", combo.name),
        Step::Scroll { x, y, notches } => {
            let (mx, my) = back(*x, *y, frame);
            format!("scrolled {notches} at ({mx}, {my})")
        }
        Step::Open(_) | Step::Done | Step::Fail(_) => String::new(),
    }
}

fn back(x: i32, y: i32, frame: &crate::action::Frame) -> (i64, i64) {
    let (w, h) = match frame.coords {
        crate::action::Coords::Pixels => (frame.image.0, frame.image.1),
        crate::action::Coords::Thousandths => (1000, 1000),
    };
    (
        i64::from(x) * i64::from(w) / i64::from(frame.screen.0.max(1)),
        i64::from(y) * i64::from(h) / i64::from(frame.screen.1.max(1)),
    )
}

fn title(hwnd: HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let mut buf = [0u16; 128];
    // SAFETY: the buffer's length goes with it; a stale handle gives 0.
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    let title: String = String::from_utf16_lossy(&buf[..len])
        .chars()
        .take(40)
        .collect();
    if title.is_empty() {
        "adsız pencere".into()
    } else {
        title
    }
}
