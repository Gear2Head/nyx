//! Runs system loopback for 20 seconds and prints what it costs.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use lantern_audio::{AudioConfig, AudioReactor};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

const SECONDS: u64 = 20;

fn cpu_ms() -> windows::core::Result<f64> {
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )?;
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Ok((ticks(kernel) + ticks(user)) as f64 / 10_000.0)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let sent = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&sent);
    let before = cpu_ms()?;
    let reactor = AudioReactor::spawn(AudioConfig::default(), move |_| {
        counter.fetch_add(1, Ordering::Relaxed);
    })?;
    for _ in 0..SECONDS / 5 {
        std::thread::sleep(Duration::from_secs(5));
        println!("{:?}", reactor.levels());
    }
    let cpu = cpu_ms()? - before;

    let mut memory = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, size)? };
    println!(
        "cpu {cpu:.1} ms in {SECONDS} s ({:.3}% of one core)",
        cpu / (SECONDS as f64 * 10.0)
    );
    println!(
        "working set {:.1} MiB, private {:.1} MiB, colours sent {}",
        memory.WorkingSetSize as f64 / 1_048_576.0,
        memory.PagefileUsage as f64 / 1_048_576.0,
        sent.load(Ordering::Relaxed)
    );
    Ok(())
}
