//! Photosensitivity limit shared by everything that colours the light.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const MAX_FLASHES_PER_SECOND: usize = 3;
/// A flash is a pair of opposing transitions, so this is the budget in one window.
pub const MAX_TRANSITIONS: usize = MAX_FLASHES_PER_SECOND * 2;
const FLASH_WINDOW: Duration = Duration::from_millis(1050);
pub const SIGNALS: usize = 3;
/// WCAG 2.3.1: 10 % relative luminance, and 20/320 for saturated red.
pub const THRESHOLDS: [f32; SIGNALS] = [0.1, 0.1, 0.0625];

/// Luminance for a light that applies gamma, luminance for one that does not, and red excess.
pub fn signals(color: [u8; 3]) -> [f32; SIGNALS] {
    let raw = color.map(|c| f32::from(c) / 255.0);
    let linear = raw.map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let luminance = |[r, g, b]: [f32; 3]| 0.2126 * r + 0.7152 * g + 0.0722 * b;
    [
        luminance(linear),
        luminance(raw),
        (raw[0] - raw[1] - raw[2]).max(0.0),
    ]
}

#[derive(Debug, Default, Clone)]
struct Swing {
    extreme: f32,
    /// +1 rising, -1 falling, 0 before the first transition.
    direction: f32,
    transitions: VecDeque<Instant>,
}

impl Swing {
    fn reverses(&self, value: f32, threshold: f32) -> bool {
        let delta = value - self.extreme;
        if self.direction == 0.0 {
            delta.abs() >= threshold
        } else {
            -delta * self.direction >= threshold
        }
    }
}

/// Keeps the output at three flashes per second or fewer, whatever the reactions ask for.
#[derive(Debug, Default)]
pub struct FlashLimiter {
    seeded: bool,
    swings: [Swing; SIGNALS],
}

impl FlashLimiter {
    /// Whether `color` may be shown now. If not, keep the last colour and ask again later.
    pub fn allows(&mut self, color: [u8; 3], now: Instant) -> bool {
        let values = signals(color);
        self.swings
            .iter_mut()
            .zip(values)
            .zip(THRESHOLDS)
            .all(|((s, v), threshold)| {
                s.transitions
                    .retain(|&t| now.saturating_duration_since(t) < FLASH_WINDOW);
                !s.reverses(v, threshold) || s.transitions.len() < MAX_TRANSITIONS
            })
    }

    /// Records a colour that is shown.
    pub fn commit(&mut self, color: [u8; 3], now: Instant) {
        let values = signals(color);
        for ((s, v), threshold) in self.swings.iter_mut().zip(values).zip(THRESHOLDS) {
            if !self.seeded {
                s.extreme = v;
            } else if s.reverses(v, threshold) {
                s.direction = (v - s.extreme).signum();
                s.extreme = v;
                s.transitions.push_back(now);
                if s.transitions.len() > MAX_TRANSITIONS {
                    s.transitions.pop_front();
                }
            } else if (v - s.extreme) * s.direction > 0.0 {
                s.extreme = v;
            }
        }
        self.seeded = true;
    }
}

/// Light output to perceived lightness. A fade that is even in this space looks even.
const GAMMA: f32 = 2.2;

pub fn perceived(color: [u8; 3]) -> [f32; 3] {
    color.map(|c| (f32::from(c) / 255.0).powf(1.0 / GAMMA))
}

/// The inverse of [`perceived`].
pub fn light(levels: [f32; 3]) -> [u8; 3] {
    levels.map(|v| (v.clamp(0.0, 1.0).powf(GAMMA) * 255.0).round() as u8)
}

/// The largest difference of any channel.
pub fn distance<const N: usize>(a: [f32; N], b: [f32; N]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max)
}

/// Values that follow a target without jumps or overshoot and keep their speed when the target
/// moves (a critically damped spring). They lag a steady motion by `2 / rate` seconds and cover
/// 95 % of a step in `4.7 / rate`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glide<const N: usize> {
    pub at: [f32; N],
    speed: [f32; N],
}

impl<const N: usize> Glide<N> {
    pub fn new(at: [f32; N]) -> Self {
        Self {
            at,
            speed: [0.0; N],
        }
    }

    /// Exact for any `dt`, so an uneven frame does not distort the curve.
    pub fn step(&mut self, target: [f32; N], rate: f32, dt: f32) {
        let decay = (-rate * dt).exp();
        for (i, target) in target.into_iter().enumerate() {
            let gap = self.at[i] - target;
            let push = (self.speed[i] + rate * gap) * dt;
            self.at[i] = target + (gap + push) * decay;
            self.speed[i] = (self.speed[i] - rate * push) * decay;
            if (self.at[i] - target).abs() < 0.002 && self.speed[i].abs() < 0.02 {
                (self.at[i], self.speed[i]) = (target, 0.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_level_survives_the_round_trip() {
        for c in 0..=255 {
            assert_eq!(light(perceived([c; 3])), [c; 3]);
        }
    }

    #[test]
    fn a_glide_starts_softly_settles_exactly_and_does_not_depend_on_the_frame_rate() {
        let run = |steps: u32| {
            let mut glide = Glide::new([0.0]);
            for _ in 0..steps {
                glide.step([1.0], 10.0, 0.5 / steps as f32);
            }
            glide.at[0]
        };
        assert!((run(5) - run(50)).abs() < 1e-3);
        assert!((0.94..0.98).contains(&run(10)));

        let mut glide = Glide::new([0.0]);
        let mut largest = 0.0f32;
        for _ in 0..40 {
            let before = glide.at[0];
            glide.step([1.0], 10.0, 0.05);
            assert!(glide.at[0] >= before && glide.at[0] <= 1.0);
            largest = largest.max(glide.at[0] - before);
        }
        assert!(largest < 0.19, "{largest}");
        assert_eq!(glide, Glide::new([1.0]));
    }
}
