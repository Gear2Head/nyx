use crate::gate::FRAME;

const TARGET_RATE: f64 = 16_000.0;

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

/// Downmixes device packets to mono and box-filters them to 16 kHz `FRAME`s.
pub struct Resampler {
    format: Format,
    step: f64,
    position: f64,
    sum: f32,
    summed: u32,
    last: f32,
    frame: [i16; FRAME],
    filled: usize,
}

impl Resampler {
    pub fn new(format: Format) -> Self {
        Self {
            format,
            step: f64::from(format.rate) / TARGET_RATE,
            position: 0.0,
            sum: 0.0,
            summed: 0,
            last: 0.0,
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
        self.sum += sample;
        self.summed += 1;
        self.position += 1.0;
        while self.position >= self.step {
            self.position -= self.step;
            // Upsampling leaves windows empty; holding the last value is enough for speech.
            if self.summed > 0 {
                self.last = self.sum / self.summed as f32;
                (self.sum, self.summed) = (0.0, 0);
            }
            self.frame[self.filled] = self.last.clamp(-32_768.0, 32_767.0) as i16;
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
