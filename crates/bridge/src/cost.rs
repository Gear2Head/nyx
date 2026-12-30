//! What Claude Code used by its own transcripts, `projects/**/*.jsonl`: tokens, what they cost at
//! the API's prices, and how fast answers came. Only counts, times and the model's name are read
//! out of a line; nothing of the text is kept. A file is read on from where the last look ended.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde_json::Value;

use crate::{cards, limits};

/// When [`PRICES`] was taken from <https://platform.claude.com/docs/en/about-claude/pricing>.
pub const PRICED_ON: &str = "30.12.2026";

/// US dollars for a million tokens. All else on the page follows from these.
#[derive(Clone, Copy, Debug)]
struct Price {
    /// The model's id without "claude-" and its date.
    model: &'static str,
    input: f64,
    /// The writes that stay five minutes and an hour, and the read.
    write: f64,
    write_hour: f64,
    read: f64,
    output: f64,
    /// Its fast mode takes twice every price above.
    fast: bool,
}

const fn price(model: &'static str, prices: [f64; 5], fast: bool) -> Price {
    let [input, write, write_hour, read, output] = prices;
    Price {
        model,
        input,
        write,
        write_hour,
        read,
        output,
        fast,
    }
}

#[rustfmt::skip]
const PRICES: [Price; 24] = [
    price("fable-5-2",  [8.0, 10.0, 16.0, 0.20, 40.0], true),
    price("mythos-5-2", [8.0, 10.0, 16.0, 0.20, 40.0], true),
    price("fable-5-1",  [10.0, 12.5, 20.0, 0.25, 50.0], false),
    price("mythos-5-1", [10.0, 12.5, 20.0, 0.25, 50.0], false),
    price("fable-5",    [10.0, 12.5, 20.0, 1.0, 50.0], false),
    price("mythos-5",   [10.0, 12.5, 20.0, 1.0, 50.0], false),
    price("opus-5-6",   [4.0, 5.0, 8.0, 0.20, 20.0], true),
    price("opus-5-5",   [4.0, 5.0, 8.0, 0.20, 20.0], true),
    price("opus-5",     [5.0, 6.25, 10.0, 0.5, 25.0], true),
    price("opus-4-8",   [5.0, 6.25, 10.0, 0.5, 25.0], false),
    price("opus-4-7",   [5.0, 6.25, 10.0, 0.5, 25.0], false),
    price("opus-4-6",   [5.0, 6.25, 10.0, 0.5, 25.0], false),
    price("opus-4-5",   [5.0, 6.25, 10.0, 0.5, 25.0], false),
    price("opus-4-1",   [15.0, 18.75, 30.0, 1.5, 75.0], false),
    price("opus-4",     [15.0, 18.75, 30.0, 1.5, 75.0], false),
    price("sonnet-5-6", [2.0, 2.5, 4.0, 0.10, 10.0], false),
    price("sonnet-5-5", [2.0, 2.5, 4.0, 0.10, 10.0], false),
    price("sonnet-5",   [2.0, 2.5, 4.0, 0.20, 10.0], false),
    price("sonnet-4-6", [3.0, 3.75, 6.0, 0.30, 15.0], false),
    price("sonnet-4-5", [3.0, 3.75, 6.0, 0.30, 15.0], false),
    price("sonnet-4",   [3.0, 3.75, 6.0, 0.30, 15.0], false),
    price("haiku-5-5",  [0.10, 0.125, 0.20, 0.01, 0.50], false),
    // The same model for a prompt over `LONG` tokens.
    price("haiku-5-5+", [0.50, 0.625, 1.0, 0.05, 2.50], false),
    price("haiku-4-5",  [1.0, 1.25, 2.0, 0.10, 5.0], false),
];
const LONG: u64 = 100_000;
/// For each search of the web, and what a request bound to the US takes more.
const SEARCH: f64 = 10.0 / 1000.0;
const US_ONLY: f64 = 1.1;

const DAY: u64 = 24 * 3600;
/// The days that are told, today among them.
pub const DAYS: i32 = 7;
/// The longest line that is read; a longer one holds a tool's output and is passed over.
const MAX_LINE: usize = 4 << 20;
/// The most read in one look; the rest waits for the next.
const MAX_LOOK: u64 = 256 << 20;
const MAX_FILES: usize = 5000;
const MAX_DEPTH: usize = 4;
/// The most answers kept; far more than a week of work.
const MAX_ANSWERS: usize = 300_000;
/// The speed is that of the newest answers, and one took no longer than this, in milliseconds.
const SPEED_OF: usize = 20;
const SLOWEST: u64 = 15 * 60 * 1000;

/// `claude-opus-4-5-20251101` as `opus-4-5`.
fn short(model: &str) -> &str {
    let id = model.strip_prefix("claude-").unwrap_or(model);
    let id = id.split('[').next().unwrap_or(id);
    match id.rsplit_once('-') {
        Some((name, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => id,
    }
}

/// One answer's use of its model.
#[derive(Clone, Debug, Default, PartialEq)]
struct Answer {
    /// Unix milliseconds of its end, and how long it took; 0 when not known.
    at: u64,
    took: u64,
    /// Its place in [`Ledger::models`].
    model: usize,
    tokens: u64,
    output: u64,
    /// In US dollars; `None` when the page tells no price for it.
    cost: Option<f64>,
}

/// The price of `usage` by `model`, `None` for whatever the price page does not tell.
fn cost(model: &str, usage: &Value) -> Option<f64> {
    let count = |key: &str| usage[key].as_u64().unwrap_or(0);
    let (input, read, output) = (
        count("input_tokens"),
        count("cache_read_input_tokens"),
        count("output_tokens"),
    );
    let written = count("cache_creation_input_tokens");
    let hour = usage["cache_creation"]["ephemeral_1h_input_tokens"]
        .as_u64()
        .unwrap_or(0)
        .min(written);
    let mut name = short(model).to_owned();
    if name == "haiku-5-5" && input + read + written > LONG {
        name.push('+');
    }
    let price = PRICES.iter().find(|p| p.model == name)?;
    let mut times = match usage["service_tier"].as_str() {
        None | Some("standard") => 1.0,
        Some("batch") => 0.5,
        Some(_) => return None,
    };
    match usage["speed"].as_str() {
        None | Some("standard") => {}
        Some("fast") if price.fast => times *= 2.0,
        Some(_) => return None,
    }
    if usage["inference_geo"] == "us" {
        times *= US_ONLY;
    }
    let tokens = input as f64 * price.input
        + (written - hour) as f64 * price.write
        + hour as f64 * price.write_hour
        + read as f64 * price.read
        + output as f64 * price.output;
    let searches = usage["server_tool_use"]["web_search_requests"]
        .as_u64()
        .unwrap_or(0);
    Some(tokens * times / 1e6 + searches as f64 * SEARCH)
}

/// How far a file was read.
#[derive(Debug, Default)]
struct Seen {
    /// Behind the last whole line.
    offset: u64,
    /// Unix milliseconds of the newest line that is no answer: what the next one answers.
    asked: u64,
}

#[derive(Debug, Default)]
pub struct Ledger {
    files: HashMap<PathBuf, Seen>,
    /// By the hash of the answer's id: a session that goes on in a new file copies its old ones.
    answers: HashMap<u64, Answer>,
    models: Vec<String>,
    /// More was there than is kept or read.
    pub short: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sum {
    pub tokens: u64,
    /// Of the answers that have a price.
    pub cost: f64,
    /// Tokens of the models that have none.
    pub unpriced: u64,
}

impl Sum {
    fn add(&mut self, answer: &Answer) {
        self.tokens += answer.tokens;
        match answer.cost {
            Some(cost) => self.cost += cost,
            None => self.unpriced += answer.tokens,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub today: Sum,
    /// The last [`DAYS`] days, today among them.
    pub week: Sum,
    /// The week by model, the most tokens first.
    pub models: Vec<(String, Sum)>,
    /// Tokens a second of the newest answers, the wait for their first word counted in.
    pub speed: Option<f64>,
}

/// The folder of the transcripts.
pub fn folder() -> Option<PathBuf> {
    let folder = crate::setup::settings_path()?.with_file_name("projects");
    (!cards::remote(&folder)).then_some(folder)
}

/// The transcripts in `dir` written to since `since`, in Unix seconds; `false` with more than
/// [`MAX_FILES`]. No link is followed.
fn transcripts(dir: &Path, since: u64, depth: usize, out: &mut Vec<PathBuf>) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return true;
    };
    for entry in entries.flatten() {
        let (path, Ok(kind)) = (entry.path(), entry.file_type()) else {
            continue;
        };
        if kind.is_dir() {
            if depth < MAX_DEPTH && !transcripts(&path, since, depth + 1, out) {
                return false;
            }
        } else if kind.is_file() && path.extension().is_some_and(|e| e == "jsonl") {
            let changed = entry.metadata().and_then(|m| m.modified()).ok();
            let changed = changed.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            if changed.is_some_and(|t| t.as_secs() >= since) {
                if out.len() >= MAX_FILES {
                    return false;
                }
                out.push(path);
            }
        }
    }
    true
}

/// The next line into `line`, with the bytes it took. One longer than [`MAX_LINE`] leaves it
/// empty, and one without its end, still being written, is `None`.
fn next(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Option<u64>> {
    line.clear();
    let (mut taken, mut long) = (0, false);
    loop {
        let bytes = reader.fill_buf()?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let end = bytes.iter().position(|b| *b == b'\n');
        let take = end.map_or(bytes.len(), |at| at + 1);
        long |= line.len() + take > MAX_LINE;
        if long {
            line.clear();
        } else {
            line.extend_from_slice(&bytes[..take]);
        }
        reader.consume(take);
        taken += take as u64;
        if end.is_some() {
            return Ok(Some(taken));
        }
    }
}

impl Ledger {
    /// Reads what is new in the transcripts under `dir` at `now`, in Unix seconds; `true` when
    /// some is left for another look.
    pub fn look(&mut self, dir: &Path, now: u64) -> bool {
        // A day more than is told, as days begin elsewhere at another time.
        let since = now.saturating_sub((DAYS as u64 + 1) * DAY);
        self.answers.retain(|_, answer| answer.at / 1000 >= since);
        let mut files = Vec::new();
        self.short = !transcripts(dir, since, 0, &mut files);
        let there: HashSet<&PathBuf> = files.iter().collect();
        self.files.retain(|path, _| there.contains(path));
        let mut left = MAX_LOOK;
        for path in files {
            if left == 0 {
                return true;
            }
            // One that cannot be read now is tried again at the next look.
            let _ = self.read(&path, since, &mut left);
        }
        left == 0
    }

    fn read(&mut self, path: &Path, since: u64, left: &mut u64) -> io::Result<()> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut seen = self.files.remove(path).unwrap_or_default();
        if length < seen.offset {
            seen = Seen::default();
        }
        file.seek(SeekFrom::Start(seen.offset))?;
        let (mut reader, mut line) = (BufReader::new(file), Vec::new());
        while *left > 0 {
            let Ok(Some(taken)) = next(&mut reader, &mut line) else {
                break;
            };
            seen.offset += taken;
            *left = left.saturating_sub(taken);
            self.hear(&line, since, &mut seen.asked);
        }
        self.files.insert(path.to_owned(), seen);
        Ok(())
    }

    fn hear(&mut self, line: &[u8], since: u64, asked: &mut u64) {
        let Ok(line) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let Some(at) = line["timestamp"].as_str().and_then(limits::millis) else {
            return;
        };
        let message = &line["message"];
        if line["type"] != "assistant" {
            if line["type"] == "user" {
                *asked = at;
            }
            return;
        }
        let (Some(id), Some(model)) = (message["id"].as_str(), message["model"].as_str()) else {
            return;
        };
        let usage = &message["usage"];
        // Claude Code writes answers of its own, such as an error, as "<synthetic>".
        if at / 1000 < since || !usage.is_object() || model.starts_with('<') {
            return;
        }
        let count = |key: &str| usage[key].as_u64().unwrap_or(0);
        let output = count("output_tokens");
        let mut hasher = DefaultHasher::new();
        (id, line["requestId"].as_str()).hash(&mut hasher);
        let key = hasher.finish();
        // Each part of an answer is a line with the same id and the count so far.
        if (self.answers.get(&key)).is_some_and(|old| old.output > output || old.at > at) {
            return;
        }
        if self.answers.len() >= MAX_ANSWERS && !self.answers.contains_key(&key) {
            self.short = true;
            return;
        }
        let name = short(model);
        let model_at = self.models.iter().position(|m| m == name);
        let model_at = model_at.unwrap_or_else(|| {
            self.models.push(name.to_owned());
            self.models.len() - 1
        });
        let took = if *asked == 0 {
            0
        } else {
            at.saturating_sub(*asked)
        };
        let answer = Answer {
            at,
            took: if took <= SLOWEST { took } else { 0 },
            model: model_at,
            tokens: count("input_tokens")
                + count("cache_creation_input_tokens")
                + count("cache_read_input_tokens")
                + output,
            output,
            cost: cost(model, usage),
        };
        self.answers.insert(key, answer);
    }

    /// The sums at `now`, where the clock on the wall is `ahead` seconds ahead of UTC.
    pub fn totals(&self, now: u64, ahead: i64) -> Totals {
        let day = |seconds: u64| (seconds as i64 + ahead).div_euclid(DAY as i64);
        let today = day(now);
        let mut totals = Totals::default();
        let mut models = vec![Sum::default(); self.models.len()];
        for answer in self.answers.values() {
            let of = day(answer.at / 1000);
            if of > today || of <= today - i64::from(DAYS) {
                continue;
            }
            if of == today {
                totals.today.add(answer);
            }
            totals.week.add(answer);
            models[answer.model].add(answer);
        }
        totals.models = self.models.iter().cloned().zip(models).collect();
        totals.models.retain(|(_, sum)| sum.tokens > 0);
        totals
            .models
            .sort_by(|a, b| b.1.tokens.cmp(&a.1.tokens).then(a.0.cmp(&b.0)));
        let mut newest: Vec<&Answer> = self.answers.values().filter(|a| a.took > 0).collect();
        newest.sort_unstable_by_key(|a| std::cmp::Reverse(a.at));
        newest.truncate(SPEED_OF);
        let took: u64 = newest.iter().map(|a| a.took).sum();
        let output: u64 = newest.iter().map(|a| a.output).sum();
        totals.speed = (took > 0).then(|| output as f64 * 1000.0 / took as f64);
        totals
    }
}

/// "12,3 B" thousand and "4,56 M" million tokens.
pub fn tokens(count: u64) -> String {
    let n = count as f64;
    let text = match count {
        0..1000 => return count.to_string(),
        1000..999_950 => format!("{:.1} B", n / 1e3),
        _ => format!("{:.2} M", n / 1e6),
    };
    text.replace('.', ",")
}

/// What `sum` cost, in words: what has no price is said, never guessed.
pub fn price_words(sum: &Sum) -> String {
    let cost = format!("{:.2} $", sum.cost).replace('.', ",");
    match sum.unpriced {
        0 => cost,
        all if all == sum.tokens => "fiyatı bilinmiyor".into(),
        some => format!("{cost} + fiyatı bilinmeyen {} token", tokens(some)),
    }
}

/// The two sums and the speed in a line.
pub fn brief(totals: &Totals) -> String {
    if totals.week.tokens == 0 {
        return "Son 7 günde kayıtlı token yok.".into();
    }
    let of = |name: &str, sum: &Sum| {
        format!("{name}: {} token, {}", tokens(sum.tokens), price_words(sum))
    };
    let mut line = format!(
        "{} · {}",
        of("Bugün", &totals.today),
        of("7 gün", &totals.week)
    );
    if let Some(speed) = totals.speed {
        line = format!("{line} · son yanıtlar saniyede {speed:.0} token");
    }
    line
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use serde_json::json;

    use super::*;

    /// 2026-12-30T12:00:00Z.
    const NOON: u64 = 1_798_632_000;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-cost-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("p/s/subagents")).unwrap();
        dir
    }

    fn answer(id: &str, model: &str, time: &str, output: u64) -> String {
        json!({"type": "assistant", "timestamp": time, "requestId": id,
            "message": {"id": id, "model": model, "content": [{"type": "text", "text": "secret"}],
                "usage": {"input_tokens": 1000, "output_tokens": output}}})
        .to_string()
            + "\n"
    }

    fn put(path: &Path, text: &str) {
        let mut file = File::options()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn every_kind_of_token_has_its_own_price() {
        let usage = json!({"input_tokens": 1_000_000, "output_tokens": 1_000_000,
            "cache_read_input_tokens": 1_000_000, "cache_creation_input_tokens": 3_000_000,
            "cache_creation": {"ephemeral_1h_input_tokens": 1_000_000},
            "service_tier": "standard", "speed": "standard", "inference_geo": "global"});
        let of = |model: &str, usage: &Value| cost(model, usage).map(|c| (c * 1e6).round() / 1e6);
        assert_eq!(
            of("claude-opus-5-6", &usage),
            Some(4.0 + 20.0 + 0.2 + 10.0 + 8.0)
        );
        let with = |key: &str, value: Value| {
            let mut usage = usage.clone();
            usage[key] = value;
            usage
        };
        assert_eq!(
            of("claude-opus-5-6", &with("speed", json!("fast"))),
            Some(84.4)
        );
        assert_eq!(
            of("claude-opus-5-6", &with("inference_geo", json!("us"))),
            Some(46.42)
        );
        let searches = json!({"web_search_requests": 100});
        assert_eq!(
            of("claude-opus-5-6", &with("server_tool_use", searches)),
            Some(43.2)
        );
        // What the page does not tell is not guessed.
        assert_eq!(of("claude-sonnet-5-6", &with("speed", json!("fast"))), None);
        assert_eq!(
            of("claude-opus-5-6", &with("service_tier", json!("priority"))),
            None
        );
        for unknown in [
            "claude-opus-6",
            "claude-opus-5-6-mini",
            "gpt-5.5",
            "",
            "opus",
        ] {
            assert_eq!(of(unknown, &usage), None, "{unknown}");
        }
        let small = json!({"input_tokens": 100_000});
        let large = json!({"input_tokens": 100_000, "cache_read_input_tokens": 1});
        assert_eq!(of("claude-haiku-5-5", &small), Some(0.01));
        assert_eq!(of("claude-haiku-5-5", &large), Some(0.05));
    }

    #[test]
    fn a_models_id_is_known_with_and_without_its_date() {
        assert_eq!(short("claude-opus-4-5-20251101"), "opus-4-5");
        assert_eq!(short("claude-opus-4-6[1m]"), "opus-4-6");
        assert_eq!(short("claude-fable-5-2"), "fable-5-2");
        let mut names: Vec<_> = PRICES.iter().map(|p| p.model).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), PRICES.len());
        for p in PRICES {
            assert!((p.write - 1.25 * p.input).abs() < 1e-9, "{}", p.model);
            assert!((p.write_hour - 2.0 * p.input).abs() < 1e-9, "{}", p.model);
        }
    }

    #[test]
    fn an_answer_counts_once_by_its_last_line_wherever_it_is_copied() {
        let dir = dir("once");
        let part = answer("m1", "claude-sonnet-5-6", "2026-12-30T10:00:01.000Z", 1);
        let whole = answer("m1", "claude-sonnet-5-6", "2026-12-30T10:00:02.500Z", 1000);
        put(&dir.join("p/a.jsonl"), &(part + &whole + &whole));
        put(&dir.join("p/b.jsonl"), &whole);
        let sub = answer("m2", "claude-sonnet-5-6", "2026-12-28T10:00:00Z", 1000);
        put(&dir.join("p/s/subagents/c.jsonl"), &sub);
        let mut ledger = Ledger::default();
        assert!(!ledger.look(&dir, NOON));
        let totals = ledger.totals(NOON, 0);
        assert_eq!((totals.today.tokens, totals.week.tokens), (2000, 4000));
        assert!((totals.today.cost - 0.012).abs() < 1e-9);
        assert_eq!(totals.models.len(), 1);
    }

    #[test]
    fn a_file_is_read_on_and_a_half_written_line_waits() {
        let dir = dir("on");
        let path = dir.join("p/a.jsonl");
        put(
            &path,
            &answer("m1", "claude-opus-5-6", "2026-12-30T10:00:00Z", 1),
        );
        let next = answer("m2", "claude-opus-5-6", "2026-12-30T10:01:00Z", 1);
        put(&path, &next[..40]);
        let mut ledger = Ledger::default();
        ledger.look(&dir, NOON);
        assert_eq!(ledger.totals(NOON, 0).today.tokens, 1001);
        let read = ledger.files[&path].offset;
        put(&path, &next[40..]);
        ledger.look(&dir, NOON);
        assert_eq!(ledger.totals(NOON, 0).today.tokens, 2002);
        assert_eq!(ledger.files[&path].offset, read + next.len() as u64);
        // One that was written anew is read from its start.
        fs::write(&path, answer("m3", "x", "2026-12-30T10:02:00Z", 0)).unwrap();
        ledger.look(&dir, NOON);
        assert_eq!(ledger.totals(NOON, 0).today.unpriced, 1000);
    }

    #[test]
    fn odd_and_huge_lines_are_passed_over() {
        let dir = dir("odd");
        let path = dir.join("p/a.jsonl");
        put(&path, "not json\n\n[]\n{\"type\":\"assistant\"}\n");
        put(
            &path,
            &(json!({"type": "user", "text": "x".repeat(MAX_LINE)}).to_string() + "\n"),
        );
        put(
            &path,
            &answer("m0", "<synthetic>", "2026-12-30T10:00:00Z", 9),
        );
        put(
            &path,
            &answer("m1", "claude-opus-5-6", "2026-12-30T10:00:00Z", 1),
        );
        put(
            &path,
            &answer("old", "claude-opus-5-6", "2026-12-01T10:00:00Z", 1),
        );
        let mut ledger = Ledger::default();
        ledger.look(&dir, NOON);
        assert_eq!(ledger.answers.len(), 1);
        assert_eq!(ledger.totals(NOON, 0).week.tokens, 1001);
    }

    #[test]
    fn days_are_the_users_own() {
        let dir = dir("days");
        let late = answer("m1", "claude-opus-5-6", "2026-12-29T22:30:00Z", 1);
        put(&dir.join("p/a.jsonl"), &late);
        let mut ledger = Ledger::default();
        ledger.look(&dir, NOON);
        assert_eq!(ledger.totals(NOON, 0).today.tokens, 0);
        assert_eq!(ledger.totals(NOON, 3 * 3600).today.tokens, 1001);
        assert_eq!(ledger.totals(NOON + 7 * DAY, 0).week.tokens, 0);
    }

    #[test]
    fn the_speed_is_from_the_question_to_the_end() {
        let dir = dir("speed");
        let path = dir.join("p/a.jsonl");
        let user = json!({"type": "user", "timestamp": "2026-12-30T10:00:00.000Z"});
        put(&path, &format!("{user}\n"));
        put(&path, &answer("m1", "x", "2026-12-30T10:00:02.500Z", 100));
        let mut ledger = Ledger::default();
        ledger.look(&dir, NOON);
        let totals = ledger.totals(NOON, 0);
        assert_eq!(totals.speed, Some(40.0));
        assert_eq!(
            brief(&totals),
            "Bugün: 1,1 B token, fiyatı bilinmiyor · 7 gün: 1,1 B token, fiyatı bilinmiyor · \
             son yanıtlar saniyede 40 token"
        );
    }

    #[test]
    fn sums_are_told_in_short() {
        assert_eq!(
            [999, 1000, 12_345, 999_949].map(tokens),
            ["999", "1,0 B", "12,3 B", "999,9 B"]
        );
        assert_eq!(tokens(999_950), "1,00 M");
        let sum = Sum {
            tokens: 3000,
            cost: 1.255,
            unpriced: 1000,
        };
        assert!(price_words(&sum).ends_with("$ + fiyatı bilinmeyen 1,0 B token"));
    }
}
