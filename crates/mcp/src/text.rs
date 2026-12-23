//! Text from a server, made fit for a prompt, a log or the screen.

use nyx_agent::hidden;

/// `text` on one line without control or hidden characters.
pub(crate) fn line(text: &str) -> String {
    let line: String = text
        .chars()
        .filter(|c| !hidden(*c))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// [`line`] of `text`, at most `max` characters with "…" marking a cut.
pub(crate) fn clean(text: &str, max: usize) -> String {
    let line = line(text);
    if line.chars().count() <= max {
        return line;
    }
    let mut short: String = line.chars().take(max.saturating_sub(1)).collect();
    short.push('…');
    short
}

/// Whether `c` looks like nothing but itself to a reader of Turkish: a hidden character, a blank
/// or a letter of another script, such as the Cyrillic "а", does not.
fn plain(c: char) -> bool {
    matches!(c, ' '..='~' | '\u{a1}'..='\u{ac}' | '\u{ae}'..='\u{17f}'
        | '–' | '—' | '‘' | '’' | '“' | '”' | '•' | '…' | '€' | '₺'
        | '\u{2600}'..='\u{27bf}' | '\u{1f300}'..='\u{1faff}')
}

/// `json` with every character that is not [`plain`] written as its escape, so what the user
/// approves is what is sent. The line breaks of the layout stay.
pub(crate) fn visible(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if !plain(c) && c != '\n' {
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
        // Blanks and letters that pass for others.
        assert_eq!(
            visible("b\u{430}nka\u{3164}\u{2800}\u{115f}\u{a0}\u{ff41}x"),
            r"b\u0430nka\u3164\u2800\u115f\u00a0\uff41x"
        );
        assert_eq!(visible("Çığ “öşü” – 5 ₺ 🎵"), "Çığ “öşü” – 5 ₺ 🎵");
    }
}
