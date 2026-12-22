use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use lantern_audio::AudioAnalyzer;

const BLOCK: usize = 1024;

fn analyzer(c: &mut Criterion) {
    const RATE: f32 = 48_000.0;
    let samples: Vec<f32> = (0..BLOCK)
        .map(|n| (n as f32 * 440.0 * std::f32::consts::TAU / RATE).sin() * 0.5)
        .collect();
    let mut analyzer = AudioAnalyzer::new();
    let mut time = 0.0;
    c.bench_function("analyzer_block", |b| {
        b.iter(|| {
            time += BLOCK as f64 / f64::from(RATE);
            analyzer.process(black_box(&samples), RATE, time)
        })
    });
}

criterion_group!(benches, analyzer);
criterion_main!(benches);
