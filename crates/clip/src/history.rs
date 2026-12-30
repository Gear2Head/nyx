//! The copied texts, newest first.

use std::collections::VecDeque;

use crate::rich::Copy;

pub const MAX_ENTRIES: usize = 50;
/// Longer texts are not kept at all: a cut entry would paste something else than was copied.
pub const MAX_TEXT: usize = 64 * 1024;
/// All entries together take at most this many bytes; the oldest go first.
const MAX_BYTES: usize = 8 << 20;
/// An older copy is forgotten, in seconds.
const MAX_AGE: u64 = 7 * 24 * 60 * 60;
/// Characters of an entry the popup shows.
const PREVIEW: usize = 120;

#[derive(Default)]
pub struct History {
    entries: VecDeque<Copy>,
}

impl History {
    /// Keeps `copy` as the newest entry; a text already kept moves up instead of repeating, with
    /// its formatting if the new one has none. Returns whether the history changed.
    pub fn push(&mut self, mut copy: Copy) -> bool {
        if copy.text.len() > MAX_TEXT || copy.text.trim().is_empty() {
            return false;
        }
        if let Some(i) = self.entries.iter().position(|e| e.text == copy.text) {
            let old = self.entries.remove(i).unwrap_or_default();
            if !copy.rich() {
                (copy.html, copy.rtf) = (old.html.clone(), old.rtf.clone());
            }
            if i == 0 && (&copy.html, &copy.rtf) == (&old.html, &old.rtf) {
                self.entries.push_front(old);
                return false;
            }
        }
        let now = copy.at;
        self.entries.push_front(copy);
        self.prune(now);
        true
    }

    /// Takes over what was kept on the disk, older than all that is here.
    pub fn load(&mut self, copies: Vec<Copy>, now: u64) {
        for mut copy in copies {
            // A clock set back must not keep one for ever.
            copy.at = copy.at.min(now);
            if copy.text.len() <= MAX_TEXT && self.entries.iter().all(|e| e.text != copy.text) {
                self.entries.push_back(copy);
            }
        }
        self.prune(now);
    }

    /// Forgets what is too old or too much. Returns whether that was anything.
    pub fn prune(&mut self, now: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| now.saturating_sub(e.at) <= MAX_AGE);
        self.entries.truncate(MAX_ENTRIES);
        let mut left = MAX_BYTES;
        let fits = self.entries.iter().take_while(|e| {
            let size = e.size();
            let fits = size <= left;
            left = left.saturating_sub(size);
            fits
        });
        let fits = fits.count();
        self.entries.truncate(fits);
        self.entries.len() != before
    }

    pub fn get(&self, index: usize) -> Option<&Copy> {
        self.entries.get(index)
    }

    pub fn all(&self) -> Vec<Copy> {
        self.entries.iter().cloned().collect()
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
            .filter(|(_, e)| query.is_empty() || fold(&e.text).contains(&query))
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

/// The beginning of `text` for the large view, with its lines.
pub fn large(text: &str) -> String {
    const LONG: usize = 2000;
    const LINES: usize = 80;
    let mut out: String = text.lines().take(LINES).collect::<Vec<_>>().join("\n");
    if let Some((end, _)) = out.char_indices().nth(LONG) {
        out.truncate(end);
    }
    if out.len() < text.trim_end().len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rich;

    fn text(h: &History, index: usize) -> &str {
        &h.get(index).unwrap().text
    }

    fn at(text: &str, at: u64) -> Copy {
        Copy { at, ..text.into() }
    }

    #[test]
    fn keeps_fifty_newest_first() {
        let mut h = History::default();
        for i in 0..60 {
            assert!(h.push(format!("metin {i}").as_str().into()));
        }
        assert_eq!(h.len(), MAX_ENTRIES);
        assert_eq!(text(&h, 0), "metin 59");
        assert_eq!(text(&h, 49), "metin 10");
        assert_eq!(h.get(50), None);
    }

    #[test]
    fn repeats_move_up_instead_of_doubling() {
        let mut h = History::default();
        h.push("a".into());
        h.push("b".into());
        assert!(!h.push("b".into()), "the same copy twice");
        assert!(h.push("a".into()));
        assert_eq!((h.len(), text(&h, 0), text(&h, 1)), (2, "a", "b"));
    }

    #[test]
    fn blank_and_oversized_texts_are_skipped() {
        let mut h = History::default();
        assert!(!h.push("  \n\t".into()));
        assert!(!h.push("".into()));
        assert!(!h.push("x".repeat(MAX_TEXT + 1).as_str().into()));
        assert!(h.push("x".repeat(MAX_TEXT).as_str().into()));
        // Multi-byte text counts in bytes.
        assert!(!h.push("ş".repeat(MAX_TEXT / 2 + 1).as_str().into()));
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

    #[test]
    fn old_and_large_copies_go() {
        let mut h = History::default();
        h.push(at("eski", 100));
        h.push(at("yeni", 100 + MAX_AGE));
        assert_eq!(h.len(), 2);
        assert!(h.prune(101 + MAX_AGE));
        assert_eq!((h.len(), text(&h, 0)), (1, "yeni"));
        assert!(!h.prune(0), "a clock set back forgets nothing");
        for i in 0..40 {
            let mut copy = at(&format!("{i}"), 100 + MAX_AGE);
            copy.rtf = Some("x".repeat(MAX_BYTES / 10));
            h.push(copy);
        }
        assert_eq!((h.len(), text(&h, 0)), (9, "39"));
    }

    #[test]
    fn what_was_on_the_disk_comes_after_what_was_copied_since() {
        let mut h = History::default();
        h.push(at("b", 50));
        h.load(vec![at("a", 9999), at("b", 40), at("c", 30)], 60);
        let all: Vec<_> = h.all().into_iter().map(|c| (c.text, c.at)).collect();
        assert_eq!(all, [("b".into(), 50), ("a".into(), 60), ("c".into(), 30)]);
        h.load(vec![at("çok eski", 0)], MAX_AGE + 40);
        assert_eq!(h.len(), 2, "both that are too old by now are gone");
    }

    #[test]
    fn a_plain_copy_of_the_same_text_keeps_the_formatting() {
        let mut h = History::default();
        let mut bold = Copy::from("a");
        bold.rtf = rich::rtf(b"{\\rtf1 a}".to_vec());
        assert!(h.push(bold.clone()));
        assert!(!h.push(bold.clone()) && !h.push("a".into()));
        h.push("b".into());
        assert!(h.push("a".into()));
        assert_eq!(h.get(0), Some(&bold));
        bold.rtf = rich::rtf(b"{\\rtf1 aa}".to_vec());
        assert!(h.push(bold.clone()), "the newer formatting counts");
        assert_eq!((h.len(), h.get(0)), (2, Some(&bold)));
    }

    #[test]
    fn the_large_view_keeps_lines_and_ends() {
        assert_eq!(large("a\n  b\n"), "a\n  b");
        assert_eq!(large(&"ç".repeat(5000)).chars().count(), 2001);
        let many = large(&"a\n".repeat(500));
        assert!(many.ends_with('…') && many.lines().count() == 80);
    }
}
