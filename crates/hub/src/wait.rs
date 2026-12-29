//! Commands and news that wait for something to happen: "Discord kapanınca ışığı kıs", "indirme
//! bitince haber ver", "şarkı bitince müziği durdur". Only the user's own words start one, it runs
//! once and at most [`LIMIT`] later, and nothing of it is kept on the disk. While one waits, a short
//! look every [`POLL`] on a thread sees whether it happened; without one nothing looks.

use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

use lantern_game::{games, running::Program};
use nyx_intent::fold;
use nyx_light::{app, ui::NyxState};

use crate::{
    command::Action,
    island::{self, Track},
    paths::Wish,
    timer,
    voice::{self, timed_result},
};
#[cfg(not(test))]
use crate::{commands_log::now, island::track};

mod look;
mod words;

use look::{Ask, File, Look, partial};
use words::{Asked, Known, Subject, Then, Upon, known_by};
pub use words::{Order, asked, parse};

/// The most that wait at once.
const MAX_WAITING: usize = 5;
/// How long one waits, in seconds: what did not happen by then is forgotten without a word.
const LIMIT: u64 = 6 * 60 * 60;
const POLL: Duration = Duration::from_secs(2);
/// A program is closed once it was missing in this many looks, as some make their window again
/// while they load.
const GONE: u32 = 3;
/// The browser may take a moment between the end of its own file and the finished one.
const CUT: u32 = 2;
/// The player may be missing for a moment between two songs.
const SILENT: u32 = 15;
/// The end of a song: players that fade one into the next change it early.
const NEAR: Duration = Duration::from_secs(15);
/// The longest file name said, in characters.
const MAX_NAME: usize = 60;

struct Waiting {
    id: u64,
    on: On,
    then: Then,
    /// The user's own sentence.
    said: String,
    /// When it is given up, in Unix seconds.
    until: u64,
}

/// What it waits for and what was seen of it so far.
#[derive(Debug, PartialEq)]
enum On {
    Closes {
        who: Who,
        name: String,
        /// It had a window when this was said, so the end of the last one closes it.
        window: bool,
        gone: u32,
    },
    Opens {
        who: Who,
        name: String,
    },
    Download(Download),
    Song(Song),
}

/// Which program is meant.
#[derive(Clone, Debug, PartialEq)]
enum Who {
    AnyGame,
    /// The game of this file.
    Game(String),
    Known(&'static Known),
    /// By its file or its window, folded.
    Named(String),
}

#[derive(Debug, PartialEq)]
struct Download {
    /// The browsers' own files that are waited for, and in how many looks each was missing.
    parts: Vec<(String, u32)>,
    done: Vec<String>,
    /// All of them, or whichever ends first.
    all: bool,
    /// The folder at the last look.
    before: Vec<File>,
}

#[derive(Debug, PartialEq)]
struct Song {
    title: String,
    /// It was about to end at the last look.
    near: bool,
    silent: u32,
}

/// How a wait ended.
#[derive(Debug, PartialEq)]
enum End {
    Came(String),
    /// It can no longer happen.
    Cut(&'static str),
}

/// What the user says is a game or is none, by file name.
#[derive(Clone, Debug, Default)]
struct Games {
    listed: Vec<String>,
    excluded: Vec<String>,
}

/// Who gets what a look saw.
#[derive(Clone, Copy, Debug, PartialEq)]
enum To {
    /// Those that waited when it began, up to this one.
    Waiting(u64),
    /// The sentence with this number.
    Asked(u64),
}

type Answer = Box<dyn FnOnce(Option<Look>)>;

/// A wait that has yet to begin.
struct First {
    id: u64,
    said: String,
    answer: Answer,
}

thread_local! {
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
    static LAST_ID: Cell<u64> = const { Cell::new(0) };
    /// Runs only while something waits.
    static LOOKS: slint::Timer = slint::Timer::default();
    /// A look is under way, so a slow one never piles up.
    static LOOKING: Cell<bool> = const { Cell::new(false) };
    /// The sentences whose first look is under way.
    static ASKED: RefCell<Vec<First>> = const { RefCell::new(Vec::new()) };
}

/// Does what `order` says and hands `answer` the line to show; `None` when the sentence is none of
/// this module's after all, as with a name no program has. Main thread only.
pub fn arrange(order: Order, answer: impl FnOnce(Option<Result<String, String>>) + 'static) {
    let asked = match order {
        Order::List => return answer(Some(Ok(list()))),
        Order::Cancel { name, shown, loose } => {
            let none =
                loose && WAITING.with_borrow(Vec::is_empty) && ASKED.with_borrow(Vec::is_empty);
            return answer((!none).then(|| Ok(cancel(&name, &shown))));
        }
        Order::Wait(asked) => asked,
    };
    if !may_run(&asked.then) {
        return answer(None);
    }
    let asked = heard_by_ear(asked);
    if asked.upon == Upon::Song {
        return answer(Some(begin_song(asked)));
    }
    let files = matches!(asked.upon, Upon::Download { .. });
    let named = matches!(
        asked.upon,
        Upon::Closes(Subject::Named(_)) | Upon::Opens(Subject::Named(_))
    );
    let ask = Ask {
        programs: !files,
        files,
        menu: named,
    };
    let id = next_id();
    let said = asked.said.clone();
    let begun = move |look: Option<Look>| answer(look.and_then(|look| begin(asked, look)));
    let first = First {
        id,
        said,
        answer: Box::new(begun),
    };
    ASKED.with_borrow_mut(|asked| asked.push(first));
    away(ask, To::Asked(id));
}

/// She was told to stop: a wait that has yet to begin never does.
pub fn stop() {
    ASKED.take();
}

/// Whether what is to be done then is one command a timer may keep, checked as the timer does; no
/// file is made while nobody looks.
fn may_run(then: &Then) -> bool {
    let Then::Run(order) = then else { return true };
    match voice::rules(order) {
        (false, Some(Ok((action, _)))) => {
            timer::can_wait(&action) && !matches!(action, Action::Path(Wish::Create { .. }))
        }
        _ => false,
    }
}

/// `asked` with a name written by ear ("Diskort") put right, as the rules do for "… aç".
fn heard_by_ear(mut asked: Asked) -> Asked {
    if let Upon::Closes(subject) | Upon::Opens(subject) = &mut asked.upon
        && let Subject::Named(names) = subject
        && let Some((name, _)) = names.first().filter(|(name, _)| !name.contains(' '))
        && let (false, Some(Ok((Action::Open(target), _)))) = voice::rules(&format!("{name} aç"))
        && let Some(known) = known_by(target.name)
    {
        *subject = Subject::Known(known);
    }
    asked
}

fn next_id() -> u64 {
    let id = LAST_ID.get() + 1;
    LAST_ID.set(id);
    id
}

/// Starts the wait `asked` for, now that `look` shows how things stand, or says why not.
fn begin(asked: Asked, look: Look) -> Option<Result<String, String>> {
    let games = games();
    let (on, when) = match &asked.upon {
        Upon::Closes(subject) => {
            let programs = look.programs?;
            let Some((who, name)) = whose(subject, &programs, &look.menu, &games)? else {
                return Some(Err("Açık bir oyun göremiyorum.".into()));
            };
            let state = state(&who, &programs, &games);
            if state == State::Closed {
                return Some(Err(format!("{name} açık değil.")));
            }
            let when = format!("{name} kapanınca");
            // A game may be without its window while it loads.
            let window = state == State::Open && !matches!(who, Who::Game(_));
            let gone = 0;
            (
                On::Closes {
                    who,
                    name,
                    window,
                    gone,
                },
                when,
            )
        }
        Upon::Opens(subject) => {
            let programs = look.programs?;
            let (who, name) = match whose(subject, &programs, &look.menu, &games)? {
                Some((_, name)) if *subject == Subject::Game => {
                    return Some(Err(format!("{name} zaten açık.")));
                }
                Some(found) => found,
                None => (Who::AnyGame, "Oyun".to_owned()),
            };
            if state(&who, &programs, &games) == State::Open {
                return Some(Err(format!("{name} zaten açık.")));
            }
            let when = format!("{name} açılınca");
            (On::Opens { who, name }, when)
        }
        Upon::Download { all } => {
            let Some(before) = look.files else {
                return Some(Err("İndirilenler klasörüne bakamıyorum.".into()));
            };
            let under_way = before.iter().filter(|f| f.fresh);
            let parts: Vec<_> = under_way.map(|f| (f.name.clone(), 0)).collect();
            let when = match parts.len() {
                0 => {
                    let why = "İndirilenler klasöründe süren bir indirme göremiyorum.";
                    return Some(Err(why.into()));
                }
                1 => "indirme bitince".to_owned(),
                n if *all => format!("{n} indirmenin hepsi bitince"),
                n => format!("{n} indirmeden ilki bitince"),
            };
            let (all, done) = (*all, Vec::new());
            (
                On::Download(Download {
                    parts,
                    done,
                    all,
                    before,
                }),
                when,
            )
        }
        Upon::Song => return Some(begin_song(asked)),
    };
    Some(add(on, asked, &when))
}

fn begin_song(asked: Asked) -> Result<String, String> {
    let playing = track().filter(|t| t.playing);
    let playing = playing.ok_or("Şu an çalan bir şey göremiyorum.")?;
    let left = playing
        .left
        .ok_or("Bunun ne zaman biteceğini göremiyorum.")?;
    let song = Song {
        title: playing.title,
        near: left <= NEAR,
        silent: 0,
    };
    add(On::Song(song), asked, "şarkı bitince")
}

fn add(on: On, asked: Asked, when: &str) -> Result<String, String> {
    if WAITING.with_borrow(Vec::len) >= MAX_WAITING {
        return Err(format!(
            "En fazla {MAX_WAITING} şeyi bekleyebilirim; birini beklemeyi bıraktır."
        ));
    }
    let does = match asked.then {
        Then::Tell => "haber veririm",
        Then::Run(_) => "yapacağım",
    };
    let one = Waiting {
        id: next_id(),
        on,
        then: asked.then,
        said: asked.said,
        until: now().saturating_add(LIMIT),
    };
    WAITING.with_borrow_mut(|all| all.push(one));
    LOOKS.with(|looks| {
        if !looks.running() {
            looks.start(slint::TimerMode::Repeated, POLL, poll);
        }
    });
    Ok(format!("Tamam, {when} {does}."))
}

fn list() -> String {
    let said = WAITING.with_borrow(|all| {
        all.iter()
            .map(|one| format!("«{}»", one.said))
            .collect::<Vec<_>>()
    });
    if said.is_empty() {
        return "Bir şey beklemiyorum.".to_owned();
    }
    format!("Beklediğim: {}.", said.join(", "))
}

/// Ends every wait, or those whose sentence holds a word of `name`, and says so.
fn cancel(name: &[String], shown: &str) -> String {
    /// "Discordu", "indirmenin", "şarkıyı", "Discorddan"
    const ENDINGS: &[&str] = &[
        "", "nin", "nun", "in", "un", "yi", "yu", "i", "u", "dan", "den", "tan", "ten",
    ];
    fn stems(word: &str) -> impl Iterator<Item = &str> {
        let stems = ENDINGS.iter().filter_map(move |end| word.strip_suffix(end));
        stems.filter(|word| word.len() >= 3)
    }
    let names: Vec<&str> = name.iter().flat_map(|word| stems(word)).collect();
    let meant = |said: &str| {
        name.is_empty()
            || fold(said)
                .split(' ')
                .flat_map(stems)
                .any(|word| names.contains(&word))
    };
    // One whose first look is still under way must not begin after this.
    let first = ASKED.with_borrow_mut(|all| all.extract_if(.., |one| meant(&one.said)).count());
    let begun = WAITING.with_borrow_mut(|all| all.extract_if(.., |one| meant(&one.said)).count());
    rest();
    match first + begun {
        0 if name.is_empty() => "Zaten bir şey beklemiyorum.".to_owned(),
        0 => format!("«{shown}» için bir şey beklemiyorum."),
        1 => "Tamam, beklemeyi bıraktım.".to_owned(),
        n => format!("Tamam, {n} şeyi beklemeyi bıraktım."),
    }
}

/// Stops looking once nothing waits.
fn rest() {
    if WAITING.with_borrow(Vec::is_empty) {
        LOOKS.with(slint::Timer::stop);
    }
}

/// One look for all that wait.
fn poll() {
    let (ask, song, last) = WAITING.with_borrow_mut(|all| {
        let now = now();
        all.retain(|one| now < one.until);
        let any = |on: fn(&On) -> bool| all.iter().any(|one| on(&one.on));
        let ask = Ask {
            programs: any(|on| matches!(on, On::Closes { .. } | On::Opens { .. })),
            files: any(|on| matches!(on, On::Download(_))),
            menu: false,
        };
        let song = any(|on| matches!(on, On::Song(_)));
        (ask, song, all.last().map(|one| one.id))
    });
    let Some(last) = last else { return rest() };
    if song {
        // Its answer comes through [`song_changed`].
        island::read_media();
        seen(last, |on| match on {
            On::Song(song) if track().is_none() => song.step(None),
            _ => None,
        });
    }
    if (ask.programs || ask.files) && !LOOKING.replace(true) {
        away(ask, To::Waiting(last));
    }
}

/// Looks on a thread and hands what it saw to [`arrived`].
#[cfg(not(test))]
fn away(ask: Ask, to: To) {
    let looked = std::thread::Builder::new()
        .name("wait-look".into())
        .spawn(move || {
            let look = look::look(&ask);
            // Fails only while the app quits.
            let _ = slint::invoke_from_event_loop(move || arrived(to, Some(look)));
        });
    if looked.is_err() {
        arrived(to, None);
    }
}

#[cfg(test)]
use tests::{away, now, track};

fn arrived(to: To, look: Option<Look>) {
    match to {
        To::Asked(id) => {
            // It may have been given up meanwhile.
            let waits = ASKED.with_borrow_mut(|all| {
                let at = all.iter().position(|first| first.id == id)?;
                Some(all.remove(at))
            });
            if let Some(first) = waits {
                (first.answer)(look);
            }
        }
        To::Waiting(last) => {
            LOOKING.set(false);
            let Some(look) = look else { return };
            let games = games();
            seen(last, |on| on.step(&look, &games));
        }
    }
}

/// The player told of a change, or was read again.
pub fn song_changed() {
    if WAITING.with_borrow(|all| !all.iter().any(|one| matches!(one.on, On::Song(_)))) {
        return;
    }
    let playing = track();
    seen(u64::MAX, |on| match on {
        On::Song(song) => song.step(playing.as_ref()),
        _ => None,
    });
}

/// Has `step` look at each wait up to the one numbered `last`, and ends those it says are over.
/// Each is gone before it runs, so nothing runs twice.
fn seen(last: u64, mut step: impl FnMut(&mut On) -> Option<End>) {
    let over = WAITING.with_borrow_mut(|all| {
        let now = now();
        let mut over = Vec::new();
        // The computer may have slept through the limit.
        all.retain(|one| now < one.until);
        for at in (0..all.len()).rev() {
            if all[at].id <= last
                && let Some(end) = step(&mut all[at].on)
            {
                over.push((all.remove(at).then, end));
            }
        }
        over.reverse();
        over
    });
    rest();
    for (then, end) in over {
        match (then, end) {
            (Then::Tell, End::Came(line)) => timed_result(NyxState::Happy, line),
            (Then::Run(order), End::Came(_)) => voice::run_timed(&order),
            (Then::Tell, End::Cut(why)) => voice::timed_failure(why.to_owned()),
            (Then::Run(order), End::Cut(why)) => {
                let line = format!("{why} «{order}» komutunu yapmadım.");
                voice::quoted_failure(why, line);
            }
        }
    }
}

impl On {
    fn step(&mut self, look: &Look, games: &Games) -> Option<End> {
        match self {
            Self::Closes {
                who,
                name,
                window,
                gone,
            } => {
                let state = state(who, look.programs.as_ref()?, games);
                let here = state == State::Open || state == State::Hidden && !*window;
                *gone = if here { 0 } else { *gone + 1 };
                (*gone >= GONE).then(|| End::Came(format!("{name} kapandı.")))
            }
            Self::Opens { who, name } => {
                let programs = look.programs.as_ref()?;
                if state(who, programs, games) != State::Open {
                    return None;
                }
                let game = (*who == Who::AnyGame)
                    .then(|| game_open(programs, games))
                    .flatten();
                let name = game.map_or(name.as_str(), |(_, name)| name);
                Some(End::Came(format!("{name} açıldı.")))
            }
            Self::Download(download) => download.step(look.files.as_ref()?),
            Self::Song(_) => None,
        }
    }
}

impl Download {
    fn step(&mut self, files: &[File]) -> Option<End> {
        let had = |name: &str| self.before.iter().any(|f| f.name == name && !f.empty);
        let has = |name: &str| files.iter().any(|f| f.name == name && !f.empty);
        // What is new or was only an empty name before, for the browsers that finish a file under
        // another name than they wrote it.
        let mut fresh: Vec<&str> = (files.iter())
            .filter(|f| !f.empty && !partial(&f.name) && !had(&f.name))
            .map(|f| f.name.as_str())
            .collect();
        // What another one was to be called is not this one's.
        fresh.retain(|name| {
            let own = |part: &str| part.rsplit_once('.').is_some_and(|(own, _)| own == *name);
            !self.parts.iter().any(|(part, _)| own(part))
        });
        let known = |name: &str| self.before.iter().any(|f| f.name == name);
        let mut moved: Vec<&str> = (files.iter())
            .filter(|f| partial(&f.name) && !known(&f.name))
            .map(|f| f.name.as_str())
            .collect();
        let mut done = Vec::new();
        self.parts.retain_mut(|(part, missing)| {
            if files.iter().any(|f| f.name == *part) {
                *missing = 0;
                return true;
            }
            let own = part.rsplit_once('.').map_or("", |(own, _)| own);
            let finished = if has(own) {
                Some(own.to_owned())
            } else {
                fresh.pop().map(str::to_owned)
            };
            if let Some(name) = finished {
                fresh.retain(|f| *f != name);
                done.push(name);
                return false;
            }
            // "Unconfirmed 1234.crdownload" gets its name once the user chose one.
            if let Some(name) = moved.pop() {
                (*part, *missing) = (name.to_owned(), 0);
                return true;
            }
            *missing += 1;
            *missing < CUT
        });
        self.done.append(&mut done);
        self.before = files.to_vec();
        if !self.parts.is_empty() && (self.all || self.done.is_empty()) {
            return None;
        }
        Some(match &self.done[..] {
            [] => End::Cut("İndirme yarıda kaldı."),
            [one] => End::Came(format!("İndirme bitti: «{}».", spoken(one))),
            several => End::Came(format!("{} indirme bitti.", several.len())),
        })
    }
}

/// A file's name as it is told: whoever named it may have written anything.
fn spoken(name: &str) -> String {
    let mut line: String = name
        .chars()
        .filter(|c| !c.is_control() && !['«', '»'].contains(c))
        .take(MAX_NAME)
        .collect();
    if name.chars().nth(MAX_NAME).is_some() {
        line.push('…');
    }
    line
}

impl Song {
    fn step(&mut self, track: Option<&Track>) -> Option<End> {
        let over = || Some(End::Came("Şarkı bitti.".to_owned()));
        let Some(track) = track else {
            if self.near {
                return over();
            }
            self.silent += 1;
            return (self.silent >= SILENT).then_some(End::Cut("Şarkı bitmeden müzik kapandı."));
        };
        self.silent = 0;
        let near = track.left.is_some_and(|left| left <= NEAR);
        // Stopped at its end, begun again, or the next one plays.
        let ended = track.left.is_some_and(|left| left.is_zero()) && !track.playing;
        if self.near && (track.title != self.title || !near) || ended {
            return over();
        }
        // The user went on to another one, which is the song now.
        self.title.clone_from(&track.title);
        self.near = near;
        None
    }
}

/// How a program stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum State {
    Closed,
    /// It runs without a window, as beside the clock.
    Hidden,
    Open,
}

fn state(who: &Who, programs: &[Program], games: &Games) -> State {
    let stands = |program: &Program| {
        let shown = program.title.is_some();
        let exe = program.exe.as_str();
        let mine = match who {
            Who::AnyGame => shown && game(program, games).is_some(),
            // Java runs more than Minecraft, so there only the window tells.
            Who::Game(file) => {
                let shared = games::KNOWN_GAMES
                    .iter()
                    .any(|g| g.title_prefix.is_some() && g.exes.contains(&exe));
                file == exe && (!shared || game(program, games).is_some())
            }
            Who::Known(known) => {
                let file = known.exes.contains(&exe) && (shown || !known.lingers);
                // A minimised packaged app is seen by its frame alone.
                let frame = exe == "applicationframehost.exe"
                    && program.title.as_deref().is_some_and(|t| t == known.name);
                file || frame
            }
            Who::Named(name) => called(name, program),
        };
        match (mine, shown) {
            (false, _) => State::Closed,
            (true, false) => State::Hidden,
            (true, true) => State::Open,
        }
    };
    programs.iter().map(stands).max().unwrap_or(State::Closed)
}

/// Whom `subject` means and what it is called: `None` when no program has that name, and `None`
/// inside when a game is meant and none is open.
#[expect(
    clippy::option_option,
    reason = "no such program and no open game are answered differently"
)]
fn whose(
    subject: &Subject,
    programs: &[Program],
    menu: &[String],
    games: &Games,
) -> Option<Option<(Who, String)>> {
    match subject {
        Subject::Game => Some(
            game_open(programs, games)
                .map(|(exe, name)| (Who::Game(exe.to_owned()), name.to_owned())),
        ),
        Subject::Known(known) => Some(Some((Who::Known(known), known.name.to_owned()))),
        Subject::Named(names) => {
            let (name, shown) = names.iter().find(|(name, _)| {
                state(&Who::Named(name.clone()), programs, games) != State::Closed
                    || menu.iter().any(|entry| versions(name, &fold(entry)))
                    || games::KNOWN_GAMES.iter().any(|g| begins(name, g.name))
            })?;
            Some(Some((Who::Named(name.clone()), shown.clone())))
        }
    }
}

/// The file and the name of the game in front, or of any that is open.
fn game_open<'a>(programs: &'a [Program], games: &Games) -> Option<(&'a str, &'a str)> {
    let mut open = (programs.iter())
        .filter(|p| p.title.is_some())
        .filter_map(|p| Some((p.exe.as_str(), game(p, games)?)));
    open.next()
}

/// The name of `program` when it is a game.
fn game<'a>(program: &'a Program, games: &Games) -> Option<&'a str> {
    let title = program.title.as_deref().unwrap_or_default();
    if games.excluded.contains(&program.exe) {
        return None;
    }
    if let Some(known) = games::find(&program.exe, title) {
        return Some(known.name);
    }
    games.listed.contains(&program.exe).then(|| {
        if title.is_empty() {
            &program.exe
        } else {
            title
        }
    })
}

/// Whether the user calls `program` by `name`, folded: its file, the end of its window's title,
/// where programs write their own name, or a game's name.
fn called(name: &str, program: &Program) -> bool {
    // Nyx's own, and the folders, whose titles are any name.
    if ["explorer.exe", "nyx.exe"].contains(&program.exe.as_str()) {
        return false;
    }
    let plain = |s: &str| {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
    };
    let file = plain(&fold(program.exe.trim_end_matches(".exe")));
    let wanted = plain(name);
    if file == wanted || file.trim_end_matches(|c: char| c.is_ascii_digit()) == wanted {
        return true;
    }
    let title = program.title.as_deref().unwrap_or_default();
    let own = [" - ", " – ", " — ", " | "]
        .iter()
        .filter_map(|between| title.rfind(between).map(|at| at + between.len()))
        .max()
        .map_or(title, |at| &title[at..]);
    versions(name, &fold(own))
        || games::find(&program.exe, title).is_some_and(|g| begins(name, g.name))
}

/// Whether `full`, folded, is `name` with at most its maker before and its version after:
/// "Microsoft Word", "Blender 4.2".
fn versions(name: &str, full: &str) -> bool {
    const MAKERS: &[&str] = &["microsoft ", "google ", "adobe ", "mozilla ", "autodesk "];
    let bare = MAKERS.iter().find_map(|maker| full.strip_prefix(maker));
    [Some(full), bare].into_iter().flatten().any(|full| {
        full.strip_prefix(name).is_some_and(|rest| {
            rest.is_empty()
                || rest.starts_with(' ')
                    && rest
                        .split_whitespace()
                        .all(|word| word.starts_with(|c: char| c.is_ascii_digit()))
        })
    })
}

/// Whether the game `full` may be called `name`: "Minecraft", "Witcher".
fn begins(name: &str, full: &str) -> bool {
    let full = fold(full);
    let full = full.strip_prefix("the ").unwrap_or(&full);
    full.strip_prefix(name)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

/// What the user says is a game or is none, with the one that plays now. Main thread only.
fn games() -> Games {
    app::with(|app| {
        let mut games = Games::default();
        let config = &app.game_prefs.borrow().watch;
        let live = app.with_game(|g| g.live().game).flatten();
        let own = config.profiles.iter().map(|p| p.exe.to_lowercase());
        games.listed = live
            .map(|g| g.exe.to_lowercase())
            .into_iter()
            .chain(own)
            .collect();
        games.excluded = config.excluded.iter().map(|e| e.to_lowercase()).collect();
        games
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        command::{Media, Mode},
        gate, when,
    };

    const START: u64 = 1_800_000_000;

    thread_local! {
        static NOW: Cell<u64> = const { Cell::new(START) };
        /// What the next looks see; without one nothing can be looked at.
        static SEEN: RefCell<Option<Look>> = const { RefCell::new(None) };
        static PLAYS: RefCell<Option<Track>> = const { RefCell::new(None) };
        /// How many looks were made.
        static LOOKED: Cell<u32> = const { Cell::new(0) };
        /// The next look takes until [`back`].
        static SLOW: Cell<bool> = const { Cell::new(false) };
        static LATE: RefCell<Option<(Ask, To)>> = const { RefCell::new(None) };
    }

    pub(super) fn now() -> u64 {
        NOW.get()
    }

    pub(super) fn track() -> Option<Track> {
        PLAYS.with_borrow(Clone::clone).or_else(island::track)
    }

    pub(super) fn away(ask: Ask, to: To) {
        LOOKED.set(LOOKED.get() + 1);
        if SLOW.get() {
            return LATE.set(Some((ask, to)));
        }
        see(ask, to);
    }

    /// The slow look comes back.
    fn back() {
        SLOW.set(false);
        if let Some((ask, to)) = LATE.take() {
            see(ask, to);
        }
    }

    fn see(ask: Ask, to: To) {
        let look = SEEN.with_borrow(Clone::clone).map(|look| Look {
            programs: look.programs.filter(|_| ask.programs),
            files: look.files.filter(|_| ask.files),
            menu: if ask.menu { look.menu } else { Vec::new() },
        });
        arrived(to, look);
    }

    fn fresh() {
        WAITING.take();
        rest();
        NOW.set(START);
        PLAYS.set(None);
        runs(&[]);
        gate::ran();
        voice::tests::shown();
    }

    /// The programs that run from now on: their file and window.
    fn runs(programs: &[(&str, Option<&str>)]) {
        let programs = programs.iter().map(|(exe, title)| Program {
            exe: (*exe).to_owned(),
            title: title.map(str::to_owned),
        });
        SEEN.set(Some(Look {
            programs: Some(programs.collect()),
            files: Some(Vec::new()),
            menu: vec!["Blender 4.2".into(), "Dosya Gezgini".into()],
        }));
    }

    /// The Downloads folder from now on; a name with "!" is an empty file, one with "?" a download
    /// given up long ago.
    fn holds(files: &[&str]) {
        let files = files.iter().map(|name| File {
            name: name.trim_end_matches(['!', '?']).to_owned(),
            empty: name.ends_with('!'),
            fresh: !name.ends_with('?') && partial(name),
        });
        SEEN.set(Some(Look {
            files: Some(files.collect()),
            ..Look::default()
        }));
    }

    fn plays(title: &str, playing: bool, left: Option<u64>) {
        PLAYS.set(Some(Track {
            title: title.into(),
            playing,
            left: left.map(Duration::from_secs),
        }));
    }

    /// What Nyx answers to the typed sentence.
    fn says(text: &str) -> String {
        voice::tests::shown();
        voice::typed(text, false).unwrap();
        voice::tests::shown().pop().unwrap_or_default()
    }

    /// The lines of the next `looks` looks.
    fn after(looks: u32) -> Vec<String> {
        // The answer before is off the island by then.
        voice::tests::reset();
        voice::tests::shown();
        for _ in 0..looks {
            NOW.set(NOW.get() + POLL.as_secs());
            poll();
            // The island reads the player as it was asked to.
            if track().is_some() {
                song_changed();
            }
        }
        voice::tests::shown()
    }

    fn waiting() -> usize {
        WAITING.with_borrow(Vec::len)
    }

    const DISCORD: (&str, Option<&str>) = ("discord.exe", Some("#genel - Discord"));

    #[test]
    fn a_command_waits_for_a_program_to_close_and_runs_once() {
        fresh();
        runs(&[DISCORD]);
        assert_eq!(
            says("Discord kapanınca ışığı kıs."),
            "Tamam, Discord kapanınca yapacağım."
        );
        assert_eq!(gate::ran(), []);
        assert_eq!(after(5), [""; 0]);
        assert_eq!(gate::ran(), [], "it is still open");
        runs(&[]);
        after(GONE - 1);
        runs(&[DISCORD]);
        after(1);
        runs(&[]);
        after(GONE - 1);
        assert_eq!(gate::ran(), [], "a window made again is no end");
        after(1);
        assert_eq!(gate::ran(), [Action::LightStep(-20)]);
        runs(&[DISCORD]);
        after(5);
        runs(&[]);
        after(5);
        assert_eq!(gate::ran(), [], "once");
        assert_eq!(waiting(), 0);
        fresh();
    }

    #[test]
    fn she_tells_of_what_happened_when_only_that_was_asked() {
        fresh();
        runs(&[DISCORD]);
        let set = says("Discord kapanınca haber ver");
        assert_eq!(set, "Tamam, Discord kapanınca haber veririm.");
        // To the clock it goes, and its window with it.
        runs(&[("discord.exe", None)]);
        assert_eq!(after(GONE), ["Discord kapandı."]);
        says("Discord kapanınca haber ver");
        assert_eq!(after(GONE), [""; 0], "it runs on where it was");
        runs(&[]);
        assert_eq!(after(GONE), ["Discord kapandı."]);
        assert_eq!(gate::ran(), []);
        fresh();
    }

    #[test]
    fn a_program_is_waited_for_until_it_opens() {
        fresh();
        let set = says("Blender açılınca müziği durdur");
        assert_eq!(set, "Tamam, Blender açılınca yapacağım.");
        // A page and a folder of that name are no Blender.
        runs(&[
            ("chrome.exe", Some("Blender - Google Chrome")),
            ("explorer.exe", Some("Blender")),
        ]);
        after(3);
        assert_eq!(gate::ran(), []);
        runs(&[("blender.exe", Some("kedi.blend - Blender 4.2"))]);
        after(1);
        assert_eq!(gate::ran(), [Action::Media(Media::Pause)]);
        assert_eq!(says("Blender açılınca haber ver"), "Blender zaten açık.");
        assert_eq!(waiting(), 0);
        fresh();
    }

    #[test]
    fn a_game_is_waited_for_by_that_word_and_by_its_name() {
        fresh();
        let cs2 = ("cs2.exe", Some("Counter-Strike 2"));
        assert_eq!(
            says("Oyun kapanınca ışığı aç"),
            "Açık bir oyun göremiyorum."
        );
        says("oyun açılınca haber ver");
        runs(&[DISCORD]);
        assert_eq!(after(2), [""; 0], "Discord is no game");
        runs(&[DISCORD, cs2]);
        assert_eq!(after(1), ["Counter-Strike 2 açıldı."]);
        assert_eq!(
            says("oyundan çıkınca ışığı aç"),
            "Tamam, Counter-Strike 2 kapanınca yapacağım."
        );
        runs(&[DISCORD, ("cs2.exe", None)]);
        after(5);
        assert_eq!(gate::ran(), [], "it only loads");
        runs(&[DISCORD]);
        after(GONE);
        assert_eq!(gate::ran(), [Action::Power(true)]);
        // Java runs on for something else.
        let java = ("javaw.exe", None);
        runs(&[java, ("javaw.exe", Some("Minecraft 1.21"))]);
        says("Minecraft'ı kapatınca haber ver");
        says("oyunu kapatınca haber ver");
        assert_eq!(waiting(), 2);
        runs(&[java]);
        let told = after(GONE).pop().unwrap();
        assert!(told.contains("Minecraft"), "{told}");
        assert_eq!(waiting(), 0);
        fresh();
    }

    #[test]
    fn what_cannot_happen_now_is_said_at_once() {
        fresh();
        assert_eq!(says("Discord kapanınca ışığı kıs"), "Discord açık değil.");
        assert_eq!(says("Blender kapanınca haber ver"), "Blender açık değil.");
        runs(&[("msedge.exe", None), DISCORD]);
        assert_eq!(says("Edge kapanınca haber ver"), "Edge açık değil.");
        assert_eq!(says("Discord açılınca ışığı kıs"), "Discord zaten açık.");
        assert_eq!(
            says("şarkı bitince müziği durdur"),
            "Şu an çalan bir şey göremiyorum."
        );
        holds(&["film.mkv", "eski.zip.part?"]);
        assert_eq!(
            says("indirme bitince haber ver"),
            "İndirilenler klasöründe süren bir indirme göremiyorum."
        );
        assert_eq!((waiting(), gate::ran()), (0, vec![]));
        assert!(!LOOKS.with(slint::Timer::running));
        fresh();
    }

    #[test]
    fn a_download_is_told_with_the_name_it_gets() {
        for (before, then, line) in [
            (
                &["a.txt", "film.mkv.crdownload"][..],
                &["a.txt", "film.mkv"][..],
                "İndirme bitti: «film.mkv».",
            ),
            (
                &["a.txt", "oyun.zip!", "kWx9.zip.part"],
                &["a.txt", "oyun.zip"],
                "İndirme bitti: «oyun.zip».",
            ),
            (
                &["Unconfirmed 12.crdownload"],
                &["rapor.pdf"],
                "İndirme bitti: «rapor.pdf».",
            ),
        ] {
            fresh();
            holds(before);
            let set = says("İndirme bitince haber ver");
            assert_eq!(set, "Tamam, indirme bitince haber veririm.");
            assert_eq!(after(3), [""; 0]);
            holds(then);
            assert_eq!(after(1), [line]);
            assert_eq!(waiting(), 0);
        }
        fresh();
    }

    #[test]
    fn a_download_that_gets_its_name_on_the_way_is_followed() {
        fresh();
        holds(&["Unconfirmed 12.crdownload"]);
        says("indirme bitince ışığı yeşil yap");
        holds(&["film.mkv.crdownload"]);
        after(3);
        assert_eq!(gate::ran(), []);
        holds(&["film.mkv"]);
        after(1);
        assert_eq!(gate::ran(), [Action::Color([0, 255, 0])]);
        fresh();
    }

    #[test]
    fn a_download_given_up_runs_nothing_and_is_told() {
        fresh();
        holds(&["a.txt", "film.mkv.crdownload"]);
        says("indirme bitince ışığı aç");
        says("indirme bitince haber ver");
        holds(&["a.txt"]);
        assert_eq!(after(CUT - 1), [""; 0]);
        let told = after(1).pop().unwrap();
        assert!(told.contains("yarıda kaldı. «ışığı aç» komutunu yapmadım."));
        assert_eq!(gate::ran(), []);
        assert_eq!(waiting(), 0);
        fresh();
    }

    #[test]
    fn of_several_downloads_the_first_or_all_are_waited_for() {
        fresh();
        holds(&["a.zip.part", "b.zip.part", "eski.zip.part?"]);
        assert_eq!(
            says("indirme bitince haber ver"),
            "Tamam, 2 indirmeden ilki bitince haber veririm."
        );
        assert_eq!(
            says("tüm indirmeler bitince ışığı aç"),
            "Tamam, 2 indirmenin hepsi bitince yapacağım."
        );
        holds(&["a.zip.part", "b.zip", "eski.zip.part?"]);
        assert_eq!(after(1), ["İndirme bitti: «b.zip»."]);
        assert_eq!(gate::ran(), []);
        holds(&["a.zip", "b.zip", "eski.zip.part?"]);
        after(1);
        assert_eq!(gate::ran(), [Action::Power(true)]);
        fresh();
    }

    #[test]
    fn a_finished_download_is_not_counted_for_a_cancelled_one_too() {
        fresh();
        holds(&["a.zip.part", "b.zip.part"]);
        says("tüm indirmeler bitince haber ver");
        holds(&["b.zip"]);
        assert_eq!(after(CUT), ["İndirme bitti: «b.zip»."]);
        fresh();
    }

    #[test]
    fn a_file_name_cannot_say_more_than_a_name() {
        let long = "ş".repeat(MAX_NAME + 5);
        assert_eq!(spoken(&long).chars().count(), MAX_NAME + 1);
        assert_eq!(spoken("a\u{7}«b»\n.zip"), "ab.zip");
    }

    #[test]
    fn the_end_of_the_song_is_its_own_not_a_skip() {
        fresh();
        plays("Anason", true, Some(200));
        assert_eq!(
            says("şarkı bitince müziği durdur"),
            "Tamam, şarkı bitince yapacağım."
        );
        // The user goes on to another one, which is the song from then on.
        plays("Gönül", true, Some(180));
        song_changed();
        after(2);
        assert_eq!(gate::ran(), []);
        plays("Gönül", true, Some(9));
        after(1);
        assert_eq!(gate::ran(), []);
        plays("Bir Derdim Var", true, Some(240));
        song_changed();
        assert_eq!(gate::ran(), [Action::Media(Media::Pause)]);
        song_changed();
        assert_eq!((gate::ran(), waiting()), (vec![], 0));
        for (left, playing) in [(Some(0), false), (Some(180), false), (Some(180), true)] {
            plays("Gönül", true, Some(9));
            says("bu şarkı bitince haber ver");
            plays("Gönül", playing, left);
            assert_eq!(after(1), ["Şarkı bitti."], "{left:?} {playing}");
        }
        fresh();
    }

    #[test]
    fn a_song_whose_player_closes_or_says_no_length_is_not_waited_for() {
        fresh();
        plays("Canlı yayın", true, None);
        assert_eq!(
            says("şarkı bitince haber ver"),
            "Bunun ne zaman biteceğini göremiyorum."
        );
        plays("Anason", true, Some(200));
        says("şarkı bitince haber ver");
        PLAYS.set(None);
        assert_eq!(after(SILENT - 1), [""; 0]);
        assert_eq!(after(1), ["Şarkı bitmeden müzik kapandı."]);
        fresh();
    }

    #[test]
    fn what_did_not_happen_in_time_is_forgotten_without_a_word() {
        fresh();
        runs(&[DISCORD]);
        says("Discord kapanınca ışığı kıs");
        NOW.set(START + LIMIT - 2 * POLL.as_secs());
        after(1);
        assert_eq!(waiting(), 1);
        // The computer slept, and Discord is gone too.
        runs(&[]);
        NOW.set(START + 2 * LIMIT);
        assert_eq!(after(GONE), [""; 0]);
        assert_eq!((gate::ran(), waiting()), (vec![], 0));
        assert!(!LOOKS.with(slint::Timer::running));
        fresh();
    }

    #[test]
    fn nothing_looks_while_nothing_waits() {
        fresh();
        LOOKED.set(0);
        after(3);
        assert_eq!(LOOKED.get(), 0);
        runs(&[DISCORD]);
        says("Discord kapanınca haber ver");
        assert!(LOOKS.with(slint::Timer::running));
        assert_eq!(LOOKED.replace(0), 1);
        // A slow look holds the next ones back.
        LOOKING.set(true);
        after(3);
        assert_eq!(LOOKED.get(), 0);
        LOOKING.set(false);
        after(3);
        assert_eq!(LOOKED.get(), 3);
        // One begun before the sentence says nothing about it.
        let last = WAITING.with_borrow(|all| all[0].id);
        for _ in 0..GONE {
            arrived(
                To::Waiting(last - 1),
                Some(Look {
                    programs: Some(Vec::new()),
                    ..Look::default()
                }),
            );
        }
        assert_eq!(waiting(), 1);
        says("beklemeyi bırak");
        assert!(!LOOKS.with(slint::Timer::running));
        fresh();
    }

    #[test]
    fn only_a_few_wait_at_once() {
        fresh();
        runs(&[DISCORD]);
        for _ in 0..MAX_WAITING {
            says("Discord kapanınca haber ver");
        }
        let full = says("Discord kapanınca ışığı kıs");
        assert!(full.starts_with("En fazla 5 şeyi"), "{full}");
        assert_eq!(waiting(), MAX_WAITING);
        fresh();
    }

    #[test]
    fn what_waits_is_listed_and_ended_all_or_by_name() {
        fresh();
        assert_eq!(says("Neyi bekliyorsun?"), "Bir şey beklemiyorum.");
        assert_eq!(says("beklemeyi bırak"), "Zaten bir şey beklemiyorum.");
        runs(&[DISCORD]);
        says("Discord kapanınca ışığı kıs.");
        says("Oyun açılınca haber ver");
        says("Steam açılınca haber ver");
        assert_eq!(
            says("Neyi bekliyorsun?"),
            "Beklediğim: «Discord kapanınca ışığı kıs», «Oyun açılınca haber ver», \
             «Steam açılınca haber ver»."
        );
        assert_eq!(
            says("Telegram'ı beklemeyi bırak"),
            "«Telegram» için bir şey beklemiyorum."
        );
        assert_eq!(
            says("Discord'u beklemeyi iptal et"),
            "Tamam, beklemeyi bıraktım."
        );
        assert_eq!(waiting(), 2);
        assert_eq!(says("bekleme"), "Tamam, 2 şeyi beklemeyi bıraktım.");
        runs(&[]);
        after(5);
        assert_eq!((gate::ran(), waiting()), (vec![], 0));
        fresh();
    }

    #[test]
    fn a_wait_is_ended_by_name_however_the_name_was_said() {
        for set in [
            "Discord'dan çıkınca",
            "Discorddan çıkınca",
            "Discord'u kapatınca",
        ] {
            fresh();
            runs(&[DISCORD]);
            says(&format!("{set} ışığı kıs"));
            assert_eq!(waiting(), 1, "{set}");
            assert_eq!(
                says("Discord'u beklemeyi bırak"),
                "Tamam, beklemeyi bıraktım.",
                "{set}"
            );
        }
        fresh();
    }

    #[test]
    fn a_wait_given_up_during_its_first_look_never_begins() {
        fresh();
        for stop in ["dur", "iptal et", "beklemeyi bırak", "bekleme"] {
            runs(&[DISCORD]);
            SLOW.set(true);
            says("Discord kapanınca ışığı kapat");
            says(stop);
            back();
            assert_eq!(waiting(), 0, "{stop}");
            runs(&[]);
            after(GONE);
            assert_eq!(gate::ran(), [], "{stop}");
        }
        // Another one is not what was given up.
        runs(&[DISCORD]);
        SLOW.set(true);
        says("Discord kapanınca ışığı kapat");
        says("Telegram'ı beklemeyi bırak");
        back();
        assert_eq!(waiting(), 1);
        fresh();
    }

    #[test]
    fn what_was_waited_for_in_vain_is_the_reason_without_the_words_of_the_request() {
        fresh();
        for then in [Then::Tell, Then::Run("ışığı kapat".into())] {
            voice::tests::reset();
            voice::why::note(voice::why::Why::Done);
            WAITING.with_borrow_mut(|all| {
                all.push(Waiting {
                    id: 1,
                    on: On::Opens {
                        who: Who::AnyGame,
                        name: String::new(),
                    },
                    then,
                    said: String::new(),
                    until: u64::MAX,
                });
            });
            seen(u64::MAX, |_| Some(End::Cut("İndirme yarıda kaldı.")));
            voice::show(NyxState::Idle, "", false);
            voice::tests::shown();
            voice::typed("neden yapmadın", false).unwrap();
            assert_eq!(
                voice::tests::shown(),
                ["Çünkü olmadı: İndirme yarıda kaldı."]
            );
        }
        fresh();
    }

    #[test]
    fn how_a_slow_first_look_ended_is_told_after_a_newer_sentence() {
        fresh();
        for (open, told) in [
            (&[DISCORD][..], "Tamam, Discord kapanınca yapacağım."),
            (&[], "Discord açık değil."),
        ] {
            runs(open);
            SLOW.set(true);
            says("Discord kapanınca ışığı kapat");
            says("saat kaç");
            voice::tests::reset();
            voice::tests::shown();
            back();
            assert_eq!(voice::tests::shown(), [told]);
        }
        fresh();
    }

    #[test]
    fn only_a_command_a_timer_keeps_can_wait() {
        fresh();
        runs(&[DISCORD]);
        for order in [
            "bilgisayarı kapat",
            "bilgisayarı yeniden başlat",
            "bilgisayarı uyut",
            "bu klasörü sil",
            "notlar adında klasör oluştur",
            "notlar.txt dosyası oluştur",
            "saat kaç",
            "10 dakika sonra ışığı kapat",
            "yarın ışığı kapat",
            "Oyun kapanınca ışığı kapat",
            "dur",
        ] {
            says(&format!("Discord kapanınca {order}"));
            assert_eq!(waiting(), 0, "{order}");
            assert!(!gate::ran().contains(&Action::Power(false)), "{order}");
        }
        for (order, action) in [
            ("oyun modunu aç", Action::Mode(Mode::Game)),
            ("sesi kıs", Action::Volume(-10)),
        ] {
            runs(&[DISCORD]);
            says(&format!("Discord kapanınca {order}"));
            runs(&[]);
            after(GONE);
            assert_eq!(gate::ran(), [action], "{order}");
        }
        fresh();
    }

    #[test]
    fn what_no_program_is_called_is_refused_as_before() {
        fresh();
        for text in [
            "Kapı kapanınca ışığı aç.",
            "Annem gelince ışığı aç",
            "Uyuyunca müziği durdur.",
            "film bitince ışığı aç",
            "bilgisayar açılınca müziği aç",
            "Dosya gezgini kapanınca ışığı kıs",
            "Discord kapandıktan 10 dakika sonra ışığı kapat",
            "yeni bölüm çıkınca ışığı aç",
        ] {
            assert_eq!(says(text), when::UPON, "{text}");
        }
        // Nothing could be looked at.
        SEEN.set(None);
        assert_eq!(says("Discord kapanınca ışığı kıs"), when::UPON);
        assert_eq!((gate::ran(), waiting()), (vec![], 0));
        fresh();
    }

    #[test]
    fn a_routine_a_model_or_the_cloud_starts_no_wait() {
        fresh();
        runs(&[DISCORD]);
        // What they map a sentence with refuses it as before.
        for text in ["Discord kapanınca ışığı kıs", "indirme bitince ışığı aç"] {
            assert_eq!(voice::rules(text).1, Some(Err(when::UPON)), "{text}");
            assert_eq!(when::refuses(text, &Action::Power(true)), Some(when::UPON));
        }
        assert_eq!(waiting(), 0);
        fresh();
    }

    #[test]
    fn no_other_sentence_is_taken_for_a_wait() {
        #[derive(serde::Deserialize)]
        struct Row {
            text: String,
        }
        #[derive(serde::Deserialize)]
        struct Entry {
            phrases: Vec<String>,
        }
        let rows = include_str!("../../intent/testdata/test_utterances.tr.json");
        let rows: Vec<Row> = serde_json::from_str(rows).unwrap();
        let table = include_str!("../../intent/data/phrases.tr.json");
        let table: Vec<Entry> = serde_json::from_str(table).unwrap();
        let said =
            (rows.into_iter().map(|r| r.text)).chain(table.into_iter().flat_map(|e| e.phrases));
        let own = [
            "bekle",
            "biraz bekle",
            "beni bekle",
            "ne bekliyorsun",
            "iptal et",
            "zamanlayıcıyı iptal et",
            "hatırlatıcıyı iptal et",
            "yarın 10'da toplantıyı hatırlat",
            "10 dakika sonra haber ver",
            "10 dakika sonra ışığı kapat",
            "yağmur yağarsa haber ver",
            "şarkı ne zaman bitecek",
            "bu şarkı ne",
            "indirmeleri göster",
            "indirilenler klasörünü aç",
            "Discord'u aç",
            "Discord'u kapat",
            "oyun modunu kapat",
            "oyun modu",
            "müziği durdur",
            "mümkün olursa ışığı aç",
            "Sen Gelince çal",
            "hatırla Discord kapanınca üzülüyorum",
            "Discord neden kapandı",
            "dün film bitti",
            "kapanış müziğini çal",
            "ekranda not defterini aç",
            "günaydın",
            "tüm ışıkları kapat",
        ];
        let said: Vec<String> = said.chain(own.map(str::to_owned)).collect();
        let taken: Vec<&String> = said
            .iter()
            .filter(|text| asked(text) || !own.contains(&text.as_str()) && parse(text).is_some())
            .collect();
        assert!(taken.is_empty(), "{taken:?}");
    }

    #[test]
    fn a_program_is_known_by_its_file_or_the_end_of_its_title() {
        let program = |exe: &str, title: &str| Program {
            exe: exe.into(),
            title: Some(title.into()),
        };
        for (name, exe, title) in [
            ("blender", "blender.exe", "kedi.blend"),
            ("obsidian", "obsidian.exe", "Notlar"),
            ("word", "winword.exe", "Belge1 - Word"),
            ("excel", "excel.exe", "Kitap1 - Excel"),
            ("photoshop", "photoshop.exe", "Adsız"),
            ("illustrator", "ai.exe", "Adobe Illustrator 2025"),
            ("elden ring", "eldenring.exe", "ELDEN RING™"),
            ("witcher", "witcher3.exe", ""),
            ("gta", "gta5.exe", ""),
        ] {
            assert!(called(name, &program(exe, title)), "{name}");
        }
        for (name, exe, title) in [
            ("word", "notepad.exe", "Word şifreleri - Not Defteri"),
            ("blender", "chrome.exe", "Blender indir - Google Chrome"),
            ("photo", "photoshop.exe", "Adsız"),
            ("nyx", "nyx.exe", "Nyx"),
            ("oyunlar", "explorer.exe", "Oyunlar"),
        ] {
            assert!(!called(name, &program(exe, title)), "{name}");
        }
    }
}
