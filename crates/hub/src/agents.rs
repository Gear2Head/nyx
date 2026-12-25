//! Coding agents ask through the island: a permission request on the approval sheet, where only
//! a held "Onayla" of the user's own allows, and a question as its options, where only the
//! user's own click picks. Whatever else happens, nothing is decided and the agent asks in its
//! own terminal. See [`nyx_bridge`].

use std::{
    cell::RefCell,
    io::{Read, Write},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    time::{Duration, Instant},
};

use nyx_bridge::{
    hook::{self, Question, Request},
    sessions::{self, Sessions},
    setup, wire,
};
use nyx_kubra::approval::Verdict;
use serde_json::Value;
use slint::{Timer, TimerMode};

use crate::{hold, hold::Hold, island, mcp, settings};

const TICK: Duration = Duration::from_millis(50);
/// The most a request waits, all its sheets together; shorter than the hook's own wait.
const WAIT: Duration = Duration::from_secs(115);
const CALL_WAIT: Duration = Duration::from_secs(120);
/// The most of a hook's input that is read.
const MAX_INPUT: u64 = 1 << 19;
/// Lines of a question above its options, as `island.slint` lays them out.
const QUESTION_LINES: usize = 2;

type Answer = SyncSender<Option<Value>>;

struct Asking {
    project: String,
    input: Value,
    request: Request,
    picks: Vec<usize>,
    hold: Hold,
    /// The caller no longer waits.
    gone: Arc<AtomicBool>,
    answer: Answer,
}

thread_local! {
    static ASKING: RefCell<Option<Asking>> = const { RefCell::new(None) };
    static TICKER: Timer = Timer::default();
}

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
    let mut text = String::new();
    let read = std::io::stdin()
        .take(MAX_INPUT)
        .read_to_string(&mut text)
        .is_ok();
    let input = read.then(|| serde_json::from_str::<Value>(&text).ok());
    if let (Some(input), Ok(dir)) = (input.flatten(), settings::app_folder("Nyx")) {
        let wait = if status { TICK * 20 } else { CALL_WAIT };
        let out = wire::call(&dir, &input, wait);
        let line = if status {
            let quota = sessions::quota_line(sessions::quota(&input), 0);
            Some(format!("Nyx {quota}"))
        } else {
            out.map(|v| v.to_string())
        };
        if let Some(line) = line {
            // Nothing to do when the agent stopped listening.
            let _ = writeln!(std::io::stdout(), "{line}");
        }
    }
    std::process::exit(0);
}

/// Opens the endpoint for this run; without it the agents ask in their terminals.
pub fn start() {
    if cfg!(test) {
        return;
    }
    let Ok(dir) = settings::app_folder("Nyx") else {
        return;
    };
    let _ = wire::serve(&dir, |input, caller| {
        SESSIONS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .hear(&input);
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
    });
}

pub fn stop() {
    close(None);
    if let Ok(dir) = settings::app_folder("Nyx") {
        wire::stop(&dir);
    }
}

/// The "Ajanlar" window.
pub fn show() {
    if let Err(e) = nyx_bridge::window::show(&SESSIONS) {
        nyx_light::win::error_box(&format!("Ajanlar penceresi açılamadı: {e}"));
    }
}

/// A command with its real line breaks marked, apart from those the sheet makes.
fn permission_text(project: &str, tool: &str, detail: &str) -> Option<String> {
    let detail = detail.replace('\t', "    ").replace('\n', " ⏎\n");
    mcp::lay_out(&format!("{project} · {tool}\n{detail}"))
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
    let project = sessions::project(input["cwd"].as_str().unwrap_or_default()).to_owned();
    // One at a time; a dropped `answer` leaves the other to its terminal.
    if ASKING.with_borrow(Option::is_some) || !fits(&project, &request) {
        return;
    }
    let asking = Asking {
        project,
        input,
        request,
        picks: Vec::new(),
        hold: Hold::new(Instant::now()),
        gone,
        answer,
    };
    if sheet(&asking) {
        ASKING.set(Some(asking));
        TICKER.with(|timer| timer.start(TimerMode::Repeated, TICK, tick));
    }
}

/// Shows the sheet for where `asking` stands.
fn sheet(asking: &Asking) -> bool {
    match &asking.request {
        Request::Permission { tool, detail } => permission_text(&asking.project, tool, detail)
            .is_some_and(|text| island::agent_sheet(&text, &asking.project, &[])),
        Request::Questions(list) => list
            .get(asking.picks.len())
            .and_then(question_text)
            .is_some_and(|(text, options)| island::agent_sheet(&text, &asking.project, &options)),
    }
}

fn tick() {
    let now = Instant::now();
    let covered = island::covered_now();
    let next = ASKING.with_borrow_mut(|asking| {
        asking.as_mut().map(|a| {
            let gone = a.gone.load(Ordering::SeqCst);
            (gone, a.hold.at(now), a.hold.focus)
        })
    });
    match next {
        None => TICKER.with(Timer::stop),
        Some((true, ..)) => close(None),
        Some(_) if covered => close(None),
        Some((_, Verdict::Waiting { held, left }, focus)) => island::sheet_shows(held, left, focus),
        Some((_, Verdict::Approved, _)) => close(Some(hook::decision(true))),
        Some((_, Verdict::TimedOut, _)) => close(None),
    }
}

/// Takes the sheet down and answers; `None` leaves it to the terminal.
fn close(out: Option<Value>) {
    let Some(asking) = ASKING.take() else { return };
    TICKER.with(Timer::stop);
    island::sheet_closed();
    // Fails only when the caller no longer waits.
    let _ = asking.answer.try_send(out);
}

/// "İptal" on a permission request says no; Esc or a new display only puts the sheet away.
pub fn cancel(why: &str) {
    let permission = ASKING.with_borrow(|a| {
        a.as_ref()
            .is_some_and(|a| matches!(a.request, Request::Permission { .. }))
    });
    close((why == "İptal" && permission).then(|| hook::decision(false)));
}

pub fn press() {
    with_hold(|hold| hold.press(Instant::now()));
}

pub fn release() {
    with_hold(Hold::release);
}

/// A key on the sheet. It may be one typed at a terminal as the sheet came up, so Enter on the
/// first button only puts the sheet away; a question has no other button.
pub fn key(key: u16) {
    let question = ASKING.with_borrow(|a| {
        a.as_ref()
            .is_some_and(|a| matches!(a.request, Request::Questions(_)))
    });
    let away = if question {
        key != u16::from(b'\t')
    } else {
        with_hold(|hold| hold.key(key, Instant::now())) == Some(true)
    };
    if away {
        close(None);
    }
}

/// A press on option `row`; it counts only for the user's own click.
pub fn pick(row: i32) {
    if hold::clicked() {
        picked(row);
    }
}

fn picked(row: i32) {
    let Some(mut asking) = ASKING.take() else {
        return;
    };
    let Request::Questions(list) = &asking.request else {
        return ASKING.set(Some(asking));
    };
    let Ok(row) = usize::try_from(row) else {
        return ASKING.set(Some(asking));
    };
    asking.picks.push(row);
    if asking.picks.len() < list.len() {
        asking.hold = Hold::new(Instant::now());
        let shown = sheet(&asking);
        ASKING.set(Some(asking));
        if !shown {
            close(None);
        }
        return;
    }
    let out = hook::answers(&asking.input, list, &asking.picks);
    ASKING.set(Some(asking));
    close(out);
}

fn with_hold<R>(f: impl FnOnce(&mut Hold) -> R) -> Option<R> {
    ASKING.with_borrow_mut(|asking| asking.as_mut().map(|a| f(&mut a.hold)))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use serde_json::json;

    use super::*;

    /// A request on the sheet, without the island.
    fn asked(request: Request) -> Receiver<Option<Value>> {
        let (answer, answers) = mpsc::sync_channel(1);
        ASKING.set(Some(Asking {
            project: "nyx".into(),
            input: json!({"tool_input": {}}),
            request,
            picks: Vec::new(),
            hold: Hold::new(Instant::now()),
            gone: Arc::default(),
            answer,
        }));
        answers
    }

    fn permission() -> Request {
        Request::Permission {
            tool: "Bash".into(),
            detail: "ls".into(),
        }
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
        assert_eq!(answers.recv(), Ok(Some(hook::decision(false))));
        // Enter on İptal only puts it away.
        let answers = asked(permission());
        key(13);
        assert_eq!(answers.recv(), Ok(None));
    }

    #[test]
    fn a_click_that_is_not_the_users_own_picks_nothing() {
        let answers = asked(Request::Questions(vec![Question {
            text: "?".into(),
            options: vec![("A".into(), String::new())],
        }]));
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
        let long = "x".repeat(400);
        assert!(permission_text("p", "Bash", &long).is_none());
        assert!(
            permission_text("p", "Bash", "a\nb")
                .unwrap()
                .contains("a ⏎\nb")
        );
        let question = Question {
            text: "?".into(),
            options: vec![("y".repeat(80), String::new())],
        };
        assert!(question_text(&question).is_none());
    }
}
