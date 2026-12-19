//! The dynamic island: a notch at the top of the primary monitor that turns into a music bar while
//! something plays and opens into a panel of media, calendar, system and controls when the pointer
//! rests on it. It never takes the focus, steps aside for full-screen windows and reads numbers
//! only while they show.

mod clock;
mod front;
mod hover;
mod layered;
mod media;
mod rest;
mod spring;
mod system;
mod volume;

use std::{
    cell::{Cell, RefCell},
    hash::BuildHasher,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use lantern_game::foreground;
use nyx_light::ui::{Island, IslandWindow, Theme};
use slint::{ComponentHandle, Image, ModelRc, Timer, TimerMode, VecModel};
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
use rest::Rest;
use spring::{COMPACT, Motion, NOTCH, PANEL, PEEK, Shape};
use system::{Sampler, Spark};
use volume::Volume;

/// The invisible strip under the notch that catches the pointer, in DIP.
const STRIP: (f32, f32) = (240.0, 10.0);
/// How far outside the panel the pointer may wander before it closes, in DIP.
const MARGIN: f32 = 12.0;
/// Reduced motion fades for this long instead of moving.
const FADE: Duration = Duration::from_millis(120);
/// A notch that rests this long gives its bitmap back.
const FREE_AFTER: Duration = Duration::from_secs(10);
const SAMPLE_EVERY: Duration = Duration::from_secs(1);
/// The eyes close for this long, and open as long again.
const BLINK: Duration = Duration::from_millis(70);
/// The processor line's box in the panel, in DIP.
const SPARK_BOX: (f32, f32) = (58.0, 10.0);

/// The opacity fade that replaces motion when Windows animations are off.
#[derive(Clone, Copy)]
struct Fade {
    start: Instant,
    closing: bool,
}

/// Where the track was when it was read, its length, when that was, and whether it runs.
#[derive(Clone, Copy)]
struct Timeline {
    position: Duration,
    length: Duration,
    read: Instant,
    running: bool,
}

struct Live {
    window: IslandWindow,
    layered: Rc<Layered>,
    hover: Cell<Hover>,
    rest: Cell<Rest>,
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
    grace: Timer,
    peek: Timer,
    /// The clock and the track's time.
    tick: Timer,
    blink: Timer,
    sampling_on: Cell<bool>,
    sampler: RefCell<Sampler>,
    spark: RefCell<Spark>,
    /// The day the calendar shows.
    date: Cell<Option<(i32, u32, u32)>>,
    media: Media,
    /// The track last heard of; the outer `None` until the media thread first spoke.
    track: RefCell<Option<Option<(String, String)>>>,
    timeline: Cell<Option<Timeline>>,
    /// Runs only while the panel is open.
    volume: RefCell<Option<Volume>>,
    /// Ends the full-screen hooks when dropped.
    _front: Option<front::Watch>,
}

thread_local! {
    static LIVE: RefCell<Option<Rc<Live>>> = const { RefCell::new(None) };
    static PREFS: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static ON: Cell<bool> = const { Cell::new(false) };
    /// Something the island could not do that the settings page should say.
    static NOTE: RefCell<String> = const { RefCell::new(String::new()) };
    /// The volume's failure is told once per run, not at every opening.
    static VOLUME_NOTED: Cell<bool> = const { Cell::new(false) };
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
        rest: Cell::default(),
        motion: Cell::new(Motion::at(NOTCH)),
        calm,
        fade: Cell::new(None),
        last_frame: Cell::new(Instant::now()),
        born: Instant::now(),
        dwell: Timer::default(),
        linger: Timer::default(),
        free: Timer::default(),
        sampling: Timer::default(),
        grace: Timer::default(),
        peek: Timer::default(),
        tick: Timer::default(),
        blink: Timer::default(),
        sampling_on: Cell::new(false),
        sampler: RefCell::new(sampler),
        spark: RefCell::default(),
        date: Cell::new(None),
        media,
        track: RefCell::new(None),
        timeline: Cell::new(None),
        volume: RefCell::new(None),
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
    for timer in [
        &live.dwell,
        &live.linger,
        &live.free,
        &live.sampling,
        &live.grace,
        &live.peek,
        &live.tick,
        &live.blink,
    ] {
        timer.stop();
    }
    live.volume.take();
    live.layered.frames(false);
    // Nothing is left to hide if this fails, because the window is dropped next.
    let _ = live.window.hide();
    drop(live);
    NOTE.set(String::new());
    VOLUME_NOTED.set(false);
    nyx_light::win::trim_memory();
}

fn bind(window: &IslandWindow) {
    let island = window.global::<Island>();
    let press = |button| move || with_live(|live| live.media.press(button));
    island.on_previous(press(Button::Previous));
    island.on_play_pause(press(Button::Toggle));
    island.on_next(press(Button::Next));
    island.on_set_volume(|percent| {
        with_live(|live| {
            let percent = percent.clamp(0, 100);
            if let Some(volume) = live.volume.borrow().as_ref() {
                live.window.global::<Island>().set_volume(percent);
                volume.set(percent);
            }
        });
    });
    island.on_settings(|| crate::shell::open(None));
}

fn with_live(f: impl FnOnce(&Live)) {
    if let Some(live) = live() {
        f(&live);
    }
}

/// What the island shows now.
fn view(live: &Live) -> IslandState {
    if live.hover.get().state() == IslandState::Panel {
        IslandState::Panel
    } else {
        live.rest.get().view()
    }
}

fn shape(view: IslandState) -> Shape {
    match view {
        IslandState::Compact => COMPACT,
        IslandState::Peek => PEEK,
        IslandState::Panel => PANEL,
        _ => NOTCH,
    }
}

/// The view's number in `Island.view`.
fn index(view: IslandState) -> i32 {
    match view {
        IslandState::Compact => 1,
        IslandState::Peek => 2,
        IslandState::Panel => 3,
        _ => 0,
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

/// Starts the shape towards the panel, or back to what rests.
fn fold(live: &Live, open: bool) {
    debug_assert_eq!(live.hover.get().state() == IslandState::Panel, open);
    live.dwell.stop();
    live.linger.stop();
    live.free.stop();
    let target = view(live);
    let island = live.window.global::<Island>();
    // Reduced motion keeps the content while it fades out, and starts clear when it opens.
    if open || !live.calm {
        island.set_view(index(target));
    }
    if live.calm && open {
        island.set_fade(0.0);
    }
    island.set_strip(!open);
    live.layered.take_escape(open);
    let mut motion = live.motion.get();
    motion.aim(shape(target), open);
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
    run_frames(live);
}

/// The closed island changed what it shows: the bar came or went, or a peek.
fn rest_changed(live: &Live) {
    let target = live.rest.get().view();
    let island = live.window.global::<Island>();
    // The panel lands on the new rest when it closes; so does a fade that is running.
    let resting = live.hover.get().state() != IslandState::Panel && live.fade.get().is_none();
    if !resting || island.get_view() == index(target) {
        schedule(live);
        return;
    }
    live.free.stop();
    island.set_view(index(target));
    let mut motion = live.motion.get();
    motion.aim(shape(target), target != IslandState::Notch);
    if live.calm {
        motion.snap();
    }
    live.motion.set(motion);
    run_frames(live);
}

fn run_frames(live: &Live) {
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
        let island = live.window.global::<Island>();
        island.set_fade(opacity);
        if t < 1.0 {
            moving = true;
        } else {
            live.fade.set(None);
            if fade.closing {
                // What rests may have changed while the panel faded.
                let target = view(live);
                motion.aim(shape(target), false);
                motion.snap();
                island.set_view(index(target));
                island.set_fade(1.0);
                schedule(live);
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
    if view(live) == IslandState::Notch {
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

/// Runs what the visible view needs and nothing else: numbers, volume and blinking only while the
/// panel is open, the clock while the panel or the bar shows.
fn schedule(live: &Live) {
    let covered = front::covered();
    let shown = if covered {
        IslandState::Notch
    } else {
        view(live)
    };
    let open = shown == IslandState::Panel;
    let island = live.window.global::<Island>();
    if live.sampling_on.replace(open) != open {
        if open {
            live.sampler.borrow_mut().begin();
            live.sampling
                .start(TimerMode::Repeated, SAMPLE_EVERY, || with_live(sample));
            listen_volume(live);
            blink_later(live);
        } else {
            live.sampling.stop();
            live.sampler.borrow_mut().rest();
            live.spark.borrow_mut().clear();
            island.set_spark("".into());
            live.volume.take();
            live.blink.stop();
            island.set_blink(false);
        }
    }
    if matches!(shown, IslandState::Panel | IslandState::Compact) {
        tick(live);
    } else {
        live.tick.stop();
    }
}

fn sample(live: &Live) {
    let island = live.window.global::<Island>();
    let (now, drive) = {
        let mut sampler = live.sampler.borrow_mut();
        let now = sampler.full();
        (now, sampler.drive().to_owned())
    };
    if let Some(cpu) = now.cpu {
        live.spark.borrow_mut().push(cpu);
    }
    island.set_cpu(system::percent(now.cpu).into());
    island.set_cpu_level(system::level(now.cpu));
    island.set_ghz(system::ghz(now.ghz).into());
    island.set_spark(live.spark.borrow().path(SPARK_BOX.0, SPARK_BOX.1).into());
    let ram = system::share(now.ram);
    island.set_ram(system::percent(ram).into());
    island.set_ram_level(system::level(ram));
    island.set_ram_share(ram.unwrap_or(0.0) / 100.0);
    island.set_ram_detail(system::memory(now.ram).into());
    let disk = system::share(now.disk);
    island.set_disk(system::percent(disk).into());
    island.set_disk_level(system::level(disk));
    island.set_disk_share(disk.unwrap_or(0.0) / 100.0);
    island.set_disk_detail(system::disk(&drive, now.disk).into());
}

/// Shows the time and the track's time, and wakes again when either changes.
fn tick(live: &Live) {
    let island = live.window.global::<Island>();
    let now = clock::now();
    let clock = clock::hhmm(now);
    if island.get_clock() != clock.as_str() {
        island.set_clock(clock.into());
    }
    let date = (now.year, now.month, now.day);
    if live.date.replace(Some(date)) != Some(date) {
        let (week, today) = clock::week(now.year, now.month, now.day);
        let week: Vec<i32> = week.iter().map(|&d| d as i32).collect();
        island.set_week(ModelRc::new(VecModel::from(week)));
        island.set_today(today as i32);
        island.set_month(clock::month_name(now.month).into());
        island.set_year(now.year.to_string().into());
    }
    let running = live.timeline.get().is_some_and(|t| t.running);
    show_time(live);
    live.tick.start(
        TimerMode::SingleShot,
        clock::next_tick(now, running),
        || with_live(tick),
    );
}

fn show_time(live: &Live) {
    let island = live.window.global::<Island>();
    let Some(t) = live.timeline.get() else {
        island.set_elapsed("00:00".into());
        island.set_total("—".into());
        island.set_progress(0.0);
        return;
    };
    let moved = if t.running {
        t.read.elapsed()
    } else {
        Duration::ZERO
    };
    let at = (t.position + moved).min(t.length);
    island.set_elapsed(clock::mmss(at).into());
    island.set_total(if t.length.is_zero() {
        "—".into()
    } else {
        clock::mmss(t.length).into()
    });
    let share = if t.length.is_zero() {
        0.0
    } else {
        at.as_secs_f32() / t.length.as_secs_f32()
    };
    island.set_progress(share);
}

/// Closes the eyes after a random 2.5 to 6 seconds, for [`BLINK`], and opens them again.
fn blink_later(live: &Live) {
    let jitter = std::collections::hash_map::RandomState::new().hash_one(live.born.elapsed());
    let gap = Duration::from_millis(2500 + jitter % 3500);
    live.blink.start(TimerMode::SingleShot, gap, || {
        with_live(|live| {
            live.window.global::<Island>().set_blink(true);
            live.blink.start(TimerMode::SingleShot, BLINK, || {
                with_live(|live| {
                    live.window.global::<Island>().set_blink(false);
                    blink_later(live);
                });
            });
        });
    });
}

fn listen_volume(live: &Live) {
    match Volume::start(heard) {
        Ok(volume) => {
            live.volume.replace(Some(volume));
        }
        Err(e) => volume_failed(live, &e.to_string()),
    }
}

fn heard(generation: u64, heard: volume::Heard) {
    // Fails only while the app quits.
    let _ = slint::invoke_from_event_loop(move || {
        with_live(|live| {
            let current = live.volume.borrow().as_ref().map(Volume::generation);
            if current != Some(generation) {
                return;
            }
            match heard {
                Ok(percent) => live.window.global::<Island>().set_volume(percent),
                Err(e) => volume_failed(live, &e),
            }
        });
    });
}

/// Shows no volume, and tells the settings page once why.
fn volume_failed(live: &Live, why: &str) {
    live.window.global::<Island>().set_volume(-1);
    if !VOLUME_NOTED.replace(true) {
        NOTE.with_borrow_mut(|note| {
            if !note.is_empty() {
                note.push('\n');
            }
            note.push_str(&format!("Ses düzeyi okunamadı: {why}"));
        });
    }
}

fn covered(covered: bool) {
    let Some(live) = live() else { return };
    live.layered.cover(covered);
    if covered {
        let mut rest = live.rest.get();
        rest.hide();
        live.rest.set(rest);
        live.peek.stop();
        step(&live, Input::Hide);
    }
    rest_changed(&live);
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
            let key = now.as_ref().map(|n| (n.title.clone(), n.artist.clone()));
            let before = live.track.replace(Some(key.clone()));
            let new_track = key.is_some() && before.is_some_and(|before| before != key);
            live.timeline.set(now.as_ref().map(|n| Timeline {
                position: n.position,
                length: n.length,
                read: Instant::now(),
                running: n.playing,
            }));
            island.set_media(now.is_some());
            let now = now.unwrap_or_default();
            island.set_title(now.title.into());
            island.set_artist(now.artist.into());
            island.set_playing(now.playing);
            island.set_can_previous(now.can_previous);
            island.set_can_toggle(now.can_toggle);
            island.set_can_next(now.can_next);
            let quiet = live.hover.get().state() == IslandState::Panel || front::covered();
            let mut rest = live.rest.get();
            let arm = rest.media(now.playing, new_track, quiet);
            // A closed session has nothing for the bar to show, so it goes at once.
            if key.is_none() {
                rest.grace_over();
                live.grace.stop();
            }
            live.rest.set(rest);
            if arm.grace {
                live.grace.start(TimerMode::SingleShot, rest::GRACE, || {
                    with_live(|live| {
                        let mut rest = live.rest.get();
                        rest.grace_over();
                        live.rest.set(rest);
                        rest_changed(live);
                    });
                });
            }
            if arm.peek {
                live.peek.start(TimerMode::SingleShot, rest::PEEK, || {
                    with_live(|live| {
                        let mut rest = live.rest.get();
                        rest.peek_over();
                        live.rest.set(rest);
                        rest_changed(live);
                    });
                });
            }
            rest_changed(live);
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
        assert_eq!(outline(PANEL, false), (824.0, 136.0));
        assert_eq!(outline(PANEL, true), (824.0, 136.0));
        assert_eq!(outline(COMPACT, true), (418.0, 42.0));
    }

    #[test]
    fn the_margin_reaches_12_dip_around_the_panel() {
        let width = 824.0;
        assert!(near_panel(412.0, 100.0, width));
        assert!(near_panel(-12.0, 0.0, width));
        assert!(!near_panel(-12.5, 0.0, width));
        assert!(near_panel(836.0, 148.0, width));
        assert!(!near_panel(412.0, 148.5, width));
    }
}
