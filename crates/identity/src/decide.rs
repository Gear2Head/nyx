//! What a voice score and a face score say together. Stranger needs evidence, as it records;
//! owner needs the voice, as a photo would pass for a face.

/// CAM++ cosine scores: the same speaker is usually above the first, another below the last.
// shortcut: fixed thresholds, not yet measured on the owner's microphone and camera.
pub const VOICE_SURE: f32 = 0.50;
pub const VOICE_NEAR: f32 = 0.35;
pub const VOICE_OTHER: f32 = 0.20;
/// SFace's published cosine threshold is 0.363.
pub const FACE_SAME: f32 = 0.40;
pub const FACE_OTHER: f32 = 0.20;
/// Shorter speech than this never calls anyone a stranger.
pub const ENOUGH_SAMPLES: usize = 16_000 * 3 / 2;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scores {
    /// `None` when it could not be measured.
    pub voice: Option<f32>,
    /// The speech was at least [`ENOUGH_SAMPLES`] long.
    pub long: bool,
    /// `None` without a camera, an enrolled face or a face in front of it.
    pub face: Option<f32>,
    /// The owner's face is known, so a missing score is itself a sign.
    pub enrolled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Owner,
    /// The owner's voice, but the camera saw nobody: a dark room or a recording. The owner with
    /// the typed code, else [`Verdict::Unsure`].
    Unseen,
    /// Perhaps the owner: enough inside the owner's grace, a code outside it.
    Unsure,
    /// Not measured or not like the owner: no grace, but too little to record.
    Unknown,
    Stranger,
}

pub fn decide(scores: Scores) -> Verdict {
    let Some(voice) = scores.voice else {
        return Verdict::Unknown;
    };
    let same_face = scores.face.is_some_and(|face| face >= FACE_SAME);
    let other_face = scores.face.is_some_and(|face| face < FACE_OTHER);
    // Another face with the owner's voice may be a played recording.
    if voice >= VOICE_SURE && !other_face || voice >= VOICE_NEAR && same_face {
        if scores.enrolled && scores.face.is_none() {
            Verdict::Unseen
        } else {
            Verdict::Owner
        }
    } else if voice < VOICE_OTHER && scores.long && !same_face {
        Verdict::Stranger
    } else if voice < VOICE_OTHER {
        Verdict::Unknown
    } else {
        Verdict::Unsure
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(voice: Option<f32>, long: bool, face: Option<f32>) -> Verdict {
        decide(Scores {
            voice,
            long,
            face,
            enrolled: face.is_some(),
        })
    }

    #[test]
    fn a_known_face_that_is_not_seen_leaves_a_sure_voice_in_doubt() {
        let blind = |voice| {
            decide(Scores {
                voice: Some(voice),
                long: true,
                face: None,
                enrolled: true,
            })
        };
        assert_eq!(blind(0.7), Verdict::Unseen);
        assert_eq!(blind(0.4), Verdict::Unsure, "a near voice is no better");
        assert_eq!(blind(0.1), Verdict::Stranger);
    }

    #[test]
    fn verdicts() {
        assert_eq!(of(Some(0.7), true, None), Verdict::Owner);
        assert_eq!(of(Some(0.7), true, Some(0.6)), Verdict::Owner);
        assert_eq!(of(Some(0.4), false, Some(0.6)), Verdict::Owner);
        assert_eq!(of(Some(0.4), true, None), Verdict::Unsure);
        assert_eq!(of(Some(0.7), true, Some(0.05)), Verdict::Unsure, "replay");
        assert_eq!(of(Some(0.1), true, None), Verdict::Stranger);
        assert_eq!(of(Some(0.1), true, Some(0.05)), Verdict::Stranger);
        assert_eq!(of(Some(0.1), false, None), Verdict::Unknown, "too short");
        assert_eq!(of(Some(0.1), true, Some(0.6)), Verdict::Unknown, "a face");
    }

    #[test]
    fn a_face_alone_or_no_voice_is_never_owner_or_stranger() {
        assert_eq!(of(None, true, Some(0.9)), Verdict::Unknown);
        assert_eq!(of(None, true, Some(0.0)), Verdict::Unknown);
        assert_eq!(of(Some(0.3), true, Some(0.9)), Verdict::Unsure);
    }
}
