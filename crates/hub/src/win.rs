//! The Windows calls of the hub: one instance, Lantern next to it, and the start with Windows.

use std::io;

use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE,
        },
        System::{
            Registry::{
                HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
                RegSetKeyValueW,
            },
            Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE},
        },
    },
    core::{HSTRING, PCWSTR, w},
};

/// Returns false when another instance already runs. The mutex lives as long as the process.
pub fn claim_single_instance() -> bool {
    // A measuring build must not meet the app that is in use.
    let name = if cfg!(feature = "fake-light") {
        w!("Local\\GearTech.Nyx.Fake")
    } else {
        w!("Local\\GearTech.Nyx")
    };
    // SAFETY: the name is a static string; the handle is kept open on purpose.
    unsafe {
        let mutex: windows::core::Result<HANDLE> = CreateMutexW(None, false, name);
        // Without a mutex starting twice is the smaller harm.
        mutex.is_err() || GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// Whether Lantern runs, which then holds the strip's only connection.
pub fn lantern_running() -> bool {
    mutex_exists(w!("Local\\GearTech.Lantern"))
}

fn mutex_exists(name: PCWSTR) -> bool {
    // SAFETY: the name is null-terminated; the handle is closed right away.
    let opened = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, name) };
    seen(opened.map(|handle| {
        // SAFETY: the handle was just opened and is closed once.
        let _ = unsafe { CloseHandle(handle) };
    }))
}

/// Only a missing name means absent; a mutex Nyx may not open still belongs to a running app.
fn seen(opened: windows::core::Result<()>) -> bool {
    match opened {
        Ok(()) => true,
        Err(e) => e.code() != ERROR_FILE_NOT_FOUND.to_hresult(),
    }
}

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("Nyx");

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
    crate::gate::pass("autostart").map_err(io::Error::other)?;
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

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, WIN32_ERROR};

    use super::*;

    #[test]
    fn only_a_missing_mutex_means_absent() {
        let error = |code: WIN32_ERROR| Err(windows::core::Error::from(code.to_hresult()));
        assert!(seen(Ok(())));
        assert!(seen(error(ERROR_ACCESS_DENIED)));
        assert!(!seen(error(ERROR_FILE_NOT_FOUND)));
    }

    #[test]
    fn a_running_app_is_seen_by_its_mutex() {
        let name = HSTRING::from(format!("Local\\GearTech.Nyx.Test.{}", std::process::id()));
        let name = PCWSTR(name.as_ptr());
        assert!(!mutex_exists(name));
        // SAFETY: the name outlives the call; the handle is closed below.
        let mutex = unsafe { CreateMutexW(None, false, name) }.unwrap();
        assert!(mutex_exists(name));
        // SAFETY: the handle was created above and is closed once.
        unsafe { CloseHandle(mutex) }.unwrap();
        assert!(!mutex_exists(name));
    }
}
