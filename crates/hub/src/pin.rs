//! "Pencereyi üstte tut": the window in front stays over the others until the user lets it go or
//! Nyx ends. Windows keeps this itself; nothing is hooked and nothing is asked again later.

use std::sync::{Mutex, PoisonError};

use windows::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, HWND},
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetClassNameW, GetWindowLongW, GetWindowThreadProcessId, HWND_NOTOPMOST,
        HWND_TOPMOST, SET_WINDOW_POS_FLAGS, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SetWindowPos, WS_EX_TOPMOST,
    },
};

/// The windows held up here, each with its process: the number of a closed one is given out again.
static HELD: Mutex<Vec<(isize, u32)>> = Mutex::new(Vec::new());

/// The desktop and the taskbar.
const SHELL: [&str; 4] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
];

fn held() -> std::sync::MutexGuard<'static, Vec<(isize, u32)>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn owner(window: isize) -> u32 {
    let mut pid = 0;
    // SAFETY: a stale handle only leaves the 0.
    unsafe { GetWindowThreadProcessId(HWND(window as _), Some(&mut pid)) };
    pid
}

fn on_top(window: isize) -> bool {
    // SAFETY: a stale handle only gives 0.
    let style = unsafe { GetWindowLongW(HWND(window as _), GWL_EXSTYLE) } as u32;
    style & WS_EX_TOPMOST.0 != 0
}

fn put(window: isize, top: bool, how: SET_WINDOW_POS_FLAGS) -> windows::core::Result<()> {
    let after = if top { HWND_TOPMOST } else { HWND_NOTOPMOST };
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | how;
    // SAFETY: changes only the window's place in the order; a stale handle makes it fail.
    unsafe { SetWindowPos(HWND(window as _), Some(after), 0, 0, 0, 0, flags) }
}

/// Holds `window` over the others. A window that hangs makes this wait.
pub fn hold(window: isize) -> Result<String, String> {
    let pid = owner(window);
    let mut class = [0u16; 64];
    // SAFETY: the buffer's length goes with it; a stale handle gives 0.
    let len = unsafe { GetClassNameW(HWND(window as _), &mut class) };
    let class = String::from_utf16_lossy(&class[..usize::try_from(len).unwrap_or(0)]);
    if pid == 0 || SHELL.contains(&class.as_str()) {
        return Err("Önde üstte tutulacak bir pencere yok.".into());
    }
    if on_top(window) {
        return Ok("Bu pencere zaten üstte duruyor.".into());
    }
    put(window, true, SET_WINDOW_POS_FLAGS(0)).map_err(|e| {
        if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
            "Bu pencere yönetici olarak çalışıyor, Nyx onu üstte tutamaz.".to_owned()
        } else {
            format!("Pencere üstte tutulamadı: {}", e.message())
        }
    })?;
    held().push((window, pid));
    Ok("Bu pencereyi üstte tutuyorum.".into())
}

/// Lets go of every window held here; one that was over the others by itself stays there.
pub fn let_go() -> Result<String, String> {
    match release(SET_WINDOW_POS_FLAGS(0)) {
        0 => Err("Üstte tuttuğum bir pencere yok.".into()),
        1 => Ok("Pencereyi bıraktım.".into()),
        n => Ok(format!("{n} pencereyi bıraktım.")),
    }
}

/// Nyx ends: without her nobody could let them go. Never waits for a window that hangs.
pub fn stop() {
    release(SWP_ASYNCWINDOWPOS);
}

fn release(how: SET_WINDOW_POS_FLAGS) -> usize {
    let all = std::mem::take(&mut *held());
    all.into_iter()
        .filter(|&(window, pid)| owner(window) == pid && put(window, false, how).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_and_a_window_that_is_gone_are_told_apart_from_a_held_one() {
        assert!(hold(0).unwrap_err().contains("yok"));
        assert!(let_go().is_err());
        held().push((0x7fff_fff0, 4_000_000_000));
        assert!(let_go().is_err(), "closed meanwhile");
        assert!(held().is_empty());
    }
}
