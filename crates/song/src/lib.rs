//! Names the song that the PC plays. The sound stays in memory here; only its [`signature`]
//! leaves the PC, and only while [`recognize`] runs.

mod service;
mod signature;

use std::fmt;
use std::ops::ControlFlow;
use std::sync::atomic::{
    AtomicBool,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use lantern_audio::Status;

/// Seconds of sound after which the service is asked.
const ASK_AT: [f32; 3] = [4.0, 8.0, 12.0];
/// A little over the last of [`ASK_AT`], for the start of the capture.
const LISTEN: Duration = Duration::from_millis(12_500);
const SILENT_AFTER: Duration = Duration::from_secs(4);
/// Seconds of new sound that are worth one more question at the end.
const WORTH: f32 = 2.0;
/// -60 dB: the noise of an idle output stays below it.
const QUIET: f32 = 0.001;
/// How late a cancel is noticed.
const TICK: Duration = Duration::from_millis(50);
const ANSWER_LIMIT: Duration = Duration::from_secs(12);

/// Set while a [`recognize`] runs.
static BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Song {
    pub title: String,
    pub artist: String,
    /// Its page on www.shazam.com.
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Another search is still running.
    Busy,
    Cancelled,
    /// Nothing is playing.
    Silent,
    /// The service does not know what it heard.
    NotFound,
    /// The service could not be reached or did not answer in time.
    Offline,
    /// The service answered with this HTTP status instead of a result.
    Refused(u16),
    /// The service answered in a way this version does not understand.
    Changed,
    /// The sound of the PC could not be captured.
    Capture(Status),
    /// Windows failed at something else. The detail is for a log, not for the user.
    System(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Busy => "Zaten bir şarkı arıyorum.",
            Error::Cancelled => "Şarkı arama iptal edildi.",
            Error::Silent => "Şu an bilgisayarda çalan bir ses yok.",
            Error::NotFound => "Bu şarkıyı tanıyamadım.",
            Error::Offline => "Şarkı tanıma servisine ulaşılamadı.",
            Error::Refused(status) => {
                return write!(f, "Şarkı tanıma servisi isteği reddetti ({status}).");
            }
            Error::Changed => "Şarkı tanıma servisi beklenmedik bir yanıt verdi.",
            Error::Capture(_) => "Bilgisayarın sesi dinlenemedi.",
            Error::System(_) => "Şarkı arama bir Windows hatası yüzünden yapılamadı.",
        })
    }
}

impl std::error::Error for Error {}

/// Holds a flag until it is dropped, a panic included.
struct Turn<'a>(&'a AtomicBool);

impl<'a> Turn<'a> {
    fn take(flag: &'a AtomicBool) -> Result<Self, Error> {
        if flag.swap(true, Acquire) {
            return Err(Error::Busy);
        }
        Ok(Self(flag))
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.store(false, Release);
    }
}

type Block = Result<(Vec<f32>, f32), Status>;

/// Listens for up to twelve seconds to what the PC plays and asks who it is after four, eight and
/// twelve, until there is an answer. Blocks: run it off the UI thread. `stop` ends it early.
/// Only one search runs at a time; another call gets [`Error::Busy`] at once.
pub fn recognize(stop: &AtomicBool) -> Result<Song, Error> {
    let _turn = Turn::take(&BUSY)?;
    // Bounded by the time that `LISTEN` allows.
    let (tx, rx) = mpsc::channel();
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        thread::Builder::new()
            .name("nyx-song".into())
            .spawn_scoped(scope, || {
                let tx = tx;
                let started = Instant::now();
                let heard = lantern_audio::listen(|samples, rate| {
                    if done.load(Relaxed) || started.elapsed() > LISTEN {
                        return ControlFlow::Break(());
                    }
                    if !samples.is_empty() && tx.send(Ok((samples.to_vec(), rate))).is_err() {
                        return ControlFlow::Break(());
                    }
                    ControlFlow::Continue(())
                });
                if let Err(status) = heard {
                    // Nobody listens any more after an early match.
                    let _ = tx.send(Err(status));
                }
            })
            .map_err(|e| Error::System(e.to_string()))?;
        let song = follow(&rx, stop, |sound, rate| {
            let signature = signature::signature(sound, rate);
            let millis = millis(sound, rate);
            answer(stop, move || service::ask(&signature, millis))
        });
        done.store(true, Relaxed);
        song
    })
}

fn millis(sound: &[f32], rate: f32) -> u32 {
    (sound.len() as f32 / rate * 1000.0) as u32
}

/// Collects the sound and asks about all of it so far at each of [`ASK_AT`].
fn follow(
    blocks: &Receiver<Block>,
    stop: &AtomicBool,
    mut ask: impl FnMut(&[f32], f32) -> Result<Option<Song>, Error>,
) -> Result<Song, Error> {
    let mut started = Instant::now();
    let mut sound: Vec<f32> = Vec::new();
    let mut rate = 0.0;
    let (mut asked, mut asked_at) = (0, 0.0);
    while asked < ASK_AT.len() {
        if stop.load(Relaxed) {
            return Err(Error::Cancelled);
        }
        let mut lost = None;
        let ended = match blocks.recv_timeout(TICK) {
            Ok(Ok((block, now))) => {
                // Another output device: one signature cannot hold sound of two rates.
                if now != rate && !sound.is_empty() {
                    sound.clear();
                    (started, asked_at) = (Instant::now(), 0.0);
                }
                // Silence before the song says nothing about it.
                if !sound.is_empty() || block.iter().any(|s| s.abs() > QUIET) {
                    rate = now;
                    sound.extend(block);
                }
                false
            }
            Ok(Err(status)) => {
                lost = Some(status);
                true
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => true,
        };
        if sound.is_empty() {
            if let Some(status) = lost {
                return Err(Error::Capture(status));
            }
            if ended || started.elapsed() >= SILENT_AFTER {
                // Only sound sets the rate, and a device change may have cleared that sound.
                return Err(if rate > 0.0 {
                    Error::NotFound
                } else {
                    Error::Silent
                });
            }
            continue;
        }
        let seconds = sound.len() as f32 / rate;
        if seconds >= ASK_AT[asked] || ended && seconds - asked_at >= WORTH {
            if let Some(song) = ask(&sound, rate)? {
                return Ok(song);
            }
            (asked, asked_at) = (asked + 1, seconds);
        }
        if let Some(status) = lost {
            return Err(Error::Capture(status));
        }
        if ended {
            break;
        }
    }
    Err(Error::NotFound)
}

/// What `call` gives, unless `stop` or [`ANSWER_LIMIT`] comes first; the request then ends on its
/// own, unheard.
fn answer(
    stop: &AtomicBool,
    call: impl FnOnce() -> Result<Option<Song>, Error> + Send + 'static,
) -> Result<Option<Song>, Error> {
    // The signature took a moment, and nothing may leave the PC after a cancel.
    if stop.load(Relaxed) {
        return Err(Error::Cancelled);
    }
    let (tx, rx) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("nyx-song-ask".into())
        .spawn(move || {
            let _ = tx.send(call());
        })
        .map_err(|e| Error::System(e.to_string()))?;
    let started = Instant::now();
    while started.elapsed() < ANSWER_LIMIT {
        if stop.load(Relaxed) {
            return Err(Error::Cancelled);
        }
        match rx.recv_timeout(TICK) {
            Err(RecvTimeoutError::Timeout) => {}
            Ok(answer) => return answer,
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Error::System("Şarkı araması yarıda kaldı.".into()));
            }
        }
    }
    Err(Error::Offline)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;
    static GO: AtomicBool = AtomicBool::new(false);

    fn song() -> Song {
        Song {
            title: "a".into(),
            artist: "b".into(),
            link: None,
        }
    }

    /// `quiet` seconds of silence and `loud` ones of sound, after which the capture ends.
    fn played(quiet: f32, loud: f32) -> Receiver<Block> {
        let (tx, rx) = mpsc::channel();
        let silence = vec![0.0; (quiet * RATE) as usize];
        let sound = (0..(loud * RATE) as usize).map(|i| (i as f32 * 0.1).sin() * 0.3);
        let all: Vec<f32> = silence.into_iter().chain(sound).collect();
        for block in all.chunks(1024) {
            tx.send(Ok((block.to_vec(), RATE))).unwrap();
        }
        rx
    }

    /// The seconds at which it asked, and the result, when the question `right` is answered.
    fn questions(rx: &Receiver<Block>, right: usize) -> (Vec<u32>, Result<Song, Error>) {
        let mut asked = Vec::new();
        let result = follow(rx, &GO, |sound, rate| {
            asked.push(millis(sound, rate) / 1000);
            Ok((asked.len() == right).then(song))
        });
        (asked, result)
    }

    #[test]
    fn it_asks_early_and_stops_at_the_first_match() {
        assert_eq!(questions(&played(0.0, 13.0), 1), (vec![4], Ok(song())));
        assert_eq!(questions(&played(3.0, 13.0), 2), (vec![4, 8], Ok(song())));
        let never = (vec![4, 8, 12], Err(Error::NotFound));
        assert_eq!(questions(&played(0.0, 20.0), 0), never);
    }

    #[test]
    fn the_end_of_the_sound_is_worth_a_question_only_when_long_enough() {
        assert_eq!(questions(&played(1.0, 3.0), 1), (vec![3], Ok(song())));
        assert_eq!(questions(&played(0.0, 7.0), 2), (vec![4, 7], Ok(song())));
        let once = (vec![4], Err(Error::NotFound));
        assert_eq!(questions(&played(0.0, 5.0), 0), once);
        let short = (vec![], Err(Error::NotFound));
        assert_eq!(questions(&played(0.0, 1.0), 0), short);
    }

    #[test]
    fn silence_a_lost_device_a_cancel_and_a_failed_question_end_it() {
        let ask = |_: &[f32], _| panic!("nothing to ask about");
        assert_eq!(follow(&played(5.0, 0.0), &GO, ask), Err(Error::Silent));
        assert_eq!(follow(&played(0.0, 0.0), &GO, ask), Err(Error::Silent));

        let (tx, rx) = mpsc::channel();
        tx.send(Err(Status::NoDevice)).unwrap();
        let lost = Err(Error::Capture(Status::NoDevice));
        assert_eq!(follow(&rx, &GO, ask), lost);

        let stop = AtomicBool::new(true);
        assert_eq!(
            follow(&played(0.0, 13.0), &stop, ask),
            Err(Error::Cancelled)
        );
        let offline = follow(&played(0.0, 13.0), &GO, |_, _| Err(Error::Offline));
        assert_eq!(offline, Err(Error::Offline));
    }

    #[test]
    fn a_cancelled_question_is_never_sent() {
        let (tx, rx) = mpsc::channel();
        let call = move || {
            tx.send(()).unwrap();
            Ok(None)
        };
        let cancelled = answer(&AtomicBool::new(true), call);
        assert_eq!(cancelled, Err(Error::Cancelled));
        // The call and its sender were dropped without a message.
        assert!(rx.recv().is_err());
    }

    #[test]
    fn a_cancel_does_not_wait_for_the_answer() {
        let stop = AtomicBool::new(false);
        let (sent, asked) = mpsc::channel();
        let slow = move || {
            sent.send(()).unwrap();
            thread::sleep(Duration::from_secs(5));
            Ok(None)
        };
        let started = Instant::now();
        thread::scope(|scope| {
            let result = scope.spawn(|| answer(&stop, slow));
            asked.recv().unwrap();
            stop.store(true, Relaxed);
            assert_eq!(result.join().unwrap(), Err(Error::Cancelled));
        });
        assert!(started.elapsed() < Duration::from_secs(4));
        assert_eq!(answer(&GO, || Ok(Some(song()))), Ok(Some(song())));
    }

    #[test]
    fn sound_before_a_lost_device_is_still_asked_about() {
        let lost = |loud: f32| {
            let (tx, rx) = mpsc::channel();
            let sound = vec![0.3; (loud * RATE) as usize];
            tx.send(Ok((sound, RATE))).unwrap();
            tx.send(Err(Status::NoDevice)).unwrap();
            rx
        };
        let error = Err(Error::Capture(Status::NoDevice));
        assert_eq!(questions(&lost(3.0), 1), (vec![3], Ok(song())));
        assert_eq!(questions(&lost(3.0), 0), (vec![3], error.clone()));
        assert_eq!(questions(&lost(1.0), 1), (vec![], error));
    }

    #[test]
    fn a_device_of_another_rate_starts_the_sound_again() {
        let (tx, rx) = mpsc::channel();
        for (seconds, rate) in [(5.0, RATE), (3.0, 44_100.0)] {
            let sound = vec![0.3; (seconds * rate) as usize];
            tx.send(Ok((sound, rate))).unwrap();
        }
        drop(tx);
        let mut heard = Vec::new();
        let result = follow(&rx, &GO, |sound, rate| {
            heard.push((millis(sound, rate), rate));
            Ok(None)
        });
        assert_eq!(heard, [(5000, RATE), (3000, 44_100.0)]);
        assert_eq!(result, Err(Error::NotFound));
    }

    #[test]
    fn a_second_search_is_told_at_once_that_one_runs() {
        let turn = Turn::take(&BUSY).unwrap();
        assert_eq!(recognize(&GO), Err(Error::Busy));
        drop(turn);
        assert!(Turn::take(&BUSY).is_ok());
    }

    #[test]
    fn the_detail_of_a_system_error_is_not_shown() {
        let shown = Error::System("0x80070005".into()).to_string();
        assert!(!shown.contains("0x8007"), "{shown}");
    }

    /// `NYX_SONG_PCM` names a file of mono 48 kHz little-endian 32-bit floats.
    #[test]
    #[ignore = "asks the real service, up to three times"]
    fn the_service_knows_a_song() {
        let file = std::env::var("NYX_SONG_PCM").expect("NYX_SONG_PCM is not set");
        let bytes = std::fs::read(file).unwrap();
        let (tx, rx) = mpsc::channel();
        for block in bytes.chunks(4096) {
            let block = block.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b));
            tx.send(Ok((block.collect(), RATE))).unwrap();
        }
        drop(tx);
        let found = follow(&rx, &GO, |sound, rate| {
            let answer = service::ask(&signature::signature(sound, rate), millis(sound, rate));
            println!("after {} ms: {answer:?}", millis(sound, rate));
            answer
        });
        println!("{found:?}");
        assert!(found.is_ok());
    }
}
