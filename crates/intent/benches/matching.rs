use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use nyx_intent::Intents;

fn matching(c: &mut Criterion) {
    let intents = Intents::builtin();
    for (name, text) in [
        ("exact", "ışıkları aç"),
        ("ascii", "isiklari acar misin"),
        ("miss", "yarın hava nasıl olacak acaba bir bakar mısın"),
    ] {
        c.bench_function(&format!("match_text/{name}"), |b| {
            b.iter(|| intents.match_text(black_box(text)))
        });
    }
}

criterion_group!(benches, matching);
criterion_main!(benches);
