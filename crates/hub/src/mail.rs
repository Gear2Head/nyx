//! "E-posta haberi": tells who wrote and about what when a new e-mail comes to the user's own
//! mailbox. Off until an account is given.
//!
//! It only reads: the inbox is opened with `EXAMINE` and read with `BODY.PEEK`, so nothing is
//! marked, moved or answered, and of a message only the sender and the subject are asked for. The
//! connection is Windows' own TLS on port 993 with Windows' certificate checks; there is no way
//! around either. The account is kept with DPAPI for this Windows user. What a message or the
//! server says is only shown as a text: it never reaches a command, a model, a log or the disk.

use std::{
    cell::RefCell,
    fs, io,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use slint::{Timer, TimerMode};
use windows::{
    Networking::{
        HostName,
        Sockets::{SocketProtectionLevel, StreamSocket},
    },
    Storage::Streams::{Buffer, DataReader, DataWriter, InputStreamOptions},
    Win32::Globalization::{MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar},
    core::HSTRING,
};

use crate::{gate, island, island::clock, shell, system, voice, watch};

/// IMAP with TLS from the first byte.
const PORT: &str = "993";
/// How long an answer, or the connection, may take.
const ANSWER: Duration = Duration::from_secs(30);
/// `IDLE` is renewed so often; a router forgets a silent connection sooner than the half hour of
/// the standard.
const IDLE: Duration = Duration::from_secs(9 * 60);
/// The first wait before a lost connection is tried again; it doubles up to [`MOST_WAIT`].
const WAIT: Duration = Duration::from_secs(60);
const MOST_WAIT: Duration = Duration::from_secs(15 * 60);
/// The longest answer that is read, and the most of a message's two header lines.
const MAX_ANSWER: usize = 64 * 1024;
const MAX_HEADER: usize = 4096;
/// The most messages that are read after a connection was lost.
const MOST_NEW: u32 = 20;
/// The longest sender and subject on the island, in characters.
const MAX_SENDER: usize = 40;
const MAX_SUBJECT: usize = 90;
/// How often it is looked whether the island is free for the news, and how long it may wait.
const LOOK: Duration = Duration::from_secs(3);
const STALE: Duration = Duration::from_secs(5 * 60);

/// Counts the starts and stops; the thread of an older one ends itself.
static RUN: AtomicU64 = AtomicU64::new(0);

/// It has no `Debug`, so the password cannot come into a message or a panic.
#[derive(Clone, Deserialize, Serialize)]
struct Account {
    host: String,
    user: String,
    password: String,
}

#[derive(Default)]
struct State {
    on: bool,
    account: Option<Account>,
    note: String,
    /// The news that waits for a free island, and since when.
    news: Option<(String, Instant)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
    static TELL: Timer = Timer::default();
}

// --- The switch and the account --------------------------------------------------------------

pub fn start(on: bool) {
    let (account, note) = match load() {
        Ok(account) => (account, String::new()),
        Err(why) => (None, format!("Kayıtlı e-posta hesabı okunamadı: {why}")),
    };
    STATE.with_borrow_mut(|s| {
        *s = State {
            on,
            account,
            note,
            news: None,
        }
    });
    go();
}

pub fn stop() {
    RUN.fetch_add(1, Ordering::AcqRel);
    TELL.with(Timer::stop);
}

pub fn on() -> bool {
    STATE.with_borrow(|s| s.on && s.account.is_some())
}

/// The account as the page shows it; empty while there is none.
pub fn account() -> String {
    STATE.with_borrow(|s| {
        s.account
            .as_ref()
            .map_or(String::new(), |a| format!("{} · {}", a.user, a.host))
    })
}

/// How it goes, or why the last change was refused.
pub fn note() -> String {
    STATE.with_borrow(|s| s.note.clone())
}

pub fn switch(on: bool) {
    match island::write(|prefs| prefs.mail = on) {
        Ok(()) => {
            STATE.with_borrow_mut(|s| s.on = on);
            go();
        }
        Err(e) => say(format!("E-posta ayarı kaydedilemedi ({e}).")),
    }
    shell::mail_changed();
}

/// Keeps the account and begins to watch it; false with a note when it cannot be used.
pub fn save(host: &str, user: &str, password: &str) -> bool {
    let kept = checked(host, user, password).and_then(|account| {
        store(&account).map_err(|why| format!("E-posta hesabı saklanamadı: {why}"))?;
        STATE.with_borrow_mut(|s| s.account = Some(account));
        Ok(())
    });
    let ok = kept.is_ok();
    match kept {
        Ok(()) => switch(true),
        Err(why) => {
            say(why);
            shell::mail_changed();
        }
    }
    ok
}

/// Deletes the account from this computer.
pub fn forget() {
    let gone = file().map_or(Ok(()), fs::remove_file);
    match gone {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            say(format!("E-posta hesabı silinemedi: {e}"));
            shell::mail_changed();
        }
        _ => {
            STATE.with_borrow_mut(|s| s.account = None);
            switch(false);
        }
    }
}

fn say(note: String) {
    STATE.with_borrow_mut(|s| s.note = note);
}

fn checked(host: &str, user: &str, password: &str) -> Result<Account, String> {
    let host = host.trim().to_ascii_lowercase();
    let (user, password) = (user.trim(), password.trim());
    let named = host.contains('.')
        && host.len() <= 253
        && !host.starts_with('.')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c));
    if !named {
        return Err("Sunucu adı şöyle olmalı: imap.ornek.com".into());
    }
    if user.is_empty() || password.is_empty() {
        return Err("Kullanıcı adı ve şifre gerekli.".into());
    }
    if quoted(user).is_none() || quoted(password).is_none() {
        return Err(
            "Kullanıcı adında ve şifrede yalnız İngilizce harf, rakam ve işaret olabilir.".into(),
        );
    }
    Ok(Account {
        host,
        user: user.into(),
        password: password.into(),
    })
}

fn file() -> Option<PathBuf> {
    // A test never meets the user's own.
    if cfg!(test) {
        return None;
    }
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join(r"GearTech\Nyx\mail.bin"))
}

fn load() -> Result<Option<Account>, String> {
    let sealed = match file().map(fs::read) {
        None => return Ok(None),
        Some(Err(e)) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Some(read) => read.map_err(|e| e.to_string())?,
    };
    let plain = nyx_spotify::win::unprotect(&sealed)?;
    // The parser's own words may quote the password.
    serde_json::from_slice(&plain)
        .map(Some)
        .map_err(|_| "içeriği bozuk".to_owned())
}

fn store(account: &Account) -> Result<(), String> {
    let Some(file) = file() else { return Ok(()) };
    let plain = serde_json::to_vec(account).map_err(|e| e.to_string())?;
    lantern_core::store::write_atomic(&file, &nyx_spotify::win::protect(&plain)?)
        .map_err(|e| e.to_string())
}

// --- The thread and the island ---------------------------------------------------------------

/// Ends the thread there is and begins a new one while it is on.
fn go() {
    stop();
    let account = STATE.with_borrow_mut(|s| {
        s.news = None;
        let account = s.account.clone().filter(|_| s.on);
        if account.is_some() {
            s.note = "Bağlanıyorum…".into();
        } else if s.account.is_some() {
            s.note.clear();
        }
        account
    });
    let Some(account) = account else { return };
    let run = RUN.load(Ordering::Acquire);
    let begun = gate::pass("mail").and_then(|()| {
        thread::Builder::new()
            .name("nyx-mail".into())
            .spawn(move || watch_over(&account, run))
            .map(drop)
            .map_err(|e| e.to_string())
    });
    if let Err(why) = begun {
        say(why);
    }
}

fn current(run: u64) -> bool {
    RUN.load(Ordering::Acquire) == run
}

/// Runs `f` on the UI thread, unless this watch is over by then.
fn there(run: u64, f: impl FnOnce() + Send + 'static) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(move || {
        if current(run) {
            f();
        }
    });
}

fn tell_note(run: u64, note: &str) {
    let note = note.to_owned();
    there(run, move || {
        say(note);
        shell::mail_changed();
    });
}

fn watch_over(account: &Account, run: u64) {
    let mut mark = None;
    let mut wait = WAIT;
    while current(run) {
        let began = Instant::now();
        let fault = if system::online() == Some(false) {
            Fault::Lost("internet yok")
        } else {
            match Socket::connect(&account.host, run) {
                Ok(socket) => Client::new(socket).watch(account, &mut mark, &mut |event| {
                    let line = match event {
                        Event::Ready => {
                            return tell_note(run, "Bağlı; yeni e-posta gelince adada yazar.");
                        }
                        Event::News(line) => line,
                    };
                    there(run, move || came(line));
                }),
                Err(fault) => fault,
            }
        };
        match fault {
            Fault::Stopped => return,
            // Asking again with a wrong password may lock the account.
            Fault::Refused(why) => return tell_note(run, why),
            Fault::Lost(why) => {
                if began.elapsed() > IDLE {
                    wait = WAIT;
                }
                let minutes = wait.as_secs() / 60;
                tell_note(
                    run,
                    &format!("Bağlantı yok: {why}. {minutes} dakika sonra yeniden denerim."),
                );
                let until = Instant::now() + wait;
                while current(run) && Instant::now() < until {
                    thread::sleep(Duration::from_secs(1));
                }
                wait = (wait * 2).min(MOST_WAIT);
            }
        }
    }
}

/// The newest news replaces one that still waits.
fn came(line: String) {
    STATE.with_borrow_mut(|s| s.news = Some((line, Instant::now())));
    tell();
    TELL.with(|t| t.start(TimerMode::Repeated, LOOK, tell));
}

/// Writes the news on the island once nothing else is there; never aloud.
fn tell() {
    if watch::alerts().hushed(clock::now().hour) {
        STATE.with_borrow_mut(|s| s.news = None);
    }
    let free = island::enabled()
        && system::locked() != Some(true)
        && !voice::occupied()
        && !voice::game_playing()
        && !island::covered_now();
    let line = STATE.with_borrow_mut(|s| {
        s.news.take_if(|(_, since)| since.elapsed() > STALE);
        if free { s.news.take() } else { None }
    });
    if let Some((line, _)) = line {
        watch::show_silently(&line);
    }
    if STATE.with_borrow(|s| s.news.is_none()) {
        TELL.with(Timer::stop);
    }
}

// --- IMAP ------------------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum Fault {
    /// The watch was ended here.
    Stopped,
    /// It will not work until the user changes something.
    Refused(&'static str),
    Lost(&'static str),
}

const REFUSED: &str = "Sunucu kullanıcı adını veya şifreyi kabul etmedi. Gmail ve iCloud hesap şifresini değil, onların sayfasında alınan uygulama şifresini ister; Outlook.com ve Microsoft 365 şifreyle bağlanmaya izin vermez.";
const NO_IDLE: &str = "Bu sunucu yeni e-postayı kendisi haber vermiyor (IMAP IDLE yok).";
const ODD: Fault = Fault::Lost("sunucu beklenmeyen bir yanıt verdi");

enum Event {
    Ready,
    News(String),
}

/// Where the inbox was left: its `UIDVALIDITY` and the first number no message had yet.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    validity: u32,
    next: u32,
}

trait Wire {
    /// What came; `None` when nothing did until then.
    fn read(&mut self, until: Instant) -> Result<Option<Vec<u8>>, Fault>;
    fn write(&mut self, bytes: &[u8]) -> Result<(), Fault>;
}

struct Client<W> {
    wire: W,
    got: Vec<u8>,
    tag: u32,
}

impl<W: Wire> Client<W> {
    fn new(wire: W) -> Self {
        Self {
            wire,
            got: Vec::new(),
            tag: 0,
        }
    }

    /// Signs in and tells the news until something ends it.
    fn watch(
        mut self,
        account: &Account,
        mark: &mut Option<Mark>,
        tell: &mut dyn FnMut(Event),
    ) -> Fault {
        match self.watching(account, mark, tell) {
            Ok(never) => match never {},
            Err(fault) => fault,
        }
    }

    fn watching(
        &mut self,
        account: &Account,
        mark: &mut Option<Mark>,
        tell: &mut dyn FnMut(Event),
    ) -> Result<std::convert::Infallible, Fault> {
        if !upper(&self.answer()?).starts_with("* OK") {
            return Err(ODD);
        }
        let (Some(user), Some(password)) = (quoted(&account.user), quoted(&account.password))
        else {
            return Err(Fault::Refused(REFUSED));
        };
        let (done, _) = self.ask(&format!("LOGIN {user} {password}"))?;
        if !done.starts_with("OK") {
            // The server is only busy.
            return Err(if done.contains("[UNAVAILABLE]") {
                Fault::Lost("sunucu şu an yanıt veremiyor")
            } else {
                Fault::Refused(REFUSED)
            });
        }
        let can = self.done("CAPABILITY")?;
        if !can.iter().any(|line| {
            upper(line)
                .split_ascii_whitespace()
                .any(|word| word == "IDLE")
        }) {
            return Err(Fault::Refused(NO_IDLE));
        }
        let inbox = self.done("EXAMINE INBOX")?;
        let number = |key: &str| {
            inbox
                .iter()
                .find_map(|line| number_after(&upper(line), key))
        };
        let (Some(validity), Some(next)) = (number("[UIDVALIDITY "), number("[UIDNEXT ")) else {
            return Err(ODD);
        };
        let known = mark
            .filter(|mark| mark.validity == validity)
            .map_or(next, |mark| mark.next.min(next));
        let mut at = Mark {
            validity,
            next: known.max(next.saturating_sub(MOST_NEW)),
        };
        *mark = Some(at);
        tell(Event::Ready);
        let mut new = at.next < next;
        loop {
            if new {
                self.read_new(&mut at, tell)?;
                *mark = Some(at);
            }
            new = self.idle()?;
        }
    }

    /// Waits for the server to tell of a new message; false when it is only time to ask again.
    fn idle(&mut self) -> Result<bool, Fault> {
        let tag = self.send("IDLE")?;
        let mut new = false;
        loop {
            let line = upper(&self.answer()?);
            if line.starts_with('+') {
                break;
            }
            if line.starts_with(&tag) {
                return Err(ODD);
            }
            new |= tells_new(&line);
        }
        let until = Instant::now() + IDLE;
        while !new && let Some(line) = self.response(until)? {
            new = tells_new(&upper(&line));
        }
        self.wire.write(b"DONE\r\n")?;
        let (done, rest) = self.finish(&tag)?;
        if !done.starts_with("OK") {
            return Err(ODD);
        }
        Ok(new || rest.iter().any(|line| tells_new(&upper(line))))
    }

    fn read_new(&mut self, at: &mut Mark, tell: &mut dyn FnMut(Event)) -> Result<(), Fault> {
        let found = self.done(&format!(
            "UID FETCH {}:* (UID BODY.PEEK[HEADER.FIELDS (FROM SUBJECT)]<0.{MAX_HEADER}>)",
            at.next
        ))?;
        let mut new: Vec<(u32, &[u8])> = found
            .iter()
            .filter_map(|line| fetched(line))
            // `*` is the last message, also when it is older.
            .filter(|(uid, _)| *uid >= at.next)
            .collect();
        new.sort_unstable_by_key(|(uid, _)| *uid);
        new.dedup_by_key(|(uid, _)| *uid);
        if let Some((uid, headers)) = new.last() {
            at.next = uid.saturating_add(1);
            tell(Event::News(news(headers, new.len() - 1)));
        }
        Ok(())
    }

    fn send(&mut self, command: &str) -> Result<String, Fault> {
        self.tag += 1;
        let tag = format!("N{} ", self.tag);
        self.wire.write(format!("{tag}{command}\r\n").as_bytes())?;
        Ok(tag)
    }

    /// How `command` ended, in capitals, and what was told before that.
    fn ask(&mut self, command: &str) -> Result<(String, Vec<Vec<u8>>), Fault> {
        let tag = self.send(command)?;
        self.finish(&tag)
    }

    fn done(&mut self, command: &str) -> Result<Vec<Vec<u8>>, Fault> {
        let (done, told) = self.ask(command)?;
        if done.starts_with("OK") {
            Ok(told)
        } else {
            Err(ODD)
        }
    }

    fn finish(&mut self, tag: &str) -> Result<(String, Vec<Vec<u8>>), Fault> {
        let mut told = Vec::new();
        let mut size = 0;
        loop {
            let line = self.answer()?;
            if let Some(done) = upper(&line).strip_prefix(tag) {
                return Ok((done.to_owned(), told));
            }
            size += line.len();
            // Room for the headers of a few messages more than are ever asked for.
            if size > 4 * MAX_ANSWER {
                return Err(ODD);
            }
            told.push(line);
        }
    }

    fn answer(&mut self) -> Result<Vec<u8>, Fault> {
        self.response(Instant::now() + ANSWER)?
            .ok_or(Fault::Lost("sunucu yanıt vermiyor"))
    }

    /// One whole answer with the texts of announced length in it.
    fn response(&mut self, until: Instant) -> Result<Option<Vec<u8>>, Fault> {
        loop {
            if let Some(end) = whole(&self.got).map_err(|()| ODD)? {
                let line: Vec<u8> = self.got.drain(..end).collect();
                if upper(&line).starts_with("* BYE") {
                    return Err(Fault::Lost("sunucu bağlantıyı kapattı"));
                }
                return Ok(Some(line));
            }
            match self.wire.read(until)? {
                Some(bytes) => self.got.extend(bytes),
                None => return Ok(None),
            }
        }
    }
}

/// Where the first whole answer in `got` ends; an error when it is longer than any that is read.
fn whole(got: &[u8]) -> Result<Option<usize>, ()> {
    let mut from = 0;
    loop {
        let rest = got.get(from..).unwrap_or_default();
        let Some(at) = rest.windows(2).position(|two| two == b"\r\n") else {
            return if got.len() > MAX_ANSWER {
                Err(())
            } else {
                Ok(None)
            };
        };
        let end = from + at + 2;
        match announced(&rest[..at]) {
            Some(length) if length > MAX_ANSWER => return Err(()),
            Some(length) => from = end + length,
            None if end > MAX_ANSWER => return Err(()),
            None => return Ok(Some(end)),
        }
        if from > MAX_ANSWER {
            return Err(());
        }
    }
}

/// The length at the end of a line, as `{120}`.
fn announced(line: &[u8]) -> Option<usize> {
    let line = line.strip_suffix(b"}")?;
    let open = line.iter().rposition(|b| *b == b'{')?;
    let digits = str::from_utf8(&line[open + 1..]).ok()?;
    // One too long to count is too long to read.
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().unwrap_or(usize::MAX))
}

fn upper(line: &[u8]) -> String {
    String::from_utf8_lossy(line).to_ascii_uppercase()
}

/// `* 12 EXISTS`.
fn tells_new(line: &str) -> bool {
    let mut words = line.split_ascii_whitespace();
    words.next() == Some("*")
        && words.next().is_some_and(|n| n.parse::<u32>().is_ok())
        && words.next() == Some("EXISTS")
}

fn number_after(line: &str, key: &str) -> Option<u32> {
    let rest = &line[line.find(key)? + key.len()..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// The number and the headers of a `FETCH` answer. The number is only looked for outside the
/// headers, which the sender wrote.
fn fetched(line: &[u8]) -> Option<(u32, &[u8])> {
    let first = line.windows(2).position(|two| two == b"\r\n")?;
    let (headers, after) = match announced(&line[..first]) {
        Some(length) => line.get(first + 2..)?.split_at_checked(length)?,
        None => (&b""[..], &b""[..]),
    };
    let around = format!("{} {}", upper(&line[..first]), upper(after));
    if !around.contains(" FETCH ") {
        return None;
    }
    let uid = number_after(&around, "(UID ").or_else(|| number_after(&around, " UID "))?;
    Some((uid, headers))
}

/// As a quoted string; `None` for what one cannot hold, so nothing typed can end the line.
fn quoted(text: &str) -> Option<String> {
    let fits = text.bytes().all(|b| (0x20..0x7f).contains(&b));
    fits.then(|| format!("\"{}\"", text.replace('\\', r"\\").replace('"', "\\\"")))
}

// --- The sender and the subject ---------------------------------------------------------------

/// The line on the island for the newest message and `more` that came with it.
fn news(headers: &[u8], more: usize) -> String {
    let sender = match sender(&field(headers, "from")) {
        name if name.is_empty() => "Gönderen belli değil".into(),
        name => name,
    };
    let subject = match clean(&decoded(&field(headers, "subject")), MAX_SUBJECT) {
        subject if subject.is_empty() => "konu yok".into(),
        subject => subject,
    };
    let more = match more {
        0 => String::new(),
        more => format!(" (ve {more} e-posta daha)"),
    };
    format!("Yeni e-posta · {sender}: {subject}{more}")
}

/// The value of a header, its folded lines as one.
fn field(headers: &[u8], name: &str) -> Vec<u8> {
    let mut value: Option<Vec<u8>> = None;
    for line in headers.split(|b| *b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(value) = &mut value {
            if !line.starts_with(b" ") && !line.starts_with(b"\t") {
                break;
            }
            value.extend(line);
        } else if let Some(at) = line.iter().position(|b| *b == b':')
            && line[..at]
                .trim_ascii()
                .eq_ignore_ascii_case(name.as_bytes())
        {
            value = Some(line[at + 1..].to_vec());
        }
    }
    value.unwrap_or_default().trim_ascii().to_vec()
}

/// The name before `<address>`, or the address when there is none.
fn sender(from: &[u8]) -> String {
    let open = from.iter().rposition(|b| *b == b'<');
    let (name, address) = from.split_at(open.unwrap_or(0));
    let name = clean(&decoded(name), MAX_SENDER);
    let name = name.trim_matches(['"', ' ']).replace("\\\"", "\"");
    if name.is_empty() {
        let address = clean(&String::from_utf8_lossy(address), MAX_SENDER);
        return address.trim_matches(['<', '>', ' ']).to_owned();
    }
    name
}

/// One line without the marks that hide or turn round what stands beside them.
fn clean(text: &str, max: usize) -> String {
    let hidden = |c: &char| {
        matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}' | '\u{feff}')
    };
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| !hidden(c))
        .collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", line[..end].trim_end()),
        None => line,
    }
}

/// A header's text with its `=?charset?B?…?=` words read (RFC 2047).
fn decoded(raw: &[u8]) -> String {
    let raw = String::from_utf8_lossy(raw);
    let mut out = String::new();
    // A letter may be cut between two words that follow each other, so they are read as one.
    let mut held: Option<(u32, Vec<u8>)> = None;
    let mut rest = &*raw;
    while let Some(at) = rest.find("=?") {
        let (before, word) = rest.split_at(at);
        let Some((page, bytes, after)) = encoded(word) else {
            flush(&mut held, &mut out);
            out += before;
            out += "=?";
            rest = &word[2..];
            continue;
        };
        let follows = held.is_some() && before.trim().is_empty();
        match &mut held {
            Some((same, all)) if follows && *same == page => all.extend(bytes),
            _ => {
                flush(&mut held, &mut out);
                if !follows {
                    out += before;
                }
                held = Some((page, bytes));
            }
        }
        rest = after;
    }
    flush(&mut held, &mut out);
    out + rest
}

fn flush(held: &mut Option<(u32, Vec<u8>)>, out: &mut String) {
    if let Some((page, bytes)) = held.take() {
        *out += &text_of(page, &bytes);
    }
}

/// The code page and the bytes of the word `text` begins with, and what comes after it.
fn encoded(text: &str) -> Option<(u32, Vec<u8>, &str)> {
    let (charset, rest) = text.strip_prefix("=?")?.split_once('?')?;
    let (how, rest) = rest.split_once('?')?;
    let (body, after) = rest.split_once("?=")?;
    let bytes = match how {
        "B" | "b" => base64(body)?,
        "Q" | "q" => quoted_printable(body),
        _ => return None,
    };
    Some((code_page(charset)?, bytes, after))
}

/// Windows' number of a charset; a language may follow its name after a star.
fn code_page(charset: &str) -> Option<u32> {
    let name = charset.split('*').next()?.to_ascii_lowercase();
    let after = |start: &str| name.strip_prefix(start)?.parse::<u32>().ok();
    match &*name {
        "utf-8" | "utf8" | "us-ascii" | "ascii" => Some(65001),
        "koi8-r" => Some(20866),
        "gb2312" | "gbk" => Some(936),
        "big5" => Some(950),
        "shift_jis" => Some(932),
        "euc-kr" => Some(51949),
        _ => after("iso-8859-")
            .filter(|part| (1..=15).contains(part))
            .map(|part| 28590 + part)
            .or_else(|| after("windows-").filter(|page| (1250..=1258).contains(page))),
    }
}

fn text_of(page: u32, bytes: &[u8]) -> String {
    if page == 65001 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    // No code page makes more units than there are bytes.
    let mut wide = vec![0; bytes.len()];
    // SAFETY: both buffers live through the call, which is told their lengths.
    let length = unsafe {
        MultiByteToWideChar(
            page,
            MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0),
            bytes,
            Some(&mut wide),
        )
    };
    String::from_utf16_lossy(&wide[..usize::try_from(length).unwrap_or(0)])
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut bits, mut count) = (0u32, 0);
    for byte in text.bytes().filter(|b| *b != b'=') {
        let six = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(six);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

fn quoted_printable(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let hex = bytes
            .get(at + 1..at + 3)
            .filter(|two| byte == b'=' && two.iter().all(u8::is_ascii_hexdigit))
            .and_then(|two| str::from_utf8(two).ok())
            .and_then(|two| u8::from_str_radix(two, 16).ok());
        out.push(match hex {
            Some(byte) => byte,
            None if byte == b'_' => b' ',
            None => byte,
        });
        at += if hex.is_some() { 3 } else { 1 };
    }
    out
}

// --- Windows' socket -------------------------------------------------------------------------

type Read = windows::core::Result<Vec<u8>>;

/// Windows' own TLS socket. No certificate error is ever told to be passed over, so Windows
/// refuses one that is not for this host, out of date or not trusted.
struct Socket {
    socket: StreamSocket,
    run: u64,
    /// A read that was not answered yet; the next one waits for it.
    reading: Option<mpsc::Receiver<Read>>,
}

const NOT_THERE: Fault =
    Fault::Lost("sunucuya güvenli bağlanılamadı (adı, internet veya sertifikası)");

impl From<windows::core::Error> for Fault {
    fn from(_: windows::core::Error) -> Self {
        Self::Lost("bağlantı koptu")
    }
}

impl Socket {
    fn connect(host: &str, run: u64) -> Result<Self, Fault> {
        let made = StreamSocket::new().and_then(|socket| {
            let connecting = socket.ConnectWithProtectionLevelAsync(
                &HostName::CreateHostName(&HSTRING::from(host))?,
                &HSTRING::from(PORT),
                SocketProtectionLevel::Tls12,
            )?;
            let (done, wait) = mpsc::channel();
            connecting.when(move |result| {
                let _ = done.send(result);
            })?;
            Ok((socket, wait))
        });
        let (socket, wait) = made.map_err(|_| NOT_THERE)?;
        let socket = Self {
            socket,
            run,
            reading: None,
        };
        match socket.wait(&wait, Instant::now() + ANSWER)? {
            Some(Ok(())) => {}
            _ => return Err(NOT_THERE),
        }
        // The password never goes over a connection that is not encrypted.
        let level = socket.socket.Information()?.ProtectionLevel()?;
        let open = [
            SocketProtectionLevel::PlainSocket,
            SocketProtectionLevel::SslAllowNullEncryption,
        ];
        if open.contains(&level) {
            Err(NOT_THERE)
        } else {
            Ok(socket)
        }
    }

    /// `None` when it did not come until then. Looks each second whether the watch was ended.
    fn wait<T>(&self, wait: &mpsc::Receiver<T>, until: Instant) -> Result<Option<T>, Fault> {
        loop {
            if !current(self.run) {
                return Err(Fault::Stopped);
            }
            let left = until.saturating_duration_since(Instant::now());
            match wait.recv_timeout(left.min(Duration::from_secs(1))) {
                Ok(come) => return Ok(Some(come)),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Fault::Lost("bağlantı koptu"));
                }
                Err(mpsc::RecvTimeoutError::Timeout) if left.is_zero() => return Ok(None),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

impl Wire for Socket {
    fn read(&mut self, until: Instant) -> Result<Option<Vec<u8>>, Fault> {
        const AT_ONCE: u32 = 8 * 1024;
        let reading = match self.reading.take() {
            Some(reading) => reading,
            None => {
                let (done, reading) = mpsc::channel();
                self.socket
                    .InputStream()?
                    .ReadAsync(
                        &Buffer::Create(AT_ONCE)?,
                        AT_ONCE,
                        InputStreamOptions::Partial,
                    )?
                    .when(move |result| {
                        let _ = done.send(result.and_then(|buffer| {
                            let mut bytes = vec![0; buffer.Length()? as usize];
                            DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
                            Ok(bytes)
                        }));
                    })?;
                reading
            }
        };
        match self.wait(&reading, until)? {
            Some(bytes) => match bytes? {
                bytes if bytes.is_empty() => Err(Fault::Lost("sunucu bağlantıyı kapattı")),
                bytes => Ok(Some(bytes)),
            },
            None => {
                self.reading = Some(reading);
                Ok(None)
            }
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), Fault> {
        let writer = DataWriter::new()?;
        writer.WriteBytes(bytes)?;
        let (done, wait) = mpsc::channel();
        self.socket
            .OutputStream()?
            .WriteAsync(&writer.DetachBuffer()?)?
            .when(move |result| {
                let _ = done.send(result.map(drop));
            })?;
        self.wait(&wait, Instant::now() + ANSWER)?
            .ok_or(Fault::Lost("sunucu yanıt vermiyor"))??;
        Ok(())
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        // Ends a read that is still open.
        let _ = self.socket.Close();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    /// A server that says the next of `says` whenever it is read from.
    struct Script<'a> {
        says: VecDeque<&'static str>,
        heard: &'a RefCell<String>,
    }

    impl Wire for Script<'_> {
        fn read(&mut self, _: Instant) -> Result<Option<Vec<u8>>, Fault> {
            match self.says.pop_front() {
                // Nothing came in time.
                Some("") => Ok(None),
                Some(said) => Ok(Some(said.into())),
                None => Err(Fault::Stopped),
            }
        }

        fn write(&mut self, bytes: &[u8]) -> Result<(), Fault> {
            *self.heard.borrow_mut() += str::from_utf8(bytes).unwrap();
            Ok(())
        }
    }

    fn account() -> Account {
        checked("imap.example.com", "ada", r#"a"b\c"#).ok().unwrap()
    }

    fn run(says: &[&'static str], mark: &mut Option<Mark>) -> (Fault, Vec<String>, String) {
        let heard = RefCell::default();
        let mut told = Vec::new();
        let script = Script {
            says: says.iter().copied().collect(),
            heard: &heard,
        };
        let fault = Client::new(script).watch(&account(), mark, &mut |event| {
            if let Event::News(line) = event {
                told.push(line);
            }
        });
        (fault, told, heard.into_inner())
    }

    const HELLO: &str = "* OK ready\r\n";
    const IN: &str = "N1 OK in\r\n* CAPABILITY IMAP4rev1 IDLE\r\nN2 OK\r\n";
    const INBOX: &str =
        "* 3 EXISTS\r\n* OK [UIDVALIDITY 7] x\r\n* OK [UIDNEXT 40] x\r\nN3 OK [READ-ONLY]\r\n";

    #[test]
    fn a_new_message_is_told_and_nothing_is_changed_on_the_server() {
        let mut mark = None;
        let (fault, told, heard) = run(
            &[
                HELLO,
                IN,
                INBOX,
                "+ idling\r\n",
                "* 1 RECENT\r\n",
                "* 4 EXI",
                "STS\r\n",
                "N4 OK\r\n",
                "* 4 FETCH (UID 41 BODY[HEADER.FIELDS (FROM SUBJECT)]<0> {61}\r\nFrom: Ada <ada@example.com>\r\nSub",
                "ject: UID 9000 {5}\r\n over\r\n\r\n)\r\n* 3 FETCH (UID 39 BODY[X] {2}\r\n\r\n)\r\nN5 OK\r\n",
                "+ idling\r\n",
                "",
                "N6 OK\r\n",
            ],
            &mut mark,
        );
        assert_eq!(fault, Fault::Stopped);
        assert_eq!(told, ["Yeni e-posta · Ada: UID 9000 {5} over"]);
        assert_eq!(
            mark,
            Some(Mark {
                validity: 7,
                next: 42
            })
        );
        assert_eq!(
            heard,
            "N1 LOGIN \"ada\" \"a\\\"b\\\\c\"\r\nN2 CAPABILITY\r\nN3 EXAMINE INBOX\r\nN4 IDLE\r\nDONE\r\n\
             N5 UID FETCH 40:* (UID BODY.PEEK[HEADER.FIELDS (FROM SUBJECT)]<0.4096>)\r\n\
             N6 IDLE\r\nDONE\r\nN7 IDLE\r\n"
        );
    }

    #[test]
    fn what_came_while_the_connection_was_lost_is_told_once() {
        let mut mark = Some(Mark {
            validity: 7,
            next: 38,
        });
        let (_, told, _) = run(
            &[
                HELLO,
                IN,
                INBOX,
                "* 2 FETCH (BODY[X] {14}\r\nSubject: b\r\n\r\n UID 39)\r\n* 1 FETCH (UID 38 BODY[X] \"\")\r\nN4 OK\r\n",
            ],
            &mut mark,
        );
        assert_eq!(
            told,
            ["Yeni e-posta · Gönderen belli değil: b (ve 1 e-posta daha)"]
        );
        assert_eq!(
            mark,
            Some(Mark {
                validity: 7,
                next: 40
            })
        );
        // Another inbox under the same name: its numbers mean nothing here.
        let mut mark = Some(Mark {
            validity: 6,
            next: 1,
        });
        let (_, told, heard) = run(&[HELLO, IN, INBOX], &mut mark);
        assert!(told.is_empty() && heard.ends_with("N4 IDLE\r\n"));
        assert_eq!(
            mark,
            Some(Mark {
                validity: 7,
                next: 40
            })
        );
    }

    #[test]
    fn a_wrong_password_is_not_tried_again_and_a_lost_connection_is() {
        let ends = |says: &[&'static str]| run(says, &mut None).0;
        assert_eq!(
            ends(&[HELLO, "N1 NO [AUTHENTICATIONFAILED] x\r\n"]),
            Fault::Refused(REFUSED)
        );
        assert!(matches!(
            ends(&[HELLO, "N1 NO [UNAVAILABLE] x\r\n"]),
            Fault::Lost(_)
        ));
        assert_eq!(
            ends(&[HELLO, "N1 OK\r\n* CAPABILITY IMAP4rev1\r\nN2 OK\r\n"]),
            Fault::Refused(NO_IDLE)
        );
        assert!(matches!(ends(&["* BYE\r\n"]), Fault::Lost(_)));
        assert!(matches!(ends(&["HTTP/1.1 400\r\n"]), Fault::Lost(_)));
        assert!(matches!(ends(&[""]), Fault::Lost(_)));
        assert_eq!(ends(&["* OK {99999999999999999999}\r\n"]), ODD);
    }

    #[test]
    fn an_account_cannot_end_the_line_or_name_another_kind_of_server() {
        let bad = |host: &str, user: &str, password: &str| checked(host, user, password).is_err();
        assert!(bad("localhost", "a", "b"));
        assert!(bad("imap.example.com:143", "a", "b"));
        assert!(bad("http://imap.example.com", "a", "b"));
        assert!(bad("imap.example.com", "", "b"));
        assert!(bad("imap.example.com", "a", " "));
        assert!(bad("imap.example.com", "a\r\nN9 DELETE INBOX", "b"));
        assert!(bad("imap.example.com", "a", "şifre"));
        assert!(!bad(" IMAP.example.com ", "a@example.com", "b c"));
    }

    #[test]
    fn senders_and_subjects_are_read_as_a_mail_program_does() {
        let line = |headers: &str| news(headers.as_bytes(), 0);
        for (headers, told) in [
            (
                "From: =?UTF-8?B?w4dhxJ9sYQ==?= <c@example.com>\r\nSubject: =?utf-8?Q?Toplant=C4=B1_?=\r\n =?utf-8?Q?yar=C4?= =?utf-8?Q?=B1n?= saat 3\r\n",
                "Çağla: Toplantı yarın saat 3",
            ),
            (
                "SUBJECT: =?iso-8859-9?Q?=DEi=FEli?= =?windows-1254?B?/Q==?=\nfrom: \"Ada, L.\" <a@example.com>\n",
                "Ada, L.: Şişliı",
            ),
            ("From: <a@example.com>\r\n\r\n", "a@example.com: konu yok"),
            (
                "From: a@example.com\r\nSubject: =?x?Z?a?= 1 =? 2",
                "a@example.com: =?x?Z?a?= 1 =? 2",
            ),
            (
                "From: A\u{202e}b\u{7} <a@example.com>\r\nSubject: =?utf-8?Q?bir=0D=0Aiki=E2=80=8B?=\r\n",
                "Ab: bir iki",
            ),
        ] {
            assert_eq!(line(headers), format!("Yeni e-posta · {told}"));
        }
        let long = line(&format!("From: a\r\nSubject: {}\r\n", "ş".repeat(200)));
        assert!(long.ends_with("ş…") && long.chars().count() < 120);
    }
}
