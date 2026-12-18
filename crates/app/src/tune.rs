//! The questions that measure a strip. Only the user can see it, so each step shows something and
//! asks about it.

use lantern_core::{
    ble::Address,
    strip::{MAX_FLOOR, StripProfile},
};

/// Where the white balance starts: strips of this kind mostly look too blue.
const TYPICAL_GAIN: [u8; 3] = [255, 220, 160];
/// Bright enough to judge white by, without blinding.
const WHITE: f32 = 0.6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Black,
    /// The lowest visible level of one channel.
    Level(usize),
    Brightness,
    White,
}

const STEPS: [Step; 6] = [
    Step::Black,
    Step::Level(0),
    Step::Level(1),
    Step::Level(2),
    Step::Brightness,
    Step::White,
];

pub struct Tuning {
    pub address: Address,
    /// The place in [`STEPS`].
    pub at: usize,
    pub level: u8,
    pub dim: bool,
    pub profile: StripProfile,
}

impl Tuning {
    pub fn new(address: Address) -> Self {
        Self {
            address,
            at: 0,
            level: 0,
            dim: false,
            profile: StripProfile {
                gain: TYPICAL_GAIN,
                ..StripProfile::default()
            },
        }
    }

    fn step(&self) -> Step {
        STEPS[self.at]
    }

    /// The colour and the brightness to look at now.
    pub fn shown(&self) -> ([u8; 3], u8) {
        match self.step() {
            Step::Black => ([0; 3], 100),
            Step::Level(channel) => {
                let mut color = [0; 3];
                color[channel] = self.level;
                (color, 100)
            }
            Step::Brightness => ([200; 3], if self.dim { 20 } else { 100 }),
            Step::White => {
                let part = |gain: u8| (f32::from(gain) * WHITE).round() as u8;
                (self.profile.gain.map(part), 100)
            }
        }
    }

    pub fn set_level(&mut self, level: f32) {
        self.level = (level as u8).min(MAX_FLOOR);
    }

    pub fn set_gain(&mut self, channel: usize, percent: f32) {
        if let Some(gain) = self.profile.gain.get_mut(channel) {
            *gain = (percent.clamp(20.0, 100.0) * 2.55).round() as u8;
        }
    }

    /// Takes the answer and goes on. Gives the finished profile after the last step.
    pub fn answer(&mut self, yes: bool) -> Option<StripProfile> {
        match self.step() {
            Step::Black => self.profile.dark_by_power = !yes,
            Step::Level(channel) => self.profile.floor[channel] = self.level.max(1),
            Step::Brightness => self.profile.scale_brightness = !yes,
            Step::White => {
                // Only the relation counts, so nothing is dimmed that need not be.
                let most = self.profile.gain.into_iter().max().map_or(1.0, f32::from);
                let full = |gain: u8| (f32::from(gain) * 255.0 / most).round() as u8;
                self.profile.gain = self.profile.gain.map(full);
                return Some(self.profile);
            }
        }
        self.at += 1;
        self.level = 0;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answers_become_a_profile() {
        let mut tuning = Tuning::new(Address(1));
        assert_eq!(tuning.shown(), ([0; 3], 100));
        assert!(tuning.answer(false).is_none());
        for (channel, level) in [(0, 12.0), (1, 0.0), (2, 900.0)] {
            assert_eq!(tuning.shown(), ([0; 3], 100), "each starts in the dark");
            tuning.set_level(level);
            let shown = tuning.shown().0;
            assert_eq!(shown[channel], (level as u8).min(MAX_FLOOR));
            assert_eq!(
                shown.iter().filter(|c| **c > 0).count(),
                usize::from(level > 0.0)
            );
            assert!(tuning.answer(true).is_none());
        }
        assert_eq!(tuning.shown().1, 100);
        tuning.dim = true;
        assert_eq!(tuning.shown().1, 20);
        assert!(tuning.answer(false).is_none());
        tuning.set_gain(0, 80.0);
        tuning.set_gain(1, 40.0);
        tuning.set_gain(2, 0.0);
        tuning.set_gain(9, 50.0);
        assert_eq!(tuning.shown(), ([122, 61, 31], 100));
        let expected = StripProfile {
            gain: [255, 128, 64],
            floor: [12, 1, MAX_FLOOR],
            dark_by_power: true,
            scale_brightness: true,
        };
        assert_eq!(tuning.answer(true), Some(expected));
    }
}
