use crate::gate::FRAME;

const TARGET_RATE: f64 = 16_000.0;
/// Halfway down the filter's slope, which runs 1 kHz to each side: speech stays below it and what
/// would fold into speech, above it.
const CUTOFF: f64 = 7_600.0;
/// Seconds of sound one output sample is made of; half of it is the filter's delay.
const SPAN: f64 = 1.0 / 600.0;
/// In how many places between two input samples an output sample may fall.
const PHASES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub float: bool,
    pub channels: usize,
    pub rate: u32,
}

impl Format {
    /// Only 32-bit float and 16-bit integer, which covers shared-mode microphone mix formats.
    pub fn new(float: bool, bits: u16, channels: u16, block_align: u16, rate: u32) -> Option<Self> {
        let valid = matches!((float, bits), (true, 32) | (false, 16))
            && channels > 0
            && rate > 0
            && u32::from(channels) * u32::from(bits / 8) == u32::from(block_align);
        valid.then_some(Self {
            float,
            channels: channels.into(),
            rate,
        })
    }

    pub fn frame_bytes(&self) -> usize {
        self.channels * if self.float { 4 } else { 2 }
    }
}

/// Keeps what 16 kHz can hold. Without it a hiss or whistle above 8 kHz comes back as a tone in the
/// middle of the speech.
struct LowPass {
    /// `taps` weights for each of the `PHASES + 1` places.
    weights: Vec<f32>,
    /// The newest `taps` samples, each written twice so they always lie in one piece.
    recent: Vec<f32>,
    taps: usize,
    at: usize,
    /// Samples to come until the first one is in the middle; what rings before it is no sound.
    early: usize,
}

impl LowPass {
    /// `None` for a rate that has nothing above what 16 kHz holds.
    fn new(rate: f64) -> Option<Self> {
        if rate <= TARGET_RATE {
            return None;
        }
        // An unlikely rate must not cost unlikely memory.
        let half = ((rate * SPAN / 2.0).ceil() as usize).clamp(4, 512);
        let taps = 2 * half;
        let mut weights = Vec::with_capacity(taps * (PHASES + 1));
        for phase in 0..=PHASES {
            let late = phase as f64 / PHASES as f64;
            // The oldest sample comes first.
            let row: Vec<f64> = (0..taps)
                .rev()
                .map(|age| weight(age as f64 - late - (half - 1) as f64, half as f64, rate))
                .collect();
            let sum: f64 = row.iter().sum();
            weights.extend(row.iter().map(|weight| (weight / sum) as f32));
        }
        Some(Self {
            weights,
            recent: vec![0.0; 2 * taps],
            taps,
            at: 0,
            early: half,
        })
    }

    fn push(&mut self, sample: f32) {
        self.recent[self.at] = sample;
        self.recent[self.at + self.taps] = sample;
        self.at = (self.at + 1) % self.taps;
        self.early = self.early.saturating_sub(1);
    }

    /// The sound `late` (0 to 1) of a sample before the newest one, less the filter's delay.
    fn output(&self, late: f64) -> f32 {
        if self.early > 0 {
            return 0.0;
        }
        let phase = ((late * PHASES as f64).round() as usize).min(PHASES);
        let weights = &self.weights[phase * self.taps..][..self.taps];
        self.recent[self.at..][..self.taps]
            .iter()
            .zip(weights)
            .map(|(sample, weight)| sample * weight)
            .sum()
    }
}

/// A windowed sinc `x` samples from its middle, zero from `half` on.
fn weight(x: f64, half: f64, rate: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    if x.abs() >= half {
        return 0.0;
    }
    let turn = TAU * CUTOFF / rate * x;
    let sinc = if turn == 0.0 { 1.0 } else { turn.sin() / turn };
    sinc * (0.54 + 0.46 * (PI * x / half).cos())
}

/// Downmixes device packets to mono and filters them to 16 kHz `FRAME`s.
pub struct Resampler {
    format: Format,
    step: f64,
    position: f64,
    filter: Option<LowPass>,
    frame: [i16; FRAME],
    filled: usize,
}

impl Resampler {
    pub fn new(format: Format) -> Self {
        let rate = f64::from(format.rate);
        Self {
            format,
            step: rate / TARGET_RATE,
            position: 0.0,
            filter: LowPass::new(rate),
            frame: [0; FRAME],
            filled: 0,
        }
    }

    pub fn format(&self) -> Format {
        self.format
    }

    pub fn push(&mut self, bytes: &[u8], emit: &mut impl FnMut(&[i16; FRAME])) {
        let width = if self.format.float { 4 } else { 2 };
        for frame in bytes.chunks_exact(self.format.frame_bytes()) {
            let mono = frame
                .chunks_exact(width)
                .map(|sample| match *sample {
                    [a, b, c, d] => f32::from_le_bytes([a, b, c, d]) * 32_767.0,
                    [a, b] => f32::from(i16::from_le_bytes([a, b])),
                    _ => 0.0,
                })
                .sum::<f32>()
                / self.format.channels as f32;
            self.input(mono, emit);
        }
    }

    pub fn push_silence(&mut self, frames: u32, emit: &mut impl FnMut(&[i16; FRAME])) {
        for _ in 0..frames {
            self.input(0.0, emit);
        }
    }

    fn input(&mut self, sample: f32, emit: &mut impl FnMut(&[i16; FRAME])) {
        if let Some(filter) = &mut self.filter {
            filter.push(sample);
        }
        self.position += 1.0;
        while self.position >= self.step {
            self.position -= self.step;
            // Upsampling gives a sample out more than once, which is enough for speech.
            let value = match &self.filter {
                Some(filter) => filter.output(self.position),
                None => sample,
            };
            self.frame[self.filled] = value.clamp(-32_768.0, 32_767.0) as i16;
            self.filled += 1;
            if self.filled == FRAME {
                emit(&self.frame);
                self.filled = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resample(format: Format, bytes: &[u8]) -> Vec<i16> {
        let mut out = Vec::new();
        Resampler::new(format).push(bytes, &mut |frame| out.extend_from_slice(frame));
        out
    }

    fn sine_f32_stereo(rate: u32, hz: f32, seconds: f32) -> Vec<u8> {
        let count = (rate as f32 * seconds) as usize;
        (0..count)
            .flat_map(|i| {
                let value = 0.5 * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin();
                [value.to_le_bytes(), value.to_le_bytes()].concat()
            })
            .collect()
    }

    fn crossings(samples: &[i16]) -> usize {
        samples
            .windows(2)
            .filter(|pair| (pair[0] < 0) != (pair[1] < 0))
            .count()
    }

    #[test]
    fn rejects_unsupported_formats() {
        assert!(Format::new(false, 24, 2, 6, 48_000).is_none());
        assert!(Format::new(true, 32, 2, 4, 48_000).is_none());
        assert!(Format::new(true, 32, 0, 0, 48_000).is_none());
        assert!(Format::new(false, 16, 1, 2, 16_000).is_some());
    }

    #[test]
    fn downsamples_48k_stereo_float_keeping_pitch_and_level() {
        let Some(format) = Format::new(true, 32, 2, 8, 48_000) else {
            panic!("valid format");
        };
        let out = resample(format, &sine_f32_stereo(48_000, 440.0, 1.0));
        assert_eq!(out.len(), 16_000);
        assert!((crossings(&out) as i32 - 880).abs() <= 2);
        let peak = out
            .iter()
            .map(|sample| sample.unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!((15_500..=16_400).contains(&peak), "peak {peak}");
    }

    #[test]
    fn handles_fractional_and_upsampling_rates() {
        let Some(cd) = Format::new(true, 32, 2, 8, 44_100) else {
            panic!("valid format");
        };
        let out = resample(cd, &sine_f32_stereo(44_100, 300.0, 1.0));
        assert!((out.len() as i32 - 16_000).abs() <= FRAME as i32);
        let expected = 600 * out.len() as i32 / 16_000;
        assert!((crossings(&out) as i32 - expected).abs() <= 2);

        let Some(phone) = Format::new(false, 16, 1, 2, 8_000) else {
            panic!("valid format");
        };
        let bytes: Vec<u8> = (0..8_000)
            .flat_map(|i: i32| ((i % 100) as i16 * 100).to_le_bytes())
            .collect();
        assert_eq!(resample(phone, &bytes).len(), 16_000);
    }

    /// How loud a tone of `hz` comes out against how loud it went in, in decibels.
    fn through(rate: u32, hz: f32) -> f32 {
        let Some(format) = Format::new(true, 32, 2, 8, rate) else {
            panic!("valid format");
        };
        let out = resample(format, &sine_f32_stereo(rate, hz, 1.0));
        // The first frame holds the start of the tone, which is no steady tone.
        let level = crate::gate::rms(&out[FRAME..]);
        20.0 * (level / (0.5 * 32_767.0 / 2f32.sqrt())).log10()
    }

    #[test]
    fn sound_above_the_speech_band_does_not_fold_into_it() {
        for rate in [44_100, 48_000, 96_000] {
            for hz in [9_000.0, 10_000.0, 11_000.0, 12_500.0, 13_000.0, 15_000.0] {
                let leak = through(rate, hz);
                assert!(leak < -40.0, "{rate} Hz, {hz} Hz tone: {leak:.1} dB");
            }
            for hz in [100.0, 1_000.0, 4_000.0, 6_000.0] {
                let kept = through(rate, hz);
                assert!(kept.abs() < 1.0, "{rate} Hz, {hz} Hz tone: {kept:.1} dB");
            }
        }
    }

    #[test]
    fn frames_carry_over_between_packets() {
        let Some(format) = Format::new(false, 16, 1, 2, 16_000) else {
            panic!("valid format");
        };
        let mut resampler = Resampler::new(format);
        let mut frames = 0;
        for _ in 0..3 {
            resampler.push(&[1, 0].repeat(FRAME / 2 + 7), &mut |frame| {
                assert!(frame.iter().all(|&sample| sample == 1));
                frames += 1;
            });
        }
        assert_eq!(frames, 1);
    }
}
