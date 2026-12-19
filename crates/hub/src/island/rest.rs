//! What the closed island shows: the notch, the compact music bar while something plays and a
//! little after, or the peek pill for a moment when the track changes.

use std::time::Duration;

use super::hover::IslandState;

/// The bar stays this long after the music stops, in case it only paused.
pub const GRACE: Duration = Duration::from_secs(4);
/// The peek pill shows a new track this long.
pub const PEEK: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rest {
    playing: bool,
    /// The music stopped less than [`GRACE`] ago.
    grace: bool,
    peek: bool,
}

/// The timers to start after a change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Arm {
    pub grace: bool,
    pub peek: bool,
}

impl Rest {
    pub fn view(self) -> IslandState {
        if self.playing || self.grace {
            IslandState::Compact
        } else if self.peek {
            IslandState::Peek
        } else {
            IslandState::Notch
        }
    }

    /// What plays now; `new_track` when the track is not the one before. `quiet` keeps the peek
    /// away: the panel is open or a full-screen window is in front.
    pub fn media(&mut self, playing: bool, new_track: bool, quiet: bool) -> Arm {
        let mut arm = Arm::default();
        let was = std::mem::replace(&mut self.playing, playing);
        if playing {
            self.grace = false;
            self.peek = false;
        } else if was {
            self.grace = true;
            arm.grace = true;
        }
        if new_track && !quiet && self.view() != IslandState::Compact {
            self.peek = true;
            arm.peek = true;
        }
        arm
    }

    pub fn grace_over(&mut self) {
        self.grace = false;
    }

    pub fn peek_over(&mut self) {
        self.peek = false;
    }

    /// A full-screen window came: nothing pops up behind it.
    pub fn hide(&mut self) {
        self.peek = false;
    }
}

#[cfg(test)]
mod tests {
    use super::{IslandState::*, *};

    #[test]
    fn the_bar_shows_while_playing_and_4_s_after() {
        let mut rest = Rest::default();
        assert_eq!(rest.view(), Notch);
        assert_eq!(rest.media(true, true, false), Arm::default());
        assert_eq!(rest.view(), Compact);
        let arm = rest.media(false, false, false);
        assert_eq!(
            (arm.grace, rest.view()),
            (true, Compact),
            "paused: still the bar"
        );
        rest.grace_over();
        assert_eq!(rest.view(), Notch);
    }

    #[test]
    fn playing_again_within_the_grace_keeps_the_bar() {
        let mut rest = Rest::default();
        rest.media(true, true, false);
        rest.media(false, false, false);
        rest.media(true, false, false);
        rest.grace_over();
        assert_eq!(
            rest.view(),
            Compact,
            "a late timer does not hide what plays"
        );
        assert!(
            !rest.media(true, false, false).grace,
            "no new grace while playing"
        );
    }

    #[test]
    fn a_new_track_peeks_only_where_the_bar_is_not() {
        let mut rest = Rest::default();
        rest.media(true, true, false);
        let arm = rest.media(true, true, false);
        assert!(!arm.peek, "the bar already shows the track");
        let mut rest = Rest::default();
        let arm = rest.media(false, true, false);
        assert_eq!((arm.peek, rest.view()), (true, Peek));
        rest.peek_over();
        assert_eq!(rest.view(), Notch);
        let mut rest = Rest::default();
        assert!(
            !rest.media(false, true, true).peek,
            "not over the panel or a game"
        );
        assert_eq!(rest.view(), Notch);
        let mut rest = Rest::default();
        rest.media(false, true, false);
        rest.hide();
        assert_eq!(rest.view(), Notch);
        rest.media(true, false, false);
        assert_eq!(rest.view(), Compact, "playing replaces the peek");
    }
}
