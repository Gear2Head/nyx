//! What the closed island shows: the plain notch, the music notch while a track is there, the
//! music bar for a moment when music starts, the peek pill for a moment when the track changes, or
//! the voice pill while Nyx listens, thinks or answers.

use std::time::Duration;

use super::hover::IslandState;

/// The music bar shows this long when music starts.
pub const BAR: Duration = Duration::from_millis(2400);
/// The peek pill shows a new track this long.
pub const PEEK: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rest {
    /// A track is there, playing or paused.
    track: bool,
    playing: bool,
    /// The bar or the pill, for a moment.
    show: Option<IslandState>,
    /// Nyx's voice pill, over everything else.
    voice: bool,
}

impl Rest {
    pub fn view(self) -> IslandState {
        if self.voice {
            return IslandState::Live;
        }
        match self.show {
            Some(view) => view,
            None if self.track => IslandState::Music,
            None => IslandState::Notch,
        }
    }

    pub fn playing(self) -> bool {
        self.playing
    }

    /// What plays now; `new_track` when the track is not the one before. `quiet` keeps the bar
    /// and the pill away: the panel is open or a full-screen window is in front. Answers how
    /// long the bar or the pill should stay, if one came.
    pub fn media(
        &mut self,
        track: bool,
        playing: bool,
        new_track: bool,
        quiet: bool,
    ) -> Option<Duration> {
        let started = playing && !self.playing;
        self.track = track;
        self.playing = playing && track;
        if !track {
            self.show = None;
            return None;
        }
        // The panel or a game is in front: a moment shown now would only come back after it.
        if quiet {
            self.show = None;
            return None;
        }
        // A change while music runs is only a change; from silence it is a start.
        let (view, time) = if new_track && !started {
            (IslandState::Peek, PEEK)
        } else if started {
            (IslandState::Compact, BAR)
        } else {
            return None;
        };
        self.show = Some(view);
        Some(time)
    }

    /// Nyx listens, thinks or answers, or is done.
    pub fn voice(&mut self, on: bool) {
        self.voice = on;
    }

    /// The bar's or the pill's moment is over.
    pub fn shown(&mut self) {
        self.show = None;
    }

    /// A full-screen window came: nothing pops up behind it.
    pub fn hide(&mut self) {
        self.show = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{IslandState::*, *};

    #[test]
    fn music_starts_with_the_bar_and_settles_in_the_music_notch() {
        let mut rest = Rest::default();
        assert_eq!(rest.view(), Notch);
        assert_eq!(rest.media(true, true, true, false), Some(BAR));
        assert_eq!(rest.view(), Compact);
        rest.shown();
        assert_eq!(rest.view(), Music);
        assert_eq!(rest.media(true, false, false, false), None, "a pause");
        assert_eq!(rest.view(), Music, "paused: still the music notch");
        assert!(!rest.playing());
        assert_eq!(rest.media(false, false, false, false), None);
        assert_eq!(rest.view(), Notch, "no track: the plain notch");
    }

    #[test]
    fn a_new_track_while_playing_only_peeks() {
        let mut rest = Rest::default();
        rest.media(true, true, true, false);
        rest.shown();
        assert_eq!(rest.media(true, true, true, false), Some(PEEK));
        assert_eq!(rest.view(), Peek);
        rest.shown();
        assert_eq!(rest.view(), Music);
        assert_eq!(rest.media(true, true, false, false), None, "same track");
        assert_eq!(rest.view(), Music);
    }

    #[test]
    fn playing_again_after_a_pause_shows_the_bar() {
        let mut rest = Rest::default();
        rest.media(true, true, true, false);
        rest.shown();
        rest.media(true, false, false, false);
        assert_eq!(rest.media(true, true, false, false), Some(BAR));
        assert_eq!(rest.view(), Compact);
        let mut paused = Rest::default();
        assert_eq!(
            paused.media(true, false, true, false),
            Some(PEEK),
            "skipped while paused"
        );
    }

    #[test]
    fn the_voice_pill_covers_the_music_and_gives_it_back() {
        let mut rest = Rest::default();
        rest.voice(true);
        assert_eq!(rest.view(), Live);
        assert_eq!(rest.media(true, true, true, false), Some(BAR));
        assert_eq!(rest.view(), Live, "the bar waits under the pill");
        rest.hide();
        assert_eq!(rest.view(), Live, "only the voice ends the pill");
        rest.voice(false);
        assert_eq!(rest.view(), Music);
        rest.media(false, false, false, false);
        rest.voice(true);
        rest.voice(false);
        assert_eq!(rest.view(), Notch);
    }

    #[test]
    fn quiet_or_hidden_shows_nothing_but_the_notch() {
        let mut rest = Rest::default();
        assert_eq!(
            rest.media(true, true, true, true),
            None,
            "panel open or a game"
        );
        assert_eq!(rest.view(), Music);
        assert_eq!(rest.media(true, true, true, true), None);
        let mut rest = Rest::default();
        rest.media(true, true, true, false);
        assert_eq!(rest.view(), Compact);
        rest.media(true, true, false, true);
        assert_eq!(
            rest.view(),
            Music,
            "the panel opened over the bar: it is gone"
        );
        let mut rest = Rest::default();
        rest.media(true, true, true, false);
        rest.hide();
        assert_eq!(rest.view(), Music);
        rest.media(true, true, true, false);
        rest.media(false, true, false, false);
        assert_eq!(rest.view(), Notch, "a closed session ends the bar at once");
        assert!(!rest.playing());
    }
}
