//! What Nyx remembers: the spoken "hatırla", "unut" and "ne hatırlıyorsun", the user's sentences
//! and her answers kept as episodes, and the notes that ride along with a cloud request. Only
//! while the user turned the memory on. Nothing said to Kübra reaches it: her sentences and
//! codes never go through `voice::respond`, which is the only caller of [`episode`]. The file
//! lives in `%LOCALAPPDATA%\GearTech\Nyx\memory.db`; no audio is kept. One worker thread owns
//! it and takes the jobs in the order the main thread queued them, so a delete wins over every
//! write queued before it. The queue is bounded without ever making the main thread wait: talk
//! is dropped first, then other commands are refused aloud; only a delete of everything always
//! gets in.

use std::{
    cell::Cell,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

pub mod page;

use nyx_memory::{Error, Kind, Memory, Role, Target};

/// The most notes a cloud request carries, and their bytes in all.
const NOTES: usize = 5;
const NOTE_BYTES: usize = 600;
/// How many facts "ne hatırlıyorsun" names, and how much of each.
const SPOKEN: usize = 3;
const SPOKEN_CHARS: usize = 60;
const MAX_REPLY: usize = 220;
/// The longest the end waits for jobs still queued, a delete among them.
#[cfg(not(test))]
const QUIT_WAIT: Duration = Duration::from_secs(3);
const OFF: &str = "Hafıza kapalı, Ayarlar'dan açabilirsin.";
/// With this many jobs waiting, talk is no longer kept.
const MAX_TALK: usize = 64;
/// With this many, nothing else but [`forget_all`] is taken.
const MAX_JOBS: usize = 256;
const BUSY: &str = "Hafıza şu an meşgul, bunu yapmadım; birazdan yine söyle.";

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    /// Tells this run's talk from another's.
    static SESSION: String = format!("{:x}", crate::commands_log::now());
}

pub fn set_on(on: bool) {
    ON.set(on);
}

pub fn on() -> bool {
    ON.get()
}

/// A spoken memory command.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Remember(String),
    /// What to forget; none is the fact told last.
    Forget(Option<String>),
    Status,
}

/// The memory command `text` is, if it is one: "hatırla: …", "bunu hatırla …", "unut …",
/// "bunu unut" or "ne hatırlıyorsun". A whole word is needed, so "hatırlat" is not one.
pub fn parse(text: &str) -> Option<Command> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let plain = |w: &str| nyx_memory::lower(w.trim_matches(|c: char| !c.is_alphanumeric()));
    let first = plain(words.first()?);
    if words.len() <= 4
        && ["ne", "neler"].contains(&first.as_str())
        && words.iter().any(|w| plain(w) == "hatırlıyorsun")
    {
        return Some(Command::Status);
    }
    let skip = usize::from(["bunu", "şunu"].contains(&first.as_str()));
    let head = plain(words.get(skip)?);
    let rest = words[skip + 1..].join(" ");
    let rest = rest.trim_matches(|c: char| !c.is_alphanumeric()).to_owned();
    match head.as_str() {
        "hatırla" => Some(Command::Remember(rest)),
        "unut" => Some(Command::Forget((!rest.is_empty()).then_some(rest))),
        _ => None,
    }
}

/// What kind of fact `text` seems to be; anything else is a plain fact.
fn kind_of(text: &str) -> Kind {
    let lower = nyx_memory::lower(text);
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    if has(&[
        "seviyorum",
        "severim",
        "sevmem",
        "favori",
        "tercih",
        "istemiyorum",
    ]) {
        Kind::Preference
    } else if has(&["her zaman", "asla", "hiçbir zaman", "kural"]) {
        Kind::Rule
    } else if has(&["proje"]) {
        Kind::Project
    } else if has(&["yarın", "doğum günü", "tarih", "randevu"]) {
        Kind::Date
    } else {
        Kind::Fact
    }
}

/// Runs a memory command and hands `done`, on the main thread, what Nyx says: `Ok` for what was
/// done, `Err` for why not.
pub fn run(command: Command, done: impl FnOnce(Result<String, String>) + Send + 'static) {
    if !on() {
        return done(Err(OFF.to_owned()));
    }
    // A bare "unut" would delete whatever was told last, so the subject is asked for.
    if command == Command::Forget(None) {
        return done(Err("Neyi unutayım? Konuyu söyle.".into()));
    }
    if matches!(&command, Command::Remember(text) if crate::english::secret(text)) {
        return done(Err(why(nyx_memory::Error::Secret)));
    }
    // Only the main thread queues, so the room seen here is still there.
    if waiting() >= MAX_JOBS {
        return done(Err(BUSY.into()));
    }
    let looks = command == Command::Status;
    queue(Box::new(move |store| {
        let reply = answer(store, command);
        deliver(move || {
            done(reply);
            if !looks {
                page::changed();
            }
        });
    }));
}

fn answer(store: &mut Option<Memory>, command: Command) -> Result<String, String> {
    let done = match command {
        Command::Remember(text) => with(store, |m| m.remember(kind_of(&text), &text))
            .map(|_| "Tamam, hatırlayacağım.".into()),
        Command::Forget(query) => {
            let query = query.unwrap_or_default();
            match with(store, |m| m.forget(Target::Query(&query))) {
                Ok(Some(gone)) => Ok(format!("Unuttum: {}.", short(&gone))),
                Ok(None) => return Err("Bunu hatırlamıyorum.".into()),
                Err(e) => Err(e),
            }
        }
        Command::Status => with(store, |m| m.recent_facts(SPOKEN)).map(|(facts, total)| {
            if total == 0 {
                return "Henüz bir şey hatırlamıyorum.".to_owned();
            }
            let shown: Vec<String> = facts.iter().map(|f| short(&f.text)).collect();
            format!("{total} şey hatırlıyorum: {}.", shown.join("; "))
                .chars()
                .take(MAX_REPLY)
                .collect()
        }),
    };
    done.map_err(why)
}

/// Why something was not done, as Nyx says it.
fn why(error: Error) -> String {
    match error {
        Error::Empty => "Neyi hatırlayayım?".into(),
        Error::TooLong => "Bu çok uzun, kısaltıp söyle.".into(),
        Error::Secret => "Şifre ya da anahtar gibi şeyleri saklamam.".into(),
        Error::Full => "Hafıza dolu, bazı şeyleri unutmamı söyle.".into(),
        Error::Unclear(found) => {
            let found: Vec<String> = found.iter().map(|t| short(t)).collect();
            let found: String = found.join("; ").chars().take(MAX_REPLY).collect();
            format!("Hangisi, emin olamadım: {found}. Bir şey silmedim, daha açık söyle.")
        }
        Error::Pins => "Çok fazla konuşma iğneli; önce birinin iğnesini kaldır.".into(),
        Error::Known => "Aynısı zaten hafızada var.".into(),
        Error::Folder(_) | Error::Db(_) => "Kaydedemedim.".into(),
    }
}

/// A fact as it is named aloud.
fn short(text: &str) -> String {
    text.chars().take(SPOKEN_CHARS).collect()
}

/// Keeps one thing said as an episode while the memory is on. Only the main thread's `respond`,
/// `follow_up` and the cloud's answers call it, never anything for Kübra.
pub fn episode(role: Role, text: &str) {
    if on() && waiting() < MAX_TALK && !crate::english::secret(text) {
        let session = SESSION.with(Clone::clone);
        let text = crate::english::original(text);
        queue(Box::new(move |store| {
            // A refused secret is no failure; a broken file is told once per sentence.
            let _ = with(store, |m| m.log_episode(role, &text, &session));
        }));
    }
}

/// Whether the queue takes nothing but [`forget_all`], so no notes come back.
pub fn busy() -> bool {
    waiting() >= MAX_JOBS
}

/// Keeps what the welcome learned, after the user confirmed it, and hands `done`, on the main
/// thread, whether it is kept: all of it or nothing.
pub fn keep_all(
    facts: Vec<(Kind, String)>,
    done: impl FnOnce(Result<(), String>) + Send + 'static,
) {
    if !on() {
        return done(Err(OFF.to_owned()));
    }
    if busy() {
        return done(Err(BUSY.into()));
    }
    queue(Box::new(move |store| {
        let kept = with(store, |m| m.remember_all(&facts)).map_err(why);
        deliver(move || {
            done(kept);
            page::changed();
        });
    }));
}

/// [`with_notes`], with the facts of the welcome, which the talk model has in view at every turn.
/// Nothing while the memory is off, and only for the model on this computer.
pub fn with_profile(text: &str, done: impl FnOnce(Vec<String>, Vec<String>) + Send + 'static) {
    if !on() || busy() {
        return done(Vec::new(), Vec::new());
    }
    let text = text.to_owned();
    queue(Box::new(move |store| {
        let profile = with(store, |m| m.headed(&crate::welcome::HEADS));
        let notes = with(store, |m| m.context(&text, NOTES, NOTE_BYTES));
        deliver(move || done(profile.unwrap_or_default(), notes.unwrap_or_default()));
    }));
}

/// Hands `done`, on the main thread, the notes to send with a cloud request for `text`: few,
/// short, none that looks like a password, and nothing while the memory is off.
pub fn with_notes(text: &str, done: impl FnOnce(Vec<String>) + Send + 'static) {
    // A caller that would say there is no note asks `busy` first.
    if !on() || busy() {
        return done(Vec::new());
    }
    let text = text.to_owned();
    queue(Box::new(move |store| {
        let found = with(store, |m| m.context(&text, NOTES, NOTE_BYTES));
        let mut found = found.unwrap_or_default();
        found.retain(|note| !crate::cloud::secret(note));
        deliver(move || done(found));
    }));
}

/// The same at once, for tests, whose jobs run as they are queued.
#[cfg(test)]
pub fn notes(text: &str) -> Vec<String> {
    let (tx, rx) = mpsc::sync_channel(1);
    with_notes(text, move |notes| tx.send(notes).unwrap());
    rx.try_recv().unwrap_or_default()
}

/// Deletes everything remembered; the file is made first if it is not there yet.
pub fn forget_all() {
    queue(Box::new(|store| {
        // The command log shows its own note on the same page.
        let _ = with(store, Memory::forget_all);
        deliver(page::changed);
    }));
}

type Job = Box<dyn FnOnce(&mut Option<Memory>) + Send>;

/// The queue to the thread that owns the memory, and how many jobs wait in it.
struct Jobs {
    sender: mpsc::Sender<Job>,
    waiting: Arc<AtomicUsize>,
}

impl Jobs {
    /// Never waits; the job comes back if the thread is gone.
    fn send(&self, job: Job) -> Result<(), mpsc::SendError<Job>> {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        self.sender.send(job)
    }
}

/// The thread that owns the memory; `None` when it could not start.
fn worker() -> Option<Jobs> {
    let (sender, inbox) = mpsc::channel::<Job>();
    let waiting = Arc::new(AtomicUsize::new(0));
    let left = waiting.clone();
    std::thread::Builder::new()
        .name("nyx-memory".into())
        .spawn(move || {
            let mut store = None;
            for job in inbox {
                left.fetch_sub(1, Ordering::SeqCst);
                job(&mut store);
            }
        })
        .ok()?;
    Some(Jobs { sender, waiting })
}

/// Waits until the jobs queued so far ran, at most `wait`; `false` when they did not.
fn flush(jobs: &Jobs, wait: Duration) -> bool {
    let (tx, rx) = mpsc::sync_channel(1);
    let last: Job = Box::new(move |_| {
        // Nobody listens any more after the wait ran out.
        let _ = tx.send(());
    });
    jobs.send(last).is_ok() && rx.recv_timeout(wait).is_ok()
}

/// Lets the queued jobs finish at the end, so a "Hepsini sil" just before a quit still deletes.
#[cfg(not(test))]
pub fn stop() {
    if let Some(Some(jobs)) = WORKER.get() {
        flush(jobs, QUIT_WAIT);
    }
}

#[cfg(test)]
pub fn stop() {}

#[cfg(not(test))]
static WORKER: std::sync::OnceLock<Option<Jobs>> = std::sync::OnceLock::new();

#[cfg(not(test))]
fn waiting() -> usize {
    let jobs = WORKER.get().and_then(Option::as_ref);
    jobs.map_or(0, |jobs| jobs.waiting.load(Ordering::SeqCst))
}

#[cfg(test)]
fn waiting() -> usize {
    PAUSED.with_borrow(|held| held.as_ref().map_or(0, Vec::len))
}

#[cfg(not(test))]
fn queue(job: Job) {
    // Without the worker the job still runs, here, rather than being lost.
    match WORKER.get_or_init(worker) {
        Some(jobs) => {
            if let Err(mpsc::SendError(job)) = jobs.send(job) {
                job(&mut None);
            }
        }
        None => job(&mut None),
    }
}

#[cfg(test)]
thread_local! {
    /// The jobs of a test between [`pause`] and [`resume`].
    static PAUSED: std::cell::RefCell<Option<Vec<Job>>> = const { std::cell::RefCell::new(None) };
}

/// Holds the jobs back, as a busy worker would.
#[cfg(test)]
pub fn pause() {
    PAUSED.set(Some(Vec::new()));
}

#[cfg(test)]
pub fn resume() {
    PAUSED.take().into_iter().flatten().for_each(queue);
}

/// Tests run each job at once on their own thread, so each has a memory of its own.
#[cfg(test)]
fn queue(job: Job) {
    thread_local! {
        static STORE: std::cell::RefCell<Option<Memory>> = const { std::cell::RefCell::new(None) };
    }
    let mut job = Some(job);
    PAUSED.with_borrow_mut(|held| {
        if let Some(held) = held {
            held.extend(job.take());
        }
    });
    let Some(job) = job else { return };
    let mut store = STORE.take();
    RUNNING.set(true);
    job(&mut store);
    RUNNING.set(false);
    STORE.set(store);
    // As the main thread would, so what is delivered may queue a job of its own.
    for f in DELIVERED.take() {
        f();
    }
}

#[cfg(test)]
thread_local! {
    static RUNNING: Cell<bool> = const { Cell::new(false) };
    /// What the job under way delivers.
    static DELIVERED: std::cell::RefCell<Vec<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Runs `f` on the main thread.
#[cfg(not(test))]
fn deliver(f: impl FnOnce() + Send + 'static) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(f);
}

#[cfg(test)]
fn deliver(f: impl FnOnce() + Send + 'static) {
    if RUNNING.get() {
        DELIVERED.with_borrow_mut(|all| all.push(Box::new(f)));
    } else {
        f();
    }
}

/// Runs `f` on the open memory, opening it first. A failure is shown on the settings page and
/// handed back, so no caller takes it for success.
fn with<R>(
    store: &mut Option<Memory>,
    f: impl FnOnce(&Memory) -> Result<R, Error>,
) -> Result<R, Error> {
    let result = match store {
        Some(memory) => f(memory),
        None => open().and_then(|memory| f(store.insert(memory))),
    };
    if let Err(e @ (Error::Db(_) | Error::Folder(_))) = &result {
        let note = format!("Hafıza çalışmıyor: {e}");
        deliver(move || crate::voice::noted(note));
    }
    result
}

#[cfg(not(test))]
fn file() -> Result<std::path::PathBuf, Error> {
    let dir = nyx_voice::local_app_data().map_err(|e| Error::Folder(e.to_string()))?;
    Ok(dir.join(r"GearTech\Nyx\memory.db"))
}

/// Whether there may be anything to read; a folder that cannot be had fails when it is opened.
#[cfg(not(test))]
fn kept() -> bool {
    file().map_or(true, |file| file.try_exists().unwrap_or(true))
}

#[cfg(test)]
fn kept() -> bool {
    true
}

#[cfg(not(test))]
fn open() -> Result<Memory, Error> {
    let file = file()?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error::Folder(e.to_string()))?;
    }
    let memory = Memory::open(&file)?;
    memory.prune(nyx_memory::EPISODE_DAYS, nyx_memory::MAX_EPISODES)?;
    Ok(memory)
}

#[cfg(test)]
fn open() -> Result<Memory, Error> {
    Memory::open_in_memory()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a command answers; in tests it is done at once.
    fn say(command: Command) -> Result<String, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        run(command, move |reply| tx.send(reply).unwrap());
        rx.try_recv().expect("answered at once")
    }

    #[test]
    fn the_worker_runs_jobs_off_this_thread_in_order_and_a_delete_wins() {
        let jobs = worker().expect("worker thread");
        let (tx, rx) = mpsc::channel();
        let here = std::thread::current().id();
        let write = |text: &'static str| -> Job {
            Box::new(move |store| {
                with(store, |m| m.remember(Kind::Fact, text)).unwrap();
            })
        };
        jobs.send(write("kedim Pamuk")).unwrap();
        jobs.send(Box::new(|store| with(store, Memory::forget_all).unwrap()))
            .unwrap();
        jobs.send(write("yeni bilgi")).unwrap();
        jobs.send(Box::new(move |store| {
            let total = with(store, |m| m.recent_facts(SPOKEN)).unwrap().1;
            tx.send((total, std::thread::current().id())).unwrap();
        }))
        .unwrap();
        let (total, there) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
        assert_eq!(total, 1);
        assert_ne!(there, here);
        assert_eq!(jobs.waiting.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_end_waits_for_a_queued_delete_but_not_for_ever() {
        let jobs = worker().expect("worker thread");
        let deleted = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = deleted.clone();
        jobs.send(Box::new(move |store| {
            std::thread::sleep(Duration::from_millis(100));
            with(store, Memory::forget_all).unwrap();
            done.store(true, std::sync::atomic::Ordering::Release);
        }))
        .unwrap();
        assert!(flush(&jobs, Duration::from_secs(60)));
        assert!(deleted.load(std::sync::atomic::Ordering::Acquire));
        let (_open, blocked) = mpsc::channel::<()>();
        jobs.send(Box::new(move |_| {
            let _ = blocked.recv();
        }))
        .unwrap();
        assert!(!flush(&jobs, Duration::from_millis(50)));
    }

    #[test]
    fn a_full_queue_drops_talk_first_refuses_aloud_and_always_takes_a_delete_of_all() {
        set_on(true);
        say(Command::Remember("kedim Pamuk".into())).unwrap();
        pause();
        for _ in 0..MAX_TALK + 10 {
            episode(Role::User, "balkonda hava nasıl");
        }
        assert_eq!(waiting(), MAX_TALK);
        let taken = |_| {};
        for _ in MAX_TALK..MAX_JOBS {
            run(Command::Status, taken);
        }
        assert_eq!(waiting(), MAX_JOBS);
        assert!(busy());
        assert_eq!(
            say(Command::Remember("yeni bilgi".into())),
            Err(BUSY.into())
        );
        assert_eq!(say(Command::Forget(Some("kedim".into()))), Err(BUSY.into()));
        let (tx, rx) = mpsc::sync_channel(1);
        with_notes("kedim", move |notes| tx.send(notes).unwrap());
        assert!(rx.try_recv().unwrap().is_empty(), "answered, not held");
        forget_all();
        assert_eq!(waiting(), MAX_JOBS + 1);
        resume();
        assert!(notes("kedim").is_empty() && notes("balkonda").is_empty());
        set_on(false);
    }

    #[test]
    fn spoken_memory_commands_are_told_apart() {
        let remember = |t: &str| Some(Command::Remember(t.into()));
        assert_eq!(
            parse("hatırla: favori rengim mavi"),
            remember("favori rengim mavi")
        );
        assert_eq!(
            parse("Hatırla favori rengim mavi."),
            remember("favori rengim mavi")
        );
        assert_eq!(
            parse("bunu hatırla toplantı yarın 10'da"),
            remember("toplantı yarın 10'da")
        );
        assert_eq!(parse("bunu hatırla"), remember(""));
        assert_eq!(
            parse("unut favori rengim"),
            Some(Command::Forget(Some("favori rengim".into())))
        );
        assert_eq!(parse("bunu unut"), Some(Command::Forget(None)));
        assert_eq!(parse("ne hatırlıyorsun"), Some(Command::Status));
        assert_eq!(parse("neler hatırlıyorsun?"), Some(Command::Status));
        for other in [
            "bana su içmeyi hatırlat",
            "hatırlatıcı kur",
            "ışığı aç",
            "unutma beni",
            "ne hatırlıyorsun bu ışık hakkında konuşurken söyle",
        ] {
            assert_eq!(parse(other), None, "{other}");
        }
    }

    #[test]
    fn the_memory_is_shut_while_off_and_works_while_on() {
        set_on(false);
        assert_eq!(
            say(Command::Remember("kedim Pamuk".into())),
            Err(OFF.into())
        );
        episode(Role::User, "kedim Pamuk");
        assert!(notes("kedim").is_empty());
        set_on(true);
        assert_eq!(
            say(Command::Remember("favori rengim mavi".into())),
            Ok("Tamam, hatırlayacağım.".into())
        );
        assert_eq!(
            say(Command::Status),
            Ok("1 şey hatırlıyorum: favori rengim mavi.".into())
        );
        assert_eq!(notes("rengim ne"), ["favori rengim mavi"]);
        let (tx, rx) = mpsc::sync_channel(1);
        with_notes("rengim ne", move |notes| tx.send(notes).unwrap());
        assert_eq!(rx.try_recv().unwrap(), ["favori rengim mavi"]);
        assert_eq!(
            say(Command::Forget(Some("rengim".into()))),
            Ok("Unuttum: favori rengim mavi.".into())
        );
        assert_eq!(
            say(Command::Forget(Some("rengim".into()))),
            Err("Bunu hatırlamıyorum.".into())
        );
        assert_eq!(
            say(Command::Status),
            Ok("Henüz bir şey hatırlamıyorum.".into())
        );
        // A bare "unut" deletes nothing.
        say(Command::Remember("kedimin adı Pamuk".into())).unwrap();
        assert!(say(Command::Forget(None)).is_err());
        assert_eq!(notes("kedimin adı"), ["kedimin adı Pamuk"]);
        // Several matches are named and kept.
        say(Command::Remember("kedimin maması balıklı".into())).unwrap();
        let unclear = say(Command::Forget(Some("kedimin".into()))).unwrap_err();
        assert!(unclear.starts_with("Hangisi"), "{unclear}");
        assert_eq!(notes("kedimin").len(), 2);
        forget_all();
        assert_eq!(
            say(Command::Remember(String::new())),
            Err("Neyi hatırlayayım?".into())
        );
        // A credential is told no, and nothing of it is kept, as a fact or as talk.
        assert!(say(Command::Remember("wifi şifresi kedi1234".into())).is_err());
        episode(Role::User, "şifrem kedi1234");
        assert!(notes("wifi şifresi kedi1234").is_empty());
        forget_all();
        set_on(false);
    }

    #[test]
    fn a_cloud_request_carries_few_short_notes() {
        set_on(true);
        for i in 0..40 {
            let _ = say(Command::Remember(format!(
                "lamba notu {i}: {}",
                "ayrıntı ".repeat(25)
            )));
        }
        let notes = notes("lamba");
        assert!(notes.len() <= NOTES && !notes.is_empty());
        assert!(notes.iter().map(String::len).sum::<usize>() <= NOTE_BYTES);
        forget_all();
        set_on(false);
    }
}
