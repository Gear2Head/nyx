//! TTML lyrics with a time for each word, as Apple Music and many lyric editors write them. Only a
//! file of the user's is read, but it may have come from anywhere: a document type, and with it
//! every entity of its own, is refused, and its size, parts and depth are bounded.

use std::time::Duration;

use roxmltree::{Document, Node, ParsingOptions};

use crate::{
    Line, Lyrics, MAX_BODY, Word, clean,
    lrc::{MAX_LINE_CHARS, MAX_LINES, MAX_TIME, estimate, plain},
};

const MAX_NODES: u32 = 50_000;
/// A line's words lie at most a few deep; more is no lyric.
const MAX_DEPTH: usize = 16;

/// The lines of a TTML file; `Ok(None)` when it has no words.
pub fn parse_ttml(body: &[u8]) -> Result<Option<Lyrics>, String> {
    if body.len() > MAX_BODY {
        return Err("Söz dosyası çok büyük".into());
    }
    let broken = || "Söz dosyası okunamadı".to_string();
    let text = std::str::from_utf8(body).map_err(|_| broken())?;
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_NODES,
        ..Default::default()
    };
    let text = text.trim_start_matches('\u{FEFF}');
    let document = Document::parse_with_options(text, options).map_err(|_| broken())?;
    let mut lines = Vec::new();
    let mut untimed = String::new();
    walk(document.root_element(), 0, &mut |p| {
        if lines.len() >= MAX_LINES {
            return Ok(());
        }
        let line = line(p)?;
        untimed.push_str(&line.text);
        untimed.push('\n');
        if let Some(at) = time_of(p).or_else(|| line.words.first().map(|word| word.at)) {
            lines.push(Line { at, ..line });
        }
        Ok(())
    })
    .map_err(|()| broken())?;
    if lines.iter().all(|line| line.text.is_empty()) {
        return Ok(plain(&untimed));
    }
    lines.sort_by_key(|line| line.at);
    estimate(&mut lines);
    Ok(Some(Lyrics {
        lines,
        synced: true,
    }))
}

/// Hands every `<p>` to `found`.
fn walk(
    node: Node,
    depth: usize,
    found: &mut impl FnMut(Node) -> Result<(), ()>,
) -> Result<(), ()> {
    if depth > MAX_DEPTH {
        return Err(());
    }
    if node.tag_name().name() == "p" {
        return found(node);
    }
    node.children()
        .filter(Node::is_element)
        .try_for_each(|child| walk(child, depth + 1, found))
}

/// The text of a `<p>` and its words, none when only the line has a time. The syllables of a word
/// follow each other without a space; it begins with its first.
fn line(p: Node) -> Result<Line, ()> {
    let mut letters = Vec::new();
    spell(p, None, 0, &mut letters)?;
    let mut words: Vec<Word> = Vec::new();
    let (mut timed, mut within) = (false, false);
    for (letter, at) in letters {
        if letter.is_whitespace() {
            within = false;
            continue;
        }
        if !within {
            // A word without a time begins with the one before it.
            let before = words.last().map(|word| word.at).or_else(|| time_of(p));
            timed |= at.is_some();
            words.push(Word {
                at: at.or(before).unwrap_or_default(),
                text: String::new(),
            });
            within = true;
        }
        if let Some(word) = words.last_mut() {
            word.text.push(letter);
        }
    }
    let text: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
    Ok(Line {
        at: Duration::ZERO,
        text: text.join(" "),
        words: if timed { words } else { Vec::new() },
    })
}

/// The letters below `node`, at most [`MAX_LINE_CHARS`], each with the time of the innermost span
/// that has one. A translation or a romanised form of the line is left out.
fn spell(
    node: Node,
    at: Option<Duration>,
    depth: usize,
    letters: &mut Vec<(char, Option<Duration>)>,
) -> Result<(), ()> {
    if depth > MAX_DEPTH {
        return Err(());
    }
    for child in node.children() {
        let room = MAX_LINE_CHARS.saturating_sub(letters.len());
        if let Some(text) = child.text().filter(|_| child.is_text()) {
            // An indented file has its line breaks between the spans.
            let text = clean(&text.replace(['\n', '\r'], " "));
            letters.extend(text.chars().take(room).map(|letter| (letter, at)));
        } else if child.tag_name().name() == "br" {
            letters.push((' ', at));
        } else if child.is_element() && !aside(child) {
            spell(child, time_of(child).or(at), depth + 1, letters)?;
        }
    }
    Ok(())
}

fn aside(span: Node) -> bool {
    span.attributes().any(|a| {
        a.name() == "role" && matches!(a.value(), "x-translation" | "x-roman" | "x-romanization")
    })
}

fn time_of(node: Node) -> Option<Duration> {
    time(node.attribute("begin")?)
}

/// `hh:mm:ss.fff`, `mm:ss.fff`, `ss.fff` or a count with its unit, `12.5s`, `500ms`, `2m`, `1h`.
fn time(text: &str) -> Option<Duration> {
    let text = text.trim();
    let number = |text: &str| {
        let plain = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit() || b == b'.');
        text.parse::<f64>().ok().filter(|_| plain)
    };
    let seconds = if let Some(count) = text.strip_suffix("ms") {
        number(count)? / 1000.0
    } else if let Some(count) = text.strip_suffix('s') {
        number(count)?
    } else if let Some(count) = text.strip_suffix('m') {
        number(count)? * 60.0
    } else if let Some(count) = text.strip_suffix('h') {
        number(count)? * 3600.0
    } else {
        let parts: Vec<&str> = text.split(':').collect();
        if parts.len() > 3 {
            return None;
        }
        parts
            .into_iter()
            .try_fold(0.0, |sum, part| Some(sum * 60.0 + number(part)?))?
    };
    (seconds <= MAX_TIME.as_secs_f64()).then(|| Duration::from_secs_f64(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn song(body: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?><tt xmlns=\"http://www.w3.org/ns/ttml\" \
             xmlns:ttm=\"http://www.w3.org/ns/ttml#metadata\"><head><metadata/></head>\
             <body><div>{body}</div></body></tt>"
        )
    }

    fn parse(body: &str) -> Option<Lyrics> {
        parse_ttml(song(body).as_bytes()).unwrap()
    }

    #[test]
    fn times() {
        for (text, wanted) in [
            ("1:02:03.5", 3_723_500),
            ("01:02.345", 62_345),
            ("9.25", 9250),
            ("12.5s", 12_500),
            ("500ms", 500),
            ("2m", 120_000),
        ] {
            assert_eq!(time(text), Some(ms(wanted)), "{text}");
        }
        for bad in [
            "", "-1", "+1s", "inf", "NaN", "1e3", "1:2:3:4", "7h", "1:", "10t",
        ] {
            assert_eq!(time(bad), None, "{bad}");
        }
    }

    #[test]
    fn words_have_their_own_times_and_syllables_are_joined() {
        let lyrics = parse(
            "<p begin=\"5\" end=\"6\">ikinci satır</p>\
             <p begin=\"1.0\" end=\"4\"><span begin=\"1.0\">Mer</span><span begin=\"1.4\">haba</span> \
             <span begin=\"2.0\">&amp; dünya</span>\
             <span ttm:role=\"x-bg\"> <span begin=\"3.0\">(hey)</span></span>\
             <span ttm:role=\"x-translation\">hello</span></p>",
        )
        .unwrap();
        assert!(lyrics.synced);
        let first = &lyrics.lines[0];
        assert_eq!(
            (first.at, first.text.as_str()),
            (ms(1000), "Merhaba & dünya (hey)")
        );
        let words: Vec<_> = first
            .words
            .iter()
            .map(|w| (w.at, w.text.as_str()))
            .collect();
        assert_eq!(
            words,
            [
                (ms(1000), "Merhaba"),
                (ms(2000), "&"),
                (ms(2000), "dünya"),
                (ms(3000), "(hey)")
            ]
        );
        // A line without times for its words has them spread as in LRC.
        assert_eq!(lyrics.lines[1].words.len(), 2);
        assert!(lyrics.lines[1].words[1].at > ms(5000));
    }

    #[test]
    fn without_times_the_words_are_plain() {
        let lyrics = parse("<p>bir</p><p>iki<br/>üç</p>").unwrap();
        assert!(!lyrics.synced);
        assert_eq!(lyrics.lines[1].text, "iki üç");
        assert_eq!(parse("<p begin=\"1\"> </p>"), None);
    }

    #[test]
    fn hostile_files_are_refused_or_cut() {
        let entity = "<!DOCTYPE tt [<!ENTITY x SYSTEM \"file:///c:/windows/win.ini\">]>\
                      <tt><p begin=\"1\">&x;</p></tt>";
        assert!(parse_ttml(entity.as_bytes()).is_err());
        assert!(parse_ttml(b"<!DOCTYPE tt><tt><p>a</p></tt>").is_err());
        assert!(parse_ttml(song("<p>&x;</p>").as_bytes()).is_err());
        assert!(parse_ttml(&vec![b' '; MAX_BODY + 1]).is_err());
        assert!(parse_ttml(b"\xff\xfe").is_err());
        assert!(parse_ttml(b"<tt>").is_err());
        for (open, close) in [("<div>", "</div>"), ("<span>", "</span>")] {
            let inner = format!("{}a{}", open.repeat(20_000), close.repeat(20_000));
            let deep = if open == "<div>" {
                inner
            } else {
                format!("<p begin=\"1\">{inner}</p>")
            };
            assert!(parse_ttml(song(&deep).as_bytes()).is_err());
        }
        assert!(parse_ttml(song(&"<br/>".repeat(MAX_NODES as usize)).as_bytes()).is_err());

        let long = parse(&format!("<p begin=\"1\">{}</p>", "x".repeat(5000))).unwrap();
        assert_eq!(long.lines[0].text.len(), MAX_LINE_CHARS);
        let many = parse(&"<p begin=\"1\">a</p>".repeat(5000)).unwrap();
        assert_eq!(many.lines.len(), MAX_LINES);
        assert_eq!(
            parse("<p begin=\"1\">a\u{202E}b</p>").unwrap().lines[0].text,
            "ab"
        );
    }
}
