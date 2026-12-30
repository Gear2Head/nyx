//! When the island opens and closes: a pointer that rests on the catch strip opens the panel, one
//! that leaves the panel closes it a moment later, and the keyboard can do both. That a clicked
//! panel stays longer is ported from a work under the MIT license, see `LICENSES/island-MIT.txt`.

use std::time::Duration;

/// How long the pointer rests on the strip before the panel opens.
pub const DWELL: Duration = Duration::from_millis(160);
/// The same over a maximised window that reaches the top edge, whose tabs sit under the strip.
pub const DWELL_OVER_TABS: Duration = Duration::from_millis(450);
/// How long a panel that only opened under the pointer stays after it left.
const LINGER: Duration = Duration::from_millis(350);
/// The same for a panel that was clicked in or opened with the keyboard.
const LINGER_USED: Duration = Duration::from_secs(4);
/// Slower than this, in DIP per millisecond, the pointer is resting.
const STILL: f32 = 0.4;

/// What the island shows. Only one of these at a time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IslandState {
    #[default]
    Notch,
    /// The notch with the album dot and level bars while a track is there.
    Music,
    /// The music bar.
    Compact,
    Peek,
    Live,
    Panel,
    /// The volume or the brightness for a moment.
    Hud,
    /// Kübra's approval sheet, over everything else.
    Sheet,
    /// A countdown, a copy or a download.
    Activity,
    /// The clock, the quota or the focus timer, where the notches would be.
    Info,
    /// Nyx says hello, at the first launch or when asked to.
    Greeting,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    /// The pointer moved over the island, in DIP, at a time since any fixed start.
    Move {
        x: f32,
        y: f32,
        at: Duration,
    },
    /// A mouse button went down on the island, or over it in the window under it.
    Press,
    /// A mouse button went down on the closed island itself.
    Click,
    /// The panel's pin was pressed.
    Pin,
    /// What hid a pinned panel is gone.
    Back,
    Leave,
    /// The dwell timer ran out.
    Dwelled,
    /// The linger timer ran out; `near` is whether the pointer is still within the margin.
    Lingered {
        near: bool,
    },
    /// Win+Alt+I.
    Toggle,
    Escape,
    /// The island hid for a full-screen window.
    Hide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Nothing,
    /// Starts or restarts the dwell timer with this time.
    Dwell,
    StopDwell,
    /// Starts the linger timer.
    Linger,
    StopLinger,
    Open,
    Close,
}

/// How the panel opens and closes, as the user chose.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rules {
    /// Only a click opens it, not a resting pointer.
    pub click: bool,
    /// How long it stays once the pointer left; `None` is [`LINGER`] or [`LINGER_USED`].
    pub stay: Option<Duration>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hover {
    rules: Rules,
    /// The panel stays until the user closes it, and comes back after what hid it.
    pinned: bool,
    state: IslandState,
    /// Where and when the pointer last moved over the island.
    last: Option<(f32, f32, Duration)>,
    dwelling: bool,
    /// A button went down on the strip, or the panel closed under the pointer: nothing opens
    /// until the pointer leaves.
    blocked: bool,
    inside: bool,
    /// The panel opened under the pointer and nothing was pressed in it since.
    passing: bool,
}

impl Hover {
    pub fn state(&self) -> IslandState {
        self.state
    }

    pub fn inside(&self) -> bool {
        self.inside
    }

    pub fn set_rules(&mut self, rules: Rules) {
        self.rules = rules;
    }

    pub fn pinned(&self) -> bool {
        self.pinned
    }

    /// The panel was pinned on the island before this one: [`Input::Back`] opens it.
    pub fn pin_again(&mut self) {
        self.pinned = true;
    }

    /// How long the panel stays once the pointer left it.
    pub fn linger(&self) -> Duration {
        let own = if self.passing { LINGER } else { LINGER_USED };
        self.rules.stay.unwrap_or(own)
    }

    pub fn last_at(&self) -> Option<Duration> {
        self.last.map(|(_, _, at)| at)
    }

    pub fn step(&mut self, input: Input) -> Do {
        let open = self.state == IslandState::Panel;
        match input {
            Input::Move { x, y, at } => {
                self.inside = true;
                let last = self.last.replace((x, y, at));
                if open {
                    return Do::StopLinger;
                }
                if self.blocked {
                    return Do::Nothing;
                }
                if !resting(last, (x, y, at)) {
                    self.dwelling = false;
                    return Do::StopDwell;
                }
                if std::mem::replace(&mut self.dwelling, true) {
                    Do::Nothing
                } else {
                    Do::Dwell
                }
            }
            Input::Click if !open && self.rules.click => self.open(),
            Input::Press | Input::Click if !open => {
                self.inside = true;
                self.blocked = true;
                if std::mem::replace(&mut self.dwelling, false) {
                    Do::StopDwell
                } else {
                    Do::Nothing
                }
            }
            Input::Press | Input::Click => {
                self.passing = false;
                Do::Nothing
            }
            Input::Pin if open => {
                self.pinned = !self.pinned;
                self.passing = false;
                Do::StopLinger
            }
            Input::Pin => Do::Nothing,
            Input::Back if !open && self.pinned => self.open(),
            Input::Back => Do::Nothing,
            Input::Leave => {
                self.inside = false;
                self.last = None;
                if open && self.pinned {
                    return Do::Nothing;
                }
                if open {
                    return Do::Linger;
                }
                self.blocked = false;
                self.dwelling = false;
                Do::StopDwell
            }
            Input::Dwelled if !open && self.dwelling && !self.blocked && !self.rules.click => {
                self.dwelling = false;
                self.passing = true;
                self.state = IslandState::Panel;
                Do::Open
            }
            Input::Dwelled => Do::Nothing,
            Input::Lingered { .. } if self.pinned => Do::Nothing,
            Input::Lingered { near: true } if open => Do::Linger,
            Input::Lingered { .. } if open => self.close(),
            Input::Lingered { .. } => Do::Nothing,
            Input::Toggle if open => self.close(),
            Input::Toggle => self.open(),
            Input::Escape if open => self.close(),
            Input::Escape => Do::Nothing,
            Input::Hide => {
                let was_open = open;
                *self = Self {
                    rules: self.rules,
                    pinned: self.pinned,
                    ..Self::default()
                };
                if was_open { Do::Close } else { Do::StopDwell }
            }
        }
    }

    /// Opens as the user asked, not for a pointer that only passes.
    fn open(&mut self) -> Do {
        self.dwelling = false;
        self.passing = false;
        self.state = IslandState::Panel;
        Do::Open
    }

    fn close(&mut self) -> Do {
        self.state = IslandState::Notch;
        self.pinned = false;
        self.dwelling = false;
        // Closed under the pointer, it would open again at once.
        self.blocked = self.inside;
        Do::Close
    }
}

/// Whether the pointer moved from `last` to `now` slower than [`STILL`]. The first move counts as
/// resting, so a pointer that stops at once still opens the panel.
fn resting(last: Option<(f32, f32, Duration)>, now: (f32, f32, Duration)) -> bool {
    let Some((x, y, at)) = last else { return true };
    let millis = now.2.saturating_sub(at).as_secs_f32() * 1000.0;
    let distance = f32::hypot(now.0 - x, now.1 - y);
    distance <= STILL * millis.max(1.0)
}

#[cfg(test)]
mod tests {
    use super::{Do::*, Input::*, *};

    fn at(x: f32, ms: u64) -> Input {
        Move {
            x,
            y: 2.0,
            at: Duration::from_millis(ms),
        }
    }

    fn run(inputs: &[Input]) -> (Hover, Vec<Do>) {
        let mut hover = Hover::default();
        let done = inputs.iter().map(|&i| hover.step(i)).collect();
        (hover, done)
    }

    #[test]
    fn a_resting_pointer_opens_after_the_dwell() {
        let (hover, done) = run(&[at(10.0, 0), at(11.0, 10), Dwelled]);
        assert_eq!(done, [Dwell, Nothing, Open]);
        assert_eq!(hover.state(), IslandState::Panel);
    }

    #[test]
    fn a_passing_pointer_does_not_open() {
        // 30 DIP in 10 ms is 3 DIP/ms.
        let (hover, done) = run(&[at(10.0, 0), at(40.0, 10), Dwelled]);
        assert_eq!(done, [Dwell, StopDwell, Nothing]);
        assert_eq!(hover.state(), IslandState::Notch);
        // Slowing down again starts a new dwell.
        let (hover, done) = run(&[at(10.0, 0), at(40.0, 10), at(41.0, 20), Dwelled]);
        assert_eq!(done, [Dwell, StopDwell, Dwell, Open]);
        assert_eq!(hover.state(), IslandState::Panel);
    }

    #[test]
    fn the_stillness_limit_is_0_4_dip_per_ms() {
        assert!(resting(
            Some((0.0, 0.0, Duration::ZERO)),
            (4.0, 0.0, Duration::from_millis(10))
        ));
        assert!(!resting(
            Some((0.0, 0.0, Duration::ZERO)),
            (4.1, 0.0, Duration::from_millis(10))
        ));
        // Two moves in the same millisecond count as one millisecond apart.
        assert!(!resting(
            Some((0.0, 0.0, Duration::ZERO)),
            (1.0, 0.0, Duration::ZERO)
        ));
        assert!(resting(None, (100.0, 0.0, Duration::ZERO)));
    }

    #[test]
    fn a_press_blocks_until_the_pointer_leaves() {
        let (hover, done) = run(&[at(10.0, 0), Press, at(10.0, 50), Dwelled]);
        assert_eq!(done, [Dwell, StopDwell, Nothing, Nothing]);
        assert_eq!(hover.state(), IslandState::Notch);
        let (hover, _) = run(&[at(10.0, 0), Press, Leave, at(10.0, 500), Dwelled]);
        assert_eq!(hover.state(), IslandState::Panel);
        let (hover, done) = run(&[Press, at(10.0, 50), Dwelled]);
        assert_eq!(done, [Nothing, Nothing, Nothing]);
        assert!(hover.inside());
        assert_eq!(hover.state(), IslandState::Notch);
        let (hover, _) = run(&[Press, Leave, at(10.0, 100), Dwelled]);
        assert_eq!(hover.state(), IslandState::Panel);
    }

    #[test]
    fn leaving_the_panel_closes_after_the_linger_unless_near_or_back() {
        let open = [at(10.0, 0), Dwelled];
        let (hover, done) = run(&[&open[..], &[Leave, Lingered { near: false }]].concat());
        assert_eq!(done[2..], [Linger, Close]);
        assert_eq!(hover.state(), IslandState::Notch);
        let (hover, done) = run(&[&open[..], &[Leave, Lingered { near: true }]].concat());
        assert_eq!(done[3], Linger, "still in the margin: wait again");
        assert_eq!(hover.state(), IslandState::Panel);
        let (_, done) = run(&[&open[..], &[Leave, at(5.0, 900)]].concat());
        assert_eq!(done[3], StopLinger);
    }

    #[test]
    fn a_used_panel_stays_longer_than_one_the_pointer_only_passed() {
        let (hover, _) = run(&[at(10.0, 0), Dwelled, Leave]);
        assert_eq!(hover.linger(), LINGER);
        let (hover, _) = run(&[at(10.0, 0), Dwelled, Press, Leave]);
        assert_eq!(hover.linger(), LINGER_USED);
        let (hover, _) = run(&[Toggle, at(10.0, 0), Leave]);
        assert_eq!(hover.linger(), LINGER_USED);
        // The next one that opens under the pointer is only passing again.
        let (hover, _) = run(&[Toggle, Toggle, at(10.0, 0), Dwelled, Leave]);
        assert_eq!(hover.linger(), LINGER);
    }

    #[test]
    fn a_chosen_time_holds_for_every_panel() {
        let stay = Some(Duration::from_secs(10));
        for inputs in [&[at(10.0, 0), Dwelled, Leave][..], &[Toggle, Leave]] {
            let (mut hover, _) = run(inputs);
            hover.set_rules(Rules { click: false, stay });
            assert_eq!(hover.linger(), Duration::from_secs(10));
        }
    }

    #[test]
    fn with_clicks_only_a_resting_pointer_opens_nothing() {
        let mut hover = Hover::default();
        hover.set_rules(Rules {
            click: true,
            stay: None,
        });
        assert_eq!(hover.step(at(10.0, 0)), Dwell, "it still leans out");
        assert_eq!(hover.step(Dwelled), Nothing);
        assert_eq!(
            hover.step(Press),
            StopDwell,
            "a click in the window under it"
        );
        assert_eq!(hover.state(), IslandState::Notch);
        assert_eq!(hover.step(Click), Open);
        assert_eq!(hover.step(Click), Nothing, "in the panel it is a press");
        assert_eq!(hover.step(Hide), Close);
        assert_eq!(hover.step(Click), Open, "the choice outlives a full screen");
        // Without the choice a click keeps the panel shut, as before.
        let (hover, done) = run(&[at(10.0, 0), Click, at(10.0, 50), Dwelled]);
        assert_eq!(done, [Dwell, StopDwell, Nothing, Nothing]);
        assert_eq!(hover.state(), IslandState::Notch);
    }

    #[test]
    fn a_pinned_panel_stays_and_comes_back_until_the_user_closes_it() {
        let late = Lingered { near: false };
        let (hover, done) = run(&[Toggle, Pin, Leave, late]);
        assert_eq!(done, [Open, StopLinger, Nothing, Nothing]);
        assert_eq!(hover.state(), IslandState::Panel);
        let (hover, done) = run(&[Toggle, Pin, Hide, Back]);
        assert_eq!(done[2..], [Close, Open]);
        assert!(hover.pinned());
        for end in [Toggle, Escape] {
            let (hover, done) = run(&[Toggle, Pin, end, Back]);
            assert_eq!(done[2..], [Close, Nothing]);
            assert!(!hover.pinned());
        }
        let (_, done) = run(&[Toggle, Pin, Pin, Leave, late]);
        assert_eq!(done[3..], [Linger, Close], "unpinned it closes again");
        let (hover, done) = run(&[Pin, Hide, Back]);
        assert_eq!(done, [Nothing, StopDwell, Nothing]);
        assert!(!hover.pinned(), "only an open panel is pinned");
    }

    #[test]
    fn the_keyboard_toggles_and_escape_closes() {
        let (hover, done) = run(&[Toggle]);
        assert_eq!((hover.state(), done[0]), (IslandState::Panel, Open));
        let (hover, done) = run(&[Toggle, Toggle]);
        assert_eq!((hover.state(), done[1]), (IslandState::Notch, Close));
        let (hover, done) = run(&[Toggle, Escape, Escape]);
        assert_eq!(done[1..], [Close, Nothing]);
        assert_eq!(hover.state(), IslandState::Notch);
    }

    #[test]
    fn closed_under_the_pointer_it_waits_for_a_leave() {
        let (hover, _) = run(&[at(10.0, 0), Dwelled, Escape, at(10.0, 400), Dwelled]);
        assert_eq!(hover.state(), IslandState::Notch);
    }

    #[test]
    fn hiding_closes_and_forgets() {
        let (hover, done) = run(&[at(10.0, 0), Dwelled, Hide]);
        assert_eq!((hover.state(), done[2]), (IslandState::Notch, Close));
        assert_eq!(hover, Hover::default());
        let (_, done) = run(&[Lingered { near: false }, Dwelled, Escape]);
        assert_eq!(
            done,
            [Nothing, Nothing, Nothing],
            "late timers change nothing"
        );
    }
}
