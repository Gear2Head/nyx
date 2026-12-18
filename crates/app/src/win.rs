//! The few Windows calls the app needs outside the tray.

use std::{ffi::OsString, io, os::windows::ffi::OsStringExt, path::PathBuf};

use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE, HWND},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
            },
            Registry::{
                HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
                RegSetKeyValueW,
            },
            Threading::{CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize},
        },
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
            FileOpenDialog, FileSaveDialog, IFileDialog, SIGDN_FILESYSPATH,
        },
        UI::WindowsAndMessaging::{
            IsIconic, MB_ICONERROR, MB_OK, MessageBoxW, SPI_GETCLIENTAREAANIMATION, SW_RESTORE,
            SetForegroundWindow, ShowWindow, SystemParametersInfoW,
        },
    },
    core::{BOOL, HRESULT, HSTRING, PCWSTR, w},
};

pub fn error_box(text: &str) {
    // SAFETY: both strings live for the whole call.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            w!("Lantern of Magic"),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Returns false when another instance already runs. The mutex lives as long as the process.
pub fn claim_single_instance() -> bool {
    // A measuring build must not meet the app that is in use.
    let name = if cfg!(feature = "fake-light") {
        w!("Local\\GearTech.Lantern.Fake")
    } else {
        w!("Local\\GearTech.Lantern")
    };
    // SAFETY: the name is a static string; the handle is kept open on purpose.
    unsafe {
        let mutex: windows::core::Result<HANDLE> = CreateMutexW(None, false, name);
        // Without a mutex starting twice is the smaller harm.
        mutex.is_err() || GetLastError() != ERROR_ALREADY_EXISTS
    }
}

pub fn bring_to_front(hwnd: HWND) {
    // SAFETY: a stale handle only makes these calls fail.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// The "animation effects" switch of the Windows accessibility settings.
pub fn animations_enabled() -> bool {
    let mut on = BOOL(1);
    // SAFETY: this query writes one BOOL.
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            Default::default(),
        )
    };
    result.is_err() || on.as_bool()
}

/// Hands memory back that only the closed window used.
pub fn trim_memory() {
    // SAFETY: the documented way to empty the working set of the own process.
    let _ = unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Lantern of Magic");

pub fn autostart() -> bool {
    // SAFETY: only asks whether the value exists.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
    }
    .is_ok()
}

pub fn set_autostart(on: bool) -> io::Result<()> {
    let result = if on {
        let exe = std::env::current_exe()?;
        let command = HSTRING::from(format!("\"{}\" --tray", exe.display()));
        // The terminating null is part of a REG_SZ value.
        let bytes = (command.len() as u32 + 1) * 2;
        // SAFETY: an HSTRING is null-terminated, so `bytes` bytes are readable.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_VALUE,
                REG_SZ.0,
                Some(command.as_ptr().cast()),
                bytes,
            )
        }
    } else {
        // SAFETY: both names are static strings.
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE) } {
            ERROR_FILE_NOT_FOUND => return Ok(()),
            other => other,
        }
    };
    result.ok().map_err(io::Error::from)
}

/// Shows the native open or save dialog for a JSON file. `None` when the user cancels.
/// Blocks, so call it from a worker thread.
pub fn pick_json(owner: isize, save: bool, title: &str, name: &str) -> io::Result<Option<PathBuf>> {
    // SAFETY: COM is initialised and released on this thread; every pointer outlives its call.
    unsafe {
        let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = pick_json_inner(HWND(owner as *mut _), save, title, name);
        if init.is_ok() {
            CoUninitialize();
        }
        result.map_err(io::Error::other)
    }
}

unsafe fn pick_json_inner(
    owner: HWND,
    save: bool,
    title: &str,
    name: &str,
) -> windows::core::Result<Option<PathBuf>> {
    unsafe {
        let dialog: IFileDialog = if save {
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?
        } else {
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?
        };
        let options = if save {
            FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM
        } else {
            FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM
        };
        dialog.SetOptions(dialog.GetOptions()? | options)?;
        dialog.SetTitle(&HSTRING::from(title))?;
        dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("JSON dosyası"),
            pszSpec: w!("*.json"),
        }])?;
        dialog.SetDefaultExtension(w!("json"))?;
        if save {
            dialog.SetFileName(&HSTRING::from(name))?;
        }
        if let Err(e) = dialog.Show(Some(owner).filter(|h| !h.is_invalid())) {
            // Cancelling is reported as an error code, not a failure.
            return if e.code() == HRESULT(0x8007_04C7_u32 as i32) {
                Ok(None)
            } else {
                Err(e)
            };
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let out = PathBuf::from(OsString::from_wide(path.as_wide()));
        CoTaskMemFree(Some(path.as_ptr().cast()));
        Ok(Some(out))
    }
}
