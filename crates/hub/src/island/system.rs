//! Processor, memory and system drive numbers for the island, read only when it asks.

use std::collections::VecDeque;

use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};
use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::HSTRING};

/// The processor line keeps this many seconds.
pub const SPARK_LEN: usize = 30;

/// What the island shows; `None` until a value is really known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    pub cpu: Option<f32>,
    pub ghz: Option<f32>,
    /// Used and total bytes.
    pub ram: Option<(u64, u64)>,
    pub disk: Option<(u64, u64)>,
}

pub struct Sampler {
    system: System,
    /// A processor load needs two readings; the first one only starts the count.
    cpu_started: bool,
    /// "C:", where Windows lives.
    drive: String,
}

impl Sampler {
    pub fn new() -> Result<Self, sysinfo::Error> {
        let drive = std::env::var("SystemDrive")
            .ok()
            .filter(|d| d.len() == 2 && d.ends_with(':'))
            .unwrap_or_else(|| "C:".into());
        Ok(Self {
            system: System::new_with_specifics(RefreshKind::nothing())?,
            cpu_started: false,
            drive,
        })
    }

    pub fn drive(&self) -> &str {
        &self.drive
    }

    pub fn full(&mut self) -> Sample {
        self.system
            .refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage().with_frequency());
        let started = std::mem::replace(&mut self.cpu_started, true);
        let cpu = started.then(|| self.system.global_cpu_usage());
        let mhz = self
            .system
            .cpus()
            .first()
            .map_or(0, sysinfo::Cpu::frequency);
        self.system
            .refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        let total = self.system.total_memory();
        Sample {
            cpu,
            ghz: (mhz > 0).then(|| mhz as f32 / 1000.0),
            ram: (total > 0).then(|| (self.system.used_memory(), total)),
            disk: self.disk(),
        }
    }

    fn disk(&self) -> Option<(u64, u64)> {
        let root = HSTRING::from(format!("{}\\", self.drive));
        let (mut total, mut free) = (0, 0);
        // SAFETY: both pointers refer to live locals; the root is a valid string.
        unsafe { GetDiskFreeSpaceExW(&root, None, Some(&mut total), Some(&mut free)) }.ok()?;
        (total > 0).then(|| (total.saturating_sub(free), total))
    }

    /// Starts the processor count, so the reading a second later is a real load.
    pub fn begin(&mut self) {
        self.system
            .refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage());
        self.cpu_started = true;
    }

    /// The next opening starts the processor count anew.
    pub fn rest(&mut self) {
        self.cpu_started = false;
    }
}

/// 0 healthy (below 50 %), 1 warning (50–80 %), 2 critical (above 80 %), -1 unknown.
pub fn level(percent: Option<f32>) -> i32 {
    match percent.filter(|p| p.is_finite()).map(f32::round) {
        None => -1,
        Some(p) if p < 50.0 => 0,
        Some(p) if p <= 80.0 => 1,
        Some(_) => 2,
    }
}

/// Used over total in percent.
pub fn share(pair: Option<(u64, u64)>) -> Option<f32> {
    pair.filter(|&(_, total)| total > 0)
        .map(|(used, total)| (used as f64 / total as f64 * 100.0).clamp(0.0, 100.0) as f32)
}

/// "%12", the Turkish way.
pub fn percent(value: Option<f32>) -> String {
    match value.filter(|v| v.is_finite()) {
        Some(v) => format!("%{}", v.clamp(0.0, 100.0).round() as u32),
        None => "—".into(),
    }
}

/// "3,9 GHz"
pub fn ghz(value: Option<f32>) -> String {
    match value.filter(|v| v.is_finite() && *v > 0.0) {
        Some(v) => format!("{} GHz", decimal(f64::from(v))),
        None => "—".into(),
    }
}

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// "20,5/32 GB"
pub fn memory(value: Option<(u64, u64)>) -> String {
    match value {
        Some((used, total)) => format!("{}/{:.0} GB", decimal(used as f64 / GB), total as f64 / GB),
        None => "—".into(),
    }
}

/// "C: 414/512 GB"
pub fn disk(drive: &str, value: Option<(u64, u64)>) -> String {
    match value {
        Some((used, total)) => format!(
            "{drive} {:.0}/{:.0} GB",
            used as f64 / GB,
            total as f64 / GB
        ),
        None => format!("{drive} —"),
    }
}

/// One decimal with a comma.
fn decimal(value: f64) -> String {
    format!("{value:.1}").replace('.', ",")
}

/// The processor load of the last [`SPARK_LEN`] seconds.
#[derive(Debug, Default)]
pub struct Spark(VecDeque<f32>);

impl Spark {
    pub fn push(&mut self, percent: f32) {
        if !percent.is_finite() {
            return;
        }
        if self.0.len() == SPARK_LEN {
            self.0.pop_front();
        }
        self.0.push_back(percent.clamp(0.0, 100.0));
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// The line as path commands in a `width` × `height` box, the newest sample at the right.
    /// The top is the highest load seen or 25 %, so a calm processor still shows its ripples.
    pub fn path(&self, width: f32, height: f32) -> String {
        if self.0.len() < 2 {
            return String::new();
        }
        let top = self.0.iter().copied().fold(25.0, f32::max);
        let step = width / (SPARK_LEN - 1) as f32;
        let start = (SPARK_LEN - self.0.len()) as f32 * step;
        let mut path = String::new();
        for (i, v) in self.0.iter().enumerate() {
            let x = start + i as f32 * step;
            let y = height - v / top * height;
            path += &format!("{}{x:.1} {y:.1} ", if i == 0 { 'M' } else { 'L' });
        }
        path.pop();
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_follow_the_thresholds() {
        assert_eq!(level(None), -1);
        assert_eq!(level(Some(f32::NAN)), -1);
        assert_eq!(level(Some(0.0)), 0);
        assert_eq!(level(Some(49.4)), 0);
        assert_eq!(level(Some(49.5)), 1, "shown as %50");
        assert_eq!(level(Some(80.0)), 1);
        assert_eq!(level(Some(80.6)), 2);
        assert_eq!(level(Some(100.0)), 2);
    }

    #[test]
    fn numbers_read_the_turkish_way() {
        assert_eq!(percent(Some(12.4)), "%12");
        assert_eq!(percent(Some(130.0)), "%100");
        assert_eq!(percent(None), "—");
        assert_eq!(ghz(Some(3.94)), "3,9 GHz");
        assert_eq!(ghz(Some(0.0)), "—");
        let gb = 1024 * 1024 * 1024;
        assert_eq!(memory(Some((gb * 41 / 2, gb * 32))), "20,5/32 GB");
        assert_eq!(memory(None), "—");
        assert_eq!(disk("C:", Some((gb * 414, gb * 512))), "C: 414/512 GB");
        assert_eq!(disk("D:", None), "D: —");
        assert_eq!(share(Some((gb, gb * 4))), Some(25.0));
        assert_eq!(share(Some((1, 0))), None);
    }

    #[test]
    fn the_spark_keeps_the_last_30_seconds() {
        let mut spark = Spark::default();
        assert_eq!(spark.path(58.0, 10.0), "", "one point is no line");
        for i in 0..40 {
            spark.push(i as f32);
        }
        spark.push(f32::NAN);
        assert_eq!(spark.0.len(), SPARK_LEN);
        assert_eq!(spark.0.front(), Some(&10.0));
        assert_eq!(spark.0.back(), Some(&39.0));
        let path = spark.path(58.0, 10.0);
        assert!(path.starts_with("M0.0 "), "{path}");
        assert!(
            path.ends_with("L58.0 0.0"),
            "the peak touches the top: {path}"
        );
        spark.clear();
        spark.push(150.0);
        spark.push(0.0);
        assert_eq!(spark.path(29.0, 10.0), "M28.0 0.0 L29.0 10.0");
    }

    #[test]
    fn the_first_reading_says_nothing() {
        let mut sampler = Sampler::new().unwrap();
        let first = sampler.full();
        assert_eq!(first.cpu, None, "one reading is no load");
        let second = sampler.full();
        assert!(second.cpu.is_some_and(|c| (0.0..=100.0).contains(&c)));
        assert!(second.ram.is_some_and(|(used, total)| used <= total));
        assert!(second.disk.is_some_and(|(used, total)| used <= total));
        sampler.rest();
        assert_eq!(sampler.full().cpu, None);
        sampler.rest();
        sampler.begin();
        assert!(
            sampler.full().cpu.is_some(),
            "begun: the next reading is a load"
        );
    }
}
