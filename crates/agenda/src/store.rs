//! The reminders, in one SQLite file on this computer. All SQL takes its values as parameters.
//! Finished reminders are kept only as far as a snooze may still want them.

use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicI64, Ordering},
    },
};

use rusqlite::{Connection, ErrorCode, OptionalExtension, Row, TransactionBehavior, params};

use crate::{
    phrase::{MONTHS, WEEKDAYS, case, is_form},
    repeat::{Every, Repeat},
    speak,
    time::{DAY, Wall, Zone},
};

/// The longest text of a reminder, in characters.
pub const MAX_TEXT: usize = 200;
/// The most reminders that wait at once.
pub const MAX_OPEN: usize = 500;
/// The most finished ones kept.
const MAX_DONE: i64 = 50;
/// The most reminders one list gives, whatever is asked.
const MAX_LIST: usize = 50;
/// The most rows read at once, whatever a tampered file holds. Far above [`MAX_OPEN`].
const MAX_ROWS: usize = 2 * MAX_OPEN;
/// The most broken files kept beside the store.
const MAX_ASIDE: u32 = 20;
/// The most reminders [`Agenda::cancel`] offers to choose from.
const MAX_CHOICES: usize = 3;
/// A reminder this many seconds late was missed: the computer was off or asleep.
const GRACE: i64 = 5 * 60;
/// A smaller step back of the clock is a correction and must not repeat a reminder.
const CLOCK_RESET: i64 = 2 * 3600;
/// The furthest moment taken, in seconds from now.
const MAX_AHEAD: i64 = 3660 * DAY;

/// One kept reminder. `text` is the user's own words, one line of at most [`MAX_TEXT`]
/// characters; `moment` is when it comes next, in Unix seconds.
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
    /// Give this to [`Agenda::told`] once the user has been told.
    pub alert: i64,
    pub reminder: Reminder,
    /// It came while nobody could hear it.
    pub missed: bool,
}

/// Something to do with no time: listed and ticked off, never alerted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Todo {
    pub id: i64,
    pub text: String,
    pub created: i64,
}

/// What [`Agenda::cancel`] or [`Agenda::tick`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cancelled<T = Reminder> {
    /// The one that was meant; it is gone.
    One(T),
    /// The likeliest ones; nothing is gone. Ask, then [`Agenda::remove`] or
    /// [`Agenda::remove_todo`].
    Which(Vec<T>),
    Nothing,
}

/// Why nothing was done. Say so; never confirm a reminder after one of these.
#[derive(Debug)]
pub enum Error {
    Empty,
    TooLong,
    /// The moment is over, or too far away.
    Moment,
    /// The repeat rule names no day or time.
    Rule,
    Full,
    /// The file could not be read or written: a full disk, no permission, a lock.
    Db(rusqlite::Error),
    /// A broken store could not be moved aside; it is as it was.
    Aside(std::io::Error),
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
            Error::Aside(e) => write!(f, "broken database not moved aside: {e}"),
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
/// `again` counts how often the telling of an alert began.
/// AUTOINCREMENT, so that the id of a deleted reminder never names a new one.
const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = FULL;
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
CREATE TABLE IF NOT EXISTS alerts(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    reminder INTEGER NOT NULL,
    text TEXT NOT NULL,
    moment INTEGER NOT NULL,
    repeat TEXT,
    created INTEGER NOT NULL,
    again INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS todos(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    text TEXT NOT NULL,
    created INTEGER NOT NULL
);
";

const COLUMNS: &str = "id, text, moment, repeat, created";

/// One connection behind a mutex; every call is one short transaction.
pub struct Agenda {
    conn: Mutex<Connection>,
    /// The last alert of earlier runs, until those still not told were given again.
    earlier: AtomicI64,
}

impl Agenda {
    /// Opens or creates the database at `path`; its folder must exist. A file that is damaged or
    /// no database is renamed (never deleted), a new one is started, and where the old one went
    /// is returned: tell the user that their reminders are in that file and not loaded. Any other
    /// failure is an error and leaves the file alone. Blocks, so not on the UI thread.
    pub fn open(path: &Path) -> Result<(Self, Option<PathBuf>), Error> {
        let broken = match Connection::open(path).and_then(check) {
            Ok(conn) => return Ok((Self::init(conn)?, None)),
            Err(e) => e,
        };
        if !matches!(
            broken.sqlite_error_code(),
            Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
        ) {
            return Err(broken.into());
        }
        let aside = set_aside(path).map_err(Error::Aside)?;
        Ok((Self::init(Connection::open(path)?)?, Some(aside)))
    }

    /// A store that is gone with the process, for tests.
    pub fn open_in_memory() -> Result<Self, Error> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self, Error> {
        conn.execute_batch(SCHEMA)?;
        // Every transaction here writes; taking the lock at its start keeps a second handle from
        // adding the same one between the look and the insert.
        conn.set_transaction_behavior(TransactionBehavior::Immediate);
        // Twice the telling began and never ended, as when it is what crashes: never a third time.
        conn.execute("DELETE FROM alerts WHERE again > 1", [])?;
        let earlier: i64 =
            conn.query_row("SELECT coalesce(max(id), 0) FROM alerts", [], |r| r.get(0))?;
        Ok(Self {
            earlier: earlier.into(),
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
        let text = clean(text)?;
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

    /// The reminders whose moment has come, soonest first. A call while running never gives one
    /// twice. [`Agenda::telling`], tell the user, then [`Agenda::told`]: what an earlier run was
    /// given and never confirmed comes again, as missed, at the first call. A repeat moves on to its next
    /// moment after `now`, however many it missed. One `Agenda` per running program.
    /// A repeat keeps its wall-clock time when the computer changes its zone, so call with the
    /// zone of the moment.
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
        rearm(&tx, zone)?;
        let mut due = Vec::new();
        for (alert, reminder) in unheard(&tx, self.earlier.load(Ordering::Relaxed))? {
            due.push(Due {
                alert,
                reminder,
                missed: true,
            });
        }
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
            let rule = reminder.repeat.and_then(|r| serde_json::to_string(&r).ok());
            tx.execute(
                "INSERT INTO alerts(reminder, text, moment, repeat, created) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    reminder.id,
                    reminder.text,
                    reminder.moment,
                    rule,
                    reminder.created
                ],
            )?;
            due.push(Due {
                alert: tx.last_insert_rowid(),
                missed: now.saturating_sub(reminder.moment) > GRACE,
                reminder,
            });
        }
        due.sort_by_key(|d| (d.reminder.moment, d.reminder.id));
        if !due.is_empty() {
            tx.execute(
                "DELETE FROM reminders WHERE done IS NOT NULL AND id NOT IN \
                 (SELECT id FROM reminders WHERE done IS NOT NULL ORDER BY done DESC, id DESC LIMIT ?1)",
                [MAX_DONE],
            )?;
            // A caller that never confirms must not grow the file.
            tx.execute(
                "DELETE FROM alerts WHERE id NOT IN \
                 (SELECT id FROM alerts ORDER BY id DESC LIMIT ?1)",
                [MAX_OPEN as i64],
            )?;
        }
        tx.commit()?;
        // Still under the lock, so a second call cannot give them as well.
        self.earlier.store(0, Ordering::Relaxed);
        Ok(due)
    }

    /// The telling of [`Due::alert`] begins. One that began twice and was never
    /// [told](Agenda::told) does not come at a third start; one that only waited always does.
    pub fn telling(&self, alert: i64) -> Result<(), Error> {
        self.conn()
            .execute("UPDATE alerts SET again = again + 1 WHERE id = ?1", [alert])?;
        Ok(())
    }

    /// The telling of [`Due::alert`] ended unheard, so it does not count: it is only held on.
    pub fn untold(&self, alert: i64) -> Result<(), Error> {
        self.conn().execute(
            "UPDATE alerts SET again = max(again - 1, 0) WHERE id = ?1",
            [alert],
        )?;
        Ok(())
    }

    /// The user has heard [`Due::alert`]; whether it was still waiting for that.
    pub fn told(&self, alert: i64) -> Result<bool, Error> {
        Ok(self
            .conn()
            .execute("DELETE FROM alerts WHERE id = ?1", [alert])?
            > 0)
    }

    /// When the next reminder comes, for whoever waits for it; a past moment when one is to be
    /// given again.
    pub fn next(&self) -> Result<Option<i64>, Error> {
        Ok(self.conn().query_row(
            "SELECT min(moment) FROM \
             (SELECT moment FROM reminders WHERE done IS NULL UNION ALL \
              SELECT moment FROM alerts WHERE id <= ?1)",
            [self.earlier.load(Ordering::Relaxed)],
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
                && let Some(next) = reminder
                    .repeat
                    .and_then(|r| r.next(from.saturating_sub(1), zone))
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
    /// that fit best are returned to ask about, and so is a repeat of which only one day was named.
    pub fn cancel(&self, words: &str, now: i64, zone: &Zone) -> Result<Cancelled, Error> {
        let asked = search_words(words);
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let all = select(&tx, "done IS NULL AND moment > ?1", i64::MIN)?
            .into_iter()
            .map(|reminder| (own_words(&reminder, now, zone), reminder))
            .collect();
        let mut picked = pick(&asked, all);
        if let Cancelled::One(reminder) = &picked
            && let Some(repeat) = reminder.repeat
            && (one_time(words) || asked.iter().any(|word| one_day(word, repeat.every)))
        {
            picked = Cancelled::Which(vec![reminder.clone()]);
        }
        if let Cancelled::One(reminder) = &picked {
            delete(&tx, reminder.id)?;
            tx.commit()?;
        }
        Ok(picked)
    }

    /// Puts `text` on the to-do list and returns its id; the same one again, in whatever case, is
    /// the one already there. At most [`MAX_OPEN`] wait.
    pub fn add_todo(&self, text: &str, now: i64) -> Result<i64, Error> {
        let text = clean(text)?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let same = same_text(&text);
        if let Some(todo) = todo_rows(&tx)?.iter().find(|t| same_text(&t.text) == same) {
            return Ok(todo.id);
        }
        let held: i64 = tx.query_row("SELECT count(*) FROM todos", [], |r| r.get(0))?;
        if held >= MAX_OPEN as i64 {
            return Err(Error::Full);
        }
        tx.execute(
            "INSERT INTO todos(text, created) VALUES (?1, ?2)",
            params![text, now],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    /// The to-do list, oldest first.
    pub fn todos(&self) -> Result<Vec<Todo>, Error> {
        todo_rows(&self.conn())
    }

    /// Ticks off the to-do the spoken `words` mean, by the rules of [`Agenda::cancel`]. When the
    /// sentence `listed` no list it may be mere talk, so only words that say the whole to-do tick
    /// it off, and those that say a part of it or more are asked about.
    pub fn tick(&self, words: &str, listed: bool) -> Result<Cancelled<Todo>, Error> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let all = todo_rows(&tx)?
            .into_iter()
            .map(|todo| (search_words(&todo.text), todo))
            .collect();
        let asked = search_words(words);
        let picked = if listed {
            pick(&asked, all)
        } else {
            pick_whole(&asked, all)
        };
        if let Cancelled::One(todo) = &picked {
            tx.execute("DELETE FROM todos WHERE id = ?1", [todo.id])?;
            tx.commit()?;
        }
        Ok(picked)
    }

    /// Deletes the to-do `id`; whether it was there.
    pub fn remove_todo(&self, id: i64) -> Result<bool, Error> {
        Ok(self
            .conn()
            .execute("DELETE FROM todos WHERE id = ?1", [id])?
            > 0)
    }

    /// Deletes the reminder `id`; whether it was there.
    pub fn remove(&self, id: i64) -> Result<bool, Error> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let there = delete(&tx, id)?;
        tx.commit()?;
        Ok(there)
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
        // Whoever asks for it again has heard it.
        tx.execute("DELETE FROM alerts WHERE reminder = ?1", [id])?;
        if repeats || !open {
            check_room(&tx)?;
        }
        if repeats {
            // Asked twice, there is still one copy.
            tx.execute(
                "INSERT INTO reminders(text, moment, created) \
                 SELECT text, ?1, ?2 FROM reminders AS r WHERE id = ?3 AND NOT EXISTS \
                 (SELECT 1 FROM reminders WHERE done IS NULL AND repeat IS NULL \
                  AND moment = ?1 AND text = r.text)",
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

    /// Deletes every reminder and to-do and wipes the freed pages.
    pub fn delete_all(&self) -> Result<(), Error> {
        self.conn().execute_batch(
            "DELETE FROM reminders; DELETE FROM alerts; DELETE FROM todos; \
             PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
        )?;
        Ok(())
    }
}

/// One line of at most [`MAX_TEXT`] characters; an error when nothing or too much is left.
fn clean(text: &str) -> Result<String, Error> {
    let text = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        Err(Error::Empty)
    } else if text.chars().count() > MAX_TEXT {
        Err(Error::TooLong)
    } else {
        Ok(text)
    }
}

/// `text` for a look whether another one says the same: Turkish small letters and no end mark. The
/// letters themselves stay, as "odunu al" and "ödünü al" are two things.
pub fn same_text(text: &str) -> String {
    let small = text.replace('I', "ı").replace('İ', "i").to_lowercase();
    small.trim_end_matches(['.', '!', '…', ' ']).to_owned()
}

fn todo_rows(conn: &Connection) -> Result<Vec<Todo>, Error> {
    let sql = format!(
        "SELECT id, text, created FROM todos WHERE typeof(text) = 'text' ORDER BY id LIMIT {MAX_ROWS}"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map([], |row| {
        let text: String = row.get(1)?;
        Ok(Todo {
            id: row.get(0)?,
            text: text.chars().take(MAX_TEXT).collect(),
            created: row.get(2).unwrap_or_default(),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Which of `all`, each with the words it can be named by, the `asked` words mean.
fn pick<T: Clone>(asked: &[String], all: Vec<(Vec<String>, T)>) -> Cancelled<T> {
    let mut found: Vec<(usize, bool, T)> = all
        .into_iter()
        .map(|(own, item)| {
            let fits: Vec<Fit> = asked.iter().map(|word| fit(word, &own)).collect();
            let hits = fits.iter().filter(|f| **f != Fit::No).count();
            let sure = hits > 0 && fits.iter().all(|f| *f == Fit::Sure);
            (hits, sure, item)
        })
        .collect();
    if found.iter().any(|(_, sure, _)| *sure) {
        found.retain(|(_, sure, _)| *sure);
        if let [(_, _, one)] = found.as_slice() {
            return Cancelled::One(one.clone());
        }
    }
    let best = found.iter().map(|(hits, ..)| *hits).max().unwrap_or(0);
    // "hatırlatıcıyı iptal et" names none, so any may be meant.
    found.retain(|(hits, ..)| *hits == best && (best > 0 || asked.is_empty()));
    if found.is_empty() {
        return Cancelled::Nothing;
    }
    let choices = found.into_iter().map(|(_, _, item)| item);
    Cancelled::Which(choices.take(MAX_CHOICES).collect())
}

/// The same when `asked` may be no request at all: the one whose words are just these, or those
/// that hold all of them, or that they hold.
fn pick_whole<T: Clone>(asked: &[String], all: Vec<(Vec<String>, T)>) -> Cancelled<T> {
    let within = |words: &[String], of: &[String]| {
        !words.is_empty() && words.iter().all(|word| fit(word, of) == Fit::Sure)
    };
    let mut found: Vec<(bool, T)> = all
        .into_iter()
        .filter_map(|(own, item)| {
            let (part, whole) = (within(asked, &own), within(&own, asked));
            (part || whole).then_some((part && whole, item))
        })
        .collect();
    if found.iter().any(|(same, _)| *same) {
        found.retain(|(same, _)| *same);
        if let [(_, one)] = found.as_slice() {
            return Cancelled::One(one.clone());
        }
    }
    if found.is_empty() {
        return Cancelled::Nothing;
    }
    let choices = found.into_iter().map(|(_, item)| item);
    Cancelled::Which(choices.take(MAX_CHOICES).collect())
}

/// Deletes a reminder and what waits to be told of it; whether it was there.
fn delete(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    conn.execute("DELETE FROM alerts WHERE reminder = ?1", [id])?;
    Ok(conn.execute("DELETE FROM reminders WHERE id = ?1", [id])? > 0)
}

/// The alerts up to `earlier` that nobody confirmed.
fn unheard(conn: &Connection, earlier: i64) -> Result<Vec<(i64, Reminder)>, Error> {
    let sql = format!(
        "SELECT reminder, text, moment, repeat, created, id FROM alerts \
         WHERE id <= ?1 AND typeof(text) = 'text' AND typeof(moment) = 'integer' \
         ORDER BY moment, id LIMIT {MAX_ROWS}"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map([earlier], |row| Ok((row.get(5)?, reminder(row)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Reads the whole file once; a damaged one is an error here and not at some later reminder.
fn check(conn: Connection) -> rusqlite::Result<Connection> {
    let answer: String = conn.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if answer == "ok" {
        Ok(conn)
    } else {
        let corrupt = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT);
        Err(rusqlite::Error::SqliteFailure(corrupt, Some(answer)))
    }
}

/// Renames the database and its journals to the first free `.broken-N` name.
fn set_aside(path: &Path) -> std::io::Result<PathBuf> {
    let with = |base: &Path, end: &str| {
        let mut name = OsString::from(base);
        name.push(end);
        PathBuf::from(name)
    };
    let aside = (1..=MAX_ASIDE)
        .map(|n| with(path, &format!(".broken-{n}")))
        .find(|p| !p.exists())
        .ok_or_else(|| std::io::Error::other("too many broken files kept"))?;
    fs::rename(path, &aside)?;
    // A journal left behind would be played into the new database.
    for end in ["-wal", "-shm", "-journal"] {
        let journal = with(path, end);
        if journal.exists() {
            fs::rename(journal, with(&aside, end))?;
        }
    }
    Ok(aside)
}

/// Moves each repeat whose moment is not one of its times in `zone`, as after a change of the
/// zone, to the time nearest to it, never one on a day it has already come.
/// shortcut: nearest within 12 hours; a move over more of the globe may shift it by a day once.
fn rearm(conn: &Connection, zone: &Zone) -> Result<(), Error> {
    for reminder in select(conn, "done IS NULL AND repeat IS NOT ?1", 0)? {
        let Some(rule) = reminder.repeat else {
            continue;
        };
        let secs = i64::from(rule.hour) * 3600 + i64::from(rule.minute) * 60;
        let day = zone.wall(reminder.moment).day();
        if zone.utc(Wall::on(day, secs)) == reminder.moment {
            continue;
        }
        let fired: Option<i64> = conn.query_row(
            "SELECT fired FROM reminders WHERE id = ?1",
            [reminder.id],
            |row| row.get(0),
        )?;
        let mut after = reminder.moment.saturating_sub(DAY / 2);
        if let Some(fired) = fired {
            let next_day = zone.utc(Wall::on(zone.wall(fired).day() + 1, 0));
            after = after.max(next_day - 1);
        }
        if let Some(next) = rule.next(after, zone) {
            conn.execute(
                "UPDATE reminders SET moment = ?1 WHERE id = ?2",
                params![next, reminder.id],
            )?;
        }
    }
    Ok(())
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
    // A row someone wrote by hand with another type must not silence all the others.
    let sql = format!(
        "SELECT {COLUMNS} FROM reminders WHERE {filter} AND typeof(text) = 'text' \
         AND typeof(moment) = 'integer' ORDER BY moment, id LIMIT {MAX_ROWS}"
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map([value], reminder)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A rule that cannot be read makes a reminder for one time, so it is still heard.
fn reminder(row: &Row<'_>) -> rusqlite::Result<Reminder> {
    let rule: Option<String> = row.get(3).unwrap_or_default();
    let text: String = row.get(1)?;
    Ok(Reminder {
        id: row.get(0)?,
        text: text.chars().take(MAX_TEXT).collect(),
        moment: row.get(2)?,
        repeat: rule
            .and_then(|r| serde_json::from_str::<Repeat>(&r).ok())
            .filter(Repeat::valid),
        created: row.get(4).unwrap_or_default(),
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

/// The days and parts of a day that name when something is, for [`search_words`].
const DAY_WORDS: &[&str] = &["bugun", "yarin", "sabah", "oglen", "ogle", "aksam", "gece"];

/// The words of `text` that say which one is meant, folded. A day or a part of one is "#" and its
/// bare name, and a time "@5" or "@14:05", so that neither is taken for a word like it.
fn search_words(text: &str) -> Vec<String> {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|word| nyx_intent::normalize(&word.replace(['\'', '’'], "")))
        .filter(|word| !word.is_empty())
        .collect();
    let mut found: Vec<String> = Vec::new();
    for (i, word) in words.iter().enumerate().take(64) {
        let folded = nyx_intent::fold(word);
        let before = i.checked_sub(1).map_or("", |i| words[i].as_str());
        if folded.starts_with(|c: char| c.is_ascii_digit()) {
            let letters = folded.trim_start_matches(|c: char| c.is_ascii_digit() || c == ' ');
            let mut numbers = folded
                .split(|c: char| !c.is_ascii_digit())
                .filter(|n| !n.is_empty())
                .map(bare);
            let first = numbers.next().unwrap_or_default();
            let at = is_at(letters) || words.get(i + 1).is_some_and(|w| is_at(w));
            found.push(match numbers.next() {
                Some(minute) => format!("@{first}:{minute}"),
                None if at || before == "saat" => format!("@{first}"),
                None => first.to_owned(),
            });
        } else if let Some(day) = day_word(&folded) {
            // "bu akşamki" is one evening, not every one.
            if before == "bu" {
                found.push("#bugun".to_owned());
            }
            found.push(format!("#{day}"));
        } else if !NOISE.contains(&word.as_str())
            && !(is_at(&folded) && before.ends_with(|c: char| c.is_ascii_digit()))
        {
            found.extend(folded.split_whitespace().map(str::to_owned));
        }
    }
    found.truncate(16);
    found
}

/// Whether `end` after a number makes it a time: "5'teki".
fn is_at(end: &str) -> bool {
    end.len() > 1 && case(end) == case("da")
}

/// A number without the zeros before it.
fn bare(number: &str) -> &str {
    let bare = number.trim_start_matches('0');
    if bare.is_empty() { "0" } else { bare }
}

/// The day, or the part of one, that `word` is a form of.
fn day_word(word: &str) -> Option<&'static str> {
    let day = WEEKDAYS
        .iter()
        .chain(DAY_WORDS)
        .find(|name| is_form(word, name))?;
    Some(if *day == "ogle" { "oglen" } else { day })
}

/// Whether `words` speak of one time of a repeat: "bu ayki kirayı", "haftaya sporu".
fn one_time(words: &str) -> bool {
    const SPANS: &[&str] = &["ay", "hafta", "yil", "sene", "sefer"];
    const THIS: &[&str] = &[
        "bu",
        "gelecek",
        "onumuzdeki",
        "gecen",
        "sonraki",
        "siradaki",
        "oburki",
    ];
    let folded = nyx_intent::fold(words);
    let words: Vec<&str> = folded.split_whitespace().collect();
    let names = |word: &str, ends: &[&str]| {
        SPANS.iter().any(|span| {
            word.strip_prefix(span)
                .is_some_and(|end| ends.contains(&end))
        })
    };
    words.iter().any(|w| names(w, &["ki", "lik", "ya", "ye"]))
        || words.windows(2).any(|two| {
            let ends = &["", "in", "nin", "ki", "lik", "da", "de", "a", "ya", "ye"];
            THIS.contains(&two[0]) && names(two[1], ends)
        })
}

/// Whether the asked `word` names one day out of `every`.
fn one_day(word: &str, every: Every) -> bool {
    match word.strip_prefix('#') {
        Some("bugun" | "yarin") => true,
        Some(day) => WEEKDAYS
            .iter()
            .position(|name| *name == day)
            .is_some_and(|at| every != Every::Days(1 << at)),
        None => !matches!(every, Every::Year(..)) && MONTHS.iter().any(|name| is_form(word, name)),
    }
}

/// What a reminder can be named by: its text and how its time is said.
fn own_words(reminder: &Reminder, now: i64, zone: &Zone) -> Vec<String> {
    let mut own = search_words(&reminder.text);
    // A day or a time in the text is not when it comes.
    for word in &mut own {
        *word = word.trim_start_matches(['#', '@']).to_owned();
    }
    let every = reminder.repeat.as_ref().map(speak::every);
    for said in [Some(speak::when(reminder.moment, now, zone)), every]
        .into_iter()
        .flatten()
    {
        let (day, _) = said.split_once(" saat ").unwrap_or((&said, ""));
        own.extend(search_words(day));
    }
    let (hour, minute, _) = zone.wall(reminder.moment).clock();
    let part = match hour {
        5..12 => "sabah",
        12..17 => "oglen",
        17..22 => "aksam",
        _ => "gece",
    };
    own.push(format!("#{part}"));
    // "akşam 7'deki" is the one at 19:00, "gece 12'deki" the one at 00:00; its minutes are named
    // only with the hour.
    for hour in [hour, (hour + 11) % 12 + 1] {
        own.push(format!("@{hour}"));
        own.push(format!("@{hour}:{minute}"));
    }
    own
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fit {
    No,
    /// They only begin alike ("kira" and "kiraz"), which may be chance.
    Maybe,
    Sure,
}

/// How well the spoken `word` fits one of `own`, whatever their endings. Days and times fit whole.
/// shortcut: a common start with known endings, not a stem, so an ending not listed is only asked
/// about; use a real stemmer if that is too often.
fn fit(word: &str, own: &[String]) -> Fit {
    if own.iter().any(|own| own == word) {
        return Fit::Sure;
    }
    if word.starts_with('#') {
        return Fit::No;
    }
    if word.starts_with(|c: char| c == '@' || c.is_ascii_digit()) {
        // "5 alarmı" is most likely the one at five.
        let there = own.iter().any(|o| o.strip_prefix('@') == Some(word));
        return if there { Fit::Sure } else { Fit::No };
    }
    own.iter()
        .filter(|own| own.starts_with(|c: char| c.is_alphabetic()))
        .map(|own| {
            let common = word
                .chars()
                .zip(own.chars())
                .take_while(|(a, b)| a == b || SOFTENED.contains(&(*a, *b)))
                .map(|(c, _)| c.len_utf8())
                .sum::<usize>();
            let short = word.len().min(own.len());
            let (a, b) = (&word[common..], &own[common..]);
            // A short stem and one letter more are too often another word: "al" and "ali".
            let ended = ENDINGS.contains(&a) && ENDINGS.contains(&b);
            if ended && (common >= 3 || common == 2 && a.len() + b.len() > 1) {
                Fit::Sure
            } else if (common == short && short >= 2)
                || (common >= 4 && (common + 1 >= short || common * 4 >= short * 3))
            {
                Fit::Maybe
            } else {
                Fit::No
            }
        })
        .max_by_key(|fit| *fit as u8)
        .unwrap_or(Fit::No)
}

/// What the last letter of a word becomes before a vowel, either way: "ışık" and "ışığı".
const SOFTENED: &[(char, char)] = &[
    ('k', 'g'),
    ('g', 'k'),
    ('p', 'b'),
    ('b', 'p'),
    ('t', 'd'),
    ('d', 't'),
];

/// What may follow one word in another form of it, folded: cases, "my" and "its", plurals and the
/// nouns of a verb.
const ENDINGS: &[&str] = &[
    "", "i", "u", "yi", "yu", "a", "e", "ya", "ye", "da", "de", "ta", "te", "dan", "den", "tan",
    "ten", "in", "un", "nin", "nun", "ki", "daki", "deki", "taki", "teki", "si", "su", "sini",
    "sunu", "sina", "sine", "ni", "nu", "ini", "unu", "ina", "ine", "una", "une", "m", "im", "um",
    "mi", "mu", "imi", "umu", "ima", "ime", "uma", "ume", "lar", "ler", "lari", "leri", "larimi",
    "lerimi", "larini", "lerini", "mak", "mek", "ma", "me", "mayi", "meyi", "maya", "meye",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        repeat::Every,
        time::tests::{berlin, istanbul, wall},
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
    fn a_change_of_time_zone_keeps_the_wall_clock_time() {
        let (east, west) = (istanbul(), berlin());
        // Berlin is two hours behind Istanbul in December.
        let now = at(&east, 0, 7, 0);
        let a = agenda();
        a.add("su iç", at(&east, 0, 8, 0), daily(8), now).unwrap();
        // Westward: nothing at the old hour, once at the new one.
        assert!(a.due(at(&east, 0, 8, 0), &west).unwrap().is_empty());
        let due = a.due(at(&west, 0, 8, 0), &west).unwrap();
        assert_eq!(texts(&due), [("su iç", false)]);
        assert_eq!(a.next().unwrap(), Some(at(&west, 1, 8, 0)));
        // Back eastward before the next one: at 08:00 there, not two hours late.
        assert!(a.due(at(&west, 0, 9, 0), &east).unwrap().is_empty());
        assert_eq!(a.next().unwrap(), Some(at(&east, 1, 8, 0)));
        // Changed when today's has passed in the new zone and not in the old: it comes at once.
        assert!(a.due(at(&west, 1, 7, 0), &west).unwrap().is_empty());
        let due = a.due(at(&east, 1, 9, 0), &east).unwrap();
        assert_eq!(texts(&due), [("su iç", true)]);
        // Westward after it has come today: not a second time that day.
        assert_eq!(a.due(at(&east, 2, 8, 0), &east).unwrap().len(), 1);
        assert!(a.due(at(&west, 2, 8, 0), &west).unwrap().is_empty());
        assert_eq!(a.next().unwrap(), Some(at(&west, 3, 8, 0)));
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
        let open = || Agenda::open(&path).unwrap().0;
        let a = open();
        a.add("Zeytinburnu gezisi", now + 60, None, now).unwrap();
        a.add("ilaç", at(&z, 1, 9, 0), daily(9), now).unwrap();
        drop(a);
        let a = open();
        let due = a.due(now + 60, &z).unwrap();
        assert_eq!(texts(&due), [("Zeytinburnu gezisi", false)]);
        assert!(a.told(due[0].alert).unwrap());
        drop(a);
        let a = open();
        assert!(a.due(now + 61, &z).unwrap().is_empty());
        let left = a.upcoming(now, now + 2 * DAY, 10, &z).unwrap();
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

    /// An empty folder of this test's own.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-agenda-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_broken_file_is_kept_aside_and_said() {
        let z = istanbul();
        let now = at(&z, 0, 15, 0);
        let dir = folder("broken");
        let path = dir.join("agenda.db");
        for (n, junk) in [(1, "not a database ".repeat(300)), (2, "x".repeat(5000))] {
            fs::write(&path, &junk).unwrap();
            let (a, aside) = Agenda::open(&path).unwrap();
            let aside = aside.expect("set aside");
            assert!(aside.to_string_lossy().ends_with(&format!(".broken-{n}")));
            assert_eq!(fs::read_to_string(aside).unwrap(), junk);
            a.add("yeni", now + 60, None, now).unwrap();
            drop(a);
            let (a, aside) = Agenda::open(&path).unwrap();
            assert_eq!((aside, a.next().unwrap()), (None, Some(now + 60)));
        }
        // What is no damaged file is an error and stays.
        assert!(matches!(Agenda::open(&dir), Err(Error::Db(_))));
        assert!(dir.is_dir());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_handles_at_once_add_each_reminder_once() {
        let z = istanbul();
        let now = at(&z, 0, 15, 0);
        let dir = folder("two");
        let path = dir.join("agenda.db");
        let handles = [
            Agenda::open(&path).unwrap().0,
            Agenda::open(&path).unwrap().0,
        ];
        std::thread::scope(|scope| {
            for a in &handles {
                scope.spawn(move || {
                    for i in 0..20 {
                        a.add(&format!("iş {i}"), now + 60 + i, None, now).unwrap();
                    }
                });
            }
        });
        assert_eq!(handles[0].due(now + 100, &z).unwrap().len(), 20);
        assert!(handles[1].due(now + 100, &z).unwrap().is_empty());
        drop(handles);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_full_disk_is_an_error_and_keeps_what_was_there() {
        let (a, z) = (agenda(), istanbul());
        let now = at(&z, 0, 15, 0);
        a.add("eski", now + 60, None, now).unwrap();
        // SQLite answers a size limit as it answers a full disk.
        a.conn().execute_batch("PRAGMA max_page_count = 1").unwrap();
        let long = "ç".repeat(MAX_TEXT - 4);
        let failed = (0..100).find_map(|i| a.add(&format!("{long}{i}"), now + 61, None, now).err());
        assert!(matches!(failed, Some(Error::Db(_))), "{failed:?}");
        assert_eq!(a.upcoming(now, now + 61, 9, &z).unwrap()[0].text, "eski");
    }

    #[test]
    fn a_row_written_by_hand_does_not_silence_the_others() {
        let (a, z) = (agenda(), istanbul());
        let now = at(&z, 0, 15, 0);
        a.add("sağlam", now + 60, None, now).unwrap();
        a.conn()
            .execute_batch(
                "INSERT INTO reminders(text, moment, created) VALUES (x'00', 0, 0), ('a', 'b', 0);
                 INSERT INTO reminders(text, moment, repeat, created) \
                 VALUES ('eski', -9223372036854775808, x'01', 'x');",
            )
            .unwrap();
        assert_eq!(
            texts(&a.due(now + 60, &z).unwrap()),
            [("eski", true), ("sağlam", false)]
        );
    }

    #[test]
    fn what_was_never_told_comes_again_once_at_the_next_start() {
        let z = istanbul();
        let now = at(&z, 0, 14, 59);
        let dir = folder("told");
        let path = dir.join("agenda.db");
        let open = || Agenda::open(&path).unwrap().0;
        let a = open();
        a.add("çay", now + 60, None, now).unwrap();
        a.add("fırın", now + 60, None, now).unwrap();
        a.add("su iç", now + 60, daily(15), now).unwrap();
        let gone = a.add("dişçi", now + 60, None, now).unwrap();
        let due = a.due(now + 60, &z).unwrap();
        assert!(a.told(due[0].alert).unwrap());
        assert!(!a.told(due[0].alert).unwrap());
        a.remove(gone).unwrap();
        // Waiting to be told is not due again while it runs.
        assert!(a.due(now + 61, &z).unwrap().is_empty());
        drop(a);
        // A crash: what was not told comes again, late, and once while it runs.
        let a = open();
        assert_eq!(a.next().unwrap(), Some(now + 60));
        let again = a.due(now + 62, &z).unwrap();
        assert_eq!(texts(&again), [("fırın", true), ("su iç", true)]);
        assert_eq!(again[1].reminder.repeat, daily(15));
        assert!(a.due(now + 63, &z).unwrap().is_empty());
        assert!(a.told(again[0].alert).unwrap());
        drop(a);
        // Held through any number of starts, it is not lost.
        for late in 64..67 {
            let a = open();
            assert_eq!(texts(&a.due(now + late, &z).unwrap()), [("su iç", true)]);
        }
        // Only what twice did not survive being told is given up.
        for _ in 0..2 {
            let a = open();
            let again = a.due(now + 70, &z).unwrap();
            assert_eq!(again.len(), 1);
            a.telling(again[0].alert).unwrap();
        }
        let a = open();
        assert_eq!(a.next().unwrap(), Some(at(&z, 1, 15, 0)));
        assert!(a.due(now + 71, &z).unwrap().is_empty());
        drop(a);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_calls_at_once_give_each_alert_once() {
        let z = istanbul();
        let now = at(&z, 0, 15, 0);
        let dir = folder("once");
        let path = dir.join("agenda.db");
        for round in 0..2 {
            let a = Agenda::open(&path).unwrap().0;
            if round == 0 {
                for i in 0..20 {
                    a.add(&format!("iş {i}"), now + 60, None, now).unwrap();
                }
            }
            let total: usize = std::thread::scope(|scope| {
                let calls: Vec<_> = (0..4)
                    .map(|_| scope.spawn(|| a.due(now + 60, &z).unwrap().len()))
                    .collect();
                calls.into_iter().map(|c| c.join().unwrap()).sum()
            });
            assert_eq!(total, 20, "round {round}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn to_dos_are_kept_listed_ticked_and_never_due() {
        let (a, z) = (agenda(), istanbul());
        let now = at(&z, 0, 15, 0);
        let id = a.add_todo("süt\n almayı", now).unwrap();
        assert_eq!(a.add_todo("süt almayı", now + 1).unwrap(), id);
        assert_eq!(a.add_todo("SÜT ALMAYI.", now + DAY).unwrap(), id);
        a.add_todo("fatura öde", now).unwrap();
        a.add_todo("faturayı sakla", now).unwrap();
        assert!(matches!(a.add_todo(" ", now), Err(Error::Empty)));
        let long = "ç".repeat(MAX_TEXT + 1);
        assert!(matches!(a.add_todo(&long, now), Err(Error::TooLong)));
        let texts = || -> Vec<String> { a.todos().unwrap().into_iter().map(|t| t.text).collect() };
        assert_eq!(texts(), ["süt almayı", "fatura öde", "faturayı sakla"]);
        assert_eq!(a.todos().unwrap()[0].created, now, "kept, not made anew");
        assert_eq!(a.next().unwrap(), None);
        assert!(a.due(now + 3650 * DAY, &z).unwrap().is_empty());
        assert!(matches!(a.tick("süt almayı", false).unwrap(), Cancelled::One(t) if t.id == id));
        assert!(matches!(a.tick("faturayı", true).unwrap(), Cancelled::Which(t) if t.len() == 2));
        assert_eq!(a.tick("ekmek", true).unwrap(), Cancelled::Nothing);
        let left = a.todos().unwrap();
        assert!(a.remove_todo(left[0].id).unwrap());
        assert!(!a.remove_todo(left[0].id).unwrap());
        for i in 1..MAX_OPEN {
            a.add_todo(&format!("iş {i}"), now).unwrap();
        }
        assert!(matches!(a.add_todo("bir daha", now), Err(Error::Full)));
        a.delete_all().unwrap();
        assert!(a.todos().unwrap().is_empty());
    }

    #[test]
    fn a_store_of_the_first_schema_opens_unchanged() {
        let z = istanbul();
        let now = at(&z, 0, 15, 0);
        let dir = folder("old");
        let path = dir.join("agenda.db");
        let old = Connection::open(&path).unwrap();
        old.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE reminders(id INTEGER PRIMARY KEY AUTOINCREMENT, text TEXT NOT NULL,
                 moment INTEGER NOT NULL, repeat TEXT, created INTEGER NOT NULL,
                 fired INTEGER, done INTEGER);",
        )
        .unwrap();
        old.execute(
            "INSERT INTO reminders(text, moment, created) VALUES ('çay', ?1, ?2)",
            [now + 60, now],
        )
        .unwrap();
        drop(old);
        let (a, aside) = Agenda::open(&path).unwrap();
        assert_eq!(aside, None);
        a.add_todo("süt", now).unwrap();
        assert_eq!(texts(&a.due(now + 60, &z).unwrap()), [("çay", false)]);
        drop(a);
        let _ = fs::remove_dir_all(&dir);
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
    fn noon_and_midnight_are_not_taken_for_each_other() {
        let z = istanbul();
        let now = at(&z, 0, 9, 0);
        let a = agenda();
        a.add("ilaç", at(&z, 1, 12, 0), None, now).unwrap();
        let gone = |said: &str| a.cancel(said, now, &z).unwrap();
        assert!(
            !matches!(gone("00:00'daki alarmı iptal et"), Cancelled::One(_)),
            "the one at noon"
        );
        assert!(matches!(gone("12'deki alarmı iptal et"), Cancelled::One(_)));
        a.add("film", at(&z, 1, 0, 0), None, now).unwrap();
        assert!(matches!(gone("12'deki alarmı iptal et"), Cancelled::One(_)));
    }

    #[test]
    fn a_likeness_or_a_part_never_deletes() {
        let z = istanbul();
        // Wednesday
        let now = at(&z, 1, 14, 0);
        let kept = |text: &str, moment, repeat, said: &str| {
            let a = agenda();
            a.add(text, moment, repeat, now).unwrap();
            let found = a.cancel(said, now, &z).unwrap();
            assert_eq!(a.upcoming(now, now + 30 * DAY, 9, &z).unwrap().len(), 1);
            match found {
                Cancelled::Which(found) => found.len(),
                Cancelled::Nothing => 0,
                Cancelled::One(_) => panic!("{said:?} deleted {text:?}"),
            }
        };
        for (text, moment, said, asked) in [
            ("toplantı", at(&z, 3, 14, 5), "5'teki alarmı iptal et", 0),
            ("5 ekmek al", at(&z, 3, 9, 0), "5'teki alarmı iptal et", 0),
            (
                "toplantı",
                at(&z, 3, 14, 5),
                "14:30'daki alarmı iptal et",
                0,
            ),
            (
                "yarım kalan işi bitir",
                at(&z, 6, 9, 0),
                "yarınki alarmı iptal et",
                0,
            ),
            (
                "kiraz al",
                at(&z, 3, 9, 0),
                "kira hatırlatmasını iptal et",
                1,
            ),
            (
                "kiraz al",
                at(&z, 2, 9, 0),
                "yarınki kira alarmını iptal et",
                1,
            ),
            ("su iç", at(&z, 2, 9, 0), "sucuk hatırlatmasını sil", 1),
            (
                "pazar alışverişi",
                at(&z, 2, 9, 0),
                "pazartesi alarmını sil",
                0,
            ),
        ] {
            assert_eq!(kept(text, moment, None, said), asked, "{said:?}");
        }
        // One day of a repeat is not all of it.
        for said in [
            "yarınki ilaç alarmını iptal et",
            "perşembe günkü ilacı iptal et",
            "24 aralıktaki ilacı iptal et",
        ] {
            assert_eq!(kept("ilaç", at(&z, 2, 9, 0), daily(9), said), 1, "{said:?}");
        }
        assert_eq!(
            kept(
                "ilaç",
                at(&z, 1, 20, 0),
                daily(20),
                "bu akşamki ilacı iptal et"
            ),
            1
        );
        let (monthly, weekly) = (Every::Month(24), Every::Days(1 << 3));
        for (every, said) in [
            (monthly, "bu ayki kirayı iptal et"),
            (monthly, "bu ayın kirasını iptal et"),
            (monthly, "gelecek ayki kirayı iptal et"),
            (weekly, "bu haftaki kirayı iptal et"),
            (weekly, "haftaya kirayı iptal et"),
            (Every::DAY, "bu seferlik kirayı iptal et"),
        ] {
            let repeat = Repeat {
                every,
                hour: 9,
                minute: 0,
            };
            assert_eq!(
                kept("kira", at(&z, 2, 9, 0), Some(repeat), said),
                1,
                "{said:?}"
            );
        }
        let gone = |moment, repeat, said: &str| {
            let a = agenda();
            a.add("ilaç", moment, repeat, now).unwrap();
            let found = a.cancel(said, now, &z).unwrap();
            assert!(matches!(found, Cancelled::One(_)), "{said:?} {found:?}");
        };
        let weekly = Some(Repeat {
            every: Every::Days(1 << 4),
            hour: 9,
            minute: 0,
        });
        gone(at(&z, 3, 9, 0), weekly, "cuma günkü ilacı iptal et");
        gone(at(&z, 2, 9, 0), daily(9), "ilaç hatırlatıcısını iptal et");
        for said in [
            "14:05'teki alarmı iptal et",
            "2.05 teki alarmı sil",
            "saat 14 alarmını sil",
        ] {
            gone(at(&z, 3, 14, 5), None, said);
        }
    }

    #[test]
    fn talk_ticks_off_nothing_unasked() {
        let a = agenda();
        for text in ["iyi uyu", "neşeye mektup", "bulaşık", "kek"] {
            a.add_todo(text, 0).unwrap();
        }
        let asked = |said: &str| match a.tick(said, false).unwrap() {
            Cancelled::Which(found) => found.into_iter().map(|t| t.text).collect::<Vec<_>>(),
            Cancelled::Nothing => Vec::new(),
            Cancelled::One(todo) => panic!("{said:?} ticked {todo:?}"),
        };
        assert_eq!(asked("iyi"), ["iyi uyu"]);
        assert_eq!(asked("çikolatalı kek"), ["kek"]);
        for said in ["ne", "bu işi", "çok iyi"] {
            assert!(asked(said).is_empty(), "{said:?}");
        }
        assert!(matches!(
            a.tick("bulaşığı", false).unwrap(),
            Cancelled::One(_)
        ));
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
