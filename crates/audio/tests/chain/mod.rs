//! The way from samples to the strip, without hardware or waiting.
#![allow(dead_code)]

use std::time::{Duration, Instant};

use lantern_audio::{AudioAnalyzer, AudioConfig, ReactiveMapper};
use lantern_flash::{FlashLimiter, Glide, light, perceived, signals};

use crate::synth::RATE;

const BLOCK: usize = 1024;
/// The rate for audio in `lantern-core`'s output stage, and its frame.
const OUTPUT_RATE: f32 = 80.0;
pub const FRAME: f32 = 0.05;
/// The part of the latency in the mapper that stands for Bluetooth, after the output stage.
pub const BLUETOOTH: f32 = 0.03;

/// One frame of the light.
#[derive(Clone, Copy)]
pub struct Shown {
    /// On the clock of the music, when the strip shows it.
    pub time: f32,
    pub color: [u8; 3],
    /// Perceived brightness of the strongest channel, 0 to 1.
    pub level: f32,
    /// The flash limiter held the light back.
    pub held: bool,
    pub bpm: Option<f32>,
    pub locked: bool,
}

/// Runs the whole chain: blocks, mapper and the output stage of the engine.
pub fn play(samples: &[f32], config: AudioConfig) -> Vec<Shown> {
    let mut analyzer = AudioAnalyzer::new();
    let mut mapper = ReactiveMapper::new(config);
    let mut limiter = FlashLimiter::default();
    let mut glide = Glide::new([0.0; 3]);
    let epoch = Instant::now();
    let dt = BLOCK as f32 / RATE;
    let (mut shown, mut due) = (Vec::<Shown>::new(), 0.0);
    for (i, block) in samples.as_chunks::<BLOCK>().0.iter().enumerate() {
        let end = (i + 1) as f64 * f64::from(dt);
        let frame = analyzer.process(block, RATE, end);
        let color = mapper.map(&frame, dt);
        // The reader wakes every 20 ms, so a block waits 10 ms on average.
        let ready = end as f32 + 0.01;
        while due < ready + dt {
            if due >= ready {
                let before = glide.at;
                glide.step(perceived(color), OUTPUT_RATE, FRAME);
                let now = epoch + Duration::from_secs_f32(due);
                let held = !limiter.allows(light(glide.at), now);
                if held {
                    glide = Glide::new(before);
                }
                let color = light(glide.at);
                limiter.commit(color, now);
                shown.push(Shown {
                    time: due + BLUETOOTH,
                    color,
                    level: perceived(color).into_iter().fold(0.0, f32::max),
                    held,
                    bpm: frame.bpm,
                    locked: frame.beat.is_some(),
                });
            }
            due += FRAME;
        }
    }
    shown
}

/// The most flashes in any second, counted as pairs of opposing changes like the limiter does.
pub fn flashes(shown: &[Shown]) -> usize {
    let mut worst = 0;
    for (signal, threshold) in lantern_flash::THRESHOLDS.into_iter().enumerate() {
        let value = |s: &Shown| signals(s.color)[signal];
        let (mut extreme, mut rising, mut turns) = (value(&shown[0]), None, vec![]);
        for s in shown {
            let delta = value(s) - extreme;
            match rising {
                Some(up) if (delta > 0.0) == up => extreme = value(s),
                _ if delta.abs() >= threshold => {
                    (extreme, rising) = (value(s), Some(delta > 0.0));
                    turns.push(s.time);
                }
                _ => {}
            }
        }
        for (i, start) in turns.iter().enumerate() {
            let within = turns[i..].iter().take_while(|t| **t - start < 1.0).count();
            worst = worst.max(within.div_ceil(2));
        }
    }
    worst
}
