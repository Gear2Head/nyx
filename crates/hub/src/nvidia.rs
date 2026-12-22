//! The graphics card's temperature from NVIDIA's management library, which comes with the driver
//! and is loaded at run time. Without it there is simply no temperature.

use std::{
    path::Path,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nvml_wrapper::{Nvml, enum_wrappers::device::TemperatureSensor};

/// Cards read at most.
const MAX_CARDS: u32 = 8;

/// Opened at the first read. Never dropped: unloading the library while the process exits could hang.
static NVML: OnceLock<Option<Nvml>> = OnceLock::new();
/// How old a reading may be and still be told; the slow look asks every 30 s.
const FRESH: Duration = Duration::from_secs(60);
/// The last reading and when it came.
static LAST: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
/// A reading is under way.
static READING: AtomicBool = AtomicBool::new(false);

/// The library at `path`, `None` when it is not there or finds no driver.
fn load(path: &Path) -> Option<Nvml> {
    Nvml::builder().lib_path(path.as_os_str()).init().ok()
}

fn hottest(nvml: &Nvml) -> Option<u32> {
    let cards = nvml.device_count().ok()?.min(MAX_CARDS);
    (0..cards)
        .filter_map(|i| {
            let card = nvml.device_by_index(i).ok()?;
            card.temperature(TemperatureSensor::Gpu).ok()
        })
        .max()
}

fn keep(reading: Option<(Instant, u32)>) {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = reading;
}

/// The hottest card in °C as last read, or `None` when that was long ago. Each call has the next
/// one read on a thread: loading the library or waking the card would hold the main thread.
pub fn temperature() -> Option<u32> {
    if NVML.get().is_some_and(Option::is_none) {
        return None;
    }
    let last = *LAST.lock().unwrap_or_else(|e| e.into_inner());
    if !READING.swap(true, Ordering::AcqRel) {
        let spawned = thread::Builder::new().name("nyx-nvml".into()).spawn(|| {
            keep(read().map(|c| (Instant::now(), c)));
            READING.store(false, Ordering::Release);
        });
        if spawned.is_err() {
            READING.store(false, Ordering::Release);
        }
    }
    last.filter(|(at, _)| at.elapsed() < FRESH).map(|(_, c)| c)
}

// shortcut: the read may keep a laptop's sleeping card awake; ask its power state first if
// battery life shows it.
fn read() -> Option<u32> {
    NVML.get_or_init(|| {
        // The full path, so no other folder's file of this name is ever loaded.
        let root = std::env::var_os("SystemRoot")?;
        load(&Path::new(&root).join("System32").join("nvml.dll"))
    })
    .as_ref()
    .and_then(hottest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_driver_gives_no_temperature_and_no_panic() {
        assert!(load(Path::new("C:\\nyx-no-such-folder\\nvml.dll")).is_none());
        // With or without a card here, the read only answers.
        assert!(read().is_none_or(|c| c < 150));
    }

    #[test]
    fn a_reading_made_on_the_thread_is_told_until_it_is_old() {
        temperature();
        let started = Instant::now();
        while READING.load(Ordering::Acquire) && started.elapsed() < Duration::from_secs(10) {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(temperature().is_some(), read().is_some());
    }
}
