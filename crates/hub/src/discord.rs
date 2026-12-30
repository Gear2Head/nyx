//! The song that plays as the user's status in Discord. Off until the user turns it on and gives
//! the id of an application of their own: Nyx has none. Only a song's name and artist are handed
//! to the Discord program of this computer, over its own pipe, and only from a player that surely
//! plays songs; a browser tab's title is never told. Nothing here is logged.

use std::{
    cell::{Cell, RefCell},
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::Path,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use windows::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

use crate::{gate, island, settings::HubPrefs, shell};

const PIPE: &str = r"\\.\pipe\discord-ipc-0";
/// The kinds of a message: the first word of each.
const HELLO: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;
/// "Listening to", as Discord names the kind of a status.
const LISTENING: u32 = 2;
/// The largest answer read; a real one is a few hundred bytes.
const MAX_ANSWER: u32 = 64 * 1024;
/// The messages read for one answer at most.
const MAX_READS: usize = 8;
/// Discord takes five changes in twenty seconds.
const PAUSE: Duration = Duration::from_secs(4);
/// How often a Discord that is not there is looked for again while a song plays.
const RETRY: Duration = Duration::from_secs(30);
/// Discord refuses a line with fewer or more characters.
const LINE: (usize, usize) = (2, 128);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Song {
    title: String,
    artist: String,
}

/// How it went with Discord last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Link {
    /// Nothing was told yet.
    #[default]
    Quiet,
    Shown,
    Missing,
    /// Discord knows no application of this id.
    Refused,
}

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static ID: RefCell<String> = const { RefCell::new(String::new()) };
    static LINK: Cell<Link> = const { Cell::new(Link::Quiet) };
    /// Why the last step in the settings failed.
    static NOTE: RefCell<String> = const { RefCell::new(String::new()) };
    /// The thread that talks to Discord, by its number, and the song it was told last.
    static WORKER: RefCell<Option<Worker>> = const { RefCell::new(None) };
    static NUMBER: Cell<u64> = const { Cell::new(0) };
}

struct Worker {
    songs: Sender<Option<Song>>,
    told: Option<Song>,
    number: u64,
}

/// Takes up the user's choice kept at `prefs`.
pub fn start(prefs: &Path) {
    let prefs = HubPrefs::load(prefs);
    ON.set(prefs.discord);
    ID.set(prefs.discord_id);
    song_changed();
}

pub fn on() -> bool {
    ON.get()
}

pub fn id() -> String {
    ID.with_borrow(Clone::clone)
}

/// The settings line.
pub fn status() -> String {
    let note = NOTE.with_borrow(Clone::clone);
    if !note.is_empty() {
        return note;
    }
    match (ON.get(), LINK.get()) {
        (false, _) => "Kapalı.",
        (true, Link::Quiet) => "Açık; bir müzik uygulamasında şarkı çalınca görünür.",
        (true, Link::Shown) => "Discord'a bağlı.",
        (true, Link::Missing) => "Discord açık değil; açılınca yeniden denenir.",
        (true, Link::Refused) => "Discord bu uygulama kimliğini tanımadı.",
    }
    .into()
}

/// Discord's ids are numbers of 17 to 20 digits.
fn valid(id: &str) -> bool {
    (17..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

pub fn set_id(text: &str) {
    let id = text.trim().to_owned();
    if !id.is_empty() && !valid(&id) {
        return tell("Uygulama kimliği 17-20 haneli bir sayı olmalı.".into());
    }
    let on = ON.get() && !id.is_empty();
    keep(on, id);
}

pub fn set_on(on: bool) {
    let id = id();
    if on && id.is_empty() {
        return tell("Önce Discord uygulama kimliğini yapıştır.".into());
    }
    keep(on, id);
}

fn keep(on: bool, id: String) {
    let saved = island::save(|prefs| {
        prefs.discord = on;
        prefs.discord_id.clone_from(&id);
    });
    ON.set(on);
    ID.set(id);
    // One with another id has to say hello anew; the old thread ends and its status with it.
    WORKER.take();
    LINK.set(Link::Quiet);
    song_changed();
    tell(saved.err().unwrap_or_default());
}

fn tell(note: String) {
    NOTE.set(note);
    shell::voice_changed();
}

/// Hands on what plays now, when it is another song than before.
pub fn song_changed() {
    if !ON.get() {
        return;
    }
    let song = island::song().map(|(title, artist, _)| Song { title, artist });
    WORKER.with_borrow_mut(|worker| {
        if worker.is_none() && song.is_some() {
            *worker = begin(id());
        }
        let Some(worker) = worker.as_mut().filter(|worker| worker.told != song) else {
            return;
        };
        worker.told.clone_from(&song);
        // Fails only once the thread ended, and then the next choice begins another.
        let _ = worker.songs.send(song);
    });
}

fn begin(id: String) -> Option<Worker> {
    gate::pass("discord").ok()?;
    let (songs, inbox) = channel();
    let number = NUMBER.get() + 1;
    NUMBER.set(number);
    // Not joined: Discord may leave an answer open, and the main thread must not wait for it.
    thread::Builder::new()
        .name("nyx-discord".into())
        .spawn(move || {
            serve(&inbox, &id, open, |link| {
                let _ = slint::invoke_from_event_loop(move || {
                    let current =
                        WORKER.with_borrow(|w| w.as_ref().is_some_and(|w| w.number == number));
                    if current && LINK.replace(link) != link {
                        shell::voice_changed();
                    }
                });
            });
        })
        .ok()?;
    Some(Worker {
        songs,
        told: None,
        number,
    })
}

fn open() -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        // Whoever holds the other end may see who the user is, but never act as them.
        .security_qos_flags(SECURITY_IDENTIFICATION.0)
        .open(PIPE)
}

/// Shows each song of `inbox` until its sender is gone; then the pipe closes, and Discord takes
/// the status away by itself.
fn serve<S: Read + Write>(
    inbox: &Receiver<Option<Song>>,
    id: &str,
    open: impl Fn() -> io::Result<S>,
    report: impl Fn(Link),
) {
    let mut pipe: Option<S> = None;
    let mut wanted: Option<Song> = None;
    let mut last: Option<Instant> = None;
    // What is on its way to Discord, or has to be tried again.
    let mut open_work = false;
    loop {
        let wait = match (open_work, last) {
            (false, _) => None,
            (true, None) => Some(Duration::ZERO),
            (true, Some(last)) => {
                let pause = if pipe.is_some() { PAUSE } else { RETRY };
                Some(pause.saturating_sub(last.elapsed()))
            }
        };
        let next = match wait {
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(wait) => inbox.recv_timeout(wait),
        };
        match next {
            // A newer song takes the place of one not shown yet.
            Ok(song) => {
                wanted = song;
                // Without a connection there is no status to take away.
                open_work = pipe.is_some() || wanted.is_some();
                // Another song is a reason to look for Discord at once.
                if pipe.is_none() {
                    last = None;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        last = Some(Instant::now());
        let was_there = pipe.is_some();
        let shown = pipe
            .take()
            .map_or_else(|| open().and_then(|s| hello(s, id)), Ok)
            .and_then(|mut s| show(&mut s, wanted.as_ref()).map(|()| s));
        match shown {
            Ok(s) => {
                pipe = Some(s);
                open_work = false;
                report(Link::Shown);
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                // The same id is refused again; only another one helps.
                open_work = false;
                report(Link::Refused);
            }
            Err(_) => {
                open_work = wanted.is_some();
                if was_there {
                    // Discord began anew; it may be there again already.
                    last = None;
                } else {
                    report(Link::Missing);
                }
            }
        }
    }
}

fn hello<S: Read + Write>(mut pipe: S, id: &str) -> io::Result<S> {
    write(&mut pipe, HELLO, &json!({ "v": 1, "client_id": id }))?;
    answer(&mut pipe, |message| message["evt"] == "READY")?;
    Ok(pipe)
}

fn show<S: Read + Write>(pipe: &mut S, song: Option<&Song>) -> io::Result<()> {
    write(pipe, FRAME, &request(song, std::process::id()))?;
    answer(pipe, |message| message["cmd"] == "SET_ACTIVITY")
}

/// The whole of what Discord is told: the song's name and its artist, or that there is none.
fn request(song: Option<&Song>, pid: u32) -> Value {
    let activity = song.map(|song| {
        json!({
            "type": LISTENING,
            "details": line(&song.title),
            "state": line(&song.artist),
        })
    });
    json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": pid, "activity": activity },
        "nonce": "nyx",
    })
}

fn line(text: &str) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    let text: String = text.trim().chars().take(LINE.1).collect();
    if text.chars().count() < LINE.0 {
        format!("“{text}”")
    } else {
        text
    }
}

fn write(pipe: &mut impl Write, kind: u32, message: &Value) -> io::Result<()> {
    let body = message.to_string();
    let mut frame = Vec::with_capacity(body.len() + 8);
    frame.extend(kind.to_le_bytes());
    frame.extend((body.len() as u32).to_le_bytes());
    frame.extend(body.as_bytes());
    // In one piece: Discord reads one message at a time.
    pipe.write_all(&frame)
}

/// Reads until `awaited` came. A closed door is an error, one of the kind `PermissionDenied` when
/// Discord does not know the id.
fn answer(pipe: &mut (impl Read + Write), awaited: impl Fn(&Value) -> bool) -> io::Result<()> {
    for _ in 0..MAX_READS {
        let mut head = [0; 8];
        pipe.read_exact(&mut head)?;
        let [a, b, c, d, e, f, g, h] = head;
        let (kind, length) = (
            u32::from_le_bytes([a, b, c, d]),
            u32::from_le_bytes([e, f, g, h]),
        );
        if length > MAX_ANSWER {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut body = vec![0; length as usize];
        pipe.read_exact(&mut body)?;
        let message: Value = serde_json::from_slice(&body).unwrap_or_default();
        match kind {
            // "Invalid Client ID".
            CLOSE if message["code"] == 4000 => {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            CLOSE => return Err(io::ErrorKind::ConnectionAborted.into()),
            PING => write(pipe, PONG, &message)?,
            FRAME if message["evt"] == "ERROR" => return Err(io::ErrorKind::InvalidInput.into()),
            FRAME if awaited(&message) => return Ok(()),
            _ => {}
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};

    use super::*;

    /// Discord's end: what it answers, and what it was told.
    #[derive(Clone, Default)]
    struct Fake {
        answers: Rc<RefCell<VecDeque<u8>>>,
        told: Rc<RefCell<Vec<u8>>>,
    }

    impl Fake {
        fn new(answers: &[(u32, Value)]) -> Self {
            let fake = Self::default();
            for (kind, message) in answers {
                let mut bytes = Vec::new();
                write(&mut bytes, *kind, message).unwrap();
                fake.answers.borrow_mut().extend(bytes);
            }
            fake
        }

        fn told(&self) -> Vec<(u32, Value)> {
            let bytes = self.told.borrow();
            let (mut rest, mut all) = (&bytes[..], Vec::new());
            while !rest.is_empty() {
                let word = |at: usize| u32::from_le_bytes(rest[at..at + 4].try_into().unwrap());
                let end = 8 + word(4) as usize;
                all.push((word(0), serde_json::from_slice(&rest[8..end]).unwrap()));
                rest = &rest[end..];
            }
            all
        }
    }

    impl Read for Fake {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.answers.borrow_mut().read(buf)
        }
    }

    impl Write for Fake {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.told.borrow_mut().write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn song(title: &str, artist: &str) -> Song {
        Song {
            title: title.into(),
            artist: artist.into(),
        }
    }

    fn ready() -> (u32, Value) {
        (FRAME, json!({ "cmd": "DISPATCH", "evt": "READY" }))
    }

    fn done() -> (u32, Value) {
        (FRAME, json!({ "cmd": "SET_ACTIVITY", "evt": null }))
    }

    /// Runs the thread's loop to its end over `songs`, all of them sent before.
    fn run(fake: &Fake, songs: &[Option<Song>], there: bool) -> Vec<Link> {
        let (tx, inbox) = channel();
        for song in songs {
            tx.send(song.clone()).unwrap();
        }
        let (links, tx) = (RefCell::new(Vec::new()), RefCell::new(Some(tx)));
        serve(
            &inbox,
            "123456789012345678",
            || {
                if there {
                    Ok(fake.clone())
                } else {
                    Err(io::ErrorKind::NotFound.into())
                }
            },
            |link| {
                links.borrow_mut().push(link);
                tx.take();
            },
        );
        links.into_inner()
    }

    #[test]
    fn only_the_song_and_its_artist_are_told() {
        let request = request(Some(&song("Yalan", "Sıla")), 7);
        assert_eq!(
            request,
            json!({
                "cmd": "SET_ACTIVITY",
                "args": {
                    "pid": 7,
                    "activity": { "type": 2, "details": "Yalan", "state": "Sıla" },
                },
                "nonce": "nyx",
            })
        );
        assert!(super::request(None, 7)["args"]["activity"].is_null());
    }

    #[test]
    fn a_line_has_the_length_discord_takes() {
        assert_eq!(line(" X\n"), "“X”");
        assert_eq!(line("U2"), "U2");
        assert_eq!(line(&"ş".repeat(500)).chars().count(), 128);
    }

    #[test]
    fn the_last_song_is_shown_after_the_greeting() {
        let ping = (PING, json!({ "a": 1 }));
        let fake = Fake::new(&[ready(), ping, done()]);
        let songs = [Some(song("Eski", "Biri")), Some(song("Yalan", "Sıla"))];
        assert_eq!(run(&fake, &songs, true), [Link::Shown]);
        let told = fake.told();
        assert_eq!(
            told[0],
            (HELLO, json!({ "v": 1, "client_id": "123456789012345678" }))
        );
        assert_eq!(told[1].1["args"]["activity"]["details"], "Yalan");
        assert_eq!(told[2], (PONG, json!({ "a": 1 })));
        assert_eq!(told.len(), 3);
    }

    #[test]
    fn a_missing_or_refusing_discord_is_told_apart() {
        let songs = [Some(song("Yalan", "Sıla"))];
        assert_eq!(run(&Fake::default(), &songs, false), [Link::Missing]);
        let refusing = Fake::new(&[(CLOSE, json!({ "code": 4000 }))]);
        assert_eq!(run(&refusing, &songs, true), [Link::Refused]);
        let closing = Fake::new(&[(CLOSE, json!({ "code": 1000 }))]);
        assert_eq!(run(&closing, &songs, true), [Link::Missing]);
        let huge = Fake::default();
        huge.answers
            .borrow_mut()
            .extend([1, 0, 0, 0, 255, 255, 255, 255]);
        assert_eq!(run(&huge, &songs, true), [Link::Missing]);
    }

    #[test]
    fn a_discord_that_began_anew_is_greeted_again() {
        let pipes = RefCell::new(VecDeque::from([
            Fake::new(&[ready(), done()]),
            Fake::new(&[ready(), done()]),
        ]));
        let second = pipes.borrow()[1].clone();
        let (tx, inbox) = channel();
        tx.send(Some(song("Yalan", "Sıla"))).unwrap();
        let tx = RefCell::new(Some(tx));
        serve(
            &inbox,
            "1",
            || {
                let next = pipes.borrow_mut().pop_front();
                next.ok_or(io::ErrorKind::NotFound.into())
            },
            |link| {
                assert_eq!(link, Link::Shown);
                let sender = tx.take().unwrap();
                // The first pipe has no more answers, so it breaks at this song.
                if pipes.borrow().len() == 1 {
                    sender.send(Some(song("Vaziyetler", "Sıla"))).unwrap();
                    tx.replace(Some(sender));
                }
            },
        );
        assert_eq!(
            second.told()[1].1["args"]["activity"]["details"],
            "Vaziyetler"
        );
    }

    #[test]
    fn it_stays_off_without_an_id_of_the_users() {
        assert_eq!(status(), "Kapalı.");
        set_on(true);
        assert!(!on());
        assert_eq!(status(), "Önce Discord uygulama kimliğini yapıştır.");
        for bad in ["abc", "1234", "12345678901234567x", &"1".repeat(21)] {
            set_id(bad);
            assert_eq!(id(), "", "{bad}");
        }
        set_id(" 123456789012345678 ");
        assert!(!on(), "an id alone turns nothing on");
        set_on(true);
        assert!(on());
        // Without its id it cannot go on.
        set_id("");
        assert!(!on());
        assert_eq!(status(), "Kapalı.");
    }
}
