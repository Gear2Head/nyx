//! The Windows clipboard. Everything read from it is untrusted: sizes are checked before any copy,
//! and nothing read is ever logged.

use std::{thread, time::Duration};

use windows::{
    Win32::{
        Foundation::{CloseHandle, GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner,
                IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
                SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
                KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
                VK_SHIFT,
            },
            WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
        },
    },
    core::{PWSTR, w},
};

use crate::{history::MAX_TEXT, prefs};

const CF_UNICODETEXT: u32 = 13;
/// Another program may hold the clipboard for a moment.
const OPEN_TRIES: u32 = 10;
const OPEN_WAIT: Duration = Duration::from_millis(15);

/// Closes the clipboard when dropped.
struct Open;

impl Open {
    fn new(owner: Option<HWND>) -> Option<Self> {
        for _ in 0..OPEN_TRIES {
            // SAFETY: a failed open changes nothing.
            if unsafe { OpenClipboard(owner) }.is_ok() {
                return Some(Self);
            }
            thread::sleep(OPEN_WAIT);
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this thread opened the clipboard.
        let _ = unsafe { CloseClipboard() };
    }
}

fn available(format: u32) -> bool {
    // SAFETY: only asks.
    format != 0 && unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

/// Copies the bytes behind a clipboard handle, at most `max`; None when there are more.
fn bytes(handle: HANDLE, max: usize) -> Option<Vec<u8>> {
    let global = HGLOBAL(handle.0);
    // SAFETY: the clipboard is open, so the handle stays valid until it closes; only `size`
    // bytes are read and the lock is released before returning.
    unsafe {
        let size = GlobalSize(global);
        if size > max {
            return None;
        }
        let ptr = GlobalLock(global).cast::<u8>();
        if ptr.is_null() {
            return None;
        }
        let out = std::slice::from_raw_parts(ptr, size).to_vec();
        let _ = GlobalUnlock(global);
        Some(out)
    }
}

/// The text just copied, unless it is marked private, comes from a program on `exclude`, or is
/// longer than [`MAX_TEXT`].
pub fn read_text(owner: HWND, exclude: &[String]) -> Option<String> {
    // Every check runs while the clipboard is held, so nobody can swap its content in between.
    let _open = Open::new(Some(owner))?;
    if !available(CF_UNICODETEXT) {
        return None;
    }
    // SAFETY: the names are static strings.
    let (private, ignore, history) = unsafe {
        (
            RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")),
            RegisterClipboardFormatW(w!("Clipboard Viewer Ignore")),
            RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")),
        )
    };
    if available(private) || available(ignore) {
        return None;
    }
    if prefs::blocked(source_exe().as_deref(), exclude) {
        return None;
    }
    if available(history) {
        // SAFETY: the clipboard is open.
        let allowed = unsafe { GetClipboardData(history) }
            .ok()
            .and_then(|h| bytes(h, 64))
            .and_then(|b| Some(u32::from_ne_bytes(b.get(..4)?.try_into().ok()?)));
        if allowed != Some(1) {
            return None;
        }
    }
    // SAFETY: the clipboard is open.
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT) }.ok()?;
    // UTF-16 never takes more units than UTF-8 takes bytes, plus the closing zero.
    let raw = bytes(handle, (MAX_TEXT + 1) * 2)?;
    let units: Vec<u16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_ne_bytes(c))
        .take_while(|&u| u != 0)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// The program that put the text on the clipboard, else the one in front; None when Windows
/// does not say, for example for a program running as administrator.
fn source_exe() -> Option<String> {
    // SAFETY: plain queries; a stale handle only fails, and the process handle is closed.
    unsafe {
        let window = GetClipboardOwner()
            .ok()
            .filter(|h| !h.is_invalid())
            .unwrap_or_else(|| GetForegroundWindow());
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut name = [0u16; 1024];
        let mut len = name.len() as u32;
        let done = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(name.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        done.ok()?;
        Some(String::from_utf16_lossy(&name[..len as usize]))
    }
}

/// Puts `text` on the clipboard.
pub fn write_text(text: &str) -> Result<(), String> {
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let _open = Open::new(None).ok_or("Pano başka bir programda açık.")?;
    // SAFETY: the clipboard is open; the memory is filled within its size, and Windows owns it
    // once SetClipboardData succeeds, else it is freed here.
    unsafe {
        EmptyClipboard().map_err(|e| e.to_string())?;
        let global = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2).map_err(|e| e.to_string())?;
        let ptr = GlobalLock(global).cast::<u16>();
        if ptr.is_null() {
            let _ = GlobalFree(Some(global));
            return Err("Pano için bellek ayrılamadı.".into());
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), ptr, units.len());
        let _ = GlobalUnlock(global);
        if let Err(e) = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(global.0))) {
            let _ = GlobalFree(Some(global));
            return Err(e.to_string());
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Go,
    Wait,
    GiveUp,
}

/// Ctrl+V goes out only to the right window and without other keys held, which would turn it
/// into another shortcut.
pub fn paste_step(in_front: bool, keys_held: bool, tries_left: u32) -> Step {
    if in_front && !keys_held {
        Step::Go
    } else if tries_left == 0 {
        Step::GiveUp
    } else {
        Step::Wait
    }
}

pub fn in_front(window: isize) -> bool {
    // SAFETY: plain query.
    window != 0 && unsafe { GetForegroundWindow() }.0 as isize == window
}

/// Whether Win, Alt, Shift or Ctrl is down.
pub fn keys_held() -> bool {
    [VK_LWIN, VK_RWIN, VK_MENU, VK_SHIFT, VK_CONTROL]
        .iter()
        // SAFETY: plain query; the high bit is set while the key is down.
        .any(|k| unsafe { GetAsyncKeyState(i32::from(k.0)) } < 0)
}

/// Presses Ctrl+V in the window in front.
pub fn press_paste() {
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    };
    let v = VIRTUAL_KEY(u16::from(b'V'));
    let inputs = [
        key(VK_CONTROL, false),
        key(v, false),
        key(v, true),
        key(VK_CONTROL, true),
    ];
    // SAFETY: the inputs are complete keyboard events.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_waits_for_the_window_and_the_keys() {
        assert_eq!(paste_step(true, false, 5), Step::Go);
        assert_eq!(paste_step(true, false, 0), Step::Go);
        assert_eq!(paste_step(false, false, 5), Step::Wait);
        assert_eq!(
            paste_step(true, true, 5),
            Step::Wait,
            "Win or Alt still down"
        );
        assert_eq!(paste_step(false, false, 0), Step::GiveUp);
        assert_eq!(paste_step(true, true, 0), Step::GiveUp);
        assert!(!in_front(0));
    }
}
