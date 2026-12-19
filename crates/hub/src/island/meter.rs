//! How loud the default speakers play now, for the music notch's bars. A small thread asks Core
//! Audio's peak meter 20 times a second; it runs only while the music notch shows something that
//! plays.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

use windows::Win32::{
    Media::Audio::{
        Endpoints::IAudioMeterInformation, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole,
        eRender,
    },
    System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    },
};

const EVERY: Duration = Duration::from_millis(50);
/// After the speakers went away, try again this often and this many times.
const RETRY: Duration = Duration::from_secs(1);
const RETRIES: u32 = 30;

/// The peak of everything the speakers play, not only the player.
// shortcut: the whole endpoint's peak; ask the player's own audio session if other sounds ever
// move the bars too much. It moves to new default speakers only when the old ones go away;
// listen to IMMNotificationClient if a plain switch ever leaves the bars still.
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
    // A failure leaves NaN, and the bars fall back to their calm loop. Unplugged or switched
    // speakers fail the reads, so it opens the new default again, a bounded number of times.
    for _ in 0..=RETRIES {
        if read(peak, stop).is_ok() || stop.load(Ordering::Relaxed) {
            break;
        }
        peak.store(f32::NAN.to_bits(), Ordering::Relaxed);
        std::thread::sleep(RETRY);
    }
    peak.store(f32::NAN.to_bits(), Ordering::Relaxed);
    // SAFETY: pairs the successful CoInitializeEx above; every COM object is gone by now.
    unsafe { CoUninitialize() };
}

fn read(peak: &AtomicU32, stop: &AtomicBool) -> windows::core::Result<()> {
    // SAFETY: plain COM calls in this thread's apartment.
    let meter: IAudioMeterInformation = unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices
            .GetDefaultAudioEndpoint(eRender, eConsole)?
            .Activate(CLSCTX_ALL, None)?
    };
    while !stop.load(Ordering::Relaxed) {
        // SAFETY: a plain query.
        let now = unsafe { meter.GetPeakValue() }?;
        peak.store(now.to_bits(), Ordering::Relaxed);
        std::thread::sleep(EVERY);
    }
    Ok(())
}

/// The bars' level from the last one and a new peak: up at once, down slowly, and louder for the
/// quiet part, as ears hear it.
pub fn ease(last: f32, peak: f32) -> f32 {
    let target = peak.clamp(0.0, 1.0).sqrt();
    let rate = if target > last { 0.7 } else { 0.18 };
    (last + (target - last) * rate).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_jumps_up_and_falls_slowly() {
        let up = ease(0.0, 0.25);
        assert!((up - 0.35).abs() < 1e-6, "sqrt(0.25) × 0.7, got {up}");
        let down = ease(0.5, 0.0);
        assert!((down - 0.41).abs() < 1e-6, "0.5 − 0.5 × 0.18, got {down}");
        assert_eq!(ease(1.0, 4.0), 1.0, "held at the top");
        assert_eq!(ease(0.0, -1.0), 0.0);
        let mut level = 1.0;
        for _ in 0..40 {
            level = ease(level, 0.0);
        }
        assert!(level < 0.001, "silence falls to zero in 2 s, got {level}");
    }
}
