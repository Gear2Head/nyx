//! Music made from formulas.
#![allow(dead_code)]

use std::f32::consts::TAU;

pub const RATE: f32 = 48_000.0;

fn noise(n: usize) -> f32 {
    let mut x = (n as u32).wrapping_mul(0x9E37_79B9) ^ 0x5bd1_e995;
    x ^= x >> 15;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    x as f32 / u32::MAX as f32 * 2.0 - 1.0
}

/// High-passed noise.
fn hiss(n: usize) -> f32 {
    (noise(n + 1) - noise(n)) / 2.0
}

fn sine(hz: f32, t: f32) -> f32 {
    (TAU * (hz * t).fract()).sin()
}

fn render(seconds: f32, sample: impl Fn(usize, f32) -> f32) -> Vec<f32> {
    let one = |n| sample(n, n as f32 / RATE).clamp(-1.0, 1.0);
    (0..(seconds * RATE) as usize).map(one).collect()
}

fn kick(since: f32) -> f32 {
    (-since / 0.11).exp() * (TAU * (50.0 * since + 3.0 * (1.0 - (-since / 0.03).exp()))).sin()
}

fn pad(t: f32) -> f32 {
    let root = [110.0, 87.3, 130.8, 98.0][(t / 2.0) as usize % 4];
    let swell = (t % 2.0 / 0.3).min(1.0) * ((2.0 - t % 2.0) / 0.3).min(1.0);
    let voice = |hz| sine(hz, t) + 0.4 * sine(2.0 * hz, t) + 0.2 * sine(3.01 * hz, t);
    swell * (voice(root * 2.0) + voice(root * 3.0) + voice(root * 4.0 * 1.19)) / 5.0
}

fn melody(t: f32, length: f32) -> f32 {
    let hz = [440.0, 523.0, 659.0, 587.0, 784.0, 659.0, 523.0, 494.0][(t / length) as usize % 8];
    let t0 = t % length;
    let shape = (t0 / 0.12).min(1.0) * ((length - t0) / 0.2).min(1.0);
    shape * (sine(hz, t) + 0.3 * sine(2.0 * hz, t) + 0.15 * sine(3.0 * hz, t)) / 1.5
}

/// The sections of [`song`] in seconds: verse, build-up, drop, break, second drop, outro, silence.
pub const SECTIONS: [f32; 8] = [0.0, 16.0, 24.0, 40.0, 48.0, 64.0, 74.0, 80.0];

/// 120 BPM, a beat on every half second.
pub fn song() -> Vec<f32> {
    let [_, build, drop, rest, again, outro, end, stop] = SECTIONS;
    render(stop, |n, t| {
        let beat = t % 0.5;
        let half = (t + 0.25) % 0.5;
        let drums = |kicks: f32, snare: f32, hats: f32| {
            let backbeat = if (t / 0.5) as usize % 2 == 1 {
                1.0
            } else {
                0.0
            };
            kicks * kick(beat)
                + snare * backbeat * noise(n) * (-beat / 0.07).exp()
                + hats * hiss(n) * (-half / 0.03).exp()
        };
        let chorus = || {
            let root = [55.0, 43.65, 65.4, 49.0][(t / 2.0) as usize % 4];
            let bass = (sine(root, t) + 0.5 * sine(2.0 * root, t)) * (beat / 0.2).min(1.0);
            drums(0.5, 0.2, 0.2) + 0.2 * bass + 0.15 * pad(t) + 0.15 * melody(t, 0.5)
        };
        match t {
            t if t < build => 0.10 * pad(t) + 0.08 * melody(t, 1.0) + drums(0.10, 0.0, 0.02),
            t if t < drop => {
                let k = (t - build) / (drop - build);
                // The roll gets twice as fast in the second half.
                let roll = t % if k < 0.5 { 0.5 } else { 0.25 };
                (0.10 + 0.08 * k) * pad(t)
                    + 0.22 * k * k * hiss(n)
                    + 0.12 * k * noise(n) * (-roll / 0.05).exp()
            }
            t if t < rest => chorus(),
            t if t < again => 0.10 * pad(t) + 0.06 * melody(t, 1.0),
            t if t < outro => chorus(),
            t if t < end => {
                let k = 1.0 - (t - outro) / (end - outro);
                k * (0.10 * pad(t) + 0.08 * melody(t, 1.0))
            }
            _ => 0.0,
        }
    })
}

/// Chords and a slow melody, nothing that strikes.
pub fn ballad(seconds: f32) -> Vec<f32> {
    render(seconds, |_, t| {
        let phrase = 0.7 + 0.3 * sine(1.0 / 11.0, t);
        phrase * (0.14 * pad(t) + 0.16 * melody(t, 1.7))
    })
}

/// 174 BPM: kicks and snares on every beat, hats on every half.
pub fn fast(seconds: f32) -> Vec<f32> {
    let period = 60.0 / 174.0;
    render(seconds, |n, t| {
        let beat = t % period;
        let hat = hiss(n) * (-(t % (period / 2.0)) / 0.02).exp();
        let drum = match (t / period) as usize % 2 {
            0 => 0.6 * kick(beat),
            _ => 0.3 * noise(n) * (-beat / 0.05).exp() + 0.2 * kick(beat),
        };
        drum + 0.12 * hat + 0.1 * sine(55.0, t) + 0.1 * pad(t)
    })
}

/// Syllables of uneven length and loudness with pauses between the phrases.
pub fn speech(seconds: f32) -> Vec<f32> {
    let mut syllables = vec![];
    let (mut at, mut i) = (0.0, 0);
    while at < seconds {
        let dice = |k: usize| (noise(i * 7 + k) + 1.0) / 2.0;
        let length = 0.09 + 0.2 * dice(1);
        syllables.push((at, length, 0.08 + 0.2 * dice(2), 110.0 + 60.0 * dice(3)));
        at += length + 0.02 + 0.06 * dice(4);
        if dice(5) < 0.15 {
            at += 0.3 + 0.5 * dice(6);
        }
        i += 1;
    }
    render(seconds, |n, t| {
        let i = syllables.partition_point(|s| s.0 <= t) - 1;
        let (start, length, loud, hz) = syllables[i];
        let t0 = t - start;
        if t0 > length {
            return 0.002 * noise(n);
        }
        let shape = (t0 / 0.03).min(1.0) * ((length - t0) / 0.04).min(1.0);
        let voice: f32 = (1..16)
            .map(|k| sine(hz * k as f32, t) / (1.0 + (k as f32 - 5.0).abs()))
            .sum();
        loud * shape * (0.4 * voice + 0.1 * noise(n))
    })
}
