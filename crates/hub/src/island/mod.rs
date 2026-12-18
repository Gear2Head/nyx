//! The dynamic island: a pill at the top of the primary monitor that opens into a small panel
//! of media, system and light. It never takes the focus, steps aside for full-screen windows and
//! reads numbers only while it is in sight.

mod fold;
mod front;
mod media;
mod system;

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    time::Duration,
};

use lantern_game::foreground;
use nyx_light::{
    app,
    ui::{Island, IslandWindow, Theme},
};
use slint::{
    Color, ComponentHandle, Image, LogicalSize, PhysicalPosition, Timer, TimerMode,
    winit_030::{
        EventResult, WinitWindowAccessor,
        winit::{
            self,
            event::WindowEvent,
            platform::windows::WindowAttributesExtWindows,
            raw_window_handle::{HasWindowHandle, RawWindowHandle},
            window::{WindowAttributes, WindowLevel},
        },
    },
};
use windows::Win32::{
    Foundation::{COLORREF, HWND},
    Graphics::{
        Dwm::{
            DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
        },
        Gdi::HMONITOR,
    },
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, SW_HIDE, SW_SHOWNOACTIVATE,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowLongPtrW,
            SetWindowPos, ShowWindow, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        },
    },
};

use crate::settings::HubPrefs;
use fold::{Event, Fold, LINGER};
use media::{Button, Media, Update};
use system::Sampler;

/// Logical sizes of the pill and of the open panel.
const PILL: (f32, f32) = (220.0, 34.0);
const PANEL: (f32, f32) = (420.0, 220.0);
/// Gap to the top edge of the monitor, in logical pixels.
const TOP: f32 = 8.0;
/// The pill shows only the processor; the panel shows everything and changes faster.
const PILL_EVERY: Duration = Duration::from_secs(2);
const PANEL_EVERY: Duration = Duration::from_secs(1);
/// A window that has had no event by then has no native handle.
const ADOPT: Duration = Duration::from_secs(5);

struct Live {
    window: IslandWindow,
    /// Null until the native window exists.
    hwnd: Cell<HWND>,
    fold: Cell<Fold>,
    linger: Timer,
    sampling: Timer,
    every: Cell<Option<Duration>>,
    sampler: RefCell<Sampler>,
    /// What the light showed at the last look, so an unchanged light paints nothing.
    light: RefCell<Option<Option<nyx_light::Glance>>>,
    media: Media,
    /// Ends the full-screen hooks when dropped.
    _front: Option<front::Watch>,
}

thread_local! {
    static LIVE: RefCell<Option<Rc<Live>>> = const { RefCell::new(None) };
    /// Set while the island's window is made, so the window hook shapes only that one.
    static MAKING: Cell<bool> = const { Cell::new(false) };
    static PREFS: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static ON: Cell<bool> = const { Cell::new(false) };
}

fn live() -> Option<Rc<Live>> {
    LIVE.with_borrow(Clone::clone)
}

/// Shapes the island's window before it exists: no frame, no taskbar button, never active.
pub fn attributes(attributes: WindowAttributes) -> WindowAttributes {
    if !MAKING.get() {
        return attributes;
    }
    attributes
        .with_active(false)
        .with_skip_taskbar(true)
        .with_decorations(false)
        .with_resizable(false)
        .with_window_level(WindowLevel::AlwaysOnTop)
}

/// Reads the choice kept at `prefs` and shows the island when it is on.
pub fn start(prefs: PathBuf) {
    let on = HubPrefs::load(&prefs).island;
    PREFS.set(Some(prefs));
    let shown = if on { create() } else { Ok(()) };
    ON.set(on && shown.is_ok());
    if let Err(e) = shown {
        nyx_light::win::error_box(&e);
    }
}

pub fn enabled() -> bool {
    ON.get()
}

/// Turns the island on or off and keeps the choice once it holds.
pub fn set_enabled(on: bool) -> Result<(), String> {
    if on {
        create()?;
    } else {
        destroy();
    }
    ON.set(on);
    save(on)
}

fn save(on: bool) -> Result<(), String> {
    let path = PREFS.with_borrow(Clone::clone);
    let saved = path.map_or(Ok(()), |path| HubPrefs { island: on }.save(&path));
    saved.map_err(|e| format!("Seçim kaydedilemedi ({e}), Nyx yeniden açılınca eski haline döner."))
}

/// Frees the island, at the end or when it is turned off.
pub fn stop() {
    destroy();
}

fn create() -> Result<(), String> {
    if live().is_some() {
        return Ok(());
    }
    let failed = |e: &dyn std::fmt::Display| format!("Dinamik ada açılamadı: {e}");
    let sampler = Sampler::new().map_err(|e| failed(&e))?;
    MAKING.set(true);
    let made = IslandWindow::new();
    MAKING.set(false);
    let window = made.map_err(|e| failed(&e))?;
    window
        .global::<Theme>()
        .set_calm(!nyx_light::win::animations_enabled());
    bind(&window);
    let media = Media::start(deliver).map_err(|e| failed(&e))?;
    place(&window, false);
    window.show().map_err(|e| failed(&e))?;
    LIVE.set(Some(Rc::new(Live {
        window,
        hwnd: Cell::new(HWND::default()),
        fold: Cell::default(),
        linger: Timer::default(),
        sampling: Timer::default(),
        every: Cell::new(None),
        sampler: RefCell::new(sampler),
        light: RefCell::new(None),
        media,
        // Without the hooks the island only stays over full-screen windows.
        _front: front::Watch::start(covered),
    })));
    if let Some(live) = live() {
        schedule(&live);
        // The native window is made once the event loop runs, and its first events adopt it.
        let weak = Rc::downgrade(&live);
        Timer::single_shot(ADOPT, move || {
            if weak
                .upgrade()
                .is_some_and(|live| live.hwnd.get().is_invalid())
            {
                no_handle();
            }
        });
    }
    Ok(())
}

/// Takes the native handle of the island's window from its first event. `window` must be the
/// live island's: one closed meanwhile has a handle that is gone.
fn adopt(window: &slint::Window) {
    let Some(live) = live() else { return };
    if !std::ptr::eq(live.window.window(), window) || !live.hwnd.get().is_invalid() {
        return;
    }
    let Some(hwnd) = window.with_winit_window(hwnd_of).flatten() else {
        return;
    };
    live.hwnd.set(hwnd);
    keep_styles(hwnd);
    round(hwnd, live.window.global::<Theme>().get_line());
    if front::covered() {
        covered(true);
    }
}

/// Without its handle the island could take the focus, so it goes away and stays off.
fn no_handle() {
    destroy();
    ON.set(false);
    let saved = save(false);
    crate::shell::island_changed();
    let why = saved.err().map(|e| format!("\n\n{e}")).unwrap_or_default();
    nyx_light::win::error_box(&format!(
        "Dinamik ada açılamadı: pencere tutamacı yok.{why}"
    ));
}

fn destroy() {
    let Some(live) = LIVE.take() else { return };
    live.linger.stop();
    live.sampling.stop();
    // Nothing is left to hide if this fails, because the window is dropped next.
    let _ = live.window.hide();
    drop(live);
    nyx_light::win::trim_memory();
}

fn bind(window: &IslandWindow) {
    window.window().on_winit_window_event(|window, event| {
        adopt(window);
        match event {
            WindowEvent::CursorEntered { .. } => step(Event::Enter),
            WindowEvent::CursorLeft { .. } => step(Event::Leave),
            _ => {}
        }
        EventResult::Propagate
    });
    let island = window.global::<Island>();
    island.on_pin(|| step(Event::Click));
    let press = |button| move || with_live(|live| live.media.press(button));
    island.on_previous(press(Button::Previous));
    island.on_play_pause(press(Button::Toggle));
    island.on_next(press(Button::Next));
    island.on_light_power(|| {
        app::with(app::App::toggle_power);
        with_live(light_changed);
    });
}

fn with_live(f: impl FnOnce(&Live)) {
    if let Some(live) = live() {
        f(&live);
    }
}

fn step(event: Event) {
    let Some(live) = live() else { return };
    let mut fold = live.fold.get();
    let was_open = fold.open();
    if fold.step(event) {
        live.linger
            .start(TimerMode::SingleShot, LINGER, || step(Event::Linger));
    } else if event == Event::Enter {
        live.linger.stop();
    }
    live.fold.set(fold);
    let island = live.window.global::<Island>();
    island.set_pinned(fold.pinned());
    if fold.open() != was_open {
        island.set_open(fold.open());
        place(&live.window, fold.open());
        keep_styles(live.hwnd.get());
        schedule(&live);
    }
}

/// Samples every two seconds as a pill, every second open, and never while hidden.
fn schedule(live: &Live) {
    let open = live.fold.get().open();
    let every = (!front::covered()).then_some(if open { PANEL_EVERY } else { PILL_EVERY });
    if live.every.replace(every) == every {
        return;
    }
    if !open {
        live.sampler.borrow_mut().rest();
    }
    match every {
        Some(every) => {
            live.sampling
                .start(TimerMode::Repeated, every, || with_live(sample));
            sample(live);
        }
        None => live.sampling.stop(),
    }
}

fn sample(live: &Live) {
    let island = live.window.global::<Island>();
    let mut sampler = live.sampler.borrow_mut();
    if live.fold.get().open() {
        let now = sampler.full();
        island.set_cpu(system::percent(now.cpu).into());
        island.set_ram(system::memory(now.ram).into());
        island.set_down(system::speed(now.net.map(|n| n.0)).into());
        island.set_up(system::speed(now.net.map(|n| n.1)).into());
    } else {
        island.set_cpu(system::percent(sampler.cpu()).into());
    }
    drop(sampler);
    // The light is looked at only here: its own refreshes come up to 50 times a second.
    light_changed(live);
}

fn covered(covered: bool) {
    let Some(live) = live() else { return };
    let hwnd = live.hwnd.get();
    if !hwnd.is_invalid() {
        // SAFETY: the window belongs to this thread and lives as long as `live`.
        unsafe {
            let _ = ShowWindow(hwnd, if covered { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
    }
    if covered {
        step(Event::Hide);
    } else {
        keep_styles(hwnd);
    }
    schedule(&live);
}

fn light_changed(live: &Live) {
    let glance = app::with(nyx_light::glance);
    if live.light.borrow().as_ref() == Some(&glance) {
        return;
    }
    live.light.replace(Some(glance.clone()));
    let island = live.window.global::<Island>();
    let Some(glance) = glance else {
        island.set_light_busy(true);
        island.set_lit(false);
        return;
    };
    island.set_light_busy(false);
    island.set_lit(glance.color.is_some());
    if let Some([r, g, b]) = glance.color {
        island.set_swatch(Color::from_rgb_u8(r, g, b));
    }
    island.set_light_on(glance.on);
    island.set_light_mode(glance.mode.into());
    island.set_light_notice(glance.notice.into());
}

fn deliver(generation: u64, update: Update) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(move || {
        let current = live().map(|live| live.media.generation());
        if media::is_current(current, generation) {
            with_live(|live| show_media(live, update));
        }
    });
}

fn show_media(live: &Live, update: Update) {
    let island = live.window.global::<Island>();
    match update {
        Update::Unavailable => island.set_media_failed(true),
        Update::Now(now) => {
            island.set_media(now.is_some());
            let now = now.unwrap_or_default();
            island.set_title(now.title.into());
            island.set_artist(now.artist.into());
            island.set_playing(now.playing);
            island.set_can_previous(now.can_previous);
            island.set_can_toggle(now.can_toggle);
            island.set_can_next(now.can_next);
        }
        Update::Cover(cover) => {
            island.set_has_art(cover.is_some());
            island.set_art(cover.map(Image::from_rgba8).unwrap_or_default());
        }
    }
}

fn hwnd_of(window: &winit::window::Window) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
        _ => None,
    }
}

/// Puts the island at the top centre of the primary monitor.
// shortcut: placed when it opens or closes, not when monitors change; listen to
// WM_DISPLAYCHANGE if a moved island ever shows up.
fn place(window: &IslandWindow, open: bool) {
    let (width, height) = if open { PANEL } else { PILL };
    let monitor = foreground::primary_monitor();
    let Some(area) = foreground::monitor_rect(monitor) else {
        return;
    };
    let scale = dpi(monitor) as f32 / 96.0;
    let physical = (width * scale).round() as i32;
    let window = window.window();
    window.set_size(LogicalSize::new(width, height));
    window.set_position(PhysicalPosition::new(
        area.left + (area.right - area.left - physical) / 2,
        area.top + (TOP * scale).round() as i32,
    ));
}

fn dpi(monitor: HMONITOR) -> u32 {
    let (mut x, mut y) = (96, 96);
    // SAFETY: both pointers refer to live locals.
    let asked = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    if asked.is_ok() { x } else { 96 }
}

/// A window that is never activated and has no taskbar button or Alt+Tab entry. The window
/// system resets the extended style when it changes its own flags, so this runs after changes.
fn keep_styles(hwnd: HWND) {
    if hwnd.is_invalid() {
        return;
    }
    let wanted = (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as isize;
    // SAFETY: the window belongs to this thread; a stale handle only makes the calls fail.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let style_wanted = (style | wanted) & !(WS_EX_APPWINDOW.0 as isize);
        if style_wanted != style {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style_wanted);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

/// Rounded corners and a hairline in the theme's line colour, drawn by the window manager.
fn round(hwnd: HWND, line: Color) {
    let corner = DWMWCP_ROUND;
    let border = COLORREF(
        u32::from(line.red()) | u32::from(line.green()) << 8 | u32::from(line.blue()) << 16,
    );
    // SAFETY: each value is a live local of the given size. Older Windows ignores both, and then
    // the corners stay square.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            size_of_val(&corner) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&raw const border).cast(),
            size_of_val(&border) as u32,
        );
    }
}
