//! Commands said with a delay, such as "ışıkları 20 saniye sonra kapat": the delay is split off
//! before the table matches the rest, and the command then runs once on a main-thread timer. What
//! waits is also in `%LOCALAPPDATA%\GearTech\Nyx\timers.json`, so it outlives Nyx: only as the
//! sentence and its moment, which the rules read again when it runs, so the file can bring nothing
//! that could not be said.

use std::{
    cell::{Cell, RefCell},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use nyx_light::ui::NyxState;
use serde::{Deserialize, Serialize};

use crate::{
    command::Action,
    commands_log::now,
    voice::{self, timed_result},
};

/// The most commands that wait at once.
pub const MAX_WAITING: usize = 8;
/// The longest delay, in seconds: a day.
const MAX_DELAY: u64 = 24 * 60 * 60;
/// The longest sentence kept in the file, in characters.
const MAX_SAID: usize = 500;
/// The most commands in the file: those that wait and the missed ones not told yet.
const MAX_KEPT: usize = 2 * MAX_WAITING;
/// Above [`MAX_KEPT`] sentences of [`MAX_SAID`], however escaped; a larger file is not Nyx's.
const MAX_FILE: u64 = 64 * 1024;
/// A command whose moment came at most this many seconds before the start, or before the computer
/// woke, still runs.
const LATE: u64 = 10 * 60;
/// Nothing kept runs or is told sooner after the start: the strip, the player and her voice each
/// come up on their own, and Windows itself may still be signing in.
const READY: Duration = Duration::from_secs(15);
/// Between those that would all run at the start: a few on threads at once are too many, and the
/// last one said to be done must end last.
const APART: Duration = Duration::from_secs(2);
const UNKEPT: &str = "Ama kayıtlı değil, Nyx kapanırsa unuturum.";

/// A waiting command in the file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Entry {
    /// Its moment, in Unix seconds.
    due: u64,
    /// The sentence without its delay.
    said: String,
}

struct Waiting {
    id: u64,
    entry: Entry,
    /// Whether it may be in the file; see [`keepable`].
    kept: bool,
    /// Dropping it cancels the command.
    _timer: slint::Timer,
}

thread_local! {
    static WAITING: RefCell<Vec<Waiting>> = const { RefCell::new(Vec::new()) };
    /// Missed while Nyx was closed and not told yet, soonest first. They stay in the file until
    /// [`tell`], so a quit before does not keep them from the user.
    static MISSED: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    static LAST_ID: Cell<u64> = const { Cell::new(0) };
}

/// The delay "N saniye/dakika/saat sonra" names in `text`, in seconds, and the sentence without
/// it; `None` when there is no such delay or nothing else is said. The seconds are not checked
/// here; see [`delayed`].
pub fn split(text: &str) -> Option<(u64, String)> {
    let words: Vec<&str> = text.split_whitespace().take(64).collect();
    let folded: Vec<String> = words.iter().map(|w| nyx_intent::fold(w)).collect();
    let after = folded.iter().position(|w| w == "sonra")?;
    let (mut seconds, mut start) = before_unit(&folded, after.checked_sub(1)?)?;
    // "1 saat 30 dakika sonra": every unit with its own amount before it adds up.
    loop {
        // "10 dakika ve 30 saniye"
        let unit = start.checked_sub(if start > 1 && folded[start - 1] == "ve" {
            2
        } else {
            1
        });
        let Some((more, from)) = unit.and_then(|at| before_unit(&folded, at)) else {
            break;
        };
        seconds = seconds.saturating_add(more);
        start = from;
    }
    let rest = words[..start]
        .iter()
        .chain(&words[after + 1..])
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    rest.chars()
        .any(char::is_alphanumeric)
        .then_some((seconds, rest))
}

/// The most number words one amount takes: "iki yüz elli beş".
const MAX_PARTS: usize = 6;

/// The seconds said by the unit at `at` and the amount before it, and where that amount starts;
/// `None` when `at` is no unit or no whole amount comes before it.
fn before_unit(folded: &[String], at: usize) -> Option<(u64, usize)> {
    let unit: u64 = match folded.get(at)?.as_str() {
        "saniye" | "sn" => 1,
        "dakika" | "dk" => 60,
        "saat" => 3600,
        _ => return None,
    };
    let mut start = at;
    // "bir buçuk saat": half a unit more
    let half = start > 0 && folded[start - 1] == "bucuk";
    if half {
        start -= 1;
    }
    let mut parts = Vec::new();
    while start > 0
        && parts.len() < MAX_PARTS
        && let Some(part) = number(&folded[start - 1])
    {
        parts.insert(0, part);
        start -= 1;
    }
    let seconds = match parts.as_slice() {
        // "yarım saat"
        [Part::Half] if !half => unit / 2,
        _ => amount(&parts)?
            .saturating_mul(unit)
            .saturating_add(if half { unit / 2 } else { 0 }),
    };
    Some((seconds, start))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Digits(u64),
    Half,
    Hundred,
    Word(u64),
}

fn number(word: &str) -> Option<Part> {
    if !word.is_empty() && word.len() <= 6 && word.bytes().all(|b| b.is_ascii_digit()) {
        return word.parse().ok().map(Part::Digits);
    }
    const WORDS: &[(&str, u64)] = &[
        ("bir", 1),
        ("iki", 2),
        ("uc", 3),
        ("dort", 4),
        ("bes", 5),
        ("alti", 6),
        ("yedi", 7),
        ("sekiz", 8),
        ("dokuz", 9),
        ("on", 10),
        ("yirmi", 20),
        ("otuz", 30),
        ("kirk", 40),
        ("elli", 50),
        ("altmis", 60),
        ("yetmis", 70),
        ("seksen", 80),
        ("doksan", 90),
    ];
    match word {
        "yarim" => Some(Part::Half),
        "yuz" => Some(Part::Hundred),
        _ => WORDS
            .iter()
            .find(|(w, _)| *w == word)
            .map(|(_, n)| Part::Word(*n)),
    }
}

/// The whole number the parts say: digits alone or number words; `None` for a half, which
/// [`split`] reads itself, or for digits mixed with words. "İki üç" and "beş on" say a range, of
/// which the longer end is taken.
fn amount(parts: &[Part]) -> Option<u64> {
    match parts {
        [] => None,
        [Part::Digits(n)] => Some(*n),
        _ if parts
            .iter()
            .any(|p| matches!(p, Part::Digits(_) | Part::Half)) =>
        {
            None
        }
        _ => {
            let mut said: Vec<u64> = Vec::new();
            // What the number under way still takes: a hundred, tens or ones.
            let (mut hundred, mut below) = (false, 0);
            for part in parts {
                match (part, said.last_mut()) {
                    (Part::Hundred, Some(last)) if hundred => {
                        *last *= 100;
                        (hundred, below) = (false, 100);
                    }
                    (Part::Hundred, _) => {
                        said.push(100);
                        (hundred, below) = (false, 100);
                    }
                    (Part::Word(n), Some(last)) if *n < below => {
                        *last += n;
                        (hundred, below) = (false, if *n < 10 { 0 } else { 10 });
                    }
                    (Part::Word(n), _) => {
                        said.push(*n);
                        (hundred, below) = ((2..10).contains(n), if *n < 10 { 0 } else { 10 });
                    }
                    (Part::Digits(_) | Part::Half, _) => {}
                }
            }
            match said[..] {
                [one] => Some(one),
                [from, to] if from < to => Some(to),
                _ => None,
            }
        }
    }
}

pub const CANNOT_WAIT: &str = "Bunu sonraya kuramam.";

pub fn can_wait(action: &Action) -> bool {
    match action {
        Action::Stop | Action::Time | Action::Later(..) | Action::CancelTimers => false,
        // Which one is meant is asked at once or never.
        Action::App(apps) => apps.len() == 1,
        _ => true,
    }
}

/// `action`, to run after `seconds`; refused when it cannot wait or the delay is out of bounds.
pub fn delayed(seconds: u64, action: Action) -> Result<Action, &'static str> {
    if !can_wait(&action) {
        return Err(CANNOT_WAIT);
    }
    if !(1..=MAX_DELAY).contains(&seconds) {
        return Err("Süre 1 saniye ile 24 saat arasında olmalı.");
    }
    Ok(Action::Later(
        Duration::from_secs(seconds),
        Box::new(action),
    ))
}

/// Runs the command `said`, a sentence without its delay, once after `after` on the main thread and
/// answers when. Main thread only.
pub fn start(after: Duration, said: String) -> Result<String, String> {
    if waiting() >= MAX_WAITING {
        return Err(format!(
            "En fazla {MAX_WAITING} zamanlayıcı kurabilirim; birini iptal et."
        ));
    }
    let kept = keepable(&said);
    let due = now().saturating_add(after.as_secs());
    add(after, Entry { due, said }, kept);
    let answer = format!("Tamam, {} sonra yapacağım.", spoken(after));
    let saved = kept && save().map_err(|e| noted(&e)).is_ok();
    Ok(if saved {
        answer
    } else {
        format!("{answer} {UNKEPT}")
    })
}

/// Whether `said` may be written to the disk: not what holds a password or is meant for Kübra.
fn keepable(said: &str) -> bool {
    said.chars().any(char::is_alphanumeric)
        && said.chars().count() <= MAX_SAID
        && !nyx_memory::looks_secret(said)
        && !crate::kubra::named(said)
}

fn add(after: Duration, entry: Entry, kept: bool) {
    let id = LAST_ID.get() + 1;
    LAST_ID.set(id);
    WAITING.with_borrow_mut(|all| {
        all.push(Waiting {
            id,
            entry,
            kept,
            _timer: countdown(id, after),
        });
    });
}

fn countdown(id: u64, after: Duration) -> slint::Timer {
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::SingleShot, after, move || {
        fire(id, voice::run_timed);
    });
    timer
}

/// Hands the sentence of `id` to `run` once it is out of the file, so no crash can bring it twice.
fn fire(id: u64, run: impl FnOnce(&str)) {
    let one = WAITING.with_borrow_mut(|all| {
        let at = all.iter().position(|one| one.id == id)?;
        Some(all.remove(at))
    });
    let Some(Waiting { entry, kept, .. }) = one else {
        return;
    };
    if kept && rewrite().is_err() {
        let line = format!(
            "«{}» komutunu yapmadım, çünkü kaydını silemedim. Nyx yeniden açılınca çalışabilir.",
            entry.said
        );
        return voice::quoted_failure(
            "Zamanlı komutun kaydını silemedim, o yüzden yapmadım.",
            line,
        );
    }
    // The timer runs on while the computer sleeps, and it may wake hours later.
    if now().saturating_sub(entry.due) > LATE {
        let line = format!(
            "«{}» komutunu yapmadım, zamanı geldiğinde bilgisayar uykudaydı.",
            entry.said
        );
        let reason = "Zamanlı komutun zamanı geldiğinde bilgisayar uykudaydı.";
        return voice::quoted_failure(reason, line);
    }
    run(&entry.said);
}

/// The command that runs soonest: its moment in Unix seconds and its sentence, a stand-in for one
/// that must not be shown. Main thread only.
pub fn next() -> Option<(u64, String)> {
    let (due, said) = list().into_iter().min()?;
    Some((due, said.unwrap_or_else(|| "kurduğun komut".into())))
}

/// The commands that wait: their moments in Unix seconds and what was said, or `None` for one that
/// must not be shown. Main thread only.
pub fn list() -> Vec<(u64, Option<String>)> {
    WAITING.with_borrow(|all| {
        let all = all.iter();
        all.map(|one| (one.entry.due, one.kept.then(|| one.entry.said.clone())))
            .collect()
    })
}

/// How many commands wait. Main thread only.
pub fn waiting() -> usize {
    WAITING.with_borrow(Vec::len)
}

/// Cancels every waiting command and answers how many there were, and whether none can come back
/// from the file. Missed ones not told yet go too, uncounted and untold. Main thread only.
pub fn cancel() -> (usize, bool) {
    MISSED.take();
    let waiting = WAITING.take().len();
    (waiting, rewrite().is_ok())
}

/// A command that waits, for the user to hear of.
#[derive(Debug, PartialEq)]
pub struct Left {
    pub id: u64,
    pub time: Duration,
    /// `None` when it must stay private; see [`keepable`].
    pub said: Option<String>,
}

/// What waits, the soonest first. Main thread only.
pub fn left() -> Vec<Left> {
    let now = now();
    let mut all: Vec<Left> = WAITING.with_borrow(|all| {
        let one = |one: &Waiting| Left {
            id: one.id,
            time: Duration::from_secs(one.entry.due.saturating_sub(now)),
            said: one.kept.then(|| one.entry.said.clone()),
        };
        all.iter().map(one).collect()
    });
    all.sort_by_key(|one| one.time);
    all
}

/// Lets the command `id` wait `by` seconds longer, or less when below 0, and answers how long it
/// waits now, or why nothing changed. Main thread only.
pub fn shift(id: u64, by: i64) -> Result<Duration, String> {
    let now = now();
    let found = WAITING.with_borrow(|all| {
        let one = all.iter().find(|one| one.id == id)?;
        Some((one.entry.due, one.kept))
    });
    let (old, kept) = found.ok_or("Bu zamanlayıcı az önce bitti.")?;
    let left = old.saturating_sub(now);
    let time = left
        .checked_add_signed(by)
        .filter(|time| *time > 0)
        .ok_or_else(|| match left {
            0 => "Bu zamanlayıcı bitmek üzere.".to_owned(),
            _ => format!(
                "O kadar kalmadı, {} var.",
                spoken(Duration::from_secs(left))
            ),
        })?;
    if time > MAX_DELAY {
        return Err("Bir zamanlayıcı en fazla 24 saat bekler.".into());
    }
    set_due(id, now + time);
    if kept && rewrite().is_err() {
        // Its old moment is still in the file, and it could not run at the new one.
        set_due(id, old);
        return Err("Zamanlayıcının kaydını değiştiremedim, eski süresi geçerli.".into());
    }
    let time = Duration::from_secs(time);
    let timer = countdown(id, time);
    WAITING.with_borrow_mut(|all| {
        if let Some(one) = all.iter_mut().find(|one| one.id == id) {
            one._timer = timer;
        }
    });
    Ok(time)
}

fn set_due(id: u64, due: u64) {
    WAITING.with_borrow_mut(|all| {
        if let Some(one) = all.iter_mut().find(|one| one.id == id) {
            one.entry.due = due;
        }
    });
}

/// Takes up what waited when Nyx closed, at `now` in Unix seconds, and tells what was missed or
/// could not be read. Main thread only.
pub fn restore(now: u64) {
    let Ok(path) = file() else {
        // Nothing can be kept either, which every new one says.
        return;
    };
    let mut lines = Vec::new();
    let (found, mut broken) = match read(&path) {
        Ok(found) => (found, false),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => (Vec::new(), true),
        Err(e) => {
            noted(&e);
            lines.push("Zamanlı komutların kaydını okuyamadım, bekleyen varsa yapamam.".to_owned());
            (Vec::new(), false)
        }
    };
    let count = found.len();
    // A moment further ahead than any delay comes of a clock set back or a hand in the file.
    let latest = now.saturating_add(MAX_DELAY);
    let mut fit: Vec<Entry> = found
        .into_iter()
        .filter(|entry| entry.due <= latest && keepable(&entry.said))
        .take(MAX_KEPT)
        .collect();
    fit.sort_by_key(|entry| entry.due);
    let (mut due, missed): (Vec<_>, Vec<_>) = fit
        .into_iter()
        .partition(|entry| now.saturating_sub(entry.due) <= LATE);
    due.truncate(MAX_WAITING);
    broken |= due.len() + missed.len() < count;
    let untold = !missed.is_empty();
    MISSED.set(missed);
    for (i, entry) in (0..).zip(due) {
        let left = Duration::from_secs(entry.due.saturating_sub(now));
        add(left.max(READY + APART * i), entry, true);
    }
    if broken {
        let mut bad = path.clone().into_os_string();
        bad.push(".bad");
        lines.push(match fs::rename(&path, bad) {
            Ok(()) => "Zamanlı komutların kaydı bozuktu. timers.json.bad adıyla sakladım, \
                       okunamayanlar yüklenmedi."
                .to_owned(),
            Err(e) => {
                noted(&e);
                "Zamanlı komutların kaydı bozuk, okunamayanlar yüklenmedi.".to_owned()
            }
        });
        // One that fails is told by it.
        let _ = rewrite();
    }
    if untold || !lines.is_empty() {
        slint::Timer::single_shot(READY, move || tell(lines));
    }
}

/// Tells what [`restore`] found: `lines` and the missed commands, which leave the file now.
fn tell(mut lines: Vec<String>) {
    let missed = MISSED.take();
    if !missed.is_empty() {
        // What stays in the file is only told once more at the next start.
        let _ = rewrite();
    }
    match missed.as_slice() {
        [] => {}
        [one] => lines.push(format!(
            "«{}» komutunu yapamadım, zamanı geldiğinde Nyx kapalıydı.",
            one.said
        )),
        all => lines.push(format!(
            "{} zamanlı komutu yapamadım, zamanları geldiğinde Nyx kapalıydı.",
            all.len()
        )),
    }
    if !missed.is_empty() {
        let reason = "Zamanlı komutun zamanı geldiğinde Nyx kapalıydı.";
        voice::quoted_failure(reason, lines.join(" "));
    } else if !lines.is_empty() {
        voice::timed_failure(lines.join(" "));
    }
}

/// The commands in the file at `path`, none when there is no file; `InvalidData` when it is no such
/// file.
fn read(path: &Path) -> io::Result<Vec<Entry>> {
    let file = match File::open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        file => file?,
    };
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Puts what waits and what is not told yet into the file; without any there is none. Waits for the
/// disk, but only for what the user says or a timer that ends.
fn save() -> io::Result<()> {
    let mut entries: Vec<Entry> = WAITING.with_borrow(|all| {
        let kept = all.iter().filter(|one| one.kept);
        kept.map(|one| one.entry.clone()).collect()
    });
    // The newest missed ones, if quits before [`tell`] ever pile up more than a start takes.
    let room = MAX_KEPT - entries.len();
    MISSED.with_borrow(|all| entries.extend(all.iter().rev().take(room).cloned()));
    if entries.is_empty() {
        return erase();
    }
    lantern_core::store::write_atomic(&file()?, &serde_json::to_vec_pretty(&entries)?)
}

fn erase() -> io::Result<()> {
    // Without a folder nothing was ever kept.
    let Ok(path) = file() else { return Ok(()) };
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// [`save`] after a command left. If it fails the old file goes, as it would bring that command
/// back, and the user hears that the others are no longer kept; an error when even that fails.
fn rewrite() -> io::Result<()> {
    let Err(why) = save() else { return Ok(()) };
    noted(&why);
    erase()?;
    if WAITING.with_borrow(|all| all.iter().any(|one| one.kept)) {
        let line = "Bekleyen zamanlı komutları kaydedemedim, Nyx kapanırsa unuturum.";
        timed_result(NyxState::Error, line.to_owned());
    }
    Ok(())
}

/// Shows the cause of a failure on the settings page.
fn noted(why: &io::Error) {
    voice::noted(format!("Zamanlayıcılar: {why}"));
}

#[cfg(not(test))]
fn file() -> io::Result<PathBuf> {
    let base = nyx_voice::local_app_data().map_err(|e| io::Error::other(e.to_string()))?;
    Ok(base.join(r"GearTech\Nyx\timers.json"))
}

#[cfg(test)]
use tests::file;
#[cfg(test)]
pub(crate) use tests::keep_at;

/// "1 saat 30 dakika", "20 saniye".
pub fn spoken(after: Duration) -> String {
    let s = after.as_secs();
    let parts = [
        (s / 3600, "saat"),
        (s / 60 % 60, "dakika"),
        (s % 60, "saniye"),
    ];
    parts
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, unit)| format!("{n} {unit}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_are_split_off_wherever_they_are_said() {
        for (said, seconds, rest) in [
            ("ışıkları 20 saniye sonra kapat", 20, "ışıkları kapat"),
            ("10 dakika sonra müziği durdur", 600, "müziği durdur"),
            ("müziği durdur 10 dakika sonra", 600, "müziği durdur"),
            ("Işıkları yirmi saniye sonra kapat.", 20, "Işıkları kapat."),
            ("beş dakika sonra sesi kıs", 300, "sesi kıs"),
            ("bir dakika sonra ışıkları aç", 60, "ışıkları aç"),
            ("otuz beş saniye sonra ışıkları aç", 35, "ışıkları aç"),
            ("yüz yirmi saniye sonra ışıkları aç", 120, "ışıkları aç"),
            ("iki yüz saniye sonra ışıkları aç", 200, "ışıkları aç"),
            ("yarım saat sonra ışıkları kapat", 1800, "ışıkları kapat"),
            (
                "bir buçuk saat sonra ışıkları kapat",
                5400,
                "ışıkları kapat",
            ),
            (
                "2 saat sonra bilgisayarın sesini kıs",
                7200,
                "bilgisayarın sesini kıs",
            ),
            ("90 dk sonra ışıkları kapat", 5400, "ışıkları kapat"),
            (
                "2 saat 15 dakika sonra bilgisayarın sesini kıs",
                8100,
                "bilgisayarın sesini kıs",
            ),
            (
                "1 saat 30 dakika sonra ışıkları kapat",
                5400,
                "ışıkları kapat",
            ),
            ("bir dakika on saniye sonra sesi kıs", 70, "sesi kıs"),
            (
                "iki yüz elli beş saniye sonra ışıkları aç",
                255,
                "ışıkları aç",
            ),
            // A range: the longer end.
            ("iki üç dakika sonra ışıkları kapat", 180, "ışıkları kapat"),
            ("beş on dakika sonra ışıkları kapat", 600, "ışıkları kapat"),
            ("üç beş dakika sonra sesi kıs", 300, "sesi kıs"),
            ("bir iki saat sonra müziği durdur", 7200, "müziği durdur"),
            (
                "yirmi beş otuz dakika sonra müziği durdur",
                1800,
                "müziği durdur",
            ),
            ("on on beş dakika sonra sesi kıs", 900, "sesi kıs"),
            ("yüz yüz elli saniye sonra sesi kıs", 150, "sesi kıs"),
        ] {
            assert_eq!(split(said), Some((seconds, rest.to_owned())), "{said:?}");
        }
    }

    #[test]
    fn sentences_without_a_whole_delay_are_left_alone() {
        for said in [
            "ışıkları kapat",
            "sonraki şarkıya geç",
            "sonra ışıkları kapat",
            "biraz sonra ışıkları kapat",
            "birkaç dakika sonra ışıkları kapat",
            "dakika sonra ışıkları kapat",
            "20 saniye sonra",
            "10 dakika önce ışıkları kapattım",
            "on dakika şarkısını çal",
            "20 yarım saniye sonra kapat",
            "beş üç dakika sonra ışıkları kapat",
            "iki üç dört dakika sonra ışıkları kapat",
        ] {
            assert_eq!(split(said), None, "{said:?}");
        }
    }

    #[test]
    fn only_bounded_delays_of_commands_that_can_wait_are_kept() {
        let off = Action::Power(false);
        assert_eq!(
            delayed(20, off.clone()),
            Ok(Action::Later(
                Duration::from_secs(20),
                Box::new(off.clone())
            ))
        );
        assert!(delayed(0, off.clone()).is_err());
        assert!(delayed(MAX_DELAY + 1, off.clone()).is_err());
        assert!(delayed(MAX_DELAY, off.clone()).is_ok());
        let huge = split("999999 saat sonra ışıkları kapat").unwrap().0;
        assert!(delayed(huge, off.clone()).is_err());
        for action in [Action::Stop, Action::Time, Action::CancelTimers] {
            assert!(delayed(5, action).is_err());
        }
        let later = delayed(5, off).unwrap();
        assert!(delayed(5, later).is_err());
    }

    thread_local! {
        /// The file of the running test; without one nothing can be kept, and no test ever meets
        /// the user's own.
        static FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    /// Keeps the running test's timers at `path`.
    pub(crate) fn keep_at(path: PathBuf) {
        FILE.set(Some(path));
    }

    pub(super) fn file() -> io::Result<PathBuf> {
        FILE.with_borrow(Clone::clone)
            .ok_or_else(|| io::Error::other("no file in this test"))
    }

    /// A folder of the test's own with its `timers.json`, gone at the end.
    struct Kept(PathBuf);

    impl Kept {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("nyx-timer-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            FILE.set(Some(dir.join("timers.json")));
            forget();
            voice::tests::shown();
            crate::gate::ran();
            Self(dir)
        }

        fn write(&self, entries: &[(u64, &str)]) {
            let entries: Vec<Entry> = entries
                .iter()
                .map(|(due, said)| entry(*due, said))
                .collect();
            fs::write(file().unwrap(), serde_json::to_vec(&entries).unwrap()).unwrap();
        }

        /// What a start at `now` takes up, and what it leaves aside.
        fn restart(&self, now: u64) -> (Vec<Entry>, bool) {
            forget();
            restore(now);
            (entries(), self.0.join("timers.json.bad").exists())
        }
    }

    impl Drop for Kept {
        fn drop(&mut self) {
            forget();
            FILE.set(None);
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// What a quit does to what is in memory.
    fn forget() {
        WAITING.take();
        MISSED.take();
    }

    fn entry(due: u64, said: &str) -> Entry {
        let said = said.to_owned();
        Entry { due, said }
    }

    fn entries() -> Vec<Entry> {
        WAITING.with_borrow(|all| all.iter().map(|one| one.entry.clone()).collect())
    }

    fn on_disk() -> Vec<Entry> {
        read(&file().unwrap()).unwrap()
    }

    fn first() -> u64 {
        WAITING.with_borrow(|all| all[0].id)
    }

    /// What the user hears after a timer failed: `why`, and never the `word` of the request.
    fn reason(why: &str, word: &str) {
        voice::show(NyxState::Idle, "", false);
        voice::tests::shown();
        voice::typed("neden yapmadın", false).unwrap();
        let said = voice::tests::shown().concat();
        assert!(said.contains(why) && !said.contains(word), "{said}");
        voice::show(NyxState::Idle, "", false);
        voice::tests::shown();
    }

    const MINUTE: Duration = Duration::from_secs(60);
    const NOW: u64 = 1_800_000_000;

    #[test]
    fn waiting_commands_are_bounded_and_cancelled() {
        assert_eq!(cancel(), (0, true));
        for _ in 0..MAX_WAITING {
            let answer = start(MINUTE, "ışığı kapat".into()).unwrap();
            assert!(answer.ends_with(UNKEPT), "there is no file: {answer}");
        }
        assert!(start(MINUTE, "ışığı kapat".into()).is_err());
        assert_eq!(cancel(), (MAX_WAITING, true));
        assert!(start(MINUTE, "ışığı kapat".into()).is_ok());
        assert_eq!(cancel(), (1, true));
    }

    #[test]
    fn a_waiting_command_is_moved_in_the_file_too_and_only_within_its_bounds() {
        let kept = Kept::new("moved");
        start(MINUTE * 10, "sesi kıs".into()).unwrap();
        start(MINUTE * 2, "ışığı kapat".into()).unwrap();
        let soonest = &left()[0];
        assert_eq!(soonest.said.as_deref(), Some("ışığı kapat"));
        assert!((118..=120).contains(&soonest.time.as_secs()));
        let id = soonest.id;
        let time = shift(id, 300).unwrap();
        assert!((418..=420).contains(&time.as_secs()));
        let moved = WAITING.with_borrow(|all| {
            let one = all.iter().find(|one| one.id == id).unwrap();
            (one._timer.interval(), one._timer.running())
        });
        assert_eq!(moved, (time, true), "it runs then");
        assert_eq!(on_disk(), entries());
        let due = on_disk();
        // Neither at once nor a day later.
        assert!(shift(id, -600).unwrap_err().contains("O kadar kalmadı"));
        assert!(shift(id, MAX_DELAY as i64).unwrap_err().contains("24 saat"));
        assert!(shift(id, i64::MAX).is_err());
        assert!(shift(u64::MAX, 60).is_err());
        assert_eq!(on_disk(), due);
        assert_eq!(kept.restart(now()), (sorted(due), false));
        // The file can neither be written nor go, so its moment holds.
        let path = file().unwrap();
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let before = entries();
        assert!(shift(left()[0].id, 60).unwrap_err().contains("eski süresi"));
        assert_eq!(entries(), before);
    }

    fn sorted(mut entries: Vec<Entry>) -> Vec<Entry> {
        entries.sort_by_key(|entry| entry.due);
        entries
    }

    #[test]
    fn what_must_stay_private_is_not_told_either() {
        start(MINUTE, "youtube'da şifrem kedi1234 ara".into()).unwrap();
        assert_eq!(left()[0].said, None);
        forget();
    }

    #[test]
    fn a_command_outlives_a_restart_and_a_cancel_clears_it() {
        let kept = Kept::new("round");
        let before = now();
        let answer = start(MINUTE, "ışığı kapat".into());
        assert_eq!(answer, Ok("Tamam, 1 dakika sonra yapacağım.".into()));
        start(MINUTE * 2, "sesi kıs".into()).unwrap();
        let waited = entries();
        assert!((before + 60..=now() + 60).contains(&waited[0].due));
        assert_eq!(on_disk(), waited);
        assert_eq!(kept.restart(before), (waited, false));
        assert_eq!(cancel(), (2, true));
        assert!(!file().unwrap().exists());
        assert_eq!(kept.restart(before), (Vec::new(), false));
    }

    #[test]
    fn a_start_takes_up_what_is_due_and_tells_what_is_long_past() {
        let kept = Kept::new("late");
        kept.write(&[
            (NOW + 60, "ışığı aç"),
            (NOW - 1, "sesi aç"),
            (NOW - LATE, "ışığı kapat"),
            (NOW - LATE - 1, "sesi kıs"),
        ]);
        let (taken, bad) = kept.restart(NOW);
        let due = vec![
            entry(NOW - LATE, "ışığı kapat"),
            entry(NOW - 1, "sesi aç"),
            entry(NOW + 60, "ışığı aç"),
        ];
        assert_eq!((&taken, bad), (&due, false));
        let waits: Vec<Duration> =
            WAITING.with_borrow(|all| all.iter().map(|one| one._timer.interval()).collect());
        assert_eq!(waits, [READY, READY + APART, MINUTE], "in their order");
        assert_eq!(on_disk().len(), 4, "a quit before it is told loses nothing");
        tell(Vec::new());
        assert_eq!(on_disk(), due);
        let line = "«sesi kıs» komutunu yapamadım, zamanı geldiğinde Nyx kapalıydı.";
        assert_eq!(voice::tests::shown(), [line]);
        // Even moments no clock has.
        kept.write(&[(0, "ışığı aç"), (u64::MAX, "ışığı kapat")]);
        assert_eq!(kept.restart(NOW), (Vec::new(), true));
        assert_eq!(kept.restart(u64::MAX), (Vec::new(), true));
    }

    #[test]
    fn a_missed_command_stays_in_the_file_until_it_is_told() {
        let kept = Kept::new("untold");
        let old = entry(NOW - LATE - 1, "sesi kıs");
        // Broken, so the file is written anew at once.
        kept.write(&[(old.due, &old.said), (NOW + 60, " ")]);
        assert_eq!(kept.restart(NOW), (Vec::new(), true));
        assert_eq!(on_disk(), std::slice::from_ref(&old));
        start(MINUTE, "ışığı kapat".into()).unwrap();
        assert!(on_disk().contains(&old), "nor does a new command cost it");
        fire(first(), |_| {});
        assert_eq!(on_disk(), std::slice::from_ref(&old), "nor one that runs");
        assert_eq!(waiting(), 0);
        tell(Vec::new());
        assert!(!file().unwrap().exists());
        assert!(voice::tests::shown()[0].contains("«sesi kıs» komutunu yapamadım"));
        reason("Nyx kapalıydı", "sesi");
        // A cancel takes it as well, and then it is not told.
        kept.write(&[(old.due, &old.said)]);
        kept.restart(NOW);
        assert_eq!(cancel(), (0, true));
        assert!(!file().unwrap().exists());
        tell(Vec::new());
        assert_eq!(voice::tests::shown(), [""; 0]);
    }

    #[test]
    fn missed_and_waiting_commands_together_never_make_a_broken_file() {
        let kept = Kept::new("full");
        let long = "ş".repeat(MAX_SAID);
        let mut now = now();
        // Every start misses what the one before had set and is quit before it tells.
        for _ in 0..4 {
            let (_, bad) = kept.restart(now);
            assert!(!bad);
            assert_eq!(waiting(), 0);
            for _ in 0..MAX_WAITING {
                let answer = start(MINUTE, long.clone()).unwrap();
                assert!(!answer.contains(UNKEPT));
            }
            assert!(on_disk().len() <= MAX_KEPT);
            now += 24 * 60 * 60;
        }
        assert_eq!(on_disk().len(), MAX_KEPT);
    }

    #[test]
    fn a_command_is_out_of_the_file_before_it_runs_and_runs_once() {
        let _kept = Kept::new("once");
        start(MINUTE, "ışığı kapat".into()).unwrap();
        start(MINUTE, "sesi kıs".into()).unwrap();
        let id = first();
        let mut ran = 0;
        for _ in 0..2 {
            fire(id, |said| {
                assert_eq!(said, "ışığı kapat");
                let left: Vec<String> = on_disk().into_iter().map(|e| e.said).collect();
                assert_eq!(left, ["sesi kıs"]);
                ran += 1;
            });
        }
        assert_eq!(ran, 1);
        fire(first(), voice::run_timed);
        assert_eq!(crate::gate::ran(), [Action::Volume(-10)]);
        assert!(!file().unwrap().exists());
    }

    #[test]
    fn a_command_the_computer_slept_past_is_told_and_not_run() {
        let _kept = Kept::new("slept");
        for (late, runs) in [(LATE + 60, false), (60, true)] {
            start(MINUTE, "müziği aç".into()).unwrap();
            WAITING.with_borrow_mut(|all| all[0].entry.due = now() - late);
            let mut ran = false;
            fire(first(), |_| ran = true);
            assert_eq!(ran, runs, "{late}");
            assert_eq!(waiting(), 0);
            assert!(!file().unwrap().exists());
            let told = voice::tests::shown().concat();
            assert_eq!(told.contains("«müziği aç» komutunu yapmadım"), !runs);
            if !runs {
                reason("uykudaydı", "müziği");
            }
        }
    }

    #[test]
    fn a_kept_sentence_does_only_what_the_rules_let_wait() {
        let _kept = Kept::new("rules");
        for said in [
            "gece yarısı sahnesini aç",
            "calc.exe",
            "dur",
            "saat kaç",
            "zamanlayıcıyı iptal et",
        ] {
            voice::run_timed(said);
            assert_eq!(crate::gate::ran(), [], "{said}");
        }
        assert!(voice::tests::shown()[0].contains("anlayamıyorum: «gece yarısı"));
    }

    #[test]
    fn a_broken_file_is_set_aside_and_what_can_be_read_is_kept() {
        let long = "a".repeat(MAX_SAID + 1);
        let many = vec![(NOW + 60, "ışığı aç"); MAX_WAITING + 1];
        let good = (NOW + 60, "ışığı aç");
        for (name, entries, taken) in [
            ("many", many.as_slice(), MAX_WAITING),
            ("long", &[good, (NOW + 60, long.as_str())], 1),
            ("empty", &[good, (NOW + 60, " ")], 1),
            ("far", &[good, (NOW + MAX_DELAY + 1, "ışığı aç")], 1),
            (
                "secret",
                &[good, (NOW + 60, "youtube'da şifrem kedi1234 ara")],
                1,
            ),
        ] {
            let kept = Kept::new(name);
            kept.write(entries);
            let (found, bad) = kept.restart(NOW);
            assert_eq!((found.len(), bad), (taken, true), "{name}");
            assert_eq!(on_disk(), found, "{name}");
        }
        let huge = format!("[{}]", " ".repeat(MAX_FILE as usize));
        for text in [
            "",
            "{broken",
            "{}",
            r#"[{"due":-1,"said":"ışığı aç"}]"#,
            &huge,
        ] {
            let kept = Kept::new("broken");
            fs::write(file().unwrap(), text).unwrap();
            assert_eq!(kept.restart(NOW), (Vec::new(), true));
            assert!(!file().unwrap().exists());
            assert_eq!(kept.restart(NOW).0, [], "and it is told once");
        }
    }

    #[test]
    fn what_must_stay_private_is_never_written() {
        let _kept = Kept::new("private");
        for said in ["youtube'da şifrem kedi1234 ara", "Kübra ışığı kapat"] {
            assert!(start(MINUTE, said.into()).unwrap().ends_with(UNKEPT));
        }
        assert_eq!(waiting(), 2, "it still runs in this session");
        assert_eq!(
            next().unwrap().1,
            "kurduğun komut",
            "nor shown on the island"
        );
        assert!(!file().unwrap().exists());
    }

    #[test]
    fn a_disk_that_fails_is_told_and_never_runs_a_command_twice() {
        let _kept = Kept::new("disk");
        let path = file().unwrap();
        start(MINUTE, "ışığı kapat".into()).unwrap();
        // Nothing new can be written, but the old file can go.
        let temp = path.with_file_name("timers.json.tmp");
        fs::create_dir(&temp).unwrap();
        assert!(start(MINUTE, "sesi kıs".into()).unwrap().ends_with(UNKEPT));
        let mut ran = false;
        fire(first(), |_| ran = true);
        assert!(ran && !path.exists());
        assert!(voice::tests::shown()[0].contains("kaydedemedim"));
        // Nor can the old one go.
        fs::create_dir(&path).unwrap();
        // The line before is over, else this one waits for it.
        voice::show(NyxState::Idle, "", false);
        fire(first(), |_| panic!("it could run again after a restart"));
        let line = voice::tests::shown().join("|");
        assert!(line.contains("Nyx yeniden açılınca çalışabilir"), "{line}");
        reason("kaydını silemedim", "sesi");
        assert_eq!(cancel(), (0, false));
        // Unreadable is not broken: it stays where it is.
        restore(NOW);
        assert!(path.exists() && waiting() == 0);
    }

    #[test]
    fn delays_are_said_in_units() {
        assert_eq!(spoken(Duration::from_secs(20)), "20 saniye");
        assert_eq!(spoken(Duration::from_secs(5400)), "1 saat 30 dakika");
        assert_eq!(spoken(Duration::from_secs(61)), "1 dakika 1 saniye");
    }
}
