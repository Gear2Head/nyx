//! Cuts a reply that arrives piece by piece into whole sentences fit to be read aloud.

use nyx_intent::fold;

/// A sentence that runs longer is cut at a comma or a space, in characters.
const MAX_SENTENCE: usize = 220;
/// Abbreviations, folded and without their dot. A sentence that really ends with one, as with "vs.",
/// is only read together with the next.
const TITLES: &[&str] = &[
    "alb", "apt", "ars", "as", "av", "bkz", "blv", "bnb", "cad", "cev", "cm", "dk", "doc", "dr",
    "dt", "ecz", "ed", "fak", "gen", "gor", "gr", "haz", "hz", "jr", "kd", "kg", "km", "ltd",
    "mah", "mr", "mrs", "muh", "no", "ogr", "op", "ord", "org", "orn", "ort", "prof", "sf", "sn",
    "sok", "st", "sti", "tegm", "tel", "tl", "univ", "uz", "vb", "vd", "vet", "vs", "yrd", "yy",
    "yzb",
];
const QUOTES: &[char] = &['"', '\'', '”', '’', ')'];

/// Holds at most one unfinished sentence.
#[derive(Default)]
pub(crate) struct Sentences {
    pending: String,
    /// The model goes round in circles; what follows is worth nothing.
    stuck: bool,
}

impl Sentences {
    /// The sentences `text` completes. Marks, emoji and other scripts are dropped on the way.
    pub(crate) fn push(&mut self, text: &str) -> Vec<String> {
        let mut out = Vec::new();
        for c in text.chars() {
            if self.stuck {
                break;
            }
            if c == '\n' {
                out.extend(self.take());
            } else if c.is_whitespace() {
                if !self.pending.is_empty() && !self.pending.ends_with(' ') {
                    self.pending.push(' ');
                    if self.pending[..self.pending.len() - 1]
                        .trim_end_matches(QUOTES)
                        .ends_with(['!', '?'])
                    {
                        out.extend(self.take());
                    } else if circles(&self.pending) {
                        self.stuck = true;
                        self.pending.clear();
                    }
                }
            } else if spoken(c) {
                if ends(&self.pending, c) {
                    out.extend(self.take());
                }
                self.pending.push(c);
                if self.pending.chars().count() > MAX_SENTENCE {
                    out.extend(self.cut());
                }
            }
        }
        out
    }

    pub(crate) fn stuck(&self) -> bool {
        self.stuck
    }

    /// What is left when the reply ends. `whole` is false when a limit cut it; then only a part up
    /// to a comma stands, and only if `needed`.
    pub(crate) fn rest(&mut self, whole: bool, needed: bool) -> Option<String> {
        let ended = self
            .pending
            .trim_end()
            .trim_end_matches(QUOTES)
            .ends_with(['.', '!', '?', '…']);
        if !whole && !ended {
            let comma = self.pending.rfind(", ").filter(|_| needed);
            self.pending.truncate(comma.unwrap_or(0));
            if comma.is_some() {
                self.pending.push('.');
            }
        }
        self.take()
    }

    fn take(&mut self) -> Option<String> {
        let text = std::mem::take(&mut self.pending);
        let mut text = text.trim();
        // A list's dash goes, the minus of "-5 derece" stays.
        while let Some(rest) = ["- ", "– ", " ", ",", "."]
            .iter()
            .find_map(|start| text.strip_prefix(start))
        {
            text = rest;
        }
        text.contains(char::is_alphanumeric)
            .then(|| text.to_owned())
    }

    /// The part of an endless sentence up to its last comma or space.
    fn cut(&mut self) -> Option<String> {
        let at = self
            .pending
            .rfind(", ")
            .map(|at| at + 1)
            .or_else(|| self.pending.rfind(' '))
            .unwrap_or(self.pending.len());
        let rest = self.pending.split_off(at);
        let part = self.take();
        rest.trim_start().clone_into(&mut self.pending);
        part
    }
}

/// Turkish and its neighbours' letters, digits and the marks a voice understands.
fn spoken(c: char) -> bool {
    (c.is_alphanumeric() && c < '\u{250}') || ".,!?…;:'’\"”“%+/()-–°₺€$".contains(c)
}

/// Whether the sentence in `pending` is over now that `next` follows it.
pub(crate) fn ends(pending: &str, next: char) -> bool {
    let Some(text) = pending.strip_suffix(' ') else {
        return false;
    };
    let text = text.trim_end_matches(QUOTES);
    if text.ends_with(['!', '?']) {
        return true;
    }
    if next.is_lowercase() {
        return false;
    }
    if text.ends_with('…') || text.ends_with("..") {
        return true;
    }
    let Some(text) = text.strip_suffix('.') else {
        return false;
    };
    let word = text.rsplit([' ', '(', '"', '“']).next().unwrap_or(text);
    // "M. Kemal", "M.Ö. 300".
    let initials = word.split('.').all(|part| part.chars().count() == 1)
        && word.chars().any(char::is_alphabetic);
    // "2. Dünya Savaşı"; a sentence that really ends so is only read together with the next.
    let ordinal = word.len() <= 2 && word.bytes().all(|b| b.is_ascii_digit());
    !(initials || ordinal || TITLES.contains(&fold(word).as_str()))
}

/// Whether the text ends in the same few words again and again. "Ha ha ha" is still fine.
fn circles(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    (1..=8).any(|size| {
        let times = if size == 1 { 5 } else { 3 };
        words.len() >= size * times && {
            let tail = &words[words.len() - size * times..];
            tail.chunks(size).all(|chunk| chunk == &tail[..size])
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str, step: usize) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        let mut sentences = Sentences::default();
        let mut out = Vec::new();
        for piece in chars.chunks(step) {
            out.extend(sentences.push(&piece.iter().collect::<String>()));
        }
        out.extend(sentences.rest(true, false));
        out
    }

    #[test]
    fn sentences_end_where_a_reader_would_end_them() {
        for (text, expected) in [
            (
                "Aferin! Hak ettin. Şimdi dinlen",
                vec!["Aferin!", "Hak ettin.", "Şimdi dinlen"],
            ),
            (
                "Yaklaşık 3.5 kilo eder. Az değil.",
                vec!["Yaklaşık 3.5 kilo eder.", "Az değil."],
            ),
            (
                "Saat 18.30'da başlıyor. Geç kalma.",
                vec!["Saat 18.30'da başlıyor.", "Geç kalma."],
            ),
            (
                "Buluşma saat 18.30. Geç kalma.",
                vec!["Buluşma saat 18.30.", "Geç kalma."],
            ),
            (
                "Dr. Selim ve Prof. Ayşe geldi. Güzel.",
                vec!["Dr. Selim ve Prof. Ayşe geldi.", "Güzel."],
            ),
            (
                "Kalem, defter vb. şeyler al. Yeter.",
                vec!["Kalem, defter vb. şeyler al.", "Yeter."],
            ),
            (
                "M. Kemal ve M.Ö. 300 bir arada.",
                vec!["M. Kemal ve M.Ö. 300 bir arada."],
            ),
            (
                "2. Dünya Savaşı uzun sürdü.",
                vec!["2. Dünya Savaşı uzun sürdü."],
            ),
            (
                "Osmanlı 15. yüzyılda büyüdü. Sonra durdu.",
                vec!["Osmanlı 15. yüzyılda büyüdü.", "Sonra durdu."],
            ),
            (
                "Yarışta 3. Ali oldu (2. Murat değil). 1990. yılında bitti.",
                vec![
                    "Yarışta 3. Ali oldu (2. Murat değil).",
                    "1990. yılında bitti.",
                ],
            ),
            (
                "Yıl 1990. Sonra taşındı.",
                vec!["Yıl 1990.", "Sonra taşındı."],
            ),
            (
                "Şey… bilemedim. Hmm... Belki.",
                vec!["Şey… bilemedim.", "Hmm...", "Belki."],
            ),
            (
                "\"Olmaz!\" Dedi ki \"gel.\" Sonra gitti.",
                vec!["\"Olmaz!\"", "Dedi ki \"gel.\"", "Sonra gitti."],
            ),
            (
                "Dışarısı -5 derece. -5 derece olsun.",
                vec!["Dışarısı -5 derece.", "-5 derece olsun."],
            ),
            ("- -3 olur. – Tamam.", vec!["-3 olur.", "Tamam."]),
            (
                "Kalem, silgi vs. Ali'de. Atatürk Cad. No. 5'te.",
                vec!["Kalem, silgi vs. Ali'de.", "Atatürk Cad. No. 5'te."],
            ),
            (
                "XX. yy. Sonu gibi, Öğr. Gör. Ece anlattı. Güzel.",
                vec!["XX. yy. Sonu gibi, Öğr. Gör. Ece anlattı.", "Güzel."],
            ),
            ("Gerçekten mi?! Vay.", vec!["Gerçekten mi?!", "Vay."]),
            (
                "- **Kahve** 😀 al\n- Çay `iç`\n\n",
                vec!["Kahve al", "Çay iç"],
            ),
            ("你好 Merhaba. ... ", vec!["Merhaba."]),
            ("", vec![]),
            ("... !!! ", vec![]),
        ] {
            for step in [1, 2, 5, 1000] {
                assert_eq!(split(text, step), expected, "{text} {step}");
            }
        }
    }

    #[test]
    fn a_reply_in_circles_or_without_an_end_is_cut() {
        let mut sentences = Sentences::default();
        let text = "Mavi çünkü ".to_owned() + &"ışığı etkileyip, güneşi görüp ".repeat(50);
        assert!(sentences.push(&text).is_empty());
        assert!(sentences.stuck());
        assert_eq!(sentences.rest(true, true), None);
        assert_eq!(split("Ha ha ha, güzeldi.", 3), ["Ha ha ha, güzeldi."]);

        let endless: String = (0..400).map(|n| format!("söz{n} ")).collect();
        let cut = split(&endless, 7);
        assert!(cut.len() > 5 && cut.iter().all(|s| s.chars().count() <= MAX_SENTENCE + 1));
        let solid = split(&"a".repeat(5000), 64);
        assert!(solid.iter().all(|s| s.len() <= MAX_SENTENCE + 1));
    }

    #[test]
    fn a_limit_leaves_no_half_word() {
        for (needed, expected) in [(true, Some("Önce uyu.")), (false, None)] {
            let mut sentences = Sentences::default();
            sentences.push("Önce uyu, sonra da kal");
            assert_eq!(sentences.rest(false, needed).as_deref(), expected);
        }
        let mut sentences = Sentences::default();
        sentences.push("Yaklaşık 3,5 kilo eder ve");
        assert_eq!(sentences.rest(false, true), None);
        sentences.push("Az değil, yaklaşık 3,5 kilo eder ve");
        assert_eq!(sentences.rest(false, true).as_deref(), Some("Az değil."));
        sentences.push("Bitti.");
        assert_eq!(sentences.rest(false, false).as_deref(), Some("Bitti."));
    }
}
