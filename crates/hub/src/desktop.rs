//! Hides the icons of the desktop and shows them again, as "Masaüstü simgelerini göster" in the
//! desktop's own menu does: Explorer's view of the desktop is asked through its documented
//! interfaces, and Explorer keeps the choice itself.

use windows::{
    Win32::{
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            Variant::VARIANT,
        },
        UI::Shell::{
            FWF_NOICONS, IFolderView2, IShellBrowser, IShellWindows, IUnknown_QueryService,
            SID_STopLevelBrowser, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows,
        },
    },
    core::{Interface, Result},
};

struct Com;

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: pairs the successful CoInitializeEx in `icons`; every object is gone by then.
        unsafe { CoUninitialize() };
    }
}

/// Shows or hides the icons; it may wait for Explorer.
pub fn icons(show: bool) -> std::result::Result<String, String> {
    // SAFETY: the guard below pairs this successful call.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(|e| e.message())?;
    let _com = Com;
    let changed =
        set(show).map_err(|e| format!("Masaüstü simgeleri değiştirilemedi: {}", e.message()))?;
    Ok(match (show, changed) {
        (true, true) => "Masaüstü simgelerini gösterdim.",
        (true, false) => "Masaüstü simgeleri zaten görünüyor.",
        (false, true) => "Masaüstü simgelerini gizledim.",
        (false, false) => "Masaüstü simgeleri zaten gizli.",
    }
    .into())
}

/// Answers whether anything had to change.
fn set(show: bool) -> Result<bool> {
    let hidden = FWF_NOICONS.0 as u32;
    // SAFETY: COM calls in this thread's apartment; every pointer is a live local.
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let nothing = VARIANT::default();
        let mut hwnd = 0;
        let desktop = windows.FindWindowSW(
            &nothing,
            &nothing,
            SWC_DESKTOP,
            &mut hwnd,
            SWFO_NEEDDISPATCH,
        )?;
        let browser: IShellBrowser = IUnknown_QueryService(&desktop, &SID_STopLevelBrowser)?;
        let view: IFolderView2 = browser.QueryActiveShellView()?.cast()?;
        let is_hidden = view.GetCurrentFolderFlags()? & hidden != 0;
        if is_hidden != show {
            return Ok(false);
        }
        view.SetCurrentFolderFlags(hidden, if show { 0 } else { hidden })?;
    }
    Ok(true)
}
