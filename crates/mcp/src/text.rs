//! Text from a server, made fit for a prompt, a log or the screen.

/// Whether `c` is invisible or turns the text's direction: it could hide words. The planner's
/// own list, which is private to it.
fn hidden(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}' | '\u{e0000}'..='\u{e0fff}')
}

/// `text` on one line without control or hidden characters, at most `max` characters with "…"
/// marking a cut.
pub(crate) fn clean(text: &str, max: usize) -> String {
    let line: String = text
        .chars()
        .filter(|c| !hidden(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let mut short: String = line.chars().take(max.saturating_sub(1)).collect();
    short.push('…');
    short
}

/// `json` with every hidden character written as its escape, so what the user approves is what
/// is sent. The line breaks of the layout stay.
pub(crate) fn visible(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        let odd = hidden(c) || matches!(c, '\u{2028}' | '\u{2029}');
        if odd || (c.is_control() && c != '\n') {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_one_plain_line_within_its_cap() {
        assert_eq!(
            clean("a\u{202e}b\u{200b}\u{1b}[2J\r\nc\u{2028}d", 100),
            "ab [2J c d"
        );
        assert_eq!(clean("Şarkı – Ünlü 🎵", 100), "Şarkı – Ünlü 🎵");
        assert_eq!(clean("abcdef", 4), "abc…");
        assert_eq!(clean(" \n\u{200b}", 4), "");
    }

    #[test]
    fn hidden_characters_show_as_escapes_that_read_back_the_same() {
        let value = serde_json::json!({"a": "x\u{202e}y\u{e0041}\u{7f}\u{85}\u{2028}ş"});
        let shown = visible(&serde_json::to_string_pretty(&value).unwrap());
        assert!(shown.contains(r"x\u202ey\udb40\udc41\u007f\u0085\u2028ş"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&shown).unwrap(),
            value
        );
    }
}
