//! The sound output devices, and making one of them the default, as the taskbar's flyout does.

use std::ffi::c_void;

use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Media::Audio::{
            DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eCommunications,
            eConsole, eMultimedia, eRender,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
            CoUninitialize, STGM_READ,
        },
    },
    core::{GUID, HRESULT, HSTRING, PCWSTR, PWSTR},
};
use windows_core::{IUnknown, interface};

/// The most devices listed.
const MAX: usize = 8;
/// `PKEY_Device_FriendlyName`.
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};
/// The class behind the sound settings' "set as default".
const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

// Windows documents no way to set the default device; this interface has been the same since
// Windows 7 and is what every device switcher uses. Only `SetDefaultEndpoint` is ever called, so
// the methods before it are placeholders that keep its slot.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn get_mix_format(&self) -> HRESULT;
    fn get_device_format(&self) -> HRESULT;
    fn reset_device_format(&self) -> HRESULT;
    fn set_device_format(&self) -> HRESULT;
    fn get_processing_period(&self) -> HRESULT;
    fn set_processing_period(&self) -> HRESULT;
    fn get_share_mode(&self) -> HRESULT;
    fn set_share_mode(&self) -> HRESULT;
    fn get_property_value(&self) -> HRESULT;
    fn set_property_value(&self) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: i32) -> HRESULT;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// This thread's COM for as long as it lives.
struct Com;

impl Com {
    fn new() -> Result<Self, String> {
        // SAFETY: balanced by `drop` on the same thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|e| e.message())?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`.
        unsafe { CoUninitialize() };
    }
}

/// A string Windows allocated, taken and freed.
fn owned(raw: PWSTR) -> Option<String> {
    // SAFETY: Windows returned it; it is read once and freed with its allocator.
    unsafe {
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const c_void));
        text
    }
}

/// The active outputs, the default marked. Call off the UI thread.
pub fn list() -> Result<Vec<Output>, String> {
    let _com = Com::new()?;
    let failed = |e: windows::core::Error| e.message();
    // SAFETY: plain COM calls on interfaces that live through them.
    unsafe {
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(failed)?;
        let default = devices
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .and_then(|d| d.GetId())
            .ok()
            .and_then(owned);
        let all = devices
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .map_err(failed)?;
        let count = all.GetCount().map_err(failed)?;
        Ok((0..count)
            .filter_map(|i| {
                let device = all.Item(i).ok()?;
                let id = owned(device.GetId().ok()?)?;
                let store = device.OpenPropertyStore(STGM_READ).ok()?;
                let name = store.GetValue(&FRIENDLY_NAME).ok()?.to_string();
                Some(Output {
                    default: default.as_deref() == Some(id.as_str()),
                    id,
                    name,
                })
            })
            .take(MAX)
            .collect())
    }
}

/// Makes `id` the default for every role. Call off the UI thread.
pub fn set_default(id: &str) -> Result<(), String> {
    crate::gate::pass("output device")?;
    let _com = Com::new()?;
    let wide = HSTRING::from(id);
    // SAFETY: the interface is checked by `CoCreateInstance`, and the string outlives the calls.
    unsafe {
        let policy: IPolicyConfig =
            CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL).map_err(|e| e.message())?;
        for role in [eConsole, eMultimedia, eCommunications] {
            policy
                .set_default_endpoint(PCWSTR(wide.as_ptr()), role.0)
                .ok()
                .map_err(|e| e.message())?;
        }
    }
    Ok(())
}
