//! Measures what an idle `Voice` costs: listens to the real microphone and registers the hotkey.
//! Run in a quiet room with `cargo run --release -p nyx-voice --example idle_cost`.

use std::time::Duration;

use nyx_voice::{Config, Voice};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

const WINDOW: Duration = Duration::from_secs(30);

fn cpu_and_rss() -> windows::core::Result<(Duration, f64)> {
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )?;
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size).ok()?;
    }
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    let cpu = Duration::from_nanos((ticks(kernel) + ticks(user)) * 100);
    Ok((cpu, counters.WorkingSetSize as f64 / 1_048_576.0))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (_, before) = cpu_and_rss()?;
    let (voice, events) = Voice::start(Config::new()?)?;
    std::thread::sleep(Duration::from_secs(5));
    let (cpu_start, loaded) = cpu_and_rss()?;
    std::thread::sleep(WINDOW);
    let (cpu_end, after) = cpu_and_rss()?;
    drop(voice);
    for event in events.try_iter() {
        println!("{event:?}");
    }
    let busy = (cpu_end - cpu_start).as_secs_f64() / WINDOW.as_secs_f64() * 100.0;
    println!("idle cpu {busy:.3} % of one core, rss {before:.1} -> {loaded:.1} -> {after:.1} MB");
    Ok(())
}
