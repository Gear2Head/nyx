use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use nyx_intent::Intents;

fn matching(c: &mut Criterion) {
    let mut intents = Intents::builtin();
    let scenes: Vec<String> = (0..32).map(|i| format!("sahne {i}")).collect();
    intents
        .set_query_values("scene.apply", &scenes)
        .expect("few values");
    for (name, text) in [
        ("exact", "ışıkları aç"),
        ("ascii", "isiklari acar misin"),
        ("miss", "yarın hava nasıl olacak acaba bir bakar mısın"),
    ] {
        c.bench_function(&format!("match_text/{name}"), |b| {
            b.iter(|| intents.match_text(black_box(text)))
        });
    }
    for (name, text) in [
        ("cut", "lütfen kları yüzde elli parlaklığa ayar"),
        (
            "miss",
            "yarın akşam bizimkiler gelince masayı balkona taşımamız gerekecek",
        ),
        ("colour", "ışıkları kırmı yapıver bakalım bir zahmet sen"),
    ] {
        assert!(text.split_whitespace().count() <= 12);
        c.bench_function(&format!("guesses/{name}"), |b| {
            b.iter(|| intents.guesses(black_box(text), &[]))
        });
    }
}

criterion_group!(benches, matching);
criterion_main!(benches);
