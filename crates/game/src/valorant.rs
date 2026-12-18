//! Light looks and score keeping for Valorant. Pure: pictures are read elsewhere.
//!
//! Only what the player already sees on the screen is used, never the game or its services.

use std::time::{Duration, Instant};

use lantern_flash::perceived;
use serde::{Deserialize, Serialize};

use crate::GameEvent;

pub const EXE: &str = "valorant-win64-shipping.exe";

/// The light below the reactions while Valorant is played.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    /// The colour of the screen, as in every other game.
    #[default]
    Screen,
    /// The palette of an agent, drifting slowly.
    Agent,
    /// Dim and calm, warmer as health falls.
    Combat,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ValorantConfig {
    pub look: Look,
    /// A name from [`AGENTS`]. Any other counts as the first one.
    pub agent: String,
}

#[derive(Debug)]
pub struct Agent {
    pub name: &'static str,
    pub colors: [[u8; 3]; 3],
}

const fn agent(name: &'static str, colors: [[u8; 3]; 3]) -> Agent {
    Agent { name, colors }
}

/// The roster of December 2026 in alphabetical order. The colours are this app's own choice.
pub static AGENTS: &[Agent] = &[
    agent("Astra", [[110, 30, 190], [190, 120, 30], [60, 20, 130]]),
    agent("Breach", [[200, 70, 10], [210, 120, 30], [130, 35, 10]]),
    agent("Brimstone", [[190, 55, 10], [150, 90, 35], [120, 25, 5]]),
    agent("Chamber", [[200, 140, 40], [25, 45, 110], [170, 120, 70]]),
    agent("Clove", [[200, 60, 130], [130, 80, 200], [40, 140, 150]]),
    agent("Cypher", [[70, 130, 190], [130, 160, 190], [25, 60, 120]]),
    agent("Deadlock", [[60, 160, 200], [130, 170, 200], [20, 70, 130]]),
    agent("Fade", [[130, 15, 30], [60, 30, 110], [20, 70, 80]]),
    agent("Gekko", [[110, 200, 30], [200, 180, 30], [190, 50, 140]]),
    agent("Harbor", [[10, 130, 150], [20, 80, 170], [180, 130, 50]]),
    agent("Hush", [[190, 70, 120], [120, 90, 170], [60, 70, 110]]),
    agent("Iso", [[90, 40, 200], [140, 80, 210], [35, 30, 130]]),
    agent("Jett", [[70, 160, 210], [150, 190, 210], [30, 100, 180]]),
    agent("KAY/O", [[40, 80, 200], [20, 150, 190], [90, 50, 170]]),
    agent("Killjoy", [[200, 160, 10], [60, 170, 60], [100, 50, 150]]),
    agent("Miks", [[200, 40, 90], [30, 120, 200], [190, 100, 30]]),
    agent("Neon", [[20, 90, 210], [200, 190, 30], [20, 30, 120]]),
    agent("Omen", [[40, 40, 150], [80, 40, 170], [20, 90, 130]]),
    agent("Phoenix", [[210, 80, 0], [210, 150, 20], [180, 25, 0]]),
    agent("Raze", [[210, 100, 0], [200, 40, 80], [190, 160, 20]]),
    agent("Reyna", [[140, 20, 180], [190, 30, 130], [70, 10, 130]]),
    agent("Sage", [[20, 170, 140], [120, 190, 170], [10, 100, 120]]),
    agent("Skye", [[60, 160, 40], [170, 130, 40], [20, 110, 60]]),
    agent("Sova", [[30, 90, 200], [170, 130, 60], [90, 150, 200]]),
    agent("Tejo", [[200, 110, 20], [110, 110, 40], [180, 50, 20]]),
    agent("Veto", [[20, 150, 110], [60, 60, 160], [150, 120, 40]]),
    agent("Viper", [[70, 190, 20], [20, 100, 30], [150, 180, 30]]),
    agent("Vyse", [[110, 60, 180], [170, 60, 110], [90, 100, 150]]),
    agent("Waylay", [[30, 170, 200], [200, 80, 160], [200, 150, 70]]),
    agent("Yoru", [[10, 40, 200], [40, 120, 210], [80, 30, 160]]),
];

/// Place of an agent in [`AGENTS`], the first one for a name that is not there.
pub fn agent_index(name: &str) -> usize {
    AGENTS.iter().position(|a| a.name == name).unwrap_or(0)
}

type Rgb = [f32; 3];

/// Seconds from one colour of an agent to the next.
const DRIFT: f32 = 14.0;
/// How bright the agent light stays in the dark, and the level of the screen that gives it all.
const DIM: f32 = 0.35;
const FULL_AT: f32 = 0.7;
const CALM: [u8; 3] = [12, 20, 40];
const TENSE: [u8; 3] = [70, 18, 6];

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// The light of an agent after this many seconds, in perceived lightness. `scene` is the colour
/// of the screen.
pub(crate) fn agent_light(name: &str, seconds: f32, scene: Option<[u8; 3]>) -> Rgb {
    let colors = AGENTS[agent_index(name)].colors.map(perceived);
    let at = (seconds / DRIFT).rem_euclid(colors.len() as f32);
    let from = at as usize % colors.len();
    let t = at.fract();
    let drift = mix(
        colors[from],
        colors[(from + 1) % colors.len()],
        t * t * (3.0 - 2.0 * t),
    );
    let level = scene.map_or(1.0, |c| {
        let bright = perceived(c).into_iter().fold(0.0, f32::max);
        DIM + (1.0 - DIM) * (bright / FULL_AT).min(1.0)
    });
    drift.map(|c| c * level)
}

pub(crate) fn combat_light(health: Option<f32>) -> Rgb {
    let tension = 1.0 - health.unwrap_or(1.0);
    mix(perceived(CALM), perceived(TENSE), tension)
}

/// Own team first, then the enemy.
pub(crate) type Score = (u32, u32);

/// Tells won and lost rounds from the two score numbers.
#[derive(Debug, Default)]
pub(crate) struct ScoreTracker {
    stable: Option<Score>,
    candidate: Option<(Score, u32)>,
    read_at: Option<Instant>,
    changed_at: Option<Instant>,
}

impl ScoreTracker {
    /// After so long without a number another match may be on.
    const FORGET_AFTER: Duration = Duration::from_secs(10);
    /// No round is this short, but points of deathmatch modes are.
    const ROUND_MIN: Duration = Duration::from_secs(20);

    /// A new score was read that needs another look.
    pub(crate) fn is_waiting(&self) -> bool {
        self.candidate.is_some()
    }

    pub(crate) fn feed(&mut self, read: Option<Score>, now: Instant) -> Option<GameEvent> {
        let Some(score) = read else {
            self.candidate = None;
            return None;
        };
        if self
            .read_at
            .replace(now)
            .is_some_and(|t| now - t > Self::FORGET_AFTER)
        {
            (self.stable, self.candidate) = (None, None);
        }
        if self.stable == Some(score) {
            self.candidate = None;
            return None;
        }
        let result = self.stable.and_then(|(own, enemy)| {
            if score == (own + 1, enemy) {
                Some(GameEvent::RoundWon)
            } else if score == (own, enemy + 1) {
                Some(GameEvent::RoundLost)
            } else {
                None
            }
        });
        let reads = match self.candidate {
            Some((same, n)) if same == score => n + 1,
            _ => 1,
        };
        self.candidate = Some((score, reads));
        // Swapped sides, a new match and misread digits look like jumps, so they need more.
        let needed = if self.stable.is_none() || result.is_some() {
            2
        } else {
            3
        };
        if reads < needed {
            return None;
        }
        let known = self.stable.replace(score).is_some();
        self.candidate = None;
        let before = self.changed_at;
        if known {
            self.changed_at = Some(now);
        }
        result.filter(|_| before.is_none_or(|t| now - t >= Self::ROUND_MIN))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds one read per second. Gives the results with the second they came at.
    fn play(reads: &[(u64, Option<Score>)]) -> Vec<(u64, GameEvent)> {
        let (mut tracker, start, mut at) = (ScoreTracker::default(), Instant::now(), 0);
        let mut out = vec![];
        for &(seconds, score) in reads {
            for _ in 0..seconds {
                let event = tracker.feed(score, start + Duration::from_secs(at));
                out.extend(event.map(|e| (at, e)));
                at += 1;
            }
        }
        out
    }

    #[test]
    fn a_round_is_won_on_the_left_and_lost_on_the_right() {
        use GameEvent::{RoundLost, RoundWon};
        let match_ = [
            (60, Some((0, 0))),
            (80, Some((1, 0))),
            (80, Some((1, 1))),
            (80, Some((2, 1))),
        ];
        assert_eq!(
            play(&match_),
            [(61, RoundWon), (141, RoundLost), (221, RoundWon)]
        );
        // A gap at the moment of the change only delays it.
        let gap = [(60, Some((9, 9))), (5, None), (9, Some((9, 10)))];
        assert_eq!(play(&gap), [(66, RoundLost)]);
    }

    #[test]
    fn nothing_else_counts_as_a_round() {
        for reads in [
            // Joining late, swapped sides, a new match, a jump.
            vec![(30, Some((3, 4)))],
            vec![(60, Some((7, 5))), (30, Some((5, 7)))],
            vec![(60, Some((13, 9))), (30, Some((0, 0)))],
            vec![(60, Some((2, 2))), (30, Some((3, 3))), (30, Some((3, 8)))],
            // One misread, one after another, and one that stays for a while.
            vec![
                (60, Some((5, 5))),
                (1, Some((6, 5))),
                (30, Some((5, 5))),
                (1, Some((6, 5))),
                (1, None),
                (1, Some((6, 5))),
                (30, Some((5, 5))),
            ],
            vec![(60, Some((10, 3))), (9, Some((1, 3))), (30, Some((10, 3)))],
            // Another match after a long gap.
            vec![(60, Some((4, 2))), (30, None), (30, Some((5, 2)))],
        ] {
            assert_eq!(play(&reads), [], "{reads:?}");
        }
        // Points every few seconds are no rounds, whatever mode that is.
        let points: Vec<_> = (2..40).map(|n| (4, Some((n, 0)))).collect();
        assert!(play(&points).len() <= 1);
    }

    #[test]
    fn the_agent_list_is_sorted_and_a_wrong_name_is_harmless() {
        assert!(AGENTS.is_sorted_by(|a, b| a.name.to_lowercase() < b.name.to_lowercase()));
        assert_eq!(AGENTS[agent_index("Jett")].name, "Jett");
        assert_eq!((agent_index(""), agent_index("jett2")), (0, 0));
    }

    #[test]
    fn the_agent_light_drifts_slowly_and_dims_with_the_scene() {
        for agent in AGENTS {
            let at = |s: f32| agent_light(agent.name, s, None);
            for i in 0..200 {
                let s = i as f32 * 0.3;
                let step = lantern_flash::distance(at(s), at(s + 0.2));
                assert!(step < 0.02, "{} {step}", agent.name);
            }
            assert_eq!(at(0.0), perceived(agent.colors[0]));
            let peak = |c: Rgb| c.into_iter().fold(0.0, f32::max);
            let levels = [[0; 3], [40; 3], [255; 3]]
                .map(|scene| peak(agent_light(agent.name, 3.0, Some(scene))));
            assert!(levels.is_sorted() && levels[0] < 0.4 * levels[2]);
        }
    }

    #[test]
    fn combat_is_dim_and_warms_with_lost_health() {
        let reds = [1.0, 0.7, 0.4, 0.1].map(|h| combat_light(Some(h))[0]);
        assert!(reds.is_sorted() && reds[0] < reds[3]);
        assert_eq!(combat_light(None), combat_light(Some(1.0)));
    }
}
