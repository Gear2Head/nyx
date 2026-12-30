//! LRCLIB lyrics: request building, response parsing, LRC timing and romanisation; and TTML files.
//! No I/O happens here; the caller sends the HTTPS GET to [`HOST`].

mod lrc;
mod romanise;
mod short;
mod ttml;

use std::fmt::Write;
use std::time::Duration;

use serde::Deserialize;

pub use romanise::romanise;
pub use short::short_title;
pub use ttml::parse_ttml;

pub const HOST: &str = "lrclib.net";
/// The caller should stop reading a response past this size.
pub const MAX_BODY: usize = 512 * 1024;

const MAX_QUERY_CHARS: usize = 200;
const MAX_HITS: usize = 50;
const TOLERANCE_SECS: f64 = 3.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lyrics {
    /// Ordered by time when `synced`; otherwise every `at` is zero.
    pub lines: Vec<Line>,
    pub synced: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub at: Duration,
    pub text: String,
    pub words: Vec<Word>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    pub at: Duration,
    pub text: String,
}

impl Lyrics {
    /// The current line and how many of its words have started.
    pub fn at(&self, position: Duration) -> Option<(usize, usize)> {
        if !self.synced {
            return None;
        }
        let line = self
            .lines
            .partition_point(|l| l.at <= position)
            .checked_sub(1)?;
        let words = self.lines[line].words.iter();
        Some((line, words.filter(|w| w.at <= position).count()))
    }
}

/// Path and query of the search request. Only the artist and title leave the
/// machine; the track length is matched locally and therefore not sent.
pub fn request_path(artist: &str, title: &str, _length: Option<Duration>) -> Option<String> {
    let field = |s: &str| {
        let s: String = clean(s).trim().chars().take(MAX_QUERY_CHARS).collect();
        let s = s.trim_end();
        (!s.is_empty()).then(|| encode(s))
    };
    Some(format!(
        "/api/search?track_name={}&artist_name={}",
        field(title)?,
        field(artist)?
    ))
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Drops control characters and the invisible ones that can reorder or hide text.
fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|&c| {
            !c.is_control()
                && !matches!(c, '\u{061C}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}')
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hit {
    duration: Option<f64>,
    instrumental: Option<bool>,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

/// Picks the best search result. `Ok(None)` means there are no usable lyrics.
pub fn parse_search(body: &[u8], length: Option<Duration>) -> Result<Option<Lyrics>, String> {
    if body.len() > MAX_BODY {
        return Err("Şarkı sözü yanıtı çok büyük".into());
    }
    let items: Vec<serde_json::Value> =
        serde_json::from_slice(body).map_err(|_| "Şarkı sözü yanıtı okunamadı".to_string())?;

    // Items are decoded one by one so that a malformed one does not hide the rest.
    let hits = items
        .into_iter()
        .take(MAX_HITS)
        .filter_map(|v| serde_json::from_value::<Hit>(v).ok());

    let mut found: Vec<(bool, f64, Lyrics)> = Vec::new();
    let mut instrumental: Option<f64> = None;
    for (index, hit) in hits.enumerate() {
        let off = match (length, hit.duration) {
            (Some(want), Some(got)) => (got - want.as_secs_f64()).abs(),
            // An unknown duration is acceptable but ranks behind a confirmed one.
            (Some(_), None) => TOLERANCE_SECS,
            (None, _) => 0.0,
        };
        if !off.is_finite() || off > TOLERANCE_SECS {
            continue;
        }
        if hit.instrumental == Some(true) {
            // Without a length, only the top result can speak for the track.
            if length.is_none() && index == 0 {
                return Ok(None);
            }
            instrumental = Some(instrumental.map_or(off, |o| o.min(off)));
            continue;
        }
        let synced = hit.synced_lyrics.as_deref().and_then(lrc::synced);
        if let Some(lyrics) = synced.or_else(|| hit.plain_lyrics.as_deref().and_then(lrc::plain)) {
            found.push((!lyrics.synced, off, lyrics));
        }
    }

    // A strictly closer instrumental match means this track has no vocals.
    if length.is_some()
        && instrumental.is_some_and(|i| found.iter().all(|&(_, off, _)| i + 0.5 < off))
    {
        return Ok(None);
    }
    Ok(found
        .into_iter()
        .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)))
        .map(|(_, _, lyrics)| lyrics))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: u64) -> Option<Duration> {
        Some(Duration::from_secs(s))
    }

    fn parse(json: &str, length: Option<Duration>) -> Option<Lyrics> {
        parse_search(json.as_bytes(), length).unwrap()
    }

    #[test]
    fn path_is_encoded_and_trimmed() {
        assert_eq!(
            request_path(" Barış Manço ", "a&b=c?#", None).unwrap(),
            "/api/search?track_name=a%26b%3Dc%3F%23&artist_name=Bar%C4%B1%C5%9F%20Man%C3%A7o"
        );
    }

    #[test]
    fn path_needs_both_fields_and_is_capped() {
        assert_eq!(request_path("", "x", None), None);
        assert_eq!(request_path("x", " \u{202E}\n ", None), None);
        let path = request_path(&"a".repeat(5000), "t", None).unwrap();
        assert!(path.len() < 300);
    }

    #[test]
    fn prefers_synced_then_closest_duration() {
        let json = r#"[
            {"duration":100,"plainLyrics":"plain"},
            {"duration":102,"syncedLyrics":"[00:01.00]far"},
            {"duration":101,"syncedLyrics":"[00:01.00]near"},
            {"duration":200,"syncedLyrics":"[00:01.00]other song"}
        ]"#;
        let lyrics = parse(json, secs(100)).unwrap();
        assert!(lyrics.synced);
        assert_eq!(lyrics.lines[0].text, "near");
    }

    #[test]
    fn falls_back_to_plain() {
        let json = r#"[{"syncedLyrics":"no stamps","plainLyrics":"one\ntwo\n"}]"#;
        let lyrics = parse(json, None).unwrap();
        assert!(!lyrics.synced);
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.at(Duration::from_secs(5)), None);
    }

    #[test]
    fn duration_mismatch_and_instrumental_give_none() {
        let far = r#"[{"duration":200,"plainLyrics":"x"}]"#;
        assert_eq!(parse(far, secs(100)), None);
        let top = r#"[{"instrumental":true},{"plainLyrics":"x"}]"#;
        assert_eq!(parse(top, None), None);
        let closer = r#"[{"duration":102,"plainLyrics":"x"},{"duration":100,"instrumental":true}]"#;
        assert_eq!(parse(closer, secs(100)), None);
        let tie = r#"[{"duration":100,"instrumental":true},{"duration":100,"plainLyrics":"x"}]"#;
        assert!(parse(tie, secs(100)).is_some());
    }

    #[test]
    fn bad_items_are_skipped_and_bad_bodies_rejected() {
        let json = r#"[1,{"duration":"x"},{"plainLyrics":"ok"}]"#;
        assert!(parse(json, None).is_some());
        assert_eq!(parse("[]", None), None);
        assert!(parse_search(b"{}", None).is_err());
        assert!(parse_search(b"[{\"duration\":1e999}]", None).is_err());
        assert!(parse_search(&vec![b' '; MAX_BODY + 1], None).is_err());
    }
}
