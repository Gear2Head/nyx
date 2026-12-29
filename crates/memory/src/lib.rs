//! Nyx's memory: what the user told her to remember and what was said, in one SQLite file on this
//! computer. No audio and nothing from Kübra is ever given to it (the hub never hands it any), and
//! text that looks like a credential is refused here, whoever asks. Facts are kept until the user
//! forgets them; only the older talk (episodes) is pruned, and never what the user pinned. All SQL takes its values as
//! parameters; the search text is cut into plain quoted words first.

use std::{
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension, params};

/// The longest fact or episode, in characters; a fact over it is refused, an episode is cut.
pub const MAX_TEXT: usize = 300;
/// The most facts kept; Nyx says so instead of dropping one.
pub const MAX_FACTS: usize = 2000;
/// The most episodes kept; the oldest go first.
pub const MAX_EPISODES: usize = 5000;
/// The most items one recall returns, whatever is asked.
pub const MAX_RECALL: usize = 10;
/// The most episodes that may be pinned, so the talk that is not still has its room.
pub const MAX_PINS: usize = 500;
/// The most entries one [`Memory::list`] returns.
pub const MAX_LISTED: usize = 200;
/// How long an episode is kept, in days.
pub const EPISODE_DAYS: u32 = 180;
/// A recalled item is cut to this many characters in [`Memory::context`].
const ITEM_CHARS: usize = 120;
/// Words of a search kept, and how many characters of each (a rough stem for Turkish endings).
const QUERY_WORDS: usize = 8;
const STEM: usize = 5;
/// The first letters looked for in a fact to delete: they stay when "renk" becomes "rengi" or
/// "günümü" is said of "günü".
const ROOT: usize = 3;
/// A longer subject to forget matches nothing, and this many facts are named when it is unclear.
const MAX_QUERY_TERMS: usize = 32;
const UNCLEAR_SHOWN: usize = 3;
/// Words every sentence has; searching for them only finds noise.
const COMMON: &[&str] = &[
    "nasıl",
    "neden",
    "için",
    "gibi",
    "bana",
    "benim",
    "bunu",
    "şunu",
    "nedir",
    "misin",
    "mısın",
    "hakkında",
    "olan",
    "değil",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Preference,
    Fact,
    Rule,
    Project,
    Date,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Preference => "preference",
            Kind::Fact => "fact",
            Kind::Rule => "rule",
            Kind::Project => "project",
            Kind::Date => "date",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "preference" => Kind::Preference,
            "fact" => Kind::Fact,
            "rule" => Kind::Rule,
            "project" => Kind::Project,
            "date" => Kind::Date,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Nyx,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Nyx => "nyx",
        }
    }

    fn from_name(name: &str) -> Self {
        if name == Role::Nyx.name() {
            Role::Nyx
        } else {
            Role::User
        }
    }
}

/// Where an entry of [`Memory::list`] came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The user told her to remember it.
    Told(Kind),
    /// It was said in a talk, by whom.
    Said(Role),
}

/// One entry as the memory page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: i64,
    pub origin: Origin,
    pub text: String,
    /// When it was told, changed or said, in Unix seconds.
    pub time: i64,
    /// No clean-up of her own takes it.
    pub pinned: bool,
}

/// One entry the user picked from a list, with the text it had there: an id is given anew once
/// the last entry went, so the id alone could name another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked {
    pub id: i64,
    /// An episode, not a fact.
    pub talk: bool,
    pub text: String,
}

impl Picked {
    fn table(&self) -> &'static str {
        if self.talk { "episodes" } else { "facts" }
    }
}

/// What a recalled item was: a fact, or something said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Fact(Kind),
    Episode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: i64,
    pub source: Source,
    pub text: String,
}

/// What [`Memory::forget`] looks for.
#[derive(Clone, Copy, Debug)]
pub enum Target<'a> {
    Id(i64),
    /// The one fact that holds every word, or is exactly these words; several, or one that only
    /// starts alike, are [`Error::Unclear`] and none of them is deleted.
    Query(&'a str),
    /// The fact told or changed last.
    Last,
}

#[derive(Debug)]
pub enum Error {
    Empty,
    TooLong,
    /// Looks like a password, a key or a code, so it is not kept.
    Secret,
    Full,
    /// [`MAX_PINS`] episodes are pinned.
    Pins,
    /// Another fact says just this.
    Known,
    /// No single fact is surely the one to forget: the first few that may be meant.
    Unclear(Vec<String>),
    /// The folder or its path could not be had.
    Folder(String),
    Db(rusqlite::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Empty => f.write_str("empty text"),
            Error::TooLong => f.write_str("text too long"),
            Error::Secret => f.write_str("text looks like a secret"),
            Error::Full => f.write_str("memory is full"),
            Error::Pins => f.write_str("too many pinned"),
            Error::Known => f.write_str("already known"),
            Error::Unclear(_) => f.write_str("no single fact surely matches"),
            Error::Folder(why) => write!(f, "folder: {why}"),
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

/// One connection behind a mutex; every call is one short statement or transaction.
pub struct Memory {
    conn: Mutex<Connection>,
}

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA secure_delete = ON;
PRAGMA busy_timeout = 2000;
CREATE TABLE IF NOT EXISTS facts(
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL CHECK(kind IN ('preference','fact','rule','project','date')),
    text TEXT NOT NULL,
    subject TEXT NOT NULL,
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL,
    superseded_by INTEGER
);
CREATE INDEX IF NOT EXISTS facts_subject ON facts(kind, subject);
CREATE INDEX IF NOT EXISTS facts_superseded ON facts(superseded_by);
CREATE TABLE IF NOT EXISTS episodes(
    id INTEGER PRIMARY KEY,
    time INTEGER NOT NULL,
    role TEXT NOT NULL CHECK(role IN ('user','nyx')),
    text TEXT NOT NULL,
    session TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS episodes_time ON episodes(time);
CREATE VIRTUAL TABLE IF NOT EXISTS facts_fts USING fts5(text, tokenize = 'unicode61 remove_diacritics 2');
CREATE VIRTUAL TABLE IF NOT EXISTS episodes_fts USING fts5(text, tokenize = 'unicode61 remove_diacritics 2');
CREATE TRIGGER IF NOT EXISTS facts_ai AFTER INSERT ON facts
    BEGIN INSERT INTO facts_fts(rowid, text) VALUES (new.id, new.text); END;
CREATE TRIGGER IF NOT EXISTS facts_au AFTER UPDATE OF text ON facts
    BEGIN UPDATE facts_fts SET text = new.text WHERE rowid = new.id; END;
CREATE TRIGGER IF NOT EXISTS facts_ad AFTER DELETE ON facts
    BEGIN DELETE FROM facts_fts WHERE rowid = old.id; END;
CREATE TRIGGER IF NOT EXISTS episodes_ai AFTER INSERT ON episodes
    BEGIN INSERT INTO episodes_fts(rowid, text) VALUES (new.id, new.text); END;
CREATE TRIGGER IF NOT EXISTS episodes_ad AFTER DELETE ON episodes
    BEGIN DELETE FROM episodes_fts WHERE rowid = old.id; END;
";

impl Memory {
    /// Opens or creates the database at `path`; its folder must exist.
    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self, Error> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self, Error> {
        conn.execute_batch(SCHEMA)?;
        add_pins(&mut conn)?;
        resubject(&mut conn)?;
        wipe_deleted_words(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// A panic in another call leaves the connection fine, so a poisoned lock is taken as it is.
    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `text` as a fact and returns its id. The same text again only renews it; a new
    /// fact on the same subject (see [`subject`]) marks the old ones superseded: they stay, but
    /// are not recalled. A pinned one is never replaced by that guess.
    pub fn remember(&self, kind: Kind, text: &str) -> Result<i64, Error> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let id = keep(&tx, kind, text)?;
        tx.commit()?;
        Ok(id)
    }

    /// [`Memory::remember`] for several facts: all of them are kept, or none.
    pub fn remember_all(&self, facts: &[(Kind, String)]) -> Result<(), Error> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for (kind, text) in facts {
            keep(&tx, *kind, text)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Deletes the fact `target` names, with the older ones it replaced, and returns its text;
    /// `None` when nothing matched.
    pub fn forget(&self, target: Target<'_>) -> Result<Option<String>, Error> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let found: Option<(i64, String)> = match target {
            Target::Id(id) => tx
                .query_row("SELECT id, text FROM facts WHERE id = ?1", [id], pair)
                .optional()?,
            Target::Last => tx
                .query_row(
                    "SELECT id, text FROM facts WHERE superseded_by IS NULL \
                     ORDER BY updated DESC, id DESC LIMIT 1",
                    [],
                    pair,
                )
                .optional()?,
            Target::Query(query) => only_match(&tx, query)?,
        };
        let Some((id, text)) = found else {
            return Ok(None);
        };
        tx.execute(
            "DELETE FROM facts WHERE id = ?1 OR superseded_by = ?1",
            [id],
        )?;
        tx.commit()?;
        empty_log(&conn);
        Ok(Some(text))
    }

    /// Deletes everything, facts and episodes, and wipes the freed pages.
    pub fn forget_all(&self) -> Result<(), Error> {
        let conn = self.conn();
        conn.execute_batch(
            "DELETE FROM facts; DELETE FROM episodes; \
             PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
        )?;
        Ok(())
    }

    /// Keeps one thing said. Empty text and anything that looks like a secret is not kept and is
    /// no error: `false`. Past [`MAX_EPISODES`] the oldest that are not pinned go.
    pub fn log_episode(&self, role: Role, text: &str, session: &str) -> Result<bool, Error> {
        let text = match clean(text) {
            Ok(text) => text.chars().take(MAX_TEXT).collect::<String>(),
            Err(Error::Empty | Error::Secret) => return Ok(false),
            Err(e) => return Err(e),
        };
        let session: String = session.chars().take(16).collect();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO episodes(time, role, text, session) VALUES (?1, ?2, ?3, ?4)",
            params![now(), role.name(), text, session],
        )?;
        trim_episodes(&tx, MAX_EPISODES)?;
        tx.commit()?;
        Ok(true)
    }

    /// Deletes episodes older than `days` and all but the newest `max_rows`; never a fact and never
    /// what is pinned.
    /// Returns how many went.
    pub fn prune(&self, days: u32, max_rows: usize) -> Result<usize, Error> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let cutoff = now().saturating_sub(i64::from(days) * 86_400);
        let old = tx.execute(
            "DELETE FROM episodes WHERE time < ?1 AND pinned = 0",
            [cutoff],
        )?;
        let over = trim_episodes(&tx, max_rows)?;
        tx.commit()?;
        Ok(old + over)
    }

    /// What matches `query`, facts first, at most `limit` (and [`MAX_RECALL`]) items.
    pub fn recall(&self, query: &str, limit: usize) -> Result<Vec<Item>, Error> {
        let limit = limit.min(MAX_RECALL);
        let terms = search_terms(query);
        if limit == 0 || terms.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn();
        let mut items = search(
            &conn,
            "SELECT f.id, f.kind, f.text, \
             f.id IN (SELECT rowid FROM facts_fts WHERE facts_fts MATCH ?2) \
             FROM facts_fts JOIN facts f ON f.id = facts_fts.rowid \
             WHERE facts_fts MATCH ?1 AND f.superseded_by IS NULL \
             ORDER BY facts_fts.rank",
            &terms,
            limit,
        )?;
        if items.len() < limit {
            items.extend(search(
                &conn,
                "SELECT e.id, 'episode', e.text, \
                 e.id IN (SELECT rowid FROM episodes_fts WHERE episodes_fts MATCH ?2) \
                 FROM episodes_fts JOIN episodes e ON e.id = episodes_fts.rowid \
                 WHERE episodes_fts MATCH ?1 ORDER BY episodes_fts.rank",
                &terms,
                limit - items.len(),
            )?);
        }
        Ok(items)
    }

    /// Short texts for a prompt: what matches `query`, at most `max_items` items of at most
    /// [`ITEM_CHARS`] characters and `max_bytes` bytes in all. Something said that is the query
    /// itself is left out.
    pub fn context(
        &self,
        query: &str,
        max_items: usize,
        max_bytes: usize,
    ) -> Result<Vec<String>, Error> {
        let own = clean(query).unwrap_or_default();
        let mut bytes = 0;
        let mut out = Vec::new();
        for item in self.recall(query, max_items)? {
            if item.source == Source::Episode && item.text == own {
                continue;
            }
            let text: String = item.text.chars().take(ITEM_CHARS).collect();
            // As JSON a quote or backslash takes two bytes.
            let cost = text.len() + text.matches(['"', '\\']).count();
            if bytes + cost > max_bytes {
                break;
            }
            bytes += cost;
            out.push(text);
        }
        Ok(out)
    }

    /// The entries that hold `query`, all without one: the pinned first, then facts before talk, the
    /// newest first. At most `limit` (and [`MAX_LISTED`]), and how many there are in all.
    /// shortcut: reads every row, a few thousand short ones; the index knows only whole beginnings
    /// of words.
    pub fn list(&self, query: &str, limit: usize) -> Result<(Vec<Entry>, usize), Error> {
        let query = lower(query.trim());
        let limit = limit.min(MAX_LISTED);
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT 0 AS talk, id, kind AS origin, text, updated AS time, pinned FROM facts \
             WHERE superseded_by IS NULL \
             UNION ALL SELECT 1, id, role, text, time, pinned FROM episodes \
             ORDER BY pinned DESC, talk, time DESC, id DESC",
        )?;
        let mut rows = stmt.query([])?;
        let (mut found, mut total) = (Vec::new(), 0);
        while let Some(row) = rows.next()? {
            let text: String = row.get(3)?;
            if !query.is_empty() && !lower(&text).contains(&query) {
                continue;
            }
            total += 1;
            if found.len() < limit {
                let origin: String = row.get(2)?;
                found.push(Entry {
                    id: row.get(1)?,
                    origin: if row.get(0)? {
                        Origin::Said(Role::from_name(&origin))
                    } else {
                        Origin::Told(Kind::from_name(&origin).unwrap_or(Kind::Fact))
                    },
                    text,
                    time: row.get(4)?,
                    pinned: row.get(5)?,
                });
            }
        }
        Ok((found, total))
    }

    /// Gives a fact another text; the same is refused as by [`Memory::remember`]. No other fact is
    /// replaced by it. `false` when the entry is not there any more, or is talk, which stays as it
    /// was said.
    pub fn edit(&self, entry: &Picked, text: &str) -> Result<bool, Error> {
        let text = clean(text)?;
        if text.chars().count() > MAX_TEXT {
            return Err(Error::TooLong);
        }
        if entry.talk {
            return Ok(false);
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let kind: Option<String> = tx
            .query_row(
                "SELECT kind FROM facts WHERE id = ?1 AND text = ?2 AND superseded_by IS NULL",
                params![entry.id, entry.text],
                |row| row.get(0),
            )
            .optional()?;
        let Some(kind) = kind.as_deref().and_then(Kind::from_name) else {
            return Ok(false);
        };
        let known: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM facts \
             WHERE text = ?1 AND id <> ?2 AND superseded_by IS NULL)",
            params![text, entry.id],
            |row| row.get(0),
        )?;
        if known {
            return Err(Error::Known);
        }
        tx.execute(
            "UPDATE facts SET text = ?1, subject = ?2, updated = ?3 WHERE id = ?4",
            params![text, subject(kind, &text), now(), entry.id],
        )?;
        tx.commit()?;
        empty_log(&conn);
        Ok(true)
    }

    /// Pins an entry or lets it go; `false` when it is not there any more.
    pub fn pin(&self, entry: &Picked, on: bool) -> Result<bool, Error> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        if on && entry.talk {
            let pinned: i64 = tx.query_row(
                "SELECT count(*) FROM episodes WHERE pinned <> 0 AND id <> ?1",
                [entry.id],
                |row| row.get(0),
            )?;
            if pinned >= n(MAX_PINS) {
                return Err(Error::Pins);
            }
        }
        // A replaced fact is not listed, so it cannot be pinned either.
        let live = if entry.talk {
            ""
        } else {
            " AND superseded_by IS NULL"
        };
        let done = tx.execute(
            &format!(
                "UPDATE {} SET pinned = ?1 WHERE id = ?2 AND text = ?3{live}",
                entry.table()
            ),
            params![on, entry.id, entry.text],
        )?;
        tx.commit()?;
        Ok(done > 0)
    }

    /// Deletes one entry, a fact with the older ones it replaced; `false` when it is not there any
    /// more.
    pub fn delete(&self, entry: &Picked) -> Result<bool, Error> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let done = tx.execute(
            &format!("DELETE FROM {} WHERE id = ?1 AND text = ?2", entry.table()),
            params![entry.id, entry.text],
        )?;
        if done > 0 && !entry.talk {
            tx.execute("DELETE FROM facts WHERE superseded_by = ?1", [entry.id])?;
        }
        tx.commit()?;
        empty_log(&conn);
        Ok(done > 0)
    }

    /// The facts that begin with one of `heads` and a colon, in the order of `heads`.
    pub fn headed(&self, heads: &[&str]) -> Result<Vec<String>, Error> {
        let conn = self.conn();
        let mut out = Vec::new();
        for head in heads {
            let start = format!("{head}: ");
            let items = collect(
                &conn,
                "SELECT id, kind, text FROM facts WHERE superseded_by IS NULL \
                 AND substr(text, 1, length(?1)) = ?1 ORDER BY updated DESC, id DESC LIMIT 1",
                [start],
            )?;
            out.extend(items.into_iter().map(|item| item.text));
        }
        Ok(out)
    }

    /// The newest `limit` facts, and how many facts there are.
    pub fn recent_facts(&self, limit: usize) -> Result<(Vec<Item>, usize), Error> {
        let conn = self.conn();
        let items = collect(
            &conn,
            "SELECT id, kind, text FROM facts WHERE superseded_by IS NULL \
             ORDER BY updated DESC, id DESC LIMIT ?1",
            [n(limit.min(MAX_RECALL))],
        )?;
        let total: i64 = conn.query_row(
            "SELECT count(*) FROM facts WHERE superseded_by IS NULL",
            [],
            |row| row.get(0),
        )?;
        Ok((items, usize::try_from(total).unwrap_or(usize::MAX)))
    }
}

/// The search tables keep the words of what is deleted unless told otherwise; those of what was
/// deleted before this are cleared once.
fn wipe_deleted_words(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    for table in ["facts_fts", "episodes_fts"] {
        let set: bool = tx.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {table}_config WHERE k = 'secure-delete')"),
            [],
            |row| row.get(0),
        )?;
        if !set {
            tx.execute_batch(&format!(
                "INSERT INTO {table}({table}, rank) VALUES ('secure-delete', 1); \
                 INSERT INTO {table}({table}) VALUES ('rebuild');"
            ))?;
        }
    }
    tx.commit()?;
    // At every start, as a crash may have come between a delete and this.
    empty_log(conn);
    Ok(())
}

/// Takes what was just deleted or replaced out of the write-ahead log too. What was asked for is
/// done by then, so a failure is no error; the next call or the close empties it.
fn empty_log(conn: &Connection) {
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
}

/// Keeps one fact for [`Memory::remember`]; the caller commits.
fn keep(tx: &Connection, kind: Kind, text: &str) -> Result<i64, Error> {
    let text = clean(text)?;
    if text.chars().count() > MAX_TEXT {
        return Err(Error::TooLong);
    }
    let now = now();
    let same: Option<i64> = tx
        .query_row(
            "SELECT id FROM facts WHERE kind = ?1 AND text = ?2 AND superseded_by IS NULL",
            params![kind.name(), text],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = same {
        tx.execute(
            "UPDATE facts SET updated = ?1 WHERE id = ?2",
            params![now, id],
        )?;
        return Ok(id);
    }
    let mut total: i64 = tx.query_row("SELECT count(*) FROM facts", [], |row| row.get(0))?;
    if total >= n(MAX_FACTS) {
        // Replaced facts are never recalled; they go before the memory is called full.
        tx.execute("DELETE FROM facts WHERE superseded_by IS NOT NULL", [])?;
        total = tx.query_row("SELECT count(*) FROM facts", [], |row| row.get(0))?;
    }
    if total >= n(MAX_FACTS) {
        return Err(Error::Full);
    }
    let subject = subject(kind, &text);
    tx.execute(
        "INSERT INTO facts(kind, text, subject, created, updated) VALUES (?1, ?2, ?3, ?4, ?4)",
        params![kind.name(), text, subject, now],
    )?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "UPDATE facts SET superseded_by = ?1 \
         WHERE kind = ?2 AND subject = ?3 AND id <> ?1 AND pinned = 0",
        params![id, kind.name(), subject],
    )?;
    Ok(id)
}

fn pair(row: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, String)> {
    Ok((row.get(0)?, row.get(1)?))
}

/// Whether `tail` is only endings of a noun's own: plural, owner, case, "-ki" and "-dir". One
/// that makes another word, as in "kapıcı" or "masal", is none.
fn inflects(tail: &str) -> bool {
    const ENDINGS: &[&str] = &[
        "lar", "ler", "m", "n", "ı", "i", "u", "ü", "a", "e", "ım", "im", "um", "üm", "ın", "in",
        "un", "ün", "sı", "si", "su", "sü", "yı", "yi", "yu", "yü", "ya", "ye", "nı", "ni", "nu",
        "nü", "na", "ne", "nın", "nin", "nun", "nün", "da", "de", "ta", "te", "dan", "den", "tan",
        "ten", "nda", "nde", "ndan", "nden", "la", "le", "yla", "yle", "mız", "miz", "muz", "müz",
        "nız", "niz", "nuz", "nüz", "ki", "dır", "dir", "dur", "dür", "tır", "tir", "tur", "tür",
    ];
    // The length bounds the ways one tail can be split.
    tail.is_empty()
        || tail.chars().count() <= 12
            && ENDINGS
                .iter()
                .any(|end| tail.strip_prefix(end).is_some_and(inflects))
}

/// Whether `asked` and `word` are one word but for its ending: "kedimin" and "kedim", not
/// "karanlık" and "karanfil", nor "kapı" and "kapıcı". Past a stem of four letters or more both
/// may only go on with endings; the stem's last one may soften, as in "karanlığı". A stem of four
/// letters counts when it is one of the two words and softens: "renk", "rengi". A word under four
/// letters must be the same.
fn same_word(asked: &str, word: &str) -> bool {
    let (a, w) = (asked.chars().count(), word.chars().count());
    let common = asked
        .chars()
        .zip(word.chars())
        .take_while(|(a, w)| a == w)
        .count();
    let ends = |at| {
        [asked, word]
            .iter()
            .all(|text| inflects(&text.chars().skip(at).collect::<String>()))
    };
    let softened = matches!(
        (asked.chars().nth(common), word.chars().nth(common)),
        (Some('p'), Some('b'))
            | (Some('b'), Some('p'))
            | (Some('ç'), Some('c'))
            | (Some('c'), Some('ç'))
            | (Some('t'), Some('d'))
            | (Some('d'), Some('t'))
            | (Some('k'), Some('ğ' | 'g'))
            | (Some('ğ' | 'g'), Some('k'))
    );
    // Only before "ı", "i", "u" or "ü", and not "t" to "d": "kart" is not "karda".
    let short = || {
        let (hard, soft) = if a < w { (asked, word) } else { (word, asked) };
        common == 3
            && a.min(w) == 4
            && softened
            && matches!(hard.chars().nth(3), Some('p' | 'ç' | 'k'))
            && matches!(soft.chars().nth(4), Some('ı' | 'i' | 'u' | 'ü'))
            && ends(4)
    };
    asked == word
        || short()
        || (common > 3
            && common + 2 >= a.min(w)
            && ((4..=common).any(ends) || (softened && ends(common + 1))))
}

/// The fact [`Target::Query`] may delete. Unlike a search, no word is left out but filler and a
/// short one must be whole, so "ev adresim" never takes "iş adresim".
fn only_match(conn: &Connection, query: &str) -> Result<Option<(i64, String)>, Error> {
    const FILLER: &[&str] = &[
        "benim",
        "hakkında",
        "olan",
        "bunu",
        "şunu",
        "bu",
        "şu",
        "o",
        "ve",
        "ile",
    ];
    let folded = lower(query);
    let asked: Vec<&str> = words(&folded).collect();
    let wanted: Vec<&str> = asked
        .iter()
        .copied()
        .filter(|w| !FILLER.contains(w))
        .collect();
    if wanted.is_empty() || wanted.len() > MAX_QUERY_TERMS {
        return Ok(None);
    }
    let mut stmt = conn.prepare_cached(
        "SELECT f.id, f.text, f.id IN (SELECT rowid FROM facts_fts WHERE facts_fts MATCH ?2) \
         FROM facts_fts JOIN facts f ON f.id = facts_fts.rowid \
         WHERE facts_fts MATCH ?1 AND f.superseded_by IS NULL ORDER BY facts_fts.rank",
    )?;
    // Rows are bounded by MAX_FACTS; all are read so an exact one is never missed.
    let mut search = |letters: usize| {
        let terms: Vec<Term> = wanted.iter().map(|w| Term::new(w, letters)).collect();
        let mut rows = stmt.query(params![
            joined(&terms, " AND ", Term::wide),
            joined(&terms, " AND ", Term::plain)
        ])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            let (id, text) = pair(row)?;
            let lowered = lower(&text);
            if row.get(2)? || terms.iter().all(|term| term.begins_word(&lowered)) {
                found.push((id, text));
            }
        }
        Ok::<_, Error>(found)
    };
    let mut found = search(STEM)?;
    let exact = found
        .iter()
        .position(|(_, text)| words(&lower(text)).eq(asked.iter().copied()));
    if let Some(exact) = exact {
        return Ok(Some(found.swap_remove(exact)));
    }
    // The search only compares first letters, so what it found is checked word by word. A wider
    // one also meets "renk" for "rengi"; what only starts alike there is never named.
    let sure = |text: &str| {
        let text = lower(text);
        wanted.iter().all(|asked| {
            words(&text).any(|word| {
                // "kalem" is not "kale": a short word that only adds "m" or "n" was never
                // matched by its first letters, so it is not here either.
                let other = asked.chars().count() <= STEM
                    && matches!(asked.strip_prefix(word), Some("m" | "n"));
                !other && same_word(asked, word)
            })
        })
    };
    let mut clear = search(ROOT)?;
    clear.retain(|(_, text)| sure(text));
    let unsure = match clear.len() {
        1 => return Ok(clear.pop()),
        0 if found.is_empty() => return Ok(None),
        0 => found,
        _ => clear,
    };
    let some = unsure.into_iter().take(UNCLEAR_SHOWN).map(|(_, text)| text);
    Err(Error::Unclear(some.collect()))
}

/// The first `limit` items of `sql` that hold one of `terms`. It gets the wide query as `?1` and
/// the plain one as `?2`, and its last column says whether the plain one matches too; a row that
/// only the wide one found must really hold the word.
fn search(conn: &Connection, sql: &str, terms: &[Term], limit: usize) -> Result<Vec<Item>, Error> {
    let mut stmt = conn.prepare_cached(sql)?;
    let mut rows = stmt.query(params![
        joined(terms, " OR ", Term::wide),
        joined(terms, " OR ", Term::plain)
    ])?;
    let mut items = Vec::new();
    while items.len() < limit
        && let Some(row) = rows.next()?
    {
        let item = item(row)?;
        let lowered = lower(&item.text);
        if row.get(3)? || terms.iter().any(|term| term.begins_word(&lowered)) {
            items.push(item);
        }
    }
    Ok(items)
}

/// Rows of [`item`]s.
fn collect(conn: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<Vec<Item>, Error> {
    let mut stmt = conn.prepare_cached(sql)?;
    let rows = stmt.query_map(args, item)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A row that begins with `(id, kind or 'episode', text)`.
fn item(row: &rusqlite::Row<'_>) -> rusqlite::Result<Item> {
    let kind: String = row.get(1)?;
    Ok(Item {
        id: row.get(0)?,
        source: Kind::from_name(&kind).map_or(Source::Episode, Source::Fact),
        text: row.get(2)?,
    })
}

/// Deletes all but the newest `max_rows` episodes that are not pinned.
fn trim_episodes(conn: &Connection, max_rows: usize) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM episodes WHERE pinned = 0 AND id <= \
         (SELECT id FROM episodes WHERE pinned = 0 ORDER BY id DESC LIMIT 1 OFFSET ?1)",
        [n(max_rows)],
    )
}

/// Gives the tables of an older Nyx their mark for what is pinned.
fn add_pins(conn: &mut Connection) -> Result<(), Error> {
    // Takes the write lock before it looks, so two that open at once do not both add it.
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    for table in ["facts", "episodes"] {
        let there: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = 'pinned')",
            [table],
            |row| row.get(0),
        )?;
        if !there {
            tx.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0"
            ))?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| n(d.as_secs()))
}

/// SQLite's integer for a count or time.
fn n(value: impl TryInto<i64>) -> i64 {
    value.try_into().unwrap_or(i64::MAX)
}

/// Lowercase as a Turkish speaker means it: "I" is "ı" and "İ" is "i".
pub fn lower(text: &str) -> String {
    text.chars()
        .flat_map(|c| match c {
            'I' => 'ı'.to_lowercase(),
            'İ' => 'i'.to_lowercase(),
            c => c.to_lowercase(),
        })
        .collect()
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
}

/// What stands before the ":" or "=" that names a subject; the one inside a clock ("10:30") or
/// an address ("https://…") names none.
fn label(text: &str) -> Option<&str> {
    let mut start = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        for (at, mark) in word.match_indices([':', '=']) {
            let after = &word[at + 1..];
            if mark == ":" && after.starts_with("//") {
                break;
            }
            let digit = |c: char| c.is_ascii_digit();
            let clock = mark == ":"
                && word[..at].ends_with(digit)
                && after.chars().take_while(|c| digit(*c)).count() >= 2;
            if !clock {
                return Some(&text[..start + at]);
            }
        }
        start += word.len();
    }
    None
}

/// What a fact is about: the words before a ":" or "=" (see [`label`]), else, for a preference
/// without such a mark, its first two words. Any other fact is only about itself, so only the
/// same words replace it.
/// shortcut: a word guess, not a parse; a model could name the subject if this misses often.
fn subject(kind: Kind, text: &str) -> String {
    // "C#" and "C++" are two things.
    fn words(text: &str) -> impl Iterator<Item = &str> {
        text.split(|c: char| !c.is_alphanumeric() && !matches!(c, '#' | '+'))
            .filter(|w| w.contains(char::is_alphanumeric))
    }
    let folded = lower(text);
    let label = label(&folded);
    if let Some(head) = label {
        let head: Vec<&str> = words(head).collect();
        if !head.is_empty() {
            return head.join(" ");
        }
    }
    let all: Vec<&str> = words(&folded).collect();
    // "hafta içi 07:30'da" and "hafta içi 23:00'te" are not one subject.
    let skipped = label.is_none() && folded.contains([':', '=']);
    let keep = if kind == Kind::Preference && all.len() > 3 && !skipped {
        2
    } else {
        all.len()
    };
    if let Some(topic) = superlative(kind, &all)
        && !folded.contains([':', '='])
    {
        return topic;
    }
    all[..keep].join(" ")
}

/// The subject of "en …", which two words do not name: "en çok mavi rengi seviyorum" is about the
/// colour and "en çok pizzayı seviyorum" about pizza, while "en sevdiğim renk mavi" is about the
/// favourite colour. When unsure it keeps more words: both facts then stay, and none is lost.
fn superlative(kind: Kind, all: &[&str]) -> Option<String> {
    // They end like a noun that goes with the one before, as in "bilgisayar oyunu", but are none.
    const VALUES: &[&str] = &["mavi", "sarı", "koyu", "gri", "yeni", "eski", "iyi"];
    let owner = usize::from(matches!(all.first(), Some(&("ben" | "benim"))));
    let (&"en", said) = all.get(owner..)?.split_first()? else {
        return None;
    };
    let liked = |w: &str| {
        ["sevdi", "beğendi"].iter().any(|v| w.starts_with(v)) && w.chars().any(|c| c == 'ğ')
    };
    let said = match said {
        ["çok", rest @ ..] if rest.first().is_some_and(|w| liked(w)) => rest,
        said => said,
    };
    let head = *said.first()?;
    // Only a favourite is surely one of its kind; "en büyük kardeşim" may have many facts.
    if said.len() < 3 || (kind != Kind::Preference && !liked(head)) {
        return None;
    }
    let object = |w: &str| w.ends_with(['ı', 'i', 'u', 'ü']);
    let verb = |w: &str| w.ends_with("mayı") || w.ends_with("meyi");
    let topic = match said {
        // Of "mavi rengi" the colour is the value; "pizza yemeyi" is one thing.
        ["çok", _, noun, _] if object(noun) && !verb(noun) => vec![*noun],
        ["çok", things @ .., _] => things.to_vec(),
        [_, noun, of, _, ..] if object(of) && !VALUES.contains(of) => vec![*noun, *of],
        [_, noun, ..] => vec![*noun],
        _ => return None,
    };
    Some(format!("en {head} {}", topic.join(" ")))
}

/// Gives the facts of an older Nyx the subjects of this one (see [`subject`]), and the ones that
/// were hidden by a fact on something else their place back: the newest on a subject counts.
fn resubject(conn: &mut Connection) -> Result<(), Error> {
    let tx = conn.transaction()?;
    let mut moved = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT id, text, kind, subject FROM facts")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let (id, text) = pair(row)?;
            let (kind, old): (String, String) = (row.get(2)?, row.get(3)?);
            let Some(kind) = Kind::from_name(&kind) else {
                continue;
            };
            let new = subject(kind, &text);
            if new != old {
                moved.push((id, new));
            }
        }
    }
    if moved.is_empty() {
        return Ok(());
    }
    for (id, subject) in &moved {
        tx.execute(
            "UPDATE facts SET subject = ?1 WHERE id = ?2",
            params![subject, id],
        )?;
    }
    tx.execute(
        "UPDATE facts SET superseded_by = (SELECT nullif(max(o.id), facts.id) FROM facts o \
         WHERE o.kind = facts.kind AND o.subject = facts.subject) WHERE pinned = 0",
        [],
    )?;
    tx.commit()?;
    Ok(())
}

/// `text` on one line without control characters, or why it is not kept. The secret check sees
/// all of it, before any cut.
fn clean(text: &str) -> Result<String, Error> {
    let line = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.is_empty() {
        Err(Error::Empty)
    } else if looks_secret(&line) {
        Err(Error::Secret)
    } else {
        Ok(line)
    }
}

/// A word looked for: the first letters of one of [`lower`]'s, or all of a short one. Only
/// letters and digits get in, so it cannot add syntax to a query.
struct Term {
    text: String,
    whole: bool,
    /// The same with a plain "i", for a word that is not Turkish, as "WIFI" is not.
    dotted: Option<String>,
}

impl Term {
    fn new(word: &str, letters: usize) -> Self {
        let text: String = word.chars().take(letters).collect();
        // No Turkish word has these letters.
        let foreign = word.contains(['q', 'w', 'x']);
        Self {
            dotted: foreign.then(|| text.replace('ı', "i")),
            text,
            whole: word.chars().count() < 3,
        }
    }

    fn phrase(&self, text: &str) -> String {
        format!("\"{text}\"{}", if self.whole { "" } else { "*" })
    }

    fn plain(&self) -> String {
        self.phrase(&self.text)
    }

    /// The index folds "I" to "i", not "ı", so a word with "ı" is also looked for as a capital
    /// first letter ("Iğdır") or all capitals ("KIRMIZI") left it there. That meets "kişilik" for
    /// "kış" too: see [`Term::begins_word`].
    fn wide(&self) -> String {
        let mut phrases = vec![self.plain()];
        if let Some(rest) = self.text.strip_prefix('ı') {
            phrases.push(self.phrase(&format!("i{rest}")));
        }
        if self.text.contains('ı') {
            phrases.push(self.phrase(&self.text.replace('ı', "i")));
        }
        format!("({})", phrases.join(" OR "))
    }

    /// Whether a word of `lowered`, a text from [`lower`], is or begins with this one.
    fn begins_word(&self, lowered: &str) -> bool {
        let forms = [Some(&self.text), self.dotted.as_ref()];
        words(lowered).any(|word| {
            forms.into_iter().flatten().any(|form| {
                if self.whole {
                    word == form
                } else {
                    word.starts_with(form.as_str())
                }
            })
        })
    }
}

/// The FTS5 query for `terms`, each in its `form`, put together with `join`.
fn joined(terms: &[Term], join: &str, form: fn(&Term) -> String) -> String {
    terms.iter().map(form).collect::<Vec<_>>().join(join)
}

/// What to search for `text`: the first letters of its longer words, each once.
fn search_terms(text: &str) -> Vec<Term> {
    let folded = lower(text);
    let mut terms: Vec<Term> = Vec::new();
    for word in words(&folded) {
        if word.chars().count() < 3 || COMMON.contains(&word) {
            continue;
        }
        let term = Term::new(word, STEM);
        if !terms.iter().any(|t| t.text == term.text) {
            terms.push(term);
        }
        if terms.len() == QUERY_WORDS {
            break;
        }
    }
    terms
}

/// Whether the words before a closing "şifresi" hold more than what the password is for, as in
/// "pamuk wifi şifresi" and "aydın wifi şifresi" but not "evin wifi şifresi".
/// shortcut: a thing or an owner not listed here ("dayımın") is taken for a value; a grammar
/// would tell them apart.
fn names_value(before: &[&str]) -> bool {
    const THING: &[&str] = &[
        "wifi",
        "wi",
        "fi",
        "internet",
        "kablosuz",
        "ağ",
        "modem",
        "ev",
        "iş",
        "ofis",
        "misafir",
        "telefon",
        "bilgisayar",
        "hesap",
        "hesab",
        "mail",
        "posta",
        "e",
        "benim",
        "bizim",
        "senin",
        "onun",
        "yeni",
        "eski",
        "bu",
        "şu",
        "o",
        "bir",
        "hangi",
        "ve",
    ];
    // Whose it is; without an ending ("anne wifi şifresi") such a word may be the value.
    const OWNER: &[&str] = &[
        "anne", "baba", "kardeş", "abla", "abi", "eş", "arkadaş", "komşu", "otel", "okul",
        "şirket", "kafe",
    ];
    const GENITIVE: &[&str] = &["ın", "in", "un", "ün"];
    // "Ahmet'in" and "Ayşe'nin" come as two words.
    let ending = |w: &str| GENITIVE.contains(&w.strip_prefix('n').unwrap_or(w));
    // "evin", "evimizin", "annesinin", "misafirlerin": a thing or an owner and nothing but
    // endings. The one-letter things would make a name like "Emin" an owner.
    let owns = |w: &str| {
        THING
            .iter()
            .filter(|thing| thing.len() > 1)
            .chain(OWNER)
            .filter_map(|noun| w.strip_prefix(noun))
            .any(|rest| {
                let plural = ["lar", "ler"].iter().find_map(|end| rest.strip_prefix(end));
                let rest = plural.unwrap_or(rest);
                GENITIVE.iter().any(|end| rest.ends_with(end))
                    && rest.chars().all(|c| "ıiuümnsz".contains(c))
            })
    };
    before.iter().enumerate().any(|(i, w)| {
        let split = before.get(i + 1).is_some_and(|next| ending(next));
        !THING.contains(w) && !ending(w) && !owns(w) && !split
    })
}

/// Whether `text` seems to hold a password, a key, a token or a code: a word like "şifre" with
/// something after it or a value before it, a known key prefix, a long mixed word or a long run of digits.
pub fn looks_secret(text: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "şifre", "sifre", "parola", "token", "password", "passwd", "secret", "apikey", "otp",
        "bearer",
    ];
    const CODE_OF: &[&str] = &["güvenlik", "doğrulama", "onay", "sms", "pin"];
    // Whole, as "ping" is none.
    const PINS: &[&str] = &["pin", "pinim", "pini", "pinimi", "pinimiz"];
    const PREFIXES: &[&str] = &[
        "sk-",
        "sk_",
        "pk_",
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
        "github_pat_",
        "glpat-",
        "xox",
        "xapp-",
        "npm_",
        "AKIA",
        "ASIA",
        "AIza",
        "eyJ",
    ];
    // A pasted key file, whose first word is too short for the prefixes below.
    if text.contains("-----BEGIN") {
        return true;
    }
    // A link with a password in it: "scheme://user:password@host".
    if text.split_whitespace().any(|word| {
        word.split_once("://")
            .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(rest))
            .and_then(|host| host.rsplit_once('@'))
            .and_then(|(user, _)| user.split_once(':'))
            .is_some_and(|(_, password)| !password.is_empty())
    }) {
        return true;
    }
    /// How many words before its keyword a value is looked for.
    const VALUE_BACK: usize = 4;
    let folded = lower(text);
    let list: Vec<&str> = words(&folded).collect();
    for (i, word) in list.iter().enumerate() {
        let after = i + 1 < list.len();
        let keyword = KEYWORDS.iter().any(|k| word.starts_with(k));
        let api = *word == "api"
            && list
                .get(i + 1)
                .is_some_and(|next| next.starts_with("key") || next.starts_with("anahtar"));
        // "kodum 4721" or "pin 4721": the value follows at once.
        let spoken = (word.starts_with("kod") || CODE_OF.contains(word) || PINS.contains(word))
            && list
                .get(i + 1)
                .is_some_and(|next| next.chars().filter(char::is_ascii_digit).count() >= 4);
        let code = CODE_OF.contains(word) && list.get(i + 1).is_some_and(|n| n.starts_with("kod"));
        // "api key 123" has the value two words on.
        if spoken || (keyword && after) || ((api || code) && i + 2 < list.len()) {
            return true;
        }
        // "kedi1234 benim şifrem", "482913 doğrulama kodu": the value came first.
        let before = &list[i.saturating_sub(VALUE_BACK)..i];
        let digits = |w: &str| w.chars().filter(char::is_ascii_digit).count();
        let mixed_before = before
            .iter()
            .any(|w| w.chars().count() >= 3 && digits(w) > 0);
        let number_before = before.iter().any(|w| digits(w) >= 4);
        // "482913 güvenlik kodu", "4721 kodum"; "2025 yılında kod yazdım" and "1500 lira onay
        // bekliyor" are no codes.
        let coded = (word.starts_with("kod") && i > 0 && CODE_OF.contains(&list[i - 1]))
            || ((PINS.contains(word) || ["kod", "kodu", "kodum"].contains(word))
                && (!after || (i > 0 && digits(list[i - 1]) >= 4)));
        // "pamuk benim şifrem", "pamuk is the password": no digit, so only at the end.
        let owned = !after
            && i > 0
            && (["şifrem", "sifrem", "parolam"]
                .iter()
                .any(|k| word.starts_with(k))
                || (keyword && list[..i].iter().any(|w| ["my", "is"].contains(w)))
                || (["şifresi", "sifresi", "parolası", "parolasi"]
                    .iter()
                    .any(|k| word.starts_with(k))
                    && names_value(&list[..i])));
        if ((keyword || api) && mixed_before) || (coded && number_before) || owned {
            return true;
        }
    }
    let mut digits = 0;
    for c in text.chars() {
        if c.is_ascii_digit() {
            digits += 1;
            if digits >= 12 {
                return true;
            }
        } else if !matches!(c, ' ' | '-') {
            digits = 0;
        }
    }
    text.split_whitespace().any(|word| {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
        let long = word.len() >= 12 && PREFIXES.iter().any(|p| word.starts_with(p));
        let mixed = word.len() >= 24
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-+/=.".contains(c))
            && word.chars().any(|c| c.is_ascii_digit())
            && word.chars().any(|c| c.is_ascii_alphabetic());
        long || mixed
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> Memory {
        Memory::open_in_memory().expect("in-memory database")
    }

    fn texts(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.text.as_str()).collect()
    }

    #[test]
    fn a_fact_is_found_again_by_its_head() {
        let memory = Memory::open_in_memory().unwrap();
        memory.remember(Kind::Fact, "Adım: Ali").unwrap();
        memory
            .remember(Kind::Preference, "Hobilerim: yüzme")
            .unwrap();
        memory
            .remember(Kind::Preference, "Hobilerim: satranç")
            .unwrap();
        memory.remember(Kind::Fact, "adımlarım: uzun").unwrap();
        assert_eq!(
            memory.headed(&["Hobilerim", "Adım", "Yok"]).unwrap(),
            ["Hobilerim: satranç", "Adım: Ali"],
            "the newer replaced the older"
        );
        memory.forget(Target::Query("Adım Ali")).unwrap();
        assert!(memory.headed(&["Adım"]).unwrap().is_empty());
    }

    #[test]
    fn several_facts_are_kept_together_or_not_at_all() {
        let memory = Memory::open_in_memory().unwrap();
        memory.remember(Kind::Fact, "Adım: Ali").unwrap();
        let secret = [
            (Kind::Fact, "Adım: Ayşe".to_owned()),
            (Kind::Rule, "Her zaman isteğim: şifrem kedi1234".to_owned()),
        ];
        assert!(matches!(memory.remember_all(&secret), Err(Error::Secret)));
        assert_eq!(memory.headed(&["Adım"]).unwrap(), ["Adım: Ali"]);
        memory.remember_all(&secret[..1]).unwrap();
        assert_eq!(memory.headed(&["Adım"]).unwrap(), ["Adım: Ayşe"]);
    }

    #[test]
    fn remember_recall_and_forget() {
        let m = memory();
        m.remember(Kind::Fact, "kedimin adı Pamuk").unwrap();
        m.remember(Kind::Preference, "çayı şekersiz içerim")
            .unwrap();
        assert_eq!(
            texts(&m.recall("kedim ne", 5).unwrap()),
            ["kedimin adı Pamuk"]
        );
        assert_eq!(
            m.forget(Target::Query("kedimin adı")).unwrap().as_deref(),
            Some("kedimin adı Pamuk")
        );
        assert!(m.recall("kedim", 5).unwrap().is_empty());
        assert_eq!(m.forget(Target::Query("kedim")).unwrap(), None);
        m.remember(Kind::Fact, "kedim Pamuk").unwrap();
        m.remember(Kind::Fact, "kedim köpek sever").unwrap();
        assert_eq!(
            m.forget(Target::Query("kedim Pamuk")).unwrap().as_deref(),
            Some("kedim Pamuk")
        );
        m.forget(Target::Query("köpek")).unwrap();
        assert_eq!(m.recent_facts(5).unwrap().1, 1);
        assert_eq!(
            m.forget(Target::Last).unwrap().as_deref(),
            Some("çayı şekersiz içerim")
        );
    }

    #[test]
    fn forgetting_never_guesses_between_facts() {
        let m = memory();
        m.remember(Kind::Fact, "iş adresim Levent").unwrap();
        // The short word counts, so the other address is not taken.
        assert_eq!(m.forget(Target::Query("ev adresim")).unwrap(), None);
        m.remember(Kind::Fact, "ev adresim Moda").unwrap();
        let unclear = m.forget(Target::Query("adresim"));
        assert!(matches!(unclear, Err(Error::Unclear(found)) if found.len() == 2));
        assert_eq!(m.recent_facts(5).unwrap().1, 2);
        assert_eq!(
            m.forget(Target::Query("benim ev adresim"))
                .unwrap()
                .as_deref(),
            Some("ev adresim Moda")
        );
        // The exact words pick a fact another one also holds.
        m.remember(Kind::Fact, "kedim Pamuk").unwrap();
        m.remember(Kind::Fact, "kedim Pamuk hasta").unwrap();
        assert_eq!(
            m.forget(Target::Query("Kedim Pamuk")).unwrap().as_deref(),
            Some("kedim Pamuk")
        );
        assert_eq!(m.forget(Target::Query("ve bu")).unwrap(), None);
        assert_eq!(m.recent_facts(5).unwrap().1, 2);
        // One fact that only starts alike is named, not deleted.
        m.remember(Kind::Fact, "karanfil severim").unwrap();
        m.remember(Kind::Fact, "adana kebabı severim").unwrap();
        for query in ["karanlık", "ada"] {
            let unclear = m.forget(Target::Query(query));
            assert!(
                matches!(unclear, Err(Error::Unclear(found)) if found.len() == 1),
                "{query}"
            );
        }
        m.remember(Kind::Fact, "karanlıktan korkarım").unwrap();
        assert_eq!(
            m.forget(Target::Query("karanlığı")).unwrap().as_deref(),
            Some("karanlıktan korkarım")
        );
        assert_eq!(m.recent_facts(5).unwrap().1, 4);
    }

    #[test]
    fn a_word_does_not_delete_the_lone_fact_about_a_longer_one() {
        let m = memory();
        m.remember(Kind::Fact, "kapıcı Ali").unwrap();
        let unsure = m.forget(Target::Query("kapı"));
        assert!(!matches!(unsure, Ok(Some(_))), "{unsure:?}");
        assert_eq!(m.recent_facts(5).unwrap().1, 1);
        // An ending still leaves it the same word.
        for (asked, word) in [
            ("kapı", "kapılarında"),
            ("kedimin", "kedim"),
            ("adresimdeki", "adresim"),
            ("karanlığı", "karanlıktan"),
        ] {
            assert!(same_word(asked, word), "{asked} {word}");
        }
        // Nor may both merely start alike.
        m.remember(Kind::Fact, "yazlıkçı Veli").unwrap();
        let unsure = m.forget(Target::Query("yazlığı"));
        assert!(!matches!(unsure, Ok(Some(_))), "{unsure:?}");
        for (asked, word) in [
            ("karanlığı", "karanlıktan"),
            ("arabanız", "arabanın"),
            ("kahvemi", "kahveyi"),
            ("kitabı", "kitapta"),
        ] {
            assert!(same_word(asked, word), "{asked} {word}");
        }
        for (asked, word) in [
            ("kapı", "kapıcı"),
            ("kapıcı", "kapı"),
            ("masa", "masal"),
            ("kapıyı", "kapıcı"),
            ("kitaplığı", "kitapçı"),
            ("yazlığı", "yazlıkçı"),
        ] {
            assert!(!same_word(asked, word), "{asked} {word}");
        }
    }

    #[test]
    fn a_softened_or_longer_word_finds_the_plain_one() {
        let m = memory();
        for (fact, asked) in [
            ("masada bir kitap var", "kitabı"),
            ("sevdiğim renk mavi", "rengi"),
            ("bahçede bir ağaç var", "ağacı"),
            ("doğum günü 3 mayıs", "doğum günümü"),
            ("köpek Karabaş", "köpeği"),
        ] {
            m.remember(Kind::Fact, fact).unwrap();
            let gone = m.forget(Target::Query(asked)).unwrap();
            assert_eq!(gone.as_deref(), Some(fact), "{asked}");
        }
        for fact in ["karda yürümeyi severim", "rende mutfakta", "ağabeyim Ali"] {
            m.remember(Kind::Fact, fact).unwrap();
        }
        m.remember(Kind::Fact, "kale yakında").unwrap();
        for asked in ["kartı", "rengi", "ağacı", "kalem"] {
            assert_eq!(m.forget(Target::Query(asked)).unwrap(), None, "{asked}");
        }
        assert_eq!(m.recent_facts(5).unwrap().1, 4);
        // Two that fit are asked about.
        m.remember(Kind::Fact, "renk mavi").unwrap();
        m.remember(Kind::Fact, "renk yeşil").unwrap();
        let unclear = m.forget(Target::Query("rengi"));
        assert!(matches!(unclear, Err(Error::Unclear(found)) if found.len() == 2));
        assert_eq!(m.recent_facts(9).unwrap().1, 6);
    }

    #[test]
    fn names_told_apart_by_a_sign_are_two_subjects() {
        let m = memory();
        for text in ["C++ öğreniyorum", "C# öğreniyorum", "C öğreniyorum"] {
            m.remember(Kind::Fact, text).unwrap();
        }
        assert_eq!(m.recent_facts(9).unwrap().1, 3);
    }

    #[test]
    fn a_fact_on_the_same_subject_supersedes_the_old_one() {
        let m = memory();
        let old = m
            .remember(Kind::Preference, "favori rengim mavi olsun artık")
            .unwrap();
        let new = m
            .remember(Kind::Preference, "favori rengim kırmızı olsun artık")
            .unwrap();
        assert_ne!(old, new);
        let found = m.recall("favori rengim", 5).unwrap();
        assert_eq!(texts(&found), ["favori rengim kırmızı olsun artık"]);
        // Kept, only not recalled.
        let kept: i64 = m
            .conn()
            .query_row(
                "SELECT count(*) FROM facts WHERE superseded_by = ?1",
                [new],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, 1);
        // A subject marked with ":" is exact.
        let meeting = m
            .remember(Kind::Date, "yarın saat 10'da toplantı var")
            .unwrap();
        let dentist = m
            .remember(Kind::Date, "yarın saat 15'te dişçi randevum var")
            .unwrap();
        assert_ne!(meeting, dentist);
        assert_eq!(m.recall("toplantı dişçi", 5).unwrap().len(), 2);
        m.remember(Kind::Fact, "toplantı: yarın 10").unwrap();
        m.remember(Kind::Fact, "toplantı: cuma 14").unwrap();
        let found = m.recall("toplantı", 5).unwrap();
        assert!(texts(&found).contains(&"toplantı: cuma 14"));
        assert!(!texts(&found).contains(&"toplantı: yarın 10"));
        // Forgetting the new fact takes the ones it replaced along.
        m.forget(Target::Id(new)).unwrap();
        assert!(m.recall("favori rengim", 5).unwrap().is_empty());
    }

    /// What is recalled after `facts` were told in this order, the newest first.
    fn told(kind: Kind, facts: &[&str]) -> Vec<String> {
        let m = memory();
        for fact in facts {
            m.remember(kind, fact).unwrap();
        }
        let (left, _) = m.recent_facts(9).unwrap();
        left.into_iter().map(|item| item.text).collect()
    }

    #[test]
    fn two_things_liked_most_are_two_subjects_and_forgetting_one_keeps_the_other() {
        let m = memory();
        let (colour, food) = ("en çok mavi rengi seviyorum", "en çok pizzayı seviyorum");
        m.remember(Kind::Preference, colour).unwrap();
        m.remember(Kind::Preference, food).unwrap();
        assert_eq!(texts(&m.recall("mavi", 5).unwrap()), [colour]);
        let gone = m.forget(Target::Query("pizzayı")).unwrap();
        assert_eq!(gone.as_deref(), Some(food));
        assert_eq!(texts(&m.recent_facts(5).unwrap().0), [colour]);
        for (first, second) in [
            ("en sevdiğim renk mavi", "en sevdiğim yemek mantı"),
            ("ben en çok çayı severim", "ben en çok kediyi severim"),
            ("en çok pizza yemeyi severim", "en çok mantı yemeyi severim"),
            (
                "en sevdiğim bilgisayar oyunu Hades",
                "en sevdiğim bilgisayar markası Asus",
            ),
        ] {
            let left = told(Kind::Preference, &[first, second]);
            assert_eq!(left, [second, first]);
        }
        // A plain fact is only replaced by a favourite of the same kind.
        let brother = [
            "en büyük kardeşim İzmir'de yaşıyor",
            "en büyük kardeşim doktor oldu artık",
        ];
        assert_eq!(told(Kind::Fact, &brother).len(), 2);
    }

    #[test]
    fn a_new_favourite_replaces_the_old_one_of_its_kind() {
        for (old, new) in [
            ("en sevdiğim renk mavi", "en sevdiğim renk yeşil"),
            ("en sevdiğim renk mavi", "benim en sevdiğim renk koyu mavi"),
            ("en sevdiğim renk mavi", "en çok sevdiğim renk artık yeşil"),
            ("en beğendiğim dizi Dark", "en beğendiğim dizi Breaking Bad"),
        ] {
            // The hub takes these for plain facts, as no verb says "seviyorum".
            for kind in [Kind::Fact, Kind::Preference] {
                assert_eq!(told(kind, &[old, new]), [new], "{kind:?}");
            }
        }
        for (old, new) in [
            (
                "en çok mavi rengi seviyorum",
                "en çok yeşil rengi seviyorum",
            ),
            ("en çok pizzayı seviyorum", "ben en çok pizzayı severim"),
        ] {
            assert_eq!(told(Kind::Preference, &[old, new]), [new]);
        }
    }

    #[test]
    fn a_memory_of_an_older_nyx_gets_its_hidden_favourites_back() {
        let m = memory();
        let old = |id: i64, text: &str, by: Option<i64>| {
            m.conn()
                .execute(
                    "INSERT INTO facts(id, kind, text, subject, created, updated, superseded_by) \
                     VALUES (?1, 'preference', ?2, 'en çok', 1, ?1, ?3)",
                    params![id, text, by],
                )
                .unwrap();
        };
        old(1, "en çok mavi rengi seviyorum", Some(3));
        old(2, "en çok yeşil rengi seviyorum", Some(3));
        old(3, "en çok pizzayı seviyorum", None);
        resubject(&mut m.conn()).unwrap();
        let (left, total) = m.recent_facts(5).unwrap();
        assert_eq!(
            texts(&left),
            ["en çok pizzayı seviyorum", "en çok yeşil rengi seviyorum"]
        );
        assert_eq!(total, 2);
        m.forget(Target::Id(3)).unwrap();
        assert_eq!(m.recent_facts(5).unwrap().1, 1);
    }

    #[test]
    fn the_same_fact_twice_is_one_and_short_ones_do_not_replace_each_other() {
        let m = memory();
        let a = m.remember(Kind::Fact, "kedim Pamuk").unwrap();
        assert_eq!(m.remember(Kind::Fact, "  kedim   Pamuk ").unwrap(), a);
        m.remember(Kind::Fact, "kedim Boncuk").unwrap();
        assert_eq!(m.recent_facts(5).unwrap().1, 2);
        assert!(matches!(m.remember(Kind::Fact, "   "), Err(Error::Empty)));
        assert!(matches!(
            m.remember(Kind::Fact, &"a ".repeat(MAX_TEXT)),
            Err(Error::TooLong)
        ));
    }

    #[test]
    fn full_text_search_ignores_case_diacritics_and_endings() {
        let m = memory();
        m.remember(Kind::Project, "Şimşek projesi Cuma teslim edilecek")
            .unwrap();
        for q in ["simsek", "ŞİMŞEK nedir", "projesinin teslimi", "teslim"] {
            assert_eq!(m.recall(q, 5).unwrap().len(), 1, "{q}");
        }
        // Quotes and operators are only words.
        assert!(
            m.recall("\"; DROP TABLE facts; -- OR NOT *", 5)
                .unwrap()
                .is_empty()
        );
        assert_eq!(m.recent_facts(5).unwrap().1, 1);
    }

    #[test]
    fn a_word_with_a_dotless_i_is_found_however_it_was_written() {
        for (fact, asked) in [
            ("Iğdır'da doğdum", "Iğdır"),
            ("Iğdır'da doğdum", "ığdır"),
            ("Işıklar salonda", "ışık"),
            ("KIRMIZI araba benim", "kırmızı araba"),
            ("arabam kırmızı", "KIRMIZI"),
            ("wifi modem dolapta", "WIFI"),
            ("şirketteki maxım bozuldu", "maxım"),
        ] {
            let m = memory();
            m.remember(Kind::Fact, fact).unwrap();
            assert_eq!(texts(&m.recall(asked, 5).unwrap()), [fact], "{asked}");
        }
        let m = memory();
        m.remember(Kind::Fact, "Iğdır'da doğdum").unwrap();
        m.remember(Kind::Fact, "KIRMIZI araba benim").unwrap();
        for (asked, fact) in [
            ("Iğdır", "Iğdır'da doğdum"),
            ("kırmızı araba", "KIRMIZI araba benim"),
        ] {
            let gone = m.forget(Target::Query(asked)).unwrap();
            assert_eq!(gone.as_deref(), Some(fact), "{asked}");
        }
    }

    #[test]
    fn a_dotless_i_finds_no_word_with_a_dotted_one() {
        for (fact, asked) in [
            (
                "iki kişilik otel odası ayırttım",
                "kış lastiği ne zaman takılır",
            ),
            ("işim gereği Bolu'da kalıyorum", "ısı pompası nedir"),
            ("şikayetim var komşudan", "sık idrara çıkma"),
            ("kiraz alerjim var", "kır çiçekleri"),
            ("kiraz alerjim var", "KIR ÇİÇEKLERİ"),
        ] {
            let m = memory();
            m.remember(Kind::Fact, fact).unwrap();
            m.log_episode(Role::Nyx, fact, "s1").unwrap();
            assert_eq!(texts(&m.recall(asked, 5).unwrap()), [""; 0], "{asked}");
            assert_eq!(m.context(asked, 5, 600).unwrap(), [""; 0], "{asked}");
        }
        let m = memory();
        m.remember(Kind::Fact, "kiraz severim").unwrap();
        assert_eq!(m.forget(Target::Query("kıra")).unwrap(), None);
        // Those that only look alike take no place from the one that is meant.
        for i in 0..20 {
            m.remember(Kind::Fact, &format!("kişilik {i}")).unwrap();
        }
        m.remember(Kind::Fact, "bu yılın en uzun mevsimi olan KIŞ geldi")
            .unwrap();
        let found = m.recall("kış", 1).unwrap();
        assert_eq!(texts(&found), ["bu yılın en uzun mevsimi olan KIŞ geldi"]);
    }

    #[test]
    fn a_clock_or_an_address_does_not_name_the_subject() {
        for (first, second) in [
            (
                "yarın saat 10:30'da dişçi",
                "yarın saat 10:45'te toplantı var",
            ),
            (
                "site https://a.example?v=1 güzel",
                "site https://a.example?v=2 kötü",
            ),
        ] {
            let m = memory();
            m.remember(Kind::Date, first).unwrap();
            m.remember(Kind::Date, second).unwrap();
            assert_eq!(m.recent_facts(5).unwrap().1, 2, "{second}");
        }
        for (first, second) in [
            (
                "hafta içi 07:30'da uyanmayı severim",
                "hafta içi 23:00'te yatmayı severim",
            ),
            (
                "hafta içi 07:30'da uyanmayı severim",
                "hafta içi evde çalışmayı tercih ederim",
            ),
            (
                "her sabah 08:00'de kahve içmeyi severim",
                "her sabah 09:15'te yürümeyi severim",
            ),
            (
                "favori ekran oranım 16:9 olsun",
                "favori ekran rengim mavi olsun",
            ),
        ] {
            let m = memory();
            m.remember(Kind::Preference, first).unwrap();
            m.remember(Kind::Preference, second).unwrap();
            assert_eq!(m.recent_facts(5).unwrap().1, 2, "{second}");
        }
        for (first, second) in [
            ("site=https://a.example", "site=https://b.example"),
            ("site:https://a.example", "site:https://b.example"),
            ("oda 2:5", "oda 2:7"),
            ("toplantı: 10:30", "toplantı: 11:45"),
            ("saat 10: dişçi", "saat 10: berber"),
            ("şehir=Ankara", "şehir=İzmir"),
            ("kat:3", "kat:4"),
        ] {
            let m = memory();
            m.remember(Kind::Fact, first).unwrap();
            m.remember(Kind::Fact, second).unwrap();
            let (left, _) = m.recent_facts(5).unwrap();
            assert_eq!(texts(&left), [second]);
        }
    }

    #[test]
    fn episodes_are_found_after_facts_and_bounded() {
        let m = memory();
        m.remember(Kind::Fact, "balkon çiçekleri sabah sulanır")
            .unwrap();
        for i in 0..20 {
            m.log_episode(Role::User, &format!("balkon notu {i}"), "s1")
                .unwrap();
        }
        let found = m.recall("balkon", 4).unwrap();
        assert_eq!(found.len(), 4);
        assert_eq!(found[0].source, Source::Fact(Kind::Fact));
        assert_eq!(m.recall("balkon", 1000).unwrap().len(), MAX_RECALL);
        assert!(m.recall("balkon", 0).unwrap().is_empty());
    }

    #[test]
    fn prune_drops_old_and_extra_episodes_but_never_facts() {
        let m = memory();
        m.remember(Kind::Fact, "eski ama kalıcı bilgi").unwrap();
        for i in 0..10 {
            m.log_episode(Role::Nyx, &format!("konuşma {i}"), "s1")
                .unwrap();
        }
        m.conn()
            .execute("UPDATE episodes SET time = 0 WHERE id <= 3", [])
            .unwrap();
        m.conn()
            .execute("UPDATE facts SET created = 0, updated = 0", [])
            .unwrap();
        assert_eq!(m.prune(EPISODE_DAYS, 100).unwrap(), 3);
        assert_eq!(m.prune(EPISODE_DAYS, 4).unwrap(), 3);
        let left: i64 = m
            .conn()
            .query_row("SELECT count(*) FROM episodes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 4);
        assert_eq!(m.prune(0, 0).unwrap(), 4);
        assert_eq!(m.recent_facts(5).unwrap().1, 1);
        // The index went with the rows.
        assert!(m.recall("konuşma", 5).unwrap().is_empty());
    }

    fn picked(entry: &Entry) -> Picked {
        Picked {
            id: entry.id,
            talk: matches!(entry.origin, Origin::Said(_)),
            text: entry.text.clone(),
        }
    }

    fn listed(m: &Memory, query: &str) -> Vec<String> {
        let (all, total) = m.list(query, MAX_LISTED).unwrap();
        assert_eq!(all.len(), total);
        all.into_iter().map(|e| e.text).collect()
    }

    #[test]
    fn the_list_has_the_pinned_first_and_says_where_each_came_from() {
        let m = memory();
        m.remember(Kind::Fact, "kedimin adı Pamuk").unwrap();
        m.remember(Kind::Preference, "çayı şekersiz içerim")
            .unwrap();
        m.log_episode(Role::User, "IŞIĞI kıs", "s1").unwrap();
        m.log_episode(Role::Nyx, "Kıstım.", "s1").unwrap();
        let (all, total) = m.list("", MAX_LISTED).unwrap();
        assert_eq!(total, 4);
        let origins: Vec<Origin> = all.iter().map(|e| e.origin).collect();
        assert_eq!(
            origins,
            [
                Origin::Told(Kind::Preference),
                Origin::Told(Kind::Fact),
                Origin::Said(Role::Nyx),
                Origin::Said(Role::User)
            ]
        );
        assert!(m.pin(&picked(&all[3]), true).unwrap());
        assert_eq!(listed(&m, "")[0], "IŞIĞI kıs");
        // Any part counts, in Turkish letters; a mark is no syntax.
        assert_eq!(listed(&m, " ışığı "), ["IŞIĞI kıs"]);
        assert_eq!(listed(&m, "amuk"), ["kedimin adı Pamuk"]);
        assert!(listed(&m, "%").is_empty() && listed(&m, "\" OR").is_empty());
        let (some, total) = m.list("", 1).unwrap();
        assert_eq!((some.len(), total), (1, 4));
    }

    #[test]
    fn a_clean_up_takes_nothing_that_is_pinned() {
        let m = memory();
        for i in 0..6 {
            m.log_episode(Role::User, &format!("konuşma {i}"), "s1")
                .unwrap();
        }
        let (all, _) = m.list("konuşma 0", 1).unwrap();
        assert!(m.pin(&picked(&all[0]), true).unwrap());
        assert_eq!(m.prune(EPISODE_DAYS, 2).unwrap(), 3);
        m.conn()
            .execute("UPDATE episodes SET time = 0", [])
            .unwrap();
        assert_eq!(m.prune(1, 100).unwrap(), 2);
        assert_eq!(listed(&m, ""), ["konuşma 0"]);

        // Neither does a new fact on the same subject, whatever is opened later.
        m.remember(Kind::Fact, "doktor: Ayla").unwrap();
        let (all, _) = m.list("doktor", 1).unwrap();
        m.pin(&picked(&all[0]), true).unwrap();
        m.remember(Kind::Fact, "doktor: Bora").unwrap();
        m.remember(Kind::Fact, "doktor: Can").unwrap();
        assert_eq!(listed(&m, "doktor"), ["doktor: Ayla", "doktor: Can"]);
        m.conn()
            .execute("UPDATE facts SET subject = 'x'", [])
            .unwrap();
        resubject(&mut m.conn()).unwrap();
        assert_eq!(listed(&m, "doktor"), ["doktor: Ayla", "doktor: Can"]);
        // Let go, it is as any other again.
        let (all, _) = m.list("Ayla", 1).unwrap();
        assert!(m.pin(&picked(&all[0]), false).unwrap());
        m.remember(Kind::Fact, "doktor: Deniz").unwrap();
        assert_eq!(listed(&m, "doktor"), ["doktor: Deniz"]);
    }

    #[test]
    fn only_so_much_talk_can_be_pinned() {
        let m = memory();
        for i in 0..=MAX_PINS {
            m.log_episode(Role::User, &format!("konuşma {i}"), "s1")
                .unwrap();
        }
        m.conn()
            .execute("UPDATE episodes SET pinned = 1 WHERE id > 1", [])
            .unwrap();
        let (last, _) = m.list("konuşma 0", 1).unwrap();
        assert!(matches!(m.pin(&picked(&last[0]), true), Err(Error::Pins)));
        let (first, _) = m.list("", 1).unwrap();
        assert!(m.pin(&picked(&first[0]), true).unwrap(), "pinned already");
        assert!(m.pin(&picked(&first[0]), false).unwrap());
        assert!(m.pin(&picked(&last[0]), true).unwrap());
    }

    #[test]
    fn an_edit_is_checked_and_found_by_its_new_words() {
        let m = memory();
        m.remember(Kind::Fact, "kedimin adı Pamuk").unwrap();
        m.remember(Kind::Fact, "köpeğimin adı Karabaş").unwrap();
        m.log_episode(Role::User, "saat kaç", "s1").unwrap();
        let (all, _) = m.list("kedimin", 1).unwrap();
        let cat = picked(&all[0]);
        assert!(matches!(m.edit(&cat, "  "), Err(Error::Empty)));
        assert!(matches!(
            m.edit(&cat, "wifi şifresi kedi1234"),
            Err(Error::Secret)
        ));
        assert!(matches!(
            m.edit(&cat, &"a ".repeat(MAX_TEXT)),
            Err(Error::TooLong)
        ));
        assert!(matches!(
            m.edit(&cat, "köpeğimin adı Karabaş"),
            Err(Error::Known)
        ));
        assert_eq!(listed(&m, "kedimin"), ["kedimin adı Pamuk"]);
        assert!(m.edit(&cat, "kedimin adı\nBoncuk").unwrap());
        assert_eq!(
            texts(&m.recall("boncuk", 5).unwrap()),
            ["kedimin adı Boncuk"]
        );
        assert!(m.recall("pamuk", 5).unwrap().is_empty());
        // What the page still showed is gone, so nothing is changed by it.
        assert!(!m.edit(&cat, "kedimin adı Tekir").unwrap());
        assert!(!m.pin(&cat, true).unwrap() && !m.delete(&cat).unwrap());
        let (talk, _) = m.list("saat", 1).unwrap();
        assert!(!m.edit(&picked(&talk[0]), "saat üç").unwrap());
    }

    #[test]
    fn one_delete_takes_one_entry_and_never_one_that_got_its_id() {
        let m = memory();
        m.remember(Kind::Fact, "doktor: Ayla").unwrap();
        m.remember(Kind::Fact, "doktor: Bora").unwrap();
        m.log_episode(Role::User, "doktor kim", "s1").unwrap();
        let (all, _) = m.list("Bora", 1).unwrap();
        let old = picked(&all[0]);
        assert!(m.delete(&old).unwrap());
        assert_eq!(listed(&m, ""), ["doktor kim"]);
        let left: i64 = m
            .conn()
            .query_row("SELECT count(*) FROM facts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0, "what it replaced went too");
        m.remember(Kind::Fact, "ilk").unwrap();
        m.remember(Kind::Fact, "yeni bilgi").unwrap();
        let (all, _) = m.list("yeni", 1).unwrap();
        assert_eq!(all[0].id, old.id, "SQLite gave the id anew");
        assert!(!m.delete(&old).unwrap());
        assert_eq!(listed(&m, "yeni"), ["yeni bilgi"]);
    }

    #[test]
    fn a_database_of_an_older_nyx_gets_its_pins() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(
            "INSERT INTO facts(kind, text, subject, created, updated) \
             VALUES ('fact', 'kedim Pamuk', 'kedim pamuk', 1, 1)",
        )
        .unwrap();
        add_pins(&mut conn).unwrap();
        let m = Memory::init(conn).unwrap();
        let (all, _) = m.list("", 5).unwrap();
        assert!(!all[0].pinned && m.pin(&picked(&all[0]), true).unwrap());
    }

    #[test]
    fn secrets_are_never_kept() {
        let m = memory();
        for text in [
            "wifi şifresi kedi1234",
            "şifrem 4455",
            "parola: abc",
            "my password is hunter2",
            "api key sk-live-abcdef",
            "token abc",
            "güvenlik kodu 482913",
            "kodum 472193",
            "pin 4721",
            "sk-proj-abcdefghijklmnop",
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "kedi1234 şifrem",
            "kedi1234 wifi şifresi",
            "4455 benim parolam",
            "pamuk şifrem",
            "pamuk benim parolam",
            "hunter2 is my password",
            "tiger is my password",
            "482913 güvenlik kodu",
            "4721 pin",
            "4721 kodum",
            "pamuk benim şifremdir",
            "kedi1234 api anahtarım",
            "pamuk wifi şifresi",
            "pamuk evin wifi şifresi",
            "Pamuk modemin parolasıdır",
            "tiger is the wifi password",
            "482913 onay kodu geldi",
            "4721 kodum bu",
            "kart numaram 4111 1111 1111 1111",
            "bunu al Zm9vYmFyMTIzNDU2Nzg5MDEyMzQ1Njc4OTAx",
            "-----BEGIN PRIVATE KEY-----",
            "anahtar:-----BEGIN OPENSSH PRIVATE KEY----- abc",
            "aydın wifi şifresi",
            "Aydın wi-fi şifresi",
            "yasemin evin wifi şifresi",
            "emin wifi şifresi",
            "aydın wifi şifresi pamuk",
            "Aydın Wi-Fi şifresi pamuk",
            "anne wifi şifresi",
            "pamuk annemin wifi şifresi",
            "annemin wifi şifresi pamuk",
            "evimizin wifi şifresi pamuk",
        ] {
            assert!(looks_secret(text), "{text}");
            assert!(
                matches!(m.remember(Kind::Fact, text), Err(Error::Secret)),
                "{text}"
            );
            assert!(!m.log_episode(Role::User, text, "s1").unwrap(), "{text}");
        }
        for text in [
            "kedimin adı Pamuk",
            "saat üçte toplantı var",
            "2025 yılında taşındım",
            "api tasarımı yapıyorum",
            "yeni bir parola",
            "3 kez şifre",
            "wifi şifresi",
            "evin wifi şifresi",
            "Ahmet'in wifi şifresi",
            "yeni modemin parolası",
            "Ayşe'nin wi-fi şifresi",
            "evimin wifi şifresi",
            "telefonumun şifresi",
            "e-postanın şifresi",
            "hesabımın şifresi",
            "evimizin wifi şifresi",
            "modemimizin şifresi",
            "ofisimizin şifresi",
            "internetimizin şifresi",
            "telefonunuzun şifresi",
            "annemin wifi şifresi",
            "annesinin şifresi",
            "babamın şifresi",
            "kardeşimin telefonunun şifresi",
            "Eşimin wi-fi şifresi",
            "komşunun wifi şifresi",
            "komşuların wifi şifresi",
            "otelin wifi şifresi",
            "okulun wifi şifresi",
            "şirketin wifi şifresi",
            "ofisin wifi şifresi",
            "misafirin wifi şifresi",
            "misafirlerin wifi şifresi",
            "2025 bütçesi için onay bekliyorum",
            "1500 lira onay bekliyor",
            "5000 sms hakkım var",
            "2024 sonunda güvenlik kamerası aldım",
            "2023 yılında kod yazmaya başladım",
            "İstanbul çok güzel bir şehir",
        ] {
            assert!(!looks_secret(text), "{text}");
        }
        let (facts, _) = m.recent_facts(5).unwrap();
        assert!(facts.is_empty());
        let rows: i64 = m
            .conn()
            .query_row("SELECT count(*) FROM episodes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
        // Even the cut of a long episode is judged whole.
        let long = format!("{} şifre abc", "x ".repeat(MAX_TEXT));
        assert!(!m.log_episode(Role::User, &long, "s1").unwrap());
    }

    #[test]
    fn forget_all_empties_everything() {
        let m = memory();
        m.remember(Kind::Fact, "kedimin adı Pamuk").unwrap();
        m.log_episode(Role::User, "kedim hasta", "s1").unwrap();
        m.forget_all().unwrap();
        assert!(m.recall("kedim", 5).unwrap().is_empty());
        assert_eq!(m.recent_facts(5).unwrap().1, 0);
        // Still usable.
        m.remember(Kind::Fact, "yeni bilgi").unwrap();
        assert_eq!(m.recall("bilgi", 5).unwrap().len(), 1);
    }

    #[test]
    fn forget_all_leaves_no_trace_in_the_files() {
        let dir = std::env::temp_dir().join(format!("nyx-memory-wipe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("memory.db");
        let m = Memory::open(&path).unwrap();
        m.remember(Kind::Fact, "kedimin adı Zeytinburnu").unwrap();
        m.log_episode(Role::User, "kedim Zeytinburnu hasta", "s1")
            .unwrap();
        m.forget_all().unwrap();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            assert!(!bytes.windows(10).any(|w| w == b"Zeytinburn"));
        }
        drop(m);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Whether a file of `dir` holds the word every test here deletes.
    fn traced(dir: &Path) -> bool {
        std::fs::read_dir(dir).unwrap().any(|entry| {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            // The search tables have it in small letters.
            bytes
                .to_ascii_lowercase()
                .windows(10)
                .any(|w| w == b"zeytinburn")
        })
    }

    /// An empty folder for the files of one test.
    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-memory-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn one_deleted_or_edited_entry_leaves_no_trace_in_the_files() {
        for way in ["delete", "talk", "edit", "forget"] {
            let dir = folder(way);
            let m = Memory::open(&dir.join("memory.db")).unwrap();
            for i in 0..30 {
                m.remember(Kind::Fact, &format!("konu{i} değer")).unwrap();
                m.log_episode(Role::User, &format!("söz {i}"), "s1")
                    .unwrap();
            }
            let text = "kedimin adı Zeytinburnu";
            let talk = way == "talk";
            if talk {
                m.log_episode(Role::User, text, "s1").unwrap();
            } else {
                m.remember(Kind::Fact, text).unwrap();
            }
            let id = m.conn().last_insert_rowid();
            assert!(traced(&dir));
            let text = text.to_owned();
            let entry = Picked { id, talk, text };
            assert!(match way {
                "edit" => m.edit(&entry, "kedimin adı Pamuk").unwrap(),
                "forget" => m.forget(Target::Id(id)).unwrap().is_some(),
                _ => m.delete(&entry).unwrap(),
            });
            assert!(!traced(&dir), "{way}");
            // The search still finds what is left.
            assert_eq!(m.recall("konu7", 5).unwrap().len(), 1, "{way}");
            drop(m);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_link_with_a_password_is_a_secret() {
        for text in [
            "postgres://ali:pamuk@db.ev/liste",
            "sunucum (ftp://ali:pamuk@10.0.0.2)",
        ] {
            assert!(looks_secret(text), "{text}");
        }
        for text in [
            "https://site.com:8080/yol",
            "https://site.com/@ali:1",
            "ssh://git@site.com/depo",
            "ali@site.com",
        ] {
            assert!(!looks_secret(text), "{text}");
        }
    }

    #[test]
    fn a_pin_is_a_secret_in_each_of_its_forms() {
        for text in [
            "kart pinim 1234, nasıl değiştiririm?",
            "kartımın pini 1234",
            "pinimi 4321 yaptım",
            "pinimiz 1234",
            "1234 kart pinim",
        ] {
            assert!(looks_secret(text), "{text}");
        }
        for text in ["ping 1234", "pingim 1234 ms", "kart pinimi unuttum"] {
            assert!(!looks_secret(text), "{text}");
        }
    }

    #[test]
    fn a_crash_after_a_delete_leaves_no_trace_once_it_is_opened_again() {
        let (dir, crashed) = (folder("live"), folder("crashed"));
        let m = Memory::open(&dir.join("memory.db")).unwrap();
        m.remember(Kind::Fact, "kedimin adı Zeytinburnu").unwrap();
        // The delete without what empties the log after it.
        m.conn().execute_batch("DELETE FROM facts;").unwrap();
        for file in std::fs::read_dir(&dir).unwrap() {
            let file = file.unwrap();
            std::fs::copy(file.path(), crashed.join(file.file_name())).unwrap();
        }
        assert!(traced(&crashed));
        let again = Memory::open(&crashed.join("memory.db")).unwrap();
        assert!(!traced(&crashed));
        drop((m, again));
        for dir in [dir, crashed] {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn what_was_deleted_before_is_cleared_once() {
        let dir = folder("old");
        let path = dir.join("memory.db");
        let old = Connection::open(&path).unwrap();
        old.execute_batch(SCHEMA).unwrap();
        old.execute_batch(
            "INSERT INTO facts(kind, text, subject, created, updated) VALUES \
             ('fact', 'kedimin adı Zeytinburnu', 'kedi', 1, 1), ('fact', 'konu7 değer', 'konu', 1, 1);
             DELETE FROM facts WHERE id = 1;",
        )
        .unwrap();
        drop(old);
        assert!(traced(&dir));
        let m = Memory::open(&path).unwrap();
        assert!(!traced(&dir));
        assert_eq!(m.recall("konu7", 5).unwrap().len(), 1);
        drop(m);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replaced_facts_do_not_fill_the_memory() {
        let m = memory();
        for i in 0..MAX_FACTS + 5 {
            m.remember(Kind::Fact, &format!("sayaç: {i}")).unwrap();
        }
        assert_eq!(m.recent_facts(1).unwrap().1, 1);
        for i in 0..MAX_FACTS - 1 {
            m.remember(Kind::Fact, &format!("konu{i} değer")).unwrap();
        }
        assert!(matches!(
            m.remember(Kind::Fact, "bir tane daha"),
            Err(Error::Full)
        ));
    }

    #[test]
    fn context_is_capped_in_items_and_bytes_and_skips_the_question_itself() {
        let m = memory();
        for i in 0..30 {
            m.remember(
                Kind::Fact,
                &format!("lamba notu {i}: {}", "çok uzun ayrıntı ".repeat(10)),
            )
            .unwrap();
        }
        m.log_episode(Role::User, "lamba nerede", "s1").unwrap();
        let out = m.context("lamba nerede", 5, 400).unwrap();
        assert!(out.len() <= 5 && !out.is_empty());
        assert!(out.iter().all(|t| t.chars().count() <= ITEM_CHARS));
        assert!(out.iter().map(String::len).sum::<usize>() <= 400);
        assert!(!out.iter().any(|t| t == "lamba nerede"));
        assert!(m.context("lamba", 5, 0).unwrap().is_empty());
    }

    #[test]
    fn the_file_database_survives_a_reopen() {
        let dir = std::env::temp_dir().join(format!("nyx-memory-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("memory.db");
        Memory::open(&path)
            .unwrap()
            .remember(Kind::Rule, "geceleri sessiz ol")
            .unwrap();
        let again = Memory::open(&path).unwrap();
        assert_eq!(
            texts(&again.recall("sessiz", 5).unwrap()),
            ["geceleri sessiz ol"]
        );
        drop(again);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
