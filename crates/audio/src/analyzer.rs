use std::f32::consts::PI;

use crate::beat::{Beat, BeatTracker};

pub const BLOCK: usize = 1024;
const BINS: usize = BLOCK / 2;
const SILENCE_DB: f32 = -55.0;
/// A sound that was gone for less than this is compared with what it was, not with silence.
const REMEMBERED: f64 = 0.5;
/// A band is scaled to its own loudest, but never to one this far below the strongest band's:
/// 45 dB, under the highs of ordinary music and over the hiss of a recording.
const BAND_FLOOR: f32 = 3e-5;
const BASS_HZ: f32 = 250.0;
const MID_HZ: f32 = 4000.0;
const REFRACTORY: f64 = 0.12;
const ONSET_RATIO: f32 = 2.0;
const MIN_CHANGE: f32 = 0.25;
/// The part of the spectrum that is new when a drum starts.
const SHARP_CHANGE: f32 = 0.4;
/// The strongest hit of the last quarter minute or so is full strength.
const HIT_FADE: f32 = 0.9986;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioFrame {
    /// Seconds on the audio clock.
    pub time: f64,
    pub rms: f32,
    pub db: f32,
    pub bass: f32,
    pub mid: f32,
    pub high: f32,
    pub onset: bool,
    pub bpm: Option<f32>,
    pub silent: bool,
    /// Mean power of everything, of the bass and of the treble. Not scaled to the song.
    pub power: [f32; 3],
    /// Middle of the spectrum on a scale of octaves: 0 is 100 Hz, 1 is 8 kHz.
    pub center: f32,
    /// How much starts in this block against the strongest hits before it. Bass counts most.
    pub hit: f32,
    /// The grid of the beat, only while there is a steady one.
    pub beat: Option<Beat>,
    /// A beat of that grid fell into this block.
    pub beat_passed: bool,
}

impl AudioFrame {
    pub fn energy(&self) -> f32 {
        (0.6 * self.bass + 0.3 * self.mid + 0.1 * self.high).clamp(0.0, 1.0)
    }
}

struct History<const N: usize> {
    values: [f32; N],
    len: usize,
    next: usize,
}

impl<const N: usize> History<N> {
    const fn new() -> Self {
        Self {
            values: [0.0; N],
            len: 0,
            next: 0,
        }
    }

    fn push(&mut self, value: f32) {
        self.values[self.next] = value;
        self.next = (self.next + 1) % N;
        self.len = (self.len + 1).min(N);
    }

    /// Unordered once the buffer has wrapped.
    fn values(&self) -> &[f32] {
        &self.values[..self.len]
    }

    fn sorted(&self) -> ([f32; N], usize) {
        let mut copy = self.values;
        copy[..self.len].sort_unstable_by(f32::total_cmp);
        (copy, self.len)
    }
}

/// Turns mono blocks into band levels, onsets and tempo. Samples are never kept.
pub struct AudioAnalyzer {
    window: [f32; BLOCK],
    twiddles: [(f32, f32); BINS],
    /// Octaves of every bin above the first.
    octaves: [f32; BINS],
    re: [f32; BLOCK],
    im: [f32; BLOCK],
    previous: [f32; BINS],
    /// When the last block with sound was.
    sounded: f64,
    peaks: [f32; 3],
    flux: History<43>,
    strongest: f32,
    tracker: BeatTracker,
    loudness: History<130>,
    last_onset: f64,
}

impl Default for AudioAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioAnalyzer {
    pub fn new() -> Self {
        Self {
            window: std::array::from_fn(|i| {
                0.5 - 0.5 * (2.0 * PI * i as f32 / (BLOCK - 1) as f32).cos()
            }),
            twiddles: std::array::from_fn(|i| {
                let (sin, cos) = (-2.0 * PI * i as f32 / BLOCK as f32).sin_cos();
                (cos, sin)
            }),
            octaves: std::array::from_fn(|i| (i.max(1) as f32).log2()),
            re: [0.0; BLOCK],
            im: [0.0; BLOCK],
            previous: [0.0; BINS],
            sounded: -10.0,
            peaks: [1e-6; 3],
            flux: History::new(),
            strongest: 1e-6,
            tracker: BeatTracker::new(),
            loudness: History::new(),
            last_onset: -10.0,
        }
    }

    /// Replaces the detected tempo until it is `None` again.
    pub fn set_tempo(&mut self, bpm: Option<f32>) {
        self.tracker.set_tempo(bpm);
    }

    /// Analyzes up to [`BLOCK`] samples; shorter input is zero padded, extra samples are ignored.
    pub fn process(&mut self, samples: &[f32], sample_rate: f32, time: f64) -> AudioFrame {
        let samples = &samples[..samples.len().min(BLOCK)];
        let sum: f32 = samples.iter().map(|s| s * s).sum();
        let rms = (sum / samples.len().max(1) as f32).sqrt();
        let db = 20.0 * rms.max(1e-7).log10();
        self.loudness.push(db);

        let mut frame = AudioFrame {
            time,
            rms,
            db,
            silent: db < SILENCE_DB,
            ..AudioFrame::default()
        };
        if frame.silent {
            // A silent spectrum is negligible, so the transform can be skipped.
            frame.beat = self.tracker.push(0.0, time);
            (frame.bpm, frame.beat_passed) = (self.tracker.bpm, self.tracker.passed);
            return frame;
        }

        if time - self.sounded > REMEMBERED {
            self.previous.fill(0.0);
        }
        self.sounded = time;

        self.re.fill(0.0);
        self.im.fill(0.0);
        for ((out, sample), window) in self.re.iter_mut().zip(samples).zip(&self.window) {
            *out = sample * window;
        }
        fft(&mut self.re, &mut self.im, &self.twiddles);

        let bin_hz = sample_rate / BLOCK as f32;
        let mut bands = [0.0f32; 3];
        let (mut flux, mut total, mut octaves) = (0.0f32, 0.0f32, 0.0f32);
        for k in 1..BINS {
            let power = self.re[k] * self.re[k] + self.im[k] * self.im[k];
            let hz = k as f32 * bin_hz;
            let band = match hz {
                hz if hz < BASS_HZ => 0,
                hz if hz < MID_HZ => 1,
                _ => 2,
            };
            bands[band] += power;
            let magnitude = power.sqrt();
            total += magnitude;
            octaves += magnitude * self.octaves[k];
            let rise = (magnitude - self.previous[k]).max(0.0);
            flux += if band == 0 { rise * 3.0 } else { rise };
            self.previous[k] = magnitude;
        }

        // Hann halves the amplitude twice over: the mean square of the window is 3/8.
        let scale = 2.0 / (0.375 * (BLOCK * BLOCK) as f32);
        frame.power = [bands.iter().sum(), bands[0], bands[2]].map(|power: f32| power * scale);
        frame.center = ((octaves / total.max(1e-9) + bin_hz.log2() - 100f32.log2()) / 80f32.log2())
            .clamp(0.0, 1.0);

        let change = flux / total.max(1e-9);
        frame.onset = self.detect_onset(flux, change, time);
        self.strongest = (self.strongest * HIT_FADE).max(flux);
        // A slow swell changes a little in every block and is not a hit.
        let sharp = (change / SHARP_CHANGE).min(1.0);
        frame.hit = (flux / self.strongest).sqrt() * sharp * sharp;
        frame.beat = self.tracker.push(frame.hit, time);
        (frame.bpm, frame.beat_passed) = (self.tracker.bpm, self.tracker.passed);
        for (peak, power) in self.peaks.iter_mut().zip(bands) {
            *peak = (*peak * 0.997).max(power).max(1e-6);
        }
        let floor = BAND_FLOOR * self.peaks.iter().copied().fold(0.0, f32::max);
        [frame.bass, frame.mid, frame.high] = std::array::from_fn(|band| {
            (bands[band] / self.peaks[band].max(floor))
                .sqrt()
                .clamp(0.0, 1.0)
        });
        frame
    }

    /// Spread between quiet and loud passages over the last 130 blocks.
    pub fn dynamic_range_db(&self) -> f32 {
        let (sorted, len) = self.loudness.sorted();
        if len < 10 {
            return 0.0;
        }
        sorted[len * 95 / 100] - sorted[len / 10]
    }

    fn detect_onset(&mut self, flux: f32, change: f32, time: f64) -> bool {
        let past = self.flux.values();
        let mut hit = false;
        if past.len() >= 16 {
            let count = past.len() as f32;
            let mean = past.iter().sum::<f32>() / count;
            let variance = past.iter().map(|f| (f - mean) * (f - mean)).sum::<f32>() / count;
            hit = flux > mean + 1.6 * variance.sqrt()
                && flux > mean * ONSET_RATIO
                && change > MIN_CHANGE
                && time - self.last_onset > REFRACTORY;
        }
        self.flux.push(flux);
        if hit {
            self.last_onset = time;
        }
        hit
    }
}

/// In-place radix-2 transform.
/// In place, over a power of two. Twiddle `k` is the cosine and the sine of `-2πk / N`.
pub fn fft<const N: usize, const HALF: usize>(
    re: &mut [f32; N],
    im: &mut [f32; N],
    twiddles: &[(f32, f32); HALF],
) {
    const { assert!(N.is_power_of_two() && N == 2 * HALF) };
    for i in 0..N {
        let j = i.reverse_bits() >> (usize::BITS - N.trailing_zeros());
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut half = 1;
    while half < N {
        let stride = HALF / half;
        for start in (0..N).step_by(half * 2) {
            for k in 0..half {
                let (wr, wi) = twiddles[k * stride];
                let (a, b) = (start + k, start + k + half);
                let xr = re[b] * wr - im[b] * wi;
                let xi = re[b] * wi + im[b] * wr;
                re[b] = re[a] - xr;
                im[b] = im[a] - xi;
                re[a] += xr;
                im[a] += xi;
            }
        }
        half *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 44_100.0;
    const TAU: f64 = std::f64::consts::TAU;

    fn block(start: usize, sample: impl Fn(usize) -> f64) -> [f32; BLOCK] {
        std::array::from_fn(|i| sample(start + i) as f32)
    }

    fn run(blocks: usize, sample: impl Fn(usize) -> f64) -> Vec<AudioFrame> {
        let mut analyzer = AudioAnalyzer::new();
        (0..blocks)
            .map(|b| {
                let start = b * BLOCK;
                analyzer.process(&block(start, &sample), RATE as f32, start as f64 / RATE)
            })
            .collect()
    }

    fn tone(hz: f64, amp: f64, blocks: usize) -> Vec<AudioFrame> {
        run(blocks, |n| amp * (TAU * hz * n as f64 / RATE).sin())
    }

    #[test]
    fn fft_finds_a_pure_tone_bin() {
        let mut re = std::array::from_fn(|i| (TAU * 32.0 * i as f64 / BLOCK as f64).sin() as f32);
        let mut im = [0.0; BLOCK];
        fft(&mut re, &mut im, &AudioAnalyzer::new().twiddles);
        for k in 0..BINS {
            let magnitude = re[k].hypot(im[k]);
            let expected = if k == 32 { 512.0 } else { 0.0 };
            assert!((magnitude - expected).abs() < 0.01, "bin {k}: {magnitude}");
        }
    }

    #[test]
    fn rms_of_a_sine_is_amplitude_over_root_two() {
        let frame = *tone(1000.0, 0.5, 80).last().unwrap();
        assert!((frame.rms - 0.5 / 2f32.sqrt()).abs() < 0.01);
        assert!((frame.db + 9.03).abs() < 0.2);
    }

    #[test]
    fn tones_land_in_their_band() {
        assert!(tone(100.0, 0.5, 80).last().unwrap().bass > 0.9);
        assert!(tone(1000.0, 0.5, 80).last().unwrap().mid > 0.9);
        assert!(tone(9000.0, 0.5, 80).last().unwrap().high > 0.9);
    }

    #[test]
    fn silence_yields_no_levels_or_onsets() {
        for frame in run(50, |_| 0.0) {
            assert!(frame.silent && !frame.onset);
            assert_eq!(frame.energy(), 0.0);
        }
        assert!(AudioAnalyzer::new().process(&[], 48_000.0, 0.0).silent);
    }

    #[test]
    fn hiss_far_below_the_bass_is_no_treble_and_real_treble_stays() {
        let high = |treble: f64| {
            let frames = run(80, |n| {
                let t = TAU * n as f64 / RATE;
                0.5 * (t * 100.0).sin() + 0.5 * treble * (t * 9000.0).sin()
            });
            frames.last().unwrap().high
        };
        // Hiss 60 dB below the bass, and the highs of an ordinary mix 40 dB below it.
        assert!(high(0.001) < 0.25, "{}", high(0.001));
        assert!(high(0.01) > 0.9, "{}", high(0.01));
    }

    #[test]
    fn a_sound_hovering_at_the_silence_edge_starts_no_beats() {
        // A steady tone that dips under -55 dB for two blocks of every ten.
        let frames = run(300, |n| {
            let amp = if (n / BLOCK) % 10 < 8 { 0.0027 } else { 0.0023 };
            amp * (TAU * 1000.0 * n as f64 / RATE).sin()
        });
        let silent = frames.iter().filter(|f| f.silent).count();
        assert!((40..=80).contains(&silent), "{silent}");
        let onsets = frames.iter().skip(30).filter(|f| f.onset).count();
        assert_eq!(onsets, 0);
    }

    #[test]
    fn steady_tone_is_not_a_stream_of_beats() {
        let onsets = tone(200.0, 0.5, 200)
            .iter()
            .skip(30)
            .filter(|f| f.onset)
            .count();
        assert!(onsets < 3, "{onsets}");
    }

    #[test]
    fn estimates_tempo_from_a_kick_train() {
        for bpm in [90.0, 120.0, 140.0] {
            let period = (60.0 / bpm * RATE).round() as usize;
            let frames = run(16 * RATE as usize / BLOCK, |n| {
                let since = (n % period) as f64;
                0.8 * (-since / 2500.0).exp() * (TAU * 60.0 * since / RATE).sin()
                    + 0.01 * (TAU * 3000.0 * n as f64 / RATE).sin()
            });
            let onsets = frames.iter().filter(|f| f.onset).count() as f64;
            assert!(onsets > bpm * 16.0 / 60.0 * 0.7, "{bpm}: {onsets} onsets");
            let found = f64::from(frames.last().unwrap().bpm.unwrap());
            assert!((found - bpm).abs() < 4.0, "{bpm}: {found}");
        }
    }

    #[test]
    fn dynamic_range_separates_loud_and_quiet() {
        let mut analyzer = AudioAnalyzer::new();
        assert_eq!(analyzer.dynamic_range_db(), 0.0);
        for b in 0..130 {
            let amp = if b % 2 == 0 { 0.5 } else { 0.05 };
            let samples = block(b * BLOCK, |n| amp * (TAU * 500.0 * n as f64 / RATE).sin());
            analyzer.process(&samples, RATE as f32, b as f64);
        }
        assert!((analyzer.dynamic_range_db() - 20.0).abs() < 2.0);
    }
}
