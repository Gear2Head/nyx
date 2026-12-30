//! What the closed island shows: the plain notch, the music notch while a track is there, the
//! music bar for a moment when music starts, the peek pill for a moment when the track changes, the
//! voice pill while Nyx listens, thinks or answers, or her greeting.

use std::time::Duration;

use super::hover::IslandState;

/// The music bar shows this long when music starts.
pub const BAR: Duration = Duration::from_millis(2400);
/// The peek pill shows a new track this long.
pub const PEEK: Duration = Duration::from_secs(2);
/// The greeting stays this long before it closes.
pub const GREET: Duration = Duration::from_millis(2500);
/// The volume or brightness pill stays this long after the last change.
pub const HUD: Duration = Duration::from_millis(1500);
/// The news of a coding agent stays this long.
pub const NEWS: Duration = Duration::from_secs(4);
/// The small picture of a screenshot stays this long, and this much longer while the pointer is
/// on it.
pub const SHOT: Duration = Duration::from_secs(6);
pub const SHOT_MORE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rest {
    /// A track is there, playing or paused.
    track: bool,
    playing: bool,
    /// The bar or the pill, for a moment.
    show: Option<IslandState>,
    /// Nyx's voice pill, over everything but Kübra's sheet.
    voice: bool,
    sheet: bool,
    /// The activity pill, where the notches would be.
    activity: bool,
    /// Nyx says hello, over all but the sheet.
    greeting: bool,
}

impl Rest {
    pub fn view(self) -> IslandState {
        if self.sheet {
            return IslandState::Sheet;
        }
        if self.greeting {
            return IslandState::Greeting;
        }
        if self.voice {
            return IslandState::Live;
        }
        match self.show {
            Some(view) => view,
            None if self.activity => IslandState::Activity,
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
        // The picture can be clicked, so nothing the music does takes it away.
        if self.shot_waits() && !quiet {
            return None;
        }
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

    /// An activity other than the music is to be shown, or no longer.
    pub fn activity(&mut self, on: bool) {
        self.activity = on;
    }

    /// Nyx listens, thinks or answers, or is done.
    pub fn voice(&mut self, on: bool) {
        self.voice = on;
    }

    /// Kübra's approval sheet comes or goes.
    pub fn sheet(&mut self, on: bool) {
        self.sheet = on;
        // What waits for an answer ends the hello for good.
        self.greeting &= !on;
    }

    /// Nyx begins to say hello. Answers `false` where the sheet or her voice pill shows.
    pub fn greet(&mut self) -> bool {
        self.greeting = !self.sheet && !self.voice;
        self.greeting
    }

    /// The hello is over, or something came that the user must see. Answers whether it showed.
    pub fn greeted(&mut self) -> bool {
        std::mem::take(&mut self.greeting)
    }

    /// The volume or the brightness changed: its pill shows for a moment, over the music's
    /// moments. `quiet` as for [`Rest::media`]. Answers how long it stays. Under the voice pill,
    /// where neither is seen, it takes no waiting screenshot's place.
    pub fn hud(&mut self, quiet: bool) -> Option<Duration> {
        if quiet || (self.voice && self.shot_waits()) {
            return None;
        }
        self.show = Some(IslandState::Hud);
        Some(HUD)
    }

    /// A screenshot was taken: its picture shows for a moment, over the music's moments. `quiet` as
    /// for [`Rest::media`]. Answers how long it stays.
    pub fn shot(&mut self, quiet: bool) -> Option<Duration> {
        if quiet {
            return None;
        }
        self.show = Some(IslandState::Shot);
        Some(SHOT)
    }

    /// The picture's moment is not over, though it may be under the voice pill.
    pub fn shot_waits(self) -> bool {
        self.show == Some(IslandState::Shot)
    }

    /// A moment shows, maybe under the voice pill, so its timer must run on.
    pub fn showing(self) -> bool {
        self.show.is_some()
    }

    /// The bar's or the pill's moment is over.
    pub fn shown(&mut self) {
        self.show = None;
    }

    /// A full-screen window came: nothing pops up behind it.
    pub fn hide(&mut self) {
        self.show = None;
        self.greeting = false;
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
    fn the_hud_shows_for_a_moment_and_gives_the_music_back() {
        let mut rest = Rest::default();
        assert_eq!(rest.hud(true), None, "the panel shows the volume itself");
        assert_eq!(rest.view(), Notch);
        assert_eq!(rest.hud(false), Some(HUD));
        assert_eq!(rest.view(), Hud);
        assert_eq!(
            rest.hud(false),
            Some(HUD),
            "each change starts the time again"
        );
        assert_eq!(rest.media(true, false, false, false), None);
        assert_eq!(rest.view(), Hud, "a pause does not end it");
        assert!(rest.showing());
        rest.shown();
        assert_eq!(rest.view(), Music);
        rest.voice(true);
        rest.hud(false);
        assert_eq!(rest.view(), Live, "the voice pill stays over it");
        assert!(rest.showing(), "its timer still runs under the pill");
        rest.shown();
        rest.voice(false);
        assert_eq!(rest.view(), Music);
    }

    #[test]
    fn a_picture_stays_under_the_voice_and_over_the_music() {
        let mut rest = Rest::default();
        assert_eq!(rest.shot(true), None, "nothing under a full-screen window");
        assert!(!rest.shot_waits());
        rest.voice(true);
        assert_eq!(rest.shot(false), Some(SHOT));
        assert_eq!(rest.view(), Live, "Nyx answers first");
        assert!(rest.shot_waits());
        assert_eq!(rest.hud(false), None, "the volume is not seen there either");
        assert!(rest.shot_waits());
        rest.voice(false);
        assert_eq!(rest.view(), Shot);
        assert_eq!(rest.media(true, true, true, false), None);
        assert_eq!(rest.media(false, false, false, false), None);
        assert_eq!(rest.view(), Shot, "the music came and went under it");
        rest.media(true, true, true, false);
        rest.shown();
        assert_eq!(rest.view(), Music);
        rest.shot(false);
        rest.media(true, true, false, true);
        assert!(!rest.shot_waits(), "the panel opened over it");
        rest.shot(false);
        rest.hide();
        assert!(!rest.shot_waits());
    }

    #[test]
    fn an_approval_ends_the_greeting_and_it_does_not_come_back() {
        let mut rest = Rest::default();
        assert!(rest.greet());
        rest.media(true, true, true, false);
        assert_eq!(rest.view(), Greeting, "music waits under it");
        rest.voice(true);
        assert_eq!(rest.view(), Greeting, "so does what Nyx says");
        rest.sheet(true);
        assert_eq!(rest.view(), Sheet);
        assert!(!rest.greet(), "nothing greets over an approval");
        rest.sheet(false);
        assert_eq!(rest.view(), Live);
        assert!(!rest.greet(), "nor over her voice pill");
        rest.voice(false);
        assert!(rest.greet());
        rest.hide();
        assert!(!rest.greeted(), "a full-screen window ended it");
        assert!(rest.greet());
        assert!(rest.greeted());
        assert_eq!(rest.view(), Music);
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
