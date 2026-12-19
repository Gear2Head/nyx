//! Whether a full-screen window, such as a game or a video, is in front on the primary monitor.
//! Windows reports a new foreground window and its moves; nothing polls.

use std::cell::Cell;

use lantern_game::foreground::{self, Window};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::HMONITOR,
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        WindowsAndMessaging::{
            EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, GetForegroundWindow,
            GetWindowThreadProcessId, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT,
        },
    },
};

/// Whether the island has to make way for the window in front, given whether it covers its
/// monitor and which one that is.
pub fn hides(front: Option<(bool, HMONITOR)>, primary: HMONITOR) -> bool {
    front.is_some_and(|(covers, monitor)| covers && monitor == primary)
}

thread_local! {
    static CHANGED: Cell<Option<fn(bool)>> = const { Cell::new(None) };
    static COVERED: Cell<bool> = const { Cell::new(false) };
    /// Follows the moves of the foreground window only, re-aimed with every new one.
    static MOVES: Cell<Option<HWINEVENTHOOK>> = const { Cell::new(None) };
}

/// Calls `changed` on the main thread whenever the answer of [`covered`] changes. The hooks end
/// when this is dropped.
pub struct Watch(HWINEVENTHOOK);

impl Watch {
    pub fn start(changed: fn(bool)) -> Option<Self> {
        CHANGED.set(Some(changed));
        // SAFETY: an out-of-context hook calls `event` on this thread's message loop.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_invalid() {
            CHANGED.set(None);
            return None;
        }
        follow(foreground());
        COVERED.set(check());
        Some(Self(hook))
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: both hooks were made by this thread and are ended once.
        unsafe {
            let _ = UnhookWinEvent(self.0);
            if let Some(moves) = MOVES.take() {
                let _ = UnhookWinEvent(moves);
            }
        }
        CHANGED.set(None);
        COVERED.set(false);
    }
}

/// The last answer, without asking Windows again.
pub fn covered() -> bool {
    COVERED.get()
}

fn foreground() -> HWND {
    // SAFETY: no arguments; a null handle is a valid answer.
    unsafe { GetForegroundWindow() }
}

/// Asks Windows now whether a full-screen window covers the primary monitor.
pub fn check() -> bool {
    let front = foreground::current().map(|w: Window| (w.covers_monitor, w.monitor));
    hides(front, foreground::primary_monitor())
}

/// Listens to the moves of `hwnd`'s process, which is how a video player or a browser goes full
/// screen without a new foreground window.
fn follow(hwnd: HWND) {
    if let Some(old) = MOVES.take() {
        // SAFETY: the hook was made by this thread and is ended once.
        let _ = unsafe { UnhookWinEvent(old) };
    }
    let mut pid = 0;
    // SAFETY: `pid` is a live local; a stale handle leaves it 0.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 || pid == std::process::id() {
        return;
    }
    // SAFETY: as in `Watch::start`, limited to one process.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_LOCATIONCHANGE,
            EVENT_OBJECT_LOCATIONCHANGE,
            None,
            Some(event),
            pid,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    // Without it a later switch to full screen is seen at the next new foreground window.
    if !hook.is_invalid() {
        MOVES.set(Some(hook));
    }
}

unsafe extern "system" fn event(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    if event == EVENT_SYSTEM_FOREGROUND {
        follow(hwnd);
    } else if object != OBJID_WINDOW.0 || child != 0 || hwnd != foreground() {
        // A caret, a cursor or another window of the same program moved.
        return;
    }
    let covered = check();
    if COVERED.replace(covered) != covered
        && let Some(changed) = CHANGED.get()
    {
        changed(covered);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(covers: bool, monitor: usize) -> Option<(bool, HMONITOR)> {
        Some((covers, HMONITOR(std::ptr::without_provenance_mut(monitor))))
    }

    #[test]
    fn only_a_full_screen_window_on_the_primary_monitor_hides_the_island() {
        let primary = HMONITOR(std::ptr::without_provenance_mut(1));
        assert!(hides(window(true, 1), primary));
        assert!(!hides(window(false, 1), primary), "a window");
        assert!(!hides(window(true, 2), primary), "another monitor");
        assert!(!hides(None, primary), "the desktop or the lock screen");
    }
}
