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
use crate::settle::{Settling, Signature, Streak};

/// The longest wait for one answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(30);
/// How often the screen is looked at while it settles after an input.
const SAMPLE: Duration = Duration::from_millis(100);
/// The longest reason for an invalid answer the model is told.
const MAX_WHY: usize = 200;

#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// Reached, with the answer when the goal was a question.
    Done(Option<String>),
    Failed(String),
    /// By the user (Esc, the mouse, a refused approval) or a safety rule.
    Stopped(String),
}

impl End {
    /// Whether the goal was reached, and what the user is told.
    pub fn told(self) -> (bool, String) {
        match self {
            Self::Done(answer) => (true, answer.unwrap_or_else(|| "Hedefe ulaşıldı.".into())),
            Self::Failed(why) => (false, format!("Başarısız: {why}")),
            Self::Stopped(why) => (false, format!("Durduruldu: {why}")),
        }
    }
}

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
    // Steps taken, an invalid answer included.
    let mut done = 0;
    let mut invalid = false;
    let mut streak = Streak::default();
    // Text typed without asking since the last approval.
    let mut typed: Option<String> = None;
    let stopped = || End::Stopped("kullanıcı durdurdu".into());
    loop {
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
        let seen = Signature::of(&shot);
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
        done += 1;
        let step = match crate::action::parse(&reply, &frame) {
            Ok(step) => step,
            // One more chance; the second invalid answer in a row ends the run.
            Err(why) if invalid => return End::Failed(why),
            Err(why) => {
                invalid = true;
                history.push(refused(&why));
                continue;
            }
        };
        invalid = false;
        // The end is told by itself; only a step that does something is shown.
        if !matches!(step, Step::Done(_) | Step::Fail(_)) {
            overlay.unmark();
            let label = match &step {
                Step::Click { x, y } | Step::Point { x, y, text: None } => uia.label_at(*x, *y),
                _ => None,
            };
            host.step(done, &shown(&step, label.as_deref()));
        }
        match &step {
            Step::Done(answer) => return End::Done(answer.clone()),
            Step::Fail(why) => return End::Failed(format!("model başaramadı: {why}")),
            Step::Open(name) => {
                let before = match open(name, overlay, host, &mut asked) {
                    Ok(before) => before,
                    Err(end) => return end,
                };
                let after = settle(Settling::after_open(before.clone()), overlay);
                if overlay.stopped() {
                    return stopped();
                }
                history.push(outcome(model_note(&step, &frame), &before, after.as_ref()));
                if after.is_some_and(|after| streak.stuck(&step, &before, &after)) {
                    return stuck();
                }
                continue;
            }
            // Touches nothing, so nothing is asked and there is nothing to wait for.
            Step::Point { x, y, text } => {
                overlay.point(*x, *y, text.as_deref().unwrap_or_default());
                history.push(model_note(&step, &frame));
                if streak.stuck(&step, &seen, &seen) {
                    return stuck();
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
        let checked = || {
            guard::environment()?;
            match &step {
                Step::Click { x, y } | Step::Scroll { x, y, .. } => uia.no_password_at(*x, *y),
                _ => uia.no_password_focused(),
            }?;
            // Still the same, live window that was approved or decided.
            if place(&step) == Some(window) && guard::is_live(window) {
                Ok(())
            } else {
                Err("eylemin penceresi değişti".to_owned())
            }
        };
        let size = frame.screen;
        let mut ready = checked();
        if let Step::Click { x, y } | Step::Scroll { x, y, .. } = &step
            && ready.is_ok()
            && !overlay.stopped()
        {
            overlay.ring(*x, *y);
            if let Err(why) = guard::glide(*x, *y, size, &|| overlay.stopped()) {
                return End::Failed(why);
            }
            // All of it once more, as the glide took its time.
            ready = checked();
        }
        if overlay.stopped() {
            return stopped();
        }
        if let Err(why) = ready {
            return End::Stopped(why);
        }
        let sent = match &step {
            Step::Click { x, y } => guard::click(*x, *y, size),
            Step::Type(text) => guard::type_text(text),
            Step::Key(combo) => guard::press(combo),
            Step::Scroll { x, y, notches } => guard::scroll(*x, *y, *notches, size),
            Step::Open(_) | Step::Point { .. } | Step::Done(_) | Step::Fail(_) => Ok(()),
        };
        if let Err(why) = sent {
            return End::Failed(why);
        }
        if let Step::Type(text) = &step {
            typed = Some(text.chars().take(60).collect());
        }
        let after = settle(Settling::after_input(), overlay);
        if overlay.stopped() {
            return stopped();
        }
        history.push(outcome(model_note(&step, &frame), &seen, after.as_ref()));
        if after.is_some_and(|after| streak.stuck(&step, &seen, &after)) {
            return stuck();
        }
    }
}

fn stuck() -> End {
    End::Failed("aynı adım üç kez sonuçsuz kaldı".into())
}

/// Watches the screen until `wait` is over and returns its last look; `None` once the user
/// stopped or the screen cannot be read, which the next turn reports.
fn settle(mut wait: Settling, overlay: &Overlay) -> Option<Signature> {
    let start = Instant::now();
    let mut next = SAMPLE;
    loop {
        if overlay.stopped() {
            return None;
        }
        if start.elapsed() < next {
            std::thread::sleep(POLL);
            continue;
        }
        let now = Signature::of(&screen::capture().ok()?);
        let at = start.elapsed();
        if wait.over(at, &now) {
            return Some(now);
        }
        next = at + SAMPLE;
    }
}

/// The model's note of a step, with whether the screen shows any effect of it.
fn outcome(note: String, before: &Signature, after: Option<&Signature>) -> String {
    if after.is_some_and(|after| before.same(after)) {
        note + " (the screen did not change)"
    } else {
        note
    }
}

/// The history line for an answer that is no valid action.
fn refused(why: &str) -> String {
    let why: String = why.chars().take(MAX_WHY).collect();
    format!("invalid answer ({why}); choose a different action")
}

/// Starts the app the model named, once resolved to an allowed one and approved; returns the
/// screen right before it.
fn open(
    name: &str,
    overlay: &Overlay,
    host: &mut dyn Host,
    asked: &mut Duration,
) -> Result<Signature, End> {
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
    let before = Signature::of(&screen::capture().map_err(End::Failed)?);
    guard::environment().map_err(End::Stopped)?;
    crate::apps::launch(&app).map_err(End::Failed)?;
    Ok(before)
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

/// The step as the user reads it: with what is clicked or pointed at by name where it has one.
/// The approval's question does not use that name, as another app chose it.
fn shown(step: &Step, label: Option<&str>) -> String {
    match (step, label) {
        (Step::Click { .. }, Some(label)) => match label.chars().last() {
            // The noun's ending: "düğmesine", "kutusuna".
            Some('ı' | 'u') => format!("{label}na tıkla"),
            Some('i') => format!("{label}ne tıkla"),
            _ => format!("tıkla: {label}"),
        },
        (Step::Point { .. }, Some(label)) => format!("göster: {label}"),
        _ => describe(step),
    }
}

fn describe(step: &Step) -> String {
    match step {
        Step::Click { x, y } => format!("tıkla ({x}, {y})"),
        Step::Type(text) => format!("yaz \"{text}\""),
        Step::Key(combo) => format!("tuşa bas {}", combo.name),
        Step::Scroll { notches, .. } => format!("kaydır {notches}"),
        Step::Open(name) => format!("aç: {name}"),
        Step::Point { x, y, text: None } => format!("göster ({x}, {y})"),
        Step::Point {
            text: Some(text), ..
        } => format!("göster: {text}"),
        Step::Done(_) => "bitti".into(),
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
        Step::Open(name) => format!("opened {name:?}"),
        Step::Point { x, y, .. } => {
            let (mx, my) = back(*x, *y, frame);
            format!("pointed at ({mx}, {my})")
        }
        Step::Done(_) | Step::Fail(_) => String::new(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_tells_the_answer_when_there_is_one() {
        assert_eq!(End::Done(None).told(), (true, "Hedefe ulaşıldı.".into()));
        assert_eq!(
            End::Done(Some("Disk dolu yazıyor.".into())).told(),
            (true, "Disk dolu yazıyor.".into())
        );
    }

    #[test]
    fn a_click_is_told_by_what_it_hits() {
        let click = Step::Click { x: 3, y: 4 };
        for (label, text) in [
            (Some("\"Kaydet\" düğmesi"), "\"Kaydet\" düğmesine tıkla"),
            (Some("\"Ara\" kutusu"), "\"Ara\" kutusuna tıkla"),
            (Some("\"Giriş\" bağlantısı"), "\"Giriş\" bağlantısına tıkla"),
            (Some("\"Belge\""), "tıkla: \"Belge\""),
            (None, "tıkla (3, 4)"),
        ] {
            assert_eq!(shown(&click, label), text);
        }
        let point = |text| Step::Point { x: 3, y: 4, text };
        assert_eq!(
            shown(&point(None), Some("\"Kaydet\" düğmesi")),
            "göster: \"Kaydet\" düğmesi"
        );
        assert_eq!(shown(&point(Some("Burada".into())), None), "göster: Burada");
        assert_eq!(shown(&point(None), None), "göster (3, 4)");
    }

    #[test]
    fn a_step_without_effect_says_so_and_an_unknown_one_does_not() {
        let white = Signature::of(&image::RgbImage::from_pixel(64, 36, image::Rgb([255; 3])));
        let black = Signature::of(&image::RgbImage::new(64, 36));
        let note = || "clicked (1, 2)".to_owned();
        assert_eq!(
            outcome(note(), &white, Some(&white)),
            "clicked (1, 2) (the screen did not change)"
        );
        assert_eq!(outcome(note(), &white, Some(&black)), note());
        assert_eq!(outcome(note(), &white, None), note());
    }

    #[test]
    fn a_long_reason_for_an_invalid_answer_is_cut() {
        assert_eq!(
            refused("nokta ekranın dışında"),
            "invalid answer (nokta ekranın dışında); choose a different action"
        );
        assert!(refused(&"ş".repeat(5000)).chars().count() < MAX_WHY + 60);
    }
}
