//! The graphics card's temperature from NVIDIA's management library, which comes with the driver
//! and is loaded at run time. Without it there is simply no temperature.

use std::{path::Path, sync::OnceLock};

use nvml_wrapper::{Nvml, enum_wrappers::device::TemperatureSensor};

/// Cards read at most.
const MAX_CARDS: u32 = 8;

/// Opened at the first read. Never dropped: unloading the library while the process exits could hang.
static NVML: OnceLock<Option<Nvml>> = OnceLock::new();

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

/// The hottest card in °C.
// shortcut: the read may keep a laptop's sleeping card awake; ask its power state first if
// battery life shows it.
pub fn temperature() -> Option<u32> {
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
        assert!(temperature().is_none_or(|c| c < 150));
    }
}
