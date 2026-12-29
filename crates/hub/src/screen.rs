//! The screen agent from Nyx. "Ekranda …", "Ekrandaki …" or "Bilgisayarda …" starts
//! `nyxfall.exe --nyx` (next to nyx.exe) on demand and hands it the goal, or changes the goal of
//! the task that runs. A question that can only be about the screen ("bu hata ne") needs no such
//! word and is look-only: nyxfall answers it and touches nothing. It is a child in a kill-on-close job, so a crash or its VRAM stays apart
//! from Nyx. Its steps show in the voice pill with progress and the
//! stop hint, its approvals on the island's sheet, where only a held "Onayla" approves and voice
//! can only cancel. "Dur", İptal or Esc stops a task; the model stays loaded five minutes after
//! the last one, and "kapan" unloads it at once.
//!
//! Every line from the child is checked here: one JSON event of a known kind, bounded in length
//! and count, in an order that fits the task. Anything else ends the child.

use std::{
    cell::RefCell,
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use nyx_kubra::approval::Verdict;
use nyx_light::ui::NyxState;
use nyx_voice::job::{self, Job};
use serde::Deserialize;
use slint::{Timer, TimerMode};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::{hold::Hold, island, voice};

/// Words that start a task when they open the sentence.
const TRIGGERS: &[&str] = &["ekranda", "ekrandaki", "bilgisayarda"];
/// These do too, but only before an order or a question: "ekranımda çatlak oluşmuş" is talk.
const MINE: &[&str] = &["ekranimda", "ekranimdaki"];
/// The orders a goal of [`MINE`] may end with, besides [`voice::ORDERS`]; folded.
const SCREEN_ORDERS: &[&str] = &[
    "tikla", "bas", "bul", "doldur", "yaz", "sil", "kaydet", "sec", "indir", "yukle", "gonder",
    "kaydir", "kopyala", "yapistir", "ekle", "cikar", "duzelt", "tasi", "isaretle", "onayla",
    "buyut", "kucult", "temizle", "kaldir", "yenile", "ozetle", "acikla", "cevir", "et",
];
/// What "git", "et" and "kaydet" become in "gider misin"; no other order here changes its end.
const SOFTENED: &[&str] = &["gid", "ed", "kayded"];
/// Words that stop a running task.
const STOP_WORDS: &[&str] = &[
    "dur",
    "durdur",
    "durur",
    "kapan",
    "iptal",
    "vazgec",
    "vazgectim",
    "yeter",
];
/// Words that cancel its approval; voice can do nothing else there.
const CANCEL_WORDS: &[&str] = &["iptal", "vazgec", "dur", "hayir"];
/// Words that may come before a stop word without making it another command ("hey nyx dur").
const STOP_FILLERS: &[&str] = &["tamam", "lutfen", "hey", "nyx", "artik", "hemen", "bir"];
/// Words that carry no meaning at the end of a sentence ("… aç lütfen").
const TAIL_FILLERS: &[&str] = &[
    "lutfen", "nyx", "bakalim", "hemen", "simdi", "sunu", "bunu", "biraz", "artik", "ya", "be",
    "hadi",
];
/// One of these anywhere asks something: "hangi dosyalar görünüyor".
const ASKING_ANYWHERE: &[&str] = &["hangi", "kac"];
/// One of these among the last two words does: "ne yazıyor", "kaydet düğmesi nerede".
const QUESTION_WORDS: &[&str] = &[
    "ne", "neler", "nelerdir", "nedir", "nerede", "nereden", "neresi", "hangisi", "kim", "nasil",
    "neden", "niye",
];
/// One of these as the last word does too: "hata var mı".
const QUESTION_PARTICLES: &[&str] = &[
    "mi", "mu", "miyim", "muyum", "misin", "musun", "miyiz", "muyuz", "misiniz", "musunuz",
    "midir", "mudur", "miydi", "muydu",
];
/// These exclaim: "ne kadar çok reklam var".
const EXCLAIMING: &[[&str; 2]] = &[
    ["ne", "kadar"],
    ["ne", "guzel"],
    ["ne", "bicim"],
    ["ne", "cok"],
    ["kim", "bilir"],
];
/// The last words of talk, not of an order: "ekranda çok güzel bir şey var".
const TALK_WORDS: &[&str] = &["var", "yok", "degil", "iste", "ki"];
/// Endings of a last word that tell of something going on or done ("oynuyorum", "sildi").
const TALK_ENDINGS: &[&str] = &[
    "yor", "yorum", "yoruz", "yorsun", "yorlar", "yordu", "mis", "mus", "di", "du", "ti", "tu",
];
/// Words that change nothing about a question of the screen.
const ASK_FILLERS: &[&str] = &[
    "nyx", "hey", "bana", "acaba", "ya", "peki", "lutfen", "simdi",
];
/// What may be asked about a thing that is pointed at ("bu hata …").
const ABOUT_IT: &[&str] = &[
    "ne",
    "nedir",
    "ne demek",
    "ne diyor",
    "ne anlama geliyor",
    "neden cikti",
    "niye cikti",
    "neden cikiyor",
    "niye cikiyor",
    "neden acildi",
    "niye acildi",
];
/// What may be asked to be done with it, in words only ("bu hatayı …").
const TELL_IT: &[&str] = &[
    "acikla",
    "aciklar misin",
    "aciklasana",
    "aciklayabilir misin",
    "anlat",
    "anlatir misin",
    "oku",
    "okur musun",
    "okusana",
    "okuyabilir misin",
];
/// What may be asked after "ekranı" or "ekranımı", besides [`TELL_IT`].
const SEE_IT: &[&str] = &["goruyor musun", "gorebiliyor musun", "gorebilir misin"];
/// What may be asked after "ekranda" or "ekranımda".
const ON_SCREEN: &[&str] = &[
    "ne var",
    "neler var",
    "ne yaziyor",
    "neler yaziyor",
    "ne goruyorsun",
    "neyi goruyorsun",
    "neler goruyorsun",
    "neleri goruyorsun",
    "ne gorunuyor",
    "ne oluyor",
    "neler oluyor",
];
/// The ends of an "ekranda …" goal that only asks. "Nerede" and "nasıl" are not among them: the
/// agent may point for those.
const ONLY_ASKS: &[&str] = &[
    "ne",
    "nedir",
    "neler",
    "nelerdir",
    "ne var",
    "neler var",
    "ne yaziyor",
    "neler yaziyor",
    "ne diyor",
    "ne demek",
    "ne goruyorsun",
    "neyi goruyorsun",
    "neler goruyorsun",
    "neleri goruyorsun",
    "ne gorunuyor",
    "ne oluyor",
    "neler oluyor",
    "var mi",
];
/// The longest goal nyxfall takes.
const MAX_GOAL: usize = 300;
/// The longest line read from the child, its text and how many lines one task may send.
const MAX_LINE: u64 = 4096;
const MAX_TEXT: usize = 600;
const MAX_LINES: u32 = 200;
/// The most steps a task may claim to have.
const MAX_STEPS: u32 = 50;
/// The model stays loaded this long after the last task.
const IDLE: Duration = Duration::from_secs(5 * 60);
/// The task's line comes back once the pill has been empty this long; until then a second click on
/// the mascot still listens, as the first one only clears the pill.
const EMPTY: Duration = Duration::from_secs(2);
/// A child that does not stop this long after being told is ended.
const STOP_GRACE: Duration = Duration::from_secs(3);
/// RAM per process in the job; llama-server keeps its weights in VRAM.
const RAM_LIMIT: usize = 8 << 30;
const TICK: Duration = Duration::from_millis(50);
/// A task silent this long is taken as hung: the model's first load (180 s) and one answer
/// (60 s) with room to spare.
const WATCHDOG: Duration = Duration::from_secs(300);

/// One line from the child, as [`parse`] checked it.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "event", rename_all = "lowercase", deny_unknown_fields)]
enum Event {
    Step { n: u32, of: u32, text: String },
    Note { text: String },
    Ask { id: u32, text: String },
    End { ok: bool, text: String },
}

/// What the reader thread reports.
enum Message {
    Event(Event),
    /// A line that broke the rules; the child is ended.
    Bad(String),
    /// Its output closed: it exited or crashed.
    Gone,
}

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    Running {
        /// Since when the child was told to stop.
        stopping: Option<Instant>,
    },
    Asking {
        id: u32,
        hold: Hold,
    },
}

pub(crate) struct Proc {
    child: Child,
    pub(crate) stdin: ChildStdin,
    /// Closing the job ends the child and its llama-server.
    job: Option<Job>,
}

impl Drop for Proc {
    fn drop(&mut self) {
        // The job goes first and kills everything in it, so the wait below cannot hang.
        drop(self.job.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct State {
    proc: Option<Proc>,
    stage: Stage,
    /// Messages of an earlier child are ignored.
    generation: u64,
    /// The running task only answers a question, so nothing can change its goal.
    looking: bool,
    /// When the running task last sent a line, for the watchdog.
    last: Option<Instant>,
    /// What the running task last said, and since when the pill shows nothing in its place.
    line: String,
    empty: Option<Instant>,
    /// The request the task is of, as [`voice::why`] counts them.
    request: u64,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static TICKER: Timer = Timer::default();
    static UNLOAD: Timer = Timer::default();
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with_borrow_mut(f)
}

/// The goal in a sentence that opens with a trigger word, as said; `None` for any other sentence
/// or one with fewer than two words after the trigger.
pub fn goal(text: &str) -> Option<&str> {
    let text = text.trim_start();
    let first = text.split_whitespace().next()?;
    let word = nyx_intent::fold(first);
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    let mine = MINE.contains(&word);
    if !mine && !TRIGGERS.contains(&word) {
        return None;
    }
    let rest =
        text[first.len()..].trim_matches(|c: char| c.is_whitespace() || ",.:;!?".contains(c));
    (rest.split_whitespace().count() >= 2 && (!mine || clear(rest))).then_some(rest)
}

/// Whether a goal can only be an order or a question: it ends in one ("… aç", "… açsana",
/// "… açar mısın", "… nerede").
fn clear(goal: &str) -> bool {
    let mut words = words(goal);
    while words
        .pop_if(|w| TAIL_FILLERS.contains(&w.as_str()))
        .is_some()
    {}
    let polite = words
        .pop_if(|w| ["misin", "musun", "misiniz", "musunuz"].contains(&w.as_str()))
        .is_some();
    let ordered = words.last().is_some_and(|last| {
        let ends = |order: &str| {
            last.strip_prefix(order).is_some_and(|end| match end {
                "" | "sana" | "sene" => !polite,
                _ => polite && end.ends_with('r') && end.len() <= "yabilir".len(),
            })
        };
        SCREEN_ORDERS.iter().any(|order| ends(order))
            || polite && SOFTENED.iter().any(|order| ends(order))
            || voice::ORDERS
                .iter()
                .any(|order| ends(&nyx_intent::fold(order)))
    });
    ordered || only_asks(goal) || !polite && words.last().is_some_and(|w| w == "nerede")
}

fn has_word(text: &str, words: &[&str]) -> bool {
    nyx_intent::fold(text)
        .split_whitespace()
        .any(|word| words.contains(&word))
}

/// The words of `text`, folded, without punctuation.
fn words(text: &str) -> Vec<String> {
    nyx_intent::fold(text)
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_owned())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Whether `text` opens with a stop word, after fillers: "dur bir saniye", "hey nyx dur".
/// "Müziği durdur" or "zamanlayıcıyı iptal et" open with what they act on and go on to those
/// commands.
fn opens_with_stop(text: &str) -> bool {
    words(text)
        .iter()
        .find(|w| !STOP_FILLERS.contains(&w.as_str()))
        .is_some_and(|w| STOP_WORDS.contains(&w.as_str()))
}

/// Whether `words` ask something and exclaim nowhere.
fn asks(words: &[String]) -> bool {
    let one_of = |word: &String, list: &[&str]| list.contains(&word.as_str());
    let mut end = words.iter().rev().take(2);
    (words.last().is_some_and(|w| one_of(w, QUESTION_PARTICLES))
        || end.any(|w| one_of(w, QUESTION_WORDS))
        || words.iter().any(|w| one_of(w, ASKING_ANYWHERE)))
        && !words
            .windows(2)
            .any(|two| EXCLAIMING.iter().any(|e| e == two))
}

/// Whether `text` is one of the few questions that can only be about the screen, with no trigger
/// word: "bu hata ne", "ekranımda ne var", "ekranı oku".
pub fn question(text: &str) -> bool {
    let mut words = words(text);
    words.retain(|w| !ASK_FILLERS.contains(&w.as_str()));
    // "ne görüyorsun ekranımda" is "ekranımda ne görüyorsun".
    if matches!(
        words.last().map(String::as_str),
        Some("ekranda" | "ekranimda")
    ) {
        words.rotate_right(1);
    }
    let said = format!(" {} ", words.join(" "))
        .replace(" su anda ", " ")
        .replace(" su an ", " ");
    let Some((first, rest)) = said.trim().split_once(' ') else {
        return false;
    };
    match first {
        "ekrani" | "ekranimi" => TELL_IT.contains(&rest) || SEE_IT.contains(&rest),
        "ekrandakini" | "ekranimdakini" | "ekrandakileri" | "ekranimdakileri" => {
            TELL_IT.contains(&rest)
        }
        "ekranda" | "ekranimda" => ON_SCREEN.contains(&rest),
        "bu" | "su" => pointed(rest, &["hata", "uyari", "pencere"]),
        "ekrandaki" | "ekranimdaki" => pointed(rest, &["hata", "uyari", "pencere", "yazi"]),
        _ => false,
    }
}

/// Whether `rest` names one of `things`, maybe as its message or window, and asks about it.
fn pointed(rest: &str, things: &[&str]) -> bool {
    let (noun, asked) = rest.split_once(' ').unwrap_or((rest, ""));
    things.iter().any(|thing| {
        let Some(ending) = noun.strip_prefix(thing) else {
            return false;
        };
        let (second, after) = asked.split_once(' ').unwrap_or((asked, ""));
        match (ending, second) {
            ("", "mesaji" | "penceresi") => ABOUT_IT.contains(&after),
            ("", "mesajini" | "penceresini") => TELL_IT.contains(&after),
            ("", _) => ABOUT_IT.contains(&asked),
            ("yi", _) => TELL_IT.contains(&asked),
            _ => false,
        }
    })
}

/// Whether the goal of an "ekranda …" sentence clearly only asks, so it may be look-only: it ends
/// as a question of what is there does and orders nothing on the way ("aç da ne var").
fn only_asks(goal: &str) -> bool {
    let ordered = nyx_intent::normalize(goal).split_whitespace().any(|w| {
        (crate::voice::ORDERS.contains(&w) && w != "oku")
            || ["tıkla", "bas"].contains(&w)
            || ["ıp", "ip", "up", "üp"].iter().any(|end| w.ends_with(end))
    });
    let mut words = words(goal);
    while words
        .pop_if(|w| TAIL_FILLERS.contains(&w.as_str()) || ASK_FILLERS.contains(&w.as_str()))
        .is_some()
    {}
    let said = format!(" {}", words.join(" "));
    !ordered
        && ONLY_ASKS
            .iter()
            .any(|end| said.ends_with(&format!(" {end}")))
}

/// Whether a goal reads as talk rather than an order or a question: without the fillers at its
/// end it asks nothing, and its last word is one of [`TALK_WORDS`] or has one of
/// [`TALK_ENDINGS`]. Anything else is taken as an order, so a real goal is rather started than
/// dropped; the agent still asks before it acts.
fn talk(goal: &str) -> bool {
    let mut words = words(goal);
    while words
        .pop_if(|w| TAIL_FILLERS.contains(&w.as_str()))
        .is_some()
    {}
    words.last().is_none_or(|w| {
        !asks(&words)
            && (TALK_WORDS.contains(&w.as_str()) || TALK_ENDINGS.iter().any(|end| w.ends_with(end)))
    })
}

/// Whether the screen agent took `text`: a stop or a cancel for what it does, "kapan" to unload
/// it, a question about the screen, or a new goal, which changes the one of a running task. Anything else goes on to the other
/// commands. A goal the wake word brought (`wake`) must not read as talk, so chatter that woke
/// Nyx does not start the agent.
pub fn heard(text: &str, wake: bool) -> bool {
    enum Now {
        Idle(bool),
        Running,
        Asking,
    }
    let now = with(|s| match s.stage {
        Stage::Idle => Now::Idle(s.proc.is_some()),
        Stage::Running { .. } => Now::Running,
        Stage::Asking { .. } => Now::Asking,
    });
    match now {
        Now::Asking => {
            if has_word(text, CANCEL_WORDS) {
                cancel("ses");
            } else {
                // Not left at "Düşünüyorum…": voice only cancels here.
                voice::show(
                    NyxState::Idle,
                    "Onay ekranda; sesle yalnız iptal edilir.",
                    false,
                );
            }
            return true;
        }
        // "Kapan" ends the task and the model at once; the other stop words let it stop itself.
        Now::Running if opens_with_stop(text) && nyx_intent::fold(text) != "kapan" => {
            of_this_request();
            stop();
            return true;
        }
        Now::Idle(true) | Now::Running if nyx_intent::fold(text) == "kapan" => {
            unload();
            voice::show(NyxState::Happy, "Ekran modeli kapatıldı.", true);
            return true;
        }
        _ => {}
    }
    if question(text) {
        start(text.trim(), true);
        return true;
    }
    let Some(goal) = goal(text).filter(|goal| !wake || !talk(goal)) else {
        return false;
    };
    start(goal, only_asks(goal));
    true
}

/// The task goes on or ends as the last request wants it, so its end is that one's result.
fn of_this_request() {
    with(|s| s.request = voice::why::current());
}

/// Takes `text`, typed for the screen agent, as [`heard`] would after "ekranda".
pub fn typed(text: &str) {
    if running() && opens_with_stop(text) {
        of_this_request();
        return stop();
    }
    if asked().is_some() {
        return voice::show(NyxState::Idle, "Onay ekranda; önce onu yanıtla.", false);
    }
    let goal = goal(text).unwrap_or(text);
    start(goal, question(text) || only_asks(goal));
}

/// The line that hands nyxfall a goal; `look` forbids it every action.
fn goal_line(goal: &str, look: bool) -> String {
    let mut line = serde_json::json!({"cmd": "goal", "goal": goal});
    if look {
        line["look"] = true.into();
    }
    line.to_string()
}

fn start(goal: &str, look: bool) {
    if goal.chars().count() > MAX_GOAL || goal.chars().any(char::is_control) {
        return voice::show(NyxState::Error, "Bu hedef çok uzun.", true);
    }
    // A question never replaces a running goal, and a running question takes no new one.
    if !look && with(|s| matches!(s.stage, Stage::Running { stopping: None }) && !s.looking) {
        return redirect(goal);
    }
    // One that is stopping takes nothing new.
    if running() {
        return voice::show(NyxState::Error, "Ekranda zaten bir iş sürüyor.", true);
    }
    if island::covered_now() {
        return voice::show(NyxState::Error, "Tam ekranda ekran ajanı çalışmaz.", true);
    }
    // A question asks for no approval, so it needs no sheet.
    if !look && !island::enabled() {
        return voice::show(NyxState::Error, "Onay için dinamik adayı aç.", true);
    }
    UNLOAD.with(Timer::stop);
    // Its own model needs the room.
    voice::rest_models();
    if with(|s| s.proc.is_none()) {
        match spawn() {
            Ok(proc) => with(|s| s.proc = Some(proc)),
            Err(why) => return voice::show(NyxState::Error, &why, true),
        }
    }
    // The island leaves the screenshots before nyxfall can take its first one.
    island::task(Some(0.0));
    if !send(&goal_line(goal, look)) {
        unload();
        return voice::show(NyxState::Error, "Ekran ajanı başlamadı.", true);
    }
    with(|s| {
        s.stage = Stage::Running { stopping: None };
        s.looking = look;
        s.last = Some(Instant::now());
    });
    if !look {
        crate::journal::other();
    }
    of_this_request();
    ticking();
    let line = if look {
        "Ekrana bakıyorum…"
    } else {
        "Ekran ajanı hazırlanıyor…"
    };
    tell(line.into(), true);
}

/// Hands the running task what the user wants instead. Only its own "Yön değişti" says that it was
/// taken: the task may be over by then, or have been changed often enough.
fn redirect(goal: &str) {
    let line = serde_json::json!({"cmd": "say", "text": goal}).to_string();
    if !send(&line) {
        return gone("Ekran ajanına ulaşılamadı.");
    }
    of_this_request();
    tell(format!("İletiliyor: {goal}"), true);
}

/// Shows what the running task does, and keeps it for [`line_back`]; `ordered` as for
/// [`voice::task_line`].
fn tell(line: String, ordered: bool) {
    voice::task_line(&line, ordered);
    with(|s| s.line = line);
}

/// [`tell`] for what the task goes on with by itself: a result in the pill is read or heard first.
fn goes_on(line: String) {
    if voice::telling() {
        with(|s| s.line = line);
    } else {
        tell(line, false);
    }
}

/// Shows how the task ended, after a result still being told or waiting, which would cut it or be
/// cut by it.
fn ended(state: NyxState, line: &str) {
    voice::why::over(with(|s| s.request), state, line);
    if voice::telling() || voice::holding() {
        voice::timed_result(state, line.to_owned());
    } else {
        voice::why::aside(|| voice::show(state, line, true));
    }
}

/// Puts the task's line back once the answer to another command left the pill empty.
fn line_back(now: Instant) {
    if voice::occupied() {
        return with(|s| s.empty = None);
    }
    let line = with(|s| {
        let since = *s.empty.get_or_insert(now);
        (now.duration_since(since) >= EMPTY).then(|| s.line.clone())
    });
    if let Some(line) = line {
        voice::task_line(&line, false);
    }
}

/// Where the agent's program belongs, beside Nyx.
pub fn program() -> Result<std::path::PathBuf, String> {
    let nyx = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(nyx.with_file_name("nyxfall.exe"))
}

/// Starts nyxfall.exe in `mode`, in a job of its own.
pub(crate) fn child(mode: &str) -> Result<(Proc, ChildStdout), String> {
    crate::gate::pass("nyxfall")?;
    let exe = program()?;
    if !exe.is_file() {
        return Err("Ekran ajanı (nyxfall.exe) kurulu değil.".into());
    }
    let mut command = Command::new(&exe);
    command
        .args([mode, "--owner", &std::process::id().to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let (mut child, job) = job::spawn(&mut command, CREATE_NO_WINDOW, RAM_LIMIT)
        .map_err(|e| format!("Ekran ajanı başlatılamadı: {e}"))?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Err("Ekran ajanı başlatılamadı.".into());
    };
    let proc = Proc {
        child,
        stdin,
        job: Some(job),
    };
    Ok((proc, stdout))
}

/// Starts the child with its output read on a thread.
fn spawn() -> Result<Proc, String> {
    let (proc, stdout) = child("--nyx")?;
    let generation = with(|s| {
        s.generation += 1;
        s.generation
    });
    let reader = thread::Builder::new()
        .name("nyx-screen".into())
        .spawn(move || read(stdout, generation));
    reader.map_err(|_| "Ekran ajanı okunamadı.".to_owned())?;
    Ok(proc)
}

/// Reads the child's lines until it closes them or breaks a rule, and hands each to the UI
/// thread. Lines are bounded in length and, per task, in number.
fn read(stdout: ChildStdout, generation: u64) {
    let post = move |message: Message| {
        let _ = slint::invoke_from_event_loop(move || received(generation, message));
    };
    let mut reader = BufReader::new(stdout);
    let mut lines = 0;
    loop {
        let mut buf = Vec::new();
        match (&mut reader).take(MAX_LINE).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        lines += 1;
        let checked = if !buf.ends_with(b"\n") {
            Err("satır çok uzun".to_owned())
        } else if lines > MAX_LINES {
            Err("çok fazla satır".to_owned())
        } else {
            String::from_utf8(buf)
                .map_err(|_| "UTF-8 değil".to_owned())
                .and_then(|line| parse(&line))
        };
        match checked {
            Ok(event) => {
                if matches!(event, Event::End { .. }) {
                    lines = 0;
                }
                post(Message::Event(event));
            }
            Err(why) => return post(Message::Bad(why)),
        }
    }
    post(Message::Gone);
}

/// One line from the child, checked: a known event, its numbers in range and its text bounded,
/// with line breaks and other control characters turned into spaces.
fn parse(line: &str) -> Result<Event, String> {
    let mut event: Event =
        serde_json::from_str(line.trim()).map_err(|e| format!("bozuk satır: {e}"))?;
    if let Event::Step { n, of, .. } = event
        && (of == 0 || of > MAX_STEPS || n > of)
    {
        return Err("adım sayısı geçersiz".into());
    }
    let (Event::Step { text, .. }
    | Event::Note { text }
    | Event::Ask { text, .. }
    | Event::End { text, .. }) = &mut event;
    if text.chars().count() > MAX_TEXT {
        return Err("metin çok uzun".into());
    }
    *text = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_owned();
    if text.is_empty() {
        return Err("metin boş".into());
    }
    Ok(event)
}

/// A message of the reader thread of child `generation`.
fn received(generation: u64, message: Message) {
    if with(|s| s.generation) != generation {
        return;
    }
    match message {
        Message::Event(event) => on_event(event),
        Message::Bad(why) => gone(&format!("Ekran ajanı durduruldu: {why}.")),
        Message::Gone => {
            let code = with(|s| {
                s.proc
                    .as_mut()
                    .and_then(|p| p.child.try_wait().ok().flatten())
                    .and_then(|status| status.code())
            });
            let why = code.map_or_else(
                || "Ekran ajanı beklenmedik şekilde kapandı.".to_owned(),
                |code| format!("Ekran ajanı beklenmedik şekilde kapandı (kod {code})."),
            );
            gone(&why);
        }
    }
}

/// Whether the agent's process is up, so its model may already be on the GPU.
pub fn loaded() -> bool {
    with(|s| s.proc.is_some())
}

/// Whether a task runs or asks.
pub fn running() -> bool {
    !with(|s| matches!(s.stage, Stage::Idle))
}

fn on_event(event: Event) {
    with(|s| s.last = Some(Instant::now()));
    // Only a note may come while no task runs, as the child's answer to a bad line.
    if !running() && !matches!(event, Event::Note { .. }) {
        return received_bad("iş yokken olay geldi");
    }
    match event {
        Event::Step { n, of, text } => {
            let line = if n == 0 {
                text
            } else {
                format!("{n}/{of} · {text}")
            };
            island::task(Some(n as f32 / of as f32));
            if !with(|s| matches!(s.stage, Stage::Asking { .. })) {
                goes_on(line);
            }
        }
        Event::Note { text } => {
            if running() {
                goes_on(text);
            }
        }
        Event::Ask { id, text } => ask(id, &text),
        Event::End { ok, text } => {
            finish();
            let state = if ok { NyxState::Happy } else { NyxState::Error };
            ended(state, &text);
            UNLOAD.with(|timer| timer.start(TimerMode::SingleShot, IDLE, unload));
        }
    }
}

fn received_bad(why: &str) {
    let generation = with(|s| s.generation);
    received(generation, Message::Bad(why.to_owned()));
}

/// The child asks; the island's sheet shows the question, or it is refused when it cannot.
fn ask(id: u32, text: &str) {
    if with(|s| matches!(s.stage, Stage::Asking { .. })) {
        return received_bad("ikinci soru, ilki yanıtlanmadan");
    }
    let asking = with(|s| matches!(s.stage, Stage::Running { stopping: None }));
    if !asking {
        // A question while stopping or already asking is refused.
        return answer(id, false, "");
    }
    if !island::screen_sheet(text) {
        answer(id, false, "");
        return voice::show(
            NyxState::Error,
            "Onay gösterilemedi (tam ekran ya da başka bir onay açık); iş duruyor.",
            true,
        );
    }
    with(|s| {
        s.stage = Stage::Asking {
            id,
            hold: Hold::new(Instant::now()),
        }
    });
    voice::hold_shown();
    voice::show(NyxState::Idle, "", false);
    ticking();
}

/// Sends the answer to question `id`, and closes the sheet if it showed it.
fn answer(id: u32, yes: bool, said: &str) {
    let was_asking = with(|s| {
        let asking = matches!(s.stage, Stage::Asking { .. });
        if asking {
            s.stage = Stage::Running { stopping: None };
        }
        asking
    });
    if was_asking {
        island::sheet_closed();
        voice::task_line(said, true);
    }
    let line = serde_json::json!({"cmd": "answer", "id": id, "yes": yes}).to_string();
    if !send(&line) {
        gone("Ekran ajanına ulaşılamadı.");
    }
}

/// Writes one line to the child; false when it is gone.
fn send(line: &str) -> bool {
    with(|s| {
        s.proc.as_mut().is_some_and(|p| {
            p.stdin
                .write_all(format!("{line}\n").as_bytes())
                .and_then(|()| p.stdin.flush())
                .is_ok()
        })
    })
}

/// Tells a running task to stop; it is ended if it does not within [`STOP_GRACE`].
pub fn stop() {
    let stopping = with(|s| match &mut s.stage {
        Stage::Running { stopping } if stopping.is_none() => {
            *stopping = Some(Instant::now());
            true
        }
        Stage::Asking { .. } => true,
        _ => false,
    });
    if !stopping {
        return;
    }
    if let Some(id) = asked() {
        island::sheet_closed();
        with(|s| {
            s.stage = Stage::Running {
                stopping: Some(Instant::now()),
            }
        });
        let line = serde_json::json!({"cmd": "answer", "id": id, "yes": false}).to_string();
        send(&line);
    }
    if !send(r#"{"cmd":"stop"}"#) {
        return gone("Ekran ajanına ulaşılamadı.");
    }
    voice::task_line("Durduruluyor…", true);
    ticking();
}

/// The question on the sheet, if one waits for its answer.
pub fn asked() -> Option<u32> {
    with(|s| match s.stage {
        Stage::Asking { id, .. } => Some(id),
        _ => None,
    })
}

/// Whether a task runs that may click and type, which Windows takes for the user's own input.
pub fn acts() -> bool {
    running() && !with(|s| s.looking)
}

/// The task's island state goes; the child stays for the next goal.
fn finish() {
    let stage = with(|s| std::mem::take(&mut s.stage));
    if matches!(stage, Stage::Asking { .. }) {
        island::sheet_closed();
    }
    island::task(None);
}

/// The child is gone or must go: a running task ends with `why`.
fn gone(why: &str) {
    let was_running = running();
    unload();
    if was_running {
        ended(NyxState::Error, why);
    }
}

/// Ends the child and its model, and whatever task it had.
fn unload() {
    UNLOAD.with(Timer::stop);
    finish();
    let proc = with(|s| {
        s.generation += 1;
        s.proc.take()
    });
    drop(proc);
}

/// Gives the screen model's memory back, unless a task runs.
pub(crate) fn rest() {
    if !running() {
        unload();
    }
}

/// Ends everything at Nyx's exit.
pub fn end() {
    TICKER.with(Timer::stop);
    unload();
}

fn ticking() {
    TICKER.with(|timer| {
        if !timer.running() {
            timer.start(TimerMode::Repeated, TICK, tick);
        }
    });
}

fn tick() {
    enum Next {
        Nothing,
        Show(f32, u64, i32),
        Answer(u32, bool, &'static str),
        Kill,
        Hung,
        Line,
        Stop,
    }
    let now = Instant::now();
    let covered = island::covered_now();
    let next = with(|s| match &mut s.stage {
        Stage::Asking { id, .. } if covered => {
            Next::Answer(*id, false, "Tam ekran: onay iptal edildi.")
        }
        Stage::Asking { id, hold } => match hold.at(now) {
            Verdict::Waiting { held, left } => Next::Show(held, left, hold.focus),
            Verdict::Approved => Next::Answer(*id, true, "Onaylandı."),
            Verdict::TimedOut => Next::Answer(*id, false, "Onay süresi doldu."),
        },
        Stage::Running {
            stopping: Some(since),
        } if now.duration_since(*since) >= STOP_GRACE => Next::Kill,
        Stage::Running { stopping: Some(_) } => Next::Nothing,
        Stage::Running { stopping: None }
            if s.last
                .is_some_and(|last| now.duration_since(last) >= WATCHDOG) =>
        {
            Next::Hung
        }
        Stage::Running { .. } => Next::Line,
        Stage::Idle => Next::Stop,
    });
    match next {
        Next::Nothing => {}
        Next::Show(held, left, focus) => island::sheet_shows(held, left, focus),
        Next::Answer(id, yes, said) => answer(id, yes, said),
        Next::Kill => {
            unload();
            ended(NyxState::Happy, "Ekran ajanı durduruldu.");
        }
        Next::Hung => gone("Ekran ajanı yanıt vermedi; durduruldu."),
        Next::Line => line_back(now),
        Next::Stop => TICKER.with(Timer::stop),
    }
}

/// Cancels the question on the sheet, by `why`: a button, a key, Esc or voice.
pub fn cancel(_why: &str) {
    if let Some(id) = asked() {
        answer(id, false, "Reddedildi.");
    }
}

pub fn press() {
    with(|s| {
        if let Stage::Asking { hold, .. } = &mut s.stage {
            hold.press(Instant::now());
        }
    });
}

pub fn release() {
    with(|s| {
        if let Stage::Asking { hold, .. } = &mut s.stage {
            hold.release();
        }
    });
}

/// A key on the sheet: Tab, or Enter or Space on a button.
pub fn key(key: u16) {
    let cancel = with(|s| match &mut s.stage {
        Stage::Asking { hold, .. } => hold.key(key, Instant::now()),
        _ => false,
    });
    if cancel {
        self::cancel("klavye");
    }
}

/// Lets a task run, or none, for tests elsewhere in the hub.
#[cfg(test)]
pub fn run_for_test(on: bool) {
    with(|s| {
        *s = State::default();
        if on {
            s.stage = Stage::Running { stopping: None };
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
    fn only_a_sentence_opening_with_a_trigger_is_a_goal() {
        assert_eq!(goal("Ekranda Not Defteri'ni aç"), Some("Not Defteri'ni aç"));
        assert_eq!(
            goal("bilgisayarda, ayarlardan bluetooth'u aç."),
            Some("ayarlardan bluetooth'u aç")
        );
        assert_eq!(
            goal("  ekranda   hesap makinesini aç "),
            Some("hesap makinesini aç")
        );
        assert_eq!(goal("Ekranda ne yazıyor?"), Some("ne yazıyor"));
        assert_eq!(goal("ekrandaki hata ne diyor"), Some("hata ne diyor"));
        for no in [
            "ekrandaki",
            "ekrandaki yazı",
            "ekranda",
            "ekranda ara",
            "ekranı kilitle",
            "bu ekranda ne var",
            "ışıkları aç",
            "bilgisayarı kapat",
            "",
        ] {
            assert_eq!(goal(no), None, "{no}");
        }
    }

    #[test]
    fn my_screen_opens_a_goal_but_not_talk_about_it() {
        assert_eq!(
            goal("Ekranımda Not Defteri'ni aç"),
            Some("Not Defteri'ni aç")
        );
        assert_eq!(goal("ekranımdaki formu doldur"), Some("formu doldur"));
        for order in [
            "ekranımda ayarları bul lütfen",
            "ekranımdaki dosyayı açsana",
            "ekranımda ayarları açar mısın",
            "ekranımdaki yazıyı kopyalayabilir misin",
            "ekranımda kaydet düğmesi nerede",
            "ekranımda hata var mı",
            "ekranımdaki yazıyı özetle",
            "ekranımdaki metni özetler misin",
            "ekranımdaki grafiği açıkla",
            "ekranımdaki yazıyı Türkçeye çevir",
            "ekranımdaki yazıyı çevirebilir misin",
            "ekranımdaki formu kontrol et",
            "ekranımdaki formu kontrol etsene",
            "ekranımdaki formu kontrol eder misin",
            "ekranımdaki dosyayı kaydeder misin",
            "ekranımdaki dosyayı kaydedebilir misin",
            "ekranımda ayarlara gider misin",
        ] {
            assert!(goal(order).is_some(), "{order}");
        }
        for chatter in [
            "ekranımda çizik oluştu",
            "ekranımda bir leke var",
            "ekranımdaki filmi izliyorum",
            "ekranında çok güzel duruyor",
            "ekranında ayarları bul",
            "Ekranında ne varmış onun",
            "ekranımda bir şeyler oluyor galiba",
            "ekranında ne yazdığını okuyamadım",
            "ekranımda çatlak oluşmuş bugün",
            "ekranında reklam çıktı yine",
            "ekranımda sorun olabilir",
            "ekranımda çizik nasıl oldu",
            "ekranımda film açıktı",
            "ekranımda et yemeği tarifi çıktı",
            "ekranımdaki yazı devam eder",
            "ekranımda ne kadar toz var",
            "ekranımda oyun açık değil",
            "benim ekranımda sorun var",
        ] {
            assert_eq!(goal(chatter), None, "{chatter}");
            assert!(!question(chatter), "{chatter}");
        }
    }

    #[test]
    fn a_typed_goal_needs_no_trigger_and_a_stop_word_is_none() {
        let last = || voice::tests::shown().pop().unwrap_or_default();
        reset();
        voice::tests::shown();
        // Without the island nothing could be approved, so only a question goes on.
        typed("Not Defteri'ni aç");
        let why = island::line_for_test(
            "Tam ekranda ekran ajanı çalışmaz.",
            "Onay için dinamik adayı aç.",
        );
        assert_eq!(last(), why);
        typed("bu hatayı açıkla");
        assert_ne!(last(), "Onay için dinamik adayı aç.", "it only looks");
        run_for_test(true);
        typed("ne var");
        assert_eq!(last(), "Ekranda zaten bir iş sürüyor.");
        typed("dur");
        assert!(!running(), "without a child a stop ends the task");
        voice::show(NyxState::Idle, "", false);
        reset();
    }

    #[test]
    fn a_question_that_can_only_be_about_the_screen_needs_no_trigger() {
        for text in [
            "bu hata ne",
            "Bu hata ne demek?",
            "bu hatayı açıkla",
            "şu hata neden çıktı",
            "bu uyarı ne diyor",
            "bu pencere ne",
            "ekranımda ne var",
            "ekranı oku",
            "şu an ekranda ne yazıyor",
            "Nyx, bu hata ne ya?",
            "acaba bu hata mesajı ne diyor",
            "bana şu uyarıyı açıklar mısın",
            "ekrandaki yazıyı oku",
            "ekranımı okur musun",
            "neyi görüyorsun ekranımda",
            "ne görüyorsun ekranda",
            "Ekranımda ne var?",
            "şu anda ekranımda ne var",
            "ekranımı görebiliyor musun",
            "ekranımdakini oku",
            "ekranımdaki hata ne",
        ] {
            assert!(question(text), "{text}");
        }
        for text in [
            "bu ne demek",
            "bu ne",
            "hata bende",
            "bu hatayı bir daha yapma",
            "hata yaptım",
            "bu şarkı ne",
            "ne hatası",
            "ışıkta hata ne",
            "hata ne",
            "bu hata benim",
            "bu yazı ne",
            "bu pencereyi kapat",
            "ekranı kilitle",
            "ekranı kapat",
            "ekranda Not Defteri'ni aç",
            "bu hata ne zaman düzelecek",
            "ne güzel ekranımda",
            "ekranımda çizik var",
            "ekranımı kırdım",
            "ekranımı değiştireceğim",
            "ekranımı temizler misin",
            "ekranımdakini sil",
            "telefonun ekranında ne var",
            "ekranında ne var",
            "ne var ekranında",
            "neyi görüyorsun",
            "film ekranda ne güzel",
            "ekranımda",
            "",
        ] {
            assert!(!question(text), "{text}");
        }
    }

    #[test]
    fn only_a_goal_that_clearly_asks_is_look_only() {
        for goal in [
            "ne yazıyor",
            "hata ne diyor",
            "neler oluyor",
            "hata var mı",
            "ne var lütfen",
            "bu düğme ne",
        ] {
            assert!(only_asks(goal), "{goal}");
        }
        for goal in [
            "Not Defteri'ni aç",
            "chrome'u aç ne var",
            "indirilenlere tıklayıp ne var",
            "kaydet düğmesi nerede",
            "chrome'u açar mısın",
            "bunu kaydet",
        ] {
            assert!(!only_asks(goal), "{goal}");
        }
        assert_eq!(goal_line("x", false), r#"{"cmd":"goal","goal":"x"}"#);
        assert_eq!(
            goal_line("x", true),
            r#"{"cmd":"goal","goal":"x","look":true}"#
        );
    }

    #[test]
    fn stop_and_cancel_words_are_found_in_a_sentence() {
        assert!(has_word("Dur!", STOP_WORDS));
        assert!(has_word("tamam yeter", STOP_WORDS));
        assert!(has_word("Vazgeç", CANCEL_WORDS));
        assert!(!has_word("onayla", CANCEL_WORDS));
        assert!(!has_word("durum ne", STOP_WORDS));
    }

    #[test]
    fn a_stop_word_first_stops_a_task() {
        for stop in [
            "dur",
            "Dur!",
            "tamam yeter",
            "iptal et",
            "Vazgeç.",
            "lütfen durdur",
            "dur bir saniye",
            "hey nyx dur",
            "durdur şunu",
            "dur yapma",
            "yeter be",
            "durur musun",
        ] {
            assert!(opens_with_stop(stop), "{stop}");
        }
        for other in [
            "müziği durdur",
            "zamanlayıcıyı iptal et",
            "dinlemeyi durdur",
            "durum ne",
            "tamam",
            "",
        ] {
            assert!(!opens_with_stop(other), "{other}");
        }
    }

    #[test]
    fn a_wake_word_s_goal_must_not_read_as_talk() {
        for goal in [
            "Not Defteri'ni aç",
            "not defterini aç lütfen",
            "hesap makinesini açar mısınız",
            "ayarlardan bluetooth'u kapat.",
            "chrome'u kapat nyx",
            "youtube'da şarkı çal",
            "bu sayfayı kontrol et",
            "videoyu durdur",
            "sayfayı aşağı kaydır",
            "bunu özetle",
            "bunu kaydetsene",
            "ne yazıyor",
            "hata ne diyor",
            "ne var",
            "neler oluyor",
            "sorunlar nelerdir",
            "hangi dosyalar görünüyor",
            "kaç tane hata mesajı var",
            "uyarı var mıydı",
            "indirme sürüyor muydu",
            "kaydet düğmesi nerede",
            "kaydet düğmesi nerede duruyor",
            "hata var mı",
            "indirme bitti mi",
            "dosya silindi mi nyx",
            "bu düğme görünüyor mü",
            "bu hata önemli midir",
            "ne kadar yer kaldığını yaz",
        ] {
            assert!(!talk(goal), "{goal}");
        }
        for chatter in [
            "çok güzel bir şey var",
            "oyun oynuyorum biraz",
            "bir şey var ya",
            "dosyayı sildi",
            "lütfen",
            "ne kadar çok reklam var",
            "ne güzel bir şey var",
            "ne biçim oynuyor",
            "ne çok reklam var",
            "kim bilir ne yazıyor",
            "ne zamandır bu oyun oynanıyor",
            "biri var mı diye bakıyorum",
            "nefis bir oyun oynuyor",
        ] {
            assert!(talk(chatter), "{chatter}");
        }
    }

    #[test]
    fn lines_from_the_child_are_checked() {
        assert_eq!(
            parse(r#"{"event":"step","n":1,"of":15,"text":"aç: Notepad"}"#),
            Ok(Event::Step {
                n: 1,
                of: 15,
                text: "aç: Notepad".into()
            })
        );
        assert_eq!(
            parse(r#"{"event":"ask","id":2,"text":"Açılsın mı?\nHedef: x"}"#),
            Ok(Event::Ask {
                id: 2,
                text: "Açılsın mı? Hedef: x".into()
            })
        );
        assert_eq!(
            parse(r#"{"event":"end","ok":true,"text":"Hedefe ulaşıldı."}"#),
            Ok(Event::End {
                ok: true,
                text: "Hedefe ulaşıldı.".into()
            })
        );
        for bad in [
            "",
            "hello",
            r#"{"event":"step","n":16,"of":15,"text":"x"}"#,
            r#"{"event":"step","n":0,"of":0,"text":"x"}"#,
            r#"{"event":"step","n":1,"of":999,"text":"x"}"#,
            r#"{"event":"step","n":-1,"of":15,"text":"x"}"#,
            r#"{"event":"ask","id":1,"text":""}"#,
            r#"{"event":"ask","id":1,"text":"x","run":"calc"}"#,
            r#"{"event":"exec","cmd":"calc"}"#,
            r#"{"event":"end","ok":"yes","text":"x"}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let long = format!(
            r#"{{"event":"note","text":"{}"}}"#,
            "a".repeat(MAX_TEXT + 1)
        );
        assert!(parse(&long).is_err());
    }

    #[test]
    fn lines_match_what_nyxfall_writes() {
        // The same lines as nyxfall's own test of its output.
        for line in [
            r#"{"event":"step","n":1,"of":15,"text":"aç: Notepad"}"#,
            r#"{"event":"ask","id":3,"text":"?"}"#,
            r#"{"event":"end","ok":false,"text":"x"}"#,
            r#"{"event":"note","text":"n"}"#,
        ] {
            assert!(parse(line).is_ok(), "{line}");
        }
    }

    #[test]
    fn voice_only_cancels_a_question_and_stops_a_task() {
        reset();
        with(|s| {
            s.stage = Stage::Asking {
                id: 1,
                hold: Hold::new(Instant::now()),
            }
        });
        assert!(heard("onayla evet", false), "every word goes to the sheet");
        assert!(
            with(|s| matches!(s.stage, Stage::Asking { .. })),
            "voice never approves"
        );
        assert!(heard("iptal", false));
        assert!(
            !with(|s| matches!(s.stage, Stage::Asking { .. })),
            "cancelled"
        );
        reset();
        with(|s| s.stage = Stage::Running { stopping: None });
        assert!(!heard("sesi kıs", false), "other commands still work");
        assert!(heard("dur", false));
        reset();
        with(|s| s.stage = Stage::Running { stopping: None });
        assert!(!heard("ekranda çok güzel bir şey var", true), "talk");
        assert!(!heard("ekranda ne kadar çok reklam var", true), "talk");
        assert!(with(|s| matches!(s.stage, Stage::Running { .. })));
        assert!(heard("ekranda kırmızı olanı seç", true));
        // It went to the child, which this test does not have, so the task ends.
        assert!(with(|s| matches!(s.stage, Stage::Idle)));
        reset();
        assert!(!heard("kapan", false), "nothing to unload");
        reset();
    }

    #[test]
    fn a_task_s_line_comes_back_after_another_command() {
        reset();
        voice::show(NyxState::Idle, "", false);
        with(|s| {
            s.stage = Stage::Running { stopping: None };
            s.line = "3/15 · kaydır 3".into();
        });
        let now = Instant::now();
        line_back(now);
        assert!(!voice::occupied(), "a second click may still listen");
        line_back(now + EMPTY);
        assert!(voice::occupied(), "the line is back");
        // The pill filled and emptied again: the wait starts over.
        line_back(now + EMPTY);
        voice::show(NyxState::Idle, "", false);
        line_back(now + EMPTY * 2);
        assert!(!voice::occupied());
        reset();
    }

    #[test]
    fn a_timer_s_result_is_told_while_a_task_runs() {
        reset();
        voice::show(NyxState::Idle, "", false);
        with(|s| s.stage = Stage::Running { stopping: None });
        step(3);
        voice::tests::shown();
        voice::timed_result(NyxState::Happy, "Süre doldu.".into());
        assert_eq!(voice::tests::shown(), ["Süre doldu."]);
        // The next step leaves it to be read, and the pill comes back after it.
        step(4);
        assert_eq!(voice::tests::shown(), [""; 0]);
        voice::show(NyxState::Idle, "", false);
        let now = Instant::now();
        line_back(now);
        line_back(now + EMPTY);
        assert_eq!(voice::tests::shown(), ["", "4/15 · kaydır"]);
        assert!(with(|s| matches!(
            s.stage,
            Stage::Running { stopping: None }
        )));
        voice::show(NyxState::Idle, "", false);
        reset();
    }

    /// A step of the running task.
    fn step(n: u32) {
        on_event(Event::Step {
            n,
            of: 15,
            text: "kaydır".into(),
        });
    }

    #[test]
    fn a_timer_s_result_waits_for_an_answer_or_an_approval_during_a_task() {
        reset();
        voice::show(NyxState::Idle, "", false);
        with(|s| s.stage = Stage::Running { stopping: None });
        // A question to a model, whose "Düşünüyorum…" the next step covers.
        voice::show(NyxState::Thinking, "Düşünüyorum…", false);
        step(3);
        voice::tests::shown();
        voice::timed_result(NyxState::Happy, "Bir.".into());
        voice::show(NyxState::Listening, "Dinliyorum…", false);
        voice::timed_result(NyxState::Happy, "İki.".into());
        voice::show(NyxState::Idle, "", false);
        with(|s| {
            s.stage = Stage::Asking {
                id: 1,
                hold: Hold::new(Instant::now()),
            }
        });
        voice::tests::held_long();
        voice::timed_result(NyxState::Happy, "Üç.".into());
        assert_eq!(voice::tests::shown(), ["Dinliyorum…", ""]);
        assert_eq!(asked(), Some(1), "the question stays");
        with(|s| s.stage = Stage::Running { stopping: None });
        voice::timed_result(NyxState::Happy, "Dört.".into());
        assert_eq!(voice::tests::shown(), ["Bir. İki. Üç. Dört."]);
        voice::show(NyxState::Idle, "", false);
        reset();
    }

    #[test]
    fn a_task_s_end_does_not_cut_a_timer_s_result() {
        reset();
        voice::show(NyxState::Idle, "", false);
        with(|s| s.stage = Stage::Running { stopping: None });
        step(3);
        voice::timed_result(NyxState::Happy, "Süre doldu.".into());
        voice::tests::shown();
        on_event(Event::End {
            ok: true,
            text: "Bitti.".into(),
        });
        assert!(!running());
        assert_eq!(voice::tests::shown(), [""; 0]);
        voice::show(NyxState::Idle, "", false);
        voice::timed_result(NyxState::Happy, "Sonra.".into());
        assert_eq!(voice::tests::shown(), ["", "Bitti. Sonra."]);
        voice::show(NyxState::Idle, "", false);
        reset();
    }

    #[test]
    fn a_task_s_failure_is_its_own_whatever_was_asked_meanwhile() {
        use voice::why::{self, Why};
        let fails = |before: Why| {
            reset();
            voice::tests::reset();
            why::begin();
            of_this_request();
            with(|s| s.stage = Stage::Running { stopping: None });
            why::begin();
            why::note(before);
            on_event(Event::End {
                ok: false,
                text: "Düğmeyi bulamadım.".into(),
            });
            voice::show(NyxState::Idle, "", false);
            voice::tests::shown();
            voice::typed("neden yapmadın", false).unwrap();
            let said = voice::tests::shown().concat();
            voice::show(NyxState::Idle, "", false);
            reset();
            said
        };
        // The newer one is done: the task's failure is not lost.
        assert_eq!(fails(Why::Done), "Çünkü olmadı: Düğmeyi bulamadım.");
        // It is still under way: the failure is not its reason.
        assert!(fails(Why::Open).contains("henüz bilmiyorum"));
    }

    #[test]
    fn a_task_that_ends_on_its_sheet_is_told_with_what_waited_long() {
        reset();
        voice::show(NyxState::Idle, "", false);
        with(|s| {
            s.stage = Stage::Asking {
                id: 1,
                hold: Hold::new(Instant::now()),
            }
        });
        voice::tests::held_long();
        voice::timed_result(NyxState::Happy, "Süre doldu.".into());
        voice::tests::shown();
        on_event(Event::End {
            ok: false,
            text: "Olmadı.".into(),
        });
        assert_eq!(voice::tests::shown(), ["Süre doldu. Olmadı."]);
        voice::show(NyxState::Idle, "", false);
        reset();
    }

    #[test]
    fn a_result_that_comes_under_a_sheet_waits_for_it_when_no_voice_says_it() {
        reset();
        voice::show(NyxState::Idle, "", false);
        with(|s| {
            s.stage = Stage::Asking {
                id: 1,
                hold: Hold::new(Instant::now()),
            }
        });
        voice::tests::shown();
        // As the end of a routine or of a command that ran on a thread.
        voice::show(NyxState::Happy, "Ses %40.", true);
        assert_eq!(voice::tests::shown(), [""; 0]);
        with(|s| s.stage = Stage::Running { stopping: None });
        voice::timed_result(NyxState::Happy, "Sonra.".into());
        assert_eq!(voice::tests::shown(), ["Ses %40. Sonra."]);
        voice::show(NyxState::Idle, "", false);
        reset();
    }

    #[test]
    fn a_sheet_shows_again_a_result_it_hid_from_a_silent_pill() {
        reset();
        voice::show(NyxState::Idle, "", false);
        with(|s| s.stage = Stage::Running { stopping: None });
        voice::timed_result(NyxState::Happy, "Süre doldu.".into());
        with(|s| {
            s.stage = Stage::Asking {
                id: 1,
                hold: Hold::new(Instant::now()),
            }
        });
        // As `ask` does once its sheet shows; no voice says it here.
        voice::hold_shown();
        voice::show(NyxState::Idle, "", false);
        voice::tests::shown();
        with(|s| s.stage = Stage::Running { stopping: None });
        // The next result brings the held one along, ahead of it.
        voice::timed_result(NyxState::Happy, "Sonra.".into());
        assert_eq!(voice::tests::shown(), ["Süre doldu. Sonra."]);
        voice::show(NyxState::Idle, "", false);
        reset();
    }

    #[test]
    fn a_line_out_of_turn_ends_the_child() {
        reset();
        received(
            0,
            Message::Event(Event::Ask {
                id: 1,
                text: "?".into(),
            }),
        );
        assert!(with(|s| matches!(s.stage, Stage::Idle)));
        assert_eq!(with(|s| s.generation), 1, "the child was ended");
        reset();
    }
}
