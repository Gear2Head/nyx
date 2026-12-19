//! Tempo change that keeps the pitch (WSOLA), fed and drained in pieces as audio streams in.

/// Changes tempo by `factor`: 1.5 plays in two thirds of the time at the same pitch.
pub struct Stretch {
    factor: f64,
    frame: usize,
    hop: usize,
    search: usize,
    window: Vec<f32>,
    input: Vec<f32>,
    /// Absolute index of `input[0]`.
    base: usize,
    /// Absolute index where the next frame would start without searching.
    nominal: f64,
    /// Absolute start of the last frame taken, `None` before the first.
    last: Option<usize>,
    /// The second half of the last frame, waiting for the next to overlap it.
    tail: Vec<f32>,
}

impl Stretch {
    pub fn new(rate: u32, factor: f64) -> Self {
        // 30 ms frames overlapping by half, searched over ±10 ms.
        let frame = (rate as usize * 30 / 1000).max(8) & !1;
        let hop = frame / 2;
        let window = (0..frame)
            .map(|i| {
                let phase = std::f64::consts::TAU * i as f64 / frame as f64;
                (0.5 - 0.5 * phase.cos()) as f32
            })
            .collect();
        Self {
            factor: factor.clamp(0.25, 4.0),
            frame,
            hop,
            search: rate as usize / 100,
            window,
            input: Vec::new(),
            base: 0,
            nominal: 0.0,
            last: None,
            tail: vec![0.0; hop],
        }
    }

    /// Adds `samples` and returns whatever output they complete.
    pub fn push(&mut self, samples: &[f32]) -> Vec<f32> {
        self.input.extend_from_slice(samples);
        let mut out = Vec::new();
        loop {
            let nominal = self.nominal as usize;
            let end = self.base + self.input.len();
            if nominal + self.search + self.frame > end {
                break;
            }
            let start = match self.last {
                None => nominal,
                Some(last) => self.best(nominal, last + self.hop),
            };
            let at = start - self.base;
            for i in 0..self.hop {
                out.push(self.tail[i] + self.input[at + i] * self.window[i]);
            }
            for i in 0..self.hop {
                self.tail[i] = self.input[at + self.hop + i] * self.window[self.hop + i];
            }
            self.last = Some(start);
            self.nominal += self.hop as f64 * self.factor;
            // Keep what the next search can still reach.
            let keep = (self.nominal as usize)
                .saturating_sub(self.search)
                .min(start + self.hop);
            if keep > self.base {
                self.input.drain(..keep - self.base);
                self.base = keep;
            }
        }
        out
    }

    /// The overlap still held, once no more input comes.
    pub fn finish(&mut self) -> Vec<f32> {
        let out = std::mem::replace(&mut self.tail, vec![0.0; self.hop]);
        self.input.clear();
        out
    }

    /// The start near `nominal` whose first half best continues the audio after the last frame.
    fn best(&self, nominal: usize, natural: usize) -> usize {
        let from = nominal.saturating_sub(self.search).max(self.base);
        let to = nominal + self.search;
        let target = &self.input[natural - self.base..natural - self.base + self.hop];
        (from..=to)
            .max_by(|a, b| {
                let score = |s: usize| -> f32 {
                    let at = s - self.base;
                    target
                        .iter()
                        .zip(&self.input[at..at + self.hop])
                        .map(|(x, y)| x * y)
                        .sum()
                };
                score(*a).total_cmp(&score(*b))
            })
            .unwrap_or(nominal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, hz: f32, seconds: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize)
            .map(|i| (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin() * 0.5)
            .collect()
    }

    /// Frequency from rising zero crossings over the middle of `samples`.
    fn pitch(rate: u32, samples: &[f32]) -> f32 {
        let middle = &samples[samples.len() / 4..samples.len() * 3 / 4];
        let rises = middle
            .windows(2)
            .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
            .count();
        rises as f32 * rate as f32 / middle.len() as f32
    }

    #[test]
    fn tempo_changes_length_and_keeps_pitch() {
        let rate = 24_000;
        let input = sine(rate, 220.0, 2.0);
        for factor in [0.75, 1.5] {
            let mut stretch = Stretch::new(rate, factor);
            let mut out = Vec::new();
            // Streamed in uneven pieces, as the server sends it.
            for piece in input.chunks(1234) {
                out.extend(stretch.push(piece));
            }
            out.extend(stretch.finish());
            let expected = input.len() as f64 / factor;
            let error = (out.len() as f64 - expected).abs() / expected;
            assert!(error < 0.05, "factor {factor}: {} vs {expected}", out.len());
            let hz = pitch(rate, &out);
            assert!((hz - 220.0).abs() < 6.0, "factor {factor}: {hz} Hz");
            assert!(out.iter().all(|s| s.abs() <= 0.51));
        }
    }

    #[test]
    fn buffered_input_stays_bounded() {
        let mut stretch = Stretch::new(16_000, 0.5);
        for _ in 0..50 {
            stretch.push(&[0.1; 1600]);
        }
        assert!(stretch.input.len() < 16_000);
    }
}
