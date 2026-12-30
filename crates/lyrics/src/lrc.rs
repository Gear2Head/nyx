use std::time::Duration;

use crate::{Line, Lyrics, Word, clean};

pub(crate) const MAX_LINES: usize = 1000;
pub(crate) const MAX_LINE_CHARS: usize = 300;
/// Cap before word tags are removed, so it must leave room for them.
const MAX_RAW_CHARS: usize = 2000;
pub(crate) const MAX_TIME: Duration = Duration::from_secs(6 * 60 * 60);
/// Longest time an estimate spreads words over, so a line before a break does not crawl.
const MAX_SPREAD: Duration = Duration::from_secs(8);
const MAX_OFFSET_MS: i64 = 10 * 60 * 1000;

pub(crate) fn plain(text: &str) -> Option<Lyrics> {
    let lines: Vec<Line> = text
        .lines()
        .take(MAX_LINES)
        .map(|l| Line {
            at: Duration::ZERO,
            text: cap(clean(l).trim()),
            words: Vec::new(),
        })
        .collect();
    lines.iter().any(|l| !l.text.is_empty()).then_some(Lyrics {
        lines,
        synced: false,
    })
}

pub(crate) fn synced(text: &str) -> Option<Lyrics> {
    let mut lines = Vec::new();
    let mut offset = 0i64;
    for raw in text.lines() {
        let mut rest = raw.trim_start();
        let mut stamps = Vec::new();
        while let Some((tag, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            if let Some(at) = timestamp(tag) {
                stamps.push(at);
            } else if let Some(value) = tag.strip_prefix("offset:") {
                offset = value
                    .trim()
                    .parse::<i64>()
                    .unwrap_or(0)
                    .clamp(-MAX_OFFSET_MS, MAX_OFFSET_MS);
            } else if !is_metadata(tag) {
                break;
            }
            rest = after.trim_start();
        }
        let Some(&first) = stamps.first() else {
            continue;
        };
        let body: String = clean(rest).chars().take(MAX_RAW_CHARS).collect();
        let (text, words) = split_words(&body, first);
        for at in stamps.into_iter().take(MAX_LINES - lines.len()) {
            // Word tags are absolute for the first stamp; repeats keep the same spacing.
            let words = words
                .iter()
                .map(|w| Word {
                    at: (w.at + at).saturating_sub(first),
                    text: w.text.clone(),
                })
                .collect();
            lines.push(Line {
                at,
                text: text.clone(),
                words,
            });
        }
        if lines.len() >= MAX_LINES {
            break;
        }
    }
    if lines.iter().all(|l| l.text.is_empty()) {
        return None;
    }
    lines.sort_by_key(|l| l.at);

    // A positive offset makes the lyrics appear sooner.
    let shift = Duration::from_millis(offset.unsigned_abs());
    let apply = |at: &mut Duration| {
        *at = if offset > 0 {
            at.saturating_sub(shift)
        } else {
            *at + shift
        };
    };
    for line in &mut lines {
        apply(&mut line.at);
        line.words.iter_mut().for_each(|w| apply(&mut w.at));
    }
    estimate(&mut lines);
    Some(Lyrics {
        lines,
        synced: true,
    })
}

fn cap(s: &str) -> String {
    s.chars().take(MAX_LINE_CHARS).collect()
}

/// `[ar:..]`, `[ti:..]` and friends, as opposed to bracketed words like `[Chorus]`.
fn is_metadata(tag: &str) -> bool {
    tag.split_once(':').is_some_and(|(k, _)| {
        !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphabetic() || b == b'#')
    })
}

/// `mm:ss`, `mm:ss.x` up to `mm:ss.xxx`.
fn timestamp(s: &str) -> Option<Duration> {
    let digits = |s: &str, max: usize| {
        let ok = (1..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| s.parse::<u64>().ok()).flatten()
    };
    let (min, sec) = s.split_once(':')?;
    let (sec, fraction) = match sec.split_once(['.', ':']) {
        Some((sec, f)) => (sec, Some(f)),
        None => (sec, None),
    };
    let millis = match fraction {
        Some(f) => digits(f, 3)? * 10u64.pow(3 - f.len() as u32),
        None => 0,
    };
    let sec = digits(sec, 2).filter(|&s| s < 60)?;
    let at = Duration::from_millis((digits(min, 3)? * 60 + sec) * 1000 + millis);
    (at <= MAX_TIME).then_some(at)
}

/// Separates enhanced LRC `<mm:ss.xx>` tags from the text. No tags, no words.
fn split_words(body: &str, line_at: Duration) -> (String, Vec<Word>) {
    let mut segments = vec![(line_at, String::new())];
    let mut tagged = false;
    let mut rest = body;
    while let Some(c) = rest.chars().next() {
        let tag = rest
            .strip_prefix('<')
            .and_then(|r| r.split_once('>'))
            .and_then(|(tag, after)| Some((timestamp(tag)?, after)));
        if let Some((at, after)) = tag {
            tagged = true;
            segments.push((at, String::new()));
            rest = after;
        } else {
            if let Some(last) = segments.last_mut() {
                last.1.push(c);
            }
            rest = &rest[c.len_utf8()..];
        }
    }

    let joined: String = segments.iter().map(|s| s.1.as_str()).collect();
    let text = cap(&joined.split_whitespace().collect::<Vec<_>>().join(" "));
    let mut words = Vec::new();
    if tagged {
        let mut room = MAX_LINE_CHARS;
        for (at, segment) in segments {
            let word: String = segment.trim().chars().take(room).collect();
            if !word.is_empty() {
                room -= word.chars().count();
                words.push(Word { at, text: word });
            }
        }
    }
    (text, words)
}

/// Spreads untagged lines' words over the time to the next line, by character count.
pub(crate) fn estimate(lines: &mut [Line]) {
    let mut next: Option<Duration> = None;
    let mut following: Option<Duration> = None;
    for line in lines.iter_mut().rev() {
        // Lines sharing a stamp also share the next later one.
        if following.is_some_and(|f| f > line.at) {
            next = following;
        }
        following = Some(line.at);
        if !line.words.is_empty() {
            continue;
        }
        let span = next.map_or(MAX_SPREAD, |n| (n - line.at).min(MAX_SPREAD));
        let total: usize = line
            .text
            .split_whitespace()
            .map(|w| w.chars().count())
            .sum();
        let mut before = 0;
        line.words = line
            .text
            .split_whitespace()
            .map(|w| {
                let at = line.at + span.mul_f64(before as f64 / total as f64);
                before += w.chars().count();
                Word { at, text: w.into() }
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn times(line: &Line) -> Vec<Duration> {
        line.words.iter().map(|w| w.at).collect()
    }

    #[test]
    fn stamps() {
        assert_eq!(timestamp("01:02.5"), Some(ms(62_500)));
        assert_eq!(timestamp("01:02.34"), Some(ms(62_340)));
        assert_eq!(timestamp("01:02.345"), Some(ms(62_345)));
        assert_eq!(timestamp("01:02"), Some(ms(62_000)));
        for bad in [
            "1:60",
            "-1:00",
            "+1:00",
            "aa:bb",
            "00:01.2345",
            "999:00",
            "99999999999:00",
            "inf:00",
        ] {
            assert_eq!(timestamp(bad), None, "{bad}");
        }
    }

    #[test]
    fn repeated_stamps_are_sorted_and_metadata_ignored() {
        let l = synced("[ar:X]\n[00:10.00][00:02.00]again\n[00:05.00][Chorus] hi\nnoise").unwrap();
        let got: Vec<_> = l.lines.iter().map(|l| (l.at, l.text.as_str())).collect();
        assert_eq!(
            got,
            [
                (ms(2000), "again"),
                (ms(5000), "[Chorus] hi"),
                (ms(10_000), "again")
            ]
        );
    }

    #[test]
    fn offset_shifts_lines_and_words() {
        let l = synced("[offset:+500]\n[00:01.00]<00:01.20>a").unwrap();
        assert_eq!((l.lines[0].at, l.lines[0].words[0].at), (ms(500), ms(700)));
        let l = synced("[offset:-500]\n[00:01.00]a").unwrap();
        assert_eq!(l.lines[0].at, ms(1500));
        let l = synced("[offset:99999999999]\n[00:01.00]a").unwrap();
        assert_eq!(l.lines[0].at, Duration::ZERO);
    }

    #[test]
    fn word_tags() {
        let l =
            synced("[00:01.00][00:11.00]<00:01.00> Hel<00:01.50>lo <00:02.00>there <3 <00:03.00>")
                .unwrap();
        assert_eq!(l.lines[0].text, "Hello there <3");
        let words: Vec<_> = l.lines[0].words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(words, ["Hel", "lo", "there <3"]);
        assert_eq!(times(&l.lines[1]), [ms(11_000), ms(11_500), ms(12_000)]);
    }

    #[test]
    fn estimates_by_character_count_and_caps_long_gaps() {
        let l = synced("[00:00.00]a bbb\n[00:04.00]cc dd\n[01:00.00]e f").unwrap();
        assert_eq!(times(&l.lines[0]), [ms(0), ms(1000)]);
        assert_eq!(times(&l.lines[1]), [ms(4000), ms(8000)]);
        assert_eq!(times(&l.lines[2]), [ms(60_000), ms(64_000)]);
    }

    #[test]
    fn lines_sharing_a_stamp_share_the_span() {
        let l = synced("[00:00.00]a b\n[00:00.00]c d\n[00:02.00]e").unwrap();
        assert_eq!(times(&l.lines[0]), [ms(0), ms(1000)]);
        assert_eq!(times(&l.lines[1]), [ms(0), ms(1000)]);
    }

    #[test]
    fn position_lookup() {
        let l = synced("[00:01.00]a b\n[00:03.00]\n[00:05.00]c").unwrap();
        assert_eq!(l.at(ms(999)), None);
        assert_eq!(l.at(ms(1000)), Some((0, 1)));
        assert_eq!(l.at(ms(2000)), Some((0, 2)));
        assert_eq!(l.at(ms(3000)), Some((1, 0)));
        assert_eq!(l.at(ms(99_000)), Some((2, 1)));
    }

    #[test]
    fn hostile_input_is_cleaned_and_capped() {
        let l = synced("[00:01.00]a\u{202E}b\u{0007}\tc\u{2066}").unwrap();
        assert_eq!(l.lines[0].text, "ab c");
        let long = format!("[00:01.00]{}", "x".repeat(10_000));
        let l = synced(&long).unwrap();
        assert_eq!(l.lines[0].text.len(), MAX_LINE_CHARS);
        let many = "[00:01.00]".repeat(5000) + "x";
        assert_eq!(synced(&many).unwrap().lines.len(), MAX_LINES);
        assert_eq!(plain(&"x\n".repeat(5000)).unwrap().lines.len(), MAX_LINES);
        assert_eq!(synced("[00:01.00]"), None);
        assert_eq!(plain("\n \n"), None);
    }
}
