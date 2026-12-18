//! Processor, memory and network numbers for the island, read only when it asks.

use std::time::{Duration, Instant};

use sysinfo::{CpuRefreshKind, MemoryRefreshKind, Networks, RefreshKind, System};

/// A network count older than this gives an average over a stale stretch, so it starts anew.
const STALE: Duration = Duration::from_secs(3);

/// What the island shows; `None` until a value is really known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    pub cpu: Option<f32>,
    /// Used and total bytes.
    pub ram: Option<(u64, u64)>,
    /// Bytes per second down and up.
    pub net: Option<(f64, f64)>,
}

pub struct Sampler {
    system: System,
    /// A processor load needs two readings; the first one only starts the count.
    cpu_started: bool,
    networks: Option<Networks>,
    net_at: Option<Instant>,
}

impl Sampler {
    pub fn new() -> Result<Self, sysinfo::Error> {
        Ok(Self {
            system: System::new_with_specifics(RefreshKind::nothing())?,
            cpu_started: false,
            networks: None,
            net_at: None,
        })
    }

    pub fn cpu(&mut self) -> Option<f32> {
        self.system
            .refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage());
        let started = std::mem::replace(&mut self.cpu_started, true);
        started.then(|| self.system.global_cpu_usage())
    }

    pub fn full(&mut self) -> Sample {
        let cpu = self.cpu();
        self.system
            .refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        let total = self.system.total_memory();
        let ram = (total > 0).then(|| (self.system.used_memory(), total));
        Sample {
            cpu,
            ram,
            net: self.net(),
        }
    }

    fn net(&mut self) -> Option<(f64, f64)> {
        let now = Instant::now();
        let fresh = self.net_at.is_some_and(|at| now - at < STALE);
        if self.networks.is_none() {
            // Without a list of adapters the rates stay unknown; the next opening tries again.
            self.networks = Networks::new_with_refreshed_list().ok();
        }
        let networks = self.networks.as_mut()?;
        // Each refresh counts the bytes since the one before.
        networks.refresh(true);
        let elapsed = self.net_at.replace(now).map(|at| now - at);
        if !fresh {
            return None;
        }
        let (down, up) = networks
            .values()
            .fold((0, 0), |(d, u), n| (d + n.received(), u + n.transmitted()));
        let elapsed = elapsed?;
        Some((rate(down, elapsed)?, rate(up, elapsed)?))
    }

    /// Lets the network count go while the panel is closed; the next one starts anew.
    pub fn rest(&mut self) {
        self.networks = None;
        self.net_at = None;
    }
}

/// Bytes per second, `None` for no time at all.
pub fn rate(bytes: u64, elapsed: Duration) -> Option<f64> {
    let seconds = elapsed.as_secs_f64();
    (seconds > 0.0).then(|| bytes as f64 / seconds)
}

/// "%12", the Turkish way.
pub fn percent(value: Option<f32>) -> String {
    match value {
        Some(v) => format!("%{}", v.clamp(0.0, 100.0).round() as u32),
        None => "—".into(),
    }
}

/// "7,9 / 31,9 GB"
pub fn memory(value: Option<(u64, u64)>) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    match value {
        Some((used, total)) => format!(
            "{} / {} GB",
            decimal(used as f64 / GB),
            decimal(total as f64 / GB)
        ),
        None => "—".into(),
    }
}

/// "512 KB/s", "1,2 MB/s"; below one kilobyte it is "0 KB/s".
pub fn speed(bytes_per_second: Option<f64>) -> String {
    const KB: f64 = 1024.0;
    match bytes_per_second {
        Some(b) if b >= KB * KB => format!("{} MB/s", decimal(b / KB / KB)),
        Some(b) => format!("{} KB/s", (b.max(0.0) / KB).round() as u64),
        None => "—".into(),
    }
}

/// One decimal with a comma.
fn decimal(value: f64) -> String {
    format!("{value:.1}").replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_divide_by_the_time_that_passed() {
        assert_eq!(rate(2048, Duration::from_secs(2)), Some(1024.0));
        assert_eq!(rate(1500, Duration::from_millis(500)), Some(3000.0));
        assert_eq!(rate(0, Duration::from_secs(1)), Some(0.0));
        assert_eq!(rate(10, Duration::ZERO), None);
    }

    #[test]
    fn numbers_read_the_turkish_way() {
        assert_eq!(percent(Some(12.4)), "%12");
        assert_eq!(percent(Some(130.0)), "%100");
        assert_eq!(percent(None), "—");
        let gb = 1024 * 1024 * 1024;
        assert_eq!(memory(Some((gb * 8, gb * 32))), "8,0 / 32,0 GB");
        assert_eq!(memory(None), "—");
        assert_eq!(speed(Some(500.0)), "0 KB/s");
        assert_eq!(speed(Some(512.0 * 1024.0)), "512 KB/s");
        assert_eq!(speed(Some(1.25 * 1024.0 * 1024.0)), "1,2 MB/s");
        assert_eq!(speed(None), "—");
    }

    #[test]
    fn the_first_readings_say_nothing() {
        let mut sampler = Sampler::new().unwrap();
        assert_eq!(sampler.cpu(), None, "one reading is no load");
        let first = sampler.full();
        assert!(first.cpu.is_some_and(|c| (0.0..=100.0).contains(&c)));
        assert!(first.ram.is_some_and(|(used, total)| used <= total));
        assert_eq!(first.net, None, "the first network count only starts");
        std::thread::sleep(Duration::from_millis(50));
        assert!(sampler.full().net.is_some());
        sampler.rest();
        assert_eq!(sampler.full().net, None);
    }
}
