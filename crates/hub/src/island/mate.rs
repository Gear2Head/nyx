//! The desktop mate: with the girl skin on, she drops out of the notch when a command begins,
//! shows what was said and Nyx's answer in bubbles, and climbs back [`STAY`] after Nyx went idle.
//! Gone, nothing of her is left: no window, no timer, no strip.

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

use super::{
    NOTE, girl,
    girl::Sprite,
    layered::{self, Event, Layered},
};
use crate::platform;

/// Her window in DIP: the bubbles over her and her 128 DIP frame at the bottom.
pub const SIZE: (f32, f32) = (260.0, 360.0);
/// How long she falls, and the share of it before she lands and bounces.
pub(super) const FALL: Duration = Duration::from_millis(650);
const LAND: f32 = 0.7;
/// How high the bounce lifts her, in DIP.
const BOUNCE: f32 = 10.0;
const CLIMB: Duration = Duration::from_millis(420);
/// How long she stays once Nyx is idle.
const STAY: Duration = Duration::from_secs(6);
/// DIP per pixel of her 64 tier.
pub(super) const ZOOM: f32 = 2.0;
/// The most of what was said and of the answer a bubble shows, in characters.
pub(super) const MAX_SAID: usize = 80;
pub(super) const MAX_REPLY: usize = 120;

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
    calm: bool,
}

thread_local! {
    static MATE: RefCell<Option<Rc<Mate>>> = const { RefCell::new(None) };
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
    if !line.is_empty() {
        mate.window.set_reply_text(cut(line, MAX_REPLY).into());
    }
    let shown = mate
        .sprite
        .borrow_mut()
        .show(girl::clip(state), Instant::now());
    animate(&mate, shown);
    match stay(state) {
        Some(wait) => mate.stay.start(TimerMode::SingleShot, wait, leave),
        None => {
            mate.stay.stop();
            // A new command while she climbs brings her down again.
            if matches!(mate.motion.get(), Some((Move::Climb, _))) {
                start(&mate, Move::Fall);
            }
        }
    }
}

/// What was heard, in her upper bubble.
pub fn said(text: &str) {
    if let Some(mate) = current() {
        mate.window.set_user_text(cut(text, MAX_SAID).into());
    }
}

/// A full-screen window came; she goes at once.
pub fn covered(covered: bool) {
    if covered {
        dismiss();
    }
}

/// Takes her away at once, for the crescent skin, a full-screen window or the end.
pub fn dismiss() {
    let Some(mate) = MATE.take() else { return };
    mate.frames.stop();
    mate.stay.stop();
    mate.layered.frames(false);
    // Nothing is left to hide if this fails, because the window is dropped next.
    let _ = mate.window.hide();
    drop(mate);
    nyx_light::win::trim_memory();
}

fn summon() -> Result<Rc<Mate>, String> {
    let monitor = foreground::primary_monitor();
    let area = foreground::monitor_rect(monitor).ok_or("ekran bulunamadı")?;
    let scale = super::dpi(monitor) as f32 / 96.0;
    let (width, _) = layered::pixels(scale, SIZE);
    let origin = (
        area.left + (area.right - area.left - width as i32) / 2,
        area.top,
    );
    let layered = Layered::mate(scale, origin, SIZE, on_event)?;
    let window = platform::island(layered.clone(), MateWindow::new).map_err(|e| e.to_string())?;
    // Surprised as she drops, then she listens.
    let (mut sprite, sheet) =
        Sprite::new(Tier::S64, MateState::Surprised, Instant::now()).map_err(|e| e.to_string())?;
    let size = sprite.size() as i32;
    window.set_frame_w(size);
    window.set_frame_h(size);
    // Whole physical pixels keep her crisp.
    let scale = layered.scale();
    window.set_px((ZOOM * scale).round().max(1.0) / scale);
    window.set_sheet(sheet);
    let shown = sprite.show(MateState::Listening, Instant::now());
    window.on_clicked(crate::voice::mic);
    window.show().map_err(|e| e.to_string())?;
    layered.show_box(SIZE.0, SIZE.1);
    let mate = Rc::new(Mate {
        window,
        layered,
        sprite: RefCell::new(sprite),
        frames: Timer::default(),
        stay: Timer::default(),
        motion: Cell::new(None),
        calm: !nyx_light::win::animations_enabled(),
    });
    MATE.set(Some(mate.clone()));
    wear(&mate);
    animate(&mate, shown);
    if !mate.calm {
        start(&mate, Move::Fall);
    }
    Ok(mate)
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
                    let shown = mate.sprite.borrow_mut().tick(Instant::now());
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
        start(&mate, Move::Climb);
    }
}

fn on_event(event: Event) -> bool {
    match (event, current()) {
        (Event::Frame, Some(mate)) => frame(&mate),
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
            // Not from inside her own window's message.
            Timer::single_shot(Duration::ZERO, dismiss);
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
    fn long_words_are_cut_by_characters() {
        assert_eq!(cut("Işıkları aç", 80), "Işıkları aç");
        assert_eq!(cut("çok uzun", 3), "çok…");
        assert_eq!(cut("", 3), "");
        assert_eq!(cut("abc", 3), "abc");
    }
}
