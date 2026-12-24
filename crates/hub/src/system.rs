//! Windows settings a voice command may change: the Wi-Fi and Bluetooth radios and the screen's
//! brightness. Every call here may block, so it runs on a command thread, never the UI thread;
//! only the readings of the battery, the internet, the session's lock and the user's last
//! input answer at once.

use std::sync::LazyLock;

use windows::{
    Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState},
    Win32::{
        Devices::Display::{
            DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
            GetPhysicalMonitorsFromHMONITOR, PHYSICAL_MONITOR, SetMonitorBrightness,
        },
        Foundation::{
            E_FAIL, ERROR_NOT_FOUND, ERROR_TIMEOUT, FARPROC, LPARAM, PROPERTYKEY, RECT, WIN32_ERROR,
        },
        Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR},
        Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole},
        Networking::WinSock::{
            NL_NETWORK_CONNECTIVITY_HINT, NL_NETWORK_CONNECTIVITY_LEVEL_HINT,
            NetworkConnectivityLevelHintConstrainedInternetAccess,
            NetworkConnectivityLevelHintInternetAccess, NetworkConnectivityLevelHintLocalAccess,
            NetworkConnectivityLevelHintNone,
        },
        System::{
            Com::{
                CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance,
                CoInitializeEx, CoSetProxyBlanket, CoTaskMemFree, CoUninitialize, EOAC_NONE,
                RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, STGM_READ,
                StructuredStorage::{PropVariantClear, PropVariantToStringAlloc},
            },
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS},
            RemoteDesktop::{
                WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK, WTSFreeMemory,
                WTSINFOEX_LEVEL1_W, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
            },
            Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
            Variant::{VARENUM, VARIANT, VT_BSTR, VT_I4, VT_UI1, VT_UI4, VariantClear},
            Wmi::{
                IWbemClassObject, IWbemLocator, IWbemServices, WBEM_E_INVALID_CLASS,
                WBEM_E_NOT_SUPPORTED, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
                WBEM_GENERIC_FLAG_TYPE, WBEM_S_TIMEDOUT, WbemLocator,
            },
        },
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    },
    core::{BOOL, BSTR, GUID, PCSTR, PCWSTR, PWSTR, s, w},
};

use crate::{command::Wireless, gate, island::system::Sampler};

/// The most display outputs looked at for DDC/CI.
const MAX_MONITORS: usize = 16;
/// How long one WMI row may take before the screen is given up on.
const WMI_WAIT_MS: i32 = 5_000;

/// The battery flag of a computer without one.
const NO_BATTERY: u8 = 128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub mains: bool,
}

fn power() -> Option<SYSTEM_POWER_STATUS> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: the pointer refers to a live local.
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    Some(status)
}

/// The battery now; `None` without one or while Windows cannot tell.
pub fn battery() -> Option<Battery> {
    charge(&power()?)
}

/// Whether Windows is sure there is no battery, so one it cannot read is not called missing.
pub fn no_battery() -> bool {
    power().is_some_and(|p| p.BatteryFlag == NO_BATTERY)
}

/// 255 is unknown in every field.
fn charge(status: &SYSTEM_POWER_STATUS) -> Option<Battery> {
    let mains = match status.ACLineStatus {
        0 => false,
        1 => true,
        _ => return None,
    };
    let percent = status.BatteryLifePercent;
    (status.BatteryFlag & NO_BATTERY == 0 && percent <= 100).then_some(Battery { percent, mains })
}

/// `GetNetworkConnectivityHint` of netioapi.h: a `DWORD` error code, `WINAPI`, one out pointer.
type ConnectivityHint = unsafe extern "system" fn(*mut NL_NETWORK_CONNECTIVITY_HINT) -> WIN32_ERROR;

/// Whether Windows says the internet can be reached; it keeps this itself, so nothing is asked
/// over the network. `None` when it cannot tell, as before Windows 10 2004, which has no such
/// function: it is looked up at run time, or Nyx would not even start there.
pub fn online() -> Option<bool> {
    static HINT: LazyLock<Option<ConnectivityHint>> = LazyLock::new(|| {
        let found = export(w!("iphlpapi.dll"), s!("GetNetworkConnectivityHint"))?;
        // SAFETY: the export of this name has the documented signature, which the type repeats.
        Some(unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, ConnectivityHint>(found)
        })
    });
    hinted(*HINT)
}

fn hinted(hint: Option<ConnectivityHint>) -> Option<bool> {
    let mut answer = NL_NETWORK_CONNECTIVITY_HINT::default();
    // SAFETY: the pointer refers to a live local of the type the function fills.
    unsafe { hint?(&mut answer) }.ok().ok()?;
    reach(answer.ConnectivityLevel)
}

/// The function `name` of one of Windows' own libraries, if this Windows has it.
fn export(library: PCWSTR, name: PCSTR) -> FARPROC {
    // SAFETY: both names are valid strings. The library comes from System32 alone and is never
    // freed, so the address stays good.
    unsafe {
        let library = LoadLibraryExW(library, None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        GetProcAddress(library, name)
    }
}

/// A network that still wants a sign-in page does not reach the internet yet.
fn reach(level: NL_NETWORK_CONNECTIVITY_LEVEL_HINT) -> Option<bool> {
    let without = [
        NetworkConnectivityLevelHintNone,
        NetworkConnectivityLevelHintLocalAccess,
        NetworkConnectivityLevelHintConstrainedInternetAccess,
    ];
    if level == NetworkConnectivityLevelHintInternetAccess {
        Some(true)
    } else {
        without.contains(&level).then_some(false)
    }
}

/// When the user last used the keyboard or the mouse, in Windows' milliseconds since it started,
/// which run on through sleep and start over after 49 days.
pub fn last_input() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: the struct is a live local and says its size.
    unsafe { GetLastInputInfo(&mut info) }
        .as_bool()
        .then_some(info.dwTime)
}

/// Whether the drive with this letter is a disk of this computer, not one on the network or one
/// that can be pulled out. Asks no server, so it never waits for one.
pub fn fixed(letter: u8) -> bool {
    const DRIVE_FIXED: u32 = 3;
    let root = [u16::from(letter), b':'.into(), b'\\'.into(), 0];
    // SAFETY: the root is a live local that ends in a zero.
    unsafe {
        windows::Win32::Storage::FileSystem::GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED
    }
}

/// Seconds the user was away between the last inputs of two looks; 0 when there was none since,
/// or one is unknown.
pub fn away(before: Option<u32>, now: Option<u32>) -> u32 {
    let (Some(before), Some(now)) = (before, now) else {
        return 0;
    };
    // An input stamped a little earlier than the one before it is no absence of 49 days.
    (now.wrapping_sub(before) as i32).max(0) as u32 / 1000
}

/// What Windows keeps about this sign-in session.
fn session() -> Option<WTSINFOEX_LEVEL1_W> {
    let (mut buffer, mut size) = (PWSTR::null(), 0);
    // SAFETY: on success the buffer holds `size` bytes until it is freed below, and level 1 is
    // the only layout of the union.
    unsafe {
        WTSQuerySessionInformationW(
            None,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut size,
        )
        .ok()?;
        let info = buffer.0.cast::<WTSINFOEXW>();
        let session = (size as usize >= size_of::<WTSINFOEXW>() && (*info).Level == 1)
            .then(|| (*info).Data.WTSInfoExLevel1);
        WTSFreeMemory(buffer.0.cast());
        session
    }
}

/// Whether the lock screen is up; `None` when Windows cannot tell.
pub fn locked() -> Option<bool> {
    lock(session()?.SessionFlags as u32)
}

/// Seconds since the user signed in; `None` when Windows cannot tell. Unlocking is no new sign-in,
/// and unlike the time since Windows started it is right with Fast Startup too.
pub fn signed_in() -> Option<u32> {
    let session = session()?;
    since(session.LogonTime, session.CurrentTime)
}

/// Seconds between two of Windows' times, which count 100 ns; 0 is a time it does not know.
fn since(then: i64, now: i64) -> Option<u32> {
    let gone = now.checked_sub(then).filter(|_| then > 0)?;
    u32::try_from(gone / 10_000_000).ok().filter(|_| gone >= 0)
}

/// Windows 7 has the two the other way round; Nyx does not run there.
fn lock(flags: u32) -> Option<bool> {
    match flags {
        WTS_SESSIONSTATE_LOCK => Some(true),
        WTS_SESSIONSTATE_UNLOCK => Some(false),
        _ => None,
    }
}

/// The processor load in percent. Two readings a moment apart, so never on the UI thread.
pub fn cpu() -> Option<f32> {
    let mut sampler = Sampler::new().ok()?;
    sampler.full();
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    sampler.full().cpu
}

/// This thread in the multithreaded apartment while the guard lives.
struct Mta;

impl Mta {
    fn join() -> Result<Self, String> {
        // SAFETY: the guard's drop pairs this successful call.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|e| e.message())?;
        Ok(Self)
    }
}

impl Drop for Mta {
    fn drop(&mut self) {
        // SAFETY: pairs the successful CoInitializeEx in `join`; every COM object is gone by now.
        unsafe { CoUninitialize() };
    }
}

fn name(kind: Wireless) -> &'static str {
    match kind {
        Wireless::Wifi => "Wi-Fi",
        Wireless::Bluetooth => "Bluetooth",
    }
}

/// Turns every radio of `kind` on or off, as the Windows quick settings do.
pub fn set_radio(kind: Wireless, on: bool) -> Result<(), String> {
    gate::pass("radio")?;
    let _mta = Mta::join()?;
    let denied = |status: RadioAccessStatus| {
        if status == RadioAccessStatus::DeniedByUser {
            format!(
                "Windows {} ayarını değiştirmeme izin vermiyor; Gizlilik > Radyolar'dan izin ver.",
                name(kind)
            )
        } else {
            format!(
                "Windows {} ayarını değiştirmeme izin vermedi; uçak modu açık olabilir.",
                name(kind)
            )
        }
    };
    let access = Radio::RequestAccessAsync()
        .and_then(|op| op.join())
        .map_err(|e| e.message())?;
    if access != RadioAccessStatus::Allowed {
        return Err(denied(access));
    }
    let wanted = match kind {
        Wireless::Wifi => RadioKind::WiFi,
        Wireless::Bluetooth => RadioKind::Bluetooth,
    };
    let state = if on { RadioState::On } else { RadioState::Off };
    let radios = Radio::GetRadiosAsync()
        .and_then(|op| op.join())
        .map_err(|e| e.message())?;
    let mut found = false;
    let mut unreadable = None;
    // shortcut: with two radios of one kind a failure on the second leaves the first changed;
    // report each if such computers turn up.
    for radio in radios {
        match radio.Kind() {
            Ok(of) if of == wanted => {}
            Ok(_) => continue,
            Err(e) => {
                unreadable = Some(e.message());
                continue;
            }
        }
        found = true;
        let set = radio
            .SetStateAsync(state)
            .and_then(|op| op.join())
            .map_err(|e| e.message())?;
        if set != RadioAccessStatus::Allowed {
            return Err(denied(set));
        }
        // A hardware switch can leave the radio as it was although Windows allowed the change.
        if radio.State().map_err(|e| e.message())? != state {
            return Err(format!(
                "{} durumu değişmedi; donanım anahtarına ya da uçak moduna bak.",
                name(kind)
            ));
        }
    }
    match (found, unreadable) {
        (true, _) => Ok(()),
        (false, Some(why)) => Err(format!("{} okunamadı: {why}", name(kind))),
        (false, None) => Err(format!("Bu bilgisayarda {} bulunamadı.", name(kind))),
    }
}

/// PKEY_Device_EnumeratorName: the bus that enumerated a device, such as "USB" or "BTHENUM".
const ENUMERATOR_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 24,
};

/// Whether Windows has a microphone to listen on. Only looks for the device; it is not opened.
pub fn microphone() -> Result<bool, String> {
    let _mta = Mta::join()?;
    // SAFETY: COM calls on this thread's apartment.
    let found = unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.message())?;
        enumerator.GetDefaultAudioEndpoint(eCapture, eConsole)
    };
    match found {
        Ok(_) => Ok(true),
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(false),
        Err(e) => Err(e.message()),
    }
}

/// Whether the microphone Nyx listens on, the default capture device, sits on Bluetooth.
pub fn mic_on_bluetooth() -> Result<bool, String> {
    let _mta = Mta::join()?;
    // SAFETY: COM calls on this thread's apartment; the PROPVARIANT and its string are freed
    // here.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| e.message())?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .map_err(|e| e.message())?;
        let store = device
            .OpenPropertyStore(STGM_READ)
            .map_err(|e| e.message())?;
        let mut value = store.GetValue(&ENUMERATOR_NAME).map_err(|e| e.message())?;
        let text = PropVariantToStringAlloc(&value);
        let _ = PropVariantClear(&mut value);
        let text = text.map_err(|e| e.message())?;
        let name = text.to_string();
        CoTaskMemFree(Some(text.0 as _));
        let name = name.map_err(|e| e.to_string())?;
        // No bus named is unknown, not "not Bluetooth".
        if name.trim().is_empty() {
            return Err("mikrofonun bağlantısı okunamadı".into());
        }
        Ok(bluetooth_bus(&name))
    }
}

/// Whether a device enumerator name is Bluetooth: classic ("BTHENUM", "BTHHFENUM") or LE.
fn bluetooth_bus(name: &str) -> bool {
    name.trim().to_ascii_uppercase().starts_with("BTH")
}

/// Sets the screen's brightness to `to` of its current percent and answers the new one with the
/// reply: a laptop's own panel through WMI and every monitor that takes DDC/CI, each from its own
/// level. The reply says when some screen did not change.
pub fn screen(to: impl Fn(i32) -> i32) -> Result<(u8, String), String> {
    gate::pass("screen")?;
    let _mta = Mta::join()?;
    let panel = panel(&to);
    let ddc = monitors(&to);
    let set = match panel {
        Ok(Some(percent)) => Some(percent),
        _ => ddc.set,
    };
    match (set, panel) {
        (Some(percent), panel) if panel.is_err() || ddc.failed => Ok((
            percent,
            format!("Ekran parlaklığı %{percent}; bazı ekranlar değişmedi."),
        )),
        (Some(percent), _) => Ok((percent, format!("Ekran parlaklığı %{percent}."))),
        (None, Err(e)) => Err(format!("Ekran parlaklığı değiştirilemedi: {}", e.message())),
        (None, Ok(_)) if ddc.failed => {
            Err("Ekran parlaklığı değiştirilemedi; ekran yanıt vermedi.".into())
        }
        (None, Ok(_)) => Err("Bu ekran parlaklık ayarına izin vermiyor.".into()),
    }
}

fn percent(value: i32) -> u8 {
    value.clamp(0, 100) as u8
}

/// The built-in panel through WMI; `None` when there is none, as on a desktop.
fn panel(to: &dyn Fn(i32) -> i32) -> windows::core::Result<Option<u8>> {
    // SAFETY: plain COM calls in this thread's apartment; every object lives through its calls.
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let none = BSTR::new();
        let wmi = locator.ConnectServer(
            &BSTR::from("ROOT\\WMI"),
            &none,
            &none,
            &none,
            0,
            &none,
            None,
        )?;
        CoSetProxyBlanket(
            &wmi,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?;
        let Some(brightness) = first(&wmi, "SELECT * FROM WmiMonitorBrightness WHERE Active=TRUE")?
        else {
            return Ok(None);
        };
        let next = percent(to(number(&brightness, w!("CurrentBrightness"))?));
        let Some(methods) = first(
            &wmi,
            "SELECT * FROM WmiMonitorBrightnessMethods WHERE Active=TRUE",
        )?
        else {
            return Ok(None);
        };
        let path = text(&methods, w!("__PATH"))?;
        let mut class = None;
        wmi.GetObject(
            &BSTR::from("WmiMonitorBrightnessMethods"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            Some(&mut class),
            None,
        )?;
        let mut input = None;
        class.ok_or(E_FAIL)?.GetMethod(
            w!("WmiSetBrightness"),
            0,
            &mut input,
            std::ptr::null_mut(),
        )?;
        if gate::pass("screen").is_err() {
            return Ok(Some(next));
        }
        let params = input.ok_or(E_FAIL)?.SpawnInstance(0)?;
        params.Put(w!("Timeout"), 0, &variant(VT_I4, 0), 0)?;
        params.Put(w!("Brightness"), 0, &variant(VT_UI1, i32::from(next)), 0)?;
        wmi.ExecMethod(
            &path,
            &BSTR::from("WmiSetBrightness"),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            &params,
            None,
            None,
        )?;
        Ok(Some(next))
    }
}

/// The first row of `query`; `None` when there is none or the class is not on this computer.
///
/// # Safety
/// `wmi` must belong to this thread's apartment.
unsafe fn first(
    wmi: &IWbemServices,
    query: &str,
) -> windows::core::Result<Option<IWbemClassObject>> {
    let absent = |e: &windows::core::Error| {
        [WBEM_E_NOT_SUPPORTED.0, WBEM_E_INVALID_CLASS.0].contains(&e.code().0)
    };
    // SAFETY: as the caller promises.
    let rows = match unsafe {
        wmi.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(query),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    } {
        Ok(rows) => rows,
        Err(e) if absent(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut row = [None];
    let mut got = 0;
    // SAFETY: as above; `row` and `got` outlive the call.
    let next = unsafe { rows.Next(WMI_WAIT_MS, &mut row, &mut got) };
    // A slow answer is a success code with no row; it is not a missing screen.
    if next.0 == WBEM_S_TIMEDOUT.0 {
        return Err(ERROR_TIMEOUT.to_hresult().into());
    }
    match next.ok() {
        Ok(()) => {}
        Err(e) if absent(&e) => return Ok(None),
        Err(e) => return Err(e),
    }
    let [row] = row;
    Ok(row.filter(|_| got > 0))
}

/// A number property of a WMI object.
///
/// # Safety
/// `object` must belong to this thread's apartment.
unsafe fn number(object: &IWbemClassObject, name: PCWSTR) -> windows::core::Result<i32> {
    let mut value = VARIANT::default();
    // SAFETY: `value` outlives the call; the union is read by the type it says it holds, and a
    // value of another type is cleared.
    unsafe {
        object.Get(name, 0, &mut value, None, None)?;
        let inner = &value.Anonymous.Anonymous;
        match inner.vt {
            VT_UI1 => Ok(i32::from(inner.Anonymous.bVal)),
            VT_I4 | VT_UI4 => Ok(inner.Anonymous.lVal),
            _ => {
                VariantClear(&mut value)?;
                Err(E_FAIL.into())
            }
        }
    }
}

/// A text property of a WMI object.
///
/// # Safety
/// `object` must belong to this thread's apartment.
unsafe fn text(object: &IWbemClassObject, name: PCWSTR) -> windows::core::Result<BSTR> {
    let mut value = VARIANT::default();
    // SAFETY: as in `number`; the string is copied before the variant frees its own.
    unsafe {
        object.Get(name, 0, &mut value, None, None)?;
        let inner = &value.Anonymous.Anonymous;
        let text = (inner.vt == VT_BSTR).then(|| (*inner.Anonymous.bstrVal).clone());
        VariantClear(&mut value)?;
        text.ok_or_else(|| E_FAIL.into())
    }
}

/// A number as a variant of type `vt`, one of `VT_UI1` and `VT_I4`.
fn variant(vt: VARENUM, value: i32) -> VARIANT {
    let mut out = VARIANT::default();
    // SAFETY: a zeroed variant holds no value that needs dropping; only plain fields are set.
    let inner = unsafe { &mut out.Anonymous.Anonymous };
    inner.vt = vt;
    if vt == VT_UI1 {
        inner.Anonymous.bVal = value as u8;
    } else {
        inner.Anonymous.lVal = value;
    }
    out
}

/// What the DDC/CI monitors did: the first new percent, and whether one that read its level
/// refused the new one.
struct Ddc {
    set: Option<u8>,
    failed: bool,
}

/// Every monitor that takes DDC/CI brightness, set from its own level. A monitor that cannot
/// read its level is taken as one without DDC/CI.
fn monitors(to: &dyn Fn(i32) -> i32) -> Ddc {
    unsafe extern "system" fn found(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the list below, alive for the whole enumeration.
        let list = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        if list.len() < MAX_MONITORS {
            list.push(monitor);
        }
        BOOL::from(list.len() < MAX_MONITORS)
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: `handles` outlives the call; stopping early only ends the walk.
    let _ = unsafe {
        EnumDisplayMonitors(None, None, Some(found), LPARAM((&raw mut handles) as isize))
    };
    let mut out = Ddc {
        set: None,
        failed: false,
    };
    for monitor in handles {
        let mut count = 0;
        // SAFETY: a stale handle only makes these calls fail.
        if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count) }.is_err() {
            continue;
        }
        // One output drives more than one panel only in rare clone setups.
        let mut physical =
            vec![PHYSICAL_MONITOR::default(); count.min(MAX_MONITORS as u32) as usize];
        // SAFETY: as above; the handles it fills are destroyed below.
        if physical.is_empty()
            || unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, &mut physical) }.is_err()
        {
            continue;
        }
        for one in &physical {
            let (mut min, mut now, mut max) = (0, 0, 0);
            // DDC/CI often misses its first read after a while, so it gets a second try.
            // SAFETY: the handle is ours until destroyed below.
            let read = (0..2).any(|_| unsafe {
                GetMonitorBrightness(one.hPhysicalMonitor, &mut min, &mut now, &mut max) != 0
            });
            if !read || max <= min {
                continue;
            }
            let span = max - min;
            let was = (now.clamp(min, max) - min) * 100 / span;
            let next = percent(to(was as i32));
            let raw = min + (u32::from(next) * span + 50) / 100;
            if gate::pass("screen").is_err() {
                out.set.get_or_insert(next);
                continue;
            }
            // SAFETY: as above.
            if unsafe { SetMonitorBrightness(one.hPhysicalMonitor, raw) } != 0 {
                out.set.get_or_insert(next);
            } else {
                out.failed = true;
            }
        }
        // SAFETY: destroys exactly the handles filled above, once; a failure leaves nothing to do.
        let _ = unsafe { DestroyPhysicalMonitors(&physical) };
    }
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn bluetooth_microphones_are_told_by_their_bus() {
        for name in ["BTHENUM", "BTHHFENUM", "BTHLEDevice", " bthenum "] {
            assert!(bluetooth_bus(name), "{name}");
        }
        for name in ["USB", "HDAUDIO", "SWD", "", "MMDEVAPI"] {
            assert!(!bluetooth_bus(name), "{name}");
        }
    }

    use super::*;

    #[test]
    fn a_battery_is_told_only_when_windows_knows_it() {
        let status = |line, flag, percent| SYSTEM_POWER_STATUS {
            ACLineStatus: line,
            BatteryFlag: flag,
            BatteryLifePercent: percent,
            ..Default::default()
        };
        let some = |percent, mains| Some(Battery { percent, mains });
        for (line, flag, percent, expected) in [
            (0, 1, 80, some(80, false)),
            (0, 4, 0, some(0, false)),
            (1, 8, 100, some(100, true)),
            (1, 128, 255, None),
            (0, 1, 255, None),
            (0, 1, 101, None),
            (0, 255, 50, None),
            (255, 1, 50, None),
        ] {
            let read = charge(&status(line, flag, percent));
            assert_eq!(read, expected, "{line} {flag} {percent}");
        }
    }

    #[test]
    fn only_full_access_is_the_internet() {
        for (level, expected) in [
            (0, None),
            (1, Some(false)),
            (2, Some(false)),
            (3, Some(true)),
            (4, Some(false)),
            (5, None),
            (99, None),
        ] {
            let level = NL_NETWORK_CONNECTIVITY_LEVEL_HINT(level);
            assert_eq!(reach(level), expected, "{level:?}");
        }
    }

    #[test]
    fn a_windows_without_the_connectivity_hint_cannot_tell() {
        unsafe extern "system" fn reached(hint: *mut NL_NETWORK_CONNECTIVITY_HINT) -> WIN32_ERROR {
            // SAFETY: `hinted` passes a live local.
            unsafe { (*hint).ConnectivityLevel = NetworkConnectivityLevelHintInternetAccess };
            WIN32_ERROR(0)
        }
        unsafe extern "system" fn fails(hint: *mut NL_NETWORK_CONNECTIVITY_HINT) -> WIN32_ERROR {
            // SAFETY: as above.
            let _ = unsafe { reached(hint) };
            ERROR_TIMEOUT
        }
        assert_eq!(hinted(None), None);
        assert_eq!(hinted(Some(fails)), None);
        assert_eq!(hinted(Some(reached)), Some(true));
        let library = w!("iphlpapi.dll");
        assert!(export(library, s!("GetNetworkParams")).is_some());
        assert!(export(library, s!("NyxNoSuchFunction")).is_none());
        assert!(export(w!("nyx-no-such-library.dll"), s!("GetNetworkParams")).is_none());
    }

    #[test]
    fn an_unreadable_lock_is_neither_open_nor_shut() {
        for (flags, expected) in [
            (0, Some(true)),
            (1, Some(false)),
            (2, None),
            (u32::MAX, None),
        ] {
            assert_eq!(lock(flags), expected, "{flags}");
        }
    }

    #[test]
    fn a_sign_in_time_that_makes_no_sense_is_unknown() {
        const SECOND: i64 = 10_000_000;
        for (then, now, expected) in [
            (SECOND, 61 * SECOND, Some(60)),
            (SECOND, SECOND, Some(0)),
            (0, 61 * SECOND, None),
            (-1, 61 * SECOND, None),
            // The clock was set back.
            (61 * SECOND, 61 * SECOND - 1, None),
            (1, i64::MAX, None),
        ] {
            assert_eq!(since(then, now), expected, "{then} {now}");
        }
    }

    #[test]
    fn the_time_away_lies_between_two_inputs() {
        for (before, now, expected) in [
            (Some(1_000), Some(7_201_000), 7_200),
            (Some(5_000), Some(5_000), 0),
            // The count starts over after 49 days.
            (Some(u32::MAX - 999), Some(9_000), 10),
            // Stamped a little before the last one.
            (Some(5_000), Some(4_990), 0),
            (None, Some(7_201_000), 0),
            (Some(1_000), None, 0),
        ] {
            assert_eq!(away(before, now), expected, "{before:?} {now:?}");
        }
    }

    #[test]
    fn variants_hold_their_numbers() {
        let byte = variant(VT_UI1, 40);
        let long = variant(VT_I4, 7);
        // SAFETY: each is read by the type it was made with.
        unsafe {
            assert_eq!(byte.Anonymous.Anonymous.vt, VT_UI1);
            assert_eq!(byte.Anonymous.Anonymous.Anonymous.bVal, 40);
            assert_eq!(long.Anonymous.Anonymous.Anonymous.lVal, 7);
        }
        assert_eq!((percent(-5), percent(140), percent(55)), (0, 100, 55));
    }

    #[test]
    #[ignore = "reads this computer's battery, network, session and last input"]
    fn this_computer_reports_its_state() {
        println!("battery {:?}, none {}", battery(), no_battery());
        let hint = export(w!("iphlpapi.dll"), s!("GetNetworkConnectivityHint"));
        println!("connectivity hint found: {}", hint.is_some());
        println!("online {:?}, last input {:?}", online(), last_input());
        let started = std::time::Instant::now();
        println!("locked {:?} in {:?}", locked(), started.elapsed());
        println!("signed in {:?} s ago", signed_in());
        println!("cpu {:?}", cpu());
    }

    /// Reads, never changes: what this computer's radios and screens report.
    #[test]
    #[ignore = "reads this computer's radios and screens"]
    fn this_computer_reports_its_radios_and_screens() {
        let _mta = Mta::join().unwrap();
        let radios = Radio::GetRadiosAsync().unwrap().join().unwrap();
        for radio in radios {
            println!(
                "radio {:?} {:?} {:?}",
                radio.Kind(),
                radio.State(),
                radio.Name().unwrap_or_default()
            );
        }
        println!("panel: {:?}", panel(&|now| now));
        let ddc = monitors(&|now| now);
        println!("monitors: {:?} failed {}", ddc.set, ddc.failed);
    }
}
