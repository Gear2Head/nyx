//! The copied texts, newest first. Lives only in memory.

use std::collections::VecDeque;

pub const MAX_ENTRIES: usize = 50;
/// Longer texts are not kept at all: a cut entry would paste something else than was copied.
pub const MAX_TEXT: usize = 64 * 1024;
/// Characters of an entry the popup shows.
const PREVIEW: usize = 120;

#[derive(Default)]
pub struct History {
    entries: VecDeque<String>,
}

impl History {
    /// Keeps `text` as the newest entry; a text already kept moves up instead of repeating.
    /// Returns whether the history changed.
    pub fn push(&mut self, text: String) -> bool {
        if text.len() > MAX_TEXT || text.trim().is_empty() {
            return false;
        }
        if self.entries.front() == Some(&text) {
            return false;
        }
        self.entries.retain(|e| *e != text);
        self.entries.push_front(text);
        self.entries.truncate(MAX_ENTRIES);
        true
    }

    pub fn get(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// The entries holding `query`, case-insensitively, newest first.
    pub fn find(&self, query: &str) -> Vec<usize> {
        let query = fold(query.trim());
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| query.is_empty() || fold(e).contains(&query))
            .map(|(i, _)| i)
            .collect()
    }
}

/// Lowercase with "I", "İ" and "ı" all as "i", as a copied text may be Turkish or English.
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(|c| match c {
            'I' | 'İ' | 'ı' => 'i'.to_lowercase(),
            c => c.to_lowercase(),
        })
        .collect()
}

/// One line of at most [`PREVIEW`] characters, with runs of whitespace as one space.
pub fn preview(text: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    for word in text.split_whitespace() {
        if count > 0 {
            out.push(' ');
            count += 1;
        }
        for c in word.chars() {
            if count >= PREVIEW {
                out.push('…');
                return out;
            }
            out.push(c);
            count += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_fifty_newest_first() {
        let mut h = History::default();
        for i in 0..60 {
            assert!(h.push(format!("metin {i}")));
        }
        assert_eq!(h.len(), MAX_ENTRIES);
        assert_eq!(h.get(0), Some("metin 59"));
        assert_eq!(h.get(49), Some("metin 10"));
        assert_eq!(h.get(50), None);
    }

    #[test]
    fn repeats_move_up_instead_of_doubling() {
        let mut h = History::default();
        h.push("a".into());
        h.push("b".into());
        assert!(!h.push("b".into()), "the same copy twice");
        assert!(h.push("a".into()));
        assert_eq!((h.len(), h.get(0), h.get(1)), (2, Some("a"), Some("b")));
    }

    #[test]
    fn blank_and_oversized_texts_are_skipped() {
        let mut h = History::default();
        assert!(!h.push("  \n\t".into()));
        assert!(!h.push(String::new()));
        assert!(!h.push("x".repeat(MAX_TEXT + 1)));
        assert!(h.push("x".repeat(MAX_TEXT)));
        // Multi-byte text counts in bytes.
        assert!(!h.push("ş".repeat(MAX_TEXT / 2 + 1)));
        assert_eq!(h.len(), 1);
        h.clear();
        assert_eq!(h.len(), 0);
    }

    #[test]
    fn search_ignores_case_and_keeps_order() {
        let mut h = History::default();
        for t in ["Merhaba Dünya", "kod", "DÜNYA haritası"] {
            h.push(t.into());
        }
        assert_eq!(h.find("dünya"), vec![0, 2]);
        assert_eq!(h.find("  "), vec![0, 1, 2]);
        assert!(h.find("yok").is_empty());
        h.push("İstanbul IŞIK".into());
        h.push("INSTALL".into());
        for query in ["istanbul", "İSTANBUL", "ışık", "IŞIK"] {
            assert_eq!(h.find(query), vec![1], "{query}");
        }
        assert_eq!(h.find("install"), vec![0]);
    }

    #[test]
    fn previews_are_one_short_line() {
        assert_eq!(preview("  a\n\n b\tc "), "a b c");
        let long = preview(&"ç".repeat(500));
        assert_eq!(long.chars().count(), PREVIEW + 1);
        assert!(long.ends_with('…'));
    }
}
