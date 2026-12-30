//! A film of one monitor with the sound of the computer, as an MP4 file on this computer. Nothing
//! is sent anywhere. The microphone is in it only when [`Options::microphone`] says so.

mod film;
mod screen;
mod time;

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use lantern_audio::{Source, TAP_RATE, Tap};
use windows::{
    Win32::{
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    },
    core::HSTRING,
};

use film::{Film, Media};
use screen::{Picture, Screen};
use time::{Mixer, Pace};

/// With less than this left on the disk no recording begins and one that runs ends.
const LEAST_FREE: u64 = 1 << 30;
/// How often the disk and the monitor are looked at.
const LOOK: Duration = Duration::from_secs(1);
/// Windows gives the first picture at once; without one in this time it gives none.
const FIRST: Duration = Duration::from_secs(5);
/// Longer between two rounds and the computer slept.
const SLEPT: Duration = Duration::from_secs(10);
/// The sound is written this much behind, so what is still on its way has its place.
const BEHIND: Duration = Duration::from_millis(200);

pub struct Options {
    /// An `.mp4` that is not there yet, in a folder that is.
    pub file: PathBuf,
    pub microphone: bool,
}

/// Why a recording ended. What was recorded until then is in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// [`Recorder`] was dropped or asked to.
    Asked,
    DiskFull,
    MonitorGone,
    /// The monitor has another resolution or orientation, which one film cannot hold.
    Resized,
    Slept,
    /// Windows' words for what broke.
    Broken(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    /// The first picture is in the film.
    Began,
    Ended {
        why: End,
        length: Duration,
    },
    /// There is no film, for this reason.
    Failed(String),
}

/// A recording under way. Dropping it ends the film and waits until the file is whole.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Records the monitor under the pointer. `news` is called on the recorder's thread, last with
    /// [`News::Ended`] or [`News::Failed`].
    pub fn start(options: Options, news: impl Fn(News) + Send + 'static) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let asked = stop.clone();
        let thread = thread::Builder::new()
            .name("nyx-record".into())
            .spawn(move || {
                let last = match record(&options, &asked, || news(News::Began)) {
                    Ok((why, length)) => News::Ended { why, length },
                    Err(why) => {
                        // Without a first picture there is nothing in it.
                        let _ = fs::remove_file(&options.file);
                        News::Failed(why)
                    }
                };
                news(last);
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }

    /// Asks for the end; [`News::Ended`] tells when the file is whole.
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Bytes the user may still write where `file` goes; `None` when Windows does not say.
fn free(file: &Path) -> Option<u64> {
    let mut free = 0;
    let folder = HSTRING::from(file.parent()?);
    // SAFETY: the string and the number outlive the call.
    unsafe { GetDiskFreeSpaceExW(&folder, Some(&mut free), None, None) }.ok()?;
    Some(free)
}

fn full(free: Option<u64>) -> bool {
    free.is_some_and(|free| free < LEAST_FREE)
}

/// The performance counter in 100 ns units, as the sound's packets have it.
fn counter() -> i64 {
    let (mut now, mut rate) = (0, 0);
    // SAFETY: both numbers outlive the calls, which never fail on this Windows.
    unsafe {
        let _ = QueryPerformanceCounter(&mut now);
        let _ = QueryPerformanceFrequency(&mut rate);
    }
    (i128::from(now) * 10_000_000 / i128::from(rate.max(1))) as i64
}

/// The frame of sound at `units` of 100 ns.
fn frame(units: i64) -> i64 {
    (i128::from(units) * i128::from(TAP_RATE) / 10_000_000) as i64
}

fn units(time: Duration) -> i64 {
    (time.as_nanos() / 100) as i64
}

/// What Windows says of `e`, or its number where it says nothing.
fn words(e: &windows::core::Error) -> String {
    let said = e.message();
    if said.trim().is_empty() {
        format!("hata {:#010x}", e.code().0)
    } else {
        said.trim().trim_end_matches('.').to_owned()
    }
}

fn record(
    options: &Options,
    stop: &AtomicBool,
    began: impl FnOnce(),
) -> Result<(End, Duration), String> {
    let failed = |e: windows::core::Error| words(&e);
    if full(free(&options.file)) {
        return Err("diskte 1 GB'tan az yer var".into());
    }
    // Before all that is made with it, so it goes last.
    let _media = Media::start().map_err(failed)?;
    let mut taps = vec![Tap::new(Source::System).map_err(failed)?];
    if options.microphone {
        let tap = Tap::new(Source::Microphone).map_err(failed)?;
        if !tap.hears() {
            return Err("mikrofon açılamadı".into());
        }
        taps.push(tap);
    }
    let screen = Screen::open().map_err(failed)?;
    let waiting = Instant::now();
    let mut picture = loop {
        match screen.picture().map_err(failed)? {
            Picture::New(picture) => break picture,
            Picture::Resized => return Err("ekran çözünürlüğü değişti".into()),
            Picture::Same if stop.load(Relaxed) => return Err("başlamadan durduruldu".into()),
            Picture::Same if waiting.elapsed() > FIRST => {
                return Err("Windows ekranın görüntüsünü vermedi".into());
            }
            Picture::Same => thread::sleep(Duration::from_millis(10)),
        }
    };
    let mut film = Film::create(&options.file, screen.device(), screen.film()).map_err(failed)?;

    let (start, zero) = (Instant::now(), counter());
    let mut mixer = Mixer::<2>::new();
    let mut pace = Pace::default();
    let (mut round, mut looked) = (Duration::ZERO, Duration::ZERO);
    let mut hear = |mixer: &mut Mixer<2>| {
        for (i, tap) in taps.iter_mut().enumerate() {
            tap.read(|at, frames| {
                mixer.place(i, at.map(|at| frame(at as i64 - zero)), frames);
            });
        }
    };
    began();
    let why = loop {
        let now = start.elapsed();
        if stop.load(Relaxed) {
            break End::Asked;
        }
        if now - round > SLEPT {
            break End::Slept;
        }
        round = now;
        if now - looked >= LOOK {
            looked = now;
            if full(free(&options.file)) {
                break End::DiskFull;
            }
            if screen.gone() {
                break End::MonitorGone;
            }
        }
        match screen.picture() {
            Ok(Picture::New(new)) => picture = new,
            Ok(Picture::Same) => {}
            Ok(Picture::Resized) => break End::Resized,
            Err(e) => break End::Broken(words(&e)),
        }
        hear(&mut mixer);
        let sound = mixer.take(frame(units(now.saturating_sub(BEHIND))));
        let shown = pace.due(now).map_or(Ok(()), |n| film.show(&picture, n));
        if let Err(e) = shown.and_then(|()| film.sound(&sound)) {
            break End::Broken(words(&e));
        }
        thread::sleep(pace.wait(start.elapsed()));
    };
    // After a sleep the rest of the sound would be that long.
    let length = if why == End::Slept {
        round
    } else {
        start.elapsed()
    };
    hear(&mut mixer);
    let rest = film.sound(&mixer.take(frame(units(length))));
    let closed = rest.and(film.close());
    Ok(match closed {
        // What broke first says more than what came of it.
        Err(e) if !matches!(why, End::Broken(_)) => (End::Broken(words(&e)), length),
        _ => (why, length),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn moments_and_frames_of_sound_agree() {
        assert_eq!(frame(10_000_000), 48_000);
        assert_eq!(frame(-10_000_000), -48_000);
        assert_eq!(frame(units(Duration::from_secs(4 * 3600))), 691_200_000);
        let before = counter();
        thread::sleep(Duration::from_millis(20));
        assert!((150_000..50_000_000).contains(&(counter() - before)));
    }

    #[test]
    fn a_nearly_full_disk_ends_it_and_an_unknown_one_does_not() {
        assert!(full(Some(LEAST_FREE - 1)));
        assert!(!full(Some(LEAST_FREE)) && !full(None));
        assert!(free(&std::env::temp_dir().join("a.mp4")).is_some());
        assert_eq!(free(Path::new(r"Z:\yok\boyle\a.mp4")), None);
    }

    /// Records for real where the test runs, which many computers of tests cannot; either way it
    /// ends, says so last and leaves no file without a film.
    #[test]
    fn it_ends_when_dropped_and_says_so() {
        let file = std::env::temp_dir().join(format!("nyx-record-{}.mp4", std::process::id()));
        let (tell, told) = mpsc::channel();
        let options = Options {
            file: file.clone(),
            microphone: false,
        };
        let recorder = Recorder::start(options, move |news| tell.send(news).unwrap()).unwrap();
        let first = told.recv_timeout(Duration::from_secs(60)).unwrap();
        if first == News::Began {
            thread::sleep(Duration::from_millis(500));
        }
        drop(recorder);
        let last = told.iter().last().unwrap_or(first);
        eprintln!("{last:?}");
        assert_eq!(file.exists(), matches!(last, News::Ended { .. }));
        let _ = fs::remove_file(file);
    }
}
