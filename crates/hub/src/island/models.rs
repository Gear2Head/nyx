//! The local models in memory: the servers Nyx started and what each takes of RAM and VRAM. Read
//! only while the panel's band shows them.

use std::collections::HashMap;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use windows::core::w;

use super::system::Counter;

#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    pub name: String,
    /// Working set in MB.
    pub ram: u64,
    /// Dedicated video memory in MB; `None` when Windows does not tell.
    pub vram: Option<u64>,
}

pub struct Monitor {
    system: System,
    vram: Option<Counter>,
}

impl Monitor {
    pub fn new() -> Option<Self> {
        Some(Self {
            system: System::new().ok()?,
            vram: Counter::open(w!(r"\GPU Process Memory(*)\Dedicated Usage")),
        })
    }

    /// The model servers among Nyx's own children, biggest first.
    pub fn read(&mut self) -> Vec<Loaded> {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_memory()
                .with_cmd(UpdateKind::OnlyIfNotSet),
        );
        let mut vram: HashMap<u32, u64> = HashMap::new();
        if let Some(values) = self.vram.as_mut().and_then(Counter::values) {
            for (instance, bytes) in values {
                if let Some(pid) = pid_of(&instance) {
                    *vram.entry(pid).or_default() += bytes as u64;
                }
            }
        }
        let own = Pid::from_u32(std::process::id());
        let processes = self.system.processes();
        let ours = |mut pid: Pid| {
            // A short walk: a server is at most a grandchild.
            for _ in 0..4 {
                match processes.get(&pid).and_then(|p| p.parent()) {
                    Some(parent) if parent == own => return true,
                    Some(parent) => pid = parent,
                    None => break,
                }
            }
            false
        };
        let mut loaded: Vec<Loaded> = processes
            .iter()
            .filter_map(|(&pid, process)| {
                let exe = process.name().to_str()?;
                let args: Vec<&str> = process.cmd().iter().filter_map(|a| a.to_str()).collect();
                let name = model_name(exe, &args)?;
                ours(pid).then(|| Loaded {
                    name,
                    ram: process.memory() >> 20,
                    vram: vram.get(&pid.as_u32()).map(|b| b >> 20),
                })
            })
            .collect();
        loaded.sort_by_key(|m| std::cmp::Reverse(m.ram + m.vram.unwrap_or(0)));
        loaded.truncate(8);
        loaded
    }
}

/// The process id in a counter instance such as `pid_1234_luid_0x0_0x1_phys_0`.
fn pid_of(instance: &str) -> Option<u32> {
    instance
        .strip_prefix("pid_")?
        .split('_')
        .next()?
        .parse()
        .ok()
}

/// What a server holds, by its program and the model file it was started with; `None` for a
/// process that is no model server.
fn model_name(exe: &str, args: &[&str]) -> Option<String> {
    let kind = match exe.to_ascii_lowercase().as_str() {
        "llama-server.exe" => "Dil modeli",
        "whisper-server.exe" => "Ses tanıma",
        "audiocpp_server.exe" => "Konuşma sesi",
        "nyxfall.exe" => "Ekran görevi",
        _ => return None,
    };
    let file = args
        .iter()
        .zip(args.iter().skip(1))
        .find(|(flag, _)| matches!(**flag, "-m" | "--model"))
        .and_then(|(_, path)| path.rsplit(['\\', '/']).next())
        .map(|name| name.rsplit_once('.').map_or(name, |(stem, _)| stem));
    Some(match file {
        Some(file) => format!("{kind} · {file}"),
        None => kind.to_owned(),
    })
}

/// "2,1 GB" or "640 MB".
pub fn size(mb: u64) -> String {
    if mb >= 1024 {
        format!("{:.1} GB", mb as f64 / 1024.0).replace('.', ",")
    } else {
        format!("{mb} MB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_are_named_by_their_model_and_others_left_out() {
        assert_eq!(
            model_name("llama-server.exe", &["x", "-m", r"C:\m\qwen.gguf"]),
            Some("Dil modeli · qwen".into())
        );
        assert_eq!(
            model_name("Whisper-Server.exe", &[]),
            Some("Ses tanıma".into())
        );
        assert_eq!(model_name("notepad.exe", &["-m", "a"]), None);
        assert_eq!(pid_of("pid_42_luid_0x0_0x1_phys_0"), Some(42));
        assert_eq!(pid_of("luid_0x0"), None);
        assert_eq!(size(640), "640 MB");
        assert_eq!(size(2150), "2,1 GB");
    }
}
