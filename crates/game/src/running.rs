//! What runs on this computer, to see a program open or close. Reads only window and file names,
//! and opens no process, so one with more rights is seen as well.

use std::collections::HashMap;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongW,
    GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, w};

use crate::foreground::{NOT_GAME_CLASSES, text};

/// More windows than anybody has open.
const MAX_WINDOWS: usize = 1024;

/// One open window of a program, or a program that has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Executable file name in lower case.
    pub exe: String,
    /// The window's title; `None` for a program without a window.
    pub title: Option<String>,
}

/// Every window the user can reach from the taskbar, minimised ones too, then the programs that run
/// without one.
pub fn programs() -> windows::core::Result<Vec<Program>> {
    let exes = processes()?;
    let mut windowed: Vec<(u32, String)> = Vec::new();
    // SAFETY: `windowed` outlives the call; ending the walk early reports an error that means
    // nothing here.
    let _ = unsafe { EnumWindows(Some(visit), LPARAM((&raw mut windowed) as isize)) };
    let bare = (exes.iter())
        .filter(|(pid, _)| !windowed.iter().any(|(with, _)| with == *pid))
        .map(|(_, exe)| Program {
            exe: exe.clone(),
            title: None,
        });
    let shown = windowed.iter().filter_map(|(pid, title)| {
        Some(Program {
            exe: exes.get(pid)?.clone(),
            title: Some(title.clone()),
        })
    });
    Ok(shown.chain(bare).collect())
}

/// The file name of every running program by its number.
fn processes() -> windows::core::Result<HashMap<u32, String>> {
    let mut found = HashMap::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry` is a live local of the given size, and the snapshot is closed once.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more.is_ok() {
            let end = entry.szExeFile.iter().position(|c| *c == 0);
            let end = end.unwrap_or(entry.szExeFile.len());
            let exe = String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase();
            found.insert(entry.th32ProcessID, exe);
            more = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
    }
    Ok(found)
}

unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: `data` is the list of `programs`, alive for the whole enumeration.
    let found = unsafe { &mut *(data.0 as *mut Vec<(u32, String)>) };
    found.extend(shown(hwnd));
    BOOL::from(found.len() < MAX_WINDOWS)
}

/// The process and the title of a window that stands for an open program.
fn shown(hwnd: HWND) -> Option<(u32, String)> {
    let mut buf = [0u16; 512];
    // SAFETY: every out-pointer refers to a live local, and stale handles only yield errors.
    unsafe {
        let tool = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
        if tool || !IsWindowVisible(hwnd).as_bool() || GetWindow(hwnd, GW_OWNER).is_ok() {
            return None;
        }
        let len = GetWindowTextW(hwnd, &mut buf);
        let title = text(&buf, len);
        let len = GetClassNameW(hwnd, &mut buf);
        let class = text(&buf, len);
        if title.trim().is_empty() || NOT_GAME_CLASSES.contains(&class.as_str()) {
            return None;
        }
        // Windows keeps a packaged app that was closed as a window nobody sees.
        let packaged = ["ApplicationFrameWindow", "Windows.UI.Core.CoreWindow"];
        if packaged.contains(&class.as_str()) && cloaked(hwnd) {
            return None;
        }
        // Packaged apps sit inside a frame window that belongs to another process.
        let owner =
            FindWindowExW(Some(hwnd), None, w!("Windows.UI.Core.CoreWindow"), None).unwrap_or(hwnd);
        let mut pid = 0;
        GetWindowThreadProcessId(owner, Some(&mut pid));
        Some((pid, title))
    }
}

fn cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: the pointer refers to a live local of the given size.
    let read = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    };
    read.is_ok() && cloaked != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_without_a_window_is_listed_by_its_file_name() {
        let me = std::env::current_exe().unwrap();
        let me = me.file_name().unwrap().to_string_lossy().to_lowercase();
        let found = programs().unwrap();
        let mine: Vec<_> = found.iter().filter(|p| p.exe == me).collect();
        assert!(!mine.is_empty(), "{found:?}");
        assert!(mine.iter().all(|p| p.title.is_none()), "{mine:?}");
    }
}
