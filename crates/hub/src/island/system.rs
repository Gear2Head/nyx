//! Processor, graphics, memory and system drive numbers for the island, read only when it asks.
//! The graphics load comes from the GPU Engine counters Task Manager reads, which need no admin
//! and no driver; its temperature has no such source and comes from [`crate::nvidia`].

use std::collections::HashMap;

use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};
use windows::{
    Win32::{
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::Performance::{
            PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER,
            PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
            PdhGetFormattedCounterArrayW, PdhOpenQueryW,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

/// Engines read at most; a real machine has a few hundred with every process counted.
const MAX_ENGINES: usize = 4096;

/// Used and total bytes, `None` until really known.
pub type Bytes = Option<(u64, u64)>;

/// What the island shows; `None` until a value is really known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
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
    /// Open only while the panel is: the counters cost a little at every read.
    gpu: Option<Counter>,
}

/// One PDH counter with a value per instance, such as every GPU engine of every process.
pub(super) struct Counter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl Counter {
    pub(super) fn open(path: PCWSTR) -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: the handle is a live local and is closed on failure or in `drop`.
        unsafe {
            if PdhOpenQueryW(PCWSTR::null(), 0, &mut query) != 0 {
                return None;
            }
            // Made first, so a failure below closes the query.
            let mut gpu = Self {
                query,
                counter: PDH_HCOUNTER::default(),
            };
            if PdhAddEnglishCounterW(query, path, 0, &mut gpu.counter) != 0 {
                return None;
            }
            // The first collection only starts the count, as for the processor.
            PdhCollectQueryData(query);
            Some(gpu)
        }
    }

    /// The busiest engine's load in percent since the last read.
    fn load(&mut self) -> Option<f32> {
        self.values()
            .and_then(|values| gpu_load(values.into_iter()))
    }

    /// Each instance's name and value now.
    pub(super) fn values(&mut self) -> Option<Vec<(String, f64)>> {
        // SAFETY: the query and counter are open; the buffer is sized as PDH asks, in whole items.
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let (mut bytes, mut count) = (0u32, 0u32);
            let asked = PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut bytes,
                &mut count,
                None,
            );
            if asked != PDH_MORE_DATA || bytes == 0 {
                return None;
            }
            let size = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let items = (bytes as usize).div_ceil(size);
            if items > MAX_ENGINES * 4 {
                return None;
            }
            // The names live in the same buffer, after the items.
            let mut buffer = vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); items];
            let read = PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut bytes,
                &mut count,
                Some(buffer.as_mut_ptr()),
            );
            if read != 0 {
                return None;
            }
            let values = buffer
                .iter()
                .take((count as usize).min(MAX_ENGINES))
                .filter(|item| item.FmtValue.CStatus == PDH_CSTATUS_VALID_DATA)
                .filter_map(|item| {
                    let name = item.szName.to_string().ok()?;
                    Some((name, item.FmtValue.Anonymous.doubleValue))
                })
                .collect();
            Some(values)
        }
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        // SAFETY: the query was opened in `open`; closing it frees its counters.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// The load Task Manager shows: each engine's share summed over the processes using it, and the
/// busiest engine of all. Instances are named "pid_1234_luid_0x0_0x1_phys_0_eng_3_engtype_3D".
pub fn gpu_load(values: impl Iterator<Item = (String, f64)>) -> Option<f32> {
    let mut engines: HashMap<String, f64> = HashMap::new();
    for (name, value) in values {
        let Some(at) = name.find("luid_") else {
            continue;
        };
        if value.is_finite() {
            *engines.entry(name[at..].to_owned()).or_default() += value.max(0.0);
        }
    }
    engines
        .into_values()
        .reduce(f64::max)
        .map(|v| v.min(100.0) as f32)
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
            gpu: None,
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
            gpu: self.gpu.as_mut().and_then(Counter::load),
            ghz: (mhz > 0).then(|| mhz as f32 / 1000.0),
            ram: (total > 0).then(|| (self.system.used_memory(), total)),
            disk: self.disk(),
        }
    }

    /// Memory and system drive alone, used and total bytes, for the slow watch.
    pub fn room(&mut self) -> (Bytes, Bytes) {
        self.system
            .refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
        let total = self.system.total_memory();
        let ram = (total > 0).then(|| (self.system.used_memory(), total));
        (ram, self.disk())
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
        self.gpu = Counter::open(w!("\\GPU Engine(*)\\Utilization Percentage"));
    }

    /// The next opening starts the processor count anew.
    pub fn rest(&mut self) {
        self.cpu_started = false;
        self.gpu = None;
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
    fn the_gpu_load_is_the_busiest_engine_summed_over_processes() {
        let item = |pid: u32, eng: u32, kind: &str, v: f64| {
            (
                format!("pid_{pid}_luid_0x00000000_0x0000D1A0_phys_0_eng_{eng}_engtype_{kind}"),
                v,
            )
        };
        let load = gpu_load(
            [
                item(100, 0, "3D", 20.0),
                item(200, 0, "3D", 15.5),
                item(100, 3, "VideoDecode", 30.0),
                item(300, 0, "3D", f64::NAN),
                ("odd name".into(), 99.0),
            ]
            .into_iter(),
        );
        assert_eq!(load, Some(35.5), "3D: 20 + 15.5 beats decode's 30");
        assert_eq!(
            gpu_load([item(1, 0, "3D", 80.0), item(2, 0, "3D", 70.0)].into_iter()),
            Some(100.0),
            "held at 100"
        );
        assert_eq!(gpu_load(std::iter::empty()), None, "no counters");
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
