use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;

use crate::sheet::{Tier, dimensions};

pub const MAX_MS: u32 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MateState {
    Idle,
    Walking,
    Listening,
    Thinking,
    Talking,
    Sleeping,
    Playful,
    Surprised,
}

impl MateState {
    pub const ALL: [MateState; 8] = [
        MateState::Idle,
        MateState::Walking,
        MateState::Listening,
        MateState::Thinking,
        MateState::Talking,
        MateState::Sleeping,
        MateState::Playful,
        MateState::Surprised,
    ];

    pub fn takes_level(self) -> bool {
        matches!(self, MateState::Listening | MateState::Talking)
    }

    pub fn overlay(self) -> Overlay {
        let mut o = Overlay::default();
        match self {
            MateState::Idle => o.orbit_dots = 1,
            MateState::Thinking => o.orbit_dots = 3,
            MateState::Listening => o.arcs = true,
            MateState::Talking => o.badge = true,
            MateState::Sleeping => o.zs = true,
            MateState::Playful => o.sparkles = true,
            MateState::Surprised => o.alert = true,
            MateState::Walking => {}
        }
        o
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overlay {
    pub zs: bool,
    pub badge: bool,
    pub arcs: bool,
    pub sparkles: bool,
    pub orbit_dots: u32,
    pub alert: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchors {
    pub head_top: [u32; 2],
    pub ear_l: [u32; 2],
    pub ear_r: [u32; 2],
    pub mouth: [u32; 2],
    pub hand: [u32; 2],
}

impl Anchors {
    pub fn all(&self) -> [[u32; 2]; 5] {
        [self.head_top, self.ear_l, self.ear_r, self.mouth, self.hand]
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    pub(crate) row: u32,
    pub(crate) frames: u32,
    #[serde(rename = "loop")]
    pub(crate) looping: bool,
    pub(crate) ms: Vec<u32>,
    pub(crate) bounds: [u32; 4],
    pub(crate) anchors: Anchors,
}

impl Clip {
    pub fn row(&self) -> u32 {
        self.row
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }

    pub fn looping(&self) -> bool {
        self.looping
    }

    pub fn ms(&self) -> &[u32] {
        &self.ms
    }

    pub fn bounds(&self) -> [u32; 4] {
        self.bounds
    }

    pub fn anchors(&self) -> Anchors {
        self.anchors
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub(crate) frame_w: u32,
    pub(crate) frame_h: u32,
    pub(crate) fps: u32,
    pub(crate) states: BTreeMap<MateState, Clip>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    Json(String),
    Sheet(String),
    FrameSize,
    Fps(u32),
    MissingState(MateState),
    NoFrames(MateState),
    RowOutside(MateState),
    FramesOutside(MateState),
    MsCount(MateState),
    BadMs(MateState),
    MustLoop(MateState),
    BoundsOutside(MateState),
    AnchorOutside(MateState),
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ManifestError::Json(e) => write!(f, "manifest is not valid: {e}"),
            ManifestError::Sheet(e) => write!(f, "sprite sheet is not readable: {e}"),
            ManifestError::FrameSize => write!(f, "frame_w and frame_h must be above zero"),
            ManifestError::MissingState(s) => write!(f, "{s:?} is missing"),
            ManifestError::NoFrames(s) => write!(f, "{s:?} has no frames"),
            ManifestError::RowOutside(s) => write!(f, "{s:?} row lies outside the sheet"),
            ManifestError::FramesOutside(s) => write!(f, "{s:?} frames run past the sheet"),
            ManifestError::MsCount(s) => write!(f, "{s:?} ms count differs from frames"),
            ManifestError::BadMs(s) => write!(f, "{s:?} has a frame outside 1..=60000 ms"),
            ManifestError::Fps(fps) => write!(f, "fps {fps} is outside 1..=60"),
            ManifestError::MustLoop(s) => write!(f, "{s:?} must loop"),
            ManifestError::BoundsOutside(s) => write!(f, "{s:?} bounds leave the frame"),
            ManifestError::AnchorOutside(s) => write!(f, "{s:?} has an anchor outside the frame"),
        }
    }
}

impl std::error::Error for ManifestError {}

impl Manifest {
    pub fn parse(json: &str, sheet_w: u32, sheet_h: u32) -> Result<Manifest, ManifestError> {
        let m: Manifest =
            serde_json::from_str(json).map_err(|e| ManifestError::Json(e.to_string()))?;
        m.validate(sheet_w, sheet_h)?;
        Ok(m)
    }

    pub fn bundled(tier: Tier) -> Result<Manifest, ManifestError> {
        let (w, h) = dimensions(tier.png())?;
        Manifest::parse(tier.json(), w, h)
    }

    pub fn clip(&self, state: MateState) -> &Clip {
        &self.states[&state]
    }

    pub fn frame_w(&self) -> u32 {
        self.frame_w
    }

    pub fn frame_h(&self) -> u32 {
        self.frame_h
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    fn validate(&self, sheet_w: u32, sheet_h: u32) -> Result<(), ManifestError> {
        if self.frame_w == 0 || self.frame_h == 0 {
            return Err(ManifestError::FrameSize);
        }
        if !(1..=60).contains(&self.fps) {
            return Err(ManifestError::Fps(self.fps));
        }
        let (fw, fh) = (u64::from(self.frame_w), u64::from(self.frame_h));
        for state in MateState::ALL {
            let c = self
                .states
                .get(&state)
                .ok_or(ManifestError::MissingState(state))?;
            if c.frames == 0 {
                return Err(ManifestError::NoFrames(state));
            }
            if (u64::from(c.row) + 1) * fh > u64::from(sheet_h) {
                return Err(ManifestError::RowOutside(state));
            }
            if u64::from(c.frames) * fw > u64::from(sheet_w) {
                return Err(ManifestError::FramesOutside(state));
            }
            if c.ms.len() != c.frames as usize {
                return Err(ManifestError::MsCount(state));
            }
            if c.ms.iter().any(|ms| !(1..=MAX_MS).contains(ms)) {
                return Err(ManifestError::BadMs(state));
            }
            if !c.looping
                && matches!(
                    state,
                    MateState::Idle | MateState::Listening | MateState::Talking
                )
            {
                return Err(ManifestError::MustLoop(state));
            }
            let [x, y, w, h] = c.bounds.map(u64::from);
            if w == 0 || h == 0 || x + w > fw || y + h > fh {
                return Err(ManifestError::BoundsOutside(state));
            }
            if c.anchors
                .all()
                .iter()
                .any(|&[x, y]| x >= self.frame_w || y >= self.frame_h)
            {
                return Err(ManifestError::AnchorOutside(state));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(row: u32, ms: &str) -> String {
        let states: Vec<String> = [
            "idle",
            "walking",
            "listening",
            "thinking",
            "talking",
            "sleeping",
            "playful",
            "surprised",
        ]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let (r, ms) = if i == 0 { (row, ms) } else { (i as u32, "[100, 100]") };
            format!(
                r#""{name}": {{ "row": {r}, "frames": 2, "loop": true, "ms": {ms}, "bounds": [1, 2, 30, 30], "anchors": {{ "head_top": [16, 2], "ear_l": [8, 10], "ear_r": [24, 10], "mouth": [16, 16], "hand": [31, 31] }} }}"#
            )
        })
        .collect();
        format!(
            r#"{{ "frame_w": 32, "frame_h": 32, "fps": 12, "states": {{ {} }} }}"#,
            states.join(", ")
        )
    }

    #[test]
    fn valid_manifest_parses() {
        let m = Manifest::parse(&json(0, "[100, 200]"), 64, 256).unwrap();
        assert_eq!(m.clip(MateState::Idle).ms, vec![100, 200]);
        assert_eq!(m.clip(MateState::Surprised).row, 7);
        assert_eq!(m.clip(MateState::Idle).bounds, [1, 2, 30, 30]);
    }

    #[test]
    fn row_outside_the_sheet_is_refused() {
        assert_eq!(
            Manifest::parse(&json(8, "[100, 200]"), 64, 256),
            Err(ManifestError::RowOutside(MateState::Idle))
        );
        assert_eq!(
            Manifest::parse(&json(u32::MAX, "[100, 200]"), 64, 256),
            Err(ManifestError::RowOutside(MateState::Idle))
        );
    }

    #[test]
    fn ms_count_must_match_frames() {
        assert_eq!(
            Manifest::parse(&json(0, "[100]"), 64, 256),
            Err(ManifestError::MsCount(MateState::Idle))
        );
        assert_eq!(
            Manifest::parse(&json(0, "[100, 0]"), 64, 256),
            Err(ManifestError::BadMs(MateState::Idle))
        );
        assert_eq!(
            Manifest::parse(&json(0, "[100, 60001]"), 64, 256),
            Err(ManifestError::BadMs(MateState::Idle))
        );
        assert!(Manifest::parse(&json(0, "[1, 60000]"), 64, 256).is_ok());
    }

    #[test]
    fn frames_past_the_sheet_are_refused() {
        assert_eq!(
            Manifest::parse(&json(0, "[100, 200]"), 32, 256),
            Err(ManifestError::FramesOutside(MateState::Idle))
        );
        let none = json(0, "[]").replacen(r#""frames": 2"#, r#""frames": 0"#, 1);
        assert_eq!(
            Manifest::parse(&none, 64, 256),
            Err(ManifestError::NoFrames(MateState::Idle))
        );
        let flat = json(0, "[100, 200]").replace(r#""frame_h": 32"#, r#""frame_h": 0"#);
        assert_eq!(
            Manifest::parse(&flat, 64, 256),
            Err(ManifestError::FrameSize)
        );
    }

    #[test]
    fn fps_must_be_one_to_sixty() {
        for (fps, ok) in [(0, false), (1, true), (60, true), (61, false)] {
            let j = json(0, "[100, 200]").replace(r#""fps": 12"#, &format!(r#""fps": {fps}"#));
            let got = Manifest::parse(&j, 64, 256);
            assert_eq!(got.is_ok(), ok, "{fps}");
            if !ok {
                assert_eq!(got, Err(ManifestError::Fps(fps)));
            }
        }
    }

    #[test]
    fn bounds_must_stay_inside_the_frame() {
        for bad in [
            "[0, 0, 0, 30]",
            "[0, 0, 30, 0]",
            "[3, 0, 30, 30]",
            "[0, 3, 30, 30]",
        ] {
            let j = json(0, "[100, 200]").replacen("[1, 2, 30, 30]", bad, 1);
            assert_eq!(
                Manifest::parse(&j, 64, 256),
                Err(ManifestError::BoundsOutside(MateState::Idle)),
                "{bad}"
            );
        }
        let full = json(0, "[100, 200]").replacen("[1, 2, 30, 30]", "[0, 0, 32, 32]", 1);
        assert!(Manifest::parse(&full, 64, 256).is_ok());
    }

    #[test]
    fn idle_listening_and_talking_must_loop() {
        for (i, state) in MateState::ALL.into_iter().enumerate() {
            let j = json(0, "[100, 200]");
            let at = j.match_indices(r#""loop": true"#).nth(i).unwrap().0;
            let j = format!("{}\"loop\": false{}", &j[..at], &j[at + 12..]);
            let got = Manifest::parse(&j, 64, 256);
            if matches!(
                state,
                MateState::Idle | MateState::Listening | MateState::Talking
            ) {
                assert_eq!(got, Err(ManifestError::MustLoop(state)));
            } else {
                assert!(got.is_ok(), "{state:?}");
            }
        }
    }

    #[test]
    fn old_schema_and_missing_states_are_refused() {
        let old = json(0, "[100, 200]").replace(r#""frame_w": 32, "frame_h": 32"#, r#""cell": 32"#);
        assert!(matches!(
            Manifest::parse(&old, 64, 256),
            Err(ManifestError::Json(_))
        ));
        let missing = r#"{ "frame_w": 32, "frame_h": 32, "fps": 12, "states": {} }"#;
        assert_eq!(
            Manifest::parse(missing, 64, 256),
            Err(ManifestError::MissingState(MateState::Idle))
        );
    }

    #[test]
    fn anchors_must_stay_inside_the_frame() {
        let j = json(0, "[100, 200]").replacen("[31, 31]", "[32, 31]", 1);
        assert_eq!(
            Manifest::parse(&j, 64, 256),
            Err(ManifestError::AnchorOutside(MateState::Idle))
        );
        let j = json(0, "[100, 200]").replacen(r#", "hand": [31, 31]"#, "", 1);
        assert!(
            matches!(Manifest::parse(&j, 64, 256), Err(ManifestError::Json(e)) if e.contains("hand"))
        );
    }

    #[test]
    fn overlays_follow_the_state() {
        assert_eq!(MateState::Walking.overlay(), Overlay::default());
        assert!(MateState::Sleeping.overlay().zs);
        assert!(MateState::Talking.overlay().badge);
        assert!(MateState::Listening.overlay().arcs);
        assert!(MateState::Playful.overlay().sparkles);
        assert!(MateState::Surprised.overlay().alert);
        assert_eq!(MateState::Thinking.overlay().orbit_dots, 3);
        assert_eq!(MateState::Idle.overlay().orbit_dots, 1);
        for state in MateState::ALL {
            let o = state.overlay();
            let shown = [o.zs, o.badge, o.arcs, o.sparkles, o.orbit_dots > 0, o.alert];
            assert!(shown.iter().filter(|&&b| b).count() <= 1, "{state:?}");
        }
    }
}
