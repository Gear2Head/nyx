//! The desktop mate: with the girl skin on, she drops out of the notch when a command begins,
//! shows what was said and Nyx's answer in bubbles, and climbs back [`STAY`] after Nyx went idle.
//! Gone, nothing of her is left: no window, no timer, no strip. Dragged elsewhere, she comes
//! down there from then on; a double-click sends her back under the island.

use std::{
    cell::{Cell, RefCell},
    f32::consts::PI,
    rc::Rc,
    time::{Duration, Instant},
};

use lantern_game::foreground;
use nyx_light::ui::NyxState;
use nyx_mate::{MateState, Tier, ui::MateWindow};
use slint::{ComponentHandle, Timer, TimerMode};
use windows::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO},
    UI::WindowsAndMessaging::GetCursorPos,
};

use super::{
    NOTE, front, girl,
    girl::Sprite,
    layered::{self, Event, Layered},
};
use crate::platform;

/// Her window in DIP: room for the voice pill, the bubbles over her head and her 128 DIP frame at
/// the bottom, so she sits just under the island.
pub const SIZE: (f32, f32) = (216.0, 290.0);
/// The gap between the lower bubble and the top of her head, in DIP.
const GAP: f32 = 6.0;
/// How long she falls, and the share of it before she lands and bounces.
pub(super) const FALL: Duration = Duration::from_millis(650);
const LAND: f32 = 0.7;
/// How high the bounce lifts her, in DIP.
const BOUNCE: f32 = 10.0;
const CLIMB: Duration = Duration::from_millis(420);
/// How long she stays once Nyx is idle.
const STAY: Duration = Duration::from_secs(6);
/// DIP per pixel of her 64 tier.
const ZOOM: f32 = 2.0;
/// The most of what was said and of the answer a bubble shows, in characters.
pub(super) const MAX_SAID: usize = 60;
pub(super) const MAX_REPLY: usize = 90;
/// How far the pointer moves, in DIP, before a press on her is a drag and no longer a click.
const SLOP: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Move {
    Fall,
    Climb,
}

struct Mate {
    window: MateWindow,
    layered: Rc<Layered>,
    sprite: RefCell<Sprite>,
    /// Her next animation frame.
    frames: Timer,
    /// Sends her back once Nyx stayed idle.
    stay: Timer,
    motion: Cell<Option<(Move, Instant)>>,
    /// She is on her way up after her stay; a new command calls her back.
    leaving: Cell<bool>,
    /// Tells her of full-screen windows while the island, which otherwise does, is off.
    watch: RefCell<Option<front::Watch>>,
    calm: bool,
    /// The press on her: where the pointer and her window were, and whether it became a drag.
    grab: Cell<Option<Grab>>,
}

#[derive(Clone, Copy)]
struct Grab {
    pointer: (i32, i32),
    origin: (i32, i32),
    moved: bool,
}

thread_local! {
    static MATE: RefCell<Option<Rc<Mate>>> = const { RefCell::new(None) };
    /// Where the user left her, from `hub.json`; see [`crate::settings::HubPrefs::mate_at`].
    static AT: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
}

fn current() -> Option<Rc<Mate>> {
    MATE.with_borrow(Clone::clone)
}

/// Whether a voice state brings her down: a command begins, the girl is on and nothing
/// full-screen is in front.
fn summons(state: NyxState, girl: bool, covered: bool) -> bool {
    state == NyxState::Listening && girl && !covered
}

/// How long she waits before she climbs back; only an idle Nyx sends her off.
fn stay(state: NyxState) -> Option<Duration> {
    (state == NyxState::Idle).then_some(STAY)
}

/// What a voice state does to her when she may be leaving: whether she still leaves, and whether
/// she has to fall back down.
fn turn(leaving: bool, state: NyxState) -> (bool, bool) {
    match stay(state) {
        Some(_) => (leaving, false),
        None => (false, leaving),
    }
}

/// The new text of her answer bubble, or `None` to keep it: a new command clears the old answer.
fn reply(state: NyxState, line: &str) -> Option<String> {
    (state == NyxState::Listening || !line.is_empty()).then(|| cut(line, MAX_REPLY))
}

/// Whether she needs full-screen hooks of her own: only while shown and the island is off.
fn own_watch(shown: bool, island: bool) -> bool {
    shown && !island
}

/// How far above her seat she is `t` into `motion`, in a window `height` DIP tall, and whether
/// the motion goes on.
pub(super) fn lift(motion: Move, t: Duration, height: f32) -> (f32, bool) {
    match motion {
        Move::Fall => {
            let u = t.as_secs_f32() / FALL.as_secs_f32();
            if u >= 1.0 {
                (0.0, false)
            } else if u < LAND {
                let v = u / LAND;
                (height * (1.0 - v * v), true)
            } else {
                let v = (u - LAND) / (1.0 - LAND);
                (BOUNCE * (v * PI).sin(), true)
            }
        }
        Move::Climb => {
            let u = (t.as_secs_f32() / CLIMB.as_secs_f32()).min(1.0);
            (height * u * u, u < 1.0)
        }
    }
}

/// Where her window's top-left corner goes for a `share` of the free room in `work`, in physical
/// pixels; shares outside 0..1 are pulled in, so she is always whole on screen.
pub(super) fn spot(work: RECT, size: (i32, i32), share: (f32, f32)) -> (i32, i32) {
    let along = |lo: i32, hi: i32, len: i32, share: f32| {
        let share = if share.is_nan() {
            0.5
        } else {
            share.clamp(0.0, 1.0)
        };
        lo + ((hi - lo - len).max(0) as f32 * share).round() as i32
    };
    (
        along(work.left, work.right, size.0, share.0),
        along(work.top, work.bottom, size.1, share.1),
    )
}

/// The share of the free room in `work` her window at `origin` stands at; the reverse of [`spot`].
pub(super) fn share(work: RECT, size: (i32, i32), origin: (i32, i32)) -> (f32, f32) {
    let along = |lo: i32, hi: i32, len: i32, at: i32| {
        let room = hi - lo - len;
        if room > 0 {
            ((at - lo) as f32 / room as f32).clamp(0.0, 1.0)
        } else {
            0.5
        }
    };
    (
        along(work.left, work.right, size.0, origin.0),
        along(work.top, work.bottom, size.1, origin.1),
    )
}

/// At most `max` characters of `text`, with an ellipsis when cut.
pub(super) fn cut(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if text.chars().nth(max).is_some() {
        out.push('…');
    }
    out
}

/// Shows what Nyx's voice does on her, and brings her down as a command begins.
pub fn voice(state: NyxState, line: &str) {
    let mate = match current() {
        Some(mate) => mate,
        None if summons(state, super::girl(), super::covered_now()) => match summon() {
            Ok(mate) => mate,
            Err(e) => {
                NOTE.set(format!("Masaüstü maskotu açılamadı: {e}"));
                return;
            }
        },
        None => return,
    };
    if state == NyxState::Listening {
        mate.window.set_user_text("".into());
    }
    if let Some(text) = reply(state, line) {
        mate.window.set_reply_text(text.into());
    }
    let shown = mate
        .sprite
        .borrow_mut()
        .show(girl::clip(state), Instant::now());
    animate(&mate, shown);
    let (leaving, back) = turn(mate.leaving.get(), state);
    mate.leaving.set(leaving);
    match stay(state) {
        // Already on her way up, she is not sent again.
        Some(wait) if !leaving => mate.stay.start(TimerMode::SingleShot, wait, leave),
        Some(_) => {}
        None => mate.stay.stop(),
    }
    // A new command while she climbs, or after she climbed out of sight, brings her down again.
    if back {
        start(&mate, Move::Fall);
    }
}

/// What was heard, in her upper bubble.
pub fn said(text: &str) {
    if let Some(mate) = current() {
        mate.window.set_user_text(cut(text, MAX_SAID).into());
    }
}

/// Where the user left her last time, read with the island's other choices.
pub fn remember(at: Option<(f32, f32)>) {
    AT.set(at);
}

/// A full-screen window came; she goes at once.
pub fn covered(covered: bool) {
    if covered {
        dismiss();
    }
}

/// The island starts its own full-screen hooks, which tell her too; hers go first, since both
/// share the one slot.
pub fn release_watch() {
    if let Some(mate) = current() {
        mate.watch.take();
    }
}

/// The island stopped; while she shows she watches for full-screen windows herself.
pub fn watch_alone() {
    if let Some(mate) = current()
        && own_watch(true, super::live().is_some())
        && mate.watch.borrow().is_none()
    {
        mate.watch.replace(front::Watch::start(alone_covered));
    }
}

fn alone_covered(covered: bool) {
    crate::voice::covered(covered);
    self::covered(covered);
}

/// Takes her away at once, for the crescent skin, a full-screen window or the end.
pub fn dismiss() {
    let Some(mate) = MATE.take() else { return };
    mate.frames.stop();
    mate.stay.stop();
    mate.watch.take();
    mate.layered.frames(false);
    // Nothing is left to hide if this fails, because the window is dropped next.
    let _ = mate.window.hide();
    drop(mate);
    nyx_light::win::trim_memory();
}

/// Her window's place on the primary monitor and its scale: where the user left her, or just
/// under the island.
fn place() -> Result<((i32, i32), f32), String> {
    let monitor = foreground::primary_monitor();
    let area = foreground::monitor_rect(monitor).ok_or("ekran bulunamadı")?;
    let scale = super::dpi(monitor) as f32 / 96.0;
    let (width, height) = layered::pixels(scale, SIZE);
    let size = (width as i32, height as i32);
    let origin = match (AT.get(), work_area(monitor)) {
        (Some(at), Some(work)) => spot(work, size, at),
        _ => (area.left + (area.right - area.left - size.0) / 2, area.top),
    };
    Ok((origin, scale))
}

/// The monitor without the taskbar, in physical pixels, or `None` once it is unplugged.
fn work_area(monitor: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a live local of the given size.
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info.rcWork)
}

fn pointer() -> Option<(i32, i32)> {
    let mut at = POINT::default();
    // SAFETY: `at` is a live local.
    unsafe { GetCursorPos(&mut at) }.ok()?;
    Some((at.x, at.y))
}

fn grabbed() {
    let Some(mate) = current() else { return };
    let grab = pointer().map(|pointer| Grab {
        pointer,
        origin: mate.layered.origin(),
        moved: false,
    });
    mate.grab.set(grab);
}

/// Her window follows the pointer once it left the slop, kept whole on the work area.
fn dragged() {
    let Some(mate) = current() else { return };
    let (Some(mut grab), Some(now)) = (mate.grab.get(), pointer()) else {
        return;
    };
    let (dx, dy) = (now.0 - grab.pointer.0, now.1 - grab.pointer.1);
    let slop = SLOP * mate.layered.scale();
    grab.moved |= (dx as f32).hypot(dy as f32) > slop;
    mate.grab.set(Some(grab));
    let Some(work) = work_area(foreground::primary_monitor()) else {
        return;
    };
    if grab.moved {
        let size = size(&mate);
        let wanted = (grab.origin.0 + dx, grab.origin.1 + dy);
        mate.layered
            .move_to(spot(work, size, share(work, size, wanted)));
    }
}

/// A drag that ended is kept for the next time she comes down.
fn dropped() {
    let Some(mate) = current() else { return };
    if !mate.grab.get().is_some_and(|g| g.moved) {
        return;
    }
    let Some(work) = work_area(foreground::primary_monitor()) else {
        return;
    };
    keep(Some(share(work, size(&mate), mate.layered.origin())));
}

/// A press that did not drag her asks Nyx to listen.
fn clicked() {
    if current().is_some_and(|mate| !mate.grab.get().is_some_and(|g| g.moved)) {
        crate::voice::mic();
    }
}

/// Sends her back under the island and forgets where she was left.
fn reset() {
    keep(None);
    if let (Some(mate), Ok((origin, _))) = (current(), place()) {
        mate.layered.move_to(origin);
    }
}

fn keep(at: Option<(f32, f32)>) {
    AT.set(at);
    if let Err(e) = super::save(|prefs| prefs.mate_at = at) {
        NOTE.set(e);
    }
}

fn size(mate: &Mate) -> (i32, i32) {
    let (w, h) = layered::pixels(mate.layered.scale(), SIZE);
    (w as i32, h as i32)
}

fn summon() -> Result<Rc<Mate>, String> {
    let (origin, scale) = place()?;
    let layered = Layered::mate(scale, origin, SIZE, on_event)?;
    let window = platform::island(layered.clone(), MateWindow::new).map_err(|e| e.to_string())?;
    // Surprised as she drops, then she listens.
    let (mut sprite, sheet) =
        Sprite::new(Tier::S64, MateState::Surprised, Instant::now()).map_err(|e| e.to_string())?;
    fit(&window, &sprite, layered.scale());
    window.set_sheet(sheet);
    let shown = sprite.show(MateState::Listening, Instant::now());
    window.on_clicked(clicked);
    window.on_grabbed(grabbed);
    window.on_dragged(dragged);
    window.on_dropped(dropped);
    window.on_reset(reset);
    window.show().map_err(|e| e.to_string())?;
    layered.show_box(SIZE.0, SIZE.1);
    let mate = Rc::new(Mate {
        window,
        layered,
        sprite: RefCell::new(sprite),
        frames: Timer::default(),
        stay: Timer::default(),
        motion: Cell::new(None),
        leaving: Cell::new(false),
        watch: RefCell::new(None),
        calm: !nyx_light::win::animations_enabled(),
        grab: Cell::new(None),
    });
    MATE.set(Some(mate.clone()));
    watch_alone();
    wear(&mate);
    animate(&mate, shown);
    if !mate.calm {
        start(&mate, Move::Fall);
    }
    Ok(mate)
}

/// Sizes her for a monitor of `scale` and puts the bubbles just over her head.
pub(super) fn fit(window: &MateWindow, sprite: &Sprite, scale: f32) {
    let size = sprite.size() as i32;
    window.set_frame_w(size);
    window.set_frame_h(size);
    // Whole physical pixels keep her crisp; rounded down, she never outgrows her window.
    let px = (ZOOM * scale).floor().max(1.0) / scale;
    window.set_px(px);
    // Her head stands this far down her frame.
    let head = sprite.manifest().clip(MateState::Idle).anchors().head_top[1];
    window.set_head_room(GAP - head as f32 * px);
    // The bubbles' Press Start 2P, with its Turkish letters, from google/fonts ofl/pressstart2p,
    // sha256 034c77f1f05ec89421e4a63f0e3a4ca1ecf852cc6d2bf611f126f275728e017d, SIL OFL 1.1
    // (crates/mate/assets/fonts/OFL.txt). It is drawn on an 8 px grid of whole physical pixels.
    window.set_text_px(text_px(scale));
}

/// DIP per pixel of the bubbles' 8 px font: whole physical pixels, as near one DIP as they get.
pub(super) fn text_px(scale: f32) -> f32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    scale.round().max(1.0) / scale
}

/// Her marks and anchors for the clip that shows.
fn wear(mate: &Mate) {
    let sprite = mate.sprite.borrow();
    let state = sprite.state();
    mate.window.set_overlay(state.overlay().into());
    mate.window
        .set_anchors(sprite.manifest().clip(state).anchors().into());
}

/// Shows a new strip if the clip changed, the frame, and waits for the next one.
fn animate(mate: &Mate, shown: Result<Option<slint::Image>, nyx_mate::ManifestError>) {
    match shown {
        Ok(Some(sheet)) => {
            mate.window.set_sheet(sheet);
            wear(mate);
        }
        Ok(None) => {}
        // The bundled sheets are tested; should one still fail, she leaves rather than freeze.
        Err(e) => {
            NOTE.set(format!("Masaüstü maskotu çizilemedi: {e}"));
            Timer::single_shot(Duration::ZERO, dismiss);
            return;
        }
    }
    let sprite = mate.sprite.borrow();
    let (index, dy) = sprite.frame();
    mate.window.set_frame_index(index);
    mate.window.set_frame_dy(dy);
    match sprite.next_due() {
        Some(due) => {
            let wait = due.saturating_duration_since(Instant::now());
            mate.frames.start(TimerMode::SingleShot, wait, || {
                if let Some(mate) = current() {
                    let shown = {
                        let mut sprite = mate.sprite.borrow_mut();
                        sprite.speak(crate::speech::level());
                        sprite.tick(Instant::now())
                    };
                    animate(&mate, shown);
                }
            });
        }
        None => mate.frames.stop(),
    }
}

fn start(mate: &Mate, motion: Move) {
    mate.motion.set(Some((motion, Instant::now())));
    let (lift, _) = lift(motion, Duration::ZERO, SIZE.1);
    mate.window.set_drop(-lift);
    mate.layered.frames(true);
}

fn leave() {
    let Some(mate) = current() else { return };
    if mate.calm {
        dismiss();
    } else {
        mate.leaving.set(true);
        start(&mate, Move::Climb);
    }
}

fn on_event(event: Event) -> bool {
    match (event, current()) {
        (Event::Frame, Some(mate)) => frame(&mate),
        // Her place and scale belong to the old monitors; the next command brings her to the
        // new ones. Not from inside her own window's message.
        (Event::Display, Some(_)) => {
            Timer::single_shot(Duration::ZERO, dismiss);
            false
        }
        _ => false,
    }
}

/// One display frame of her fall or climb; answers whether she still moves.
fn frame(mate: &Mate) -> bool {
    let Some((motion, began)) = mate.motion.get() else {
        return false;
    };
    let (lift, going) = lift(motion, began.elapsed(), SIZE.1);
    mate.window.set_drop(-lift);
    if !going {
        mate.motion.set(None);
        if motion == Move::Climb {
            // Not from inside her own window's message; a command in between keeps her.
            Timer::single_shot(Duration::ZERO, || {
                if current().is_some_and(|mate| mate.leaving.get()) {
                    dismiss();
                }
            });
        }
    }
    going
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_command_beginning_with_the_girl_on_and_nothing_in_front_summons() {
        assert!(summons(NyxState::Listening, true, false));
        assert!(!summons(NyxState::Listening, false, false));
        assert!(!summons(NyxState::Listening, true, true));
        for state in [
            NyxState::Idle,
            NyxState::Thinking,
            NyxState::Happy,
            NyxState::Error,
        ] {
            assert!(!summons(state, true, false), "{state:?}");
        }
    }

    #[test]
    fn only_idle_sends_her_off_after_six_seconds() {
        assert_eq!(stay(NyxState::Idle), Some(Duration::from_secs(6)));
        for state in [
            NyxState::Listening,
            NyxState::Thinking,
            NyxState::Speaking,
            NyxState::Happy,
            NyxState::Error,
        ] {
            assert_eq!(stay(state), None, "{state:?}");
        }
    }

    #[test]
    fn she_falls_from_above_lands_bounces_once_and_sits() {
        let h = SIZE.1;
        assert_eq!(lift(Move::Fall, Duration::ZERO, h), (h, true));
        let mut last = h;
        let mut peak: f32 = 0.0;
        for ms in (10..FALL.as_millis() as u64).step_by(10) {
            let (y, going) = lift(Move::Fall, Duration::from_millis(ms), h);
            assert!(going && (0.0..=h).contains(&y), "{ms} {y}");
            if ms as f32 <= FALL.as_millis() as f32 * LAND {
                assert!(y <= last, "falls without stopping at {ms}");
                last = y;
            } else {
                peak = peak.max(y);
            }
        }
        assert!(peak > BOUNCE * 0.9 && peak <= BOUNCE, "{peak}");
        assert_eq!(lift(Move::Fall, FALL, h), (0.0, false));
        assert_eq!(lift(Move::Fall, Duration::from_secs(60), h), (0.0, false));
    }

    #[test]
    fn she_climbs_out_of_sight_and_stops() {
        let h = SIZE.1;
        assert_eq!(lift(Move::Climb, Duration::ZERO, h), (0.0, true));
        let (mid, going) = lift(Move::Climb, CLIMB / 2, h);
        assert!(going && mid > 0.0 && mid < h / 2.0, "eases in: {mid}");
        assert_eq!(lift(Move::Climb, CLIMB, h), (h, false));
        assert_eq!(lift(Move::Climb, CLIMB * 9, h), (h, false));
    }

    #[test]
    fn a_command_while_she_leaves_calls_her_back_and_idle_does_not() {
        assert_eq!(turn(true, NyxState::Listening), (false, true));
        assert_eq!(turn(true, NyxState::Error), (false, true));
        assert_eq!(
            turn(true, NyxState::Idle),
            (true, false),
            "no second send-off"
        );
        assert_eq!(turn(false, NyxState::Listening), (false, false));
        assert_eq!(turn(false, NyxState::Idle), (false, false));
    }

    #[test]
    fn she_watches_full_screen_herself_only_while_shown_without_the_island() {
        assert!(own_watch(true, false));
        assert!(!own_watch(true, true));
        assert!(!own_watch(false, false));
        assert!(!own_watch(false, true));
    }

    #[test]
    fn a_new_command_clears_the_old_answer() {
        assert_eq!(reply(NyxState::Listening, ""), Some(String::new()));
        assert_eq!(
            reply(NyxState::Listening, "Dinliyorum…"),
            Some("Dinliyorum…".into())
        );
        assert_eq!(reply(NyxState::Happy, "Tamam."), Some("Tamam.".into()));
        assert_eq!(
            reply(NyxState::Idle, ""),
            None,
            "the answer stays while she waits"
        );
        let long = "a".repeat(MAX_REPLY + 5);
        assert_eq!(
            reply(NyxState::Error, &long).unwrap().chars().count(),
            MAX_REPLY + 1
        );
    }

    #[test]
    fn her_spot_is_kept_as_a_share_and_stays_whole_on_screen() {
        let work = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        let size = (216, 290);
        assert_eq!(spot(work, size, (0.0, 0.0)), (-1920, 0));
        assert_eq!(spot(work, size, (1.0, 1.0)), (-216, 750));
        assert_eq!(spot(work, size, (0.5, 0.5)), (-1068, 375));
        for (wild, want) in [
            ((-3.0, 9.0), (-1920, 750)),
            ((f32::NAN, f32::INFINITY), (-1068, 750)),
            ((f32::NEG_INFINITY, f32::NAN), (-1920, 375)),
        ] {
            assert_eq!(spot(work, size, wild), want, "{wild:?}");
        }
        for origin in [(-1920, 0), (-216, 750), (-1000, 123)] {
            assert_eq!(spot(work, size, share(work, size, origin)), origin);
        }
        // Dragged past an edge, she stops at it.
        assert_eq!(spot(work, size, share(work, size, (500, -80))), (-216, 0));
        // A new resolution keeps her side and height.
        let small = RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 680,
        };
        assert_eq!(
            spot(small, size, share(work, size, (-216, 750))),
            (1064, 390)
        );
        // A work area smaller than her window puts her at its middle.
        let tiny = RECT {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        assert_eq!(share(tiny, size, (7, 7)), (0.5, 0.5));
        assert_eq!(spot(tiny, size, (1.0, 0.0)), (0, 0));
    }

    #[test]
    fn the_bubble_font_lands_on_whole_pixels() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 3.0, 4.0] {
            let physical = text_px(scale) * scale;
            assert!((physical - physical.round()).abs() < 1e-4, "{scale}");
            assert!(physical >= 1.0 && text_px(scale) <= 1.34, "{scale}");
        }
        for wild in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(text_px(wild), 1.0, "{wild}");
        }
    }

    #[test]
    fn long_words_are_cut_by_characters() {
        assert_eq!(cut("Işıkları aç", 80), "Işıkları aç");
        assert_eq!(cut("çok uzun", 3), "çok…");
        assert_eq!(cut("", 3), "");
        assert_eq!(cut("abc", 3), "abc");
    }
}
