//! While a run lasts: a calm glow in Nyx's accent along the edges of the primary monitor, with
//! the current step on a small label when nyxfall runs on its own (Nyx shows it in the island
//! instead), and a ring where it clicks, scrolls or points. Both are left out of screenshots and
//! let clicks through. The user stops the run with Esc; the user's own mouse or any other key
//! pauses it, and it goes on once both have been left alone.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc;

use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    CreateSolidBrush, DIB_RGB_COLORS, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FillRect, GetDC, HDC, HFONT, ReleaseDC,
    SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_ESCAPE, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HHOOK,
    HWND_TOPMOST, IDYES, KBDLLHOOKSTRUCT, KillTimer, LLKHF_INJECTED, LLMHF_INJECTED, MB_DEFBUTTON2,
    MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MSG, MSLLHOOKSTRUCT, MessageBoxW,
    PostMessageW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SetTimer, SetWindowDisplayAffinity, SetWindowPos,
    SetWindowsHookExW, ShowWindow, ULW_ALPHA, UnhookWindowsHookEx, UpdateLayeredWindow,
    WDA_EXCLUDEFROMCAPTURE, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN, WM_SYSKEYDOWN,
    WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{HSTRING, w};

const SHOW: u32 = WM_APP + 1;
const HIDE: u32 = WM_APP + 2;
const REDRAW: u32 = WM_APP + 3;
const REMARK: u32 = WM_APP + 4;
/// Nyx's accent, #3B82F6.
pub const ACCENT: [u8; 3] = [0x3B, 0x82, 0xF6];
/// The glow while the user has the screen.
const AMBER: [u8; 3] = [0xF5, 0x9E, 0x0B];
/// The glow's strongest opacity, at the very edge, out of 255.
const GLOW_ALPHA: f32 = 120.0;
/// The mouse is the user's for this long after an approval, so reaching back does not pause.
const GRACE_MS: u64 = 1500;
/// A paused run goes on this long after the user's last input.
const RESUME_MS: u64 = 2000;
/// The ring's radius and half the side of the square it is drawn in.
const RING: i32 = 28;
const RING_BOX: i32 = 32;
/// The height of a line of text and its dark box.
const LABEL: i32 = 36;
/// A mark fades out over this long; one that points something out is gone after the second.
const FADE_MS: u64 = 400;
const POINT_MS: u64 = 4000;
/// Longer than any question waits for its answer.
const ASK_MS: u64 = 90_000;
const FADE_TICK_MS: u64 = 40;

static STOP: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);
/// The mouse and the keyboard are the user's while an approval asks for them.
static ASKING: AtomicBool = AtomicBool::new(false);
/// Until this tick count they do not pause the run either.
static QUIET_UNTIL: AtomicU64 = AtomicU64::new(0);
/// The tick count of the user's last own input while the run is paused; 0 while it is not.
static TOUCHED: AtomicU64 = AtomicU64::new(0);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static TEXT: Mutex<String> = Mutex::new(String::new());
/// The small window of the ring, apart from the glow's so that a fade redraws little on the thread
/// the user's input passes through.
static MARK_WINDOW: AtomicIsize = AtomicIsize::new(0);
static MARK: Mutex<Option<Mark>> = Mutex::new(None);

/// A ring around a point of the screen, with a line of text unless it is empty.
#[derive(Clone)]
struct Mark {
    at: (i32, i32),
    text: String,
    /// The tick count it came at, and how long it stays before it fades.
    since: u64,
    stays: u64,
}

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

    /// Rings the point of a click or a scroll while the cursor goes there; then it fades.
    pub fn ring(&self, x: i32, y: i32) {
        mark(x, y, "", crate::guard::GLIDE.as_millis() as u64);
    }

    /// Rings what a question is about until [`Overlay::unmark`].
    pub fn ask_about(&self, x: i32, y: i32) {
        mark(x, y, "", ASK_MS);
    }

    pub fn unmark(&self) {
        set_mark(None);
    }

    /// Points something out to the user, with `text` unless it is empty.
    pub fn point(&self, x: i32, y: i32, text: &str) {
        mark(x, y, text, POINT_MS - FADE_MS);
    }

    /// Whether the user stopped the run.
    pub fn stopped(&self) -> bool {
        STOP.load(Ordering::SeqCst)
    }

    /// Waits until the user's stop is listened for, for a step that comes right after
    /// [`Overlay::begin`]; false when it is not.
    pub fn watched(&self) -> bool {
        for _ in 0..50 {
            if WATCHING.load(Ordering::SeqCst) {
                return !self.stopped();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    /// Whether the user has the screen. It stays so until [`Overlay::resume`], so no touch between
    /// two looks is missed.
    pub fn paused(&self) -> bool {
        TOUCHED.load(Ordering::SeqCst) != 0
    }

    /// Whether no input may be sent now.
    pub fn halted(&self) -> bool {
        self.stopped() || self.paused()
    }

    /// Ends a pause once the user has left the mouse and the keyboard alone for a while; true when
    /// the run is not paused any more.
    pub fn resume(&self) -> bool {
        let last = TOUCHED.load(Ordering::SeqCst);
        if last == 0 {
            return true;
        }
        // A touch that comes just now keeps the pause: only the one seen here is cleared.
        if !resumes(tick().saturating_sub(last), held())
            || TOUCHED
                .compare_exchange(last, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return false;
        }
        post(self.0, REDRAW);
        true
    }

    /// Runs `wait` while the user answers a question: the mouse and the keys do not pause the run
    /// meanwhile nor right after, Esc still stops it.
    pub fn asking<T>(&self, wait: impl FnOnce() -> T) -> T {
        ASKING.store(true, Ordering::SeqCst);
        let answer = wait();
        QUIET_UNTIL.store(tick() + GRACE_MS, Ordering::SeqCst);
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

/// Whether the user holds a mouse button now, which a moved cursor would drag with.
pub fn held() -> bool {
    // SAFETY: plain query.
    let down = |button: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(button.0)) } < 0;
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].into_iter().any(down)
}

/// Whether a pause is over: nothing touched for a while, and no button held still meanwhile.
fn resumes(quiet: u64, held: bool) -> bool {
    quiet >= RESUME_MS && !held
}

/// Clears an earlier stop or pause and what was pointed at, for a new goal; called as the goal is
/// taken.
pub fn arm() {
    set_mark(None);
    STOP.store(false, Ordering::SeqCst);
    TOUCHED.store(0, Ordering::SeqCst);
}

/// Stops the run from any thread, as Esc does.
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
    post(HWND(WINDOW.load(Ordering::SeqCst) as _), HIDE);
}

/// Milliseconds since Windows started.
fn tick() -> u64 {
    // SAFETY: plain query.
    unsafe { GetTickCount64() }
}

fn mark(x: i32, y: i32, text: &str, stays: u64) {
    set_mark(Some(Mark {
        at: (x, y),
        text: text.to_owned(),
        since: tick(),
        stays,
    }));
}

fn set_mark(mark: Option<Mark>) {
    if let Ok(mut m) = MARK.lock() {
        *m = mark;
    }
    post(HWND(MARK_WINDOW.load(Ordering::SeqCst) as _), REMARK);
}

fn post(hwnd: HWND, message: u32) {
    // SAFETY: a stale handle only fails; nothing points into this thread.
    let _ = unsafe { PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0)) };
}

/// Makes the glow's window and the ring's; the first is returned.
fn create() -> Result<HWND, String> {
    let (w, h) = crate::screen::primary_size();
    let instance = register()?;
    let glow = window(instance, w as i32, h as i32)?;
    let ring = window(instance, 1, 1)?;
    MARK_WINDOW.store(ring.0 as isize, Ordering::SeqCst);
    Ok(glow)
}

/// Registers the class of [`window`] for the calling thread, which pumps its windows' messages.
pub fn register() -> Result<HINSTANCE, String> {
    // SAFETY: a class with this module's own procedure.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("NyxfallOverlay"),
            ..Default::default()
        };
        RegisterClassW(&class);
        Ok(instance.into())
    }
}

/// A hidden window that clicks pass through and that no screenshot shows.
pub fn window(instance: HINSTANCE, w: i32, h: i32) -> Result<HWND, String> {
    // SAFETY: made on the overlay thread from its registered class.
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("NyxfallOverlay"),
            w!("Nyxfall"),
            WS_POPUP,
            0,
            0,
            w,
            h,
            None,
            None,
            Some(instance),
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
                    if hooks.is_some() {
                        WATCHING.store(true, Ordering::SeqCst);
                        paint(msg.hwnd);
                        let _ = ShowWindow(msg.hwnd, SW_SHOWNOACTIVATE);
                    }
                }
                HIDE => {
                    WATCHING.store(false, Ordering::SeqCst);
                    if let Some((m, k)) = hooks.take() {
                        let _ = UnhookWindowsHookEx(m);
                        let _ = UnhookWindowsHookEx(k);
                    }
                    let _ = ShowWindow(msg.hwnd, SW_HIDE);
                    draw_mark();
                }
                REMARK | WM_TIMER => draw_mark(),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reaction {
    Ignore,
    Pause,
    Stop,
}

/// Does what an input event means for the run. Runs on the overlay thread, in its hooks.
fn react(event: Event, injected: bool) {
    let quiet = tick() < QUIET_UNTIL.load(Ordering::SeqCst);
    let asking = ASKING.load(Ordering::SeqCst) || quiet;
    match rule(event, injected, WATCHING.load(Ordering::SeqCst), asking) {
        Reaction::Ignore => {}
        Reaction::Stop => stop_now(),
        Reaction::Pause => {
            // The glow changes once, not with every movement.
            if TOUCHED.swap(tick(), Ordering::SeqCst) == 0 {
                post(HWND(WINDOW.load(Ordering::SeqCst) as _), REDRAW);
            }
        }
    }
}

/// What an input event does to the run: only the user's own (not injected) input while a run is
/// watched counts; Esc always stops it, the rest pauses it except while an approval needs it.
fn rule(event: Event, injected: bool, watching: bool, asking: bool) -> Reaction {
    match event {
        _ if !watching || injected => Reaction::Ignore,
        Event::Key { escape: true } => Reaction::Stop,
        _ if asking => Reaction::Ignore,
        _ => Reaction::Pause,
    }
}

fn stop_now() {
    STOP.store(true, Ordering::SeqCst);
    // The glow goes at once, so the user sees the stop before the step in flight returns.
    let hwnd = HWND(WINDOW.load(Ordering::SeqCst) as _);
    // SAFETY: called on the overlay thread from its hooks.
    let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
    // No lock here: Windows drops a hook that waits. A stopped run draws no mark.
    post(HWND(MARK_WINDOW.load(Ordering::SeqCst) as _), REMARK);
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for WH_MOUSE_LL, lparam points to this struct.
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        react(Event::Mouse, info.flags & LLMHF_INJECTED != 0);
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        // SAFETY: for WH_KEYBOARD_LL, lparam points to this struct.
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let escape = info.vkCode == u32::from(VK_ESCAPE.0);
        react(Event::Key { escape }, (info.flags & LLKHF_INJECTED).0 != 0);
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

/// The premultiplied BGRA pixels of the glow in `color` over a `w` x `h` screen.
fn glow_pixels(w: u32, h: u32, color: [u8; 3]) -> Vec<u8> {
    let band = (w.min(h) / 48).max(8);
    let mut px = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        for x in 0..w {
            let d = x.min(y).min(w - 1 - x).min(h - 1 - y);
            let a = glow(d, band);
            if a > 0 {
                let i = ((y * w + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&tint(color, a));
            }
        }
    }
    px
}

/// An RGB colour at opacity `a` as a premultiplied BGRA pixel.
pub fn tint(color: [u8; 3], a: u8) -> [u8; 4] {
    let [r, g, b] = color.map(|c| (u16::from(c) * u16::from(a) / 255) as u8);
    [b, g, r, a]
}

/// The premultiplied BGRA pixels of a ring around `centre` in a `w` x `h` bitmap.
fn ring_pixels(w: i32, h: i32, centre: (i32, i32)) -> Vec<u8> {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let d = ((x - centre.0) as f32).hypot((y - centre.1) as f32);
            // A line about 4 px wide with soft sides.
            let cover = (2.5 - (d - RING as f32).abs()).clamp(0.0, 1.0);
            px.extend_from_slice(&tint(ACCENT, (cover * 255.0) as u8));
        }
    }
    px
}

/// The mark's opacity `age` ms after it came: full while it `stays`, then fading to nothing.
fn fade(age: u64, stays: u64) -> u8 {
    let gone = age.saturating_sub(stays).min(FADE_MS);
    (255 * (FADE_MS - gone) / FADE_MS) as u8
}

/// Where the mark's window goes, its size, and in it the ring's centre and the box of the text.
#[derive(Debug, PartialEq)]
struct Layout {
    at: (i32, i32),
    size: (i32, i32),
    centre: (i32, i32),
    label: RECT,
}

/// Lays a mark at `at` out on a `w` x `h` screen: the text of `chars` characters under the ring,
/// or over it at the bottom of the screen, and never beyond the sides.
fn layout(at: (i32, i32), chars: usize, w: i32, h: i32) -> Layout {
    let (text_w, text_h) = if chars == 0 {
        (0, 0)
    } else {
        // Wide enough for the label's font; a longer line ends in dots.
        ((chars as i32 * 10 + 32).min(w), LABEL)
    };
    let size = (text_w.max(2 * RING_BOX), 2 * RING_BOX + text_h);
    let over = at.1 + RING_BOX + text_h > h;
    let left = (at.0 - size.0 / 2).clamp(0, (w - size.0).max(0));
    let top = at.1 - RING_BOX - if over { text_h } else { 0 };
    let text = ((size.0 - text_w) / 2, if over { 0 } else { 2 * RING_BOX });
    Layout {
        at: (left, top),
        size,
        centre: (at.0 - left, at.1 - top),
        label: RECT {
            left: text.0,
            top: text.1,
            right: text.0 + text_w,
            bottom: text.1 + text_h,
        },
    }
}

/// Draws the mark as it looks now and comes back until it has faded; hides it once it is gone or
/// the run was stopped. The run's own end leaves it, as pointing ends the run. Runs on the overlay
/// thread.
fn draw_mark() {
    let hwnd = HWND(MARK_WINDOW.load(Ordering::SeqCst) as _);
    let mark = MARK.lock().ok().and_then(|m| m.clone());
    let shown = mark
        .filter(|_| !STOP.load(Ordering::SeqCst))
        .map(|m| {
            let age = tick().saturating_sub(m.since);
            (fade(age, m.stays), age, m)
        })
        .filter(|(alpha, ..)| *alpha > 0);
    let Some((alpha, age, mark)) = shown else {
        // SAFETY: this thread's own window and timer; ending no timer only fails.
        unsafe {
            let _ = KillTimer(Some(hwnd), 1);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        return;
    };
    let (w, h) = crate::screen::primary_size();
    let laid = layout(mark.at, mark.text.chars().count(), w as i32, h as i32);
    let pixels = ring_pixels(laid.size.0, laid.size.1, laid.centre);
    let tag = (!mark.text.is_empty()).then(|| Tag::line(laid.label, &mark.text));
    upload(hwnd, laid.at, laid.size, &pixels, tag.as_slice(), alpha);
    let next = mark.stays.saturating_sub(age).max(FADE_TICK_MS);
    // SAFETY: this thread's own window; a timer set again only starts over.
    unsafe {
        // On top of what came since, such as a menu.
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
        SetTimer(Some(hwnd), 1, next as u32, None);
    }
}

/// Draws the glow, and the label when there is text, into the layered window.
fn paint(hwnd: HWND) {
    let text = TEXT.lock().map(|t| t.clone()).unwrap_or_default();
    let (w, h) = crate::screen::primary_size();
    if w == 0 || h == 0 {
        return;
    }
    let (w, h) = (w as i32, h as i32);
    let paused = TOUCHED.load(Ordering::SeqCst) != 0;
    let pixels = glow_pixels(w as u32, h as u32, if paused { AMBER } else { ACCENT });
    // At the top centre, with the stop hint.
    let top = RECT {
        left: (w / 2 - 360).max(0),
        top: 14,
        right: (w / 2 + 360).min(w),
        bottom: 14 + LABEL,
    };
    let text = (!text.is_empty()).then(|| format!("{text}  ·  Esc ile durdur"));
    let tag = text.map(|text| Tag::line(top, &text));
    upload(hwnd, (0, 0), (w, h), &pixels, tag.as_slice(), 255);
}

/// A line of text in an opaque box of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub rect: RECT,
    pub text: String,
    /// The height of the text and the room left and right of it, in pixels.
    pub font: i32,
    pub inset: i32,
    pub fill: [u8; 3],
}

impl Tag {
    /// The dark box of a line for the user.
    fn line(rect: RECT, text: &str) -> Self {
        Self {
            rect,
            text: text.to_owned(),
            font: 20,
            inset: 16,
            fill: [0x12, 0x14, 0x18],
        }
    }
}

/// Shows premultiplied BGRA `pixels`, with `tags` on them, in the layered window `hwnd` at `at`.
pub fn upload(
    hwnd: HWND,
    at: (i32, i32),
    size: (i32, i32),
    pixels: &[u8],
    tags: &[Tag],
    alpha: u8,
) {
    let (w, h) = size;
    // SAFETY: every GDI object made here is released; the DIB holds `w * h` 32-bit pixels.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let info = crate::screen::bitmap_info(w, h);
        let mut bits = std::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(memory);
            ReleaseDC(None, screen);
            return;
        };
        let dib = std::slice::from_raw_parts_mut(bits.cast::<u8>(), pixels.len());
        dib.copy_from_slice(pixels);
        let old = SelectObject(memory, bitmap.into());
        for tag in tags {
            label(memory, dib, w, tag);
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            Some(screen),
            Some(&POINT { x: at.0, y: at.1 }),
            Some(&SIZE { cx: w, cy: h }),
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

/// Draws `tag`.
///
/// # Safety
/// `dc` has the DIB of `dib` selected, `w` pixels wide.
unsafe fn label(dc: HDC, dib: &mut [u8], w: i32, tag: &Tag) {
    let rect = tag.rect;
    let [r, g, b] = tag.fill.map(u32::from);
    // SAFETY: as the caller promises; the brush and font are deleted here.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(b << 16 | g << 8 | r));
        FillRect(dc, &rect, brush);
        let _ = DeleteObject(brush.into());
        let font: HFONT = CreateFontW(
            tag.font,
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
        let mut wide: Vec<u16> = tag.text.encode_utf16().collect();
        let mut inner = RECT {
            left: rect.left + tag.inset,
            right: rect.right - tag.inset,
            ..rect
        };
        DrawTextW(
            dc,
            &mut wide,
            &mut inner,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
    }
    // GDI leaves alpha at zero where it draws; the label is opaque.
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
    fn a_pause_is_over_once_the_mouse_is_let_go_and_all_is_quiet() {
        for (quiet, held, over) in [
            (0, false, false),
            (RESUME_MS - 1, false, false),
            (RESUME_MS, false, true),
            (RESUME_MS, true, false),
            (60 * RESUME_MS, true, false),
        ] {
            assert_eq!(resumes(quiet, held), over, "{quiet} ms, held: {held}");
        }
    }

    #[test]
    fn only_the_users_own_input_pauses_or_stops_a_watched_run() {
        use Reaction::{Ignore, Pause, Stop};
        let mouse = Event::Mouse;
        let esc = Event::Key { escape: true };
        let other = Event::Key { escape: false };
        // (event, injected, watching, asking, what it does)
        for (event, injected, watching, asking, expected) in [
            (mouse, false, true, false, Pause),
            (other, false, true, false, Pause),
            (esc, false, true, false, Stop),
            // An approval, or the moment after it, needs the mouse and the keys; Esc still stops.
            (mouse, false, true, true, Ignore),
            (other, false, true, true, Ignore),
            (esc, false, true, true, Stop),
        ] {
            assert_eq!(rule(event, injected, watching, asking), expected);
        }
        for event in [mouse, esc, other] {
            for asking in [false, true] {
                for watching in [false, true] {
                    assert_eq!(rule(event, true, watching, asking), Ignore, "injected");
                }
                assert_eq!(rule(event, false, false, asking), Ignore, "not watched");
            }
        }
    }

    #[test]
    fn a_stop_from_the_hook_waits_for_no_lock() {
        let held = MARK.lock().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            stop_now();
            let _ = tx.send(());
        });
        let returned = rx.recv_timeout(std::time::Duration::from_secs(5));
        drop(held);
        STOP.store(false, Ordering::SeqCst);
        assert!(returned.is_ok());
    }

    #[test]
    fn the_glow_fades_in_from_the_edges() {
        assert_eq!(glow(0, 20), GLOW_ALPHA as u8);
        assert!(glow(5, 20) > glow(10, 20));
        assert_eq!(glow(20, 20), 0);
        assert_eq!(glow(3, 0), 0);
        let px = glow_pixels(200, 100, AMBER);
        let alpha = |x: usize, y: usize| px[(y * 200 + x) * 4 + 3];
        assert_eq!(alpha(100, 50), 0, "the middle stays clear");
        assert!(alpha(0, 50) > 0 && alpha(199, 50) > 0 && alpha(100, 0) > 0);
        assert!(premultiplied(&px));
        assert_eq!(tint(AMBER, 255), [0x0B, 0x9E, 0xF5, 255], "BGRA");
    }

    /// No channel above its alpha.
    fn premultiplied(px: &[u8]) -> bool {
        px.chunks(4)
            .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3])
    }

    #[test]
    fn the_ring_is_hollow_and_stays_in_its_box() {
        let side = 2 * RING_BOX;
        let px = ring_pixels(side, side, (RING_BOX, RING_BOX));
        assert_eq!(px.len() as i32, side * side * 4);
        let alpha = |x: i32, y: i32| px[((y * side + x) * 4 + 3) as usize];
        assert_eq!(alpha(RING_BOX, RING_BOX), 0, "what it rings stays clear");
        assert_eq!(alpha(RING_BOX + RING, RING_BOX), 255);
        assert_eq!(alpha(RING_BOX, RING_BOX - RING), 255);
        for i in 0..side {
            assert_eq!((alpha(i, 0), alpha(0, i)), (0, 0), "not cut at the edge");
        }
        assert!(premultiplied(&px));
    }

    #[test]
    fn a_mark_stays_and_then_fades_to_nothing() {
        assert_eq!((fade(0, 160), fade(160, 160)), (255, 255));
        assert!(fade(260, 160) > fade(400, 160));
        assert_eq!(fade(160 + FADE_MS, 160), 0);
        assert_eq!(fade(u64::MAX, 160), 0);
        assert_eq!(fade(POINT_MS, POINT_MS - FADE_MS), 0);
    }

    #[test]
    fn a_mark_is_laid_out_on_the_screen() {
        let (w, h) = (1920, 1080);
        let plain = layout((500, 400), 0, w, h);
        assert_eq!((plain.at, plain.size), ((468, 368), (64, 64)));
        assert_eq!(plain.centre, (32, 32));
        for (x, y) in [
            (0, 0),
            (500, 400),
            (1919, 1079),
            (0, 1079),
            (1919, 0),
            (960, 1040),
        ] {
            for chars in [0, 5, 60, 500] {
                let laid = layout((x, y), chars, w, h);
                assert_eq!(
                    (laid.at.0 + laid.centre.0, laid.at.1 + laid.centre.1),
                    (x, y),
                    "the ring is on the point"
                );
                let label = laid.label;
                let (left, right) = (laid.at.0 + label.left, laid.at.0 + label.right);
                assert!(left >= 0 && right <= w, "{x},{y} {chars}");
                if chars > 0 {
                    let (top, bottom) = (laid.at.1 + label.top, laid.at.1 + label.bottom);
                    assert!(top >= 0 && bottom <= h, "{x},{y} {chars}");
                    assert!(bottom <= y - RING || top >= y + RING, "beside the ring");
                }
                assert!(label.right <= laid.size.0 && label.bottom <= laid.size.1);
            }
        }
    }
}
