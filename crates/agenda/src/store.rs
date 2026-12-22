//! The reminders, in one SQLite file on this computer. All SQL takes its values as parameters.
//! Finished reminders are kept only as far as a snooze may still want them.

use std::{
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::{
    repeat::Repeat,
    speak,
    time::{DAY, Zone},
};

/// The longest text of a reminder, in characters.
pub const MAX_TEXT: usize = 200;
/// The most reminders that wait at once.
pub const MAX_OPEN: usize = 500;
/// The most finished ones kept.
const MAX_DONE: i64 = 50;
/// The most reminders one list gives, whatever is asked.
const MAX_LIST: usize = 50;
/// The most reminders [`Agenda::cancel`] offers to choose from.
const MAX_CHOICES: usize = 3;
/// A reminder this many seconds late was missed: the computer was off or asleep.
const GRACE: i64 = 5 * 60;
/// A smaller step back of the clock is a correction and must not repeat a reminder.
const CLOCK_RESET: i64 = 2 * 3600;
/// The furthest moment taken, in seconds from now.
const MAX_AHEAD: i64 = 3660 * DAY;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reminder {
    pub id: i64,
    pub text: String,
    pub moment: i64,
    pub repeat: Option<Repeat>,
    pub created: i64,
}

/// A reminder whose moment has come; `reminder.moment` is that moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Due {
    pub reminder: Reminder,
    /// It came while nobody could hear it.
    pub missed: bool,
}

/// What [`Agenda::cancel`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cancelled {
    /// The one that was meant; it is gone.
    One(Reminder),
    /// The likeliest ones, soonest first; nothing is gone. Ask, then [`Agenda::remove`].
    Which(Vec<Reminder>),
    Nothing,
}

#[derive(Debug)]
pub enum Error {
    Empty,
    TooLong,
    /// The moment is over, or too far away.
    Moment,
    /// The repeat rule names no day or time.
    Rule,
    Full,
    Db(rusqlite::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Empty => f.write_str("empty text"),
            Error::TooLong => f.write_str("text too long"),
            Error::Moment => f.write_str("moment over or too far away"),
            Error::Rule => f.write_str("invalid repeat rule"),
            Error::Full => f.write_str("too many reminders"),
            Error::Db(e) => write!(f, "database: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(e)
    }
}

/// `moment` is when it comes next, `fired` when it last did, `done` when it was over for good.
/// AUTOINCREMENT, so that the id of a deleted reminder never names a new one.
const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA secure_delete = ON;
PRAGMA busy_timeout = 2000;
CREATE TABLE IF NOT EXISTS reminders(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    text TEXT NOT NULL,
    moment INTEGER NOT NULL,
    repeat TEXT,
    created INTEGER NOT NULL,
    fired INTEGER,
    done INTEGER
);
";

const COLUMNS: &str = "id, text, moment, repeat, created";

/// One connection behind a mutex; every call is one short transaction.
pub struct Agenda {
    conn: Mutex<Connection>,
}

impl Agenda {
    /// Opens or creates the database at `path`; its folder must exist.
    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, Error> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, Error> {
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// A panic in another call leaves the connection fine, so a poisoned lock is taken as it is.
    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps a reminder and returns its id; the same one again is the one already there.
    pub fn add(
        &self,
        text: &str,
        moment: i64,
        repeat: Option<Repeat>,
        now: i64,
    ) -> Result<i64, Error> {
        let text = text
            .split(|c: char| c.is_whitespace() || c.is_control())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            return Err(Error::Empty);
        }
        if text.chars().count() > MAX_TEXT {
            return Err(Error::TooLong);
        }
        check_moment(moment, now)?;
        if repeat.is_some_and(|r| !r.valid()) {
            return Err(Error::Rule);
        }
        let rule = repeat
            .map(|r| serde_json::to_string(&r))
            .transpose()
            .map_err(|_| Error::Rule)?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let same: Option<i64> = tx
            .query_row(
                "SELECT id FROM reminders \
                 WHERE done IS NULL AND text = ?1 AND moment = ?2 AND repeat IS ?3",
                params![text, moment, rule],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = same {
            return Ok(id);
        }
        check_room(&tx)?;
        tx.execute(
            "INSERT INTO reminders(text, moment, repeat, created) VALUES (?1, ?2, ?3, ?4)",
            params![text, moment, rule, now],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// The reminders whose moment has come, soonest first. Each is given once: it is marked in
    /// the file before it is returned, so neither the next call nor a restart gives it again. A
    /// repeat moves on to its next moment after `now`, however many it missed.
    /// shortcut: a repeat waits at a moment reckoned in the zone it last came in, so after the
    /// computer changes its zone it comes once at the old hour; re-arm on the change if users
    /// travel with it.
    pub fn due(&self, now: i64, zone: &Zone) -> Result<Vec<Due>, Error> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        // The clock was set back by more than a correction: a repeat would wait for the old time.
        for reminder in select(&tx, "done IS NULL AND fired > ?1", now + CLOCK_RESET)? {
            if let Some(next) = reminder.repeat.and_then(|r| r.next(now, zone)) {
                tx.execute(
                    "UPDATE reminders SET moment = ?1, fired = NULL WHERE id = ?2",
                    params![next, reminder.id],
                )?;
            }
        }
        let mut due = Vec::new();
        for mut reminder in select(&tx, "done IS NULL AND moment <= ?1", now)? {
            let next = reminder.repeat.and_then(|r| r.next(now, zone));
            tx.execute(
                "UPDATE reminders SET moment = coalesce(?1, moment), fired = ?2, \
                 done = CASE WHEN ?1 IS NULL THEN ?2 END WHERE id = ?3",
                params![next, now, reminder.id],
            )?;
            // Of a repeat missed for days, today's may be just on time.
            if let Some(last) = reminder
                .repeat
                .and_then(|r| r.next(now - GRACE - 1, zone))
                .filter(|last| *last <= now)
            {
                reminder.moment = last;
            }
            due.push(Due {
                missed: now - reminder.moment > GRACE,
                reminder,
            });
        }
        if !due.is_empty() {
            tx.execute(
                "DELETE FROM reminders WHERE done IS NOT NULL AND id NOT IN \
                 (SELECT id FROM reminders WHERE done IS NOT NULL ORDER BY done DESC, id DESC LIMIT ?1)",
                [MAX_DONE],
            )?;
        }
        tx.commit()?;
        Ok(due)
    }

    /// When the next reminder comes, for whoever waits for it.
    pub fn next(&self) -> Result<Option<i64>, Error> {
        Ok(self.conn().query_row(
            "SELECT min(moment) FROM reminders WHERE done IS NULL",
            [],
            |row| row.get(0),
        )?)
    }

    /// The reminders that come in `from..to`, soonest first, at most `limit` (and 50). A repeat
    /// is listed once, at its first moment in there.
    pub fn upcoming(
        &self,
        from: i64,
        to: i64,
        limit: usize,
        zone: &Zone,
    ) -> Result<Vec<Reminder>, Error> {
        let mut found = select(&self.conn(), "done IS NULL AND moment < ?1", to)?;
        for reminder in &mut found {
            if reminder.moment < from
                && let Some(next) = reminder.repeat.and_then(|r| r.next(from - 1, zone))
            {
                reminder.moment = next;
            }
        }
        found.retain(|r| (from..to).contains(&r.moment));
        found.sort_by_key(|r| (r.moment, r.id));
        found.truncate(limit.min(MAX_LIST));
        Ok(found)
    }

    /// Deletes the reminder the spoken `words` mean ("yarınki toplantıyı iptal et"), if they fit
    /// only one: every word that says something is in its text or its time. Otherwise the ones
    /// that fit best are returned to ask about.
    pub fn cancel(&self, words: &str, now: i64, zone: &Zone) -> Result<Cancelled, Error> {
        let asked = search_words(words);
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut found: Vec<(usize, bool, Reminder)> =
            select(&tx, "done IS NULL AND moment > ?1", i64::MIN)?
                .into_iter()
                .map(|reminder| {
                    let own = own_words(&reminder, now, zone);
                    let fits: Vec<Fit> = asked.iter().map(|word| fit(word, &own)).collect();
                    let hits = fits.iter().filter(|f| **f != Fit::No).count();
                    let sure = hits == asked.len() && fits.contains(&Fit::Sure);
                    (hits, sure, reminder)
                })
                .collect();
        if found.iter().any(|(_, sure, _)| *sure) {
            found.retain(|(_, sure, _)| *sure);
            if let [(_, _, one)] = found.as_slice() {
                tx.execute("DELETE FROM reminders WHERE id = ?1", [one.id])?;
                tx.commit()?;
                return Ok(Cancelled::One(one.clone()));
            }
        }
        let best = found.iter().map(|(hits, ..)| *hits).max().unwrap_or(0);
        // "hatırlatıcıyı iptal et" names none, so any may be meant.
        found.retain(|(hits, ..)| *hits == best && (best > 0 || asked.is_empty()));
        if found.is_empty() {
            return Ok(Cancelled::Nothing);
        }
        let choices = found.into_iter().map(|(_, _, r)| r);
        Ok(Cancelled::Which(choices.take(MAX_CHOICES).collect()))
    }

    /// Deletes the reminder `id`; whether it was there.
    pub fn remove(&self, id: i64) -> Result<bool, Error> {
        Ok(self
            .conn()
            .execute("DELETE FROM reminders WHERE id = ?1", [id])?
            > 0)
    }

    /// Brings the reminder `id` back at `until`; whether it is still there. A repeat keeps its
    /// own times and gets a copy for this once.
    pub fn snooze(&self, id: i64, until: i64, now: i64) -> Result<bool, Error> {
        check_moment(until, now)?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let Some((repeats, open)) = tx
            .query_row(
                "SELECT repeat IS NOT NULL, done IS NULL FROM reminders WHERE id = ?1",
                [id],
                |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()?
        else {
            return Ok(false);
        };
        if repeats || !open {
            check_room(&tx)?;
        }
        if repeats {
            tx.execute(
                "INSERT INTO reminders(text, moment, created) \
                 SELECT text, ?1, ?2 FROM reminders WHERE id = ?3",
                params![until, now, id],
            )?;
        } else {
            tx.execute(
                "UPDATE reminders SET moment = ?1, done = NULL WHERE id = ?2",
                params![until, id],
            )?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Deletes every reminder and wipes the freed pages.
    pub fn delete_all(&self) -> Result<(), Error> {
        self.conn().execute_batch(
            "DELETE FROM reminders; \
             PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
        )?;
        Ok(())
    }
}

fn check_moment(moment: i64, now: i64) -> Result<(), Error> {
    if moment > now && moment - now <= MAX_AHEAD {
        Ok(())
    } else {
        Err(Error::Moment)
    }
}

fn check_room(conn: &Connection) -> Result<(), Error> {
    let open: i64 = conn.query_row(
        "SELECT count(*) FROM reminders WHERE done IS NULL",
        [],
        |row| row.get(0),
    )?;
    if open < MAX_OPEN as i64 {
        Ok(())
    } else {
        Err(Error::Full)
    }
}

/// The reminders that fit `filter`, soonest first.
fn select(conn: &Connection, filter: &str, value: i64) -> Result<Vec<Reminder>, Error> {
    let sql = format!("SELECT {COLUMNS} FROM reminders WHERE {filter} ORDER BY moment, id");
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map([value], reminder)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A rule that cannot be read makes a reminder for one time, so it is still heard.
fn reminder(row: &Row<'_>) -> rusqlite::Result<Reminder> {
    let rule: Option<String> = row.get(3)?;
    Ok(Reminder {
        id: row.get(0)?,
        text: row.get(1)?,
        moment: row.get(2)?,
        repeat: rule
            .and_then(|r| serde_json::from_str::<Repeat>(&r).ok())
            .filter(Repeat::valid),
        created: row.get(4)?,
    })
}

/// Words of a request to cancel that say nothing about which one.
const NOISE: &[&str] = &[
    "hatırlat",
    "hatırlatma",
    "hatırlatmayı",
    "hatırlatmasını",
    "hatırlatmamı",
    "hatırlatıcı",
    "hatırlatıcıyı",
    "hatırlatıcısını",
    "hatırlatıcımı",
    "alarm",
    "alarmı",
    "alarmını",
    "alarmımı",
    "iptal",
    "et",
    "eder",
    "edersin",
    "edelim",
    "sil",
    "siler",
    "silsene",
    "kaldır",
    "kaldırır",
    "vazgeç",
    "vazgeçtim",
    "unut",
    "saat",
    "gün",
    "günü",
    "günkü",
    "olan",
    "var",
    "lütfen",
    "bana",
    "benim",
    "mısın",
    "misin",
    "artık",
    "şu",
    "bu",
    "için",
];

/// The words of `text` that say which reminder is meant, folded.
fn search_words(text: &str) -> Vec<String> {
    nyx_intent::normalize(text)
        .split_whitespace()
        .filter(|word| !NOISE.contains(word))
        .take(16)
        .map(nyx_intent::fold)
        .collect()
}

/// What a reminder can be named by: its text and how its time is said.
fn own_words(reminder: &Reminder, now: i64, zone: &Zone) -> Vec<String> {
    let mut said = format!(
        "{} {}",
        reminder.text,
        speak::when(reminder.moment, now, zone)
    );
    if let Some(repeat) = &reminder.repeat {
        said.push(' ');
        said.push_str(&speak::every(repeat));
    }
    let (hour, ..) = zone.wall(reminder.moment).clock();
    let part = match hour {
        5..12 => "sabah",
        12..17 => "öğlen",
        17..22 => "akşam",
        _ => "gece",
    };
    // "akşam 7'deki" is the one at 19:00.
    said.push_str(&format!(" {part} {}", hour % 12));
    nyx_intent::fold(&said)
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    No,
    /// A short word starts the other ("iç", "içmeyi"), which may be chance ("su", "sucuk").
    Maybe,
    Sure,
}

/// How well the spoken `word` fits one of `own`, whatever their endings. Numbers fit whole.
/// shortcut: a common start, not a stem, so "kira" fits "kiraz"; use a real stemmer if the
/// wrong one is ever cancelled.
fn fit(word: &str, own: &[String]) -> Fit {
    let digits = |w: &str| {
        let n = w.bytes().take_while(u8::is_ascii_digit).count();
        w[..n].trim_start_matches('0').to_owned()
    };
    if word.starts_with(|c: char| c.is_ascii_digit()) {
        let number = digits(word);
        let there = own
            .iter()
            .any(|o| o.starts_with(|c: char| c.is_ascii_digit()) && digits(o) == number);
        return if there { Fit::Sure } else { Fit::No };
    }
    // "cumartesi" is not "cuma" with an ending, nor "pazartesi" "pazar".
    let long_day = |w: &str| w.starts_with("cumartesi") || w.starts_with("pazartesi");
    own.iter()
        .map(|own| {
            let common = word
                .bytes()
                .zip(own.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            let short = word.len().min(own.len());
            if long_day(word) != long_day(own) {
                Fit::No
            } else if word == own
                || (common >= 4 && (common + 1 >= short || common * 4 >= short * 3))
            {
                Fit::Sure
            } else if common == short && short >= 2 {
                Fit::Maybe
            } else {
                Fit::No
            }
        })
        .max_by_key(|fit| *fit as u8)
        .unwrap_or(Fit::No)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        repeat::Every,
        time::{
            Wall,
            tests::{berlin, istanbul, wall},
        },
    };

    fn agenda() -> Agenda {
        Agenda::open_in_memory().expect("in-memory database")
    }

    fn daily(hour: u8) -> Option<Repeat> {
        Some(Repeat {
            every: Every::DAY,
            hour,
            minute: 0,
        })
    }

    fn texts(found: &[Due]) -> Vec<(&str, bool)> {
        found
            .iter()
            .map(|d| (d.reminder.text.as_str(), d.missed))
            .collect()
    }

    /// Tuesday, 22 December 2026, 15:00, moved by days and set to an hour.
    fn at(zone: &Zone, days: i64, hour: i64, minute: i64) -> i64 {
        zone.utc(Wall(wall(2026, 12, 22, hour, minute).0 + days * DAY))
    }

    #[test]
    fn each_reminder_comes_once_and_late_ones_are_missed() {
        let (a, z) = (agenda(), istanbul());
        let now = at(&z, 0, 15, 0);
        a.add("çay", now + 60, None, now).unwrap();
        a.add("fırın", now + 30, None, now).unwrap();
        a.add("dişçi", now + 3600, None, now).unwrap();
        assert_eq!(a.next().unwrap(), Some(now + 30));
        assert!(a.due(now + 29, &z).unwrap().is_empty());
        let due = a.due(now + 60, &z).unwrap();
        assert_eq!(texts(&due), [("fırın", false), ("çay", false)]);
        assert!(a.due(now + 60, &z).unwrap().is_empty());
        // The computer was off for a day.
        let due = a.due(now + DAY, &z).unwrap();
        assert_eq!(texts(&due), [("dişçi", true)]);
        assert_eq!(due[0].reminder.moment, now + 3600);
        assert!(a.due(now + 2 * DAY, &z).unwrap().is_empty());
        assert_eq!(a.next().unwrap(), None);
    }

    #[test]
    fn a_repeat_moves_on_without_replaying_what_it_missed() {
        let (a, z) = (agenda(), istanbul());
        let now = at(&z, 0, 7, 0);
        a.add("su iç", at(&z, 0, 8, 0), daily(8), now).unwrap();
        assert_eq!(
            texts(&a.due(at(&z, 0, 8, 0), &z).unwrap()),
            [("su iç", false)]
        );
        assert_eq!(a.next().unwrap(), Some(at(&z, 1, 8, 0)));
        // Three days off, back on at noon: once, as missed.
        assert_eq!(
            texts(&a.due(at(&z, 4, 12, 0), &z).unwrap()),
            [("su iç", true)]
        );
        assert!(a.due(at(&z, 4, 12, 1), &z).unwrap().is_empty());
        assert_eq!(a.next().unwrap(), Some(at(&z, 5, 8, 0)));
        // Off again, back on right when it comes: that one is on time.
        let due = a.due(at(&z, 7, 8, 1), &z).unwrap();
        assert_eq!(texts(&due), [("su iç", false)]);
        assert_eq!(due[0].reminder.moment, at(&z, 7, 8, 0));
    }

    #[test]
    fn a_repeat_keeps_its_hour_over_a_daylight_saving_change() {
        let (a, z) = (agenda(), berlin());
        let first = z.utc(wall(2027, 3, 27, 8, 0));
        a.add("su iç", first, daily(8), first - 60).unwrap();
        assert_eq!(a.due(first, &z).unwrap().len(), 1);
        assert_eq!(a.next().unwrap(), Some(z.utc(wall(2027, 3, 28, 8, 0))));
        assert_eq!(a.next().unwrap(), Some(first + 23 * 3600));
    }

    #[test]
    fn the_clock_set_back_repeats_nothing_but_does_not_silence_a_repeat() {
        let (a, z) = (agenda(), istanbul());
        let now = at(&z, 0, 7, 0);
        a.add("su iç", at(&z, 0, 8, 0), daily(8), now).unwrap();
        a.add("çay", at(&z, 0, 8, 0), None, now).unwrap();
        assert_eq!(a.due(at(&z, 0, 8, 0), &z).unwrap().len(), 2);
        // An hour back is a correction.
        assert!(a.due(at(&z, 0, 7, 0), &z).unwrap().is_empty());
        assert!(a.due(at(&z, 0, 8, 0), &z).unwrap().is_empty());
        // Ten days back, the repeat comes the next morning, the other not again.
        assert!(a.due(at(&z, -10, 12, 0), &z).unwrap().is_empty());
        assert_eq!(a.next().unwrap(), Some(at(&z, -9, 8, 0)));
        assert_eq!(
            texts(&a.due(at(&z, -9, 8, 0), &z).unwrap()),
            [("su iç", false)]
        );
    }

    #[test]
    fn the_file_survives_a_restart_and_delete_all_leaves_no_trace() {
        let z = istanbul();
        let dir = std::env::temp_dir().join(format!("nyx-agenda-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agenda.db");
        let now = at(&z, 0, 15, 0);
        let a = Agenda::open(&path).unwrap();
        a.add("Zeytinburnu gezisi", now + 60, None, now).unwrap();
        a.add("ilaç", now + 120, daily(9), now).unwrap();
        drop(a);
        let a = Agenda::open(&path).unwrap();
        assert_eq!(
            texts(&a.due(now + 60, &z).unwrap()),
            [("Zeytinburnu gezisi", false)]
        );
        drop(a);
        let a = Agenda::open(&path).unwrap();
        assert!(a.due(now + 61, &z).unwrap().is_empty());
        let left = a.upcoming(now, now + 600, 10, &z).unwrap();
        assert_eq!((left.len(), left[0].repeat), (1, daily(9)));
        a.delete_all().unwrap();
        assert_eq!(a.next().unwrap(), None);
        for entry in std::fs::read_dir(&dir).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            assert!(!bytes.windows(10).any(|w| w == b"Zeytinburn"));
        }
        a.add("yeni", now + 60, None, now).unwrap();
        drop(a);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_is_added_is_checked() {
        let (a, z) = (agenda(), istanbul());
        let now = at(&z, 0, 15, 0);
        let bad = |every, hour| {
            Some(Repeat {
                every,
                hour,
                minute: 0,
            })
        };
        assert!(matches!(
            a.add(" \n\0 ", now + 1, None, now),
            Err(Error::Empty)
        ));
        let long = "ç".repeat(MAX_TEXT + 1);
        assert!(matches!(
            a.add(&long, now + 1, None, now),
            Err(Error::TooLong)
        ));
        assert!(a.add(&long[2..], now + 1, None, now).is_ok());
        for moment in [now, now - 1, 0, i64::MIN / 4, now + MAX_AHEAD + 1] {
            assert!(matches!(a.add("x", moment, None, now), Err(Error::Moment)));
        }
        for rule in [
            bad(Every::Days(0), 8),
            bad(Every::Month(40), 8),
            bad(Every::DAY, 24),
        ] {
            assert!(matches!(a.add("x", now + 1, rule, now), Err(Error::Rule)));
        }
        // The same one twice is one, on one line; another time is another one.
        let id = a.add("su\n iç\t", now + 60, None, now).unwrap();
        assert_eq!(a.add("su iç", now + 60, None, now).unwrap(), id);
        assert_ne!(a.add("su iç", now + 61, None, now).unwrap(), id);
        assert_ne!(a.add("su iç", now + 60, daily(8), now).unwrap(), id);
        assert_eq!(a.upcoming(now, now + 100, 50, &z).unwrap().len(), 4);
    }

    #[test]
    fn the_store_is_bounded() {
        let (a, z) = (agenda(), istanbul());
        let now = at(&z, 0, 15, 0);
        for i in 0..MAX_OPEN as i64 {
            a.add(&format!("iş {i}"), now + 1 + i, None, now).unwrap();
        }
        assert!(matches!(
            a.add("bir daha", now + 1, None, now),
            Err(Error::Full)
        ));
        assert_eq!(
            a.upcoming(now, now + DAY, 9999, &z).unwrap().len(),
            MAX_LIST
        );
        assert_eq!(a.due(now + DAY, &z).unwrap().len(), MAX_OPEN);
        let rows: i64 = a
            .conn()
            .query_row("SELECT count(*) FROM reminders", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, MAX_DONE);
        assert!(a.add("bir daha", now + 2 * DAY, None, now + DAY).is_ok());
    }

    #[test]
    fn upcoming_gives_a_repeat_at_its_moment_in_the_range() {
        let (a, z) = (agenda(), istanbul());
        let now = at(&z, 0, 15, 0);
        a.add("su iç", at(&z, 0, 20, 0), daily(20), now).unwrap();
        a.add("dişçi", at(&z, 1, 14, 30), None, now).unwrap();
        a.add("toplantı", at(&z, 3, 10, 0), None, now).unwrap();
        let list = |from, to, limit| -> Vec<(String, i64)> {
            let found = a.upcoming(from, to, limit, &z).unwrap();
            found.into_iter().map(|r| (r.text, r.moment)).collect()
        };
        let own = |text: &str, moment| (text.to_owned(), moment);
        assert_eq!(
            list(now, at(&z, 1, 0, 0), 10),
            [own("su iç", at(&z, 0, 20, 0))]
        );
        assert_eq!(
            list(at(&z, 1, 0, 0), at(&z, 2, 0, 0), 10),
            [
                own("dişçi", at(&z, 1, 14, 30)),
                own("su iç", at(&z, 1, 20, 0))
            ]
        );
        assert_eq!(list(now, at(&z, 7, 0, 0), 10).len(), 3);
        assert_eq!(list(now, at(&z, 7, 0, 0), 1).len(), 1);
        assert!(list(at(&z, 7, 0, 0), now, 10).is_empty());
    }

    #[test]
    fn spoken_words_cancel_one_or_offer_some() {
        let z = istanbul();
        let now = at(&z, 0, 9, 0);
        let filled = || {
            let a = agenda();
            a.add("toplantıyı", at(&z, 1, 10, 0), None, now).unwrap();
            a.add("proje toplantısı", at(&z, 3, 14, 0), None, now)
                .unwrap();
            a.add("ilacımı", at(&z, 0, 19, 0), daily(19), now).unwrap();
            a.add("su iç", at(&z, 0, 11, 0), daily(11), now).unwrap();
            a.add("dişçi", at(&z, 0, 16, 30), None, now).unwrap();
            a
        };
        for (said, gone) in [
            ("yarınki toplantıyı iptal et", "toplantıyı"),
            ("proje toplantısını sil", "proje toplantısı"),
            ("cuma günkü toplantıyı iptal et", "proje toplantısı"),
            ("14'teki toplantıyı iptal et", "proje toplantısı"),
            ("ilaç hatırlatıcısını iptal et", "ilacımı"),
            ("İLAÇ HATIRLATMASINI KALDIR", "ilacımı"),
            ("akşam 7'deki hatırlatmayı iptal et", "ilacımı"),
            ("su içmeyi iptal et", "su iç"),
            ("dişçiyi iptal et lütfen", "dişçi"),
        ] {
            match filled().cancel(said, now, &z).unwrap() {
                Cancelled::One(found) => assert_eq!(found.text, gone, "{said:?}"),
                other => panic!("{said:?}: {other:?}"),
            }
        }
        let a = filled();
        let which = |said: &str| match a.cancel(said, now, &z).unwrap() {
            Cancelled::Which(found) => found.into_iter().map(|r| r.text).collect(),
            Cancelled::Nothing => Vec::new(),
            Cancelled::One(found) => panic!("{said:?} cancelled {found:?}"),
        };
        assert_eq!(
            which("toplantıyı iptal et"),
            ["toplantıyı", "proje toplantısı"]
        );
        // One word is not there, so it is asked about.
        assert_eq!(
            which("cumartesi günkü toplantıyı iptal et"),
            ["toplantıyı", "proje toplantısı"]
        );
        assert_eq!(which("cumartesi günkü dişçiyi iptal et"), ["dişçi"]);
        assert_eq!(which("sucuğu iptal et"), ["su iç"]);
        assert_eq!(
            which("hatırlatıcıyı iptal et"),
            ["su iç", "dişçi", "ilacımı"]
        );
        assert!(which("berberi iptal et").is_empty());
        assert_eq!(a.upcoming(now, now + 7 * DAY, 50, &z).unwrap().len(), 5);
        // The chosen one.
        let id = a.upcoming(now, now + 7 * DAY, 50, &z).unwrap()[0].id;
        assert!(a.remove(id).unwrap());
        assert!(!a.remove(id).unwrap());
        assert_eq!(
            agenda().cancel("toplantı", now, &z).unwrap(),
            Cancelled::Nothing
        );
    }

    #[test]
    fn snooze_brings_it_back_and_leaves_a_repeat_alone() {
        let (a, z) = (agenda(), istanbul());
        let now = at(&z, 0, 8, 0);
        let tea = a.add("çay", now, None, now - 60).unwrap();
        let water = a.add("su iç", now, daily(8), now - 60).unwrap();
        assert_eq!(a.due(now, &z).unwrap().len(), 2);
        assert!(a.snooze(tea, now + 600, now).unwrap());
        assert!(a.snooze(water, now + 600, now).unwrap());
        assert!(!a.snooze(999, now + 600, now).unwrap());
        assert!(matches!(a.snooze(tea, now, now), Err(Error::Moment)));
        assert!(a.due(now + 599, &z).unwrap().is_empty());
        assert_eq!(
            texts(&a.due(now + 600, &z).unwrap()),
            [("çay", false), ("su iç", false)]
        );
        assert_eq!(a.next().unwrap(), Some(at(&z, 1, 8, 0)));
        // A deleted id is never given to another reminder.
        a.remove(tea).unwrap();
        a.delete_all().unwrap();
        let new = a.add("yeni", now + 60, None, now).unwrap();
        assert!(new > water.max(tea));
    }

    #[test]
    fn a_rule_that_cannot_be_read_still_comes_once() {
        let (a, z) = (agenda(), istanbul());
        let now = at(&z, 0, 8, 0);
        a.add("su iç", now + 60, daily(8), now).unwrap();
        for rule in ["{", "{\"every\":{\"Days\":0},\"hour\":8,\"minute\":0}", ""] {
            a.conn()
                .execute("UPDATE reminders SET repeat = ?1, done = NULL", [rule])
                .unwrap();
            assert_eq!(texts(&a.due(now + 60, &z).unwrap()), [("su iç", false)]);
            assert!(a.due(now + 61, &z).unwrap().is_empty());
        }
    }
}
