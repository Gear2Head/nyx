//! The compact form of a sound that the service compares: only where in time and pitch its
//! strongest tones are. The sound cannot be heard again from it.
//!
//! Written for Nyx. The byte layout and the sizes below are facts read from the description in
//! OpenShazam (MIT, github.com/NcaMoq/OpenShazam); none of its code or tables is used.

use std::f32::consts::PI;
use std::ops::RangeInclusive;

use lantern_audio::fft;

pub const RATE: u32 = 16_000;
const SIZE: usize = 2048;
const STEP: usize = 128;
/// Up to 5.6 kHz: the highest band and the neighbours that its peaks are compared with.
const BINS: usize = 720;
const BIN_HZ: f32 = RATE as f32 / SIZE as f32;
/// The edges of the four bands, in Hz.
const EDGES: [f32; 5] = [250.0, 520.0, 1450.0, 3500.0, 5500.0];
/// Power that counts as nothing.
const FLOOR: f32 = 1.0 / 64.0;
/// A peak is the strongest of this many bins and frames around it ...
const NEAR: (usize, usize) = (10, 3);
/// ... and of its own pitch for this many frames, a third of a second.
const ALONE: (usize, usize) = (1, 45);
/// The most peaks a band gives in [`SPAN`] frames, about two seconds.
const DENSITY: usize = 24;
const SPAN: u32 = 256;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Peak {
    /// In steps of 8 ms.
    time: u32,
    level: u16,
    /// In 64ths of a bin.
    pitch: u16,
}

/// The signature of mono samples between -1 and 1.
pub fn signature(samples: &[f32], rate: f32) -> Vec<u8> {
    let samples = resample(samples, rate);
    encode(&bands(peaks(&spectrum(&samples))), samples.len())
}

/// To 16 kHz, with a windowed sinc that is flat to 5.5 kHz and lets nothing fold back below it.
fn resample(samples: &[f32], rate: f32) -> Vec<f32> {
    const HALF: usize = 32;
    const FINE: usize = 256;
    let step = rate / RATE as f32;
    // Of the input rate. A slower device has nothing above its own half.
    let cutoff = (7_500.0 / rate).min(0.45);
    let table: Vec<f32> = (0..=HALF * FINE)
        .map(|i| {
            let x = i as f32 / FINE as f32;
            let sinc = if i == 0 {
                2.0 * cutoff
            } else {
                (2.0 * PI * cutoff * x).sin() / (PI * x)
            };
            sinc * (0.5 + 0.5 * (PI * x / HALF as f32).cos())
        })
        .collect();
    let count = (samples.len() as f64 / f64::from(step)) as usize;
    (0..count)
        .map(|n| {
            let at = n as f64 * f64::from(step);
            let first = (at as usize).saturating_sub(HALF - 1);
            let last = (at as usize + HALF).min(samples.len() - 1);
            (first..=last)
                .map(|i| {
                    let far = (at - i as f64).abs() as f32 * FINE as f32;
                    samples[i] * table[(far.round() as usize).min(HALF * FINE)]
                })
                .sum()
        })
        .collect()
}

/// The power of every bin after each step. The window of a frame ends with its step.
fn spectrum(samples: &[f32]) -> Vec<[f32; BINS]> {
    let window: [f32; SIZE] =
        std::array::from_fn(|i| (PI * (i + 1) as f32 / (SIZE + 1) as f32).sin().powi(2));
    let twiddles: [(f32, f32); SIZE / 2] = std::array::from_fn(|k| {
        let (sin, cos) = (-2.0 * PI * k as f32 / SIZE as f32).sin_cos();
        (cos, sin)
    });
    // The service counts in 16-bit samples, and in powers of that over 2^17.
    let scale = f32::from(i16::MAX).powi(2) / (1u32 << 17) as f32;
    (1..=samples.len() / STEP)
        .map(|frame| {
            let end = frame * STEP;
            let sound = &samples[end.saturating_sub(SIZE)..end];
            let mut re = [0.0; SIZE];
            re[SIZE - sound.len()..].copy_from_slice(sound);
            for (value, window) in re.iter_mut().zip(&window) {
                *value *= window;
            }
            let mut im = [0.0; SIZE];
            fft(&mut re, &mut im, &twiddles);
            std::array::from_fn(|k| ((re[k] * re[k] + im[k] * im[k]) * scale).max(FLOOR))
        })
        .collect()
}

fn around(center: usize, reach: usize, len: usize) -> RangeInclusive<usize> {
    center.saturating_sub(reach)..=(center + reach).min(len - 1)
}

/// In order of time, then of pitch.
fn peaks(frames: &[[f32; BINS]]) -> Vec<Peak> {
    let mut found = Vec::new();
    for time in 0..frames.len() {
        let first = (EDGES[0] / BIN_HZ) as usize - 1;
        let last = (EDGES[4] / BIN_HZ) as usize + 1;
        for bin in first..=last {
            let power = frames[time][bin];
            let strongest = |(bins, times): (usize, usize)| {
                around(time, times, frames.len()).all(|t| {
                    around(bin, bins, BINS).all(|b| (t, b) == (time, bin) || frames[t][b] < power)
                })
            };
            if power <= FLOOR || !strongest(NEAR) || !strongest(ALONE) {
                continue;
            }
            let level = |bin: usize| (frames[time][bin] / FLOOR).ln() * 1477.32;
            let (left, center, right) = (level(bin - 1), level(bin), level(bin + 1));
            // The top of a parabola through the three; the middle is higher than both.
            let shift = (right - left) * 32.0 / (2.0 * center - left - right);
            found.push(Peak {
                time: time as u32,
                level: center as u16,
                pitch: (bin as f32 * 64.0 + shift) as u16,
            });
        }
    }
    found
}

fn bands(peaks: Vec<Peak>) -> [Vec<Peak>; 4] {
    std::array::from_fn(|band| {
        let inside: Vec<Peak> = peaks
            .iter()
            .filter(|p| {
                let hz = f32::from(p.pitch) / 64.0 * BIN_HZ;
                (EDGES[band]..EDGES[band + 1]).contains(&hz)
            })
            .copied()
            .collect();
        inside
            .chunk_by(|a, b| a.time / SPAN == b.time / SPAN)
            .flat_map(|span| {
                let mut span = span.to_vec();
                span.sort_by_key(|p| std::cmp::Reverse(p.level));
                span.truncate(DENSITY);
                span.sort_by_key(|p| (p.time, p.pitch));
                span
            })
            .collect()
    })
}

/// A header of 48 bytes, then one block of peaks for every band, padded to four bytes.
fn encode(bands: &[Vec<Peak>; 4], samples: usize) -> Vec<u8> {
    let mut blocks = Vec::new();
    for (band, peaks) in (0x40u8..).zip(bands) {
        let mut body = Vec::with_capacity(peaks.len() * 5);
        let mut now = 0;
        for peak in peaks {
            let passed = match u8::try_from(peak.time - now) {
                Ok(passed) if passed < 0xFF => passed,
                _ => {
                    // Too far for one byte: the time itself.
                    body.push(0xFF);
                    body.extend(peak.time.to_le_bytes());
                    0
                }
            };
            now = peak.time;
            body.push(passed);
            body.extend(peak.level.to_le_bytes());
            body.extend(peak.pitch.to_le_bytes());
        }
        blocks.extend([band, 0x00, 0x03, 0x60]);
        blocks.extend((body.len() as u32).to_le_bytes());
        blocks.extend(&body);
        blocks.resize(blocks.len().next_multiple_of(4), 0);
    }
    // Both lengths count the eight bytes before the blocks too.
    let length = (blocks.len() as u32 + 8).to_le_bytes();
    // The service wants the sound's length with 0.24 s added.
    let heard = samples as u32 + RATE * 6 / 25;
    // From the first length to the end, which is what the checksum covers.
    let mut checked = Vec::with_capacity(48 + blocks.len());
    checked.extend(length);
    checked.extend(0x9400_1C00u32.to_le_bytes());
    checked.extend([0; 12]);
    checked.extend((3u32 << 3).to_be_bytes()); // 16 kHz
    checked.extend([0; 8]);
    checked.extend(heard.to_le_bytes());
    checked.extend((0xF << 19 | 0x4_0000u32).to_le_bytes());
    checked.extend(0x40u32.to_be_bytes());
    checked.extend(length);
    checked.extend(blocks);

    let mut out = vec![0x80, 0x25, 0xFE, 0xCA];
    out.extend(crc32(&checked).to_le_bytes());
    out.extend(checked);
    out
}

/// The CRC-32 of zlib.
fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 * (crc & 1))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    /// The bands and the length in samples, with every length and the checksum tested.
    fn decode(bytes: &[u8]) -> ([Vec<Peak>; 4], u32) {
        assert_eq!(word(bytes, 0), 0xCAFE_2580);
        assert_eq!(word(bytes, 4), crc32(&bytes[8..]));
        assert_eq!(word(bytes, 8) as usize, bytes.len() - 48);
        assert_eq!(word(bytes, 0x34), word(bytes, 8));
        assert_eq!(bytes[0x1C..0x20], [0, 0, 0, 24]);
        assert_eq!(bytes[0x30..0x34], [0, 0, 0, 0x40]);
        let mut at = 0x38;
        let bands = std::array::from_fn(|band| {
            assert_eq!(bytes[at..at + 4], [0x40 + band as u8, 0, 3, 0x60]);
            let length = word(bytes, at + 4) as usize;
            let body = &bytes[at + 8..at + 8 + length];
            at = (at + 8 + length).next_multiple_of(4);
            let (mut now, mut peaks) = (0, Vec::new());
            for record in body.as_chunks::<5>().0 {
                if record[0] == 0xFF {
                    now = word(record, 1);
                    continue;
                }
                now += u32::from(record[0]);
                peaks.push(Peak {
                    time: now,
                    level: u16::from_le_bytes([record[1], record[2]]),
                    pitch: u16::from_le_bytes([record[3], record[4]]),
                });
            }
            peaks
        });
        assert_eq!(at, bytes.len());
        (bands, word(bytes, 0x28))
    }

    /// Four seconds with a short swell of each tone, given by its middle in seconds and its pitch.
    fn swells(rate: f32, tones: &[(f32, f32)]) -> Vec<f32> {
        (0..(4.0 * rate) as usize)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                let swell = |(at, hz): &(f32, f32)| {
                    let shape = (-((t - f64::from(*at)) / 0.05).powi(2)).exp();
                    0.3 * shape * (std::f64::consts::TAU * f64::from(*hz) * t).sin()
                };
                tones.iter().map(swell).sum::<f64>() as f32
            })
            .collect()
    }

    #[test]
    fn a_swell_is_one_peak_at_its_time_and_pitch() {
        let tones = [(1.0, 400.0), (1.5, 1003.0), (2.0, 2500.0), (3.0, 5000.0)];
        for rate in [16_000.0, 22_050.0, 44_100.0, 48_000.0] {
            let (bands, length) = decode(&signature(&swells(rate, &tones), rate));
            assert!(length.abs_diff(4 * RATE + 3840) <= 1, "{length}");
            for (band, (at, hz)) in bands.iter().zip(tones) {
                let strongest = band.iter().max_by_key(|p| p.level).unwrap();
                let pitch = f32::from(strongest.pitch) / 64.0 * BIN_HZ;
                assert!((pitch - hz).abs() < 1.0, "{rate}: {pitch} for {hz}");
                // The window of a frame ends with it, so its middle is 64 ms earlier.
                let time = strongest.time as f32 * 0.008 - 0.064 + 0.008;
                assert!((time - at).abs() < 0.02, "{rate}: {time} for {at}");
            }
        }
    }

    #[test]
    fn tones_outside_the_bands_and_silence_give_nothing() {
        for tones in [&[][..], &[(1.0, 100.0), (2.0, 6500.0)]] {
            let (bands, _) = decode(&signature(&swells(48_000.0, tones), 48_000.0));
            let loud = bands.iter().flatten().filter(|p| p.level > 12_000).count();
            assert_eq!(loud, 0, "{tones:?}");
        }
        assert_eq!(decode(&signature(&[], 48_000.0)).0, [const { vec![] }; 4]);
        assert_eq!(
            decode(&signature(&[0.5], 48_000.0)).0,
            [const { vec![] }; 4]
        );
    }

    #[test]
    fn what_16_khz_cannot_hold_does_not_fold_back() {
        // Unfiltered, 12 kHz would come back as 4 kHz, inside the highest band.
        for (hz, low, high) in [(12_000.0, 0.0, 0.001), (4_000.0, 0.45, 0.55)] {
            let tone: Vec<f32> = (0..48_000)
                .map(|i| {
                    (0.5 * (std::f64::consts::TAU * hz * f64::from(i) / 48_000.0).sin()) as f32
                })
                .collect();
            let out = resample(&tone, 48_000.0);
            // The tone starts and ends at once, which is a click of every pitch.
            let loudest = out[100..out.len() - 100]
                .iter()
                .fold(0.0f32, |max, s| max.max(s.abs()));
            assert!((low..high).contains(&loudest), "{hz}: {loudest}");
        }
    }

    #[test]
    fn bytes_give_the_same_peaks_back() {
        let peak = |time, level, pitch| Peak { time, level, pitch };
        let bands = [
            vec![peak(0, 1, 2), peak(0, 3, 4), peak(254, 5, 6)],
            vec![peak(255, 7, 8), peak(70_000, 65_535, 9)],
            vec![],
            vec![peak(12, 10, 11)],
        ];
        assert_eq!(decode(&encode(&bands, 1000)), (bands, 1000 + 3840));
    }

    #[test]
    fn a_crowded_span_keeps_its_strongest_in_order() {
        let crowd: Vec<Peak> = (0..40)
            .map(|i| Peak {
                time: i * 10,
                level: 100 + i as u16 % 30,
                pitch: 3000,
            })
            .collect();
        let [first, rest @ ..] = bands(crowd);
        // 26 fall into the first span, 14 into the second.
        assert_eq!(first.len(), DENSITY + 14);
        assert!(first.is_sorted_by_key(|p| p.time));
        assert_eq!(first[0].level, 102);
        assert_eq!(rest, [const { vec![] }; 3]);
    }

    #[test]
    fn the_checksum_is_the_one_of_zlib() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
