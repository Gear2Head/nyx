//! The island's own window: a layered Win32 popup that Slint's software renderer paints into a
//! bitmap, shown with per-pixel alpha so the shape is exact and fully clear pixels let clicks
//! through. Only the part the shape covers is put on screen.

use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::{Rc, Weak},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use slint::{
    LogicalPosition, LogicalSize, PhysicalSize, PlatformError,
    platform::{
        PointerEventButton, Renderer, WindowAdapter, WindowEvent,
        software_renderer::{
            PremultipliedRgbaColor, RepaintBufferType, SoftwareRenderer, TargetPixel,
        },
    },
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::{
            Dwm::DwmFlush,
            Gdi::{
                AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
                CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
                HBITMAP, HDC, HGDIOBJ, SelectObject,
            },
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Accessibility::UiaRootObjectId,
            Input::KeyboardAndMouse::{
                MOD_ALT, MOD_NOREPEAT, MOD_WIN, RegisterHotKey, ReleaseCapture, SetCapture,
                TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, UnregisterHotKey, VK_ESCAPE,
                VK_RETURN, VK_SPACE, VK_TAB,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GWLP_USERDATA,
                GetCursorPos, GetWindowLongPtrW, IDC_ARROW, LoadCursorW, MA_NOACTIVATE,
                PostMessageW, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE,
                SetWindowDisplayAffinity, SetWindowLongPtrW, ShowWindow, ULW_ALPHA,
                UPDATELAYEREDWINDOWINFO, UpdateLayeredWindowIndirect, WDA_EXCLUDEFROMCAPTURE,
                WDA_NONE, WM_APP, WM_HOTKEY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONUP,
                WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP,
                WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    core::w,
};

use super::{
    access::{Access, Parts},
    glass::Picture,
};

/// The largest box the island ever shows, in DIP: the 840 × 204 panel with its details, its two
/// 12 shoulders and 20 of shadow on each side and 26 under it, so the 18 blur ends inside. The bitmap lives as long as the
/// music notch shows, so it holds nothing more.
pub const MAX_BOX: (f32, f32) = (904.0, 230.0);
/// Scales above this are not real monitors; they would only make the bitmap huge.
const MAX_SCALE: f32 = 4.0;

thread_local! {
    /// The island's windows stay out of screenshots while the screen agent looks at the screen.
    static UNSEEN: Cell<bool> = const { Cell::new(false) };
    /// The user keeps them out of screen capture for good.
    static HIDDEN: Cell<bool> = const { Cell::new(false) };
}

/// Keeps the windows out of screen capture for good, or no longer; they follow as for [`unseen`].
pub fn hide(on: bool) {
    HIDDEN.set(on);
}

/// Keeps every window made here out of screen capture while `on`, those made later too; each
/// existing one follows through [`Layered::follow_unseen`]. Answers whether it changed.
pub fn unseen(on: bool) -> bool {
    UNSEEN.replace(on) != on
}

pub fn is_unseen() -> bool {
    UNSEEN.get()
}

/// From Win32_UI_Controls, a whole feature for one number.
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_DISPLAYCHANGE: u32 = 0x007E;
const WM_DPICHANGED: u32 = 0x02E0;
const WM_APP_PAINT: u32 = WM_APP + 1;
const WM_APP_FRAME: u32 = WM_APP + 2;
/// The press ended without a release: the pointer leaves Slint, outside of its own calls.
const WM_APP_EXIT: u32 = WM_APP + 3;
/// What the island shows changed, so its screen reader text is made again.
const WM_APP_TELL: u32 = WM_APP + 4;
const WM_GETOBJECT: u32 = 0x003D;
const WM_CANCELMODE: u32 = 0x001F;
const WM_CAPTURECHANGED: u32 = 0x0215;
const HOTKEY_TOGGLE: i32 = 1;
const HOTKEY_ESCAPE: i32 = 2;
/// The keys of Kübra's approval sheet, which takes no focus: their ids are 3 onwards.
const SHEET_KEYS: [u16; 3] = [VK_TAB.0, VK_RETURN.0, VK_SPACE.0];
const HOTKEY_SHEET: i32 = 3;

/// What the window tells the island. Positions are in DIP from the bitmap's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Move {
        x: f32,
        y: f32,
    },
    /// A button went down; the island answers whether that was all of it.
    Press,
    Leave,
    /// A display frame while frames run; the island answers whether it still moves.
    Frame,
    Toggle,
    Escape,
    /// Tab, Enter or Space while Kübra's sheet holds them, by virtual key.
    Key(u16),
    /// Monitors, their order or their scale changed.
    Display,
    /// What the island shows changed since the screen reader was told.
    Tell,
    /// The wheel turned over the island, by raw delta, up positive; `control` with Ctrl held.
    Wheel {
        delta: i32,
        control: bool,
        x: f32,
        y: f32,
    },
    /// The middle button was clicked.
    Middle,
}

/// The bitmap's size in physical pixels, for a scale, never above [`MAX_BOX`] at [`MAX_SCALE`].
pub fn bitmap_size(scale: f32) -> (u32, u32) {
    pixels(scale, MAX_BOX)
}

/// A box of `dip` in physical pixels at a real monitor's scale.
pub fn pixels(scale: f32, dip: (f32, f32)) -> (u32, u32) {
    let scale = clamp_scale(scale);
    let side = |dip: f32| (dip * scale).ceil() as u32;
    (side(dip.0), side(dip.1))
}

fn clamp_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(1.0, MAX_SCALE)
    } else {
        1.0
    }
}

/// A premultiplied pixel in the order a 32-bit Windows bitmap keeps it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bgra {
    pub b: u8,
    pub g: u8,
    pub r: u8,
    pub a: u8,
}

impl TargetPixel for Bgra {
    fn blend(&mut self, c: PremultipliedRgbaColor) {
        let keep = u16::from(u8::MAX - c.alpha);
        let mix = |old: u8, new: u8| ((u16::from(old) * keep / 255) as u8).saturating_add(new);
        self.b = mix(self.b, c.blue);
        self.g = mix(self.g, c.green);
        self.r = mix(self.r, c.red);
        self.a = mix(self.a, c.alpha);
    }

    fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self { b, g, r, a: 255 }
    }

    fn background() -> Self {
        Self::default()
    }
}

/// A top-down 32-bit bitmap selected into its own memory DC.
struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    pixels: *mut Bgra,
    len: usize,
}

impl Dib {
    fn new(width: u32, height: u32) -> Result<Self, String> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: `info` and `bits` are live locals; every handle made here is freed in `drop`
        // or below on failure.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err("bellek çizim alanı yok".into());
            }
            let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                Ok(bitmap) if !bits.is_null() => bitmap,
                made => {
                    if let Ok(bitmap) = made {
                        let _ = DeleteObject(bitmap.into());
                    }
                    let _ = DeleteDC(dc);
                    return Err("resim belleği ayrılamadı".into());
                }
            };
            let old = SelectObject(dc, bitmap.into());
            Ok(Self {
                dc,
                bitmap,
                old,
                pixels: bits.cast(),
                len: width as usize * height as usize,
            })
        }
    }

    fn pixels(&mut self) -> &mut [Bgra] {
        // SAFETY: the section holds `len` 4-byte pixels and lives as long as `self`.
        unsafe { std::slice::from_raw_parts_mut(self.pixels, self.len) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: the handles were made in `new` and are freed once.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Wakes the island once per display frame while something moves, and sleeps otherwise.
struct Pump {
    shared: Arc<(Mutex<PumpState>, Condvar)>,
    /// A frame message is posted and not yet handled, so frames never pile up.
    pending: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct PumpState {
    run: bool,
    quit: bool,
}

impl Pump {
    fn start(hwnd: HWND) -> Result<Self, String> {
        let shared = Arc::new((Mutex::new(PumpState::default()), Condvar::new()));
        let pending = Arc::new(AtomicBool::new(false));
        let (state, flag) = (shared.clone(), pending.clone());
        let hwnd = hwnd.0 as isize;
        let thread = std::thread::Builder::new()
            .name("island-frames".into())
            .spawn(move || pump(&state, &flag, hwnd))
            .map_err(|e| format!("kare iş parçacığı başlamadı: {e}"))?;
        Ok(Self {
            shared,
            pending,
            thread: Some(thread),
        })
    }

    fn set(&self, run: bool) {
        let (state, wake) = &*self.shared;
        let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
        if state.run != run {
            state.run = run;
            wake.notify_one();
        }
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        let (state, wake) = &*self.shared;
        state.lock().unwrap_or_else(|e| e.into_inner()).quit = true;
        wake.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn pump(shared: &(Mutex<PumpState>, Condvar), pending: &AtomicBool, hwnd: isize) {
    /// A flush that returns sooner had nothing to wait for; this keeps it from spinning.
    const FLOOR: Duration = Duration::from_millis(4);
    let (state, wake) = shared;
    loop {
        {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            while !guard.run && !guard.quit {
                guard = wake.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
            if guard.quit {
                return;
            }
        }
        let started = Instant::now();
        // SAFETY: no arguments. Without composition it fails, and the floor paces the loop.
        let _ = unsafe { DwmFlush() };
        if let Some(rest) = FLOOR.checked_sub(started.elapsed()) {
            std::thread::sleep(rest);
        }
        if !pending.swap(true, Ordering::AcqRel) {
            // SAFETY: posting to a window that is gone only fails.
            let posted = unsafe {
                PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    WM_APP_FRAME,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
            if posted.is_err() {
                pending.store(false, Ordering::Release);
            }
        }
    }
}

pub struct Layered {
    window: slint::Window,
    renderer: SoftwareRenderer,
    hwnd: HWND,
    /// The box for the window procedure, freed after the window.
    this: *mut Weak<Layered>,
    events: fn(Event) -> bool,
    scale: f32,
    size: (u32, u32),
    /// Screen position of the bitmap's top-left corner.
    origin: Cell<(i32, i32)>,
    dib: RefCell<Option<Dib>>,
    /// What shines through the surface, whether it is new, and the bitmap with both.
    glass: RefCell<Option<Picture>>,
    glass_new: Cell<bool>,
    lit: RefCell<Option<Dib>>,
    /// Screen capture leaves this window out, as the glass would see itself.
    kept_out: Cell<bool>,
    /// The part of the bitmap on screen, in physical pixels: x, y, width, height.
    shown: Cell<Option<(i32, i32, i32, i32)>>,
    wanted: Cell<(i32, i32, i32, i32)>,
    paint_posted: Cell<bool>,
    ticked: Cell<bool>,
    covered: Cell<bool>,
    tracking: Cell<bool>,
    /// The window holds the pointer for a press, so a drag goes on outside it.
    captured: Cell<bool>,
    toggle_key: bool,
    escape_key: Cell<bool>,
    sheet_keys: Cell<bool>,
    /// What a screen reader gets; the desktop mate's window has none.
    access: OnceCell<Access>,
    tell_posted: Cell<bool>,
    pump: Pump,
}

impl Layered {
    /// Makes the hidden window at `origin` for a monitor of `scale`; `events` hears the pointer,
    /// the keys and the frames.
    pub fn new(
        scale: f32,
        origin: (i32, i32),
        events: fn(Event) -> bool,
    ) -> Result<Rc<Self>, String> {
        let island = Self::make(scale, origin, MAX_BOX, true, events)?;
        island.readable();
        Ok(island)
    }

    fn readable(&self) {
        self.access.get_or_init(|| Access::new(self.hwnd));
    }

    /// Asks for one [`Event::Tell`] once the running change is through.
    pub fn changed(&self) {
        if self.access.get().is_none() || self.tell_posted.replace(true) {
            return;
        }
        // SAFETY: posting to this thread's own window.
        let posted = unsafe { PostMessageW(Some(self.hwnd), WM_APP_TELL, WPARAM(0), LPARAM(0)) };
        if posted.is_err() {
            self.tell_posted.set(false);
        }
    }

    /// Has the pill's line told again: her voice did not say it after all.
    pub fn retell(&self) {
        if let Some(access) = self.access.get() {
            access.forget_line();
            self.changed();
        }
    }

    /// Hands the screen reader what the island shows; `aloud` is what Nyx's voice says.
    pub fn tell(&self, parts: &Parts, aloud: &str) {
        if let Some(access) = self.access.get() {
            access.tell(parts, aloud);
        }
    }

    /// The desktop mate's window: `dip` large and without the island's keys.
    pub fn mate(
        scale: f32,
        origin: (i32, i32),
        dip: (f32, f32),
        events: fn(Event) -> bool,
    ) -> Result<Rc<Self>, String> {
        Self::make(scale, origin, dip, false, events)
    }

    fn make(
        scale: f32,
        origin: (i32, i32),
        dip: (f32, f32),
        keys: bool,
        events: fn(Event) -> bool,
    ) -> Result<Rc<Self>, String> {
        let scale = clamp_scale(scale);
        let size = pixels(scale, dip);
        let hwnd = create_window()?;
        let pump = match Pump::start(hwnd) {
            Ok(pump) => pump,
            Err(e) => {
                // SAFETY: the window was made above, on this thread.
                let _ = unsafe { DestroyWindow(hwnd) };
                return Err(e);
            }
        };
        // SAFETY: the window belongs to this thread; a hotkey that is taken only fails.
        let toggle_key = keys
            && unsafe {
                RegisterHotKey(
                    Some(hwnd),
                    HOTKEY_TOGGLE,
                    MOD_WIN | MOD_ALT | MOD_NOREPEAT,
                    u32::from(b'I'),
                )
            }
            .is_ok();
        let layered = Rc::new_cyclic(|weak: &Weak<Self>| Self {
            window: slint::Window::new(weak.clone() as Weak<dyn WindowAdapter>),
            renderer: SoftwareRenderer::new_with_repaint_buffer_type(
                RepaintBufferType::ReusedBuffer,
            ),
            hwnd,
            this: Box::into_raw(Box::new(weak.clone())),
            events,
            scale,
            size,
            origin: Cell::new(origin),
            dib: RefCell::new(None),
            glass: RefCell::new(None),
            glass_new: Cell::new(false),
            lit: RefCell::new(None),
            kept_out: Cell::new(false),
            shown: Cell::new(None),
            wanted: Cell::new((0, 0, 0, 0)),
            paint_posted: Cell::new(false),
            ticked: Cell::new(false),
            covered: Cell::new(true),
            tracking: Cell::new(false),
            captured: Cell::new(false),
            toggle_key,
            escape_key: Cell::new(false),
            sheet_keys: Cell::new(false),
            access: OnceCell::new(),
            tell_posted: Cell::new(false),
            pump,
        });
        // SAFETY: the box lives until `drop` clears this slot before destroying the window.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, layered.this as isize) };
        layered
            .window
            .dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
            });
        layered.window.dispatch_event(WindowEvent::Resized {
            size: LogicalSize::new(size.0 as f32 / scale, size.1 as f32 / scale),
        });
        if UNSEEN.get() || HIDDEN.get() {
            layered.follow_unseen();
        }
        Ok(layered)
    }

    /// Keeps this window out of screen capture for the glass; answers whether Windows does.
    pub fn keep_out(&self, on: bool) -> bool {
        self.kept_out.set(on);
        let followed = self.follow_unseen();
        self.kept_out.set(on && followed);
        followed
    }

    /// Whether [`keep_out`](Self::keep_out) holds.
    pub fn keeps_out(&self) -> bool {
        self.kept_out.get()
    }

    /// Lays `picture` under the surface, or takes it away.
    pub fn glass(&self, picture: Option<Picture>) {
        if picture.is_none() {
            self.lit.replace(None);
        }
        if self.glass.replace(picture).is_some() || self.glass.borrow().is_some() {
            self.glass_new.set(true);
            self.request_redraw();
        }
    }

    /// Leaves screen capture out or lets it in again, as [`unseen`] and [`hide`] say; answers
    /// whether Windows did. Unseen, the window also lets clicks through, so the agent's clicks
    /// reach the app it saw there; only an approval sheet, which holds its keys, stays clickable.
    pub fn follow_unseen(&self) -> bool {
        let unseen = UNSEEN.get();
        let affinity = if unseen || HIDDEN.get() || self.kept_out.get() {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        let through = unseen && !self.sheet_keys.get();
        // SAFETY: the window belongs to this thread. Windows before 10 2004 refuse the affinity;
        // the agent's screenshots then show the island, as they did before.
        unsafe {
            let followed = SetWindowDisplayAffinity(self.hwnd, affinity).is_ok();
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let flag = WS_EX_TRANSPARENT.0 as isize;
            let next = if through { style | flag } else { style & !flag };
            if next != style {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, next);
            }
            followed
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Whether Win+Alt+I was free to take.
    pub fn has_toggle_key(&self) -> bool {
        self.toggle_key
    }

    /// Takes Esc while the panel is open, and gives it back to the other apps when it closes.
    pub fn take_escape(&self, take: bool) {
        if self.escape_key.get() == take {
            return;
        }
        // SAFETY: the window belongs to this thread; a key that is taken only fails.
        let done = unsafe {
            if take {
                RegisterHotKey(
                    Some(self.hwnd),
                    HOTKEY_ESCAPE,
                    MOD_NOREPEAT,
                    u32::from(VK_ESCAPE.0),
                )
            } else {
                UnregisterHotKey(Some(self.hwnd), HOTKEY_ESCAPE)
            }
        };
        if done.is_ok() {
            self.escape_key.set(take);
        }
    }

    /// Takes Tab, Enter and Space while Kübra's sheet shows, and gives them back after. Answers
    /// whether all of them could be taken; a key another app holds stays with it.
    pub fn take_sheet_keys(&self, take: bool) -> bool {
        if self.sheet_keys.replace(take) == take {
            return true;
        }
        let mut all = true;
        for (id, key) in (HOTKEY_SHEET..).zip(SHEET_KEYS) {
            // SAFETY: the window belongs to this thread; a key that is taken only fails.
            let done = unsafe {
                if take {
                    RegisterHotKey(Some(self.hwnd), id, MOD_NOREPEAT, u32::from(key))
                } else {
                    UnregisterHotKey(Some(self.hwnd), id)
                }
            };
            all &= done.is_ok();
        }
        self.follow_unseen();
        all
    }

    /// Puts the part of the bitmap from `x` (DIP, centred) to `width` × `height` DIP on screen.
    pub fn show_box(&self, width: f32, height: f32) {
        let (w, h) = self.size;
        let px = |dip: f32, max: u32| ((dip * self.scale).ceil() as i32).clamp(0, max as i32);
        let width = px(width, w);
        let height = px(height, h);
        let wanted = ((w as i32 - width) / 2, 0, width, height);
        if self.wanted.replace(wanted) != wanted {
            self.request_redraw();
        }
    }

    /// Puts the bitmap on screen from `top` physical pixels down, so a window that reaches over the
    /// edge of its monitor shows nothing there.
    pub fn show_below(&self, top: i32) {
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let top = top.clamp(0, h - 1);
        let wanted = (0, top, w, h - top);
        if self.wanted.replace(wanted) != wanted {
            self.request_redraw();
        }
    }

    /// Hides the window for a full-screen app and shows it again after, without Slint knowing.
    pub fn cover(&self, covered: bool) {
        if covered && self.release() {
            // Fails only when the window is going, which leaves nobody to tell.
            // SAFETY: posting to this thread's own window.
            let _ = unsafe { PostMessageW(Some(self.hwnd), WM_APP_EXIT, WPARAM(0), LPARAM(0)) };
        }
        let changed = self.covered.replace(covered) != covered;
        if covered {
            self.pump.set(false);
        }
        // SAFETY: the window belongs to this thread.
        unsafe {
            let _ = ShowWindow(self.hwnd, if covered { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
        if changed && !covered {
            self.shown.set(None);
            self.request_redraw();
        }
    }

    /// The pointer in DIP from the bitmap's top-left corner.
    pub fn cursor(&self) -> Option<(f32, f32)> {
        let mut at = POINT::default();
        // SAFETY: `at` is a live local.
        unsafe { GetCursorPos(&mut at) }.ok()?;
        let (x, y) = self.origin.get();
        Some((
            (at.x - x) as f32 / self.scale,
            (at.y - y) as f32 / self.scale,
        ))
    }

    /// Screen position of the bitmap's top-left corner, in physical pixels.
    pub fn origin(&self) -> (i32, i32) {
        self.origin.get()
    }

    /// Moves the window so the bitmap's top-left corner is at `origin`, in physical pixels.
    pub fn move_to(&self, origin: (i32, i32)) {
        if self.origin.replace(origin) != origin {
            self.shown.set(None);
            self.request_redraw();
        }
    }

    /// DIP to physical pixels.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The bitmap's size in physical pixels.
    pub fn pixels(&self) -> (u32, u32) {
        self.size
    }

    /// The bitmap's width in DIP.
    pub fn width(&self) -> f32 {
        self.size.0 as f32 / self.scale
    }

    /// Hands a turn of the wheel to what is under it, such as a mixer row.
    pub fn scroll(&self, x: f32, y: f32, delta: i32) {
        self.window.dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(x, y),
            delta_x: 0.0,
            delta_y: delta as f32 / 2.0,
        });
    }

    /// Runs frames while something moves, and stops them.
    pub fn frames(&self, run: bool) {
        self.pump.set(run && !self.covered.get());
    }

    /// Frees the bitmap; the screen keeps its last picture. The next paint makes a new one.
    pub fn free_bitmap(&self) {
        self.dib.replace(None);
        self.lit.replace(None);
    }

    /// Gives the pointer back after a press; answers whether the window held it.
    fn release(&self) -> bool {
        let held = self.captured.replace(false);
        if held {
            // Fails only once the capture is gone already. SAFETY: no arguments.
            let _ = unsafe { ReleaseCapture() };
        }
        held
    }

    /// A press that ends without its release: Slint lets go of it as if the pointer left.
    fn cancel(&self) {
        if self.release() {
            self.window.dispatch_event(WindowEvent::PointerExited);
        }
    }

    fn paint(&self) {
        self.paint_posted.set(false);
        let ticked = self.ticked.replace(false);
        if self.covered.get() {
            return;
        }
        let (_, _, width, height) = self.wanted.get();
        if width <= 0 || height <= 0 {
            return;
        }
        if !ticked {
            slint::platform::update_timers_and_animations();
        }
        let mut dib = self.dib.borrow_mut();
        if dib.is_none() {
            match Dib::new(self.size.0, self.size.1) {
                Ok(new) => *dib = Some(new),
                // The old picture stays; the next request tries again.
                Err(_) => return,
            }
            // A new bitmap holds nothing, so all of it is drawn once.
            self.renderer
                .set_repaint_buffer_type(RepaintBufferType::NewBuffer);
        }
        let Some(dib) = dib.as_mut() else { return };
        let region = self.renderer.render(dib.pixels(), self.size.0 as usize);
        self.renderer
            .set_repaint_buffer_type(RepaintBufferType::ReusedBuffer);
        if self.window.has_active_animations() {
            self.pump.set(true);
        }
        let (x, y, width, height) = self.wanted.get();
        let same = self.shown.get() == Some(self.wanted.get()) && !self.glass_new.get();
        let dirty = {
            let at = region.bounding_box_origin();
            let size = region.bounding_box_size();
            RECT {
                left: (at.x - x).max(0),
                top: (at.y - y).max(0),
                right: (at.x + size.width as i32 - x).min(width),
                bottom: (at.y + size.height as i32 - y).min(height),
            }
        };
        let nothing = dirty.right <= dirty.left || dirty.bottom <= dirty.top;
        if width <= 0 || height <= 0 || (same && nothing) {
            return;
        }
        let glass = self.glass.borrow();
        let mut lit = self.lit.borrow_mut();
        if glass.is_some() && lit.is_none() {
            // Without the memory for it the surface is plain.
            *lit = Dib::new(self.size.0, self.size.1).ok();
        }
        let source = match (glass.as_ref(), lit.as_mut()) {
            (Some(glass), Some(lit)) => {
                let part = if same {
                    dirty
                } else {
                    RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    }
                };
                glass.under(
                    dib.pixels(),
                    lit.pixels(),
                    (self.size.0 as usize, self.size.1 as usize),
                    (
                        (x + part.left) as usize,
                        (y + part.top) as usize,
                        (x + part.right) as usize,
                        (y + part.bottom) as usize,
                    ),
                );
                lit.dc
            }
            _ => dib.dc,
        };
        let origin = self.origin.get();
        let at = POINT {
            x: origin.0 + x,
            y: origin.1 + y,
        };
        let size = SIZE {
            cx: width,
            cy: height,
        };
        let from = POINT { x, y };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let info = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            hdcDst: HDC::default(),
            pptDst: &at,
            psize: &size,
            hdcSrc: source,
            pptSrc: &from,
            crKey: COLORREF(0),
            pblend: &blend,
            dwFlags: ULW_ALPHA,
            // A moved or resized window is drawn whole.
            prcDirty: if same { &dirty } else { std::ptr::null() },
        };
        // SAFETY: every pointer refers to a live local; the DC holds the bitmap.
        let shown = unsafe { UpdateLayeredWindowIndirect(self.hwnd, &info) };
        if shown.as_bool() {
            self.shown.set(Some(self.wanted.get()));
            self.glass_new.set(false);
        }
    }

    fn handle(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let (x, y, _, _) = self.shown.get().unwrap_or(self.wanted.get());
        let position = || {
            let px = (lparam.0 & 0xFFFF) as i16 as f32;
            let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            LogicalPosition::new((px + x as f32) / self.scale, (py + y as f32) / self.scale)
        };
        match message {
            WM_APP_PAINT => self.paint(),
            WM_APP_TELL => {
                self.tell_posted.set(false);
                (self.events)(Event::Tell);
            }
            // Only the window's root; the other ids are Windows' own.
            WM_GETOBJECT if lparam.0 as i32 == UiaRootObjectId => {
                return Some(self.access.get()?.object(wparam, lparam));
            }
            WM_APP_FRAME => {
                self.pump.pending.store(false, Ordering::Release);
                if self.covered.get() {
                    self.pump.set(false);
                } else {
                    slint::platform::update_timers_and_animations();
                    let moving = (self.events)(Event::Frame);
                    if self.window.has_active_animations() {
                        self.request_redraw();
                    } else if !moving {
                        self.pump.set(false);
                    }
                    self.ticked.set(self.paint_posted.get());
                }
            }
            WM_MOUSEMOVE => {
                if !self.tracking.replace(true) {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: `track` is a live local of the given size.
                    if unsafe { TrackMouseEvent(&mut track) }.is_err() {
                        self.tracking.set(false);
                    }
                }
                let position = position();
                self.window
                    .dispatch_event(WindowEvent::PointerMoved { position });
                (self.events)(Event::Move {
                    x: position.x,
                    y: position.y,
                });
            }
            WM_MOUSELEAVE => {
                self.tracking.set(false);
                self.window.dispatch_event(WindowEvent::PointerExited);
                (self.events)(Event::Leave);
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                let button = if message == WM_LBUTTONDOWN {
                    PointerEventButton::Left
                } else {
                    PointerEventButton::Right
                };
                if (self.events)(Event::Press) {
                    // It opened the panel; what came up under the pointer was not clicked.
                    return Some(LRESULT(0));
                }
                if message == WM_LBUTTONDOWN {
                    // A drag goes on outside the window. SAFETY: the window belongs to this thread.
                    unsafe { SetCapture(self.hwnd) };
                    self.captured.set(true);
                }
                self.window.dispatch_event(WindowEvent::PointerPressed {
                    position: position(),
                    button,
                });
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                let button = if message == WM_LBUTTONUP {
                    PointerEventButton::Left
                } else {
                    PointerEventButton::Right
                };
                self.window.dispatch_event(WindowEvent::PointerReleased {
                    position: position(),
                    button,
                });
                // After the release, so its own capture change does not cancel the click.
                if message == WM_LBUTTONUP {
                    self.release();
                }
            }
            WM_MBUTTONUP => {
                (self.events)(Event::Middle);
            }
            // Its position is the screen's, not the window's.
            WM_MOUSEWHEEL => {
                let delta = i32::from((wparam.0 >> 16) as u16 as i16);
                // MK_CONTROL.
                let control = wparam.0 & 0x0008 != 0;
                let (left, top) = self.origin.get();
                let px = i32::from(lparam.0 as u16 as i16) - left;
                let py = i32::from((lparam.0 >> 16) as u16 as i16) - top;
                let (x, y) = (px as f32 / self.scale, py as f32 / self.scale);
                (self.events)(Event::Wheel {
                    delta,
                    control,
                    x,
                    y,
                });
            }
            // Another window took the pointer, or the system cancels the press.
            WM_CAPTURECHANGED => {
                if self.captured.replace(false) {
                    self.window.dispatch_event(WindowEvent::PointerExited);
                }
            }
            WM_CANCELMODE => {
                self.cancel();
                return None;
            }
            WM_APP_EXIT => self.window.dispatch_event(WindowEvent::PointerExited),
            WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
            // The island places and sizes itself; it is made again for the new monitor.
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                (self.events)(Event::Display);
            }
            WM_HOTKEY => {
                self.cancel();
                let event = match wparam.0 as i32 {
                    HOTKEY_TOGGLE => Event::Toggle,
                    HOTKEY_ESCAPE => Event::Escape,
                    id @ HOTKEY_SHEET.. => {
                        Event::Key(*SHEET_KEYS.get((id - HOTKEY_SHEET) as usize)?)
                    }
                    _ => return None,
                };
                (self.events)(event);
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

impl Drop for Layered {
    fn drop(&mut self) {
        self.release();
        // Disconnects while the window still lives.
        self.access.take();
        // SAFETY: the window belongs to this thread. The slot is cleared first, so the messages
        // sent while it is destroyed never reach the box freed after.
        unsafe {
            let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_TOGGLE);
            let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ESCAPE);
            for id in (HOTKEY_SHEET..).take(SHEET_KEYS.len()) {
                let _ = UnregisterHotKey(Some(self.hwnd), id);
            }
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
            drop(Box::from_raw(self.this));
        }
    }
}

impl WindowAdapter for Layered {
    fn window(&self) -> &slint::Window {
        &self.window
    }

    fn set_visible(&self, visible: bool) -> Result<(), PlatformError> {
        self.cover(!visible);
        if visible {
            self.shown.set(None);
            self.request_redraw();
        }
        Ok(())
    }

    fn size(&self) -> PhysicalSize {
        PhysicalSize::new(self.size.0, self.size.1)
    }

    fn request_redraw(&self) {
        if self.covered.get() || self.paint_posted.replace(true) {
            return;
        }
        // SAFETY: posting to this thread's own window.
        let posted = unsafe { PostMessageW(Some(self.hwnd), WM_APP_PAINT, WPARAM(0), LPARAM(0)) };
        if posted.is_err() {
            self.paint_posted.set(false);
        }
    }

    fn renderer(&self) -> &dyn Renderer {
        &self.renderer
    }
}

fn create_window() -> Result<HWND, String> {
    let failed = |e: windows::core::Error| format!("ada penceresi yapılamadı: {e}");
    // SAFETY: the class and the window are made with static names on this thread.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(failed)?;
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("NyxIsland"),
            ..Default::default()
        };
        // A second island reuses the class, so a failure here shows up as one below.
        RegisterClassExW(&class);
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("NyxIsland"),
            w!("Nyx ada"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(failed)
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the slot holds null or the live box set in `Layered::new`.
    let this = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Weak<Layered>;
    // SAFETY: as above; the strong count keeps the island alive while it handles the message.
    let layered = unsafe { this.as_ref() }.and_then(Weak::upgrade);
    if let Some(answer) = layered.and_then(|l| l.handle(message, wparam, lparam)) {
        return answer;
    }
    // SAFETY: the arguments come straight from the system.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bitmap_stays_small() {
        let (w, h) = bitmap_size(1.5);
        assert_eq!((w, h), (1356, 345));
        assert!(
            w as usize * h as usize * 4 <= 1_900_000,
            "about 1.8 MB at 1.5×"
        );
        assert_eq!(bitmap_size(1.0), (904, 230));
        assert_eq!(bitmap_size(100.0), bitmap_size(MAX_SCALE));
        assert_eq!(bitmap_size(f32::NAN), bitmap_size(1.0));
        assert_eq!(bitmap_size(0.1), bitmap_size(1.0));
    }

    #[test]
    fn pixels_blend_premultiplied_in_windows_order() {
        let mut pixel = Bgra::background();
        assert_eq!(pixel, Bgra::default(), "clear lets clicks through");
        pixel.blend(PremultipliedRgbaColor {
            red: 0,
            green: 0,
            blue: 0,
            alpha: 1,
        });
        assert_eq!(pixel.a, 1, "the catch strip stays hit-testable");
        let mut pixel = Bgra::from_rgb(10, 20, 30);
        assert_eq!((pixel.b, pixel.g, pixel.r, pixel.a), (30, 20, 10, 255));
        pixel.blend(PremultipliedRgbaColor {
            red: 100,
            green: 0,
            blue: 0,
            alpha: 128,
        });
        assert_eq!(pixel.a, 255);
        assert_eq!(pixel.r, 104, "10 kept at 127/255, plus 100");
        let mut bright = Bgra::from_rgb(255, 255, 255);
        bright.blend(PremultipliedRgbaColor {
            red: 200,
            green: 255,
            blue: 180,
            alpha: 128,
        });
        assert_eq!(
            (bright.r, bright.g, bright.b, bright.a),
            (255, 255, 255, 255)
        );
    }

    #[test]
    fn frames_deduplicate_animation_ticks_and_stop_when_idle() {
        thread_local! {
            static MOVING: Cell<bool> = const { Cell::new(false) };
            static BOX: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
            static WINDOW: RefCell<Option<Rc<Layered>>> = const { RefCell::new(None) };
        }
        fn step(event: Event) -> bool {
            if event == Event::Frame {
                if let Some((w, h)) = BOX.take() {
                    WINDOW.with_borrow(|win| {
                        if let Some(win) = win {
                            win.show_box(w, h);
                        }
                    });
                }
                return MOVING.get();
            }
            false
        }

        let window = Layered::mate(1.0, (-4000, -4000), (32.0, 32.0), step).unwrap();
        WINDOW.set(Some(window.clone()));
        assert!(window.dib.borrow().is_none());
        window.show_box(16.0, 8.0);
        assert!(!window.paint_posted.get());

        window.cover(false);
        assert!(window.paint_posted.get());
        window.handle(WM_APP_PAINT, WPARAM(0), LPARAM(0));
        assert!(window.dib.borrow().is_some());
        assert_eq!(window.shown.get(), Some((8, 0, 16, 8)));

        window.frames(true);
        MOVING.set(true);
        BOX.set(Some((20.0, 10.0)));
        window.handle(WM_APP_FRAME, WPARAM(0), LPARAM(0));
        assert!(window.paint_posted.get());
        assert!(window.ticked.get());
        window.handle(WM_APP_PAINT, WPARAM(0), LPARAM(0));
        assert!(!window.ticked.get());
        assert_eq!(window.shown.get(), Some((6, 0, 20, 10)));

        MOVING.set(false);
        window.handle(WM_APP_FRAME, WPARAM(0), LPARAM(0));
        assert!(!window.paint_posted.get());
        assert!(!window.ticked.get());
        let running = window
            .pump
            .shared
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .run;
        assert!(!running);

        WINDOW.set(None);
    }

    #[test]
    fn a_ui_automation_client_reads_the_window_and_finds_nothing_to_press() {
        use windows::Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            UI::{
                Accessibility::{
                    CUIAutomation, IUIAutomation, UIA_FullDescriptionPropertyId,
                    UIA_InvokePatternId, UIA_TogglePatternId, UIA_ValuePatternId,
                },
                WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW},
            },
        };

        // Never shown, off the screen, and without the island's hotkey.
        let window = Layered::mate(1.0, (-4000, -4000), (8.0, 8.0), |_| false).unwrap();
        window.readable();
        let state = crate::island::access::State {
            view: crate::island::hover::IslandState::Live,
            busy: true,
            line: "Dinliyorum…",
            media: false,
            title: "",
            artist: "",
            playing: false,
            hud_name: "",
            hud_kind: 0,
            hud_level: 0,
            hud_muted: false,
            ask_title: "",
            ask_text: "",
            countdown: false,
            focus: 0,
        };
        window.tell(&Parts::of(&state), "");

        let hwnd = window.hwnd.0 as isize;
        let client = std::thread::spawn(move || -> windows::core::Result<_> {
            // SAFETY: COM is started and ended on this thread, around every object made with it.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
                let read = (|| {
                    let automation: IUIAutomation =
                        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
                    let element = automation.ElementFromHandle(HWND(hwnd as *mut _))?;
                    let described =
                        element.GetCurrentPropertyValue(UIA_FullDescriptionPropertyId)?;
                    let patterns = [UIA_InvokePatternId, UIA_TogglePatternId, UIA_ValuePatternId]
                        .map(|id| element.GetCurrentPattern(id).is_ok());
                    Ok((
                        String::try_from(&element.CurrentName()?)?,
                        String::try_from(&element.CurrentHelpText()?)?,
                        String::try_from(&windows::core::BSTR::try_from(&described)?)?,
                        patterns,
                    ))
                })();
                CoUninitialize();
                read
            }
        });
        // The window's thread answers the client's messages meanwhile.
        let deadline = Instant::now() + Duration::from_secs(20);
        while !client.is_finished() {
            assert!(Instant::now() < deadline, "the client got no answer");
            let mut message = MSG::default();
            // SAFETY: `message` is a live local.
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let (name, help, described, patterns) = client.join().unwrap().unwrap();
        assert_eq!(name, "Nyx");
        assert_eq!(help, "Dinliyorum…");
        assert_eq!(described, "Dinliyorum…");
        assert_eq!(patterns, [false; 3]);
    }
}
