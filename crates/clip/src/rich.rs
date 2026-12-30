//! A copied text with its formatting. The HTML comes with a header that also names the page it was
//! copied from; only the document itself is kept, and a new header is made for the paste.

/// Longer HTML or RTF is not kept; the plain text still is.
pub const MAX_RICH: usize = 128 * 1024;

const START: &str = "<!--StartFragment-->";
const END: &str = "<!--EndFragment-->";

/// One copy: its text, and the same with formatting where the program gave it.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Copy {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<Html>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtf: Option<String>,
    /// When it was copied, in seconds since 1970.
    #[serde(default)]
    pub at: u64,
}

impl Copy {
    pub fn rich(&self) -> bool {
        self.html.is_some() || self.rtf.is_some()
    }

    /// How many bytes it takes.
    pub fn size(&self) -> usize {
        let html = self.html.as_ref().map_or(0, |h| h.text.len());
        self.text.len() + html + self.rtf.as_ref().map_or(0, String::len)
    }
}

impl From<&str> for Copy {
    fn from(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            ..Self::default()
        }
    }
}

/// An HTML document and where in it the copied part begins and ends.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Html {
    pub text: String,
    from: usize,
    to: usize,
}

impl Html {
    /// Reads the clipboard's "HTML Format"; `None` when its header does not fit what follows.
    pub fn read(raw: &[u8]) -> Option<Self> {
        let head = &raw[..raw.len().min(1024)];
        let place = |name: &str| {
            let at = head
                .windows(name.len())
                .position(|part| part == name.as_bytes())?;
            let digits = &head[at + name.len()..];
            let len = digits.iter().take_while(|b| b.is_ascii_digit()).count();
            std::str::from_utf8(&digits[..len])
                .ok()?
                .parse::<usize>()
                .ok()
        };
        let (from, to) = (place("StartFragment:")?, place("EndFragment:")?);
        // Without a document around it both are -1.
        let whole = place("StartHTML:").zip(place("EndHTML:"));
        let (start, end) = whole
            .filter(|&(start, end)| start <= from && to <= end)
            .unwrap_or((from, to));
        let text = std::str::from_utf8(raw.get(start..end)?).ok()?.to_owned();
        let (from, to) = (from.checked_sub(start)?, to.checked_sub(start)?);
        text.get(from..to)
            .is_some_and(|part| !part.is_empty())
            .then_some(Self { text, from, to })
    }

    /// As the clipboard's "HTML Format", which Windows wants closed by a zero.
    pub fn write(&self) -> Vec<u8> {
        // One read from a file may not fit any more.
        let (before, part, after) = match (
            self.text.get(..self.from),
            self.text.get(self.from..self.to),
            self.text.get(self.to..),
        ) {
            (Some(before), Some(part), Some(after)) => (before, part, after),
            _ => ("", self.text.as_str(), ""),
        };
        let (open, close) = if before.ends_with(START) {
            ("", "")
        } else {
            (START, END)
        };
        let head = |start: usize, from: usize, to: usize, end: usize| {
            format!(
                "Version:0.9\r\nStartHTML:{start:010}\r\nEndHTML:{end:010}\r\n\
                 StartFragment:{from:010}\r\nEndFragment:{to:010}\r\n"
            )
        };
        let start = head(0, 0, 0, 0).len();
        let from = start + before.len() + open.len();
        let to = from + part.len();
        let end = to + close.len() + after.len();
        let mut out = head(start, from, to, end);
        for piece in [before, open, part, close, after, "\0"] {
            out.push_str(piece);
        }
        out.into_bytes()
    }
}

/// The clipboard's "Rich Text Format"; `None` when it is none.
pub fn rtf(mut raw: Vec<u8>) -> Option<String> {
    let len = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    raw.truncate(len);
    String::from_utf8(raw)
        .ok()
        .filter(|text| text.starts_with("{\\rtf"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a browser writes for `part`, copied from a page with a private address.
    fn browser(part: &str) -> Vec<u8> {
        let before = "<html><body>\r\n<!--StartFragment-->";
        let after = "<!--EndFragment-->\r\n</body></html>";
        let url = "SourceURL:https://example.com/gizli?oturum=1\r\n";
        let head = |a, b, c, d| {
            format!(
                "Version:0.9\r\nStartHTML:{a:010}\r\nEndHTML:{b:010}\r\nStartFragment:{c:010}\r\n\
                 EndFragment:{d:010}\r\n{url}"
            )
        };
        let start = head(0, 0, 0, 0).len();
        let from = start + before.len();
        let to = from + part.len();
        let mut raw = head(start, to + after.len(), from, to);
        raw.push_str(&(before.to_owned() + part + after));
        raw.into_bytes()
    }

    #[test]
    fn html_goes_round_without_the_address_of_its_page() {
        let html = Html::read(&browser("<b>ğüş</b> 1")).unwrap();
        assert!(!html.text.contains("gizli"));
        let again = html.write();
        assert_eq!(again.last(), Some(&0));
        let back = Html::read(&again).unwrap();
        assert_eq!(back, html);
        assert_eq!(&back.text[back.from..back.to], "<b>ğüş</b> 1");
    }

    #[test]
    fn html_without_a_document_gets_its_marks() {
        let part = "<i>a</i>";
        let head = |c: usize, d: usize| {
            format!(
                "Version:0.9\r\nStartHTML:-1\r\nEndHTML:-1\r\nStartFragment:{c:04}\r\nEndFragment:{d:04}\r\n"
            )
        };
        let from = head(0, 0).len();
        let raw = head(from, from + part.len()) + part;
        let html = Html::read(raw.as_bytes()).unwrap();
        assert_eq!(html.text, part);
        let text = String::from_utf8(html.write()).unwrap();
        assert!(text.contains("<!--StartFragment--><i>a</i><!--EndFragment-->"));
    }

    #[test]
    fn a_header_that_lies_is_refused() {
        let head = |a: &str, b: &str| format!("StartFragment:{a}\r\nEndFragment:{b}\r\nğğğ");
        for raw in [
            String::new(),
            "<b>a</b>".into(),
            head("0", "99999"),
            head("20", "10"),
            head("99999999999999999999999", "5"),
            head("35", "37"),
            head("5", "5"),
        ] {
            assert_eq!(Html::read(raw.as_bytes()), None, "{raw:?}");
        }
        // A spoilt one from the disk still pastes as what it is.
        let odd = Html {
            text: "ğ".into(),
            from: 1,
            to: 9,
        };
        assert!(String::from_utf8(odd.write()).unwrap().contains("ğ"));
    }

    #[test]
    fn only_rtf_passes_for_rtf() {
        assert_eq!(
            rtf(b"{\\rtf1 a}\0\0x".to_vec()).as_deref(),
            Some("{\\rtf1 a}")
        );
        assert_eq!(rtf(b"merhaba".to_vec()), None);
        assert_eq!(rtf(b"{\\rtf1 \xFF}".to_vec()), None);
    }
}
