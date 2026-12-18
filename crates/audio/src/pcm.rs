use crate::analyzer::BLOCK;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Float32,
    Int16,
    Int24,
    /// Also covers 24 valid bits in a 32-bit container, which are left aligned.
    Int32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    encoding: Encoding,
    channels: usize,
    rate: u32,
}

impl Format {
    pub fn new(
        float: bool,
        container_bits: u16,
        channels: u16,
        block_align: u16,
        rate: u32,
    ) -> Option<Self> {
        let encoding = match (float, container_bits) {
            (true, 32) => Encoding::Float32,
            (false, 16) => Encoding::Int16,
            (false, 24) => Encoding::Int24,
            (false, 32) => Encoding::Int32,
            _ => return None,
        };
        let expected = u32::from(channels) * u32::from(container_bits / 8);
        (channels > 0 && rate > 0 && expected == u32::from(block_align)).then_some(Self {
            encoding,
            channels: channels.into(),
            rate,
        })
    }

    pub fn frame_bytes(&self) -> usize {
        self.channels
            * match self.encoding {
                Encoding::Int16 => 2,
                Encoding::Int24 => 3,
                Encoding::Float32 | Encoding::Int32 => 4,
            }
    }
}

/// Downmixes device packets to mono blocks near 44.1 or 48 kHz.
pub struct Blocks {
    format: Format,
    /// Averaging whole groups keeps block timing and bass resolution alike on 96 and 192 kHz devices.
    group: u32,
    sum: f32,
    summed: u32,
    block: [f32; BLOCK],
    filled: usize,
}

impl Blocks {
    pub fn new(format: Format) -> Self {
        Self {
            format,
            group: (format.rate.saturating_add(24_000) / 48_000).max(1),
            sum: 0.0,
            summed: 0,
            block: [0.0; BLOCK],
            filled: 0,
        }
    }

    pub fn format(&self) -> Format {
        self.format
    }

    pub fn rate(&self) -> f32 {
        self.format.rate as f32 / self.group as f32
    }

    pub fn discard_partial(&mut self) {
        (self.sum, self.summed, self.filled) = (0.0, 0, 0);
    }

    pub fn push(&mut self, data: &[u8], emit: &mut impl FnMut(&[f32], f32)) {
        match self.format.encoding {
            Encoding::Float32 => self.decode(data, f32::from_le_bytes, emit),
            Encoding::Int16 => {
                self.decode(data, |b| f32::from(i16::from_le_bytes(b)) / 32_768.0, emit);
            }
            Encoding::Int24 => self.decode(
                data,
                |[a, b, c]: [u8; 3]| i32::from_le_bytes([0, a, b, c]) as f32 / 2_147_483_648.0,
                emit,
            ),
            Encoding::Int32 => self.decode(
                data,
                |b| i32::from_le_bytes(b) as f32 / 2_147_483_648.0,
                emit,
            ),
        }
    }

    pub fn push_silence(&mut self, frames: u32, emit: &mut impl FnMut(&[f32], f32)) {
        for _ in 0..frames {
            self.add(0.0, emit);
        }
    }

    fn decode<const N: usize>(
        &mut self,
        data: &[u8],
        sample: impl Fn([u8; N]) -> f32,
        emit: &mut impl FnMut(&[f32], f32),
    ) {
        for frame in data.chunks_exact(self.format.frame_bytes()) {
            let (samples, _) = frame.as_chunks::<N>();
            let mono = samples.iter().map(|b| sample(*b)).sum::<f32>() / samples.len() as f32;
            self.add(
                if mono.is_finite() {
                    mono.clamp(-1.0, 1.0)
                } else {
                    0.0
                },
                emit,
            );
        }
    }

    fn add(&mut self, sample: f32, emit: &mut impl FnMut(&[f32], f32)) {
        self.sum += sample;
        self.summed += 1;
        if self.summed < self.group {
            return;
        }
        self.block[self.filled] = self.sum / self.group as f32;
        (self.sum, self.summed) = (0.0, 0);
        self.filled += 1;
        if self.filled == BLOCK {
            self.filled = 0;
            emit(&self.block, self.rate());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constant(float: bool, bits: u16, channels: u16, sample: &[u8]) -> Vec<f32> {
        let align = channels * bits / 8;
        let mut blocks = Blocks::new(Format::new(float, bits, channels, align, 48_000).unwrap());
        let data = sample.repeat(BLOCK * usize::from(channels));
        let mut out = Vec::new();
        blocks.push(&data, &mut |block, _| out.extend_from_slice(block));
        out
    }

    #[test]
    fn decodes_every_encoding_and_channel_count() {
        for channels in 1..=8 {
            for (float, bits, sample) in [
                (true, 32, &0.5f32.to_le_bytes()[..]),
                (false, 16, &16_384i16.to_le_bytes()),
                (false, 24, &[0, 0, 0x40]),
                (false, 32, &0x4000_0000i32.to_le_bytes()),
            ] {
                assert_eq!(constant(float, bits, channels, sample), [0.5; BLOCK]);
            }
        }
        assert_eq!(constant(false, 24, 1, &[0, 0, 0xC0]), [-0.5; BLOCK]);
    }

    #[test]
    fn bad_samples_cannot_poison_the_analyzer() {
        assert_eq!(constant(true, 32, 2, &f32::NAN.to_le_bytes()), [0.0; BLOCK]);
        assert_eq!(constant(true, 32, 2, &9f32.to_le_bytes()), [1.0; BLOCK]);
    }

    #[test]
    fn opposite_channels_cancel() {
        let mut blocks = Blocks::new(Format::new(false, 16, 2, 4, 48_000).unwrap());
        let frame = [100i16.to_le_bytes(), (-100i16).to_le_bytes()].concat();
        blocks.push(&frame.repeat(BLOCK), &mut |block, _| {
            assert_eq!(block, [0.0; BLOCK]);
        });
    }

    #[test]
    fn high_rates_are_averaged_down() {
        for (rate, expected) in [
            (8_000, 8_000.0),
            (44_100, 44_100.0),
            (88_200, 44_100.0),
            (96_000, 48_000.0),
            (192_000, 48_000.0),
        ] {
            let mut blocks = Blocks::new(Format::new(true, 32, 1, 4, rate).unwrap());
            let mut count = 0;
            blocks.push_silence(rate, &mut |_, rate| {
                assert_eq!(rate, expected);
                count += 1;
            });
            assert_eq!(count, expected as usize / BLOCK);
        }
    }

    #[test]
    fn inconsistent_formats_are_rejected() {
        assert!(Format::new(true, 64, 2, 16, 48_000).is_none());
        assert!(Format::new(false, 8, 2, 2, 48_000).is_none());
        assert!(Format::new(true, 32, 0, 0, 48_000).is_none());
        assert!(Format::new(true, 32, 2, 4, 48_000).is_none());
        assert!(Format::new(true, 32, 2, 8, 0).is_none());
    }
}
