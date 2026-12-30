//! The few Windows calls the light pages need.

use std::{ffi::OsString, io, os::windows::ffi::OsStringExt, path::PathBuf};

use windows::{
    Win32::{
        Foundation::HWND,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize,
            },
            Threading::{GetCurrentProcess, SetProcessWorkingSetSize},
        },
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
            FileOpenDialog, FileSaveDialog, IFileDialog, SIGDN_FILESYSPATH,
        },
        UI::WindowsAndMessaging::{
            IDYES, IsIconic, MB_ICONERROR, MB_ICONQUESTION, MB_OK, MB_YESNO, MessageBoxW,
            SPI_GETCLIENTAREAANIMATION, SW_RESTORE, SetForegroundWindow, ShowWindow,
            SystemParametersInfoW,
        },
    },
    core::{BOOL, HRESULT, HSTRING, w},
};

pub fn error_box(text: &str) {
    // SAFETY: both strings live for the whole call.
    unsafe {
        MessageBoxW(None, &HSTRING::from(text), w!("Nyx"), MB_OK | MB_ICONERROR);
    }
}

/// Asks a question; only a "yes" is one.
pub fn ask_box(text: &str) -> bool {
    let style = MB_YESNO | MB_ICONQUESTION;
    // SAFETY: both strings live for the whole call.
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Nyx"), style) == IDYES }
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
