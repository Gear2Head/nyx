//! The desktop mascot that stays: between commands she rests, follows the pointer with her eyes,
//! waves, walks on the taskbar and the top edges of windows, dances while music plays, and can be
//! picked up and thrown. The moves themselves are [`nyx_mate`]'s; this puts them on the desktop.

use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

use nyx_light::ui::Island;
use nyx_mate::{Area, Around, Body, Idler, Ledge, Look, MateState, Scene, Tier, Trail, ledges};
use slint::{ComponentHandle, Timer, TimerMode};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        System::Threading::GetCurrentProcessId,
        UI::WindowsAndMessaging::{
            EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowThreadProcessId, IsIconic,
            IsWindowVisible, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
        },
    },
    core::BOOL,
};

use super::{NOTE, mate};
use crate::usage;

const TICK: Duration = Duration::from_millis(33);
/// How often she is brought back when a full-screen window or a new skin took her away.
const LOOK_AFTER: Duration = Duration::from_secs(1);
/// Ticks between two looks at where the windows are.
const SURVEY: u32 = 15;
const AWAY: Duration = Duration::from_secs(5 * 60);
const CHEER_MS: u64 = 2_000;
/// Her frame in DIP, and the narrowest edge she stands on.
const FRAME: f32 = 128.0;
const NARROWEST: f32 = 60.0;
/// Windows looked at, at most.
const MAX_WINDOWS: usize = 64;

struct Life {
    body: Option<Body>,
    idler: Idler,
    trail: Trail,
    bounds: Area,
    ledges: Vec<Ledge>,
    ticks: u32,
    /// What she shows, so a strip is decoded only when it changes.
    worn: Option<(Look, MateState, i32)>,
    cheer_until: u64,
    began: Instant,
    last: Instant,
}

impl Life {
    fn new() -> Life {
        let now = Instant::now();
        let seed = std::time::UNIX_EPOCH
            .elapsed()
            .map_or(1, |d| d.as_nanos() as u64);
        Life {
            body: None,
            idler: Idler::new(seed, 0),
            trail: Trail::default(),
            bounds: Area {
                left: 0.0,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
            },
            ledges: Vec::new(),
            ticks: 0,
            worn: None,
            cheer_until: 0,
            began: now,
            last: now,
        }
    }

    fn ms(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }
}

thread_local! {
    static KEEPER: Timer = Timer::default();
    static LIVING: Timer = Timer::default();
    static LIFE: RefCell<Life> = RefCell::new(Life::new());
}

/// Whether she stays; off, she leaves at once unless a command is on.
pub fn keep(on: bool) {
    if on {
        KEEPER.with(|t| t.start(TimerMode::Repeated, LOOK_AFTER, look_after));
        LIVING.with(|t| t.start(TimerMode::Repeated, TICK, tick));
    } else {
        KEEPER.with(Timer::stop);
        LIVING.with(Timer::stop);
        if mate::current().is_some_and(|mate| !mate.busy.get()) {
            mate::dismiss();
        }
    }
}

fn look_after() {
    if super::girl()
        && !super::covered_now()
        && mate::current().is_none()
        && let Err(e) = mate::summon()
    {
        NOTE.set(format!("Masaüstü maskotu açılamadı: {e}"));
    }
}

/// Plays with joy for a moment, after she was fed or played with.
pub fn cheer() {
    LIFE.with_borrow_mut(|life| life.cheer_until = life.ms() + CHEER_MS);
}

/// The pointer carries her through `at`, its place in physical pixels.
pub(super) fn carried(at: (i32, i32)) {
    LIFE.with_borrow_mut(|life| {
        let now = life.ms();
        life.trail.push(now, at.0 as f32, at.1 as f32);
        life.body = None;
    });
}

/// Let go at `feet`, she flies on as the pointer moved.
pub(super) fn thrown(feet: (f32, f32), scale: f32) {
    LIFE.with_borrow_mut(|life| {
        let (vx, vy) = life.trail.velocity(life.ms(), scale);
        life.trail = Trail::default();
        life.body = Some(Body {
            vx,
            vy,
            ..Body::at(feet.0, feet.1)
        });
        // Looks around again before she falls.
        life.ticks = 0;
    });
}

/// Her place was set from outside; she goes on from there.
pub(super) fn moved() {
    LIFE.with_borrow_mut(|life| {
        life.body = None;
        life.worn = None;
    });
}

fn music_plays() -> bool {
    super::live().is_some_and(|live| {
        let island = live.window.global::<Island>();
        island.get_media() && island.get_playing()
    })
}

fn tick() {
    let Some(mate) = mate::current() else {
        moved();
        return;
    };
    let held = mate.grab.get().is_some_and(|g| g.moved);
    if mate.busy.get() || mate.talking.get() || mate.motion.get().is_some() || held {
        LIFE.with_borrow_mut(|life| {
            life.worn = None;
            if !held {
                life.body = None;
            }
        });
        return;
    }
    mate.frames.stop();
    let scale = mate.layered.scale();
    let (width, height) = mate::pixels(scale);
    LIFE.with_borrow_mut(|life| {
        let now = Instant::now();
        let seconds = (now - life.last).as_secs_f32();
        life.last = now;
        let mut body = life.body.unwrap_or_else(|| {
            life.ticks = 0;
            let (x, y) = mate::seated(&mate);
            Body::at((x + width / 2) as f32, (y + height) as f32)
        });
        if life.ticks.is_multiple_of(SURVEY) {
            survey(life, &body, scale);
        }
        life.ticks = life.ticks.wrapping_add(1);
        body.step(seconds, scale, life.bounds, &life.ledges);
        let ms = life.ms();
        let flying = !body.resting(&life.ledges);
        let mut scene = life.idler.scene(
            ms,
            Around {
                music: music_plays(),
                away: usage::idle() > AWAY,
                cursor: mate::pointer().map(|(x, _)| (x as f32 - body.x) / scale),
            },
        );
        if flying {
            scene = still(MateState::Surprised, 1);
            life.idler.rest(ms);
        } else if ms < life.cheer_until {
            scene = still(MateState::Playful, (ms / 200 % 3) as u32);
        } else if scene.walk != 0 {
            if mate.calm {
                scene = still(MateState::Idle, 0);
            } else if !body.walk(scene.walk, seconds, scale, &life.ledges) {
                life.idler.turn();
            }
        }
        life.body = Some(body);
        show(&mate, life, &scene);
        let sway = if mate.calm { 0 } else { scene.sway };
        let top = life.bounds.top - FRAME * scale;
        let at = (
            body.x.round() as i32 - width / 2 + (sway as f32 * 3.0 * scale) as i32,
            body.y.round() as i32 - height,
        );
        mate::stand(&mate, at, top as i32);
    });
}

fn still(state: MateState, index: u32) -> Scene {
    Scene {
        state,
        index,
        gaze: 0,
        walk: 0,
        sway: 0,
        notes: false,
        waving: false,
    }
}

fn show(mate: &mate::Mate, life: &mut Life, scene: &Scene) {
    let look = usage::look();
    let key = (look, scene.state, scene.gaze);
    if life.worn != Some(key) {
        let manifest = mate.sprite.borrow().manifest().clone();
        match nyx_mate::dress(look, Tier::S64, &manifest, scene.state, scene.gaze) {
            Ok(strip) => mate::wear_strip(mate, strip),
            Err(e) => {
                NOTE.set(format!("Masaüstü maskotu çizilemedi: {e}"));
                return;
            }
        }
        let mut overlay: nyx_mate::ui::MateOverlay = scene.state.overlay().into();
        // While she dances the listening arcs would say she hears a command.
        overlay.arcs = false;
        mate.window.set_overlay(overlay);
        mate.window
            .set_anchors(manifest.clip(scene.state).anchors().into());
        life.worn = Some(key);
    }
    mate.window.set_frame_index(scene.index as i32);
    mate.window.set_frame_dy(
        mate.dy
            .borrow()
            .get(scene.index as usize)
            .copied()
            .unwrap_or(0),
    );
    mate.window.set_notes(scene.notes);
    mate.window.set_waving(scene.waving);
}

/// Reads the work area under her and the edges of the windows on it.
fn survey(life: &mut Life, body: &Body, scale: f32) {
    let under = (body.x as i32, body.y as i32 - 1);
    let Some(work) = mate::work_at(under) else {
        return;
    };
    let work = Area {
        left: work.left as f32,
        top: work.top as f32,
        right: work.right as f32,
        bottom: work.bottom as f32,
    };
    let half = FRAME * scale / 2.0;
    life.bounds = Area {
        left: work.left + half,
        top: work.top + FRAME * scale,
        right: work.right - half,
        bottom: work.bottom,
    };
    life.ledges = ledges(work, &windows(), FRAME * scale, NARROWEST * scale);
}

/// The other programs' windows on screen, the topmost first.
fn windows() -> Vec<Area> {
    unsafe extern "system" fn add(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the list below, alive for the whole enumeration.
        let list = unsafe { &mut *(data.0 as *mut Vec<Area>) };
        list.extend(edge(hwnd));
        BOOL::from(list.len() < MAX_WINDOWS)
    }
    let mut list: Vec<Area> = Vec::new();
    // SAFETY: the callback only pushes into `list`, which outlives the call. Stopping early is
    // reported as an error, and what was found still serves.
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&mut list as *mut Vec<Area> as isize)) };
    list
}

/// A window's frame, when it is one she could stand on or be hidden by.
fn edge(hwnd: HWND) -> Option<Area> {
    // SAFETY: plain queries on a handle; a window that went away only makes them fail.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut owner = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if owner == GetCurrentProcessId() || style & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0) != 0
        {
            return None;
        }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
        .ok()?;
        let mut rect = RECT::default();
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        )
        .ok()?;
        (cloaked == 0).then_some(Area {
            left: rect.left as f32,
            top: rect.top as f32,
            right: rect.right as f32,
            bottom: rect.bottom as f32,
        })
    }
}
