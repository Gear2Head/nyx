//! Finding words among those an OCR read off the screen.

/// The most boxes one search marks.
pub const MAX_HITS: usize = 100;

/// One recognised word, its line's number and its box in the picture's pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub line: usize,
    pub text: String,
    pub area: Area,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    fn join(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self {
            x,
            y,
            width: (self.x + self.width).max(other.x + other.width) - x,
            height: (self.y + self.height).max(other.y + other.height) - y,
        }
    }
}

/// Case and the dot of an i do not matter, as OCR often misses it.
fn fold(text: &str) -> Vec<char> {
    text.chars()
        .filter_map(|c| match c {
            'I' | 'İ' | 'ı' => Some('i'),
            c => c.to_lowercase().next(),
        })
        .collect()
}

/// The boxes of every place `query` stands within one line, over as many words as it spans.
/// `words` come line by line, in reading order.
pub fn find(words: &[Word], query: &str) -> Vec<Area> {
    let query = fold(&query.split_whitespace().collect::<Vec<_>>().join(" "));
    let mut hits = Vec::new();
    if query.is_empty() {
        return hits;
    }
    for line in words.chunk_by(|a, b| a.line == b.line) {
        // The line as one string, and which word each character belongs to.
        let mut text = Vec::new();
        let mut owner = Vec::new();
        for (i, word) in line.iter().enumerate() {
            if i > 0 {
                text.push(' ');
                owner.push(i);
            }
            for c in fold(&word.text) {
                text.push(c);
                owner.push(i);
            }
        }
        let mut at = 0;
        while at + query.len() <= text.len() && hits.len() < MAX_HITS {
            if text[at..at + query.len()] == query[..] {
                let (first, last) = (owner[at], owner[at + query.len() - 1]);
                let area = line[first + 1..=last]
                    .iter()
                    .fold(line[first].area, |area, w| area.join(w.area));
                hits.push(area);
                at += query.len();
            } else {
                at += 1;
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(line: usize, text: &str, x: f32) -> Word {
        Word {
            line,
            text: text.into(),
            area: Area {
                x,
                y: line as f32 * 20.0,
                width: 10.0,
                height: 10.0,
            },
        }
    }

    #[test]
    fn a_query_is_found_across_words_but_not_across_lines() {
        let words = [
            word(0, "Dosya", 0.0),
            word(0, "İndir", 20.0),
            word(1, "indirildi", 0.0),
        ];
        assert_eq!(find(&words, "indir").len(), 2);
        let both = find(&words, "  dosya   ındir ");
        assert_eq!(both.len(), 1);
        assert_eq!((both[0].x, both[0].width), (0.0, 30.0));
        assert!(find(&words, "indir indirildi").is_empty());
        assert!(find(&words, "").is_empty() && find(&[], "a").is_empty());
    }
}
