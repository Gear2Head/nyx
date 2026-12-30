//! One goal: screenshot, one checked action from the model, the safety checks, the input; again
//! until done, failed, stopped or out of steps or time.

use std::net::Shutdown;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;

use crate::action::{Answer, Frame, LIMITS, Step, to_model};
use crate::guard::{self, Item, Target, Uia};
use crate::instant::{self, Command};
use crate::overlay::{self, Overlay};
use crate::screen;
use crate::server::{Server, TOO_LONG};
use crate::settle::{SAME_POINT, Settling, Signature, Streak};

/// The longest wait for one answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(30);
/// The longest wait for the user to let go of a mouse button before an input.
const LET_GO: Duration = Duration::from_secs(3);
/// How often the screen is looked at while it settles after an input.
const SAMPLE: Duration = Duration::from_millis(100);
/// The longest the user may have the screen during one run, all pauses together.
const PAUSE_LIMIT: Duration = Duration::from_secs(60);
/// The model's note of a pause.
const TOOK_OVER: &str = "the user took control for a moment; look at the screen again";
/// How often the user may redirect one run, and what is said to one time more.
pub const MAX_SAID: usize = 3;
pub const SAID_ENOUGH: &str = "Yön bir işte en çok 3 kez değişir.";
/// The longest part of one typed text a question shows; of several, twice as much of the last.
const MAX_TYPED: usize = 60;
/// How often the focus is looked at after a question, [`POLL`] apart.
const FOCUS_TRIES: u32 = 10;
/// How often a command without the model starts over after the user took over.
const TRIES: u32 = 3;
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

/// The course of a run: what the model is told of it, how often the user changed it, the window
/// approved for clicks and typing, the text typed since the last approval that showed it, with its
/// window, and how long the user took to answer.
#[derive(Default)]
pub struct Course {
    history: Vec<String>,
    said: usize,
    target: Option<guard::Win>,
    typed: Option<(guard::Win, String)>,
    asked: Duration,
}

impl Course {
    /// After a pause. The user may have changed the tab or the field in the approved window too,
    /// so the next click or typing asks again.
    fn took_over(&mut self) {
        self.target = None;
        if self.history.last().is_none_or(|last| last != TOOK_OVER) {
            self.history.push(TOOK_OVER.into());
        }
    }

    /// Tells the model once why `step` was dropped, as it would only repeat it otherwise.
    fn dropped(&mut self, step: &Step) {
        let note = match step {
            Step::Type(_) => "the focus changed, nothing was typed; click the field first",
            Step::Key(_) => "the focus changed, no key was pressed; click the control first",
            _ => "the control there changed and was not clicked; look again",
        };
        if self.history.last().is_none_or(|last| last != note) {
            self.history.push(note.into());
        }
    }

    /// Takes what the user said meanwhile, at most [`MAX_SAID`] times a run; true when something
    /// was taken. The window was approved for the wish before, so it is asked for again.
    fn redirect(&mut self, host: &mut dyn Host) -> bool {
        let before = self.said;
        while let Some(text) = host.said() {
            if self.said == MAX_SAID {
                host.note(SAID_ENOUGH);
                continue;
            }
            self.said += 1;
            self.target = None;
            host.note(&format!("Yön değişti: {text}"));
            self.history.push(format!("{} {text:?}", screen::SAID));
        }
        self.said > before
    }

    /// The typed text a step into `window` acts on.
    fn typed_in(&self, window: guard::Win) -> Option<&str> {
        let (place, text) = self.typed.as_ref()?;
        (*place == window).then_some(text)
    }

    /// Keeps or forgets the typed text once `step` was really sent to `window`, after a question
    /// that had `shown` that text or without one; an approved step that was dropped asks again,
    /// with that text.
    fn sent(&mut self, step: &Step, window: guard::Win, shown: bool) {
        let before = self.typed_in(window).filter(|_| !shown).map(str::to_owned);
        self.typed = match step {
            Step::Type(text) => {
                let text: String = text.chars().take(MAX_TYPED).collect();
                // The one before may be in another field, reached without a question.
                Some(before.map_or(text.clone(), |before| {
                    let all = format!("{before} · {text}");
                    let over = all.chars().count().saturating_sub(2 * MAX_TYPED);
                    all.chars().skip(over).collect()
                }))
            }
            // The next question in that window still has to show it.
            _ => before,
        }
        .map(|text| (window, text));
    }
}

/// What holds right before an input.
struct Now {
    /// The control under the click or with the focus is not the one any more that was decided on or
    /// approved.
    moved: bool,
    /// The environment, no password field and still the same, live window.
    checked: Result<(), String>,
    redirected: bool,
    /// The user holds a mouse button.
    button: bool,
    paused: bool,
    stopped: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Go {
    Send,
    /// The step is dropped, never sent late, and the model looks again.
    Retry,
    End(End),
}

/// The last word on a decided step. A failed check ends the run only when neither the user nor a
/// control that went away explains it.
fn decide(now: Now) -> Go {
    if now.stopped {
        return Go::End(stopped());
    }
    if now.paused || now.redirected || now.button || now.moved {
        return Go::Retry;
    }
    now.checked
        .map_or_else(|why| Go::End(End::Stopped(why)), |()| Go::Send)
}

/// Runs `goal` while the overlay watches for the user's stop; the caller shows and hides it.
/// `course` is new, or what [`instant`] left.
pub fn run(
    goal: &str,
    server: &mut Server,
    overlay: &Overlay,
    uia: &Uia,
    host: &mut dyn Host,
    mut course: Course,
) -> End {
    // Nothing may be done that the user cannot stop.
    if !overlay.watched() {
        return if overlay.stopped() {
            stopped()
        } else {
            End::Stopped("Esc dinlenemiyor".into())
        };
    }
    let started = Instant::now();
    let mut paused = Duration::ZERO;
    course.asked = Duration::ZERO;
    // The model may have loaded for minutes since the user approved a window.
    course.target = None;
    // Steps taken, an invalid answer included.
    let mut done = 0;
    let mut invalid = false;
    let mut streak = Streak::default();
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
            course.took_over();
        }
        course.redirect(host);
        // Neither the user's answers nor the pauses count.
        let active = started.elapsed().saturating_sub(course.asked + paused);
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
        let mut items = controls(uia, host.owner());
        // One that was just out of reach is not offered at once again, or the model repeats itself.
        items.retain(|i| course.history.last() != Some(&lost(i.role, &i.name)));
        let mut lines: Vec<String> = (1..)
            .zip(&items)
            .map(|(n, item)| screen::line(n, item.role, &item.name, item.centre(), &frame))
            .collect();
        screen::fit(goal, &course.history, &mut lines);
        let wait = ANSWER_TIMEOUT.min(LIMITS.time.saturating_sub(active));
        let model = server.model;
        let reply = fitting(&course.history, &mut lines, |history, lines| {
            let body = screen::request(&model, goal, history, lines, &jpeg, &frame);
            ask(server, body, wait, &|| overlay.halted())
        });
        drop(jpeg);
        let reply = match reply {
            Some(Ok(reply)) => reply,
            Some(Err(why)) => return End::Failed(why),
            None if overlay.stopped() => return stopped(),
            None => continue,
        };
        done += 1;
        // An answer to the wish before is void, whatever it says.
        if course.redirect(host) {
            continue;
        }
        let (step, item) = match crate::action::parse_listed(&reply, &frame, lines.len()) {
            Ok(Answer::Step(step)) => {
                let centres = items[..lines.len()].iter().map(Item::centre);
                let meant = point(&step).and_then(|at| listed_at(centres, at));
                (step, meant.map(|i| &items[i]))
            }
            Ok(Answer::Pick(i)) => {
                let (x, y) = items[i].centre();
                (Step::Click { x, y }, Some(&items[i]))
            }
            // One more chance; the second invalid answer in a row ends the run.
            Err(why) if invalid => return End::Failed(why),
            Err(why) => {
                invalid = true;
                course.history.push(refused(&why));
                continue;
            }
        };
        invalid = false;
        // The end is told by itself; only a step that does something is shown.
        if !matches!(step, Step::Point { .. } | Step::Done(_) | Step::Fail(_)) {
            let label = match &step {
                Step::Click { x, y } => uia.label_at(*x, *y),
                _ => None,
            };
            host.step(done, &shown(&step, label.as_deref()));
        }
        match &step {
            Step::Done(answer) => return End::Done(answer.clone()),
            Step::Fail(why) => return End::Failed(format!("model başaramadı: {why}")),
            // The answer to "where": the ring stays a while after the run.
            Step::Point { x, y, text } => {
                overlay.point(*x, *y, text.as_deref().unwrap_or_default());
                return End::Done(Some(text.clone().unwrap_or_else(|| "Burada.".into())));
            }
            _ => {}
        }
        let decided = Decided {
            step,
            item,
            seen,
            screen: frame.screen,
            by_model: true,
        };
        let Effect { before, after } = match act(&decided, overlay, uia, host, &mut course) {
            Ok(Some(effect)) => effect,
            Ok(None) => continue,
            Err(end) => return end,
        };
        let note = outcome(
            model_note(&decided.step, item, &frame),
            &before,
            after.as_ref(),
        );
        course.history.push(note);
        if after.is_some_and(|after| streak.stuck(&decided.step, &before, &after)) {
            return stuck();
        }
    }
}

/// Asks with the history and the controls, and once more with few steps and no controls when the
/// server says that it is too much: [`screen::fit`] can only estimate. `lines` is then empty, as
/// nothing can be picked.
fn fitting(
    history: &[String],
    lines: &mut Vec<String>,
    mut ask: impl FnMut(&[String], &[String]) -> Option<Result<String, String>>,
) -> Option<Result<String, String>> {
    match ask(history, lines) {
        Some(Err(why)) if why == TOO_LONG => {
            lines.clear();
            ask(&screen::shorter(history), lines)
        }
        reply => reply,
    }
}

/// Does `goal` without the model when it is one fixed command and its place is certain; the same
/// checks and questions hold as for the model's steps. `None` leaves the goal to the model, with
/// what happened meanwhile in `course`.
pub fn instant(
    goal: &str,
    overlay: &Overlay,
    uia: &Uia,
    host: &mut dyn Host,
    course: &mut Course,
) -> Option<End> {
    let command = instant::parse(goal)?;
    if !overlay.watched() {
        return overlay.stopped().then(stopped);
    }
    let mut left = PAUSE_LIMIT;
    for _ in 0..TRIES {
        if overlay.paused() {
            let since = Instant::now();
            if let Some(end) = pause(overlay, host, left) {
                return Some(end);
            }
            left = left.saturating_sub(since.elapsed());
            course.took_over();
        }
        course.redirect(host);
        // The user wants something else by now.
        if course.said > 0 {
            return None;
        }
        if overlay.stopped() {
            return Some(stopped());
        }
        match guard::environment() {
            Ok(()) => {}
            Err(_) if overlay.paused() => continue,
            Err(why) => return Some(End::Stopped(why)),
        }
        let (step, item) = placed(&command, uia, host.owner())?;
        let seen = match screen::capture() {
            Ok(shot) => Signature::of(&shot),
            Err(why) => return Some(End::Failed(why)),
        };
        let label = point(&step).and_then(|(x, y)| uia.label_at(x, y));
        host.step(1, &shown(&step, label.as_deref()));
        let decided = Decided {
            step,
            item: item.as_ref(),
            seen,
            screen: screen::primary_size(),
            by_model: false,
        };
        match act(&decided, overlay, uia, host, course) {
            Ok(Some(effect)) => return Some(End::Done(Some(did(&effect).into()))),
            Ok(None) => {}
            Err(end) => return Some(end),
        }
    }
    None
}

/// The step of a command and the control it is for; `None` when its place is not certain.
fn placed(command: &Command, uia: &Uia, owner: Option<u32>) -> Option<(Step, Option<Item>)> {
    // Started from the Start menu, whatever is in front.
    if let Command::Open(name) = command {
        return crate::apps::resolve(name)
            .is_ok()
            .then(|| (Step::Open(name.clone()), None));
    }
    let front = guard::foreground_root()?;
    match command {
        Command::Scroll(notches) => {
            let (x, y) = guard::middle(front)?;
            let notches = *notches;
            Some((Step::Scroll { x, y, notches }, None))
        }
        Command::Key(name) => {
            let combo = crate::action::combo_of(name).ok()?;
            guard::browses(front).then_some((Step::Key(combo), None))
        }
        Command::Click { name, button } => {
            guard::allowed(front, owner).ok()?;
            let item = uia.only(front, name)?;
            if *button && item.role != "button" {
                return None;
            }
            let (x, y) = item.centre();
            Some((Step::Click { x, y }, Some(item)))
        }
        Command::Open(_) => None,
    }
}

/// How a command without the model ended, as nobody looked whether it did what was meant.
fn did(effect: &Effect) -> &'static str {
    if effect
        .after
        .as_ref()
        .is_some_and(|after| effect.before.same(after))
    {
        "Yapıldı, ama ekranda bir şey değişmedi."
    } else {
        "Yapıldı."
    }
}

/// A step to do, with the screen it was decided on.
struct Decided<'a> {
    step: Step,
    /// The listed control a click is meant for.
    item: Option<&'a Item>,
    seen: Signature,
    /// The size of that screen.
    screen: (u32, u32),
    /// Chosen by the model, which sees only the primary monitor.
    by_model: bool,
}

/// The screen right before a step and after it; `None` when the user took over or it cannot be
/// read.
struct Effect {
    before: Signature,
    after: Option<Signature>,
}

/// The one way to the screen: finds the window of a decided step, asks the user where it must,
/// checks everything once more, sends the input and waits for its effect. `None` when the step was
/// dropped, as the user took over or changed the goal or its control is gone, and nothing was sent.
fn act(
    decided: &Decided,
    overlay: &Overlay,
    uia: &Uia,
    host: &mut dyn Host,
    course: &mut Course,
) -> Result<Option<Effect>, End> {
    let mut step = decided.step.clone();
    if let Step::Open(name) = &step {
        return match open(name, overlay, host, course)? {
            Some(before) => effect(before, Settling::after_open, overlay).map(Some),
            None => Ok(None),
        };
    }
    // Its place now, as the model took seconds to answer.
    if !aim(&mut step, decided.item, uia, course) {
        return Ok(None);
    }
    // The model's keys must not go to a window it has not seen.
    let in_sight = |step: &Step, window: guard::Win| {
        let keys = matches!(step, Step::Type(_) | Step::Key(_));
        if decided.by_model && keys && !guard::on_primary(window) {
            return Err("öndeki pencere ana ekranda değil".to_owned());
        }
        Ok(())
    };
    let window = place(&step)
        .ok_or_else(|| "eylemin gideceği pencere yok".to_owned())
        // Never a console (typed text there is a command) nor the starter's own windows.
        .and_then(|window| guard::allowed(window, host.owner()).map(|()| window))
        .and_then(|window| in_sight(&step, window).map(|()| window));
    // The user took over: the step is dropped, whatever window is there now.
    if overlay.paused() {
        return Ok(None);
    }
    let window = match window {
        Ok(window) => window,
        Err(why) => return Err(End::Stopped(why)),
    };
    let target = target(&step, decided.item, uia);
    let careful = target.as_ref().is_some_and(|target| !target.editable);
    let consent = consent(&step, course.target == Some(window), careful);
    let free = consent == Consent::Free;
    if !free {
        let question = question(
            &consent,
            &step,
            &title(window.hwnd),
            target.as_ref().and_then(|target| target.label.as_deref()),
            course.typed_in(window),
        );
        // Which of two alike is meant.
        if let Some((x, y)) = point(&step) {
            overlay.ask_about(x, y);
        }
        let asking = Instant::now();
        let yes = host.approve(&question);
        course.asked += asking.elapsed();
        overlay.unmark();
        if overlay.stopped() {
            return Err(stopped());
        }
        if !yes {
            return Err(End::Stopped("onay verilmedi".into()));
        }
        if consent == Consent::Window {
            course.target = Some(window);
        }
    }
    // An approval is a held button, still down as it comes.
    let_go(overlay);
    // The dialog took the keyboard focus; keys go back to the window they were meant for.
    if !free && matches!(step, Step::Type(_) | Step::Key(_)) && !overlay.halted() {
        guard::bring_to_front(window);
        // The window puts the focus back by itself, but not at once.
        for _ in 0..FOCUS_TRIES {
            let now = self::target(&step, None, uia);
            if overlay.halted() || uia.same(target.as_ref(), now.as_ref()) {
                break;
            }
            std::thread::sleep(POLL);
        }
    }
    // Again, as the user took time to answer.
    if !free && !aim(&mut step, decided.item, uia, course) {
        return Ok(None);
    }
    let checked = || {
        guard::environment()?;
        match &step {
            Step::Click { x, y } | Step::Scroll { x, y, .. } => uia.no_password_at(*x, *y),
            _ => uia.no_password_focused(),
        }?;
        in_sight(&step, window)?;
        // Still the same, live window that was approved or decided.
        if place(&step) == Some(window) && guard::is_live(window) {
            Ok(())
        } else {
            Err("eylemin penceresi değişti".to_owned())
        }
    };
    // Right before the input: the screen may have changed while asking. The slow checks come
    // first, so what the user does during them still counts.
    let mut moved = false;
    let mut last = || {
        let checked = checked();
        moved = decided
            .item
            .is_some_and(|item| point(&step) != uia.again(item))
            || (checked.is_ok() && {
                let now = self::target(&step, decided.item, uia);
                !uia.same(target.as_ref(), now.as_ref())
            });
        decide(Now {
            moved,
            checked,
            redirected: course.redirect(host),
            button: overlay::held(),
            paused: overlay.paused(),
            stopped: overlay.stopped(),
        })
    };
    let size = decided.screen;
    let mut go = last();
    if let Step::Click { x, y } | Step::Scroll { x, y, .. } = &step
        && go == Go::Send
    {
        overlay.ring(*x, *y);
        let halted = || overlay.halted() || overlay::held();
        if let Err(why) = guard::glide(*x, *y, size, &halted) {
            return Err(End::Failed(why));
        }
        // All of it once more, as the glide took its time.
        go = last();
    }
    match go {
        Go::Send => {}
        Go::Retry => {
            if decided.item.is_some() {
                // Only for its note, when the control is what went away.
                aim(&mut step, decided.item, uia, course);
            } else if moved && !overlay.paused() {
                // A pause has its own note.
                course.dropped(&step);
            }
            return Ok(None);
        }
        Go::End(end) => return Err(end),
    }
    let sent = match &step {
        Step::Click { x, y } => guard::click(*x, *y, size),
        Step::Type(text) => guard::type_text(text),
        Step::Key(combo) => guard::press(combo),
        Step::Scroll { x, y, notches } => guard::scroll(*x, *y, *notches, size),
        Step::Open(_) | Step::Point { .. } | Step::Done(_) | Step::Fail(_) => Ok(()),
    };
    if let Err(why) = sent {
        return Err(End::Failed(why));
    }
    let shown = matches!(consent, Consent::Control | Consent::Step);
    course.sent(&step, window, shown);
    effect(decided.seen.clone(), Settling::after_input, overlay).map(Some)
}

/// What a step needs of the user before it is sent.
#[derive(Debug, PartialEq, Eq)]
enum Consent {
    Free,
    /// The window, for all clicks and typing in it.
    Window,
    /// This one click, as the control's name says that it does more than look around.
    Control,
    /// This one step.
    Step,
}

/// The rules of what is asked; never the model's choice. `approved` is whether the window was
/// approved, `careful` whether [`target`] is a control to ask for or no field to type into, as a
/// space there presses the button that has the focus. It only ever adds a question.
fn consent(step: &Step, approved: bool, careful: bool) -> Consent {
    match step {
        Step::Click { .. } if careful => Consent::Control,
        Step::Type(_) if careful => Consent::Step,
        Step::Click { .. } | Step::Type(_) | Step::Scroll { .. } if approved => Consent::Free,
        Step::Key(combo) if approved && combo.moves() => Consent::Free,
        Step::Click { .. } => Consent::Window,
        _ => Consent::Step,
    }
}

/// What the user is asked before `step`; short, so the island's two lines hold it. Enter or
/// "Gönder" act on what was typed without asking, so that text is shown.
fn question(
    consent: &Consent,
    step: &Step,
    window: &str,
    target: Option<&str>,
    typed: Option<&str>,
) -> String {
    let typed = typed.map_or_else(String::new, |t| format!(" (yazılan: \"{t}\")"));
    match (consent, target) {
        (Consent::Window, _) => format!(
            "\"{window}\" penceresine tıklayıp yazsın mı? Bu pencere için bir daha sorulmaz."
        ),
        (Consent::Control, Some(control)) => {
            format!("\"{window}\" penceresinde {control} tıklansın mı?{typed}")
        }
        _ => {
            let focus = target.map_or_else(String::new, |t| format!(" (odak: {t})"));
            format!(
                "\"{window}\": {}{focus}{typed} yapılsın mı?",
                describe(step)
            )
        }
    }
}

/// The control a click would press, when there is reason to ask, or the one with the focus, which
/// typing and any key but a mere move act on.
fn target(step: &Step, item: Option<&Item>, uia: &Uia) -> Option<Target> {
    match step {
        Step::Click { x, y } => uia.risk(*x, *y, item),
        Step::Type(_) => Some(uia.focus()),
        Step::Key(combo) if !combo.moves() => Some(uia.focus()),
        _ => None,
    }
}

/// The controls of the window in front; none of one that is never touched.
fn controls(uia: &Uia, owner: Option<u32>) -> Vec<Item> {
    guard::foreground_root()
        .filter(|window| guard::allowed(*window, owner).is_ok())
        .map_or_else(Vec::new, |window| uia.list(window))
}

/// The listed control whose middle a click at `at` was given: Holo2 mostly copies the place from
/// the list instead of picking the number, and such a click is read again before it too.
fn listed_at(centres: impl Iterator<Item = (i32, i32)>, at: (i32, i32)) -> Option<usize> {
    centres
        .map(|(x, y)| (x - at.0).abs().max((y - at.1).abs()))
        .enumerate()
        .filter(|(_, far)| *far <= SAME_POINT)
        .min_by_key(|(_, far)| *far)
        .map(|(i, _)| i)
}

/// Points a click at where its listed control is now; false, with a note for the model, when a
/// click would not reach that control any more.
fn aim(step: &mut Step, item: Option<&Item>, uia: &Uia, course: &mut Course) -> bool {
    let Some(item) = item else {
        return true;
    };
    match uia.again(item) {
        Some((x, y)) => {
            *step = Step::Click { x, y };
            true
        }
        None => {
            course.history.push(lost(item.role, &item.name));
            false
        }
    }
}

/// The model's note of a listed control that was not clicked.
fn lost(role: &str, name: &str) -> String {
    format!("{role} {name:?} is gone, changed or covered and was not clicked; look again")
}

/// Where a step's click goes.
fn point(step: &Step) -> Option<(i32, i32)> {
    match step {
        Step::Click { x, y } => Some((*x, *y)),
        _ => None,
    }
}

/// Waits for what a sent step does to the screen, which was `before`.
fn effect(
    before: Signature,
    wait: fn(Signature) -> Settling,
    overlay: &Overlay,
) -> Result<Effect, End> {
    let after = settle(wait(before.clone()), overlay);
    if overlay.stopped() {
        return Err(stopped());
    }
    Ok(Effect { before, after })
}

/// Answers a question about the screen: one look, at most two answers, and no path to any input.
/// Only `done` with its text is taken, whatever the model or the screen says. The user's touch does
/// not pause it, as nothing is done to the screen; Esc and "dur" stop it.
pub fn look(goal: &str, server: &mut Server, overlay: &Overlay) -> End {
    if let Err(why) = guard::environment() {
        return End::Stopped(why);
    }
    let prepared = screen::capture().and_then(|shot| screen::prepare(&shot, server.model.coords));
    let (jpeg, frame) = match prepared {
        Ok(p) => p,
        Err(why) => return End::Failed(why),
    };
    for again in [false, true] {
        let body = screen::look_request(goal, &jpeg, again);
        let reply = match ask(server, body, ANSWER_TIMEOUT, &|| overlay.stopped()) {
            Some(Ok(reply)) => reply,
            Some(Err(why)) => return End::Failed(why),
            None => return stopped(),
        };
        if let Some(answer) = answer_of(&reply, &frame) {
            return End::Done(Some(answer));
        }
    }
    End::Failed("model soruyu yanıtlayamadı".into())
}

/// The text of a `done` answer; `None` for anything else, an action above all.
fn answer_of(reply: &str, frame: &Frame) -> Option<String> {
    match crate::action::parse(reply, frame) {
        Ok(Step::Done(answer)) => answer,
        _ => None,
    }
}

fn stuck() -> End {
    End::Failed("aynı adım üç kez sonuçsuz kaldı".into())
}

fn stopped() -> End {
    End::Stopped("kullanıcı durdurdu".into())
}

/// Waits until no mouse button is down, as one would turn the glide into a drag; not for long, as
/// [`decide`] drops the step if one still is.
fn let_go(overlay: &Overlay) {
    let since = Instant::now();
    while overlay::held() && !overlay.halted() && since.elapsed() < LET_GO {
        std::thread::sleep(POLL);
    }
}

/// Waits while the user has the screen, at most `left`; why the run ends, if it does.
fn pause(overlay: &Overlay, host: &mut dyn Host, left: Duration) -> Option<End> {
    host.note("Duraklatıldı · bırakınca devam eder · Esc durdurur");
    let since = Instant::now();
    while !overlay.resume() {
        if overlay.stopped() {
            return Some(stopped());
        }
        if since.elapsed() > left {
            return Some(End::Stopped("kullanıcı devraldı".into()));
        }
        std::thread::sleep(POLL);
    }
    host.note("Devam ediyor…");
    None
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

/// Starts the app the model named, once resolved to an allowed one and, unless it is one of the few
/// built-in ones, approved; returns the screen right before it, or `None` when the user took over
/// or changed the goal and nothing was started.
fn open(
    name: &str,
    overlay: &Overlay,
    host: &mut dyn Host,
    course: &mut Course,
) -> Result<Option<Signature>, End> {
    let app = crate::apps::resolve(name).map_err(End::Failed)?;
    if overlay.paused() {
        return Ok(None);
    }
    if !app.built_in {
        let asking = Instant::now();
        let yes = host.approve(&app.question());
        course.asked += asking.elapsed();
        if overlay.stopped() {
            return Err(stopped());
        }
        if !yes {
            return Err(End::Stopped("onay verilmedi".into()));
        }
    }
    let before = Signature::of(&screen::capture().map_err(End::Failed)?);
    match decide(Now {
        moved: false,
        checked: guard::environment(),
        redirected: course.redirect(host),
        // Nothing is clicked, so a held button changes nothing.
        button: false,
        paused: overlay.paused(),
        stopped: overlay.stopped(),
    }) {
        Go::Send => {}
        Go::Retry => return Ok(None),
        Go::End(end) => return Err(end),
    }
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
    halted: &dyn Fn() -> bool,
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
        if halted() {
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

/// The step as the user reads it: with what is clicked by name where it has one.
/// Another app chose that name, so an approval shows it only where it adds a question.
fn shown(step: &Step, label: Option<&str>) -> String {
    match (step, label) {
        (Step::Click { .. }, Some(label)) => match label.chars().last() {
            // The noun's ending: "düğmesine", "kutusuna".
            Some('ı' | 'u') => format!("{label}na tıkla"),
            Some('i') => format!("{label}ne tıkla"),
            _ => format!("tıkla: {label}"),
        },
        _ => describe(step),
    }
}

/// "ctrl+s" as "Ctrl+S".
fn key_name(name: &str) -> String {
    let part = |part: &str| part[..1].to_ascii_uppercase() + &part[1..];
    name.split('+').map(part).collect::<Vec<_>>().join("+")
}

fn describe(step: &Step) -> String {
    match step {
        Step::Click { x, y } => format!("tıkla ({x}, {y})"),
        Step::Type(text) => format!("yaz \"{text}\""),
        Step::Key(combo) => format!("{} tuşuna bas", key_name(&combo.name)),
        Step::Scroll { notches, .. } => format!("kaydır {notches}"),
        Step::Open(name) => format!("aç: {name}"),
        Step::Point { x, y, .. } => format!("göster ({x}, {y})"),
        Step::Done(_) => "bitti".into(),
        Step::Fail(why) => format!("başaramadı: {why}"),
    }
}

/// The step as the model wrote it, in its own coordinates, for its history; a listed control by
/// name, as its number is another one the next time.
fn model_note(step: &Step, item: Option<&Item>, frame: &Frame) -> String {
    if let Some(item) = item {
        return format!("clicked {} {:?}", item.role, item.name);
    }
    match step {
        Step::Click { x, y } => {
            let (mx, my) = to_model(*x, *y, frame);
            format!("clicked ({mx}, {my})")
        }
        Step::Type(text) => format!("typed {text:?}"),
        Step::Key(combo) => format!("pressed {}", combo.name),
        Step::Scroll { x, y, notches } => {
            let (mx, my) = to_model(*x, *y, frame);
            format!("scrolled {notches} at ({mx}, {my})")
        }
        Step::Open(name) => format!("opened {name:?}"),
        Step::Point { .. } | Step::Done(_) | Step::Fail(_) => String::new(),
    }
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
    fn a_look_refuses_every_action() {
        let frame = Frame {
            image: (100, 100),
            screen: (100, 100),
            coords: crate::action::Coords::Pixels,
        };
        for reply in [
            r#"{"action":"click","x":1,"y":1}"#,
            r#"{"action":"pick","n":1}"#,
            r#"{"action":"type","text":"calc"}"#,
            r#"{"action":"open","app":"Notepad"}"#,
            r#"{"action":"scroll","x":1,"y":1,"dy":-3}"#,
            r#"{"action":"key","combo":"enter"}"#,
            r#"{"action":"point","x":1,"y":1}"#,
            r#"{"action":"fail","reason":"x"}"#,
            r#"{"action":"done"}"#,
            "click here",
        ] {
            assert_eq!(answer_of(reply, &frame), None, "{reply}");
        }
        assert_eq!(
            answer_of(r#"{"action":"done","answer":"Disk dolu."}"#, &frame),
            Some("Disk dolu.".into())
        );
    }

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
        let mut course = Course::default();
        let mut taken = |host: &mut Said| {
            let approved = Some(guard::Win::default());
            course.target = approved;
            let any = course.redirect(host);
            // The window is asked for again only after a new wish.
            assert_eq!(course.target, if any { None } else { approved });
            (any, course.history.clone())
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
    fn a_takeover_ends_the_approval_and_is_told_once() {
        let mut course = Course::default();
        for _ in 0..2 {
            course.target = Some(guard::Win::default());
            course.took_over();
            assert_eq!(course.target, None);
            assert_eq!(course.history, [TOOK_OVER]);
        }
        course.history.push("clicked (1, 2)".into());
        course.took_over();
        assert_eq!(course.history.len(), 3);
    }

    #[test]
    fn a_step_dropped_for_its_focus_is_told_once_in_a_row() {
        let mut course = Course::default();
        let typing = Step::Type("a".into());
        let enter = Step::Key(crate::action::combo_of("enter").unwrap());
        for step in [&typing, &typing, &enter, &enter, &typing] {
            course.dropped(step);
        }
        let typed = "the focus changed, nothing was typed; click the field first";
        let pressed = "the focus changed, no key was pressed; click the control first";
        assert_eq!(course.history, [typed, pressed, typed]);
    }

    #[test]
    fn typed_text_is_shown_only_for_the_window_it_is_in() {
        let a = guard::Win::default();
        let mut b = a;
        b.hwnd = HWND(1 as _);
        let (click, text) = (Step::Click { x: 1, y: 2 }, Step::Type("merhaba".into()));
        let key = |name| Step::Key(crate::action::combo_of(name).unwrap());
        let mut course = Course::default();
        course.sent(&text, a, false);
        assert_eq!(course.typed_in(a), Some("merhaba"));
        assert_eq!(course.typed_in(b), None, "Enter there does not act on it");
        for unasked in [&click, &key("tab")] {
            course.sent(unasked, a, false);
            assert_eq!(course.typed_in(a), Some("merhaba"), "{unasked:?}");
        }
        course.sent(&Step::Type("dünya".into()), a, false);
        assert_eq!(course.typed_in(a), Some("merhaba · dünya"));
        course.sent(&key("enter"), a, true);
        assert_eq!(course.typed_in(a), None, "the key's question showed it");
        course.sent(&text, a, false);
        course.sent(&click, b, false);
        assert_eq!((course.typed_in(a), course.typed_in(b)), (None, None));
        for _ in 0..9 {
            course.sent(&Step::Type("ş".repeat(200)), a, false);
        }
        assert_eq!(course.typed_in(a).unwrap().chars().count(), 2 * MAX_TYPED);
    }

    #[test]
    fn a_command_without_effect_is_told_so() {
        let white = Signature::of(&image::RgbImage::from_pixel(64, 36, image::Rgb([255; 3])));
        let black = Signature::of(&image::RgbImage::new(64, 36));
        let told = |after: Option<&Signature>| {
            did(&Effect {
                before: white.clone(),
                after: after.cloned(),
            })
        };
        assert_eq!(told(Some(&black)), "Yapıldı.");
        assert_eq!(told(None), "Yapıldı.");
        assert_eq!(
            told(Some(&white)),
            "Yapıldı, ama ekranda bir şey değişmedi."
        );
    }

    #[test]
    fn a_click_on_the_middle_of_a_listed_control_is_meant_for_it() {
        let at = |x, y| listed_at([(100, 100), (108, 100), (500, 40)].into_iter(), (x, y));
        assert_eq!(at(101, 98), Some(0));
        assert_eq!(at(105, 100), Some(1), "the nearer one");
        assert_eq!(at(506, 46), Some(2));
        assert_eq!(at(507, 40), None);
        assert_eq!(listed_at(std::iter::empty(), (0, 0)), None);
    }

    #[test]
    fn a_request_that_is_too_long_is_cut_and_sent_once_more() {
        let history: Vec<String> = (1..=9).map(|i| format!("adım{i}")).collect();
        let run = |replies: Vec<Result<String, String>>| {
            let mut lines = vec!["#1 button \"Kaydet\" 1 1".to_owned()];
            let mut sent = Vec::new();
            let mut replies = replies.into_iter();
            let reply = fitting(&history, &mut lines, |history, lines| {
                sent.push((history.len(), lines.len()));
                replies.next()
            });
            (reply, sent, lines.len())
        };
        let full = || Err(TOO_LONG.to_owned());
        let ok = || Ok("{}".to_owned());
        assert_eq!(run(vec![ok()]), (Some(ok()), vec![(9, 1)], 1));
        assert_eq!(
            run(vec![full(), ok()]),
            (Some(ok()), vec![(9, 1), (3, 0)], 0)
        );
        assert_eq!(run(vec![full(), full()]).0, Some(full()), "only once more");
        let other = || Err("HTTP 500".to_owned());
        assert_eq!(run(vec![other()]), (Some(other()), vec![(9, 1)], 1));
    }

    #[test]
    fn what_is_asked_follows_fixed_rules() {
        let key = |name| Step::Key(crate::action::combo_of(name).unwrap());
        let click = || Step::Click { x: 1, y: 2 };
        let scroll = Step::Scroll {
            x: 1,
            y: 2,
            notches: -3,
        };
        // (step, in an approved window, in any other)
        for (step, approved, other) in [
            (click(), Consent::Free, Consent::Window),
            (Step::Type("a".into()), Consent::Free, Consent::Step),
            (scroll, Consent::Free, Consent::Step),
            (key("tab"), Consent::Free, Consent::Step),
            (key("pagedown"), Consent::Free, Consent::Step),
            (key("shift+tab"), Consent::Step, Consent::Step),
            (key("enter"), Consent::Step, Consent::Step),
            (key("space"), Consent::Step, Consent::Step),
            (key("delete"), Consent::Step, Consent::Step),
            (key("backspace"), Consent::Step, Consent::Step),
            (key("ctrl+s"), Consent::Step, Consent::Step),
            (key("f5"), Consent::Step, Consent::Step),
        ] {
            assert_eq!(consent(&step, true, false), approved, "{step:?}");
            assert_eq!(consent(&step, false, false), other, "{step:?}");
        }
        for approved in [true, false] {
            assert_eq!(consent(&click(), approved, true), Consent::Control);
            // Tab went to "Sil"; a typed space would press it.
            let space = Step::Type(" ".into());
            assert_eq!(consent(&space, approved, true), Consent::Step);
        }
    }

    #[test]
    fn a_question_names_the_control_and_shows_what_was_typed() {
        let click = Step::Click { x: 1, y: 2 };
        let ask = |consent, step: &Step, risk| question(&consent, step, "Posta", risk, Some("a"));
        assert_eq!(
            ask(Consent::Control, &click, Some("\"Gönder\" düğmesi")),
            "\"Posta\" penceresinde \"Gönder\" düğmesi tıklansın mı? (yazılan: \"a\")"
        );
        assert_eq!(
            ask(Consent::Window, &click, None),
            "\"Posta\" penceresine tıklayıp yazsın mı? Bu pencere için bir daha sorulmaz."
        );
        assert_eq!(
            ask(
                Consent::Step,
                &Step::Type(" ".into()),
                Some("\"Sil\" düğmesi")
            ),
            "\"Posta\": yaz \" \" (odak: \"Sil\" düğmesi) (yazılan: \"a\") yapılsın mı?"
        );
        let enter = Step::Key(crate::action::combo_of("enter").unwrap());
        assert_eq!(
            ask(Consent::Step, &enter, None),
            "\"Posta\": Enter tuşuna bas (yazılan: \"a\") yapılsın mı?"
        );
        let key = |name, focus| {
            let step = Step::Key(crate::action::combo_of(name).unwrap());
            question(&Consent::Step, &step, "Posta", Some(focus), None)
        };
        assert_eq!(
            key("space", "\"Sil\" düğmesi"),
            "\"Posta\": Space tuşuna bas (odak: \"Sil\" düğmesi) yapılsın mı?"
        );
        assert_eq!(
            key("ctrl+s", "okunamadı"),
            "\"Posta\": Ctrl+S tuşuna bas (odak: okunamadı) yapılsın mı?"
        );
    }

    #[test]
    fn a_step_is_sent_only_when_nothing_speaks_against_it() {
        let retry = || Go::Retry;
        let changed = || Go::End(End::Stopped("değişti".into()));
        // (stopped, paused, redirected, button, moved, checks passed, what happens)
        for (stopped, paused, redirected, button, moved, passed, expected) in [
            (false, false, false, false, false, true, Go::Send),
            (false, false, false, false, false, false, changed()),
            (false, true, false, false, false, true, retry()),
            (false, false, true, false, false, true, retry()),
            (false, false, false, true, false, true, retry()),
            (false, false, false, false, true, true, retry()),
            // The user's own doing explains a failed check, and so does a popup over the control;
            // the next turn checks again.
            (false, true, false, false, false, false, retry()),
            (false, false, true, false, false, false, retry()),
            (false, false, false, true, false, false, retry()),
            (false, false, false, false, true, false, retry()),
            // A stop wins over all.
            (
                true,
                false,
                false,
                false,
                false,
                true,
                Go::End(super::stopped()),
            ),
            (
                true,
                true,
                true,
                true,
                true,
                false,
                Go::End(super::stopped()),
            ),
        ] {
            let now = Now {
                moved,
                checked: if passed {
                    Ok(())
                } else {
                    Err("değişti".into())
                },
                redirected,
                button,
                paused,
                stopped,
            };
            let case = (stopped, paused, redirected, button, moved, passed);
            assert_eq!(decide(now), expected, "{case:?}");
        }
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
