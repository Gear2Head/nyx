use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;

pub const SHEET_PNG: &[u8] = include_bytes!("../assets/sprites/nyx_sheet.png");
pub const MAX_MS: u32 = 60_000;
pub const MANIFEST_JSON: &str = include_str!("../assets/sprites/nyx_manifest.json");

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

    pub fn bundled() -> Result<Manifest, ManifestError> {
        let (w, h) = image::ImageReader::with_format(
            std::io::Cursor::new(SHEET_PNG),
            image::ImageFormat::Png,
        )
        .into_dimensions()
        .map_err(|e| ManifestError::Sheet(e.to_string()))?;
        Manifest::parse(MANIFEST_JSON, w, h)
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
                r#""{name}": {{ "row": {r}, "frames": 2, "loop": true, "ms": {ms}, "bounds": [1, 2, 30, 30] }}"#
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
    fn bundled_sheet_matches_its_manifest() {
        let m = Manifest::bundled().unwrap();
        let sheet = image::load_from_memory_with_format(SHEET_PNG, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8();
        assert!(sheet.as_raw().len() < 1_200_000);
        for state in MateState::ALL {
            let c = m.clip(state);
            let [bx, by, bw, bh] = c.bounds;
            let mut seen = [u32::MAX, u32::MAX, 0, 0];
            for f in 0..c.frames {
                for y in 0..m.frame_h {
                    for x in 0..m.frame_w {
                        let a = sheet.get_pixel(f * m.frame_w + x, c.row * m.frame_h + y)[3];
                        assert!(a == 0 || a == 255, "{state:?} frame {f} has alpha {a}");
                        if a == 255 {
                            seen = [
                                seen[0].min(x),
                                seen[1].min(y),
                                seen[2].max(x + 1),
                                seen[3].max(y + 1),
                            ];
                        }
                    }
                }
            }
            assert!(seen[0] != u32::MAX, "{state:?} is empty");
            assert_eq!(
                [seen[0], seen[1], seen[2] - seen[0], seen[3] - seen[1]],
                [bx, by, bw, bh],
                "{state:?} bounds"
            );
        }
    }
}
