//! Runs the full watcher against whatever is on screen for 20 s and prints its cost.
//! Nothing is saved. Usage: `cargo run --release --example measure_game [hz]`, or with the word
//! `desktop` to measure the ambient light outside games for 30 s.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use lantern_game::{GameConfig, GameEvent, GameWatcher, HealthRegion, Profile, Region, RegionKind};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

fn cpu_time() -> Duration {
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: every pointer refers to a live local.
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
        .expect("process times");
    }
    let ticks = |f: FILETIME| u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}

fn working_set() -> (f64, f64) {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of_val(&counters) as u32;
    // SAFETY: `counters` is a live local of the given size.
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) }.expect("memory info");
    let mib = |bytes: usize| bytes as f64 / (1024.0 * 1024.0);
    (mib(counters.WorkingSetSize), mib(counters.PagefileUsage))
}

fn report(label: &str, seconds: f64, cpu: Duration) {
    let (working, private) = working_set();
    println!(
        "{label}: cpu {:.0} ms in {seconds:.0} s = {:.2} % of one core, working set {working:.1} MiB, private {private:.1} MiB",
        cpu.as_secs_f64() * 1000.0,
        cpu.as_secs_f64() / seconds * 100.0,
    );
}

/// Known games are left out, so one that is open does not take over.
fn desktop() {
    let colors = Arc::new(AtomicU32::new(0));
    let counter = colors.clone();
    let config = GameConfig {
        ambient: true,
        ambient_always: true,
        excluded: lantern_game::KNOWN_GAMES
            .iter()
            .flat_map(|g| g.exes)
            .map(ToString::to_string)
            .chain(lantern_game::foreground::current().map(|w| w.exe))
            .collect(),
        ..GameConfig::default()
    };
    let watcher = GameWatcher::spawn(config, move |e| {
        counter.fetch_add(
            e.iter()
                .map(|e| u32::from(matches!(e, GameEvent::Ambient(_))))
                .sum(),
            Ordering::Relaxed,
        );
    })
    .expect("watcher thread");
    std::thread::sleep(Duration::from_secs(3));
    let (cpu, before) = (cpu_time(), colors.load(Ordering::Relaxed));
    std::thread::sleep(Duration::from_secs(30));
    report("desktop", 30.0, cpu_time() - cpu);
    println!(
        "{} colour changes, {:?}",
        colors.load(Ordering::Relaxed) - before,
        watcher.status(),
    );
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("desktop") {
        return desktop();
    }
    let capture_hz = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(10);
    let events = Arc::new(AtomicU32::new(0));
    let counter = events.clone();
    let mut config = GameConfig {
        capture_hz,
        ambient: true,
        ..GameConfig::default()
    };
    let watcher = GameWatcher::spawn(config.clone(), move |e| {
        if !matches!(e[..], [GameEvent::GameStarted(_), ..]) {
            counter.fetch_add(1, Ordering::Relaxed);
        }
    })
    .expect("watcher thread");

    let start = Instant::now();
    let cpu = cpu_time();
    let mut running = 0;
    for second in 1..=20 {
        // Treats whatever the user has in front as a game, so the full path runs.
        if let Some(window) = lantern_game::foreground::current()
            && !config.profiles.iter().any(|p| p.exe == window.exe)
        {
            config.profiles.push(Profile {
                exe: window.exe,
                name: String::new(),
                health: Some(HealthRegion {
                    rect: Region {
                        x: 0.02,
                        y: 0.9,
                        w: 0.2,
                        h: 0.03,
                    },
                    kind: RegionKind::Bar {
                        direction: Default::default(),
                        colors: vec![[200, 30, 30]],
                        full: 1.0,
                        track: None,
                    },
                }),
            });
            watcher.update(config.clone());
        }
        std::thread::sleep(
            (start + Duration::from_secs(second)).saturating_duration_since(Instant::now()),
        );
        let status = watcher.status();
        running += u32::from(status.capture == lantern_game::CaptureState::Running);
        if second == 20 {
            println!(
                "capture {:?}, health source {:?}",
                status.capture, status.health_source
            );
        }
    }
    report("active", start.elapsed().as_secs_f64(), cpu_time() - cpu);
    println!(
        "{capture_hz} Hz, capture running in {running} of 20 samples, {} events, last frame {:?}",
        events.load(Ordering::Relaxed),
        watcher.grab_frame().map(|i| (i.width, i.height)),
    );

    // With no profile the same window is no longer a game, so everything is released.
    config.profiles.clear();
    watcher.update(config);
    std::thread::sleep(Duration::from_secs(1));
    let cpu = cpu_time();
    std::thread::sleep(Duration::from_secs(5));
    report("idle", 5.0, cpu_time() - cpu);
}
