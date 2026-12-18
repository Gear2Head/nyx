# nyx-intent

Pure Turkish command matcher: `Intents::builtin().match_text("ışıkları açar mısın")` -> `Match { intent, slots, score, reply }`, `None` means ask the LLM.
Table: `data/phrases.tr.json`, an array of `{ "intent", "phrases": [...], "reply"?, "slots"? }`; the user file (`Intents::load(Some(path))`, hub passes `%APPDATA%`) is merged after it and wins on identical phrases.
Phrases may hold `{color}`, `{level}` or `{query}` (one `{query}` per phrase, not mixed with the others); apostrophe suffixes are dropped ("youtube'da").
`slots: {"query": ["chrome", "krom:chrome"]}` restricts a query to those values (`alias:canonical`); without it the query is free text.
Matching: folded-stemmed key (ASCII typing, suffixes, filler words) -> exact hash (ordered, then order-free) -> `{query}` patterns -> fuzzy token coverage (score >= 0.7).
Single-word phrases ("sus", "dur") only match exactly; short tokens (<= 3 chars) never fuzz.
Slots: `Color([r,g,b])`, `Level(0..=100)`, `Text(String)`; helpers `color(&str)`, `level(&str)`, `key(&str)`, `normalize(&str)`.
Tests: `cargo test -p nyx-intent -- --nocapture` (prints corpus misses and timing); `testdata/test_utterances.tr.json` holds 150 labelled utterances.
Adding phrases: append to the same intent, keep placeholders lowercase, avoid phrases that fit two intents.
