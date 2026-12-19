//! While a run lasts: a red frame and the current step over the primary monitor, left out of
//! screenshots and click-through, and the user's stop: Esc or any real mouse movement.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteObject,
    DrawTextW, EndPaint, FillRect, HFONT, InvalidateRect, PAINTSTRUCT, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HHOOK, IDYES,
    KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, LWA_COLORKEY, MB_DEFBUTTON2, MB_ICONQUESTION,
    MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MSG, MSLLHOOKSTRUCT, MessageBoxW, PostMessageW,
    RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SetLayeredWindowAttributes,
    SetWindowDisplayAffinity, SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx,
    WDA_EXCLUDEFROMCAPTURE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN, WM_PAINT,
    WM_SYSKEYDOWN, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{HSTRING, w};

const SHOW: u32 = WM_APP + 1;
const HIDE: u32 = WM_APP + 2;
const REDRAW: u32 = WM_APP + 3;
const KEY: COLORREF = COLORREF(0x00FF_00FF);
const RED: COLORREF = COLORREF(0x0000_00E0);
const BORDER: i32 = 6;

static STOP: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);
/// Mouse movement is the user's while an approval dialog asks for it.
static ASKING: AtomicBool = AtomicBool::new(false);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static TEXT: Mutex<String> = Mutex::new(String::new());

/// The overlay thread of this process; made once.
pub struct Overlay(HWND);

// SAFETY: the window handle is only posted to, which any thread may do.
unsafe impl Send for Overlay {}

impl Overlay {
    pub fn start() -> Result<Self, String> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let made = create();
            let ok = made.is_ok();
            let _ = tx.send(made.map(|h| h.0 as isize));
            if ok {
                pump();
            }
        });
        let hwnd = rx.recv().map_err(|_| "kaplama başlamadı".to_owned())??;
        WINDOW.store(hwnd, Ordering::SeqCst);
        Ok(Self(HWND(hwnd as _)))
    }

    /// Shows the frame and starts listening for the user's stop.
    pub fn begin(&self, text: &str) {
        STOP.store(false, Ordering::SeqCst);
        self.say(text);
        post(self.0, SHOW);
    }

    pub fn end(&self) {
        post(self.0, HIDE);
    }

    pub fn say(&self, text: &str) {
        if let Ok(mut t) = TEXT.lock() {
            *t = text.to_owned();
        }
        post(self.0, REDRAW);
    }

    /// Whether the user stopped the run.
    pub fn stopped(&self) -> bool {
        STOP.load(Ordering::SeqCst)
    }

    /// Asks the user; mouse movement does not stop the run meanwhile, Esc still does.
    pub fn approve(&self, question: &str) -> bool {
        ASKING.store(true, Ordering::SeqCst);
        // SAFETY: plain modal dialog with owned strings.
        let answer = unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(question),
                w!("Nyxfall onay"),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_TOPMOST | MB_SETFOREGROUND,
            )
        };
        ASKING.store(false, Ordering::SeqCst);
        answer == IDYES && !self.stopped()
    }
}

fn post(hwnd: HWND, message: u32) {
    // SAFETY: a stale handle only fails; nothing points into this thread.
    let _ = unsafe { PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0)) };
}

fn create() -> Result<HWND, String> {
    let (w, h) = crate::screen::primary_size();
    // SAFETY: class and window made on this thread, which then pumps their messages.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("NyxfallOverlay"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("NyxfallOverlay"),
            w!("Nyxfall"),
            WS_POPUP,
            0,
            0,
            w as i32,
            h as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(|e| format!("kaplama: {e}"))?;
        SetLayeredWindowAttributes(hwnd, KEY, 0, LWA_COLORKEY).map_err(|e| e.to_string())?;
        // The model must see the screen, not the frame drawn over it.
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)
            .map_err(|e| format!("kaplama ekran görüntüsünden çıkarılamadı: {e}"))?;
        Ok(hwnd)
    }
}

fn pump() {
    let mut hooks: Option<(HHOOK, HHOOK)> = None;
    let mut msg = MSG::default();
    // SAFETY: the standard loop of this thread; hooks are made and ended here.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            match msg.message {
                SHOW => {
                    if hooks.is_none() {
                        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0);
                        let keys = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), None, 0);
                        match (mouse, keys) {
                            (Ok(m), Ok(k)) => hooks = Some((m, k)),
                            // Without a way to stop it the run may not start.
                            (m, k) => {
                                for hook in [m, k].into_iter().flatten() {
                                    let _ = UnhookWindowsHookEx(hook);
                                }
                                STOP.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                    WATCHING.store(true, Ordering::SeqCst);
                    let _ = ShowWindow(msg.hwnd, SW_SHOWNOACTIVATE);
                }
                HIDE => {
                    WATCHING.store(false, Ordering::SeqCst);
                    if let Some((m, k)) = hooks.take() {
                        let _ = UnhookWindowsHookEx(m);
                        let _ = UnhookWindowsHookEx(k);
                    }
                    let _ = ShowWindow(msg.hwnd, SW_HIDE);
                }
                REDRAW => {
                    let _ = InvalidateRect(Some(msg.hwnd), None, true);
                }
                _ => {
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Event {
    Mouse,
    Key { escape: bool },
}

fn stops(event: Event, injected: bool) -> bool {
    stop_rule(
        event,
        injected,
        WATCHING.load(Ordering::SeqCst),
        ASKING.load(Ordering::SeqCst),
    )
}

/// Whether an input event stops the run: only the user's own (not injected) input while a run
/// is watched; Esc always, the mouse except while an approval dialog needs it.
fn stop_rule(event: Event, injected: bool, watching: bool, asking: bool) -> bool {
    watching
        && !injected
        && match event {
            Event::Mouse => !asking,
            Event::Key { escape } => escape,
        }
}

fn stop_now() {
    STOP.store(true, Ordering::SeqCst);
    // The frame goes at once, so the user sees the stop before the step in flight returns.
    let hwnd = HWND(WINDOW.load(Ordering::SeqCst) as _);
    // SAFETY: called on the overlay thread from its hooks.
    let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for WH_MOUSE_LL, lparam points to this struct.
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if stops(Event::Mouse, info.flags & LLMHF_INJECTED != 0) {
            stop_now();
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        // SAFETY: for WH_KEYBOARD_LL, lparam points to this struct.
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let escape = info.vkCode == u32::from(VK_ESCAPE.0);
        if stops(Event::Key { escape }, (info.flags & LLKHF_INJECTED).0 != 0) {
            stop_now();
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg != WM_PAINT {
        // SAFETY: default handling.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let text = TEXT.lock().map(|t| t.clone()).unwrap_or_default();
    // SAFETY: paint on this window's thread; every GDI object made here is deleted.
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut paint);
        let (w, h) = crate::screen::primary_size();
        let (w, h) = (w as i32, h as i32);
        let fill = |rect: RECT, color: COLORREF| {
            let brush = CreateSolidBrush(color);
            FillRect(dc, &rect, brush);
            let _ = DeleteObject(brush.into());
        };
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        fill(rect(0, 0, w, h), KEY);
        fill(rect(0, 0, w, BORDER), RED);
        fill(rect(0, h - BORDER, w, h), RED);
        fill(rect(0, 0, BORDER, h), RED);
        fill(rect(w - BORDER, 0, w, h), RED);
        let mut label = rect(w / 2 - 420, BORDER, w / 2 + 420, BORDER + 44);
        fill(label, COLORREF(0x0020_1010));
        let font: HFONT = CreateFontW(
            26,
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            0,
            w!("Segoe UI"),
        );
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FF_FFFF));
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        // DrawTextW faults on an empty buffer, as when the window is first painted.
        if !wide.is_empty() {
            DrawTextW(
                dc,
                &mut wide,
                &mut label,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
        let _ = EndPaint(hwnd, &paint);
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_users_own_input_stops_a_watched_run() {
        let esc = Event::Key { escape: true };
        let other = Event::Key { escape: false };
        // (event, injected, watching, asking, stops)
        for (event, injected, watching, asking, expected) in [
            (Event::Mouse, false, true, false, true),
            (Event::Mouse, true, true, false, false),
            (Event::Mouse, false, false, false, false),
            (Event::Mouse, false, true, true, false),
            (esc, false, true, false, true),
            (esc, false, true, true, true),
            (esc, true, true, false, false),
            (esc, false, false, false, false),
            (other, false, true, false, false),
        ] {
            assert_eq!(stop_rule(event, injected, watching, asking), expected);
        }
    }
}
