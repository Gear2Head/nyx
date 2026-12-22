//! Finds a steady beat in the onset strength of the last seconds and predicts the next one.

/// About 8 s of analysis blocks.
const HOPS: usize = 384;
/// Seconds between two estimates.
const EVERY: f64 = 0.25;
const FASTEST: f32 = 60.0 / 200.0;
const SLOWEST: f32 = 60.0 / 50.0;
/// The light cannot follow more than 2.6 beats per second within the flash limit, so faster
/// music is followed at half time. 2.6 Hz is 156 BPM.
const SHORTEST_BEAT: f32 = 1.0 / 2.6;
/// Seconds heard before the first estimate.
const LISTEN: f64 = 1.3;
const LOCK: f32 = 0.6;
const UNLOCK: f32 = 0.3;
/// Estimates, 4 seconds of them, for which a beat that got lost is still counted on. A break or a
/// drum roll is rarely longer, and the light only beats where hits are heard.
const COAST: u8 = 16;
/// Seconds after which a block counts a third, so that a new section is learnt quickly.
const MEMORY: f64 = 4.0;
/// An onset reaches the spectrum this many blocks before the block ends, on average.
const DETECT_BLOCKS: f64 = 1.1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Beat {
    /// Seconds from the frame to the next beat the light should show.
    pub until: f32,
    /// Seconds between those beats.
    pub period: f32,
    /// The user tapped this tempo, so it holds even where no beat is heard.
    pub tapped: bool,
}

pub struct BeatTracker {
    ring: [f32; HOPS],
    next: usize,
    filled: usize,
    /// The ring in order, oldest first, smoothed.
    line: [f32; HOPS],
    hop: f64,
    last: f64,
    /// Seconds between the two blocks before this one.
    gap: f64,
    estimated: f64,
    /// When the last sound was.
    heard: f64,
    locked: bool,
    /// Estimates in a row that were good enough to lock.
    good: u8,
    poor: u8,
    /// Seconds between the beats that were found, and between those that the light shows.
    found: f64,
    period: f64,
    at: f64,
    tapped: Option<f32>,
    pub bpm: Option<f32>,
    /// The last block contained a beat of the grid.
    pub passed: bool,
}

impl BeatTracker {
    pub fn new() -> Self {
        Self {
            ring: [0.0; HOPS],
            next: 0,
            filled: 0,
            line: [0.0; HOPS],
            hop: 0.0,
            last: 0.0,
            gap: 0.0,
            estimated: 0.0,
            heard: 0.0,
            locked: false,
            good: 0,
            poor: 0,
            found: 0.0,
            period: 0.0,
            at: 0.0,
            tapped: None,
            bpm: None,
            passed: false,
        }
    }

    pub fn set_tempo(&mut self, bpm: Option<f32>) {
        if self.tapped != bpm {
            self.tapped = bpm;
            self.locked = false;
            if let Some(bpm) = bpm {
                (self.period, self.at) = (for_light(60.0 / f64::from(bpm)), self.last);
            }
        }
    }

    /// Takes the onset strength of the block that ended at `time`.
    pub fn push(&mut self, strength: f32, time: f64) -> Option<Beat> {
        let dt = time - self.last;
        self.last = time;
        if strength > 0.0 {
            self.heard = time;
        }
        let silent = time - self.heard > f64::from(COAST) * EVERY;
        if self.hop == 0.0 || silent || !(0.0..1.0).contains(&dt) {
            // The first block, or a pause that nothing can be carried across.
            self.filled = 0;
            (self.locked, self.good, self.bpm) = (false, 0, None);
        }
        // A single odd gap is a stall or a short quiet; a new block length shows twice.
        let steady = (dt / std::mem::replace(&mut self.gap, dt) - 1.0).abs() < 0.05;
        if (0.005..0.2).contains(&dt)
            && (dt / self.hop - 1.0).abs() > 0.05
            && steady
            && strength > 0.0
        {
            self.hop = dt;
            self.filled = 0;
        }
        // Gaps in the stream are longer than one block.
        let hops = if self.hop > 0.0 {
            (dt / self.hop).round().clamp(1.0, 50.0) as usize
        } else {
            1
        };
        for i in 1..=hops {
            self.ring[self.next] = if i == hops { strength } else { 0.0 };
            self.next = (self.next + 1) % HOPS;
            self.filled = (self.filled + 1).min(HOPS);
        }
        if time - self.estimated >= EVERY || time < self.estimated {
            self.estimated = time;
            self.estimate();
        }
        self.passed = false;
        if !self.locked && self.tapped.is_none() {
            return None;
        }
        if self.at <= time {
            let beats = ((time - self.at) / self.period).floor() + 1.0;
            self.at += beats * self.period;
            self.passed = true;
        }
        Some(Beat {
            until: (self.at - time) as f32,
            period: self.period as f32,
            tapped: self.tapped.is_some(),
        })
    }

    fn estimate(&mut self) {
        if self.hop == 0.0 || (self.filled as f64) * self.hop < LISTEN {
            return;
        }
        self.unroll();
        let energy = self.similarity(0);
        let mut period = self.tapped.map(|bpm| 60.0 / f64::from(bpm) / self.hop);
        if period.is_none() && energy > 1e-6 {
            let (found, confidence) = self.find_period(energy);
            self.good = if confidence > LOCK {
                (self.good + 1).min(2)
            } else {
                0
            };
            // A lasting beat may get weaker, but another tempo has to be as clear as the first.
            let same = (found * self.hop / self.found - 1.0).abs() < 0.1;
            if self.good == 2 || (self.locked && same && confidence > UNLOCK) {
                period = Some(found);
                self.poor = 0;
            }
        }
        let Some(period) = period else {
            self.poor = self.poor.saturating_add(1);
            self.locked &= self.poor < COAST;
            if !self.locked {
                self.bpm = None;
            }
            return;
        };
        if self.tapped.is_none() {
            self.bpm = Some((60.0 / (period * self.hop)) as f32);
        }
        let light = for_light(period * self.hop);
        // Another tempo, not a better reading of this one.
        let fresh =
            !self.locked && self.tapped.is_none() || (light / self.period - 1.0).abs() > 0.1;
        self.found = period * self.hop;
        self.period = light;
        if energy > 1e-6 {
            self.align(fresh);
        }
        self.locked = true;
    }

    /// Oldest first, smoothed over neighbours because beats fall between blocks. Without the mean
    /// of the second around each block, because a slow rise looks alike at every distance.
    fn unroll(&mut self) {
        let len = self.filled;
        let start = self.next + HOPS - len;
        let at = |i: usize| self.ring[(start + i.min(len - 1)) % HOPS];
        let reach = ((0.5 / self.hop) as usize).max(1);
        let (mut sum, mut from, mut to) = (0.0, 0, 0);
        for i in 0..len {
            while to < (i + reach + 1).min(len) {
                sum += at(to);
                to += 1;
            }
            while from + reach < i {
                sum -= at(from);
                from += 1;
            }
            let value = 0.25 * at(i.saturating_sub(1)) + 0.5 * at(i) + 0.25 * at(i + 1);
            let age = (len - 1 - i) as f64 * self.hop;
            self.line[i] = (value - sum / (to - from) as f32) * (-age / MEMORY).exp() as f32;
        }
    }

    fn similarity(&self, lag: usize) -> f32 {
        let line = &self.line[..self.filled];
        match line.get(lag..) {
            Some(late) => {
                let faded = (lag as f64 * self.hop / MEMORY).exp() as f32;
                faded * line.iter().zip(late).map(|(a, b)| a * b).sum::<f32>()
            }
            None => 0.0,
        }
    }

    /// The period in blocks and how well the sound repeats after one and after two of them.
    fn find_period(&self, energy: f32) -> (f64, f32) {
        let near = |lag: usize| {
            (lag - 1..=lag + 1)
                .map(|l| (l, self.similarity(l) / energy))
                .fold((lag, f32::MIN), |a, b| if b.1 > a.1 { b } else { a })
        };
        let lag = |seconds: f32| ((f64::from(seconds) / self.hop) as usize).max(2);
        let mut best = (0, 0.0, 0.0);
        for l in lag(FASTEST)..=lag(SLOWEST).min(self.filled / 2) {
            let (once, twice) = (self.similarity(l) / energy, near(2 * l).1);
            let confidence = (once + twice) / 2.0;
            // Most music is felt near 120 BPM; this decides between a beat and its double.
            let octaves = (60.0 / (l as f32 * self.hop as f32) / 120.0).log2();
            let mut score = confidence * (-0.6 * octaves * octaves).exp();
            let ratio = l as f64 * self.hop / self.found;
            if self.locked && (0.95..1.05).contains(&ratio) {
                score *= 1.2;
            }
            if score > best.1 {
                best = (l, score, confidence);
            }
        }
        let (found, _, confidence) = best;
        if found == 0 {
            return (1.0, 0.0);
        }
        // The peak several periods away places one period much finer than a block.
        let mut period = found as f64;
        for times in [2.0, 4.0] {
            let (l, middle) = near((period * times).round() as usize);
            if l + 1 >= self.filled / 2 || middle <= 0.0 {
                break;
            }
            let [left, right] = [l - 1, l + 1].map(|l| self.similarity(l) / energy);
            let bend = left - 2.0 * middle + right;
            let shift = if bend < 0.0 {
                (0.5 * (left - right) / bend).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            period = (l as f64 + f64::from(shift)) / times;
        }
        (period, confidence)
    }

    /// Places the grid where the recent onsets are strongest.
    fn align(&mut self, fresh: bool) {
        let period = self.period / self.hop;
        let end = (self.filled - 1) as f64;
        let strength = |back: f64| {
            let (mut sum, mut weight, mut at) = (0.0, 1.0, end - back);
            while at >= 1.0 {
                let (i, part) = (at as usize, at.fract() as f32);
                let after = self.line.get(i + 1).copied().unwrap_or(0.0);
                sum += weight * (self.line[i] * (1.0 - part) + after * part);
                weight *= 0.95;
                at -= period;
            }
            sum
        };
        // Seconds from the planned beat to `back` blocks ago, as the shortest way round.
        let shift = |back: f64| {
            let beat = self.last - (back + DETECT_BLOCKS) * self.hop;
            let phase = (beat - self.at) / self.period;
            (phase - phase.round()) * self.period
        };
        let mut best = (0.0, 0.0);
        for step in 0..(2.0 * period) as usize {
            let back = step as f64 / 2.0;
            let off = shift(back);
            // Beats of equal strength must not pull the grid back and forth.
            let keep = !fresh && off.abs() < 0.15 * self.period;
            let score = strength(back) * if keep { 1.3 } else { 1.0 };
            if score > best.1 {
                best = (off, score);
            }
        }
        let (off, score) = best;
        if score > 0.0 {
            let jump = fresh || off.abs() > 0.15 * self.period;
            self.at += off * if jump { 1.0 } else { 0.35 };
        }
    }
}

fn for_light(mut period: f64) -> f64 {
    while period < f64::from(SHORTEST_BEAT) {
        period *= 2.0;
    }
    period
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_odd_gap_does_not_wipe_what_was_heard() {
        let hop = 1024.0 / 48_000.0;
        let mut tracker = BeatTracker::new();
        let mut time = 0.0;
        for i in 0..400 {
            time += if i == 390 { 0.1 } else { hop };
            tracker.push(0.5, time);
        }
        assert!(tracker.filled > 300, "{}", tracker.filled);
        // A stream that really changed its rate is learnt again.
        for _ in 0..10 {
            time += 2.0 * hop;
            tracker.push(0.5, time);
        }
        assert!((tracker.hop - 2.0 * hop).abs() < 1e-9 && tracker.filled < 20);
    }

    #[test]
    fn slow_headset_rates_still_have_a_beat() {
        // 1024 samples at 8, 16 and 48 kHz.
        for hop in [0.128, 0.064, 0.0213] {
            for bpm in [90.0, 120.0] {
                let period = 60.0 / bpm;
                let mut tracker = BeatTracker::new();
                let mut beats = vec![];
                for i in 1..=(30.0 / hop) as usize {
                    let time = i as f64 * hop;
                    let hit = (time / period).floor() > ((time - hop) / period).floor();
                    let beat = tracker.push(if hit { 1.0 } else { 0.0 }, time);
                    if let Some(beat) = beat.filter(|_| time > 20.0) {
                        let at = (time + f64::from(beat.until)) / period;
                        beats.push(((at - at.round()) * period).abs());
                    }
                }
                let found = f64::from(tracker.bpm.unwrap_or_default());
                assert!((found - bpm).abs() < 3.0, "{hop} {bpm}: {found}");
                let worst = beats.iter().copied().fold(0.0, f64::max);
                assert!(
                    beats.len() > 50 && worst < 0.03 + hop,
                    "{hop} {bpm}: {worst}"
                );
            }
        }
    }
}
