//! What the crescent does on its own: it blinks, sometimes twice, looks after the pointer and gets
//! dizzy when it is poked too fast. The pokes, the second blink and the look are ported from a
//! work under the MIT license, see `LICENSES/island-MIT.txt`.

use std::time::{Duration, Instant};

/// So many pokes within [`FAST`] make it dizzy.
const POKES: usize = 3;
const FAST: Duration = Duration::from_millis(1700);
/// How long it stays dizzy.
pub const DIZZY: Duration = Duration::from_millis(3300);
/// The second blink of a double one comes this long after the first.
const AGAIN: Duration = Duration::from_millis(150);
/// The look reaches three quarters of its way when the pointer is this far, in DIP.
const FAR: f32 = 200.0;
/// How much of the way to the pointer is left after a sixteenth of a second.
const LAG: f32 = 0.55;

/// What a click on the mascot means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poke {
    Listen,
    Dizzy,
    /// It is still dizzy.
    Nothing,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Pokes {
    last: [Option<Instant>; POKES - 1],
    dizzy: Option<Instant>,
}

impl Pokes {
    pub fn poke(&mut self, now: Instant) -> Poke {
        let within = |at: Option<Instant>, time| {
            at.is_some_and(|at| now.saturating_duration_since(at) < time)
        };
        if within(self.dizzy, DIZZY) {
            return Poke::Nothing;
        }
        if self.last.iter().all(|&at| within(at, FAST)) {
            *self = Self {
                dizzy: Some(now),
                ..Self::default()
            };
            return Poke::Dizzy;
        }
        self.last.rotate_left(1);
        self.last[POKES - 2] = Some(now);
        Poke::Listen
    }
}

/// How long the eyes stay open before the next blink, from any `seed`; `just` after a first blink
/// about one in five comes again at once.
pub fn next_blink(seed: u64, just: bool) -> (Duration, bool) {
    if just && seed % 100 < 22 {
        return (AGAIN, true);
    }
    (Duration::from_millis(2500 + (seed >> 8) % 3500), false)
}

/// Where the eyes look, each way from -1 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gaze {
    pub x: f32,
    pub y: f32,
}

impl Gaze {
    /// The look at a pointer `dx`, `dy` DIP away from the face.
    pub fn at(dx: f32, dy: f32) -> Self {
        Self {
            x: (dx / FAR).tanh(),
            y: (dy / FAR).tanh(),
        }
    }

    /// The look on its way to `goal` after `beats` sixteenths of a second.
    pub fn follow(self, goal: Self, beats: f32) -> Self {
        let step = 1.0 - LAG.powf(beats.max(0.0));
        let to = |from: f32, goal: f32| {
            let next = from + (goal - from) * step;
            // Close enough is there, so a pointer at rest changes nothing.
            if (goal - next).abs() < 0.005 {
                goal
            } else {
                next
            }
        };
        Self {
            x: to(self.x, goal.x),
            y: to(self.y, goal.y),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_fast_pokes_make_it_dizzy_and_slow_ones_do_not() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut pokes = Pokes::default();
        assert_eq!(pokes.poke(ms(0)), Poke::Listen);
        assert_eq!(pokes.poke(ms(800)), Poke::Listen);
        assert_eq!(pokes.poke(ms(1600)), Poke::Dizzy);
        assert_eq!(pokes.poke(ms(1700)), Poke::Nothing);
        assert_eq!(pokes.poke(ms(4800)), Poke::Nothing);
        assert_eq!(
            pokes.poke(ms(4900)),
            Poke::Listen,
            "it starts to count anew"
        );
        let mut slow = Pokes::default();
        for n in 0..6 {
            assert_eq!(slow.poke(ms(n * 900)), Poke::Listen, "{n}");
        }
    }

    #[test]
    fn blinks_come_apart_and_sometimes_twice() {
        let mut twice = 0;
        for seed in 0..1000_u64 {
            let seed = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            let (gap, again) = next_blink(seed, true);
            if again {
                twice += 1;
                assert_eq!(gap, AGAIN);
            }
            let (gap, again) = next_blink(seed, false);
            assert!(!again && (2500..6000).contains(&gap.as_millis()), "{gap:?}");
        }
        assert!((150..300).contains(&twice), "{twice} of 1000");
    }

    #[test]
    fn the_look_follows_the_pointer_the_same_at_any_frame_rate() {
        let goal = Gaze::at(400.0, -30.0);
        assert!(goal.x > 0.9 && goal.x < 1.0 && goal.y < 0.0 && goal.y > -0.2);
        let whole = Gaze::default().follow(goal, 1.0);
        let parts = (0..4).fold(Gaze::default(), |gaze, _| gaze.follow(goal, 0.25));
        assert!((whole.x - parts.x).abs() < 1e-4, "{whole:?} {parts:?}");
        let there = (0..40).fold(Gaze::default(), |gaze, _| gaze.follow(goal, 1.0));
        assert_eq!(there, goal, "it arrives, and then rests");
        assert_eq!(there.follow(goal, 1.0), goal);
    }
}
