//! What the island's extras read from Windows, on one thread of its own: whether a microphone or
//! camera is in use, copies and downloads under way, and devices that connected with a battery.
//! Everything here only reads.

use std::{
    io,
    path::{Path, PathBuf},
    sync::mpsc::{RecvTimeoutError, Sender, channel},
    time::{Duration, SystemTime},
};

use nyx_activity::{Activity, Device, Devices, caller, copy_share, in_use, partial_download, unix};
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                DIGCF_ALLCLASSES, DIGCF_PRESENT, HDEVINFO, SP_DEVINFO_DATA,
                SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
                SetupDiGetDevicePropertyW,
            },
            Properties::DEVPROPTYPE,
        },
        Foundation::{DEVPROPKEY, ERROR_SUCCESS, HWND, LPARAM},
        System::{
            Com::CoTaskMemFree,
            Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_READ, REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW,
                RegOpenKeyExW, RegQueryValueExW,
            },
        },
        UI::{
            Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
            WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowTextW, IsWindowVisible},
        },
    },
    core::{BOOL, GUID, HSTRING, PCWSTR, PWSTR},
};

const EVERY: Duration = Duration::from_secs(1);
/// The devices are read every this many turns: the walk over them is the dearest read.
const DEVICES_EVERY: u32 = 5;
/// A partial file untouched this long is an abandoned download, not one under way.
const STILL_WRITING: Duration = Duration::from_secs(10);
/// The most files of the Downloads folder looked at.
const MAX_FILES: usize = 4000;
/// The most transfers shown at once.
const MAX_TRANSFERS: usize = 4;

/// One reading.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sensed {
    pub microphone: bool,
    pub camera: bool,
    pub transfers: Vec<Activity>,
    /// The program in a call and when it began, in seconds since 1970.
    pub call: Option<(&'static str, u64)>,
    /// Devices that connected since the last reading, with their battery in percent.
    pub arrived: Vec<(String, u8)>,
}

/// The thread ends once this is dropped.
pub struct Watch {
    _stop: Sender<()>,
}

/// `deliver` gets each reading that differs from the one before.
pub fn start(deliver: fn(Sensed)) -> io::Result<Watch> {
    let (stop, stopped) = channel::<()>();
    std::thread::Builder::new()
        .name("island-sense".into())
        .spawn(move || {
            let downloads = downloads();
            let own = own_key();
            let mut devices = Devices::default();
            let mut last = Sensed::default();
            let mut turn = 0u32;
            // A device may take long to tell its battery; the rest does not wait for it.
            let mut ask = std::thread::spawn(|| ());
            loop {
                let arrived = if turn.is_multiple_of(DEVICES_EVERY) {
                    let mut now = batteries();
                    if crate::batteries::wanted(&now) && ask.is_finished() {
                        let asked = now.clone();
                        ask = std::thread::spawn(move || crate::batteries::read(&asked));
                    }
                    crate::batteries::known(&mut now);
                    devices.arrived(&now)
                } else {
                    Vec::new()
                };
                turn = turn.wrapping_add(1);
                let mut transfers = copies();
                if let Some(folder) = &downloads {
                    transfers.extend(downloading(folder));
                }
                transfers.truncate(MAX_TRANSFERS);
                let heard = users("microphone", &own);
                let now = Sensed {
                    microphone: !heard.is_empty(),
                    camera: !users("webcam", &own).is_empty(),
                    call: heard
                        .iter()
                        .find_map(|(name, since)| Some((caller(name)?, unix(*since)))),
                    transfers,
                    arrived,
                };
                if now != last || !now.arrived.is_empty() {
                    deliver(now.clone());
                    last = now;
                }
                if stopped.recv_timeout(EVERY) != Err(RecvTimeoutError::Timeout) {
                    break;
                }
            }
        })?;
    Ok(Watch { _stop: stop })
}

pub fn downloads() -> Option<PathBuf> {
    // SAFETY: the returned string is read once and freed with the allocator that made it.
    unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok()?;
        let path = raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.0 as *const _));
        path
    }
}

/// The downloads a browser is writing now. Only their size is known, never the whole.
fn downloading(folder: &Path) -> Vec<Activity> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let now = SystemTime::now();
    entries
        .take(MAX_FILES)
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name();
            let stem = partial_download(name.to_str()?)?.to_owned();
            // The listing's own figures go stale on NTFS while the browser holds the file.
            let meta = std::fs::metadata(entry.path()).ok()?;
            let age = now
                .duration_since(meta.modified().ok()?)
                .unwrap_or_default();
            if !meta.is_file() || age > STILL_WRITING {
                return None;
            }
            Some(Activity::Transfer {
                label: stem,
                share: None,
                mb: Some(meta.len() / (1 << 20)),
            })
        })
        .take(MAX_TRANSFERS)
        .collect()
}

/// Explorer's copy and move windows, which name their percent in the title.
fn copies() -> Vec<Activity> {
    unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> BOOL {
        let mut text = [0u16; 128];
        // SAFETY: `found` is the vector below, alive for the whole enumeration; the buffers are
        // live locals of the lengths given.
        unsafe {
            let found = &mut *(found.0 as *mut Vec<String>);
            let n = GetClassNameW(hwnd, &mut text).max(0) as usize;
            if String::from_utf16_lossy(&text[..n]) == "OperationStatusWindow"
                && IsWindowVisible(hwnd).as_bool()
                && found.len() < MAX_TRANSFERS
            {
                let n = GetWindowTextW(hwnd, &mut text).max(0) as usize;
                found.push(String::from_utf16_lossy(&text[..n]));
            }
        }
        true.into()
    }
    let mut titles: Vec<String> = Vec::new();
    // SAFETY: the callback gets the vector's address and runs only during this call.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM(&raw mut titles as isize)) };
    titles
        .into_iter()
        .enumerate()
        .map(|(i, title)| Activity::Transfer {
            // Numbered, so two copies stay two while their titles change.
            label: format!("Kopyalama {}", i + 1),
            share: copy_share(&title),
            mb: None,
        })
        .collect()
}

/// How the consent store names this program, so Nyx's own listening lights no dot.
fn own_key() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.to_str().map(|p| p.replace('\\', "#")))
        .unwrap_or_default()
}

struct Key(HKEY);

impl Key {
    fn open(parent: HKEY, path: &str) -> Option<Self> {
        let mut key = HKEY::default();
        // SAFETY: the name is a live wide string and `key` a live local.
        let opened =
            unsafe { RegOpenKeyExW(parent, &HSTRING::from(path), None, KEY_READ, &mut key) };
        (opened == ERROR_SUCCESS).then_some(Self(key))
    }

    fn children(&self) -> Vec<String> {
        let mut names = Vec::new();
        for index in 0..512 {
            let mut name = [0u16; 512];
            let mut len = name.len() as u32;
            // SAFETY: the buffer and its length are live locals.
            let next = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if next != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&name[..len as usize]));
        }
        names
    }

    fn number(&self, name: &str) -> u64 {
        let mut value = 0u64;
        let mut size = size_of::<u64>() as u32;
        let mut kind = REG_VALUE_TYPE::default();
        // SAFETY: the buffer is `size` bytes long.
        let read = unsafe {
            RegQueryValueExW(
                self.0,
                &HSTRING::from(name),
                None,
                Some(&mut kind),
                Some((&raw mut value).cast()),
                Some(&mut size),
            )
        };
        if read == ERROR_SUCCESS { value } else { 0 }
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened in `open`, closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// The apps but Nyx that use `device` now and since when, as the taskbar's own indicator knows it.
fn users(device: &str, own: &str) -> Vec<(String, u64)> {
    let root = format!(
        r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{device}"
    );
    let Some(root) = Key::open(HKEY_CURRENT_USER, &root) else {
        return Vec::new();
    };
    let since = |parent: &Key, name: String| {
        let key = Key::open(parent.0, &name)?;
        let started = key.number("LastUsedTimeStart");
        in_use(started, key.number("LastUsedTimeStop")).then_some((name, started))
    };
    let packaged = root.children().into_iter();
    let mut all: Vec<_> = packaged
        .filter(|name| name != "NonPackaged")
        .filter_map(|name| since(&root, name))
        .collect();
    if let Some(others) = Key::open(root.0, "NonPackaged") {
        let names = others.children().into_iter();
        all.extend(
            names
                .filter(|exe| !exe.eq_ignore_ascii_case(own))
                .filter_map(|exe| since(&others, exe)),
        );
    }
    all
}

/// The device's name, `DEVPKEY_NAME`.
const NAME: DEVPROPKEY = key(0xb725f130_47ef_101a_a5f1_02608c9eebac, 10);
/// Whether a Bluetooth device is connected.
const CONNECTED: DEVPROPKEY = key(0x83da6326_97a6_4088_9453_a1923f573b29, 15);
/// The battery in percent that Windows shows for a Bluetooth device.
const BATTERY: DEVPROPKEY = key(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5, 2);

const fn key(guid: u128, pid: u32) -> DEVPROPKEY {
    DEVPROPKEY {
        fmtid: GUID::from_u128(guid),
        pid,
    }
}

struct DeviceList(HDEVINFO);

impl Drop for DeviceList {
    fn drop(&mut self) {
        // SAFETY: made by `SetupDiGetClassDevsW`, destroyed once.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

fn property(list: &DeviceList, data: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<Vec<u8>> {
    let mut kind = DEVPROPTYPE::default();
    let mut buffer = [0u8; 512];
    let mut size = 0u32;
    // SAFETY: every pointer is a live local of the size given.
    unsafe {
        SetupDiGetDevicePropertyW(
            list.0,
            data,
            key,
            &mut kind,
            Some(&mut buffer),
            Some(&mut size),
            0,
        )
    }
    .ok()?;
    buffer.get(..size as usize).map(<[u8]>::to_vec)
}

/// The Bluetooth devices, classic and low energy.
// shortcut: a USB dongle's own battery is not read, as Windows has no common property for it.
pub fn batteries() -> Vec<Device> {
    let mut devices: Vec<Device> = Vec::new();
    for enumerator in ["BTHENUM", "BTHLE", "BTHLEDEVICE"] {
        let name = HSTRING::from(enumerator);
        // SAFETY: the enumerator name is a live wide string.
        let Ok(list) = (unsafe {
            SetupDiGetClassDevsW(
                None,
                PCWSTR(name.as_ptr()),
                None,
                DIGCF_PRESENT | DIGCF_ALLCLASSES,
            )
        }) else {
            continue;
        };
        let list = DeviceList(list);
        for index in 0..512 {
            let mut data = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            // SAFETY: `data` is a live local with its size set.
            if unsafe { SetupDiEnumDeviceInfo(list.0, index, &mut data) }.is_err() {
                break;
            }
            let battery = property(&list, &data, &BATTERY).and_then(|v| v.first().copied());
            let connected = property(&list, &data, &CONNECTED).map(|v| v.first() != Some(&0));
            // One headset shows as several nodes; only those that tell something count.
            if battery.is_none() && connected.is_none() {
                continue;
            }
            let Some(name) = property(&list, &data, &NAME) else {
                continue;
            };
            let wide: Vec<u16> = name
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .take_while(|&c| c != 0)
                .take(64)
                .collect();
            let name = String::from_utf16_lossy(&wide);
            match devices.iter_mut().find(|d| d.name == name) {
                Some(device) => {
                    device.battery = device.battery.or(battery);
                    device.connected |= connected == Some(true);
                }
                None => devices.push(Device {
                    name,
                    connected: connected == Some(true),
                    battery,
                }),
            }
        }
    }
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_is_named_by_its_file_alone_and_its_size_is_apart() {
        let folder = std::env::temp_dir().join(format!("nyx-sense-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("film.mp4.part"), vec![0; 3 << 20]).unwrap();
        let found = downloading(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(
            found,
            [Activity::Transfer {
                label: "film.mp4".into(),
                share: None,
                mb: Some(3),
            }]
        );
    }
}
