//! The pixel girl skin: which of her clips each of Nyx's moods plays, and her animation with only
//! the strip of the clip that shows decoded.

use std::time::Instant;

use nyx_light::ui::{MateAnchors, MateOverlay, NyxState};
use nyx_mate::{Animator, Manifest, ManifestError, MateState, Tier, strip};
use slint::Image;

/// What the panel's mascot shows: listening wins, and an idle Nyx dozes off in a drowsy panel.
pub fn mood(nyx: NyxState, listening: bool, drowsy: bool) -> NyxState {
    if listening {
        NyxState::Listening
    } else if nyx == NyxState::Idle && drowsy {
        NyxState::Sleeping
    } else {
        nyx
    }
}

/// What a face shows: Nyx's voice, while it sounds, over any mood.
pub fn face(mood: NyxState, talking: bool) -> NyxState {
    if talking { NyxState::Speaking } else { mood }
}

/// Her clip for a mood; she has no face for an error, so it startles her once.
pub fn clip(mood: NyxState) -> MateState {
    match mood {
        NyxState::Listening => MateState::Listening,
        NyxState::Thinking => MateState::Thinking,
        NyxState::Speaking => MateState::Talking,
        NyxState::Happy => MateState::Playful,
        NyxState::Error => MateState::Surprised,
        NyxState::Sleeping => MateState::Sleeping,
        _ => MateState::Idle,
    }
}

/// Below this speech level her mouth stays shut, so the hiss of a pause does not move it.
const QUIET: f32 = 0.05;
/// The speech level that opens her mouth all the way.
const WIDE: f32 = 0.6;

/// How open a mouth is, 0..1, for a speech `level` of 0..1.
pub fn mouth(level: f32) -> f32 {
    if level.is_nan() || level <= QUIET {
        0.0
    } else {
        ((level - QUIET) / (WIDE - QUIET)).min(1.0)
    }
}

/// The frame of a talking clip of `frames` frames, ordered shut to wide, for a speech `level`.
pub fn mouth_frame(level: f32, frames: u32) -> u32 {
    ((mouth(level) * frames as f32) as u32).min(frames.saturating_sub(1))
}

/// The tier and the whole number of physical pixels per pixel of hers that fill `dip` at `scale`
/// best. A finer tier is taken while it reaches three quarters of the largest size, so 100 %
/// gets the 32 tier three times over rather than the 64 tier once.
pub fn tier(dip: f32, scale: f32) -> (Tier, u32) {
    let px = (dip * scale).max(0.0).round() as u32;
    let fits = |t: Tier| (t, px / t.size());
    let best = Tier::ALL
        .map(|t| t.size() * fits(t).1)
        .into_iter()
        .max()
        .unwrap_or(0);
    Tier::ALL
        .into_iter()
        .rev()
        .map(fits)
        .find(|&(t, k)| k > 0 && t.size() * k * 4 >= best * 3)
        .unwrap_or((Tier::S32, 1))
}

pub struct Sprite {
    tier: Tier,
    manifest: Manifest,
    animator: Animator,
    /// The clip last asked for; asking again does not restart a one-shot.
    asked: MateState,
    /// The clip whose strip is decoded, and how far each of its frames lifts her.
    shown: MateState,
    dy: Vec<i32>,
    /// While she talks, the frame the latest speech level opens her mouth to.
    open: Option<u32>,
}

impl Sprite {
    /// Starts `state` and gives its strip.
    pub fn new(tier: Tier, state: MateState, now: Instant) -> Result<(Self, Image), ManifestError> {
        let manifest = Manifest::bundled(tier)?;
        let s = strip(tier, &manifest, state)?;
        let animator = Animator::new(manifest.clone(), state, now);
        let sprite = Self {
            tier,
            manifest,
            animator,
            asked: state,
            shown: state,
            dy: s.dy,
            open: None,
        };
        Ok((sprite, Image::from_rgba8(s.pixels)))
    }

    pub fn size(&self) -> u32 {
        self.tier.size()
    }

    /// Asks for `state` and moves the frames on to `now`; gives the new strip when the clip changed.
    pub fn show(&mut self, state: MateState, now: Instant) -> Result<Option<Image>, ManifestError> {
        if self.asked != state {
            self.asked = state;
            self.animator.set_state(state, now);
        }
        self.animator.tick(now);
        let now_state = self.animator.state();
        if now_state == self.shown {
            return Ok(None);
        }
        let s = strip(self.tier, &self.manifest, now_state)?;
        self.shown = now_state;
        self.dy = s.dy;
        Ok(Some(Image::from_rgba8(s.pixels)))
    }

    /// While she talks, her mouth follows the latest speech `level` at once; other clips ignore it.
    pub fn speak(&mut self, level: f32) {
        self.open = self
            .talking()
            .then(|| mouth_frame(level, self.manifest.clip(MateState::Talking).frames()));
    }

    /// Her talking clip shows, so her mouth wants the speech level often.
    pub fn talking(&self) -> bool {
        self.asked == MateState::Talking && self.shown == MateState::Talking
    }

    /// Moves the frames on to `now` in the clip last asked for.
    pub fn tick(&mut self, now: Instant) -> Result<Option<Image>, ManifestError> {
        self.show(self.asked, now)
    }

    /// The frame in the strip and how far it lifts her.
    pub fn frame(&self) -> (i32, i32) {
        let index = match self.open {
            Some(open) if self.talking() => open,
            _ => self.animator.frame().index,
        };
        let dy = self.dy.get(index as usize).copied().unwrap_or(0);
        (index as i32, dy)
    }

    pub fn state(&self) -> MateState {
        self.shown
    }

    pub fn next_due(&self) -> Option<Instant> {
        self.animator.next_due()
    }

    /// The marks over her for the island's window.
    pub fn overlay(&self) -> MateOverlay {
        let o = self.shown.overlay();
        MateOverlay {
            zs: o.zs,
            badge: o.badge,
            arcs: o.arcs,
            sparkles: o.sparkles,
            orbit_dots: o.orbit_dots as i32,
            alert: o.alert,
        }
    }

    /// Where her head, ears, mouth and hand are, for the island's window.
    pub fn anchors(&self) -> MateAnchors {
        let [
            [head_x, head_y],
            [ear_l_x, ear_l_y],
            [ear_r_x, ear_r_y],
            [mouth_x, mouth_y],
            [hand_x, hand_y],
        ] = self
            .manifest
            .clip(self.shown)
            .anchors()
            .all()
            .map(|p| p.map(|v| v as i32));
        MateAnchors {
            head_x,
            head_y,
            ear_l_x,
            ear_l_y,
            ear_r_x,
            ear_r_y,
            mouth_x,
            mouth_y,
            hand_x,
            hand_y,
        }
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn every_mood_has_her_clip() {
        let pairs = [
            (NyxState::Idle, MateState::Idle),
            (NyxState::Listening, MateState::Listening),
            (NyxState::Thinking, MateState::Thinking),
            (NyxState::Speaking, MateState::Talking),
            (NyxState::Happy, MateState::Playful),
            (NyxState::Error, MateState::Surprised),
            (NyxState::Sleeping, MateState::Sleeping),
        ];
        for (mood, state) in pairs {
            assert_eq!(clip(mood), state, "{mood:?}");
        }
    }

    #[test]
    fn listening_wins_and_only_an_idle_nyx_dozes() {
        assert_eq!(mood(NyxState::Idle, false, false), NyxState::Idle);
        assert_eq!(mood(NyxState::Idle, false, true), NyxState::Sleeping);
        assert_eq!(mood(NyxState::Happy, false, true), NyxState::Happy);
        assert_eq!(mood(NyxState::Idle, true, true), NyxState::Listening);
        assert_eq!(mood(NyxState::Thinking, true, false), NyxState::Listening);
    }

    #[test]
    fn the_mouth_shuts_in_pauses_and_opens_with_the_voice() {
        for quiet in [0.0, QUIET, -1.0, f32::NAN, f32::NEG_INFINITY] {
            assert_eq!(mouth(quiet), 0.0, "{quiet}");
        }
        assert_eq!(mouth(WIDE), 1.0);
        assert_eq!(mouth(1.0), 1.0);
        assert_eq!(mouth(f32::INFINITY), 1.0);
        let (a, b) = (mouth(0.2), mouth(0.4));
        assert!(0.0 < a && a < b && b < 1.0, "{a} {b}");
    }

    #[test]
    fn a_level_picks_a_frame_from_shut_to_wide() {
        assert_eq!(mouth_frame(0.0, 3), 0);
        assert_eq!(mouth_frame(f32::NAN, 3), 0);
        assert_eq!(mouth_frame(0.25, 3), 1);
        assert_eq!(mouth_frame(0.5, 3), 2);
        assert_eq!(mouth_frame(1.0, 3), 2);
        assert_eq!(mouth_frame(1.0, 1), 0);
        assert_eq!(mouth_frame(1.0, 0), 0);
    }

    #[test]
    fn only_her_talking_clip_follows_the_voice_and_at_once() {
        let t0 = Instant::now();
        let (mut s, _) = Sprite::new(Tier::S32, MateState::Listening, t0).unwrap();
        s.speak(1.0);
        assert!(!s.talking());
        assert_eq!(s.frame().0, 0, "the microphone's clip is not hers");
        s.show(MateState::Talking, t0).unwrap();
        let last = s.manifest.clip(MateState::Talking).frames() as i32 - 1;
        // No tick in between: the very next frame shows the newest level.
        s.speak(1.0);
        assert_eq!(s.frame().0, last, "wide open");
        s.speak(0.0);
        assert_eq!(s.frame().0, 0, "shut in a pause");
        s.show(MateState::Thinking, t0).unwrap();
        s.speak(1.0);
        assert_eq!(s.frame().0, 0, "done talking");
    }

    #[test]
    fn the_tier_follows_the_physical_pixels() {
        let size = |dip, scale| {
            let (t, k) = tier(dip, scale);
            (t, t.size() * k)
        };
        assert_eq!(size(100.0, 1.0), (Tier::S32, 96));
        assert_eq!(size(100.0, 1.25), (Tier::S32, 96));
        assert_eq!(size(100.0, 1.5), (Tier::S128, 128));
        assert_eq!(size(100.0, 1.75), (Tier::S128, 128));
        assert_eq!(size(100.0, 2.0), (Tier::S64, 192));
        assert_eq!(size(100.0, 3.0), (Tier::S128, 256));
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0] {
            let (_, px) = size(100.0, scale);
            assert!(px as f32 <= 100.0 * scale, "{scale}");
        }
        assert_eq!(tier(f32::NAN, 1.0), (Tier::S32, 1));
        assert_eq!(tier(-5.0, 1.0), (Tier::S32, 1));
        assert_eq!(tier(10.0, 1.0), (Tier::S32, 1));
    }

    #[test]
    fn only_the_shown_clip_is_decoded_and_an_error_startles_once() {
        let t0 = Instant::now();
        let (mut s, _) = Sprite::new(Tier::S32, MateState::Idle, t0).unwrap();
        assert!(s.show(MateState::Idle, t0).unwrap().is_none());
        assert!(s.show(MateState::Surprised, t0).unwrap().is_some());
        assert_eq!(s.state(), MateState::Surprised);
        assert_eq!(
            s.dy.len(),
            s.manifest.clip(MateState::Surprised).frames() as usize
        );
        // The one-shot ends and she goes back, though the error still shows.
        let later = t0 + Duration::from_secs(2);
        assert!(s.show(MateState::Surprised, later).unwrap().is_some());
        assert_eq!(s.state(), MateState::Idle);
        assert!(s.show(MateState::Surprised, later).unwrap().is_none());
        assert_eq!(s.overlay().orbit_dots, 1);
        assert_eq!(s.anchors().head_x, 16);
    }
}
