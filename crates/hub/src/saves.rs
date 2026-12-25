//! "Oyun kayıtlarımı yedekle": has Ludusavi, a program the user installs, back up the saves of
//! games. Nyx never fetches it, and never restores, as that overwrites the saves of now. Only the
//! user's own sentence starts a backup, or the end of a game once the user turned that on: it is
//! no command of the rules, so no routine, timer or model reaches it. What Ludusavi answers is
//! text of another program: a success is told only when all of it says so.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    env, fs,
    io::Read,
    path::{Component, Path, PathBuf, Prefix},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use lantern_game::{End, GameConfig, GameInfo, Process};
use nyx_kubra::root::{inside, plain};
use nyx_light::{
    app,
    ui::{Hub, NyxState},
};
use slint::{Timer, TimerMode};
use windows::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW};

use crate::{command, gate, island, paths, settings::HubPrefs, shell, twins::human, voice, watch};

const EXE: &str = "ludusavi.exe";
const PAGE: &str = "https://github.com/mtkennerly/ludusavi";
/// `--force` asks nothing, as nobody would see the question. The list of games is fetched anew by
/// Ludusavi when it is old; without the internet the old one has to do.
const BACKUP: &[&str] = &["--try-manifest-update", "backup", "--api", "--force"];
/// How long a backup may take.
const LIMIT: Duration = Duration::from_secs(15 * 60);
const POLL: Duration = Duration::from_millis(100);
const RAM_LIMIT: usize = 2 << 30;
/// The longest answer read; it names every file of every game.
const MAX_ANSWER: usize = 32 << 20;
/// How long after a game its last save may still be written.
const AFTER_GAME: Duration = Duration::from_secs(10);
/// The most games whose end is waited for at a time, which costs a handle each.
const MAX_GAMES: usize = 8;
/// Lies in the settings folder while a backup runs, so one that Nyx did not see end is told.
const MARK: &str = "saves.unfinished";
/// The most folders of winget looked through.
const MAX_PACKAGES: usize = 2_000;

const STARTED: &str = "Oyun kayıtlarını Ludusavi ile yedekliyorum, bitince söylerim.";
const BUSY: &str = "Oyun kayıtlarını zaten yedekliyorum.";
const MISSING: &str = "Ludusavi'yi bulamadım: kurmak için «Ludusavi'nin sayfasını aç» de, kuruluysa \
yolunu Ayarlar'a yaz.";
const RESTORE: &str = "Geri yükleme şimdiki kayıtların üzerine yazar, bu yüzden Ludusavi'nin kendi \
penceresinden yapılır; açmam için «Ludusavi'yi aç» de.";
const SILENT: &str = "Ludusavi yedekleme sonucunu bildirmedi, yedek alınmamış olabilir. Ludusavi'yi \
açıp bir kez elle dene.";
const UNCLEAR: &str = "Ludusavi'nin yanıtını anlayamadım, yedek alınmamış olabilir. Ludusavi'yi açıp \
kontrol et.";
const REPORTED: &str = "Ludusavi hata bildirdi, yedek eksik olabilir. Ludusavi'yi açıp kontrol et.";
const LONG: &str = "Ludusavi'nin yanıtı çok uzun, yedeğin tamamlandığından emin değilim.";
const SLOW: &str = "Yedekleme 15 dakikada bitmedi, durdurdum; yedek eksik olabilir.";
const UNFINISHED: &str = "Son oyun kaydı yedeklemesi Nyx kapanınca yarıda kaldı, yedek eksik \
olabilir; «oyun kayıtlarımı yedekle» diyerek yenile.";
const OTHER: &str = "Kayıt yedeği bekliyor: açık oyun kalmayınca yedekleyeceğim.";
const UNKNOWN_END: &str = "Açılan bir oyunun ne zaman kapandığını göremiyorum, o kapanınca yedekleme başlamaz; \
istersen «oyun kayıtlarımı yedekle» de.";

thread_local! {
    /// Ends the backup under way.
    static RUN: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
    static LATER: Timer = Timer::default();
    /// The games that still run.
    static GAMES: RefCell<Vec<Watched>> = const { RefCell::new(Vec::new()) };
    /// Whether a backup waits for one of them, which is told once.
    static DELAYED: Cell<bool> = const { Cell::new(false) };
    /// The game told last, which the light goes on telling after it ended.
    static LAST: Cell<Option<Process>> = const { Cell::new(None) };
    /// The path of [`MARK`].
    static MARKED: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    /// Whether the end of a game starts a backup.
    static AUTO: Cell<bool> = const { Cell::new(false) };
    /// Where the user says the program is; empty to look for it.
    static CHOSEN: RefCell<String> = const { RefCell::new(String::new()) };
    /// How the last backup or change of the settings went, for the page.
    static NOTE: RefCell<String> = const { RefCell::new(String::new()) };
}

struct Watched {
    game: GameInfo,
    /// A game by name. Any other one only filled the screen and may be no game at all.
    listed: bool,
    _end: End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ask {
    Backup,
    Restore,
    /// Ludusavi's own window.
    Open,
    /// Where to get it.
    Page,
}

/// Whether `text` asks for the saves of games or for Ludusavi.
pub fn asked(text: &str) -> bool {
    parse(text).is_some()
}

/// Every word must belong to such a request, so "dosyalarımı yedekle" is none.
fn parse(text: &str) -> Option<Ask> {
    const FILLER: &[&str] = &[
        "lutfen", "hadi", "simdi", "bana", "misin", "misiniz", "musun", "musunuz", "tum", "butun",
        "benim",
    ];
    const GAME: &[&str] = &[
        "oyun",
        "oyunun",
        "oyunumun",
        "oyunlarin",
        "oyunlarimin",
        "oyunlar",
    ];
    const RECORDS: &[&str] = &[
        "kayitlari",
        "kayitlarini",
        "kayitlarimi",
        "kayitlarin",
        "kayitlarinin",
        "kayitlarimin",
        "kaydi",
        "kaydini",
        "kaydimi",
        "kaydin",
        "kaydimin",
    ];
    const SAVES: &[&str] = &[
        "save",
        "savei",
        "savemi",
        "saveleri",
        "savelerini",
        "savelerimi",
        "savelerin",
        "savelerimin",
    ];
    const BACKUPS: &[&str] = &["yedegi", "yedegini", "yedegimi", "yedekleri", "yedeklerini"];
    let folded = nyx_intent::fold(&text.replace(['\'', '’'], ""));
    let words: Vec<&str> = folded
        .split_whitespace()
        .filter(|w| !FILLER.contains(w))
        .collect();
    match words.as_slice() {
        ["ludusavi" | "ludusaviyi", "ac" | "acar" | "acsana"] => return Some(Ask::Open),
        [
            "ludusavi" | "ludusavinin",
            "sayfasini" | "sitesini",
            "ac" | "acar" | "acsana",
        ] => return Some(Ask::Page),
        _ => {}
    }
    let (game, rest) = match words.split_first() {
        Some((first, rest)) if GAME.contains(first) => (true, rest),
        _ => (false, words.as_slice()),
    };
    let (what, rest) = rest.split_first()?;
    let (records, saves) = (RECORDS.contains(what), SAVES.contains(what));
    match rest {
        ["yedekle" | "yedekler" | "yedeklesene"] | ["yedegini" | "yedek", "al" | "alir"]
            if saves || (game && records) =>
        {
            Some(Ask::Backup)
        }
        [
            "geri",
            "yukle" | "yukler" | "getir" | "getirir" | "al" | "alir",
        ] if saves || records || (game && BACKUPS.contains(what)) => Some(Ask::Restore),
        _ => None,
    }
}

/// Does what `text` asks for and answers what is said at once; `None` when it asks for something
/// else. How it went is told later.
pub fn heard(text: &str) -> Option<Result<String, String>> {
    Some(match parse(text)? {
        Ask::Backup => begin(false).map(|()| STARTED.into()),
        // Nothing here restores: the user decides in Ludusavi's own window.
        Ask::Restore => Ok(RESTORE.into()),
        Ask::Open => {
            let chosen = CHOSEN.with_borrow(Clone::clone);
            away("nyx-ludusavi", move || open(&chosen)).map(|()| "Ludusavi'yi açıyorum.".into())
        }
        Ask::Page => open_page().map(|()| "Ludusavi'nin sayfasını açıyorum.".into()),
    })
}

/// Runs `work` on a thread, as it waits for the disk or another program, and tells its failure.
fn away(
    name: &str,
    work: impl FnOnce() -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            if let Err(why) = work() {
                // Fails only while the app quits.
                let _ = slint::invoke_from_event_loop(move || {
                    voice::timed_failure(why);
                });
            }
        })
        .map(drop)
        .map_err(|e| format!("Açamadım: {e}"))
}

fn open_page() -> Result<(), String> {
    away("nyx-ludusavi-page", || command::open_url(PAGE))
}

/// Opens Ludusavi's window.
fn open(chosen: &str) -> Result<(), String> {
    let exe = find(chosen)?;
    gate::pass("ludusavi")?;
    program(&exe)
        .spawn()
        .map(drop)
        .map_err(|e| format!("Ludusavi açılamadı: {e}"))
}

/// The choices read at the start. Tells of a backup that the end of the last run cut off.
pub fn start(file: &Path) {
    let prefs = HubPrefs::load(file);
    AUTO.set(prefs.saves_after_game);
    CHOSEN.set(prefs.ludusavi);
    let mark = file.with_file_name(MARK);
    // Told again at the next start only if the mark cannot be removed.
    if fs::remove_file(&mark).is_ok() {
        done(Err(UNFINISHED.into()), false);
    }
    MARKED.set(Some(mark));
}

/// Ends a backup under way, as its program must not outlive Nyx unseen; [`start`] tells of it.
pub fn stop() {
    LATER.with(Timer::stop);
    GAMES.take();
    if let Some(stop) = RUN.take() {
        stop.store(true, Ordering::Release);
    }
}

/// Learns which game plays, whenever that may have changed. The light calls a game over once it is
/// covered or the light is gone, so only the end of its process counts here.
pub fn look() {
    let game = app::with(|app| {
        let config = &app.game_prefs.borrow().watch;
        settle(config);
        let game = app.with_game(|g| g.live().game).flatten()?;
        let listed = config.lists(&game);
        (!config.excludes(&game.exe)).then_some((game, listed))
    });
    if let Some((game, listed)) = game.flatten() {
        seen(game, listed);
    }
}

/// Follows what the user says is a game or is none.
fn settle(config: &GameConfig) {
    GAMES.with_borrow_mut(|games| {
        games.retain_mut(|g| {
            g.listed = config.lists(&g.game);
            let stays = !config.excludes(&g.game.exe);
            if !stays && LAST.get() == Some(g.game.process) {
                // Or it would not be watched once the user takes that back.
                LAST.set(None);
            }
            stays
        });
    });
    // What the backup waited for may be no game any more, so its end would not bring it back.
    if DELAYED.get() && !playing() {
        DELAYED.set(false);
        later();
    }
}

/// Whether a game by name still runs, perhaps behind another window.
fn playing() -> bool {
    GAMES.with_borrow(|games| games.iter().any(|g| g.listed))
}

/// Waits for the end of `game`, once for each run of it, whether the switch is on by now or not.
fn seen(game: GameInfo, listed: bool) {
    let process = game.process;
    let old = LAST.get() == Some(process);
    if old || GAMES.with_borrow(|games| games.iter().any(|g| g.game.process == process)) {
        return LAST.set(Some(process));
    }
    // One that is a game for sure takes the place of the oldest that may be none.
    let full = GAMES.with_borrow(|games| games.len() >= MAX_GAMES);
    let out = GAMES.with_borrow(|games| games.iter().position(|g| !g.listed));
    if full && (!listed || out.is_none()) {
        return;
    }
    let end = process.on_end(move || {
        // Fails only while the app quits.
        let _ = slint::invoke_from_event_loop(move || ended(process));
    });
    LAST.set(Some(process));
    let Ok(end) = end else { return unknown() };
    GAMES.with_borrow_mut(|games| {
        if let Some(out) = out.filter(|_| full) {
            games.remove(out);
        }
        games.push(Watched {
            game,
            listed,
            _end: end,
        });
    });
}

/// Windows does not let Nyx see the end of a game, as with one that has more rights. Only the page
/// tells it, as nobody asked and a game is just starting.
fn unknown() {
    if AUTO.get() {
        noted(UNKNOWN_END);
    }
}

/// The process of a game ended; one that is not watched any more starts nothing.
fn ended(process: Process) {
    let left = GAMES.with_borrow_mut(|games| {
        let at = games.iter().position(|g| g.game.process == process)?;
        Some(games.remove(at))
    });
    if left.is_some() && AUTO.get() {
        later();
    }
}

fn later() {
    LATER.with(|later| later.start(TimerMode::SingleShot, AFTER_GAME, due));
}

/// Backs up what the games that ended left, once nothing writes saves any more.
fn due() {
    if !AUTO.get() {
        return;
    }
    // It may be writing. Its end brings this back.
    if playing() {
        if !DELAYED.replace(true) {
            noted(OTHER);
        }
        return;
    }
    DELAYED.set(false);
    // One under way may have passed this game's saves already.
    if running() {
        return later();
    }
    if let Err(why) = begin(true) {
        done(Err(why), true);
    }
}

fn running() -> bool {
    RUN.with_borrow(Option::is_some)
}

/// Starts a backup; `quiet` when no sentence asked for it.
fn begin(quiet: bool) -> Result<(), String> {
    if running() {
        return Err(BUSY.into());
    }
    gate::pass("saves")?;
    let stop = Arc::new(AtomicBool::new(false));
    let (flag, chosen) = (stop.clone(), CHOSEN.with_borrow(Clone::clone));
    let mark = MARKED.with_borrow(Clone::clone);
    thread::Builder::new()
        .name("nyx-saves".into())
        .spawn(move || {
            let result = find(&chosen).and_then(|exe| {
                let mut command = program(&exe);
                command.args(BACKUP);
                let result = marked(mark.as_deref(), &flag, || {
                    run(command, LIMIT, MAX_ANSWER, &flag)
                });
                let (code, answer) = result?;
                verdict(code, &answer)
            });
            // Fails only while the app quits.
            let _ = slint::invoke_from_event_loop(move || {
                if RUN.take().is_some() {
                    done(result, quiet);
                }
            });
        })
        .map_err(|e| format!("Yedeklemeyi başlatamadım: {e}"))?;
    RUN.set(Some(stop));
    Ok(())
}

/// Does `work` with `mark` on the disk, which stays when Nyx ends meanwhile or `stop` says so.
fn marked<T>(mark: Option<&Path>, stop: &AtomicBool, work: impl FnOnce() -> T) -> T {
    let Some(mark) = mark else { return work() };
    // A disk that takes no mark is no reason against a backup; only the note is lost then.
    let _ = fs::write(mark, "");
    let result = work();
    if !stop.load(Ordering::Acquire) {
        let _ = fs::remove_file(mark);
    }
    result
}

/// Tells how a backup went. One nobody asked for is told aloud only when it failed.
fn done(result: Result<String, String>, quiet: bool) {
    let (Ok(line) | Err(line)) = &result;
    noted(line);
    match result {
        Ok(line) if quiet => {
            // The page has it as well, so nothing is lost if Nyx has something else to show.
            if !voice::occupied() {
                watch::show_silently(&line);
            }
        }
        Ok(line) => voice::timed_result(NyxState::Happy, line),
        Err(why) if quiet => voice::timed_result(NyxState::Error, why),
        Err(why) => voice::timed_failure(why),
    }
}

fn noted(line: &str) {
    NOTE.set(line.to_owned());
    shell::saves_changed();
}

fn program(exe: &Path) -> Command {
    let mut command = Command::new(exe);
    // Not where Nyx was started, from which Windows would take libraries.
    if let Some(folder) = exe.parent() {
        command.current_dir(folder);
    }
    command
}

/// Runs `command` hidden in a job of its own for at most `limit` or until `stop`, and answers its
/// exit code and what it wrote, at most `most` bytes.
fn run(
    mut command: Command,
    limit: Duration,
    most: usize,
    stop: &AtomicBool,
) -> Result<(Option<i32>, Vec<u8>), String> {
    // An open input would be waited for: Ludusavi takes names of games from it.
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let flags = CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS;
    let (mut child, job) = nyx_voice::job::spawn(&mut command, flags, RAM_LIMIT)
        .map_err(|e| format!("Ludusavi başlatılamadı: {e}"))?;
    let output = child.stdout.take();
    // On a thread, as the pipe may stand still; it ends with the child.
    let output = thread::spawn(move || {
        let mut answer = Vec::new();
        let read = output.map(|pipe| pipe.take(most as u64 + 1).read_to_end(&mut answer));
        read.is_some_and(|read| read.is_ok()).then_some(answer)
    });
    let started = Instant::now();
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status.code()),
            Ok(None) if started.elapsed() > limit || stop.load(Ordering::Acquire) => {
                break Err(SLOW.to_owned());
            }
            Ok(None) => thread::sleep(POLL),
            Err(e) => break Err(format!("Ludusavi'nin sonucunu alamadım: {e}")),
        }
    };
    // Kills it, and whatever it started, if it still runs.
    drop(job);
    let _ = child.wait();
    let answer = output.join().ok().flatten();
    let code = ended?;
    let answer = answer.ok_or(UNCLEAR)?;
    if answer.len() > most {
        return Err(LONG.into());
    }
    Ok((code, answer))
}

/// The answer of `ludusavi backup --api`, of which only this is read.
#[derive(serde::Deserialize)]
struct Answer {
    overall: Option<Overall>,
    errors: Option<HashMap<String, serde_json::Value>>,
    games: HashMap<String, Game>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Overall {
    total_games: u64,
    total_bytes: u64,
    processed_games: u64,
    processed_bytes: u64,
}

#[derive(serde::Deserialize)]
struct Game {
    #[serde(default)]
    failed: bool,
    #[serde(default)]
    files: HashMap<String, Item>,
    #[serde(default)]
    registry: HashMap<String, Item>,
}

#[derive(serde::Deserialize)]
struct Item {
    #[serde(default)]
    failed: bool,
}

/// What is told of a backup that ended with `code` and wrote `answer`.
fn verdict(code: Option<i32>, answer: &[u8]) -> Result<String, String> {
    if answer.trim_ascii().is_empty() {
        return Err(SILENT.into());
    }
    let answer: Answer = serde_json::from_slice(answer).map_err(|_| UNCLEAR)?;
    let item = |items: &HashMap<String, Item>| items.values().any(|item| item.failed);
    let failed = answer
        .games
        .values()
        .filter(|game| game.failed || item(&game.files) || item(&game.registry))
        .count();
    let mut errors: Vec<String> = answer
        .errors
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, value)| !value.is_null() && *value != false)
        .map(|(name, _)| name)
        .collect();
    let some = errors.iter().any(|name| name == "someGamesFailed");
    let overall = answer
        .overall
        .filter(|o| o.processed_games <= o.total_games && o.processed_bytes <= o.total_bytes);
    let Some(overall) = overall else {
        return Err(if failed > 0 || !errors.is_empty() {
            REPORTED.into()
        } else {
            UNCLEAR.into()
        });
    };
    let saved = format!(
        "{} oyunun kaydı yedeklendi, toplam {}",
        overall.processed_games,
        human(overall.processed_bytes)
    );
    if failed > 0 || some {
        let failed = match failed {
            0 => "bazı oyunlarınki".to_owned(),
            n => format!("{n} oyununki"),
        };
        return Err(format!(
            "{saved}; ama {failed} yedeklenemedi. Ludusavi'yi açıp hangileri olduğuna bak."
        ));
    }
    let all = errors.len();
    errors.retain(|name| !["cloudConflict", "cloudSyncFailed"].contains(&name.as_str()));
    let cloud = errors.len() < all;
    if code != Some(0) || !errors.is_empty() {
        return Err(REPORTED.into());
    }
    if overall.processed_games == 0 {
        return Err("Ludusavi yedeklenecek oyun kaydı bulamadı.".into());
    }
    if cloud {
        return Err(format!(
            "{saved}; ama buluta eşitlenemedi. Ludusavi'yi açıp bulut ayarına bak."
        ));
    }
    Ok(format!("{saved}."))
}

/// The program to run: the one the user chose and no other, else the first in the PATH or where
/// winget and scoop put it.
fn find(chosen: &str) -> Result<PathBuf, String> {
    let (roots, here) = (paths::roots(), env::current_dir().ok());
    if !chosen.is_empty() {
        return usable(Path::new(chosen), &roots, here.as_deref());
    }
    let var = |name: &str| env::var_os(name).map(PathBuf::from);
    let path = env::var_os("PATH").unwrap_or_default();
    candidates(env::split_paths(&path).collect(), var)
        .iter()
        .find_map(|exe| usable(exe, &roots, here.as_deref()).ok())
        .ok_or_else(|| MISSING.into())
}

/// Where the program may be, in the order it is looked for.
fn candidates(path: Vec<PathBuf>, var: impl Fn(&str) -> Option<PathBuf>) -> Vec<PathBuf> {
    let mut folders = path;
    let winget = [
        var("LOCALAPPDATA").map(|p| p.join(r"Microsoft\WinGet")),
        var("ProgramFiles").map(|p| p.join("WinGet")),
    ];
    for winget in winget.into_iter().flatten() {
        folders.push(winget.join("Links"));
        let packages = fs::read_dir(winget.join("Packages"));
        folders.extend(
            packages
                .into_iter()
                .flatten()
                .take(MAX_PACKAGES)
                .flatten()
                .filter(|entry| {
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    name.starts_with("mtkennerly.ludusavi_")
                })
                .map(|entry| entry.path()),
        );
    }
    let scoop = [
        var("SCOOP").or_else(|| var("USERPROFILE").map(|p| p.join("scoop"))),
        // Its usual place in ProgramData is a folder that anyone on this PC could have made.
        var("SCOOP_GLOBAL"),
    ];
    for scoop in scoop.into_iter().flatten() {
        folders.push(scoop.join(r"apps\ludusavi\current"));
        folders.push(scoop.join("shims"));
    }
    folders.into_iter().map(|folder| folder.join(EXE)).collect()
}

/// `exe` as the real file to run, or why it is not run: it has to be a file called ludusavi.exe
/// on a local drive, neither in the current folder `here` nor in one of the user's document
/// folders `roots`, where anything may have been downloaded to.
fn usable(exe: &Path, roots: &[PathBuf], here: Option<&Path>) -> Result<PathBuf, String> {
    let named = |path: &Path| {
        path.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(EXE))
    };
    let local = exe.is_absolute()
        && matches!(exe.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_)));
    if !local || !named(exe) {
        return Err(r"ludusavi.exe'nin tam yolunu yaz: C:\Programlar\ludusavi.exe gibi.".into());
    }
    // winget's is a link, and the version scoop uses now is one.
    let real = fs::canonicalize(exe)
        .and_then(|real| Ok((fs::metadata(&real)?.is_file(), real)))
        .map_err(|_| "Ludusavi yazılan yerde yok.".to_owned())?;
    let real = match real {
        (true, real) if named(&real) => plain(&real)?,
        _ => return Err("Bu yoldaki dosya ludusavi.exe değil.".into()),
    };
    for path in [exe, real.as_path()] {
        let folder = path.parent();
        let is_here = folder
            .zip(here)
            .is_some_and(|(folder, here)| inside(folder, here) && inside(here, folder));
        if is_here || roots.iter().any(|root| inside(root, path)) {
            return Err(
                "Dosya klasörlerindeki bir programı çalıştırmam; Ludusavi'yi başka bir \
                        klasöre taşı."
                    .into(),
            );
        }
    }
    Ok(real)
}

/// Keeps where the program is; an empty `text` has it looked for again.
fn set_program(text: &str) -> Result<(), String> {
    // Explorer's "copy as path" adds the quotes.
    let text = text.trim().trim_matches('"').trim();
    if !text.is_empty() {
        usable(
            Path::new(text),
            &paths::roots(),
            env::current_dir().ok().as_deref(),
        )?;
    }
    island::write(|prefs| prefs.ludusavi = text.to_owned())
        .map_err(|e| format!("Ludusavi'nin yolu kaydedilemedi ({e}), değişiklik yapılmadı."))?;
    CHOSEN.set(text.to_owned());
    Ok(())
}

fn set_auto(on: bool) -> Result<(), String> {
    island::write(|prefs| prefs.saves_after_game = on)
        .map_err(|e| format!("Seçim kaydedilemedi ({e}), değişiklik yapılmadı."))?;
    AUTO.set(on);
    if !on {
        LATER.with(Timer::stop);
        DELAYED.set(false);
    }
    Ok(())
}

/// Whether the saves are backed up by themselves after a game.
pub fn auto() -> bool {
    AUTO.get()
}

pub fn bind(hub: &Hub) {
    fill(hub);
    let tell = |result: Result<(), String>| noted(&result.err().unwrap_or_default());
    hub.on_set_saves_after_game(move |on| tell(set_auto(on)));
    hub.on_set_ludusavi(move |text| tell(set_program(&text)));
    hub.on_open_ludusavi_page(move || tell(open_page()));
}

/// Shows the choices and how the last backup went.
pub fn fill(hub: &Hub) {
    hub.set_saves_after_game(AUTO.get());
    hub.set_ludusavi(CHOSEN.with_borrow(|path| path.as_str().into()));
    hub.set_saves_note(NOTE.with_borrow(|note| note.as_str().into()));
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn only_the_saves_of_games_are_backed_up() {
        for text in [
            "oyun kayıtlarımı yedekle",
            "Oyun kayıtlarını yedekler misin?",
            "lütfen tüm oyunlarımın kayıtlarını yedekle",
            "savelerimi yedekle",
            "oyun kayıtlarımın yedeğini al",
        ] {
            assert_eq!(parse(text), Some(Ask::Backup), "{text}");
        }
        for text in [
            "kayıtları geri yükle",
            "oyun kayıtlarımı geri yükle",
            "oyun yedeğini geri yükle",
            "save'lerimi geri getir",
        ] {
            assert_eq!(parse(text), Some(Ask::Restore), "{text}");
        }
        for text in ["Ludusavi'yi aç", "ludusaviyi açar mısın"] {
            assert_eq!(parse(text), Some(Ask::Open), "{text}");
        }
        assert_eq!(parse("Ludusavi'nin sayfasını aç"), Some(Ask::Page));
        for text in [
            "",
            "oyun",
            "Dosyalarımı yedekle",
            "Annemin fotoğraflarını yedekle",
            "kayıtları yedekle",
            "oyun kayıtlarımı yedekleme",
            "oyun kayıtlarımı yedekledin mi",
            "oyun kayıtlarımı sil",
            "oyun kayıtları nerede",
            "oyunu geri yükle",
            "yedeği geri yükle",
            "5 dakika sonra oyun kayıtlarımı yedekle",
            "oyun kayıtlarımı yedekle ve bilgisayarı kapat",
            "ludusavi nedir",
            "oyunu kaydet",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    fn answer(overall: &str, errors: &str, games: &str) -> String {
        format!(r#"{{{errors} "overall": {overall}, "games": {{{games}}}}}"#)
    }

    /// As the documentation of Ludusavi has it.
    const OVERALL: &str = r#"{"totalGames": 3, "totalBytes": 3221225472, "processedGames": 2,
        "processedBytes": 1288490189, "changedGames": {"new": 1, "different": 0, "same": 1}}"#;
    const GOOD: &str = r#""Game 1": {"decision": "Processed", "change": "New", "files":
        {"C:/a.sav": {"change": "New", "bytes": 100}}, "registry": {}}"#;

    #[test]
    fn a_success_is_told_only_when_all_of_the_answer_says_so() {
        let good = answer(OVERALL, "", GOOD);
        assert_eq!(
            verdict(Some(0), good.as_bytes()),
            Ok("2 oyunun kaydı yedeklendi, toplam 1,2 GB.".into())
        );
        let fails = |code, answer: &str| verdict(code, answer.as_bytes()).unwrap_err();
        assert_eq!(fails(Some(1), &good), REPORTED);
        assert_eq!(fails(None, &good), REPORTED, "killed");
        for silent in ["", " \r\n"] {
            assert_eq!(fails(Some(0), silent), SILENT);
        }
        let cut = &good[..good.len() - 1];
        let more = format!("{good} x");
        let huge = OVERALL.replace("\"processedGames\": 2", "\"processedGames\": 9");
        let minus = OVERALL.replace("\"processedGames\": 2", "\"processedGames\": -2");
        for garbage in [
            "bir hata oldu",
            "[]",
            "{}",
            "null",
            cut,
            more.as_str(),
            &answer("null", "", GOOD),
            &answer("{}", "", GOOD),
            &answer(&huge, "", GOOD),
            &answer(&minus, "", GOOD),
            &format!(r#"{{"overall": {OVERALL}}}"#),
        ] {
            assert_eq!(fails(Some(0), garbage), UNCLEAR, "{garbage}");
        }
        let nothing = r#"{"totalGames": 0, "totalBytes": 0, "processedGames": 0,
            "processedBytes": 0}"#;
        assert!(fails(Some(0), &answer(nothing, "", "")).contains("bulamadı"));
    }

    #[test]
    fn a_part_that_failed_is_told() {
        let bad = r#""Game 2": {"decision": "Processed", "change": "New", "files":
            {"C:/b.sav": {"failed": true, "change": "New", "bytes": 1}}}"#;
        let games = format!("{GOOD}, {bad}");
        for errors in ["", r#""errors": {"someGamesFailed": true},"#] {
            // Also when the exit code says nothing of it.
            for code in [Some(0), Some(1)] {
                let why = verdict(code, answer(OVERALL, errors, &games).as_bytes()).unwrap_err();
                assert!(
                    why.starts_with("2 oyunun kaydı") && why.contains("1 oyununki"),
                    "{why}"
                );
            }
        }
        let flag = r#""Game 3": {"decision": "Processed", "change": "New", "failed": true}"#;
        assert!(verdict(Some(0), answer(OVERALL, "", flag).as_bytes()).is_err());
        let some = r#""errors": {"someGamesFailed": true},"#;
        let why = verdict(Some(1), answer(OVERALL, some, GOOD).as_bytes()).unwrap_err();
        assert!(why.contains("bazı oyunlarınki"), "{why}");
        for errors in [
            r#""errors": {"unknownGames": ["x"]},"#,
            r#""errors": {"yeni": 1},"#,
        ] {
            let answer = answer(OVERALL, errors, GOOD);
            assert_eq!(verdict(Some(0), answer.as_bytes()), Err(REPORTED.into()));
        }
        for cloud in ["cloudConflict", "cloudSyncFailed"] {
            let answer = answer(OVERALL, &format!(r#""errors": {{"{cloud}": {{}}}},"#), GOOD);
            let why = verdict(Some(0), answer.as_bytes()).unwrap_err();
            assert!(
                why.starts_with("2 oyunun kaydı yedeklendi") && why.contains("buluta eşitlenemedi"),
                "{why}"
            );
            assert_eq!(verdict(Some(1), answer.as_bytes()), Err(REPORTED.into()));
        }
        let none = answer(OVERALL, r#""errors": {"someGamesFailed": false},"#, GOOD);
        assert!(verdict(Some(0), none.as_bytes()).is_ok());
    }

    /// This test program as the child that `what` tells about.
    fn helper(what: &str) -> Command {
        let mut command = Command::new(env::current_exe().unwrap());
        command.args(["--exact", "saves::tests::child_of_a_test", "--nocapture"]);
        command.arg(format!("saves={what}"));
        command
    }

    /// The child, when started as one; nothing in a test run.
    #[test]
    fn child_of_a_test() {
        let what = env::args().find_map(|a| a.strip_prefix("saves=").map(str::to_owned));
        let Some(what) = what else { return };
        let mut out = std::io::stdout();
        match what.as_str() {
            "hangs" => thread::sleep(Duration::from_secs(60)),
            "floods" => while out.write_all(&[b'a'; 4096]).is_ok() {},
            _ => out.write_all(b"son").unwrap(),
        }
        std::process::exit(3);
    }

    #[test]
    fn the_program_is_bounded_in_time_and_words() {
        let go = AtomicBool::new(false);
        let long = Duration::from_secs(30);
        let (code, answer) = run(helper("ends"), long, 1 << 20, &go).unwrap();
        assert_eq!(code, Some(3));
        assert!(answer.ends_with(b"son"));
        assert_eq!(run(helper("floods"), long, 1000, &go), Err(LONG.into()));
        let started = Instant::now();
        let slow = run(helper("hangs"), Duration::from_millis(300), 1000, &go);
        assert_eq!(slow, Err(SLOW.into()));
        let stopped = AtomicBool::new(true);
        assert!(run(helper("hangs"), long, 1000, &stopped).is_err());
        assert!(started.elapsed() < long, "neither was waited for");
        let none = Command::new(r"C:\yok\ludusavi.exe");
        assert!(run(none, long, 1000, &go).is_err());
    }

    #[test]
    fn only_a_real_ludusavi_outside_the_users_files_is_run() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(r"..\..\target\saves-tests")
            .join(std::process::id().to_string());
        let _ = fs::remove_dir_all(&dir);
        let local = dir.join("Local");
        let package = local.join(r"Microsoft\WinGet\Packages\mtkennerly.ludusavi_x");
        let docs = dir.join("Belgeler");
        for folder in [&package, &docs] {
            fs::create_dir_all(folder).unwrap();
            // Not a program: nothing here is ever started.
            fs::write(folder.join(EXE), "x").unwrap();
        }
        fs::write(docs.join("baska.exe"), "x").unwrap();
        fs::create_dir_all(dir.join(r"klasör\ludusavi.exe")).unwrap();
        let dir = plain(&dir.canonicalize().unwrap()).unwrap();
        let (local, docs) = (dir.join("Local"), dir.join("Belgeler"));

        let var = |name: &str| (name == "LOCALAPPDATA").then(|| local.clone());
        let all = candidates(vec![PathBuf::from("."), docs.clone()], var);
        let roots = std::slice::from_ref(&docs);
        let found: Vec<PathBuf> = all
            .iter()
            .filter_map(|exe| usable(exe, roots, None).ok())
            .collect();
        let real = local.join(r"Microsoft\WinGet\Packages\mtkennerly.ludusavi_x\ludusavi.exe");
        assert_eq!(
            found,
            std::slice::from_ref(&real),
            "not the one among the documents"
        );
        assert!(usable(&real, roots, real.parent()).is_err(), "started here");
        assert!(usable(&docs.join(EXE), &[], None).is_ok());
        // Anyone on this PC could have made that folder.
        let var = |name: &str| (name == "ProgramData").then(|| local.clone());
        assert!(candidates(Vec::new(), var).is_empty());
        let var = |name: &str| (name == "SCOOP_GLOBAL").then(|| local.clone());
        assert_eq!(candidates(Vec::new(), var).len(), 2);
        for bad in [
            PathBuf::from(EXE),
            PathBuf::from(r"\\server\pay\ludusavi.exe"),
            PathBuf::from(r"C:ludusavi.exe"),
            docs.join("baska.exe"),
            docs.join(r"yok\ludusavi.exe"),
            dir.join(r"klasör\ludusavi.exe"),
        ] {
            assert!(usable(&bad, &[], None).is_err(), "{bad:?}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    fn info(exe: &str, process: Process) -> GameInfo {
        GameInfo {
            exe: exe.into(),
            name: String::new(),
            process,
            known: false,
        }
    }

    /// This test program, which never ends while it is a game here.
    fn own() -> Process {
        Process::of(std::process::id()).unwrap()
    }

    fn waits() -> bool {
        LATER.with(Timer::running)
    }

    /// Lets the wait after a game pass; whether it began a backup.
    fn backs_up() -> bool {
        assert!(waits());
        LATER.with(Timer::stop);
        due();
        gate::held() == ["saves"]
    }

    #[test]
    fn only_the_real_end_of_a_game_starts_a_backup_and_always_does() {
        let games = || GAMES.with_borrow(Vec::len);
        let (game, other) = (own(), Process::default());
        gate::held();
        AUTO.set(true);
        // Alt+Tab, a locked screen or a lost light tell of the same game again, or of nothing.
        for _ in 0..3 {
            seen(info("a.exe", game), true);
            look();
            assert!(!waits() && games() == 1);
        }
        // Another one ends first: what still runs may be writing. Told once.
        seen(info("b.exe", other), true);
        seen(info("a.exe", game), true);
        assert_eq!(games(), 2, "back to the first");
        ended(other);
        assert!(!backs_up() && !waits() && NOTE.take() == OTHER);
        seen(info("b.exe", other), true);
        ended(other);
        assert!(!backs_up() && NOTE.take().is_empty());
        ended(game);
        assert_eq!(games(), 0);
        // The light goes on telling of it, which is no new game.
        LAST.set(Some(game));
        seen(info("a.exe", game), true);
        assert_eq!(games(), 0);
        // A backup under way may have missed its last save.
        RUN.set(Some(Arc::default()));
        assert!(!backs_up() && waits());
        RUN.take();
        assert!(backs_up() && !waits() && !DELAYED.get());
        ended(game);
        assert!(!waits(), "one end, one backup");
        for on in [false, true] {
            AUTO.set(on);
            LAST.set(None);
            seen(info("a.exe", game), true);
            ended(game);
            assert_eq!(waits(), on);
        }
        assert!(set_auto(false).is_ok() && !waits());
        // An end that nobody can see is told on the page alone, and only with the switch on.
        voice::tests::shown();
        NOTE.take();
        unknown();
        assert!(NOTE.take().is_empty());
        AUTO.set(true);
        unknown();
        assert!(NOTE.take() == UNKNOWN_END && !waits());
        assert!(voice::tests::shown().is_empty());
    }

    #[test]
    fn a_program_that_only_fills_the_screen_delays_no_game() {
        let (tool, game) = (own(), Process::default());
        gate::held();
        AUTO.set(true);
        let mut config = GameConfig::default();
        seen(info("blender.exe", tool), false);
        seen(info("a.exe", game), true);
        ended(game);
        assert!(backs_up() && NOTE.take() != OTHER);
        // Marked as a game it does, until the user says that it is none.
        config.profiles = vec![lantern_game::Profile {
            exe: "Blender.exe".into(),
            ..Default::default()
        }];
        settle(&config);
        // As if it were another run.
        LAST.set(None);
        seen(info("a.exe", game), true);
        ended(game);
        seen(info("blender.exe", tool), true);
        assert!(!backs_up() && !waits() && NOTE.take() == OTHER);
        config.excluded = vec!["Blender.exe".into()];
        settle(&config);
        assert!(GAMES.with_borrow(Vec::is_empty) && backs_up());
        ended(tool);
        settle(&config);
        assert!(!waits(), "its end is no end of a game");
        // Taken back, it is watched again and its end counts once.
        seen(info("blender.exe", tool), false);
        ended(tool);
        ended(tool);
        assert!(backs_up() && !waits());
    }

    #[test]
    fn a_game_by_name_takes_the_place_of_one_that_may_be_none() {
        let fill = |listed: usize| {
            LAST.set(None);
            GAMES.set(
                (0..MAX_GAMES)
                    .map(|i| Watched {
                        game: info(&i.to_string(), Process::default()),
                        listed: i < listed,
                        _end: End::default(),
                    })
                    .collect(),
            );
        };
        let has = |exe: &str| GAMES.with_borrow(|games| games.iter().any(|g| g.game.exe == exe));
        fill(2);
        seen(info("tool.exe", own()), false);
        assert!(!has("tool.exe"));
        seen(info("game.exe", own()), true);
        assert!(has("game.exe") && has("1") && !has("2") && has("3"));
        assert_eq!(GAMES.with_borrow(Vec::len), MAX_GAMES);
        fill(MAX_GAMES);
        seen(info("game.exe", own()), true);
        assert!(!has("game.exe"));
        stop();
        assert!(GAMES.with_borrow(Vec::is_empty));
    }

    #[test]
    fn one_backup_runs_at_a_time_and_nothing_restores() {
        gate::held();
        assert!(begin(false).is_err() && gate::held() == ["saves"]);
        RUN.set(Some(Arc::default()));
        assert_eq!(begin(false), Err(BUSY.into()));
        assert!(gate::held().is_empty());
        let flag = RUN.with_borrow(|run| run.clone().unwrap());
        stop();
        assert!(flag.load(Ordering::Acquire) && !running());
        assert_eq!(heard("kayıtları geri yükle"), Some(Ok(RESTORE.into())));
        assert!(gate::held().is_empty());
    }

    #[test]
    fn a_backup_cut_off_by_the_end_of_nyx_is_told_once() {
        let dir = env::temp_dir().join(format!("nyx-saves-mark-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (file, mark) = (dir.join("hub.json"), dir.join(MARK));
        let told = || {
            start(&file);
            NOTE.take() == UNFINISHED
        };
        assert!(!told());
        let there = || mark.exists();
        assert!(marked(Some(&mark), &AtomicBool::new(false), there));
        assert!(!there() && !told(), "came to its end");
        assert!(marked(Some(&mark), &AtomicBool::new(true), there));
        assert!(there() && told() && !told(), "once");
        MARKED.take();
        fs::remove_dir_all(&dir).unwrap();
    }
}
