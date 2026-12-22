use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use vosk::Word;

// The wake check is private to the crate, so the bench builds its file with the types it reads.
#[allow(dead_code)]
#[path = "../src/wake.rs"]
mod wake;

#[allow(dead_code)]
mod vosk {
    pub struct Word {
        pub word: String,
        pub confidence: f32,
        pub start: f64,
        pub end: f64,
    }

    pub struct Recognition {
        pub words: Vec<Word>,
    }
}

fn check(c: &mut Criterion) {
    let heard: Vec<Word> = ["neyi", "eksik", "ışıkları", "aç"]
        .iter()
        .enumerate()
        .map(|(at, word)| Word {
            word: (*word).to_owned(),
            confidence: 0.9,
            start: at as f64 * 0.35,
            end: at as f64 * 0.35 + 0.35,
        })
        .collect();
    c.bench_function("sounds_like_nyx", |b| {
        b.iter(|| wake::sounds_like_nyx(black_box(&heard), 0.0, 0.65))
    });
}

criterion_group!(benches, check);
criterion_main!(benches);
