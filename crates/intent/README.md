# nyx-intent

Pure Turkish command matcher: `Intents::builtin().match_text("ışıkları açar mısın")` -> `Match { intent, slots, score, reply }`; `None` means ask the LLM (a wrong match runs an action, so doubt gives `None`).
Table: `data/phrases.tr.json`, an array of `{ "intent", "phrases": [...], "reply"?, "slots"? }`; the user file (`Intents::load(Some(path))`, the hub passes `%APPDATA%`) is merged after it and wins on identical phrases. A missing file is fine, any other I/O or JSON error is an `Err`.
Phrases may hold `{color}`, `{level}` or `{query}` (one `{query}` per phrase, not mixed with the others).
`{query}` needs values or it never matches: `"slots": {"query": ["chrome", "krom:chrome"]}` (`alias:canonical`), `["*"]` for free text, or at runtime `set_query_values("scene.apply", &scene_names)` (max 512 values, hashed).
Query: at most 4 words and 64 chars, trigger words must match exactly. It is raw user text: URL-encode it and never pass it to a shell.
Matching: NFKC + Turkish lowercase + ASCII folding + suffix stripping -> exact hash -> `{query}` patterns -> fuzzy token coverage (>= 0.7, best intent must lead the runner-up by 0.1).
Negations ("kapatma", "kapatmasana", "sakın", "istemiyorum") and other devices ("arabanın sesini aç") always give `None`; so do "ve"/"ama", two colours or levels, and a word before "ses" the table does not know (per-app volume). Only "çalma listesi"/"... modu" style nouns escape the negation check. One-word phrases match exactly only; two-word phrases tolerate at most two unknown leading words.
Slots: `Color([r,g,b])`, `Level(0..=100)`, `Text(String)`; helpers `color`, `level`, `key`, `normalize`.
Tests: `cargo test -p nyx-intent -- --nocapture` prints corpus misses and timing; `testdata/test_utterances.tr.json` holds 150 labelled utterances.
Adding phrases: append to the same intent; avoid phrases that fit two intents; phrases ending in a filler word lose that word.
