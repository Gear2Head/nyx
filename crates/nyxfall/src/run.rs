//! One goal: screenshot, one checked action from the model, the safety checks, the input; again
//! until done, failed, stopped or out of steps or time.

use std::net::Shutdown;
use std::sync::{Arc, mpsc};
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
/// The longest the user may have the screen during one run, all pauses together.
const PAUSE_LIMIT: Duration = Duration::from_secs(60);
/// The model's note of a pause.
const TOOK_OVER: &str = "the user took control for a moment; look at the screen again";
/// How often the user may redirect one run, and what is said to one time more.
pub const MAX_SAID: usize = 3;
pub const SAID_ENOUGH: &str = "Yön bir işte en çok 3 kez değişir.";
/// The longest reason for an invalid answer the model is told.
const MAX_WHY: usize = 200;

#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// Reached, with the answer when the goal was a question.
    Done(Option<String>),
    Failed(String),
    /// By the user (Esc, a long pause, a refused approval) or a safety rule.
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
    /// Something the user should know that is no step.
    fn note(&mut self, text: &str);
    /// Asks the user; true only for an approval. Esc still stops the run meanwhile.
    fn approve(&mut self, question: &str) -> bool;
    /// What the user says to change the goal meanwhile, once each; checked like a goal.
    fn said(&mut self) -> Option<String> {
        None
    }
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
    let mut paused = Duration::ZERO;
    let mut target: Option<guard::Win> = None;
    let mut history: Vec<String> = Vec::new();
    // Steps taken, an invalid answer included.
    let mut done = 0;
    let mut invalid = false;
    let mut streak = Streak::default();
    let mut said = 0;
    // Text typed without asking since the last approval.
    let mut typed: Option<String> = None;
    let stopped = || End::Stopped("kullanıcı durdurdu".into());
    loop {
        if overlay.paused() {
            let since = Instant::now();
            let end = pause(overlay, host, PAUSE_LIMIT.saturating_sub(paused));
            paused += since.elapsed();
            if let Some(end) = end {
                return end;
            }
            // What the user did meanwhile is no effect of the last step.
            streak = Streak::default();
            if history.last().is_none_or(|last| last != TOOK_OVER) {
                history.push(TOOK_OVER.into());
            }
        }
        redirect(host, &mut history, &mut said, &mut target, &mut typed);
        // Neither the user's answers nor the pauses count.
        let active = started.elapsed().saturating_sub(asked + paused);
        if let Some(why) = LIMITS.exceeded(done, active) {
            return End::Stopped(why);
        }
        if overlay.stopped() {
            return stopped();
        }
        match guard::environment() {
            Ok(()) => {}
            // The user is switching windows; the pause comes first.
            Err(_) if overlay.paused() => continue,
            Err(why) => return End::Stopped(why),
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
            None if overlay.stopped() => return stopped(),
            None => continue,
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
        // Said while the model thought it was over: the new wish comes first.
        if matches!(step, Step::Done(_) | Step::Fail(_))
            && redirect(host, &mut history, &mut said, &mut target, &mut typed)
        {
            continue;
        }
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
                    Ok(Some(before)) => before,
                    Ok(None) => continue,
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
        let window = place(&step)
            .ok_or_else(|| "eylemin gideceği pencere yok".to_owned())
            // Never a console (typed text there is a command) nor the starter's own windows.
            .and_then(|window| guard::allowed(window, host.owner()).map(|()| window));
        // The user took over: the step is dropped, whatever window is there now.
        if overlay.paused() {
            continue;
        }
        let window = match window {
            Ok(window) => window,
            Err(why) => return End::Stopped(why),
        };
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
            && !overlay.halted()
        {
            overlay.ring(*x, *y);
            if let Err(why) = guard::glide(*x, *y, size, &|| overlay.halted()) {
                return End::Failed(why);
            }
            // All of it once more, as the glide took its time.
            ready = checked();
        }
        if overlay.stopped() {
            return stopped();
        }
        // Dropped, never sent late; what the checks say of the user's own doing does not matter.
        if overlay.paused() {
            continue;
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
        } else if !free {
            // Only now: an approved step the user's pause dropped asks again, with that text.
            typed = None;
        }
        let after = settle(Settling::after_input(seen.clone()), overlay);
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

/// Waits while the user has the screen, at most `left`; why the run ends, if it does.
fn pause(overlay: &Overlay, host: &mut dyn Host, left: Duration) -> Option<End> {
    host.note("Duraklatıldı · bırakınca devam eder · Esc durdurur");
    let since = Instant::now();
    while !overlay.resume() {
        if overlay.stopped() {
            return Some(End::Stopped("kullanıcı durdurdu".into()));
        }
        if since.elapsed() > left {
            return Some(End::Stopped("kullanıcı devraldı".into()));
        }
        std::thread::sleep(POLL);
    }
    host.note("Devam ediyor…");
    None
}

/// Takes what the user said meanwhile into the history, at most [`MAX_SAID`] times a run; true
/// when something was taken. The approval of the window `target` was for the wish before, so the
/// next click or typing asks again.
fn redirect(
    host: &mut dyn Host,
    history: &mut Vec<String>,
    said: &mut usize,
    target: &mut Option<guard::Win>,
    typed: &mut Option<String>,
) -> bool {
    let before = *said;
    while let Some(text) = host.said() {
        if *said == MAX_SAID {
            host.note(SAID_ENOUGH);
            continue;
        }
        *said += 1;
        *target = None;
        *typed = None;
        host.note(&format!("Yön değişti: {text}"));
        history.push(format!("{} {text:?}", screen::SAID));
    }
    *said > before
}

/// Watches the screen until `wait` is over and returns its last look; `None` once the user
/// stopped or took over, or when the screen cannot be read, which the next turn reports.
fn settle(mut wait: Settling, overlay: &Overlay) -> Option<Signature> {
    let start = Instant::now();
    let mut next = SAMPLE;
    loop {
        if overlay.halted() {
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
/// screen right before it, or `None` when the user took over and nothing was started.
fn open(
    name: &str,
    overlay: &Overlay,
    host: &mut dyn Host,
    asked: &mut Duration,
) -> Result<Option<Signature>, End> {
    let app = crate::apps::resolve(name).map_err(End::Failed)?;
    if overlay.paused() {
        return Ok(None);
    }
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
    let safe = guard::environment();
    if overlay.stopped() {
        return Err(End::Stopped("kullanıcı durdurdu".into()));
    }
    if overlay.paused() {
        return Ok(None);
    }
    safe.map_err(End::Stopped)?;
    crate::apps::launch(&app).map_err(End::Failed)?;
    Ok(Some(before))
}

/// The window an input step lands in now: under the point, or with the keyboard focus.
fn place(step: &Step) -> Option<guard::Win> {
    match step {
        Step::Click { x, y } | Step::Scroll { x, y, .. } => guard::root_at(*x, *y),
        _ => guard::foreground_root(),
    }
}

/// The model's answer, or `None` once the user stopped or took over, even as it came; the
/// connection is then closed, so the server drops the request and its only slot is free again.
fn ask(
    server: &mut Server,
    body: Vec<u8>,
    wait: Duration,
    overlay: &Overlay,
) -> Option<Result<String, String>> {
    let connected = server
        .endpoint()
        .and_then(|endpoint| Ok((Arc::new(endpoint.connect()?), endpoint)));
    let (stream, endpoint) = match connected {
        Ok(connected) => connected,
        Err(why) => return Some(Err(why)),
    };
    let (tx, rx) = mpsc::channel();
    let shared = Arc::clone(&stream);
    std::thread::spawn(move || {
        let _ = tx.send(endpoint.chat(&shared, &body, wait));
    });
    loop {
        let reply = rx.recv_timeout(POLL);
        if overlay.halted() {
            // Fails only when the server closed it first. The thread ends as the server lets go.
            let _ = stream.shutdown(Shutdown::Both);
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

    /// A host whose user says `says`, in order.
    struct Said {
        says: Vec<&'static str>,
        notes: Vec<String>,
    }

    impl Host for Said {
        fn step(&mut self, _: u32, _: &str) {}
        fn note(&mut self, text: &str) {
            self.notes.push(text.into());
        }
        fn approve(&mut self, _: &str) -> bool {
            false
        }
        fn said(&mut self) -> Option<String> {
            (!self.says.is_empty()).then(|| self.says.remove(0).into())
        }
    }

    #[test]
    fn a_run_is_redirected_at_most_three_times() {
        let mut host = Said {
            says: vec!["kırmızı olanı aç"],
            notes: Vec::new(),
        };
        let (mut history, mut said) = (Vec::new(), 0);
        let approved = || (Some(guard::Win::default()), Some("merhaba".to_owned()));
        let mut taken = |host: &mut Said| {
            let (mut target, mut typed) = approved();
            let any = redirect(host, &mut history, &mut said, &mut target, &mut typed);
            // Whatever was approved is asked again only after a new wish.
            assert_eq!((target, typed), if any { (None, None) } else { approved() });
            (any, history.clone())
        };
        let (any, history) = taken(&mut host);
        assert!(any);
        assert_eq!(history, [r#"the user now says: "kırmızı olanı aç""#]);
        assert_eq!(host.notes, ["Yön değişti: kırmızı olanı aç"]);
        assert!(!taken(&mut host).0, "nothing new");
        host.says = vec!["iki", "üç", "dört", "beş"];
        let (any, history) = taken(&mut host);
        assert!(any);
        assert_eq!(history.len(), MAX_SAID);
        assert_eq!(host.notes[3..], [SAID_ENOUGH, SAID_ENOUGH]);
        host.says = vec!["altı"];
        let (any, history) = taken(&mut host);
        assert!(!any);
        assert_eq!(history.len(), MAX_SAID);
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
