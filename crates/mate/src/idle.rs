use crate::state::MateState;

#[derive(Clone, Copy, Debug, Default)]
pub struct Around {
    pub music: bool,
    pub away: bool,
    pub cursor: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scene {
    pub state: MateState,
    pub index: u32,
    pub gaze: i32,
    pub walk: i32,
    pub sway: i32,
    pub notes: bool,
    pub waving: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Rest,
    Wave,
    Walk(i32),
}

const GAZE_DEADZONE: f32 = 40.0;
const WAVE_MS: u64 = 2_000;
const BEAT_MS: u64 = 220;
const STEP_MS: u64 = 150;

pub struct Idler {
    seed: u64,
    act: Act,
    since: u64,
    until: u64,
}

impl Idler {
    pub fn new(seed: u64, now: u64) -> Idler {
        let mut idler = Idler {
            seed: seed | 1,
            act: Act::Rest,
            since: now,
            until: now,
        };
        idler.until = now + idler.roll(6_000, 14_000);
        idler
    }

    fn roll(&mut self, low: u64, high: u64) -> u64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        low + self.seed % (high - low)
    }

    pub fn turn(&mut self) {
        if let Act::Walk(way) = self.act {
            self.act = Act::Walk(-way);
        }
    }

    pub fn rest(&mut self, now: u64) {
        self.act = Act::Rest;
        self.since = now;
        self.until = now + self.roll(6_000, 14_000);
    }

    fn advance(&mut self, now: u64) {
        if now < self.until {
            return;
        }
        if self.act != Act::Rest {
            self.rest(now);
            return;
        }
        let pick = self.roll(0, 3);
        let way = if self.roll(0, 2) == 0 { -1 } else { 1 };
        let (act, ms) = if pick == 0 {
            (Act::Wave, WAVE_MS)
        } else {
            (Act::Walk(way), self.roll(3_000, 7_000))
        };
        self.act = act;
        self.since = now;
        self.until = now + ms;
    }

    pub fn scene(&mut self, now: u64, around: Around) -> Scene {
        let still = Scene {
            state: MateState::Idle,
            index: 0,
            gaze: 0,
            walk: 0,
            sway: 0,
            notes: false,
            waving: false,
        };
        if around.music {
            self.rest(now);
            let beat = now / BEAT_MS;
            return Scene {
                state: MateState::Listening,
                index: (beat % 3) as u32,
                sway: if beat % 4 < 2 { -1 } else { 1 },
                notes: true,
                ..still
            };
        }
        if around.away {
            self.rest(now);
            return Scene {
                state: MateState::Sleeping,
                index: (now / 700 % 3) as u32,
                ..still
            };
        }
        self.advance(now);
        match self.act {
            Act::Rest => {
                let blink = (now - self.since) % 2_010;
                let index = if blink < 1_800 {
                    0
                } else {
                    1 + (blink - 1_800) / 70
                };
                let gaze = around.cursor.map_or(0, |dx| {
                    if dx.abs() < GAZE_DEADZONE {
                        0
                    } else {
                        dx.signum() as i32
                    }
                });
                Scene {
                    index: index as u32,
                    gaze,
                    ..still
                }
            }
            Act::Wave => Scene {
                state: MateState::Talking,
                index: 2,
                waving: true,
                sway: if ((now - self.since) / 250).is_multiple_of(2) {
                    0
                } else {
                    1
                },
                ..still
            },
            Act::Walk(way) => Scene {
                state: MateState::Walking,
                index: ((now - self.since) / STEP_MS % 4) as u32,
                walk: way,
                ..still
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Manifest, Tier};

    #[test]
    fn music_makes_her_dance_and_absence_makes_her_sleep() {
        let mut i = Idler::new(1, 0);
        let dance = i.scene(
            0,
            Around {
                music: true,
                away: true,
                cursor: None,
            },
        );
        assert!(dance.notes && dance.state == MateState::Listening);
        let asleep = i.scene(
            10,
            Around {
                away: true,
                ..Around::default()
            },
        );
        assert_eq!(asleep.state, MateState::Sleeping);
    }

    #[test]
    fn resting_eyes_follow_the_cursor() {
        let mut i = Idler::new(1, 0);
        let gaze = |i: &mut Idler, dx| {
            let around = Around {
                cursor: Some(dx),
                ..Around::default()
            };
            i.scene(100, around).gaze
        };
        assert_eq!(
            [gaze(&mut i, -300.0), gaze(&mut i, 5.0), gaze(&mut i, 300.0)],
            [-1, 0, 1]
        );
    }

    #[test]
    fn now_and_then_she_waves_and_walks_and_every_frame_exists() {
        let manifest = Manifest::bundled(Tier::S32).unwrap();
        let mut i = Idler::new(7, 0);
        let (mut waved, mut walked, mut rested) = (false, false, 0);
        for now in (0..600_000).step_by(50) {
            let s = i.scene(now, Around::default());
            assert!(s.index < manifest.clip(s.state).frames(), "{s:?}");
            waved |= s.waving;
            walked |= s.walk != 0;
            rested += u32::from(s.state == MateState::Idle);
        }
        assert!(waved && walked && rested > 6_000, "{rested}");
    }
}
