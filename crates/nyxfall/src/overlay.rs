//! While a run lasts: a calm glow in Nyx's accent along the edges of the primary monitor, with
//! the current step on a small label when nyxfall runs on its own (Nyx shows it in the island
//! instead). It is left out of screenshots and lets clicks through. The user stops the run with
//! Esc or any real mouse movement.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    CreateSolidBrush, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER,
    DeleteDC, DeleteObject, DrawTextW, FillRect, GetDC, HFONT, ReleaseDC, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HHOOK, IDYES,
    KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MB_DEFBUTTON2, MB_ICONQUESTION,
    MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MSG, MSLLHOOKSTRUCT, MessageBoxW, PostMessageW,
    RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SetWindowDisplayAffinity, SetWindowsHookExW,
    ShowWindow, ULW_ALPHA, UnhookWindowsHookEx, UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN, WM_SYSKEYDOWN, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{HSTRING, w};

const SHOW: u32 = WM_APP + 1;
const HIDE: u32 = WM_APP + 2;
const REDRAW: u32 = WM_APP + 3;
/// Nyx's accent, #3B82F6.
const ACCENT: [u8; 3] = [0x3B, 0x82, 0xF6];
/// The glow's strongest opacity, at the very edge, out of 255.
const GLOW_ALPHA: f32 = 120.0;
/// The mouse is the user's for this long after an approval, so reaching back does not stop.
const GRACE_MS: u64 = 1500;

static STOP: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);
/// Mouse movement is the user's while an approval asks for it.
static ASKING: AtomicBool = AtomicBool::new(false);
/// Until this tick count the mouse does not stop the run either.
static QUIET_UNTIL: AtomicU64 = AtomicU64::new(0);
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

    /// Shows the glow, with `text` on a label unless it is empty, and starts listening for the
    /// user's stop.
    /// The stop flag is not reset here: [`arm`] does that when a goal is taken, so a stop that
    /// comes in between is kept.
    pub fn begin(&self, text: &str) {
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

    /// Runs `wait` while the user answers a question: the mouse does not stop the run meanwhile
    /// nor right after, Esc still does.
    pub fn asking<T>(&self, wait: impl FnOnce() -> T) -> T {
        ASKING.store(true, Ordering::SeqCst);
        let answer = wait();
        // SAFETY: plain query.
        QUIET_UNTIL.store(unsafe { GetTickCount64() } + GRACE_MS, Ordering::SeqCst);
        ASKING.store(false, Ordering::SeqCst);
        answer
    }

    /// Asks with a message box, for a run started from a terminal.
    pub fn approve(&self, question: &str) -> bool {
        // SAFETY: plain modal dialog with owned strings.
        let answer = self.asking(|| unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(question),
                w!("Nyxfall onay"),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_TOPMOST | MB_SETFOREGROUND,
            )
        });
        answer == IDYES && !self.stopped()
    }
}

/// Clears an earlier stop for a new goal; called as the goal is taken.
pub fn arm() {
    STOP.store(false, Ordering::SeqCst);
}

/// Stops the run from any thread, as Esc does.
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
    post(HWND(WINDOW.load(Ordering::SeqCst) as _), HIDE);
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
        // The model must see the screen, not the glow drawn over it.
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
                    paint(msg.hwnd);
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
                REDRAW if WATCHING.load(Ordering::SeqCst) => paint(msg.hwnd),
                REDRAW => {}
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
    // SAFETY: plain query.
    let quiet = unsafe { GetTickCount64() } < QUIET_UNTIL.load(Ordering::SeqCst);
    stop_rule(
        event,
        injected,
        WATCHING.load(Ordering::SeqCst),
        ASKING.load(Ordering::SeqCst) || quiet,
    )
}

/// Whether an input event stops the run: only the user's own (not injected) input while a run
/// is watched; Esc always, the mouse except while an approval needs it.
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
    // The glow goes at once, so the user sees the stop before the step in flight returns.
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
    // SAFETY: default handling; the layered window draws through UpdateLayeredWindow.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// The glow's opacity `d` pixels in from the nearest edge of a band `band` pixels wide: strongest
/// at the edge, fading out smoothly.
fn glow(d: u32, band: u32) -> u8 {
    if d >= band || band == 0 {
        return 0;
    }
    let t = 1.0 - d as f32 / band as f32;
    (GLOW_ALPHA * t * t) as u8
}

/// The premultiplied BGRA pixels of the glow over a `w` x `h` screen.
fn glow_pixels(w: u32, h: u32) -> Vec<u8> {
    let band = (w.min(h) / 48).max(8);
    let mut px = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        for x in 0..w {
            let d = x.min(y).min(w - 1 - x).min(h - 1 - y);
            let a = glow(d, band);
            if a == 0 {
                continue;
            }
            let i = ((y * w + x) * 4) as usize;
            let pre = |c: u8| (u16::from(c) * u16::from(a) / 255) as u8;
            px[i] = pre(ACCENT[2]);
            px[i + 1] = pre(ACCENT[1]);
            px[i + 2] = pre(ACCENT[0]);
            px[i + 3] = a;
        }
    }
    px
}

/// Draws the glow, and the label when there is text, into the layered window.
fn paint(hwnd: HWND) {
    let text = TEXT.lock().map(|t| t.clone()).unwrap_or_default();
    let (w, h) = crate::screen::primary_size();
    if w == 0 || h == 0 {
        return;
    }
    let pixels = glow_pixels(w, h);
    // SAFETY: every GDI object made here is released; the DIB holds `w * h` 32-bit pixels.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let info = crate::screen::bitmap_info(w as i32, h as i32);
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
            return;
        };
        let dib = std::slice::from_raw_parts_mut(bits.cast::<u8>(), pixels.len());
        dib.copy_from_slice(&pixels);
        let old = SelectObject(memory, bitmap.into());
        if !text.is_empty() {
            label(memory, dib, w as i32, &text);
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            Some(screen),
            Some(&POINT { x: 0, y: 0 }),
            Some(&SIZE {
                cx: w as i32,
                cy: h as i32,
            }),
            Some(memory),
            Some(&POINT { x: 0, y: 0 }),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        SelectObject(memory, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
    }
}

/// A dark, opaque label at the top centre with the step and the stop hint.
///
/// # Safety
/// `dc` has the DIB of `dib` selected, `w` pixels wide.
unsafe fn label(dc: windows::Win32::Graphics::Gdi::HDC, dib: &mut [u8], w: i32, text: &str) {
    let mut rect = RECT {
        left: (w / 2 - 360).max(0),
        top: 14,
        right: (w / 2 + 360).min(w),
        bottom: 50,
    };
    // SAFETY: as the caller promises; the brush and font are deleted here.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(0x0018_1412));
        FillRect(dc, &rect, brush);
        let _ = DeleteObject(brush.into());
        let font: HFONT = CreateFontW(
            20,
            0,
            0,
            0,
            500,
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
        SetTextColor(dc, COLORREF(0x00F0_F0F0));
        let mut wide: Vec<u16> = format!("{text}  ·  Esc ile durdur")
            .encode_utf16()
            .collect();
        let mut inner = RECT {
            left: rect.left + 16,
            right: rect.right - 16,
            ..rect
        };
        DrawTextW(
            dc,
            &mut wide,
            &mut inner,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
    }
    // GDI leaves alpha at zero where it draws; the label is opaque.
    rect.right = rect.right.min(w);
    for y in rect.top..rect.bottom {
        for x in rect.left..rect.right {
            let i = ((y * w + x) * 4 + 3) as usize;
            if let Some(a) = dib.get_mut(i) {
                *a = 255;
            }
        }
    }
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

    #[test]
    fn the_glow_fades_in_from_the_edges() {
        assert_eq!(glow(0, 20), GLOW_ALPHA as u8);
        assert!(glow(5, 20) > glow(10, 20));
        assert_eq!(glow(20, 20), 0);
        assert_eq!(glow(3, 0), 0);
        let px = glow_pixels(200, 100);
        let alpha = |x: usize, y: usize| px[(y * 200 + x) * 4 + 3];
        assert_eq!(alpha(100, 50), 0, "the middle stays clear");
        assert!(alpha(0, 50) > 0 && alpha(199, 50) > 0 && alpha(100, 0) > 0);
        // Premultiplied: no channel above its alpha.
        assert!(
            px.chunks(4)
                .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3])
        );
    }
}
