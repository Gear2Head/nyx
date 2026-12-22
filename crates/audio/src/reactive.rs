use lantern_flash::{Glide, light, perceived};
use serde::{Deserialize, Deserializer, Serialize};

use crate::analyzer::AudioFrame;
use crate::live::{Live, Setting};

/// Keeps the steps within three flashes a second.
const STEP_COOLDOWN: f64 = 0.36;
const MAX_PALETTE: usize = 16;

/// Ready palettes, the first one is the default. Neighbours differ enough to mark a new section.
pub const MOODS: [(&str, &[[u8; 3]]); 5] = [
    (
        "Gün batımı",
        &[
            [255, 110, 10],
            [255, 20, 80],
            [255, 170, 40],
            [170, 20, 110],
        ],
    ),
    ("Kor", &[[255, 40, 0], [255, 140, 20], [220, 10, 20]]),
    (
        "Deniz",
        &[[0, 90, 255], [0, 210, 170], [20, 40, 220], [60, 190, 255]],
    ),
    (
        "Orman",
        &[[20, 190, 50], [190, 200, 20], [0, 150, 110], [240, 150, 20]],
    ),
    ("Gece", &[[25, 45, 230], [0, 150, 190], [130, 40, 190]]),
];
/// What every user had who never chose colours.
const OLD_PALETTE: [[u8; 3]; 3] = [[120, 60, 255], [255, 40, 140], [40, 200, 255]];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    System,
    Microphone,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reaction {
    /// The old default was stored as `bass_pulse` even for users who never chose it, so that name
    /// now means the new default.
    #[default]
    #[serde(alias = "bass_pulse")]
    Live,
    BassBrightness,
    #[serde(rename = "bass_beat")]
    BassPulse,
    HighColor,
    BeatStep,
    EnergyHue,
    Spectrum,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    pub source: Source,
    pub reaction: Reaction,
    /// The first 16 colours are used; an empty palette means white.
    #[serde(deserialize_with = "stored_palette")]
    pub palette: Vec<[u8; 3]>,
    pub sensitivity: f32,
    pub smoothing: f32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            source: Source::System,
            reaction: Reaction::default(),
            palette: MOODS[0].1.to_vec(),
            sensitivity: 0.6,
            smoothing: 0.5,
        }
    }
}

fn stored_palette<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<[u8; 3]>, D::Error> {
    let palette = Vec::deserialize(from)?;
    if palette == OLD_PALETTE {
        return Ok(MOODS[0].1.to_vec());
    }
    Ok(palette)
}

impl AudioConfig {
    pub(crate) fn sanitized(mut self) -> Self {
        let default = Self::default();
        let unit = |value: f32, fallback: f32| {
            if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                fallback
            }
        };
        self.palette.truncate(MAX_PALETTE);
        self.sensitivity = unit(self.sensitivity, default.sensitivity);
        self.smoothing = unit(self.smoothing, default.smoothing);
        self
    }
}

/// Turns analysis frames into one colour. All levels are perceived lightness, and the smoothing
/// setting rules every time here: how levels rise and fall, how fast palette colours blend and
/// how fast a hue turns. The light engine only adds its short frame smoothing.
pub struct ReactiveMapper {
    config: AudioConfig,
    /// Bass, or the only level of a reaction.
    level: f32,
    /// Beats, or the mids of the spectrum.
    pulse: f32,
    high: f32,
    /// Seconds for which the last beat still pushes `pulse` up.
    beat: f32,
    hue: f32,
    target_hue: f32,
    palette_index: usize,
    tint: Glide<3>,
    last_step: f64,
    live: Live,
}

impl ReactiveMapper {
    pub fn new(config: AudioConfig) -> Self {
        let config = config.sanitized();
        let mut mapper = Self {
            live: Live::new(&config.palette),
            config,
            level: 0.0,
            pulse: 0.0,
            high: 0.0,
            beat: 0.0,
            hue: 0.0,
            target_hue: 0.0,
            palette_index: 0,
            tint: Glide::new([0.0; 3]),
            last_step: -10.0,
        };
        mapper.tint = Glide::new(mapper.palette_color());
        mapper
    }

    pub fn set_config(&mut self, config: AudioConfig) {
        self.config = config.sanitized();
    }

    /// Whether silence has nothing left to fade.
    pub(crate) fn resting(&self) -> bool {
        if self.config.reaction == Reaction::Live {
            return self.live.resting();
        }
        [self.level, self.pulse, self.high, self.beat] == [0.0; 4]
            && self.tint == Glide::new(self.palette_color())
    }

    pub fn map(&mut self, f: &AudioFrame, dt: f32) -> [u8; 3] {
        let gain = 0.5 + self.config.sensitivity * 1.5;
        // Silence takes the same way as sound, so the last note fades out.
        let heard = |value: f32| if f.silent { 0.0 } else { value };
        // A gain above 1 bends the levels up instead of cutting them off, so that loud ones still
        // differ: 0 stays 0 and 1 stays 1.
        let boost = |value: f32| {
            let x = heard(value).clamp(0.0, 1.0);
            gain * x / (1.0 + (gain - 1.0).max(0.0) * x)
        };
        let onset = f.onset && !f.silent;
        let (attack, _) = self.times();
        self.tint.step(self.palette_color(), 0.65 / attack, dt);
        match self.config.reaction {
            Reaction::Live => {
                let set = Setting {
                    palette: &self.config.palette,
                    sensitivity: self.config.sensitivity,
                    smoothing: self.config.smoothing,
                };
                light(self.live.map(f, dt, set))
            }
            Reaction::BassBrightness => {
                self.level = self.follow(self.level, boost(f.bass), dt);
                self.shade(self.tint.at, self.level)
            }
            Reaction::BassPulse => {
                let threshold = (0.35 - (self.config.sensitivity - 0.5) * 0.38).clamp(0.10, 0.60);
                self.follow_beat(onset && f.bass > threshold, dt);
                self.level = self.follow(self.level, boost(f.bass * 0.35), dt);
                let level = self.pulse + (1.0 - self.pulse) * self.level;
                self.shade(self.tint.at, level)
            }
            Reaction::HighColor => {
                if !f.silent {
                    self.target_hue = boost(f.high) * 300.0;
                    self.slew_hue(dt);
                }
                self.level = self.follow(self.level, boost(f.energy()), dt);
                self.shade(hsv(self.hue, 1.0), self.level)
            }
            Reaction::BeatStep => {
                let step = onset && f.time - self.last_step >= STEP_COOLDOWN;
                if step {
                    self.palette_index =
                        (self.palette_index + 1) % self.config.palette.len().max(1);
                    self.last_step = f.time;
                }
                self.follow_beat(step, dt);
                self.shade(self.tint.at, 0.5 + 0.5 * self.pulse)
            }
            Reaction::EnergyHue => {
                if !f.silent {
                    self.target_hue = (self.target_hue + dt * (20.0 + 200.0 * f.energy() * gain))
                        .rem_euclid(360.0);
                    self.slew_hue(dt);
                }
                self.level = self.follow(self.level, boost(f.energy()), dt);
                self.shade(hsv(self.hue, 0.95), self.level)
            }
            Reaction::Spectrum => {
                self.level = self.follow(self.level, boost(f.bass), dt);
                self.pulse = self.follow(self.pulse, boost(f.mid), dt);
                self.high = self.follow(self.high, boost(f.high), dt);
                // Half the floor, because it goes to every channel and would wash out the colour.
                let floor = self.floor() / 2.0;
                light([self.level, self.pulse, self.high].map(|v| floor + (1.0 - floor) * v))
            }
        }
    }

    /// Time constants of a rise and a fall: 30 and 150 ms at 0, 65 and 320 ms in the middle,
    /// 140 and 700 ms at 1.
    fn times(&self) -> (f32, f32) {
        let slower = 4.7f32.powf(self.config.smoothing);
        (0.03 * slower, 0.15 * slower)
    }

    /// The light never goes below this, so that it breathes instead of blinking.
    fn floor(&self) -> f32 {
        0.1 + 0.25 * self.config.smoothing
    }

    fn follow(&self, current: f32, target: f32, dt: f32) -> f32 {
        let (attack, release) = self.times();
        let tau = if target > current { attack } else { release };
        let next = target + (current - target) * (-dt / tau).exp();
        if (next - target).abs() < 0.004 {
            target
        } else {
            next
        }
    }

    /// A beat pushes for a little longer than the attack, which makes a swell of it.
    fn follow_beat(&mut self, beat: bool, dt: f32) {
        if beat {
            self.beat = 1.2 * self.times().0;
        }
        let target = if self.beat > 0.0 { 1.0 } else { 0.0 };
        self.pulse = self.follow(self.pulse, target, dt);
        self.beat = (self.beat - dt).max(0.0);
    }

    fn slew_hue(&mut self, dt: f32) {
        let diff = (self.target_hue - self.hue + 540.0).rem_euclid(360.0) - 180.0;
        // 240 degrees per second at 0, 120 in the middle, 60 at 1.
        let limit = 240.0 * 0.25f32.powf(self.config.smoothing) * dt;
        self.hue = (self.hue + diff.clamp(-limit, limit)).rem_euclid(360.0);
    }

    fn palette_color(&self) -> [f32; 3] {
        let palette = &self.config.palette;
        match palette.len() {
            0 => [1.0; 3],
            len => perceived(palette[self.palette_index % len]),
        }
    }

    fn shade(&self, color: [f32; 3], level: f32) -> [u8; 3] {
        let floor = self.floor();
        light(color.map(|c| c * (floor + (1.0 - floor) * level)))
    }
}

fn hsv(hue: f32, saturation: f32) -> [f32; 3] {
    // Offsets 5, 3 and 1 place red, green and blue at 0, 120 and 240 degrees.
    [5.0, 3.0, 1.0].map(|offset| {
        let k = (offset + hue / 60.0).rem_euclid(6.0);
        1.0 - saturation * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1024.0 / 44_100.0;

    fn mapper(reaction: Reaction, palette: &[[u8; 3]]) -> ReactiveMapper {
        ReactiveMapper::new(AudioConfig {
            reaction,
            palette: palette.to_vec(),
            ..AudioConfig::default()
        })
    }

    fn bass(bass: f32) -> AudioFrame {
        AudioFrame {
            bass,
            ..AudioFrame::default()
        }
    }

    fn hue_of([r, g, b]: [u8; 3]) -> f32 {
        let [r, g, b] = [r, g, b].map(f32::from);
        let max = r.max(g).max(b);
        let delta = max - r.min(g).min(b);
        if delta == 0.0 {
            0.0
        } else if max == r {
            60.0 * ((g - b) / delta).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / delta + 2.0)
        } else {
            60.0 * ((r - g) / delta + 4.0)
        }
    }

    #[test]
    fn hsv_hits_the_primary_and_secondary_colours() {
        let expected = [
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 1.0, 1.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
        ];
        for (i, color) in expected.into_iter().enumerate() {
            assert_eq!(hsv(i as f32 * 60.0, 1.0), color);
        }
        assert_eq!(hsv(30.0, 1.0), [1.0, 0.5, 0.0]);
    }

    /// Perceived output for beats at 120 BPM, one value per analysis block.
    fn beats(reaction: Reaction, smoothing: f32, seconds: f32) -> Vec<[f32; 3]> {
        let mut m = mapper(reaction, &[[255, 0, 0], [0, 255, 0], [0, 0, 255]]);
        m.config.smoothing = smoothing;
        let per_beat = (0.5 / DT) as usize;
        let frame = |i: usize| AudioFrame {
            onset: i.is_multiple_of(per_beat),
            time: f64::from(i as f32 * DT),
            // Quiet between the kicks, so that only the beat and its tail are left.
            ..bass(if i % per_beat < 4 { 0.9 } else { 0.1 })
        };
        let blocks = (seconds / DT) as usize;
        let mut value = |i| perceived(m.map(&frame(i), DT));
        (0..blocks).map(&mut value).collect()
    }

    #[test]
    fn beats_at_120_bpm_swell_instead_of_blinking() {
        for reaction in [
            Reaction::BassPulse,
            Reaction::BassBrightness,
            Reaction::BeatStep,
        ] {
            let seen = beats(reaction, 0.5, 8.0);
            let per_frame = |w: &[[f32; 3]]| lantern_flash::distance(w[0], w[2]);
            let largest = seen.windows(3).map(per_frame).fold(0.0, f32::max);
            assert!(largest < 0.4, "{reaction:?} {largest}");
            let tail = &seen[seen.len() / 2..];
            let brightest = |c: &[f32; 3]| c.iter().copied().fold(0.0, f32::max);
            let high = tail.iter().map(brightest).fold(0.0, f32::max);
            let low = tail.iter().map(brightest).fold(1.0, f32::min);
            assert!(
                high - low > 0.3,
                "{reaction:?} hides the beat: {low} {high}"
            );
            assert!(low > 0.2, "{reaction:?} goes dark: {low}");
        }
    }

    #[test]
    fn smoothing_rules_the_rise_as_well_as_the_fall() {
        let [punchy, soft, slow] = [0.0, 0.5, 1.0].map(|smoothing| {
            let mut m = mapper(Reaction::BassBrightness, &[[255; 3]]);
            (m.config.smoothing, m.config.sensitivity) = (smoothing, 1.0);
            let mut until = |level: f32, reached: &dyn Fn(f32) -> bool| {
                let mut blocks = 0;
                while !reached(m.level) {
                    m.map(&bass(level), DT);
                    blocks += 1;
                }
                blocks as f32 * DT
            };
            // 63 % of the way is one time constant.
            let rise = until(1.0, &|v| v >= 0.63);
            until(1.0, &|v| v == 1.0);
            (rise, until(0.0, &|v| v <= 0.37))
        });
        assert!(punchy.0 < 0.06 && punchy.1 < 0.25, "{punchy:?}");
        assert!((0.05..=0.1).contains(&soft.0), "{soft:?}");
        assert!((0.3..=0.6).contains(&soft.1), "{soft:?}");
        assert!(slow.0 > 0.12 && slow.1 > 0.65, "{slow:?}");
    }

    #[test]
    fn jittery_bass_cannot_flicker_the_output() {
        let mut m = mapper(Reaction::BassBrightness, &[[255; 3]]);
        m.config.smoothing = 0.8;
        for _ in 0..40 {
            m.map(&bass(0.7), DT);
        }
        let mut previous = m.map(&bass(0.7), DT)[0];
        for i in 0..200u32 {
            let jitter = (i * 7919 % 101) as f32 / 1000.0;
            let next = m.map(&bass(0.65 + jitter), DT)[0];
            assert!(next.abs_diff(previous) <= 40);
            previous = next;
        }
    }

    #[test]
    fn beat_colour_steps_are_rate_limited() {
        let mut m = mapper(Reaction::BeatStep, &[[255, 0, 0], [0, 255, 0], [0, 0, 255]]);
        let mut changes = 0;
        let mut previous = None;
        for i in 0..44 {
            let frame = AudioFrame {
                onset: true,
                time: f64::from(i) * f64::from(DT),
                ..AudioFrame::default()
            };
            let channel = m.map(&frame, DT).iter().position(|&c| c > 0);
            if channel != previous {
                changes += 1;
                previous = channel;
            }
        }
        assert!((2..=6).contains(&changes), "{changes}");
    }

    #[test]
    fn a_kick_stays_visible_at_full_sensitivity() {
        let mut m = mapper(Reaction::BassBrightness, &[[255; 3]]);
        m.config.sensitivity = 1.0;
        // 130 BPM: the bass is 0.95 for the four blocks of a kick and 0.55 between kicks.
        let per_beat = (60.0 / 130.0 / DT) as usize;
        let seen: Vec<f32> = (0..400)
            .map(|i| {
                let level = if i % per_beat < 4 { 0.95 } else { 0.55 };
                perceived(m.map(&bass(level), DT))[0]
            })
            .collect();
        let tail = &seen[200..];
        let low = tail.iter().copied().fold(1.0, f32::min);
        let high = tail.iter().copied().fold(0.0, f32::max);
        assert!(high - low > 0.1, "{low} {high}");
        // High sensitivity still lifts what is quiet.
        let mut quiet = mapper(Reaction::BassBrightness, &[[255; 3]]);
        quiet.config.sensitivity = 1.0;
        for _ in 0..100 {
            quiet.map(&bass(0.2), DT);
        }
        assert!(quiet.level > 0.3, "{}", quiet.level);
    }

    #[test]
    fn beat_colour_steps_never_exceed_three_a_second() {
        let mut m = mapper(Reaction::BeatStep, &[[255, 0, 0], [0, 255, 0], [0, 0, 255]]);
        let mut steps = 0;
        for i in 0..430 {
            let frame = AudioFrame {
                onset: true,
                time: f64::from(i) * f64::from(DT),
                ..AudioFrame::default()
            };
            let before = m.palette_index;
            m.map(&frame, DT);
            steps += usize::from(m.palette_index != before);
        }
        // Ten seconds.
        assert!(steps <= 28, "{steps}");
    }

    #[test]
    fn hue_changes_are_slew_limited() {
        for reaction in [Reaction::HighColor, Reaction::EnergyHue] {
            let mut m = mapper(reaction, &[]);
            let frame = |high| AudioFrame {
                bass: 1.0,
                mid: 1.0,
                high,
                ..AudioFrame::default()
            };
            let mut previous = hue_of(m.map(&frame(0.0), DT));
            for i in 0..100 {
                let next = hue_of(m.map(&frame((i % 2) as f32), DT));
                let diff = (next - previous).abs();
                assert!(diff.min(360.0 - diff) <= 30.0);
                previous = next;
            }
        }
    }

    #[test]
    fn bass_pulse_sensitivity_scales_the_threshold() {
        let quiet_kick = AudioFrame {
            onset: true,
            ..bass(0.22)
        };
        let [low, high] = [0.0, 1.0].map(|sensitivity| {
            let mut m = mapper(Reaction::BassPulse, &[[255; 3]]);
            m.config.sensitivity = sensitivity;
            m.map(&quiet_kick, DT);
            m.pulse
        });
        assert!(low == 0.0 && high > 0.0);
    }

    #[test]
    fn spectrum_maps_bands_to_channels_and_smooths_all_of_them() {
        let mut m = mapper(Reaction::Spectrum, &[]);
        let frame = AudioFrame {
            bass: 1.0,
            high: 1.0,
            ..AudioFrame::default()
        };
        let mut last = perceived(m.map(&AudioFrame::default(), DT));
        for _ in 0..60 {
            let next = perceived(m.map(&frame, DT));
            assert!(
                lantern_flash::distance(last, next) < 0.35,
                "{last:?} {next:?}"
            );
            last = next;
        }
        let [r, g, b] = light(last);
        assert!(r == 255 && g < 15 && b == 255, "{r} {g} {b}");
    }

    #[test]
    fn empty_palette_is_safe_in_every_mode() {
        for reaction in [
            Reaction::Live,
            Reaction::BassBrightness,
            Reaction::BassPulse,
            Reaction::HighColor,
            Reaction::BeatStep,
            Reaction::EnergyHue,
            Reaction::Spectrum,
        ] {
            let frame = AudioFrame {
                onset: true,
                ..bass(1.0)
            };
            assert!(mapper(reaction, &[]).map(&frame, DT)[0] > 0);
        }
    }

    #[test]
    fn silence_fades_to_the_floor_and_rests() {
        let mut m = mapper(Reaction::BassPulse, &[[200; 3]]);
        assert!(m.resting());
        for _ in 0..20 {
            m.map(&bass(1.0), DT);
        }
        let silent = AudioFrame {
            silent: true,
            ..AudioFrame::default()
        };
        let loud = m.level;
        let first = m.map(&silent, DT);
        assert!(m.level > loud * 0.9 && !m.resting());
        for _ in 0..400 {
            m.map(&silent, DT);
        }
        assert!(m.resting());
        let floor = m.map(&silent, 2.0);
        assert!(first > floor && floor[0] > 4, "{first:?} {floor:?}");
    }

    #[test]
    fn only_choices_made_by_the_user_survive_the_new_default() {
        let load = |text: &str| serde_json::from_str::<AudioConfig>(text).unwrap();
        // What every older version stored as soon as anything was changed.
        let untouched = load(
            r#"{"source":"system","reaction":"bass_pulse","sensitivity":0.6,"smoothing":0.5,
                "palette":[[120,60,255],[255,40,140],[40,200,255]]}"#,
        );
        assert_eq!(untouched, AudioConfig::default());
        let chosen = load(r#"{"reaction":"spectrum","palette":[[1,2,3]]}"#);
        assert_eq!(chosen.reaction, Reaction::Spectrum);
        assert_eq!(chosen.palette, [[1, 2, 3]]);
        for reaction in [Reaction::Live, Reaction::BassPulse, Reaction::EnergyHue] {
            let text = serde_json::to_string(&reaction).unwrap();
            assert_eq!(serde_json::from_str::<Reaction>(&text).unwrap(), reaction);
        }
    }

    #[test]
    fn config_fills_defaults_and_rejects_wild_values() {
        let config: AudioConfig =
            serde_json::from_str(r#"{"reaction":"beat_step","sensitivity":9,"floor":0.08}"#)
                .unwrap();
        assert_eq!(config.reaction, Reaction::BeatStep);
        assert_eq!(config.palette, MOODS[0].1);
        let wild = AudioConfig {
            palette: vec![[1; 3]; 500],
            smoothing: f32::NAN,
            ..config
        }
        .sanitized();
        assert_eq!(wild.palette.len(), MAX_PALETTE);
        assert_eq!((wild.sensitivity, wild.smoothing), (1.0, 0.5));
    }
}
