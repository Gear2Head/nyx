//! What is left of each provider's quota, for the user to read: from the status line's windows
//! ([`crate::sessions::Quota`]) and from what the CLIs' own usage commands print. Kept over a
//! restart with the time it was heard; a window that has started over is dropped, never shown.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::{
    sessions::{self, Quota, Sessions, Window},
    setup::Link,
};

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
pub const FIVE_HOURS: u64 = 5 * HOUR;
pub const SEVEN_DAYS: u64 = 7 * DAY;
/// The most limits kept beyond Claude's two windows, and the longest name of one, in characters.
const MAX_MORE: usize = 8;
const MAX_NAME: usize = 32;
/// How deep a usage command's JSON is searched.
const MAX_DEPTH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Claude,
    Agy,
}

impl Provider {
    pub const ALL: [Self; 2] = [Self::Claude, Self::Agy];

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Agy => "Agy",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Agy => "agy",
        }
    }
}

/// How asking a CLI for its quota went, the last time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Asked {
    #[default]
    Never,
    Asking,
    /// The CLI is not installed.
    Missing,
    /// It answered without a quota.
    Nothing,
    Told,
    Failed(String),
}

/// A limit other than Claude's two windows.
#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    pub provider: Provider,
    pub name: String,
    pub window: Window,
    pub heard: u64,
}

/// What a usage command told.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Told {
    pub quota: Quota,
    /// Names and windows of the limits that are neither of the two.
    pub more: Vec<(String, Window)>,
}

/// Seconds since 1970, 0 when the clock stands before it.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Whether `window` of `length` seconds, heard of at `heard`, still runs. One without a reset
/// time is believed no longer than it can last, and no window resets further off than that.
pub(crate) fn runs(window: Window, heard: u64, length: u64, now: u64) -> bool {
    if window.resets_at == 0 {
        now < heard.saturating_add(length)
    } else {
        now < window.resets_at && window.resets_at <= now.saturating_add(length + DAY)
    }
}

/// `text` without anything that could disguise it, and not too long.
fn clean(text: &str) -> String {
    let plain: String = text.chars().filter(|c| !crate::hook::hidden(*c)).collect();
    let words: Vec<&str> = plain.split_whitespace().collect();
    words.join(" ").chars().take(MAX_NAME).collect()
}

/// Days since 1970-01-01, after Howard Hinnant's `days_from_civil`.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let (era, of_era) = (y.div_euclid(400), y.rem_euclid(400));
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// The Unix seconds of an ISO 8601 time such as `2026-12-29T18:00:00.123Z` or `…+03:00`.
fn epoch(text: &str) -> Option<u64> {
    let (date, time) = text.split_once(['T', ' '])?;
    let part = |text: &str| -> Option<i64> {
        text.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| text.parse().ok())?
    };
    let mut date = date.split('-').map(part);
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let zone_at = time.find(['Z', 'z', '+', '-'])?;
    let (clock, zone) = time.split_at(zone_at);
    let mut clock = clock.split('.').next()?.split(':').map(part);
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    let ahead = if zone.eq_ignore_ascii_case("z") {
        0
    } else {
        let (hours, minutes) = zone.get(1..)?.split_once(':')?;
        let ahead = part(hours)? * 60 + part(minutes)?;
        if zone.starts_with('-') { -ahead } else { ahead }
    };
    let fits = (1970..=9999).contains(&year)
        && (1..=12).contains(&month)
        && (1..=31).contains(&day)
        && hour < 24
        && minute < 60
        && second <= 60
        && ahead.abs() < 24 * 60;
    let seconds = days(year, month, day) * 86_400 + hour * 3600 + (minute - ahead) * 60 + second;
    fits.then(|| u64::try_from(seconds).ok())?
}

/// [`epoch`] in milliseconds.
pub(crate) fn millis(text: &str) -> Option<u64> {
    let seconds = epoch(text)?;
    let part = text.split_once('.').map_or("", |(_, part)| part);
    let digits = part.bytes().take_while(u8::is_ascii_digit).chain([b'0'; 3]);
    let part = digits.take(3).fold(0, |n, d| n * 10 + u64::from(d - b'0'));
    Some(seconds * 1000 + part)
}

/// A reset time as a CLI writes it: absent, or a time that must be readable.
fn reset(value: Option<&Value>) -> Option<u64> {
    match value {
        None | Some(Value::Null) => Some(0),
        Some(value) => epoch(value.as_str()?),
    }
}

/// The quota in the stream-json output of `claude -p "/usage"`: the documented `usage_report` of
/// the message that delivers it. `None` when it holds none, as without a claude.ai plan.
pub fn claude(output: &str) -> Option<Told> {
    let report = output.lines().find_map(|line| {
        let line: Value = serde_json::from_str(line).ok()?;
        (line["type"] == "assistant").then(|| line.get("usage_report").cloned())?
    })?;
    let mut told = Told::default();
    for row in report["rate_limits"]["limits"].as_array()? {
        let Some(used) = percent(row["percent"].as_f64()) else {
            continue;
        };
        let Some(resets_at) = reset(row.get("resets_at")) else {
            continue;
        };
        let window = Window { used, resets_at };
        let kind = row["kind"].as_str().unwrap_or_default();
        match kind {
            "session" => told.quota.five_hour = Some(window),
            "weekly_all" => told.quota.seven_day = Some(window),
            _ => {
                let scope = &row["scope"];
                let of = ["model", "surface"]
                    .iter()
                    .find_map(|of| scope[*of]["display_name"].as_str());
                let name = clean(of.unwrap_or(kind));
                let name = if row["group"] == "weekly" {
                    format!("7 gün, {name}")
                } else {
                    name
                };
                told.more.push((name, window));
            }
        }
    }
    told.more.truncate(MAX_MORE);
    (told != Told::default()).then_some(told)
}

fn percent(used: Option<f64>) -> Option<f64> {
    used.filter(|u| u.is_finite() && *u >= 0.0)
        .map(|u| u.min(100.0))
}

/// The quota in the JSON of `agy -p "/usage"`. Only the names of its fields are documented, not
/// how they lie in it, so every object with a `remaining_fraction` counts, wherever it stands.
pub fn agy(output: &str, now: u64) -> Option<Told> {
    let output: Value = serde_json::from_str(output.trim()).ok()?;
    let mut told = Told::default();
    buckets(&output, "", now, 0, &mut told.more);
    (!told.more.is_empty()).then_some(told)
}

fn buckets(value: &Value, key: &str, now: u64, depth: usize, out: &mut Vec<(String, Window)>) {
    if depth > MAX_DEPTH || out.len() >= MAX_MORE {
        return;
    }
    match value {
        Value::Array(all) => {
            for one in all {
                buckets(one, key, now, depth + 1, out);
            }
        }
        Value::Object(object) => {
            let left = object.get("remaining_fraction").and_then(Value::as_f64);
            let left = left.filter(|left| (0.0..=1.0).contains(left));
            if let Some(left) = left {
                let soon = object.get("reset_in_seconds").and_then(Value::as_u64);
                let resets_at = match object.get("reset_time") {
                    None | Some(Value::Null) => Some(soon.map_or(0, |s| now.saturating_add(s))),
                    time => reset(time),
                };
                let id = ["bucket_id", "id", "display_name", "name"]
                    .iter()
                    .find_map(|name| object.get(*name)?.as_str())
                    .unwrap_or(key);
                if let Some(resets_at) = resets_at
                    && object.get("disabled") != Some(&Value::Bool(true))
                {
                    let used = (1.0 - left) * 100.0;
                    out.push((bucket_name(id), Window { used, resets_at }));
                }
                return;
            }
            for (key, one) in object {
                buckets(one, key, now, depth + 1, out);
            }
        }
        _ => {}
    }
}

/// "gemini-5h" as "5 saat, gemini"; any other name as it is.
fn bucket_name(id: &str) -> String {
    let id = clean(id);
    for (end, window) in [("-5h", "5 saat"), ("-weekly", "7 gün")] {
        if let Some(of) = id.strip_suffix(end) {
            return format!("{window}, {of}");
        }
    }
    if id.is_empty() { "kota".into() } else { id }
}

/// At these shares used, in percent, the user is told.
const WARN_AT: [u8; 3] = [90, 80, 70];

/// A window the user was told of: it starts over at `resets_at`, and `level` was told.
#[derive(Clone, Debug, PartialEq)]
pub struct Warned {
    name: String,
    resets_at: u64,
    level: u8,
}

impl Sessions {
    /// The window that newly passed one of [`WARN_AT`], by its name, and which; the most used
    /// when several did. Each share is told once until its window starts over.
    pub fn warning(&mut self) -> Option<(String, u8)> {
        let name = |provider: Provider, of: &str| format!("{} · {of}", provider.name());
        let two = [(FIVE, self.quota.five_hour), (SEVEN, self.quota.seven_day)];
        let two = two
            .into_iter()
            .filter_map(|(of, window)| Some((name(Provider::Claude, of), window?)));
        let more = self
            .more
            .iter()
            .map(|l| (name(l.provider, &l.name), l.window));
        let all: Vec<(String, Window)> = two.chain(more).collect();
        self.warned
            .retain(|w| all.iter().any(|(name, _)| *name == w.name));
        let mut news: Option<(String, u8)> = None;
        for (name, window) in all {
            let level = WARN_AT.into_iter().find(|at| window.used >= f64::from(*at));
            let told = self.warned.iter().position(|w| w.name == name);
            let before = told.map_or(0, |at| {
                let old = &self.warned[at];
                let same = old.resets_at.abs_diff(window.resets_at) <= sessions::SAME_RESET;
                if same { old.level } else { 0 }
            });
            let level = level.unwrap_or(0).max(before);
            let now = Warned {
                name: name.clone(),
                resets_at: window.resets_at,
                level,
            };
            match told {
                Some(at) => self.warned[at] = now,
                None => self.warned.push(now),
            }
            if level > before && news.as_ref().is_none_or(|(_, most)| level > *most) {
                news = Some((name, level));
            }
        }
        news
    }

    /// Takes in what `provider`'s usage command told; it stands for all known of it before.
    pub fn told(&mut self, provider: Provider, told: Told, now: u64) {
        if provider == Provider::Claude {
            self.quota = told.quota;
            self.heard = [now; 2];
        }
        self.more.retain(|limit| limit.provider != provider);
        self.more
            .extend(told.more.into_iter().map(|(name, window)| Limit {
                provider,
                name,
                window,
                heard: now,
            }));
        self.drop_over(now);
    }

    /// Drops every window that has started over.
    pub fn drop_over(&mut self, now: u64) {
        let [five, seven] = self.heard;
        let running = |window: Option<Window>, heard, length| {
            window.filter(|window| runs(*window, heard, length, now))
        };
        self.quota.five_hour = running(self.quota.five_hour, five, FIVE_HOURS);
        self.quota.seven_day = running(self.quota.seven_day, seven, SEVEN_DAYS);
        self.more
            .retain(|limit| runs(limit.window, limit.heard, SEVEN_DAYS, now));
    }

    /// The known quotas as `quota.json` keeps them.
    pub fn saved(&self) -> String {
        let row = |provider: Provider, name: &str, window: Window, heard: u64| {
            json!({"provider": provider.key(), "name": name, "used": window.used,
                "resets_at": window.resets_at, "heard": heard})
        };
        let two = [
            (FIVE, self.quota.five_hour, self.heard[0]),
            (SEVEN, self.quota.seven_day, self.heard[1]),
        ];
        let two = two
            .into_iter()
            .filter_map(|(name, window, heard)| Some(row(Provider::Claude, name, window?, heard)));
        let more = self
            .more
            .iter()
            .map(|l| row(l.provider, &l.name, l.window, l.heard));
        json!({"limits": two.chain(more).collect::<Vec<_>>()}).to_string()
    }

    /// Takes back what [`Self::saved`] wrote, as far as it still holds; a row that makes no
    /// sense is left out. Fails when `text` is no such file.
    pub fn restore(&mut self, text: &str, now: u64) -> Result<(), String> {
        let file: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let rows = file["limits"].as_array().ok_or("no limits in it")?;
        let mut more = Vec::new();
        for row in rows {
            let provider = Provider::ALL
                .into_iter()
                .find(|p| row["provider"] == p.key());
            let (Some(provider), Some(name), Some(used), Some(resets_at), Some(heard)) = (
                provider,
                row["name"].as_str(),
                percent(row["used"].as_f64()),
                row["resets_at"].as_u64(),
                row["heard"].as_u64().filter(|&heard| heard <= now),
            ) else {
                continue;
            };
            let window = Window { used, resets_at };
            match (provider, name) {
                (Provider::Claude, FIVE) => {
                    self.quota.five_hour = Some(window);
                    self.heard[0] = heard;
                }
                (Provider::Claude, SEVEN) => {
                    self.quota.seven_day = Some(window);
                    self.heard[1] = heard;
                }
                _ if more.len() < 2 * MAX_MORE => more.push(Limit {
                    provider,
                    name: clean(name),
                    window,
                    heard,
                }),
                _ => {}
            }
        }
        self.more = more;
        self.drop_over(now);
        // What was known before Nyx closed was told then.
        self.warning();
        Ok(())
    }

    /// Notes how asking `provider` went.
    pub fn note(&mut self, provider: Provider, asked: Asked) {
        self.asked[provider as usize] = asked;
    }
}

const FIVE: &str = "5 saat";
const SEVEN: &str = "7 gün";

/// One limit as shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: String,
    /// "%77 kaldı"
    pub left: String,
    /// When it starts over, and how old this is.
    pub detail: String,
    /// The part that is left, from 0 to 1.
    pub share: f32,
    /// As [`sessions::quota_tier`].
    pub tier: i32,
}

/// What is known of one provider: its limits, and in words what they do not tell.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub name: &'static str,
    pub state: String,
    pub rows: Vec<Row>,
}

/// "%77 kaldı" of a window used to `used` percent; never more than there is.
pub fn left(used: f64) -> String {
    let left = (100.0 - used).clamp(0.0, 100.0);
    if left > 0.0 && left < 1.0 {
        return "<%1 kaldı".into();
    }
    // The sum of two such numbers may fall just short of a whole one.
    format!("%{:.0} kaldı", (left + 1e-6).floor())
}

/// "2 sa 14 dk sonra yenilenir"
pub fn resets(resets_at: u64, now: u64) -> String {
    if resets_at <= now {
        return "yenilenme zamanı bilinmiyor".into();
    }
    format!("{} sonra yenilenir", sessions::reset_text(resets_at, now))
}

/// "3 dk önce"
pub fn ago(heard: u64, now: u64) -> String {
    match now.saturating_sub(heard) / 60 {
        0 => "az önce".into(),
        minutes @ 1..=59 => format!("{minutes} dk önce"),
        minutes @ 60..=1439 => format!("{} sa önce", minutes / 60),
        minutes => format!("{} gün önce", minutes / 1440),
    }
}

fn row(name: &str, window: Window, heard: u64, now: u64) -> Row {
    Row {
        name: name.to_owned(),
        left: left(window.used),
        detail: format!("{} · {}", resets(window.resets_at, now), ago(heard, now)),
        share: ((100.0 - window.used) / 100.0) as f32,
        tier: sessions::quota_tier(Some(window.used)),
    }
}

/// Every provider with what is left, or why nothing is known. `known` holds no window that has
/// started over, see [`Sessions::drop_over`].
pub fn cards(known: &Sessions, link: Link, now: u64) -> Vec<Card> {
    Provider::ALL
        .map(|provider| {
            let mut rows = Vec::new();
            if provider == Provider::Claude {
                let windows = [
                    (FIVE, known.quota.five_hour, known.heard[0]),
                    (SEVEN, known.quota.seven_day, known.heard[1]),
                ];
                rows.extend(
                    windows
                        .into_iter()
                        .filter_map(|(name, window, heard)| Some(row(name, window?, heard, now))),
                );
            }
            let more = known.more.iter().filter(|l| l.provider == provider);
            rows.extend(more.map(|l| row(&l.name, l.window, l.heard, now)));
            Card {
                name: provider.name(),
                state: state(
                    provider,
                    &known.asked[provider as usize],
                    link,
                    !rows.is_empty(),
                ),
                rows,
            }
        })
        .into()
}

/// What to know beside the limits; `told` says whether there are any.
fn state(provider: Provider, asked: &Asked, link: Link, told: bool) -> String {
    let asked = match asked {
        Asked::Asking => return "Kalan kota soruluyor…".into(),
        Asked::Failed(why) => format!("Sorulamadı: {why}."),
        Asked::Missing if !told => "Kurulu değil.".into(),
        Asked::Nothing if provider == Provider::Agy => "Kota için bilgi vermiyor.".into(),
        Asked::Nothing if !told => {
            "Kota bildirmedi (giriş yok, API anahtarı ya da eski sürüm).".into()
        }
        _ => String::new(),
    };
    let link = match (provider, link) {
        (Provider::Agy, _) => "",
        (_, Link::Off) if told => "Nyx'e bağlı değil; yalnızca sorulunca yenilenir.",
        (_, Link::Off) => {
            "Claude Code Nyx'e bağlı değil; bağlarsan kota çalışırken kendiliğinden gelir."
        }
        (_, Link::Unreadable) => "Claude Code'un ayar dosyası okunamadı.",
        (_, Link::NoStatus) if !told => {
            "Bağlı, ama durum satırın bir komut olmadığı için kota gelmiyor."
        }
        (_, Link::On) if !told => {
            "Bağlı, henüz veri gelmedi. İlk yanıttan sonra gelir; API anahtarıyla gelmez."
        }
        _ => "",
    };
    match (asked.is_empty(), link.is_empty()) {
        (false, false) => format!("{asked} {link}"),
        (true, true) if !told => "Henüz sorulmadı.".into(),
        _ => asked + link,
    }
}

/// The provider's tightest limit in one line, for where there is no room for more.
pub fn brief(card: &Card) -> String {
    let least = card.rows.iter().min_by(|a, b| a.share.total_cmp(&b.share));
    match least {
        Some(row) => format!("{}: {} ({})", card.name, row.left, row.name),
        None if card.state.starts_with("Kota için") => format!("{} bilgi vermiyor", card.name),
        None => format!("{}: {}", card.name, card.state),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    fn window(used: f64, resets_at: u64) -> Window {
        Window { used, resets_at }
    }

    fn known() -> Sessions {
        let mut s = Sessions::default();
        let told = Told {
            quota: Quota {
                five_hour: Some(window(23.4, NOW + 8040)),
                seven_day: Some(window(64.0, NOW + 3 * DAY)),
            },
            more: vec![("7 gün, Opus".into(), window(99.5, NOW + 3 * DAY))],
        };
        s.told(Provider::Claude, told, NOW);
        s
    }

    #[test]
    fn a_share_is_told_once_until_its_window_starts_over() {
        let mut s = Sessions::default();
        let mut hear = |used, resets_at| {
            s.quota.five_hour = Some(window(used, resets_at));
            s.warning().map(|(_, level)| level)
        };
        assert_eq!(hear(69.9, NOW), None);
        assert_eq!(hear(70.0, NOW), Some(70));
        assert_eq!(
            hear(75.0, NOW + 1),
            None,
            "a moved second is the same window"
        );
        assert_eq!(hear(95.0, NOW), Some(90), "one word for two shares passed");
        assert_eq!(hear(85.0, NOW), None);
        assert_eq!(hear(91.0, NOW), None);
        assert_eq!(hear(10.0, NOW + 5 * 3600), None);
        assert_eq!(hear(80.0, NOW + 5 * 3600), Some(80));
    }

    #[test]
    fn what_was_told_before_nyx_closed_is_not_told_again() {
        let mut old = known();
        let (name, level) = old.warning().expect("one is at 99.5 %");
        assert_eq!((name.as_str(), level), ("Claude · 7 gün, Opus", 90));
        let mut s = Sessions::default();
        s.restore(&old.saved(), NOW).unwrap();
        assert_eq!(s.warning(), None);
    }

    #[test]
    fn milliseconds_are_read_too() {
        assert_eq!(millis("1970-01-01T00:00:01.5Z"), Some(1500));
        assert_eq!(millis("1970-01-01T00:00:01.987654+00:00"), Some(1987));
        assert_eq!(millis("1970-01-01T00:00:01Z"), Some(1000));
    }

    #[test]
    fn times_are_read_in_any_zone() {
        assert_eq!(epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch("2024-02-29T12:00:00.987654Z"), Some(1_709_208_000));
        assert_eq!(
            epoch("2024-02-29T15:00:00+03:00"),
            epoch("2024-02-29T12:00:00Z")
        );
        assert_eq!(
            epoch("2024-02-28T23:30:00-05:30"),
            epoch("2024-02-29T05:00:00Z")
        );
        for bad in [
            "",
            "yarın",
            "2024-02-29",
            "2024-13-01T00:00:00Z",
            "2024-02-29T25:00:00Z",
            "2024-02-29T12:00:00",
            "2024-02-29T12:00:00+0é:00",
            "99999999999999999999-01-01T00:00:00Z",
        ] {
            assert_eq!(epoch(bad), None, "{bad}");
        }
    }

    #[test]
    fn claude_s_usage_report_is_read_and_any_other_output_is_none() {
        let line = |limits: Value| {
            let report = json!({"session": {}, "rate_limits": {"limits": limits}});
            let init = json!({"type": "system", "subtype": "init"});
            let told = json!({"type": "assistant", "message": {}, "usage_report": report});
            format!("{init}\n{told}\n{{\"type\":\"result\"}}\n")
        };
        let told = claude(&line(json!([
            {"kind": "session", "group": "session", "percent": 23, "resets_at": "2027-01-15T10:00:00Z",
                "severity": "normal", "is_active": true},
            {"kind": "weekly_all", "group": "weekly", "percent": 120.0, "resets_at": null},
            {"kind": "weekly_scoped", "group": "weekly", "percent": 5, "resets_at": null,
                "scope": {"model": {"display_name": "Op\u{202e}us"}}},
            {"kind": "weekly_scoped", "group": "weekly", "percent": -5, "resets_at": null},
            {"kind": "weekly_scoped", "group": "weekly", "percent": 5, "resets_at": "yarın"},
        ])))
        .unwrap();
        assert_eq!(told.quota.five_hour, Some(window(23.0, 1_800_007_200)));
        assert_eq!(told.quota.seven_day, Some(window(100.0, 0)));
        assert_eq!(told.more, [("7 gün, Opus".to_owned(), window(5.0, 0))]);
        for nothing in [
            line(json!([])),
            line(Value::Null),
            r#"{"type":"assistant","message":{},"usage_report":{"rate_limits":null}}"#.into(),
            // Without a plan, or from an older version.
            r#"{"type":"assistant","message":{"content":[]}}"#.into(),
            "Unknown command".into(),
            String::new(),
        ] {
            assert_eq!(claude(&nothing), None, "{nothing}");
        }
    }

    #[test]
    fn agy_s_limits_are_found_wherever_they_stand() {
        let list = json!({"groups": [{"name": "Gemini", "buckets": [
            {"bucket_id": "gemini-5h", "remaining_fraction": 0.8, "reset_time": "2027-01-15T10:00:00Z"},
            {"bucket_id": "gemini-weekly", "remaining_fraction": 0.5, "reset_in_seconds": 600},
            // No data is not nothing left.
            {"bucket_id": "3p-5h"},
            {"bucket_id": "old-5h", "remaining_fraction": 1.0, "disabled": true},
            {"bucket_id": "bad-5h", "remaining_fraction": 80},
        ]}]});
        let told = agy(&list.to_string(), NOW).unwrap().more;
        assert_eq!(told[0].0, "5 saat, gemini");
        assert!((told[0].1.used - 20.0).abs() < 1e-9);
        assert_eq!(told[0].1.resets_at, 1_800_007_200);
        assert_eq!(
            (told[1].0.as_str(), told[1].1.resets_at),
            ("7 gün, gemini", NOW + 600)
        );
        assert_eq!(told.len(), 2);
        let map = json!({"quota": {"gemini-weekly": {"remaining_fraction": 0.25}}});
        assert_eq!(
            agy(&map.to_string(), NOW).unwrap().more,
            [("7 gün, gemini".to_owned(), window(75.0, 0))]
        );
        for nothing in [
            "",
            "{}",
            "[]",
            "quota info unavailable",
            r#"{"a":{"remaining_fraction":null}}"#,
        ] {
            assert_eq!(agy(nothing, NOW), None, "{nothing}");
        }
        let deep = "[".repeat(100) + r#"{"remaining_fraction":0.5}"# + &"]".repeat(100);
        assert_eq!(agy(&deep, NOW), None);
    }

    #[test]
    fn what_is_left_is_told_and_never_what_is_used() {
        let cards = cards(&known(), Link::On, NOW + 180);
        let claude = &cards[0];
        assert_eq!((claude.name, claude.state.as_str()), ("Claude", ""));
        assert_eq!(claude.rows[0].left, "%76 kaldı");
        assert_eq!(
            claude.rows[0].detail,
            "2 sa 11 dk sonra yenilenir · 3 dk önce"
        );
        assert_eq!(
            (claude.rows[1].left.as_str(), claude.rows[1].tier),
            ("%36 kaldı", 1)
        );
        assert!((claude.rows[1].share - 0.36).abs() < 1e-6);
        assert_eq!(claude.rows[2].left, "<%1 kaldı");
        assert_eq!(brief(claude), "Claude: <%1 kaldı (7 gün, Opus)");
        assert_eq!(
            [0.0, 100.0, 77.0, 0.4, f64::from(100.0f32 - 70.1)].map(left),
            [
                "%100 kaldı",
                "%0 kaldı",
                "%23 kaldı",
                "%99 kaldı",
                "%70 kaldı"
            ]
        );
        assert_eq!(resets(0, NOW), "yenilenme zamanı bilinmiyor");
        assert_eq!(
            [0, 59, 60, 7200, 200_000].map(|s| ago(NOW - s, NOW)),
            ["az önce", "az önce", "1 dk önce", "2 sa önce", "2 gün önce"]
        );
        // The clock was set back.
        assert_eq!(ago(NOW + 500, NOW), "az önce");
    }

    #[test]
    fn without_a_quota_the_reason_is_told() {
        let mut s = Sessions::default();
        let state = |s: &Sessions, link| {
            let cards = cards(s, link, NOW);
            assert!(cards.iter().all(|c| c.rows.is_empty()));
            [cards[0].state.clone(), cards[1].state.clone()]
        };
        assert!(state(&s, Link::Off)[0].contains("bağlı değil"));
        assert!(state(&s, Link::On)[0].contains("henüz veri gelmedi"));
        assert!(state(&s, Link::NoStatus)[0].contains("durum satırın"));
        assert!(state(&s, Link::Unreadable)[0].contains("okunamadı"));
        assert_eq!(state(&s, Link::Off)[1], "Henüz sorulmadı.");
        s.note(Provider::Agy, Asked::Nothing);
        s.note(Provider::Claude, Asked::Asking);
        let [claude, agy] = state(&s, Link::Off);
        assert_eq!(claude, "Kalan kota soruluyor…");
        assert!(agy.contains("bilgi vermiyor"));
        assert_eq!(brief(&cards(&s, Link::Off, NOW)[1]), "Agy bilgi vermiyor");
        s.note(Provider::Claude, Asked::Failed("zaman aşımı".into()));
        s.note(Provider::Agy, Asked::Missing);
        let [claude, agy] = state(&s, Link::Off);
        assert!(claude.starts_with("Sorulamadı: zaman aşımı. ") && claude.contains("bağlı değil"));
        assert_eq!(agy, "Kurulu değil.");
        // What was heard before stays on show, and that it is not renewed is told.
        let mut s = known();
        s.note(Provider::Claude, Asked::Failed("zaman aşımı".into()));
        let claude = cards(&s, Link::Off, NOW).remove(0);
        assert_eq!(claude.rows.len(), 3);
        assert!(claude.state.contains("zaman aşımı") && claude.state.contains("bağlı değil"));
    }

    #[test]
    fn the_quota_outlives_a_restart_until_it_starts_over() {
        let s = known();
        let mut again = Sessions::default();
        again.restore(&s.saved(), NOW + 60).unwrap();
        assert_eq!(
            (&again.quota, &again.more, again.heard),
            (&s.quota, &s.more, [NOW; 2])
        );
        let mut later = Sessions::default();
        later.restore(&s.saved(), NOW + 8040).unwrap();
        assert_eq!(later.quota.five_hour, None);
        assert!(later.quota.seven_day.is_some() && later.more.len() == 1);
        later.drop_over(NOW + 3 * DAY);
        assert_eq!((later.quota, later.more.len()), (Quota::default(), 0));
    }

    #[test]
    fn a_window_without_a_reset_time_is_not_believed_for_ever() {
        let mut s = Sessions::default();
        let quota = Quota {
            five_hour: Some(window(10.0, 0)),
            seven_day: Some(window(10.0, 0)),
        };
        s.told(
            Provider::Claude,
            Told {
                quota,
                more: Vec::new(),
            },
            NOW,
        );
        s.drop_over(NOW + FIVE_HOURS - 1);
        assert!(s.quota.five_hour.is_some());
        s.drop_over(NOW + FIVE_HOURS);
        assert!(s.quota.five_hour.is_none() && s.quota.seven_day.is_some());
    }

    #[test]
    fn a_spoilt_file_gives_no_nonsense() {
        let mut s = Sessions::default();
        for bad in ["", "{", "{}", "[]", r#"{"limits":3}"#] {
            assert!(s.restore(bad, NOW).is_err(), "{bad}");
        }
        let row = |used: Value, resets_at: Value, heard: Value| json!({"provider": "claude", "name": "5 saat", "used": used, "resets_at": resets_at, "heard": heard});
        for bad in [
            row(json!("5"), json!(NOW + 60), json!(NOW)),
            row(json!(-5), json!(NOW + 60), json!(NOW)),
            row(json!(5), json!(-1), json!(NOW)),
            // Heard in the future, and a reset no five hours can have.
            row(json!(5), json!(NOW + 60), json!(NOW + 60)),
            row(json!(5), json!(NOW + 30 * DAY), json!(NOW)),
            json!({"provider": "başka", "name": "5 saat", "used": 5, "resets_at": 0, "heard": NOW}),
            json!(3),
        ] {
            s.restore(&json!({"limits": [bad]}).to_string(), NOW)
                .unwrap();
            assert_eq!((s.quota, s.more.len()), (Quota::default(), 0), "{bad}");
        }
    }

    #[test]
    fn a_new_answer_stands_for_the_provider_s_old_one_only() {
        let mut s = known();
        let agy = Told {
            more: vec![("5 saat, gemini".into(), window(20.0, 0))],
            ..Told::default()
        };
        s.told(Provider::Agy, agy, NOW);
        assert_eq!(s.more.len(), 2);
        s.told(Provider::Claude, Told::default(), NOW);
        assert_eq!(s.quota, Quota::default());
        assert!(s.more.len() == 1 && s.more[0].provider == Provider::Agy);
    }
}
