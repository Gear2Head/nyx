//! Wi-Fi networks through Windows' WLAN service. Only networks Windows already saved are joined,
//! by their profile's name: no password is read, asked, logged or said. Every call may block, so
//! it runs on a command thread.

use std::{
    ffi::c_void,
    time::{Duration, Instant},
};

use nyx_handy::names::{self, Pick};
use windows::{
    Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE},
        NetworkManagement::WiFi::{
            WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_ATTRIBUTES, WLAN_CONNECTION_PARAMETERS,
            WLAN_INTERFACE_INFO_LIST, WLAN_PROFILE_INFO_LIST, WlanCloseHandle, WlanConnect,
            WlanEnumInterfaces, WlanFreeMemory, WlanGetAvailableNetworkList, WlanGetProfileList,
            WlanOpenHandle, WlanQueryInterface, dot11_BSS_type_any, wlan_connection_mode_profile,
            wlan_interface_state_connected, wlan_intf_opcode_current_connection,
        },
    },
    core::{GUID, PCWSTR},
};

use crate::gate;

/// How long a connection is waited for.
const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(500);

/// The service's handle and the first wireless card.
struct Wlan {
    handle: HANDLE,
    card: GUID,
}

impl Drop for Wlan {
    fn drop(&mut self) {
        // SAFETY: opened once in `open`, closed once here.
        unsafe { WlanCloseHandle(self.handle, None) };
    }
}

/// A network in the air: its name, the saved profile it has (or nothing) and its signal.
struct Seen {
    name: String,
    profile: String,
    signal: u32,
}

/// The network connected to now, by its profile.
#[derive(Clone, Debug, PartialEq)]
enum Current {
    On(Option<String>),
    /// Windows withholds it, which it does while location access is off.
    Withheld,
}

fn ok(code: u32) -> Result<(), String> {
    if code == ERROR_SUCCESS.0 {
        Ok(())
    } else {
        Err(format!("Wi-Fi bilgisi alınamadı (hata {code})."))
    }
}

fn wide(text: &[u16]) -> String {
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

impl Wlan {
    fn open() -> Result<Self, String> {
        let (mut version, mut handle) = (0, HANDLE::default());
        // SAFETY: both are live locals the call fills.
        ok(unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) })?;
        let mut wlan = Self {
            handle,
            card: GUID::zeroed(),
        };
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: on success the list is valid until freed below.
        unsafe {
            ok(WlanEnumInterfaces(handle, None, &mut list))?;
            let first = ((*list).dwNumberOfItems > 0).then(|| (*list).InterfaceInfo[0]);
            WlanFreeMemory(list.cast());
            wlan.card = first
                .ok_or("Bu bilgisayarda Wi-Fi kartı bulunamadı.")?
                .InterfaceGuid;
        }
        Ok(wlan)
    }

    /// The names of the saved profiles. Their contents, passwords among them, are never read.
    fn saved(&self) -> Result<Vec<String>, String> {
        let mut list: *mut WLAN_PROFILE_INFO_LIST = std::ptr::null_mut();
        // SAFETY: on success the list holds `dwNumberOfItems` entries until freed.
        unsafe {
            ok(WlanGetProfileList(self.handle, &self.card, None, &mut list))?;
            let first = (&raw const (*list).ProfileInfo).cast();
            let all = std::slice::from_raw_parts::<
                windows::Win32::NetworkManagement::WiFi::WLAN_PROFILE_INFO,
            >(first, (*list).dwNumberOfItems as usize);
            let names = all.iter().map(|p| wide(&p.strProfileName)).collect();
            WlanFreeMemory(list.cast());
            Ok(names)
        }
    }

    /// The networks in the air, strongest first; `None` when Windows withholds them, which it does
    /// while location access is off.
    fn seen(&self) -> Result<Option<Vec<Seen>>, String> {
        let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
        // SAFETY: on success the list holds `dwNumberOfItems` entries until freed.
        let mut seen: Vec<Seen> = unsafe {
            let code = WlanGetAvailableNetworkList(self.handle, &self.card, 0, None, &mut list);
            if code == ERROR_ACCESS_DENIED.0 {
                return Ok(None);
            }
            ok(code)?;
            let first = (&raw const (*list).Network).cast();
            let all = std::slice::from_raw_parts::<
                windows::Win32::NetworkManagement::WiFi::WLAN_AVAILABLE_NETWORK,
            >(first, (*list).dwNumberOfItems as usize);
            let seen = all
                .iter()
                .map(|n| {
                    let length = (n.dot11Ssid.uSSIDLength as usize).min(n.dot11Ssid.ucSSID.len());
                    Seen {
                        name: String::from_utf8_lossy(&n.dot11Ssid.ucSSID[..length]).into_owned(),
                        profile: wide(&n.strProfileName),
                        signal: n.wlanSignalQuality,
                    }
                })
                .collect();
            WlanFreeMemory(list.cast());
            seen
        };
        seen.retain(|n| !n.name.is_empty());
        seen.sort_by_key(|n| std::cmp::Reverse(n.signal));
        Ok(Some(seen))
    }

    fn connected(&self) -> Current {
        let mut size = 0;
        let mut data: *mut c_void = std::ptr::null_mut();
        // SAFETY: on success `data` holds `size` bytes of the structure the opcode names.
        unsafe {
            let code = WlanQueryInterface(
                self.handle,
                &self.card,
                wlan_intf_opcode_current_connection,
                None,
                &mut size,
                &mut data,
                None,
            );
            if code == ERROR_ACCESS_DENIED.0 {
                return Current::Withheld;
            }
            if code != ERROR_SUCCESS.0 {
                return Current::On(None);
            }
            let profile = (size as usize >= size_of::<WLAN_CONNECTION_ATTRIBUTES>())
                .then(|| &*data.cast::<WLAN_CONNECTION_ATTRIBUTES>())
                .filter(|a| a.isState == wlan_interface_state_connected)
                .map(|a| wide(&a.strProfileName));
            WlanFreeMemory(data);
            Current::On(profile)
        }
    }
}

/// The networks in the air, the saved ones marked.
pub fn list() -> Result<String, String> {
    gate::pass("wifi")?;
    let wlan = Wlan::open()?;
    let Some(seen) = wlan.seen()? else {
        let saved = wlan.saved()?;
        return Ok(format!(
            "Windows konum izni kapalıyken çevredeki ağları göstermiyor. Kayıtlı ağlar: {}.",
            if saved.is_empty() {
                "yok".to_owned()
            } else {
                names::listed(&saved)
            }
        ));
    };
    let mut found: Vec<(String, bool)> = Vec::new();
    for network in seen {
        // One network answers from several access points.
        let name = names::spoken(&network.name);
        match found.iter_mut().find(|(n, _)| *n == name) {
            Some((_, saved)) => *saved |= !network.profile.is_empty(),
            None => found.push((name, !network.profile.is_empty())),
        }
    }
    let lines: Vec<String> = found
        .into_iter()
        .map(|(name, saved)| format!("{name}{}", if saved { " (kayıtlı)" } else { "" }))
        .collect();
    if lines.is_empty() {
        return Ok("Çevrede Wi-Fi ağı görünmüyor; Wi-Fi açık mı?".into());
    }
    Ok(format!("Ağlar: {}.", names::listed(&lines)))
}

/// Without a name no network in use is left: the strongest saved one may be an open one that
/// someone else answers to.
fn stays(said: &str, current: &Current) -> Option<String> {
    match current {
        Current::On(Some(profile)) if said.is_empty() => Some(already(profile)),
        _ => None,
    }
}

fn already(profile: &str) -> String {
    format!("Zaten {} ağındasın.", names::spoken(profile))
}

/// Watches the join of `profile` for at most `wait`.
fn joined(profile: &str, wait: Duration, current: impl Fn() -> Current) -> Result<String, String> {
    let spoken = names::spoken(profile);
    let until = Instant::now() + wait;
    while Instant::now() < until {
        std::thread::sleep(POLL.min(wait));
        match current() {
            Current::On(on) if on.as_deref() == Some(profile) => {
                return Ok(format!("{spoken} ağına bağlandım."));
            }
            Current::On(_) => {}
            Current::Withheld => {
                return Err(format!(
                    "{spoken} ağına bağlanmayı istedim ama Windows konum izni kapalı olduğu için \
bağlanıp bağlanmadığını doğrulayamıyorum."
                ));
            }
        }
    }
    Err(format!(
        "{spoken} ağına bağlanamadım; Wi-Fi açık mı, ağ yakında mı?"
    ))
}

/// Joins the saved network called `said`, or the strongest saved one in the air when `said` is
/// empty and none is in use. A failure never repeats what was heard, which may hold more than a name.
pub fn connect(said: &str) -> Result<String, String> {
    gate::pass("wifi")?;
    let wlan = Wlan::open()?;
    let current = wlan.connected();
    if let Some(line) = stays(said, &current) {
        return Ok(line);
    }
    let saved = wlan.saved()?;
    if saved.is_empty() {
        return Err("Kayıtlı Wi-Fi ağı yok; bir kez Windows'tan bağlan.".into());
    }
    let profile = if said.is_empty() {
        wlan.seen()?
            .into_iter()
            .flatten()
            .find(|n| !n.profile.is_empty())
            .map(|n| n.profile)
            .ok_or("Çevrede kayıtlı bir ağ göremedim; ağın adını söyle.")?
    } else {
        match names::pick(said, &saved) {
            Pick::One(i) => saved[i].clone(),
            Pick::Many(all) => {
                let fits: Vec<&String> = all.iter().map(|&i| &saved[i]).collect();
                return Err(format!("Hangisi: {}?", names::listed(&fits)));
            }
            Pick::None => {
                return Err(format!(
                    "Bu adda kayıtlı ağ yok. Kayıtlılar: {}.",
                    names::listed(&saved)
                ));
            }
        }
    };
    if current == Current::On(Some(profile.clone())) {
        return Ok(already(&profile));
    }
    let name: Vec<u16> = profile.encode_utf16().chain([0]).collect();
    let wanted = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: PCWSTR(name.as_ptr()),
        dot11BssType: dot11_BSS_type_any,
        ..Default::default()
    };
    // SAFETY: `wanted` and the name it points to live through the call.
    ok(unsafe { WlanConnect(wlan.handle, &wlan.card, &wanted, None) })?;
    joined(&profile, WAIT, || wlan.connected())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_name_the_network_in_use_is_kept() {
        let home = Current::On(Some("Ev".into()));
        assert!(stays("", &home).is_some_and(|line| line.starts_with("Zaten")));
        assert_eq!(stays("kafe", &home), None);
        assert_eq!(stays("", &Current::On(None)), None);
        assert_eq!(stays("", &Current::Withheld), None);
    }

    #[test]
    fn a_join_windows_will_not_show_is_neither_done_nor_failed() {
        let wait = Duration::from_millis(5);
        let why = joined("Ev", wait, || Current::Withheld).unwrap_err();
        assert!(why.contains("doğrulayamıyorum") && !why.contains("bağlanamadım"));
        assert!(joined("Ev", wait, || Current::On(Some("Ev".into()))).is_ok());
        let why = joined("Ev", wait, || Current::On(None)).unwrap_err();
        assert!(why.contains("bağlanamadım"));
    }
}
