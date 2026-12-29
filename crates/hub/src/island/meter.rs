//! How loud the default speakers play now, for the music notch's bars. A small thread asks Core
//! Audio's peak meter 20 times a second; it runs only while the music notch shows something that
//! plays.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use windows::Win32::{
    Media::Audio::{Endpoints::IAudioMeterInformation, eConsole, eRender},
    System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
};

use super::volume;

const EVERY: Duration = Duration::from_millis(50);
/// After the speakers went away, try again after this, waiting longer each time up to [`SLOWEST`].
const RETRY: Duration = Duration::from_secs(1);
const SLOWEST: Duration = Duration::from_secs(5);

/// The peak of everything the speakers play, not only the player.
// shortcut: the whole endpoint's peak; ask the player's own audio session if other sounds ever
// move the bars too much.
pub struct Meter {
    /// The last peak as `f32` bits; NaN until the first reading or after a failure.
    peak: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
}

impl Meter {
    pub fn start() -> std::io::Result<Self> {
        let peak = Arc::new(AtomicU32::new(f32::NAN.to_bits()));
        let stop = Arc::new(AtomicBool::new(false));
        let (out, quit) = (peak.clone(), stop.clone());
        // Not joined: a stuck audio driver must not hold the main thread. It ends at `stop`.
        std::thread::Builder::new()
            .name("island-meter".into())
            .spawn(move || run(&out, &quit))?;
        Ok(Self { peak, stop })
    }

    /// The last peak, 0 to 1; `None` while there is none to read.
    pub fn peak(&self) -> Option<f32> {
        let peak = f32::from_bits(self.peak.load(Ordering::Relaxed));
        peak.is_finite().then(|| peak.clamp(0.0, 1.0))
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn run(peak: &AtomicU32, stop: &AtomicBool) {
    // SAFETY: this thread joins the multithreaded apartment once and leaves it at the end.
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return;
    }
    // Other default speakers end the reads at once, and the meter opens the new ones. Without
    // the watch it moves only when the old ones fail.
    let moved = Arc::new(AtomicBool::new(false));
    let flag = moved.clone();
    let watch = volume::devices()
        .and_then(|devices| {
            volume::Watch::new(&devices, move || flag.store(true, Ordering::Relaxed))
        })
        .ok();
    // A failure leaves NaN, and the bars fall back to their calm loop. Unplugged or switched
    // speakers fail the reads, so it opens the new default again until it is stopped; the wait
    // starts short again once a read worked.
    let mut wait = RETRY;
    while !stop.load(Ordering::Relaxed) {
        let mut heard = false;
        if read(peak, stop, &moved, &mut heard).is_ok() {
            break;
        }
        if moved.swap(false, Ordering::Relaxed) {
            wait = RETRY;
            continue;
        }
        peak.store(f32::NAN.to_bits(), Ordering::Relaxed);
        if heard {
            wait = RETRY;
        }
        nap(wait, stop);
        wait = backoff(wait);
    }
    peak.store(f32::NAN.to_bits(), Ordering::Relaxed);
    drop(watch);
    // SAFETY: pairs the successful CoInitializeEx above; every COM object is gone by now.
    unsafe { CoUninitialize() };
}

/// The next wait after `wait` failed: twice as long, never above [`SLOWEST`].
fn backoff(wait: Duration) -> Duration {
    (wait * 2).min(SLOWEST)
}

/// Sleeps `time` in short naps, so a stop ends it within [`EVERY`].
fn nap(time: Duration, stop: &AtomicBool) {
    let end = Instant::now() + time;
    while !stop.load(Ordering::Relaxed) && Instant::now() < end {
        std::thread::sleep(EVERY);
    }
}

/// Reads until stopped, or until other speakers became the default; `heard` turns true once a
/// peak came through.
fn read(
    peak: &AtomicU32,
    stop: &AtomicBool,
    moved: &AtomicBool,
    heard: &mut bool,
) -> windows::core::Result<()> {
    // SAFETY: plain COM calls in this thread's apartment.
    let meter: IAudioMeterInformation = unsafe {
        volume::devices()?
            .GetDefaultAudioEndpoint(eRender, eConsole)?
            .Activate(CLSCTX_ALL, None)?
    };
    while !stop.load(Ordering::Relaxed) {
        if moved.load(Ordering::Relaxed) {
            return Err(windows::core::Error::empty());
        }
        // SAFETY: a plain query.
        let now = unsafe { meter.GetPeakValue() }?;
        peak.store(now.to_bits(), Ordering::Relaxed);
        *heard = true;
        std::thread::sleep(EVERY);
    }
    Ok(())
}

/// The bars' level from the last one and a new peak: up at once, down slowly, and louder for the
/// quiet part, as ears hear it. `beats` is the time since the last one in sixteenths of a second,
/// so the bars move the same at any frame rate.
pub fn ease(last: f32, peak: f32, beats: f32) -> f32 {
    let target = peak.clamp(0.0, 1.0).sqrt();
    let keep: f32 = if target > last { 0.3 } else { 0.82 };
    let rate = 1.0 - keep.powf(beats.max(0.0));
    (last + (target - last) * rate).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_wait_longer_up_to_5_s_and_a_stop_ends_the_wait() {
        let waits: Vec<u64> = std::iter::successors(Some(RETRY), |&w| Some(backoff(w)))
            .take(6)
            .map(|w| w.as_secs())
            .collect();
        assert_eq!(waits, [1, 2, 4, 5, 5, 5]);
        let start = Instant::now();
        nap(Duration::from_secs(60), &AtomicBool::new(true));
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "stopped: no wait"
        );
    }

    #[test]
    fn the_level_jumps_up_and_falls_slowly() {
        let up = ease(0.0, 0.25, 1.0);
        assert!((up - 0.35).abs() < 1e-6, "sqrt(0.25) × 0.7, got {up}");
        let down = ease(0.5, 0.0, 1.0);
        assert!((down - 0.41).abs() < 1e-6, "0.5 − 0.5 × 0.18, got {down}");
        assert_eq!(ease(1.0, 4.0, 1.0), 1.0, "held at the top");
        assert_eq!(ease(0.0, -1.0, 1.0), 0.0);
        let mut level = 1.0;
        for _ in 0..40 {
            level = ease(level, 0.0, 1.0);
        }
        assert!(level < 0.001, "silence falls to zero in 2 s, got {level}");
        let smooth = (0..4).fold(0.5, |level, _| ease(level, 0.0, 0.25));
        assert!(
            (smooth - down).abs() < 1e-5,
            "four short frames are one long: {smooth}"
        );
    }
}
