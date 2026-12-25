//! Tells a sentence that is clearly unfinished, so the listen waits for the rest of it instead of
//! ending at a pause: it ends on a word that needs a next one ("ışığı kapat ve"), or on a number
//! whose unit is still to come ("sesi 20").

use crate::fold;

/// Words no Turkish order ends on.
const OPEN: &[&str] = &[
    "ve", "veya", "yada", "ama", "fakat", "cunku", "icin", "ile", "hem", "yuzde",
];
const NUMBERS: &[&str] = &[
    "bir", "iki", "uc", "dort", "bes", "alti", "yedi", "sekiz", "dokuz", "on", "yirmi", "otuz",
    "kirk", "elli", "altmis", "yetmis", "seksen", "doksan", "yuz", "bin", "bucuk", "yarim",
];
/// After these a number is whole: "yüzde 50", "saat 7".
const UNITS_BEFORE: &[&str] = &["yuzde", "saat", "modu", "mod", "sahne"];

/// Whether `text` breaks off in the middle of what it says.
pub fn unfinished(text: &str) -> bool {
    let text = text.trim();
    // "Bu ne için?" asks and is whole.
    if text.ends_with('?') {
        return false;
    }
    let words: Vec<String> = text
        .split_whitespace()
        .map(|w| fold(w.trim_matches(|c: char| !c.is_alphanumeric() && c != '%')))
        .filter(|w| !w.is_empty())
        .collect();
    let Some(last) = words.last() else {
        return false;
    };
    // "Kapatsana ya" is whole; only "ya da" waits for its other half.
    let or = last == "da" && words.len() > 1 && words[words.len() - 2] == "ya";
    if or || OPEN.contains(&last.as_str()) {
        return true;
    }
    if !number(last) {
        return false;
    }
    // Back over the whole amount: "yüzde yirmi beş".
    let before = words.iter().rev().find(|w| !number(w));
    !before.is_some_and(|w| UNITS_BEFORE.contains(&w.as_str()))
}

fn number(word: &str) -> bool {
    NUMBERS.contains(&word) || word.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::unfinished;

    #[test]
    fn a_sentence_that_ends_on_a_joining_word_is_unfinished() {
        for text in [
            "ışığı kapat ve",
            "Işığı kapat ve...",
            "müziği aç ama",
            "bunu yapamam çünkü",
            "annem için",
            "Tarkan ile",
            "kırmızı veya",
            "kırmızı ya da",
            "sesi yüzde",
        ] {
            assert!(unfinished(text), "{text}");
        }
    }

    #[test]
    fn a_number_without_its_unit_is_unfinished() {
        for text in [
            "sesi 20",
            "ışıkları yirmi beş",
            "10 dakika ve 30",
            "bana 5",
            "20",
        ] {
            assert!(unfinished(text), "{text}");
        }
    }

    #[test]
    fn a_whole_order_is_not() {
        for text in [
            "",
            "ışığı kapat",
            "sesi yüzde 50",
            "sesi yüzde yirmi beş",
            "saat 7",
            "oyun modu 2",
            "sesi 20 yap",
            "10 dakika sonra ışığı kapat",
            "müziği durdur sonra",
            "bu ne için?",
            "saat kaç",
            "veda şarkısını çal",
            "ışığı kapatsana ya",
            // A no that may go on has its own wait; this one must not add to it.
            "hayır,",
        ] {
            assert!(!unfinished(text), "{text}");
        }
    }

    #[test]
    fn no_command_the_table_knows_is_held() {
        #[derive(serde::Deserialize)]
        struct Row {
            text: String,
            intent: Option<String>,
        }
        let rows = include_str!("../testdata/test_utterances.tr.json");
        let rows: Vec<Row> = serde_json::from_str(rows).unwrap();
        let held: Vec<String> = rows
            .into_iter()
            .filter(|row| row.intent.is_some() && unfinished(&row.text))
            .map(|row| row.text)
            .collect();
        assert!(held.is_empty(), "{held:#?}");
    }
}
