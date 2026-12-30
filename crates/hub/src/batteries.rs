//! The batteries of the devices around the computer. Windows tells most of them itself; of a
//! connected Bluetooth LE device it tells nothing of, the standard battery service (0x180F) is
//! read, and an Xbox controller's level comes from XInput. Everything here only reads.
//!
//! Logitech's receivers and Sony's controllers have no published way to ask, so they are left out.

use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use nyx_activity::Device;
use nyx_handy::names;
use windows::{
    Devices::{
        Bluetooth::{
            BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice,
            GenericAttributeProfile::{GattCharacteristicUuids, GattServiceUuids},
        },
        Enumeration::DeviceInformation,
    },
    Storage::Streams::DataReader,
    Win32::{
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        UI::Input::XboxController::{
            BATTERY_DEVTYPE_GAMEPAD, BATTERY_LEVEL, BATTERY_LEVEL_EMPTY, BATTERY_LEVEL_FULL,
            BATTERY_LEVEL_LOW, BATTERY_LEVEL_MEDIUM, BATTERY_TYPE_ALKALINE, BATTERY_TYPE_NIMH,
            XINPUT_BATTERY_INFORMATION, XInputGetBatteryInformation,
        },
    },
};

/// A battery that was read is believed this long: it changes slowly, and each read wakes the radio.
const BELIEVED: Duration = Duration::from_secs(5 * 60);
/// XInput knows four controllers.
const PADS: u32 = 4;

/// What was read from the devices themselves, and when.
static READ: Mutex<Vec<(String, Option<u8>, Instant)>> = Mutex::new(Vec::new());

struct Com;

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: pairs a successful CoInitializeEx; every object is gone by then.
        unsafe { CoUninitialize() };
    }
}

fn com() -> Option<Com> {
    // SAFETY: joins this thread to the multithreaded apartment; the guard leaves it.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .is_ok()
        .then_some(Com)
}

/// Fills in `devices` what was read from them lately.
pub fn known(devices: &mut [Device]) {
    let read = READ.lock().unwrap_or_else(PoisonError::into_inner);
    for device in devices.iter_mut().filter(|d| d.battery.is_none()) {
        let found = read.iter().find(|(name, ..)| *name == device.name);
        device.battery = found.and_then(|(_, battery, _)| *battery);
    }
}

/// Whether one of `devices` is connected with a battery nobody told of for a while.
pub fn wanted(devices: &[Device]) -> bool {
    let read = READ.lock().unwrap_or_else(PoisonError::into_inner);
    let fresh = |name: &str| {
        read.iter()
            .any(|(known, _, at)| known == name && at.elapsed() < BELIEVED)
    };
    let mut open = devices.iter().filter(|d| d.connected);
    open.any(|d| d.battery.is_none() && !fresh(&d.name))
}

/// Asks the connected ones of `devices` that Windows tells no battery of. Each may block for
/// seconds, so this never runs on a thread something else waits for.
pub fn read(devices: &[Device]) {
    let Some(_com) = com() else { return };
    let asked: Vec<&Device> = devices
        .iter()
        .filter(|d| d.connected && d.battery.is_none())
        .collect();
    let found = low_energy(&asked).unwrap_or_default();
    let now = Instant::now();
    // Also those without an answer, so a classic headset does not have the radio asked each time.
    let all = asked.iter().map(|device| {
        let battery = found.iter().find(|(name, _)| *name == device.name);
        (
            device.name.clone(),
            battery.map(|(_, percent)| *percent),
            now,
        )
    });
    *READ.lock().unwrap_or_else(PoisonError::into_inner) = all.collect();
}

fn low_energy(asked: &[&Device]) -> windows::core::Result<Vec<(String, u8)>> {
    let mut found = Vec::new();
    if asked.is_empty() {
        return Ok(found);
    }
    // Only connected ones, so no device is called up for this.
    let connected = BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(
        BluetoothConnectionStatus::Connected,
    )?;
    for one in DeviceInformation::FindAllAsyncAqsFilter(&connected)?.join()? {
        let name = one.Name()?.to_string_lossy();
        if asked.iter().any(|device| device.name == name)
            && let Ok(Some(percent)) = percent(&one)
        {
            found.push((name, percent));
        }
    }
    Ok(found)
}

/// The level the device's own battery service tells; `None` without such a service.
fn percent(of: &DeviceInformation) -> windows::core::Result<Option<u8>> {
    let device = BluetoothLEDevice::FromIdAsync(&of.Id()?)?.join()?;
    let services = device
        .GetGattServicesForUuidWithCacheModeAsync(
            GattServiceUuids::Battery()?,
            BluetoothCacheMode::Cached,
        )?
        .join()?;
    let mut level = None;
    for service in services.Services()? {
        let found = service
            .GetCharacteristicsForUuidAsync(GattCharacteristicUuids::BatteryLevel()?)
            .and_then(|asked| asked.join())
            .and_then(|found| found.Characteristics());
        for characteristic in found.into_iter().flatten() {
            let read = characteristic
                .ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)
                .and_then(|asked| asked.join())
                .and_then(|read| read.Value());
            if let Ok(value) = read
                && value.Length()? > 0
            {
                level = level.or(Some(DataReader::FromBuffer(&value)?.ReadByte()?.min(100)));
            }
        }
        service.Close()?;
    }
    device.Close()?;
    Ok(level)
}

/// The levels of the wireless Xbox controllers, in the four steps XInput has.
fn controllers() -> Vec<BATTERY_LEVEL> {
    (0..PADS)
        .filter_map(|pad| {
            let mut told = XINPUT_BATTERY_INFORMATION::default();
            // SAFETY: `told` is a live local.
            let failed =
                unsafe { XInputGetBatteryInformation(pad, BATTERY_DEVTYPE_GAMEPAD, &mut told) };
            let battery = [BATTERY_TYPE_ALKALINE, BATTERY_TYPE_NIMH].contains(&told.BatteryType);
            (failed == 0 && battery).then_some(told.BatteryLevel)
        })
        .collect()
}

/// "Fare: yüzde 80, Xbox kolu: orta."
fn line(devices: &[Device], pads: &[BATTERY_LEVEL]) -> Option<String> {
    let mut parts: Vec<String> = devices
        .iter()
        .filter(|d| d.connected)
        .filter_map(|d| {
            let percent = d.battery?.min(100);
            Some(format!("{}: yüzde {percent}", names::spoken(&d.name)))
        })
        .collect();
    for (at, level) in pads.iter().enumerate() {
        let level = match *level {
            BATTERY_LEVEL_EMPTY => "bitmek üzere",
            BATTERY_LEVEL_LOW => "az",
            BATTERY_LEVEL_MEDIUM => "orta",
            BATTERY_LEVEL_FULL => "dolu",
            _ => continue,
        };
        let which = if pads.len() > 1 {
            format!(" {}", at + 1)
        } else {
            String::new()
        };
        parts.push(format!("Xbox kolu{which}: {level}"));
    }
    (!parts.is_empty()).then(|| format!("{}.", parts.join(", ")))
}

/// Says every battery that is known now.
pub fn report() -> Result<String, String> {
    let mut devices = crate::island::devices();
    if wanted(&devices) {
        read(&devices);
    }
    known(&mut devices);
    line(&devices, &controllers())
        .ok_or_else(|| "Bağlı aygıtların hiçbiri pilini söylemiyor.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str, connected: bool, battery: Option<u8>) -> Device {
        Device {
            name: name.into(),
            connected,
            battery,
        }
    }

    #[test]
    fn batteries_are_told_of_connected_devices_alone() {
        let devices = [
            device("Fare", true, Some(80)),
            device("Klavye", false, Some(10)),
            device("Kalem", true, None),
        ];
        assert_eq!(line(&devices, &[]).as_deref(), Some("Fare: yüzde 80."));
        let one = line(&[], &[BATTERY_LEVEL_LOW]);
        assert_eq!(one.as_deref(), Some("Xbox kolu: az."));
        let two = line(&devices[..1], &[BATTERY_LEVEL_FULL, BATTERY_LEVEL_EMPTY]);
        assert_eq!(
            two.as_deref(),
            Some("Fare: yüzde 80, Xbox kolu 1: dolu, Xbox kolu 2: bitmek üzere.")
        );
        assert_eq!(line(&devices[1..], &[]), None);
    }

    #[test]
    fn a_device_without_an_answer_is_not_asked_again_at_once() {
        let mut devices = [device("Kulaklık", true, None), device("Fare", true, None)];
        assert!(wanted(&devices));
        *READ.lock().unwrap() = vec![
            ("Kulaklık".into(), None, Instant::now()),
            ("Fare".into(), Some(40), Instant::now()),
        ];
        assert!(!wanted(&devices));
        known(&mut devices);
        assert_eq!(devices[0].battery, None);
        assert_eq!(devices[1].battery, Some(40));
        READ.lock().unwrap().clear();
    }
}
