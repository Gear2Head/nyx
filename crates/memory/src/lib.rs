//! Nyx's memory: what the user told her to remember and what was said, in one SQLite file on this
//! computer. No audio and nothing from Kübra is ever given to it (the hub never hands it any), and
//! text that looks like a credential is refused here, whoever asks. Facts are kept until the user
//! forgets them; only the older talk (episodes) is pruned. All SQL takes its values as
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
/// How long an episode is kept, in days.
pub const EPISODE_DAYS: u32 = 180;
/// A recalled item is cut to this many characters in [`Memory::context`].
const ITEM_CHARS: usize = 120;
/// Words of a search kept, and how many characters of each (a rough stem for Turkish endings).
const QUERY_WORDS: usize = 8;
const STEM: usize = 5;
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
    /// The fact that matches the words best.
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

    /// Keeps `text` as a fact and returns its id. The same text again only renews it; a new
    /// fact on the same subject (see [`subject`]) marks the old ones superseded: they stay, but
    /// are not recalled.
    pub fn remember(&self, kind: Kind, text: &str) -> Result<i64, Error> {
        let text = clean(text)?;
        if text.chars().count() > MAX_TEXT {
            return Err(Error::TooLong);
        }
        let now = now();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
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
            tx.commit()?;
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
             WHERE kind = ?2 AND subject = ?3 AND id <> ?1",
            params![id, kind.name(), subject],
        )?;
        tx.commit()?;
        Ok(id)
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
            Target::Query(query) => match match_query(query, " ") {
                None => None,
                Some(q) => tx
                    .query_row(
                        "SELECT f.id, f.text FROM facts_fts JOIN facts f ON f.id = facts_fts.rowid \
                         WHERE facts_fts MATCH ?1 AND f.superseded_by IS NULL \
                         ORDER BY facts_fts.rank LIMIT 1",
                        [q],
                        pair,
                    )
                    .optional()?,
            },
        };
        let Some((id, text)) = found else {
            return Ok(None);
        };
        tx.execute(
            "DELETE FROM facts WHERE id = ?1 OR superseded_by = ?1",
            [id],
        )?;
        tx.commit()?;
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
    /// no error: `false`. Past [`MAX_EPISODES`] the oldest go.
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

    /// Deletes episodes older than `days` and all but the newest `max_rows`; never a fact.
    /// Returns how many went.
    pub fn prune(&self, days: u32, max_rows: usize) -> Result<usize, Error> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let cutoff = now().saturating_sub(i64::from(days) * 86_400);
        let old = tx.execute("DELETE FROM episodes WHERE time < ?1", [cutoff])?;
        let over = trim_episodes(&tx, max_rows)?;
        tx.commit()?;
        Ok(old + over)
    }

    /// What matches `query`, facts first, at most `limit` (and [`MAX_RECALL`]) items.
    pub fn recall(&self, query: &str, limit: usize) -> Result<Vec<Item>, Error> {
        let limit = limit.min(MAX_RECALL);
        let Some(q) = match_query(query, " OR ") else {
            return Ok(Vec::new());
        };
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.conn();
        let mut items = collect(
            &conn,
            "SELECT f.id, f.kind, f.text FROM facts_fts JOIN facts f ON f.id = facts_fts.rowid \
             WHERE facts_fts MATCH ?1 AND f.superseded_by IS NULL \
             ORDER BY facts_fts.rank LIMIT ?2",
            params![q, n(limit)],
        )?;
        if items.len() < limit {
            items.extend(collect(
                &conn,
                "SELECT e.id, 'episode', e.text FROM episodes_fts \
                 JOIN episodes e ON e.id = episodes_fts.rowid \
                 WHERE episodes_fts MATCH ?1 ORDER BY episodes_fts.rank LIMIT ?2",
                params![q, n(limit - items.len())],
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

fn pair(row: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, String)> {
    Ok((row.get(0)?, row.get(1)?))
}

/// Rows of `(id, kind or 'episode', text)`.
fn collect(conn: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<Vec<Item>, Error> {
    let mut stmt = conn.prepare_cached(sql)?;
    let rows = stmt.query_map(args, |row| {
        let kind: String = row.get(1)?;
        Ok(Item {
            id: row.get(0)?,
            source: Kind::from_name(&kind).map_or(Source::Episode, Source::Fact),
            text: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Deletes all but the newest `max_rows` episodes.
fn trim_episodes(conn: &Connection, max_rows: usize) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM episodes WHERE id <= (SELECT id FROM episodes ORDER BY id DESC LIMIT 1 OFFSET ?1)",
        [n(max_rows)],
    )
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

/// What a fact is about: the words before a ":" or "=", else, for a preference only, its first
/// two words. Any other fact is only about itself, so only the same words replace it.
/// shortcut: a word guess, not a parse; a model could name the subject if this misses often.
fn subject(kind: Kind, text: &str) -> String {
    let folded = lower(text);
    if let Some((head, _)) = folded.split_once([':', '=']) {
        let head: Vec<&str> = words(head).collect();
        if !head.is_empty() {
            return head.join(" ");
        }
    }
    let all: Vec<&str> = words(&folded).collect();
    let keep = if kind == Kind::Preference && all.len() > 3 {
        2
    } else {
        all.len()
    };
    all[..keep].join(" ")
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

/// The FTS5 query for `text`: its longer words, each a quoted prefix of their first letters,
/// joined by `join` (" OR " for any, " " for all). Only letters and digits get in, so the text cannot add syntax.
fn match_query(text: &str, join: &str) -> Option<String> {
    let folded = lower(text);
    let mut seen: Vec<String> = Vec::new();
    for word in words(&folded) {
        if word.chars().count() < 3 || COMMON.contains(&word) {
            continue;
        }
        let stem: String = word.chars().take(STEM).collect();
        if !seen.contains(&stem) {
            seen.push(stem);
        }
        if seen.len() == QUERY_WORDS {
            break;
        }
    }
    (!seen.is_empty()).then(|| {
        seen.iter()
            .map(|w| format!("\"{w}\"*"))
            .collect::<Vec<_>>()
            .join(join)
    })
}

/// Whether `text` seems to hold a password, a key, a token or a code: a word like "şifre" with
/// something after it, a known key prefix, a long mixed word or a long run of digits.
pub fn looks_secret(text: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "şifre", "sifre", "parola", "token", "password", "passwd", "secret", "apikey", "otp",
        "bearer",
    ];
    const CODE_OF: &[&str] = &["güvenlik", "doğrulama", "onay", "sms", "pin"];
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
        "-----BEGIN",
    ];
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
        let spoken = (word.starts_with("kod") || CODE_OF.contains(word))
            && list
                .get(i + 1)
                .is_some_and(|next| next.chars().filter(char::is_ascii_digit).count() >= 4);
        let code = CODE_OF.contains(word) && list.get(i + 1).is_some_and(|n| n.starts_with("kod"));
        // "api key 123" has the value two words on.
        if spoken || (keyword && after) || ((api || code) && i + 2 < list.len()) {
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
            "kart numaram 4111 1111 1111 1111",
            "bunu al Zm9vYmFyMTIzNDU2Nzg5MDEyMzQ1Njc4OTAx",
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
