//! The window an agent runs in: looked for by its hook, brought to the front on the user's click.
//! See [`nyx_bridge::place`].

use nyx_bridge::place::{self, Place, Process};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM},
        System::Console::{
            AttachConsole, FreeConsole, GetConsoleWindow, GetStdHandle, STD_ERROR_HANDLE,
            STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GA_ROOTOWNER, GW_OWNER, GWL_EXSTYLE, GetAncestor, GetForegroundWindow,
            GetWindow, GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
            WS_EX_TOOLWINDOW,
        },
    },
    core::BOOL,
};

/// The window this process, a hook of a session at `cwd`, was called from. Belongs in a hook
/// alone: it takes on the callers' consoles for a moment.
pub fn find(cwd: &str) -> Option<Place> {
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let callers = place::callers(std::process::id(), |id| {
        let process = system.process(Pid::from_u32(id))?;
        Some(Process {
            parent: process.parent().map_or(0, Pid::as_u32),
            name: process.name().to_string_lossy().into_owned(),
            started: process.start_time(),
        })
    });
    // A console names its window itself, also where Windows Terminal only took it over and is no
    // caller, or has several windows.
    let window = console(&callers).or_else(|| {
        let open = windows();
        let of = |id: &u32| -> Vec<(HWND, String)> {
            let mine = open.iter().filter(|w| w.0 == *id);
            mine.map(|w| (w.1, w.2.clone())).collect()
        };
        // Behind the nearest one with a window lies only what started it.
        let near = callers.iter().map(of).find(|all| !all.is_empty())?;
        place::pick(&near, cwd)
    })?;
    Some(Place {
        window: window.0 as i64,
        process: owner(window),
    })
}

/// The visible window of the first console one of `callers` is on.
fn console(callers: &[u32]) -> Option<HWND> {
    let std = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    // SAFETY: plain queries; this process has no console of its own to lose, and gets its
    // standard handles, through which the agent reads the answer, back right after.
    unsafe {
        let kept = std.map(|which| GetStdHandle(which));
        let found = callers.iter().find_map(|&id| {
            AttachConsole(id).ok()?;
            // The terminal owns the hidden window of a console it shows.
            let window = GetAncestor(GetConsoleWindow(), GA_ROOTOWNER);
            let _ = FreeConsole();
            IsWindowVisible(window).as_bool().then_some(window)
        });
        for (which, handle) in std.into_iter().zip(kept) {
            if let Ok(handle) = handle {
                let _ = SetStdHandle(which, handle);
            }
        }
        found
    }
}

/// The process of `window`, 0 for one that is gone.
fn owner(window: HWND) -> u32 {
    let mut id = 0;
    // SAFETY: a stale handle only leaves the 0.
    unsafe { GetWindowThreadProcessId(window, Some(&mut id)) };
    id
}

/// Every window a user would call one, with its process and title.
fn windows() -> Vec<(u32, HWND, String)> {
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the list below, alive for the whole enumeration.
        let all = unsafe { &mut *(data.0 as *mut Vec<(u32, HWND, String)>) };
        let mut title = [0; 512];
        // SAFETY: plain queries; the buffer's length goes with it.
        let (shown, length) = unsafe {
            let tool = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            let own = GetWindow(window, GW_OWNER).is_err();
            let shown = IsWindowVisible(window).as_bool() && own && !tool;
            (shown, GetWindowTextW(window, &mut title))
        };
        if shown && length > 0 {
            let title = String::from_utf16_lossy(&title[..length as usize]);
            all.push((owner(window), window, title));
        }
        true.into()
    }
    let mut all = Vec::new();
    // SAFETY: `all` outlives the call.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM((&raw mut all) as isize)) };
    all
}

fn window(place: Place) -> Option<HWND> {
    let window = HWND(place.window as isize as *mut _);
    (owner(window) == place.process && place.process != 0).then_some(window)
}

/// Whether the window at `place`, or a dialog of it, is the one in front.
pub fn front(place: Place) -> bool {
    // SAFETY: plain queries.
    let front = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOTOWNER) };
    window(place) == Some(front)
}

/// Brings the window at `place` to the front; `false` when it is gone. Follows a click on Nyx.
pub fn go(place: Place) -> bool {
    let Some(window) = window(place).filter(|_| crate::gate::pass("front").is_ok()) else {
        return false;
    };
    crate::command::raise(window, true);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_is_gone_is_neither_in_front_nor_raised() {
        let gone = Place {
            window: 0x7fff_fff0,
            process: 1,
        };
        assert!(!front(gone));
        assert!(!go(gone));
        assert!(crate::gate::held().is_empty(), "nothing was tried");
    }
}
