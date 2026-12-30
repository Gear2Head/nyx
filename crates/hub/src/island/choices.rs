//! The island's choices in Ayarlar: what the closed island tells, how the panel opens and closes,
//! the monitor, the care for OLED screens and whether screen capture sees it.

use std::{cell::RefCell, time::Duration};

use lantern_game::foreground;
use slint::TimerMode;
use windows::Win32::Graphics::Gdi::HMONITOR;

use super::{Live, extras, glass, hover::Rules, layered, mate, with_live};
use crate::settings::IslandChoices;

/// The closing times of the choice in Ayarlar, in seconds; 0 lets the island choose.
pub const STAYS: [u16; 4] = [0, 2, 10, 30];
/// A hand-edited closing time is no longer than this.
const LONGEST: u16 = 300;
/// How often the island moves for an OLED screen.
const DRIFT: Duration = Duration::from_secs(120);

thread_local! {
    static CHOICES: RefCell<IslandChoices> = RefCell::default();
}

/// Takes what was kept, before the island is made.
pub fn remember(choices: IslandChoices) {
    layered::hide(choices.hidden);
    nyx_clip::set_hidden(choices.hidden);
    CHOICES.set(choices);
}

pub fn get() -> IslandChoices {
    CHOICES.with_borrow(Clone::clone)
}

/// Changes the choices, has the island follow at once and keeps them.
pub fn change(edit: impl FnOnce(&mut IslandChoices)) -> Result<(), String> {
    let before = get();
    let mut now = before.clone();
    edit(&mut now);
    if now == before {
        return Ok(());
    }
    CHOICES.set(now.clone());
    let mut seen = Ok(());
    if now.hidden != before.hidden {
        nyx_clip::set_hidden(now.hidden);
        layered::hide(now.hidden);
        mate::follow_unseen();
        with_live(|live| {
            if !live.layered.follow_unseen() && now.hidden {
                seen = Err(SEEN.to_owned());
            }
        });
    }
    if now.glass != before.glass {
        with_live(|live| {
            if !live.layered.keep_out(now.glass) && now.glass {
                seen = Err(NO_GLASS.to_owned());
            }
            glass::follow(live);
        });
    }
    with_live(|live| {
        let mut hover = live.hover.get();
        hover.set_rules(rules());
        live.hover.set(hover);
        drift_later(live);
        extras::refresh(live);
    });
    if now.screen != before.screen {
        super::replace();
    }
    super::save(|prefs| prefs.island_choices = now).and(seen)
}

/// Said where Windows, older than 10 2004, cannot keep a window out of screen capture.
pub const SEEN: &str = "Bu Windows sürümü adayı ekran kaydından gizleyemiyor.";

/// Said where the glass would see the island itself.
pub const NO_GLASS: &str =
    "Bu Windows sürümünde cam arka plan yok; Windows 10 2004 ya da yenisi gerekir.";

/// Whether the blurred screen shows behind the open island.
pub fn glass() -> bool {
    CHOICES.with_borrow(|c| c.glass)
}

pub fn rules() -> Rules {
    CHOICES.with_borrow(|c| Rules {
        click: c.click,
        stay: (c.stay > 0).then(|| Duration::from_secs(c.stay.min(LONGEST).into())),
    })
}

/// The island's monitor: the chosen one while it is there, else the primary one.
pub fn monitor() -> HMONITOR {
    let chosen = CHOICES.with_borrow(|c| c.screen.clone());
    let found = (!chosen.is_empty())
        .then(mate::screens)
        .and_then(|all| all.into_iter().find(|s| s.name == chosen));
    found.map_or_else(foreground::primary_monitor, |s| s.monitor)
}

/// The monitors for the choice, as their device names and what to call them, and the place of the
/// island's own among them; the first, without a name, is whichever is the primary one.
pub fn screens() -> (Vec<(String, String)>, usize) {
    let mut all = vec![(String::new(), String::new())];
    all.extend(mate::screens().into_iter().map(|s| {
        let size = foreground::monitor_rect(s.monitor)
            .map(|r| (r.right - r.left, r.bottom - r.top))
            .unwrap_or_default();
        let called = called(&s.name, size);
        (s.name, called)
    }));
    let chosen = CHOICES.with_borrow(|c| all.iter().position(|(name, _)| *name == c.screen));
    (all, chosen.unwrap_or(0))
}

/// "2 · 1920×1080" for `\\.\DISPLAY2`.
fn called(device: &str, (width, height): (i32, i32)) -> String {
    let number = device.trim_start_matches(|c: char| !c.is_ascii_digit());
    format!("{number} · {width}×{height}")
}

/// Starts or ends the moves for an OLED screen.
pub(super) fn drift_later(live: &Live) {
    if CHOICES.with_borrow(|c| c.oled) {
        if !live.drift.running() {
            live.drift
                .start(TimerMode::Repeated, DRIFT, || with_live(drift));
        }
    } else {
        live.drift.stop();
        live.drifted.set(0);
        live.layered.move_to(live.place.1);
    }
}

/// Moves the island a pixel on, but not under the pointer.
fn drift(live: &Live) {
    if live.hover.get().inside() || super::asking() {
        return;
    }
    let at = live.drifted.get().wrapping_add(1);
    live.drifted.set(at);
    let (x, y) = live.place.1;
    live.layered.move_to((x + shift(at), y));
    // It was painted for the move; a resting notch gives its bitmap back again.
    super::rest(live);
}

/// Where the island is after `moves`, beside its place: sideways only, as it hangs from the edge.
fn shift(moves: u32) -> i32 {
    [0, 1, 0, -1][moves as usize % 4]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_drifts_a_pixel_at_a_time_and_comes_back() {
        let way: Vec<i32> = (0..9).map(shift).collect();
        assert_eq!(way, [0, 1, 0, -1, 0, 1, 0, -1, 0]);
    }

    #[test]
    fn a_monitor_is_called_by_its_number_and_size() {
        assert_eq!(called(r"\\.\DISPLAY12", (2560, 1440)), "12 · 2560×1440");
    }

    #[test]
    fn a_monitor_that_is_gone_gives_way_to_the_primary_one() {
        CHOICES.set(IslandChoices {
            screen: "gone".into(),
            ..Default::default()
        });
        assert_eq!(monitor(), foreground::primary_monitor());
        assert_eq!(screens().1, 0);
    }

    #[test]
    fn a_closing_time_is_bounded() {
        let stay = |stay| {
            CHOICES.set(IslandChoices {
                stay,
                ..Default::default()
            });
            rules().stay
        };
        assert_eq!(stay(0), None);
        assert_eq!(stay(10), Some(Duration::from_secs(10)));
        assert_eq!(stay(u16::MAX), Some(Duration::from_secs(300)));
    }
}
