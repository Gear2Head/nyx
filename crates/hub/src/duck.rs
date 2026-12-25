//! "Dinlerken diğer sesleri kıs": while Nyx listens for a sentence the other programs play more
//! quietly, and as before once it ends. Off unless the user chooses.
//!
//! Windows keeps a program's volume beyond its end, so one left low would stay low. What is lowered
//! is therefore first written to `ducked.json` beside the choices and leaves it only once it is
//! back: a crash, or a program closed meanwhile, is made good at the next start or listen, or within
//! [`LONGEST`]. Only what is still as low as Nyx set it goes back, as the user may have moved it.

use std::{
    cell::{Cell, RefCell},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel},
    thread,
    time::Duration,
};

use lantern_core::store::write_atomic;
use serde::{Deserialize, Serialize};

use crate::{
    gate, island,
    sessions::{Session, Sessions, Speakers},
    settings::HubPrefs,
};

/// How much of its level a program keeps.
const LOW: f32 = 0.3;
/// The steps of a fade and the time between them.
const STEPS: usize = 4;
const STEP: Duration = Duration::from_millis(25);
/// A level this near to one Nyx set is that one.
const NEAR: f32 = 0.004;
/// Quieter than this there is nothing to lower.
const SILENT: f32 = 0.02;
/// Longer than any listen: one whose end never came is over. What could not be brought back is
/// tried again as often.
const LONGEST: Duration = Duration::from_secs(30);
/// How long the end of Nyx, or an order for a program's volume, waits for the levels to be back.
const SETTLE: Duration = Duration::from_secs(1);
/// The most sessions in the file, and its largest size.
const MAX_KEPT: usize = 64;
const MAX_FILE: u64 = 256 * 1024;

/// Programs people talk to each other with, as [`Session::exe`]: a voice there is never lowered.
const CALLS: &[&str] = &[
    "ciscocollabhost",
    "discord",
    "discordcanary",
    "discordptb",
    "element",
    "guilded",
    "lync",
    "ms-teams",
    "msteams",
    "mumble",
    "signal",
    "skype",
    "slack",
    "teams",
    "teamspeak",
    "telegram",
    "ts3client_win32",
    "ts3client_win64",
    "viber",
    "webexmta",
    "whatsapp",
    "whatsapp.root",
    "zoom",
];

/// A session Nyx lowered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Lowered {
    id: String,
    /// See [`Session::key`].
    key: String,
    old: f32,
    low: f32,
}

impl Lowered {
    fn of(session: &Session) -> Self {
        Self {
            id: session.id.clone(),
            key: session.key.clone(),
            old: session.level,
            low: session.level * LOW,
        }
    }

    /// The level after `step` of [`STEPS`] down.
    fn at(&self, step: usize) -> f32 {
        self.old + (self.low - self.old) * step as f32 / STEPS as f32
    }

    /// The step whose level `level` is; `None` when somebody else set it.
    fn step(&self, level: f32) -> Option<usize> {
        (0..=STEPS).find(|step| (self.at(*step) - level).abs() <= NEAR)
    }

    fn sound(&self) -> bool {
        (0.0..=1.0).contains(&self.old) && (0.0..=self.old).contains(&self.low)
    }
}

/// Whom to lower: what plays aloud, but no call and no program at the microphone (`callers`), which
/// may hold a call Nyx does not know, such as one in the browser.
fn whom(all: &[Session], callers: &[String]) -> Vec<Lowered> {
    all.iter()
        .filter(|s| s.active && !s.muted && s.level >= SILENT)
        .filter(|s| !s.exe.is_empty() && !CALLS.contains(&s.exe.as_str()))
        .filter(|s| !callers.contains(&s.exe))
        .map(Lowered::of)
        .collect()
}

/// The sessions each of `lowered` is now, by its place there: the very one, or after a restart of
/// the program those that took over its volume.
fn found(lowered: &[Lowered], all: &[Session]) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    for (i, one) in lowered.iter().enumerate() {
        if all.iter().any(|s| s.id == one.id) {
            found.push((i, one.id.clone()));
            continue;
        }
        let heirs = all
            .iter()
            .filter(|s| !s.key.is_empty() && s.key == one.key)
            .filter(|s| !lowered.iter().any(|other| other.id == s.id));
        found.extend(heirs.map(|s| (i, s.id.clone())));
    }
    found
}

struct Ducker<S> {
    audio: S,
    file: PathBuf,
    /// What is in the file.
    lowered: Vec<Lowered>,
    down: bool,
    pause: fn(Duration),
}

impl<S: Sessions> Ducker<S> {
    fn new(audio: S, file: PathBuf, pause: fn(Duration)) -> Self {
        Self {
            audio,
            lowered: read(&file),
            file,
            down: false,
            pause,
        }
    }

    fn lower(&mut self) {
        if self.down {
            return;
        }
        // What an earlier listen left low must not be taken for its own level.
        self.restore();
        let Ok(all) = self.audio.list() else {
            return;
        };
        let mut new = whom(&all, &self.audio.callers());
        new.retain(|one| !self.lowered.iter().any(|old| old.id == one.id));
        new.truncate(MAX_KEPT);
        if new.is_empty() {
            return;
        }
        let before = self.lowered.clone();
        let over = (before.len() + new.len()).saturating_sub(MAX_KEPT);
        self.lowered.drain(..over);
        let from = self.lowered.len();
        self.lowered.extend(new);
        // Without the file a crash would leave them low for good.
        if self.save().is_err() {
            self.lowered = before;
            return;
        }
        self.down = true;
        let ids: Vec<_> = (from..self.lowered.len())
            .map(|i| (i, self.lowered[i].id.clone()))
            .collect();
        self.fade(&ids, false);
    }

    /// Also with nothing down: a program closed while it was low may be back by now.
    fn raise(&mut self) {
        self.down = false;
        self.restore();
    }

    /// Brings back what is in the file; what is not there now stays in it.
    fn restore(&mut self) {
        if self.lowered.is_empty() {
            return;
        }
        // The file stays, so the next listen or start tries again.
        let Ok(all) = self.audio.list() else {
            return;
        };
        let found = found(&self.lowered, &all);
        self.fade(&found, true);
        let back = |i: usize, one: &Lowered| {
            let now = found.iter().filter(|(at, _)| *at == i);
            let mut now = now.map(|(_, id)| self.audio.level(id)).peekable();
            let raised =
                |level: Option<f32>| level.is_some_and(|l| !matches!(one.step(l), Some(1..)));
            now.peek().is_some() && now.all(raised)
        };
        let left: Vec<_> = (self.lowered.iter().enumerate())
            .filter(|(i, one)| !back(*i, one))
            .map(|(_, one)| one.clone())
            .collect();
        if left.len() < self.lowered.len() {
            self.lowered = left;
            // Left behind, it brings nothing back that is not still low.
            let _ = self.save();
        }
    }

    /// Takes each of `sessions` step by step down, or `up`, as long as it is where Nyx put it.
    fn fade(&mut self, sessions: &[(usize, String)], up: bool) {
        for n in 1..=STEPS {
            let step = if up { STEPS - n } else { n };
            let mut moved = false;
            for (i, id) in sessions {
                let one = &self.lowered[*i];
                let now = self.audio.level(id).and_then(|level| one.step(level));
                if now.is_some_and(|now| if up { now > step } else { now < step }) {
                    // A program that ended in between is looked for again later.
                    moved |= self.audio.set(id, Some(one.at(step)), None).is_ok();
                }
            }
            if moved && n < STEPS {
                (self.pause)(STEP);
            }
        }
    }

    fn save(&self) -> io::Result<()> {
        if self.lowered.is_empty() {
            return match fs::remove_file(&self.file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        write_atomic(&self.file, &serde_json::to_vec_pretty(&self.lowered)?)
    }
}

/// What is in `file`; nothing when there is none or it is not Nyx's.
fn read(file: &Path) -> Vec<Lowered> {
    let mut bytes = Vec::new();
    let read = File::open(file).and_then(|f| f.take(MAX_FILE).read_to_end(&mut bytes));
    let mut found: Vec<Lowered> = read
        .ok()
        .and_then(|_| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    found.retain(Lowered::sound);
    found.truncate(MAX_KEPT);
    found
}

#[derive(Debug)]
enum Job {
    /// A listen began, or none is under way.
    Listen(bool),
    /// Answers once every level is back.
    Settle(SyncSender<()>),
}

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static FILE: RefCell<PathBuf> = RefCell::default();
    static JOBS: RefCell<Option<Sender<Job>>> = const { RefCell::new(None) };
    /// Hangs up once the thread has ended.
    static ENDED: RefCell<Option<Receiver<()>>> = const { RefCell::new(None) };
}

/// Reads the choice kept at `prefs`, and brings back what a crash left low.
pub fn start(prefs: &Path) {
    let file = prefs.with_file_name("ducked.json");
    let left = file.exists();
    FILE.set(file);
    ON.set(HubPrefs::load(prefs).duck);
    if ON.get() || left {
        begin();
    }
}

pub fn on() -> bool {
    ON.get()
}

/// Turns it on or off and keeps the choice; [`crate::voice::save_error`] says if it was not kept.
pub fn set_on(on: bool) {
    ON.set(on);
    if on {
        begin();
    } else {
        tell(Job::Listen(false));
    }
    crate::voice::kept(island::write(|prefs| prefs.duck = on));
}

/// Starts the thread unless it runs. It stays when this is turned off, so no two share the file.
fn begin() {
    if JOBS.with_borrow(Option::is_some) || gate::pass("duck").is_err() {
        return;
    }
    let (jobs, inbox) = channel();
    let (alive, ended) = channel();
    let file = FILE.with_borrow(Clone::clone);
    let spawned = thread::Builder::new()
        .name("nyx-duck".into())
        .spawn(move || {
            let _alive: Sender<()> = alive;
            if let Ok(audio) = Speakers::open() {
                serve(&inbox, Ducker::new(audio, file, thread::sleep), LONGEST);
            }
        });
    // Without the thread nothing is lowered.
    if spawned.is_ok() {
        JOBS.set(Some(jobs));
        ENDED.set(Some(ended));
    }
}

fn serve<S: Sessions>(inbox: &Receiver<Job>, mut ducker: Ducker<S>, longest: Duration) {
    ducker.restore();
    loop {
        // What is still low waits for its program or the audio to be back; without it nothing looks.
        let job = if ducker.down || !ducker.lowered.is_empty() {
            match inbox.recv_timeout(longest) {
                Err(RecvTimeoutError::Timeout) => {
                    ducker.raise();
                    continue;
                }
                job => job.ok(),
            }
        } else {
            inbox.recv().ok()
        };
        match job {
            Some(Job::Listen(true)) => ducker.lower(),
            Some(Job::Listen(false)) => ducker.raise(),
            Some(Job::Settle(done)) => {
                ducker.raise();
                let _ = done.send(());
            }
            None => return ducker.raise(),
        }
    }
}

fn tell(job: Job) {
    JOBS.with_borrow(|jobs| {
        if let Some(jobs) = jobs {
            // Fails only once the thread has ended, and then nothing is low.
            let _ = jobs.send(job);
        }
    });
}

/// Nyx listens for a sentence, or no longer.
pub fn listen(on: bool) {
    if ON.get() || !on {
        tell(Job::Listen(on));
    }
}

/// Has every level brought back; what this answers waits for it, off the main thread.
pub fn settle() -> impl FnOnce() + Send + 'static {
    let (done, settled) = sync_channel(1);
    tell(Job::Settle(done));
    move || {
        // Without a thread the sender is gone and this does not wait.
        let _ = settled.recv_timeout(SETTLE);
    }
}

/// Brings everything back at the end. What a stuck audio driver keeps low waits in the file.
pub fn stop() {
    JOBS.take();
    if let Some(ended) = ENDED.take() {
        let _ = ended.recv_timeout(SETTLE);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    };

    use super::*;
    use crate::sessions::tests::{Fake, plays};

    thread_local! {
        static HEARD: RefCell<Option<Receiver<Job>>> = const { RefCell::new(None) };
    }

    /// Stands in for the thread, with the choice `on`.
    pub fn watch(on: bool) {
        let (jobs, inbox) = channel();
        ON.set(on);
        JOBS.set(Some(jobs));
        HEARD.set(Some(inbox));
    }

    /// Whether the thread was told of a listen or of none, by the last word since the last call.
    pub fn lowered() -> Option<bool> {
        HEARD.with_borrow(|inbox| {
            let last = inbox.as_ref()?.try_iter().last()?;
            Some(matches!(last, Job::Listen(true)))
        })
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("nyx-duck-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join("ducked.json")
        }

        fn ducker(&self, audio: Fake) -> Ducker<Fake> {
            Ducker::new(audio, self.file(), |_| {})
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn near(level: f32, percent: i32) -> bool {
        (level * 100.0 - percent as f32).abs() < 0.5
    }

    fn levels(ducker: &Ducker<Fake>) -> Vec<i32> {
        let all = ducker.audio.all.iter();
        all.map(|s| (s.level * 100.0).round() as i32).collect()
    }

    #[test]
    fn what_plays_is_lowered_and_calls_are_left_alone() {
        let folder = Folder::new("whom");
        let mut audio = Fake::of(vec![
            plays("song", "spotify", 100),
            plays("game", "javaw", 50),
            plays("call", "discord", 80),
            plays("meet", "chrome", 90),
            plays("off", "vlc", 70),
            plays("still", "msedge", 60),
            plays("who", "", 40),
        ]);
        audio.one("off").muted = true;
        audio.one("still").active = false;
        audio.callers = vec!["chrome".into()];
        let mut ducker = folder.ducker(audio);
        ducker.lower();
        assert_eq!(levels(&ducker), [30, 15, 80, 90, 70, 60, 40]);
        assert!(folder.file().exists());
        ducker.raise();
        assert_eq!(levels(&ducker), [100, 50, 80, 90, 70, 60, 40]);
        assert!(!folder.file().exists());
        let touched = |id: &str| ducker.audio.changes.iter().any(|c| c.0 == id);
        assert!(touched("song") && touched("game"));
        assert!(
            !["call", "meet", "off", "still", "who"]
                .iter()
                .any(|id| touched(id))
        );
    }

    #[test]
    fn it_fades_in_steps_both_ways() {
        let folder = Folder::new("fade");
        let mut ducker = folder.ducker(Fake::of(vec![plays("a", "vlc", 100)]));
        ducker.lower();
        ducker.raise();
        let set: Vec<f32> = ducker.audio.changes.iter().filter_map(|c| c.1).collect();
        assert_eq!(set.len(), 2 * STEPS);
        assert!(set[..STEPS].is_sorted_by(|a, b| a > b), "{set:?}");
        assert!(set[STEPS..].is_sorted(), "{set:?}");
    }

    #[test]
    fn what_the_user_moved_meanwhile_stays_there() {
        let folder = Folder::new("moved");
        let mut ducker = folder.ducker(Fake::of(vec![
            plays("a", "vlc", 100),
            plays("b", "spotify", 100),
        ]));
        ducker.lower();
        ducker.audio.one("a").level = 0.62;
        ducker.raise();
        assert_eq!(levels(&ducker), [62, 100]);
        assert!(!folder.file().exists(), "nothing is owed to it");
        ducker.lower();
        ducker.audio.one("a").level = 0.0;
        ducker.raise();
        assert_eq!(levels(&ducker), [0, 100]);
    }

    #[test]
    fn a_second_start_takes_no_low_level_for_the_program_s_own() {
        let folder = Folder::new("twice");
        let mut ducker = folder.ducker(Fake::of(vec![plays("a", "vlc", 80)]));
        ducker.lower();
        ducker.lower();
        assert_eq!(levels(&ducker), [24]);
        ducker.raise();
        ducker.raise();
        assert_eq!(levels(&ducker), [80]);
        for _ in 0..20 {
            ducker.lower();
            ducker.raise();
        }
        assert_eq!(levels(&ducker), [80], "nothing is lost on the way");
    }

    #[test]
    fn a_crash_is_made_good_at_the_next_start() {
        let folder = Folder::new("crash");
        let mut ducker = folder.ducker(Fake::of(vec![
            plays("a", "vlc", 100),
            plays("b", "spotify", 100),
            plays("c", "javaw", 100),
        ]));
        ducker.lower();
        let mut audio = Fake::of(ducker.audio.all.clone());
        drop(ducker);
        audio.one("b").level = 0.5;
        // It ended in the middle of a fade.
        audio.one("c").level = 0.65;
        let mut next = folder.ducker(audio);
        next.restore();
        assert_eq!(levels(&next), [100, 50, 100]);
        assert!(!folder.file().exists());
        next.restore();
        assert_eq!(next.audio.changes.iter().filter(|c| c.0 == "b").count(), 0);
    }

    #[test]
    fn the_old_levels_are_written_before_anything_is_lowered() {
        let folder = Folder::new("first");
        // A file where the folder should be, so nothing can be written.
        let blocked = folder.0.join("x");
        fs::write(&blocked, "").unwrap();
        let audio = Fake::of(vec![plays("a", "vlc", 100)]);
        let mut ducker = Ducker::new(audio, blocked.join("ducked.json"), |_| {});
        ducker.lower();
        assert!(ducker.audio.changes.is_empty());
        ducker.raise();
        assert_eq!(levels(&ducker), [100]);
        thread_local!(static SEEN: Cell<bool> = const { Cell::new(false) });
        thread_local!(static AT: RefCell<PathBuf> = RefCell::default());
        AT.set(folder.file());
        let audio = Fake::of(vec![plays("a", "vlc", 100)]);
        let mut ducker = Ducker::new(audio, folder.file(), |_| {
            let kept = AT.with_borrow(|file| read(file));
            SEEN.set(kept.len() == 1 && kept[0].old == 1.0);
        });
        ducker.lower();
        assert!(SEEN.get());
    }

    #[test]
    fn a_program_closed_meanwhile_gets_its_level_back_when_it_returns() {
        let folder = Folder::new("closed");
        let mut ducker = folder.ducker(Fake::of(vec![
            plays("a1", "vlc", 100),
            plays("b", "spotify", 100),
        ]));
        ducker.lower();
        ducker.audio.all.remove(0);
        ducker.audio.all.push(plays("new", "firefox", 90));
        ducker.raise();
        assert_eq!(
            levels(&ducker),
            [100, 90],
            "what came meanwhile is as it was"
        );
        assert_eq!(read(&folder.file()).len(), 1);
        // Windows starts it as low as it ended.
        let mut again = plays("a2", "vlc", 30);
        again.active = false;
        ducker.audio.all.push(again);
        ducker.lower();
        assert_eq!(levels(&ducker), [30, 27, 100]);
        ducker.raise();
        assert_eq!(levels(&ducker), [100, 90, 100]);
        assert!(!folder.file().exists());
        // The end of any listen looks for it too, also of one that lowers nothing.
        ducker.audio.one("a2").active = true;
        ducker.lower();
        ducker.audio.all.pop();
        ducker.raise();
        assert_eq!(read(&folder.file()).len(), 1);
        ducker.audio.all.push(plays("a3", "vlc", 30));
        ducker.raise();
        assert_eq!(levels(&ducker), [100, 90, 100]);
        assert!(!folder.file().exists());
    }

    #[test]
    fn without_an_answer_of_the_audio_the_file_waits() {
        let folder = Folder::new("broken");
        let mut ducker = folder.ducker(Fake::of(vec![plays("a", "vlc", 100)]));
        ducker.audio.broken = true;
        ducker.lower();
        assert!(!folder.file().exists());
        ducker.audio.broken = false;
        ducker.lower();
        ducker.audio.broken = true;
        ducker.raise();
        assert!(folder.file().exists());
        ducker.audio.broken = false;
        ducker.lower();
        ducker.raise();
        assert_eq!(levels(&ducker), [100]);
        assert!(!folder.file().exists());
    }

    #[test]
    fn a_file_that_is_not_nyx_s_changes_nothing() {
        let folder = Folder::new("foreign");
        for text in [
            "",
            "{",
            "{}",
            r#"[{"id":"a","key":"vlc","old":7.0,"low":1.0}]"#,
            r#"[{"id":"a","key":"vlc","old":0.2,"low":1.0}]"#,
            r#"[{"id":"a","key":"vlc","old":-1.0,"low":-1.0}]"#,
        ] {
            fs::write(folder.file(), text).unwrap();
            let mut ducker = folder.ducker(Fake::of(vec![plays("a", "vlc", 100)]));
            ducker.restore();
            assert!(ducker.audio.changes.is_empty(), "{text}");
        }
    }

    /// Runs the thread's loop over `jobs`, each sent once `apart` more levels were set than before
    /// the last, then hangs up; answers how it left all.
    fn served(
        name: &str,
        longest: Duration,
        apart: usize,
        jobs: Vec<Job>,
    ) -> Vec<(String, Option<f32>)> {
        #[derive(Clone)]
        struct Shared(std::rc::Rc<RefCell<Fake>>, Arc<AtomicU32>);
        impl Sessions for Shared {
            fn list(&mut self) -> Result<Vec<Session>, String> {
                self.0.borrow_mut().list()
            }
            fn callers(&mut self) -> Vec<String> {
                self.0.borrow_mut().callers()
            }
            fn level(&self, id: &str) -> Option<f32> {
                self.0.borrow().level(id)
            }
            fn set(&mut self, id: &str, to: Option<f32>, mute: Option<bool>) -> Result<(), String> {
                let set = self.0.borrow_mut().set(id, to, mute);
                self.1.fetch_add(1, Ordering::SeqCst);
                set
            }
        }
        let folder = Folder::new(name);
        let sets = Arc::new(AtomicU32::new(0));
        let fake = Fake::of(vec![plays("a", "vlc", 100)]);
        let audio = Shared(std::rc::Rc::new(RefCell::new(fake)), sets.clone());
        let (tx, rx) = channel();
        let sends = thread::spawn(move || {
            for (i, job) in jobs.into_iter().enumerate() {
                // Bounded: a level never set fails the count, it does not hang.
                for _ in 0..500 {
                    if sets.load(Ordering::SeqCst) as usize >= i * apart {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                tx.send(job).unwrap();
            }
        });
        serve(
            &rx,
            Ducker::new(audio.clone(), folder.file(), |_| {}),
            longest,
        );
        sends.join().unwrap();
        assert!(!folder.file().exists());
        let audio = audio.0.borrow();
        assert!(near(audio.all[0].level, 100), "all is back at the end");
        audio.changes.iter().map(|c| (c.0.clone(), c.1)).collect()
    }

    #[test]
    fn the_thread_brings_all_back_at_a_lost_end_an_order_and_its_own_end() {
        let long = Duration::from_secs(60);
        let listen = || Job::Listen(true);
        assert_eq!(served("end", long, 0, vec![listen()]).len(), 2 * STEPS);
        assert_eq!(
            served("again", long, 0, vec![listen(), listen()]).len(),
            2 * STEPS
        );
        // The first listen's end never came, so the second lowers anew.
        let short = Duration::from_millis(20);
        assert_eq!(
            served("lost", short, 2 * STEPS, vec![listen(), listen()]).len(),
            4 * STEPS
        );
        let (done, settled) = sync_channel(1);
        let jobs = vec![listen(), Job::Settle(done), listen()];
        assert_eq!(served("settle", long, 0, jobs).len(), 4 * STEPS);
        assert_eq!(settled.try_recv(), Ok(()));
    }

    #[test]
    fn what_could_not_be_brought_back_is_tried_again_without_a_listen() {
        struct Later(Fake, Arc<AtomicU32>);
        impl Sessions for Later {
            fn list(&mut self) -> Result<Vec<Session>, String> {
                let looks = self.1.fetch_add(1, Ordering::SeqCst) + 1;
                self.0.broken = (2..5).contains(&looks);
                self.0.list()
            }
            fn callers(&mut self) -> Vec<String> {
                self.0.callers()
            }
            fn level(&self, id: &str) -> Option<f32> {
                self.0.level(id)
            }
            fn set(&mut self, id: &str, to: Option<f32>, mute: Option<bool>) -> Result<(), String> {
                self.0.set(id, to, mute)
            }
        }
        let folder = Folder::new("later");
        let file = folder.file();
        let looks = Arc::new(AtomicU32::new(0));
        let looked = looks.clone();
        let (tx, rx) = channel();
        let jobs = thread::spawn(move || {
            tx.send(Job::Listen(true)).unwrap();
            tx.send(Job::Listen(false)).unwrap();
            // The end of the thread tries once more, so it must be back before.
            for _ in 0..100 {
                thread::sleep(Duration::from_millis(20));
                if looked.load(Ordering::SeqCst) >= 5 && !file.exists() {
                    return true;
                }
            }
            false
        });
        let audio = Later(Fake::of(vec![plays("a", "vlc", 100)]), looks);
        let ducker = Ducker::new(audio, folder.file(), |_| {});
        serve(&rx, ducker, Duration::from_millis(20));
        assert!(jobs.join().unwrap(), "nothing came back by itself");
    }

    #[test]
    fn off_it_tells_the_thread_nothing_and_an_order_does_not_wait() {
        watch(false);
        listen(true);
        assert_eq!(lowered(), None);
        watch(true);
        listen(true);
        assert_eq!(lowered(), Some(true));
        stop();
        let before = std::time::Instant::now();
        settle()();
        assert!(before.elapsed() < SETTLE);
        // A test never reaches the speakers.
        gate::held();
        begin();
        assert_eq!(gate::held(), ["duck"]);
        assert!(JOBS.with_borrow(Option::is_none));
    }
}
