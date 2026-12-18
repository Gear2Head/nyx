//! The dynamic island: a notch at the top of the primary monitor that opens into a panel of
//! media, system and light when the pointer rests on it. It never takes the focus, steps aside
//! for full-screen windows and reads numbers only while the panel is open.

mod front;
mod hover;
mod layered;
mod media;
mod spring;
mod system;

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use lantern_game::foreground;
use nyx_light::{
    app,
    ui::{Island, IslandWindow, Theme},
};
use slint::{Color, ComponentHandle, Image, Timer, TimerMode};
use windows::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONULL, MonitorFromWindow},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        WindowsAndMessaging::{GetForegroundWindow, GetWindowRect, IsZoomed},
    },
};

use crate::{platform, settings::HubPrefs};
use hover::{DWELL, DWELL_OVER_TABS, Do, Hover, Input, IslandState, LINGER};
use layered::{Event, Layered};
use media::{Button, Media, Update};
use spring::{Motion, NOTCH, PANEL, Shape};
use system::Sampler;

/// The invisible strip under the notch that catches the pointer, in DIP.
const STRIP: (f32, f32) = (240.0, 10.0);
/// How far outside the panel the pointer may wander before it closes, in DIP.
const MARGIN: f32 = 12.0;
/// Reduced motion fades for this long instead of moving.
const FADE: Duration = Duration::from_millis(120);
/// A notch that rests this long gives its bitmap back.
const FREE_AFTER: Duration = Duration::from_secs(10);
const SAMPLE_EVERY: Duration = Duration::from_secs(1);

/// The opacity fade that replaces motion when Windows animations are off.
#[derive(Clone, Copy)]
struct Fade {
    start: Instant,
    closing: bool,
}

struct Live {
    window: IslandWindow,
    layered: Rc<Layered>,
    hover: Cell<Hover>,
    motion: Cell<Motion>,
    calm: bool,
    fade: Cell<Option<Fade>>,
    last_frame: Cell<Instant>,
    /// The time base of the pointer's moves.
    born: Instant,
    dwell: Timer,
    linger: Timer,
    free: Timer,
    sampling: Timer,
    sampling_on: Cell<bool>,
    sampler: RefCell<Sampler>,
    /// What the light showed at the last look, so an unchanged light paints nothing.
    light: RefCell<Option<Option<nyx_light::Glance>>>,
    media: Media,
    /// Ends the full-screen hooks when dropped.
    _front: Option<front::Watch>,
}

thread_local! {
    static LIVE: RefCell<Option<Rc<Live>>> = const { RefCell::new(None) };
    static PREFS: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static ON: Cell<bool> = const { Cell::new(false) };
    /// Something the island could not do that the settings page should say.
    static NOTE: RefCell<String> = const { RefCell::new(String::new()) };
}

fn live() -> Option<Rc<Live>> {
    LIVE.with_borrow(Clone::clone)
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

/// What the settings page should say about the island, empty when all is well.
pub fn note() -> String {
    NOTE.with_borrow(Clone::clone)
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
    let monitor = foreground::primary_monitor();
    let area = foreground::monitor_rect(monitor).ok_or_else(|| failed(&"ekran bulunamadı"))?;
    let scale = dpi(monitor) as f32 / 96.0;
    let layered = Layered::new(scale, origin(area, scale), on_event).map_err(|e| failed(&e))?;
    let window = platform::island(layered.clone(), IslandWindow::new).map_err(|e| failed(&e))?;
    NOTE.set(if layered.has_toggle_key() {
        String::new()
    } else {
        "Win+Alt+I kısayolunu başka bir uygulama kullanıyor; ada yalnız fareyle açılır.".into()
    });
    let calm = !nyx_light::win::animations_enabled();
    window.global::<Theme>().set_calm(calm);
    bind(&window);
    let media = Media::start(deliver).map_err(|e| failed(&e))?;
    window.show().map_err(|e| failed(&e))?;
    let live = Rc::new(Live {
        window,
        layered,
        hover: Cell::default(),
        motion: Cell::new(Motion::at(NOTCH)),
        calm,
        fade: Cell::new(None),
        last_frame: Cell::new(Instant::now()),
        born: Instant::now(),
        dwell: Timer::default(),
        linger: Timer::default(),
        free: Timer::default(),
        sampling: Timer::default(),
        sampling_on: Cell::new(false),
        sampler: RefCell::new(sampler),
        light: RefCell::new(None),
        media,
        // Without the hooks the island only stays over full-screen windows.
        _front: front::Watch::start(covered),
    });
    LIVE.set(Some(live.clone()));
    show_shape(&live);
    rest(&live);
    if front::covered() {
        covered(true);
    }
    Ok(())
}

fn destroy() {
    let Some(live) = LIVE.take() else { return };
    for timer in [&live.dwell, &live.linger, &live.free, &live.sampling] {
        timer.stop();
    }
    live.layered.frames(false);
    // Nothing is left to hide if this fails, because the window is dropped next.
    let _ = live.window.hide();
    drop(live);
    NOTE.set(String::new());
    nyx_light::win::trim_memory();
}

fn bind(window: &IslandWindow) {
    let island = window.global::<Island>();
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

/// What the window reports; answers whether frames should keep coming.
fn on_event(event: Event) -> bool {
    let Some(live) = live() else { return false };
    let input = match event {
        Event::Frame => return frame(&live),
        Event::Move { x, y } => Input::Move {
            x,
            y,
            at: live.born.elapsed(),
        },
        Event::Press => Input::Press,
        Event::Leave => Input::Leave,
        // Hidden for a full-screen app, the panel would open unseen and take its Esc.
        Event::Toggle if front::covered() => return false,
        Event::Toggle => Input::Toggle,
        Event::Escape => Input::Escape,
    };
    step(&live, input);
    false
}

fn step(live: &Live, input: Input) {
    let mut hover = live.hover.get();
    let done = hover.step(input);
    live.hover.set(hover);
    match done {
        Do::Nothing => {}
        Do::Dwell => {
            live.dwell.start(TimerMode::SingleShot, dwell_time(), || {
                with_live(|live| step(live, Input::Dwelled));
            });
        }
        Do::StopDwell => live.dwell.stop(),
        Do::Linger => live.linger.start(TimerMode::SingleShot, LINGER, || {
            with_live(|live| {
                let near = live
                    .layered
                    .cursor()
                    .is_some_and(|(x, y)| near_panel(x, y, live.layered.width()));
                step(live, Input::Lingered { near });
            });
        }),
        Do::StopLinger => live.linger.stop(),
        Do::Open => fold(live, true),
        Do::Close => fold(live, false),
    }
}

/// Starts the shape towards the panel or the notch.
fn fold(live: &Live, open: bool) {
    debug_assert_eq!(live.hover.get().state() == IslandState::Panel, open);
    live.dwell.stop();
    live.linger.stop();
    live.free.stop();
    let island = live.window.global::<Island>();
    // Reduced motion keeps the content while it fades out, and starts clear when it opens.
    if open || !live.calm {
        island.set_open(open);
    }
    if live.calm && open {
        island.set_fade(0.0);
    }
    island.set_strip(!open);
    live.layered.take_escape(open);
    let mut motion = live.motion.get();
    motion.aim(if open { PANEL } else { NOTCH }, open);
    if live.calm {
        live.fade.set(Some(Fade {
            start: Instant::now(),
            closing: !open,
        }));
        // Opening jumps and fades in; closing fades out first and jumps after.
        if open {
            motion.snap();
        }
    }
    live.motion.set(motion);
    show_shape(live);
    schedule(live);
    live.last_frame.set(Instant::now());
    live.layered.frames(true);
}

/// One display frame: moves the springs or the fade on and shows the shape.
fn frame(live: &Live) -> bool {
    let now = Instant::now();
    let elapsed = now - live.last_frame.replace(now);
    let mut motion = live.motion.get();
    let mut moving = !live.calm && motion.advance(elapsed);
    if let Some(fade) = live.fade.get() {
        let t = (now - fade.start).as_secs_f32() / FADE.as_secs_f32();
        let t = t.min(1.0);
        let opacity = if fade.closing { 1.0 - t } else { t };
        live.window.global::<Island>().set_fade(opacity);
        if t < 1.0 {
            moving = true;
        } else {
            live.fade.set(None);
            if fade.closing {
                motion.snap();
                live.window.global::<Island>().set_open(false);
                live.window.global::<Island>().set_fade(1.0);
            }
        }
    }
    live.motion.set(motion);
    show_shape(live);
    if !moving {
        rest(live);
    }
    moving
}

/// Once the notch is still, its bitmap goes after a while; the screen keeps the picture.
fn rest(live: &Live) {
    if live.hover.get().state() == IslandState::Notch {
        let weak = Rc::downgrade(&live.layered);
        live.free.start(TimerMode::SingleShot, FREE_AFTER, move || {
            if let Some(layered) = weak.upgrade() {
                layered.free_bitmap();
            }
        });
    }
}

fn show_shape(live: &Live) {
    let shape = live.motion.get().shape();
    let island = live.window.global::<Island>();
    island.set_box_width(shape.width);
    island.set_box_height(shape.height);
    island.set_shoulder(shape.shoulder);
    island.set_radius(shape.radius);
    let (width, height) = outline(shape, island.get_strip());
    live.layered.show_box(width, height);
}

/// The box on screen: the shape with its shoulders, and the strip while it catches the pointer.
fn outline(shape: Shape, strip: bool) -> (f32, f32) {
    let width = shape.width + 2.0 * shape.shoulder;
    if strip {
        (width.max(STRIP.0), shape.height.max(STRIP.1))
    } else {
        (width, shape.height)
    }
}

/// Whether a pointer at `x`, `y` DIP in a bitmap `width` DIP wide is within the margin of the
/// open panel.
fn near_panel(x: f32, y: f32, width: f32) -> bool {
    let half = (PANEL.width + 2.0 * PANEL.shoulder) / 2.0 + MARGIN;
    let centre = width / 2.0;
    (centre - half..=centre + half).contains(&x) && y <= PANEL.height + MARGIN
}

/// The dwell is longer over a maximised window, whose tabs sit right under the strip.
fn dwell_time() -> Duration {
    // SAFETY: plain queries on whatever window is in front; a stale one only yields false.
    let over_tabs = unsafe {
        let front = GetForegroundWindow();
        let mut rect = RECT::default();
        let primary = foreground::primary_monitor();
        let top = foreground::monitor_rect(primary).map(|r| r.top);
        IsZoomed(front).as_bool()
            && MonitorFromWindow(front, MONITOR_DEFAULTTONULL) == primary
            && GetWindowRect(front, &mut rect).is_ok()
            && top.is_some_and(|top| rect.top <= top)
    };
    if over_tabs { DWELL_OVER_TABS } else { DWELL }
}

/// Samples every second while the panel is open, and never while it is closed or hidden.
fn schedule(live: &Live) {
    let on = live.hover.get().state() == IslandState::Panel && !front::covered();
    if live.sampling_on.replace(on) == on {
        return;
    }
    if on {
        // The first numbers come a second later: reading them now would stall the opening.
        live.sampling
            .start(TimerMode::Repeated, SAMPLE_EVERY, || with_live(sample));
        light_changed(live);
    } else {
        live.sampling.stop();
        live.sampler.borrow_mut().rest();
    }
}

fn sample(live: &Live) {
    let island = live.window.global::<Island>();
    let now = live.sampler.borrow_mut().full();
    island.set_cpu(system::percent(now.cpu).into());
    island.set_ram(system::memory(now.ram).into());
    island.set_down(system::speed(now.net.map(|n| n.0)).into());
    island.set_up(system::speed(now.net.map(|n| n.1)).into());
    // The light is looked at only here: its own refreshes come up to 50 times a second.
    light_changed(live);
}

fn covered(covered: bool) {
    let Some(live) = live() else { return };
    live.layered.cover(covered);
    if covered {
        step(&live, Input::Hide);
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

/// The bitmap's top-left corner: centred at the top of the monitor.
// shortcut: placed when the island starts, not when monitors change; listen to
// WM_DISPLAYCHANGE if a moved island ever shows up.
fn origin(area: RECT, scale: f32) -> (i32, i32) {
    let (width, _) = layered::bitmap_size(scale);
    (
        area.left + (area.right - area.left - width as i32) / 2,
        area.top,
    )
}

fn dpi(monitor: HMONITOR) -> u32 {
    let (mut x, mut y) = (96, 96);
    // SAFETY: both pointers refer to live locals.
    let asked = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    if asked.is_ok() { x } else { 96 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_widens_the_notch_but_not_the_panel() {
        assert_eq!(outline(NOTCH, true), STRIP);
        assert_eq!(outline(NOTCH, false), (126.0, 6.0));
        assert_eq!(outline(PANEL, false), (704.0, 180.0));
        assert_eq!(outline(PANEL, true), (704.0, 180.0));
    }

    #[test]
    fn the_margin_reaches_12_dip_around_the_panel() {
        let width = 704.0;
        assert!(near_panel(352.0, 100.0, width));
        assert!(near_panel(-12.0, 0.0, width));
        assert!(!near_panel(-12.5, 0.0, width));
        assert!(near_panel(716.0, 192.0, width));
        assert!(!near_panel(352.0, 192.5, width));
    }
}
