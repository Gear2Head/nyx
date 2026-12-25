//! Connecting a paired Bluetooth headset or speaker, as the "Connect" of Windows' sound settings
//! does: its audio driver is asked to reconnect. Windows offers no such call for other devices,
//! which connect by themselves. Every call may block, so it runs on a command thread.

use std::time::{Duration, Instant};

use nyx_handy::{
    Device,
    names::{self, Pick},
};
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Media::{
            Audio::{
                DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATEMASK_ALL, IDeviceTopology,
                IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eAll,
            },
            KernelStreaming::{
                IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0,
                KSPROPERTY_ONESHOT_RECONNECT, KSPROPERTY_TYPE_GET, KSPROPSETID_BtAudio,
            },
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
            CoUninitialize, STGM_READ,
            StructuredStorage::{PropVariantClear, PropVariantToStringAlloc},
        },
    },
    core::{GUID, PWSTR},
};

use crate::gate;

/// How long a connection is waited for.
const WAIT: Duration = Duration::from_secs(8);
const POLL: Duration = Duration::from_millis(500);

/// PKEY_DeviceInterface_FriendlyName: the name of the device an audio endpoint sits on.
const DEVICE_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x026e516e_b814_414b_83cd_856d6fef4822),
    pid: 2,
};

/// What a driver adds to a device's name for one of its two faces.
const FACES: [&str; 4] = [
    " Hands-Free AG Audio",
    " Hands-Free AG",
    " Hands-Free",
    " Stereo",
];

/// One audio endpoint of a paired device.
struct Endpoint {
    name: String,
    endpoint: IMMDevice,
    driver: IKsControl,
}

struct Com;

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: pairs the successful CoInitializeEx in `connect`; every object is gone by then.
        unsafe { CoUninitialize() };
    }
}

fn text(value: PWSTR) -> String {
    // SAFETY: a string Windows allocated, read and freed once.
    unsafe {
        let out = value.to_string().unwrap_or_default();
        CoTaskMemFree(Some(value.0 as _));
        out
    }
}

/// The endpoint's Bluetooth driver and the device's name; `None` for any other endpoint.
fn bluetooth(enumerator: &IMMDeviceEnumerator, endpoint: IMMDevice) -> Option<Endpoint> {
    // SAFETY: plain COM calls in this thread's apartment; strings and the PROPVARIANT are freed.
    unsafe {
        let topology: IDeviceTopology = endpoint.Activate(CLSCTX_ALL, None).ok()?;
        let other = topology.GetConnector(0).ok()?;
        let id = text(other.GetDeviceIdConnectedTo().ok()?);
        if !id.to_ascii_lowercase().contains("bth") {
            return None;
        }
        let id: Vec<u16> = id.encode_utf16().chain([0]).collect();
        let adapter = enumerator
            .GetDevice(windows::core::PCWSTR(id.as_ptr()))
            .ok()?;
        let driver: IKsControl = adapter.Activate(CLSCTX_ALL, None).ok()?;
        let store = endpoint.OpenPropertyStore(STGM_READ).ok()?;
        let mut value = store.GetValue(&DEVICE_NAME).ok()?;
        let name = PropVariantToStringAlloc(&value);
        let _ = PropVariantClear(&mut value);
        let name = device_name(&text(name.ok()?));
        (!name.is_empty()).then_some(Endpoint {
            name,
            endpoint,
            driver,
        })
    }
}

/// "WH-1000XM4 Hands-Free AG Audio" is "WH-1000XM4".
fn device_name(of: &str) -> String {
    let of = of.trim();
    let bare = FACES.iter().find_map(|face| of.strip_suffix(face));
    names::spoken(bare.unwrap_or(of))
}

fn paired() -> Result<Vec<Endpoint>, String> {
    // SAFETY: COM calls in this thread's apartment.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.message())?;
        let all = enumerator
            .EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATEMASK_ALL))
            .map_err(|e| e.message())?;
        let count = all.GetCount().map_err(|e| e.message())?;
        Ok((0..count)
            .filter_map(|i| bluetooth(&enumerator, all.Item(i).ok()?))
            .collect())
    }
}

fn active(endpoint: &Endpoint) -> bool {
    // SAFETY: a plain call on a live object.
    unsafe { endpoint.endpoint.GetState() }.is_ok_and(|state| state == DEVICE_STATE_ACTIVE)
}

/// The words a device's name often holds, for "kulaklığa bağlan" with no name.
fn of_kind(name: &str, kind: Device) -> bool {
    let name = name.to_lowercase();
    let holds = |words: &[&str]| words.iter().any(|w| name.contains(w));
    match kind {
        Device::Any => true,
        Device::Headset => holds(&["head", "buds", "airpods", "kulak", "wh-", "wf-"]),
        Device::Speaker => holds(&["speaker", "hoparl", "soundbar", "flip", "charge"]),
    }
}

/// Which of `names` was meant: by name, else by kind, else the only one there is.
fn choose(said: &str, kind: Device, names: &[String]) -> Result<usize, String> {
    let fits = if said.is_empty() {
        let kind: Vec<usize> = (0..names.len())
            .filter(|&i| of_kind(&names[i], kind))
            .collect();
        match kind[..] {
            [one] => Pick::One(one),
            [] if names.len() == 1 => Pick::One(0),
            [] => Pick::None,
            _ => Pick::Many(kind),
        }
    } else {
        names::pick(said, names)
    };
    match fits {
        Pick::One(i) => Ok(i),
        Pick::Many(all) => {
            let fits: Vec<&String> = all.iter().map(|&i| &names[i]).collect();
            Err(format!("Hangisi: {}?", names::listed(&fits)))
        }
        Pick::None if names.is_empty() => {
            Err("Eşleşmiş Bluetooth ses aygıtı bulamadım. Önce Windows'tan eşleştir.".into())
        }
        Pick::None => Err(format!(
            "Hangisi olduğunu bulamadım. Eşleşmiş ses aygıtları: {}.",
            names::listed(names)
        )),
    }
}

/// Connects the paired device `said` names, or the one of `kind`.
pub fn connect(said: &str, kind: Device) -> Result<String, String> {
    gate::pass("bluetooth")?;
    // SAFETY: the guard below pairs this successful call.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|e| e.message())?;
    let _com = Com;
    let endpoints = paired()?;
    let mut names: Vec<String> = endpoints.iter().map(|e| e.name.clone()).collect();
    names.sort();
    names.dedup();
    let name = names[choose(said, kind, &names)?].clone();
    let mine: Vec<&Endpoint> = endpoints.iter().filter(|e| e.name == name).collect();
    if mine.iter().any(|e| active(e)) {
        return Ok(format!("{name} zaten bağlı."));
    }
    let property = KSIDENTIFIER {
        Anonymous: KSIDENTIFIER_0 {
            Anonymous: KSIDENTIFIER_0_0 {
                Set: KSPROPSETID_BtAudio,
                Id: KSPROPERTY_ONESHOT_RECONNECT.0 as u32,
                Flags: KSPROPERTY_TYPE_GET,
            },
        },
    };
    let mut asked = false;
    for endpoint in &mine {
        let mut returned = 0;
        // SAFETY: the property takes no data; `returned` is a live local.
        asked |= unsafe {
            endpoint.driver.KsProperty(
                &property,
                size_of::<KSIDENTIFIER>() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
            )
        }
        .is_ok();
    }
    if asked {
        let until = Instant::now() + WAIT;
        while Instant::now() < until {
            std::thread::sleep(POLL);
            if mine.iter().any(|e| active(e)) {
                return Ok(format!("{name} bağlandı."));
            }
        }
    }
    Err(format!(
        "{name} bağlanamadı; aygıt açık ve yakında mı, Bluetooth açık mı?"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_is_chosen_by_name_then_kind() {
        let names = vec!["JBL Flip 5".to_owned(), "WH-1000XM4".to_owned()];
        assert_eq!(choose("jbl", Device::Any, &names), Ok(0));
        assert_eq!(choose("", Device::Headset, &names), Ok(1));
        assert_eq!(choose("", Device::Speaker, &names), Ok(0));
        assert!(choose("", Device::Any, &names).is_err_and(|e| e.starts_with("Hangisi:")));
        assert!(choose("bose", Device::Any, &names).is_err());
        assert_eq!(choose("", Device::Headset, &["Q30".to_owned()]), Ok(0));
        assert!(choose("", Device::Any, &[]).is_err());
        assert_eq!(device_name("WH-1000XM4 Hands-Free AG Audio"), "WH-1000XM4");
    }
}
