//! A thread with a hidden message window that hears clipboard changes and the two hotkeys.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::{
            DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener},
            LibraryLoader::GetModuleHandleW,
            Threading::GetCurrentThreadId,
        },
        UI::{
            Input::KeyboardAndMouse::{
                MOD_ALT, MOD_NOREPEAT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
                GetForegroundWindow, GetMessageW, HWND_MESSAGE, MSG, PostMessageW,
                PostThreadMessageW, RegisterClassExW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
                WM_CLIPBOARDUPDATE, WM_HOTKEY, WM_QUIT, WNDCLASSEXW,
            },
        },
    },
    core::w,
};

use crate::{board, disk, key::holds_key, rich::Copy};

const HISTORY_ID: i32 = 1;
const OCR_ID: i32 = 2;
const WM_CHANGED: u32 = WM_APP + 1;
pub const HISTORY_KEY: (char, &str) = ('V', "Win+Alt+V");
pub const OCR_KEY: (char, &str) = ('O', "Win+Alt+O");

pub enum Event {
    Copied(Copy),
    /// A text with a key or token was copied; nothing of it is told.
    Key,
    /// The history hotkey, with the window that was in front.
    History(isize),
    Ocr,
    /// Hotkeys another program already owns.
    Taken(Vec<&'static str>),
}

/// What the main thread changes while the watcher runs.
#[derive(Default)]
pub struct Shared {
    pub paused: AtomicBool,
    pub exclude: Mutex<Vec<String>>,
}

pub struct Watcher {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    pub fn start(
        shared: Arc<Shared>,
        events: impl Fn(Event) + Send + 'static,
    ) -> Result<Self, String> {
        let (ready_tx, ready) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("nyx-clip".into())
            .spawn(move || run(&shared, &events, &ready_tx))
            .map_err(|e| e.to_string())?;
        match ready.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread_id,
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(test)]
impl Watcher {
    /// One that hears nothing, for the tests of what follows an event.
    pub fn idle() -> Self {
        Self {
            thread_id: 0,
            thread: None,
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // Fails only if the thread already ended, which the join then confirms.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Turns the sent clipboard message into a posted one, so the loop below sees it.
extern "system" fn procedure(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: called by Windows for this thread's window.
    unsafe {
        if msg == WM_CLIPBOARDUPDATE {
            let _ = PostMessageW(Some(hwnd), WM_CHANGED, WPARAM(0), LPARAM(0));
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

pub fn window() -> Result<HWND, String> {
    // SAFETY: the class name and procedure are static; registering twice only fails.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: w!("NyxClip"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("NyxClip"),
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|e| e.to_string())
    }
}

/// The news of what is on the clipboard now; `None` for what others marked as not to be kept and
/// for programs on `exclude`.
pub fn news(owner: HWND, exclude: &[String]) -> Option<Event> {
    board::read(owner, exclude).map(copied)
}

fn copied(mut copy: Copy) -> Event {
    if holds_key(&copy.text) {
        return Event::Key;
    }
    disk::strip(&mut copy);
    copy.at = crate::now();
    Event::Copied(copy)
}

fn run(shared: &Shared, events: &dyn Fn(Event), ready: &mpsc::Sender<Result<u32, String>>) {
    let hwnd = match window() {
        Ok(hwnd) => hwnd,
        Err(e) => {
            let _ = ready.send(Err(format!("Pano penceresi açılamadı: {e}")));
            return;
        }
    };
    // SAFETY: the window belongs to this thread and is destroyed below.
    if let Err(e) = unsafe { AddClipboardFormatListener(hwnd) } {
        let _ = unsafe { DestroyWindow(hwnd) };
        let _ = ready.send(Err(format!("Pano dinlenemiyor: {e}")));
        return;
    }
    let mut taken = Vec::new();
    for (id, (key, name)) in [(HISTORY_ID, HISTORY_KEY), (OCR_ID, OCR_KEY)] {
        // SAFETY: the window belongs to this thread; a taken hotkey only fails.
        let modifiers = MOD_WIN | MOD_ALT | MOD_NOREPEAT;
        if unsafe { RegisterHotKey(Some(hwnd), id, modifiers, key as u32) }.is_err() {
            taken.push(name);
        }
    }
    // SAFETY: plain query.
    if ready.send(Ok(unsafe { GetCurrentThreadId() })).is_ok() {
        if !taken.is_empty() {
            events(Event::Taken(taken));
        }
        let mut msg = MSG::default();
        // SAFETY: a plain message loop of this thread.
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            match msg.message {
                WM_CHANGED => {
                    if shared.paused.load(Ordering::Acquire) {
                        continue;
                    }
                    let exclude = shared
                        .exclude
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    if let Some(event) = news(hwnd, &exclude) {
                        events(event);
                    }
                }
                WM_HOTKEY if msg.wParam.0 == HISTORY_ID as usize => {
                    // SAFETY: plain query.
                    let front = unsafe { GetForegroundWindow() };
                    events(Event::History(front.0 as isize));
                }
                WM_HOTKEY if msg.wParam.0 == OCR_ID as usize => events(Event::Ocr),
                // SAFETY: dispatches this thread's own message.
                _ => unsafe {
                    DispatchMessageW(&msg);
                },
            }
        }
    }
    // SAFETY: undoes what was done above on this thread.
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HISTORY_ID);
        let _ = UnregisterHotKey(Some(hwnd), OCR_ID);
        let _ = RemoveClipboardFormatListener(hwnd);
        let _ = DestroyWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copied_key_is_told_of_without_its_text() {
        let key = format!("KEY=ghp_{}", "a1B2".repeat(9));
        assert!(matches!(copied(key.as_str().into()), Event::Key));
        assert!(matches!(copied("merhaba".into()), Event::Copied(copy) if copy.text == "merhaba"));
    }
}
