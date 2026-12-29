//! A text longer than the sheet, shown a few lines at a time. It counts as read only once its
//! last line was on show, and no step passes over a line.

/// Lines the sheet shows at once, as `island.slint` lays them out.
pub const ROWS: usize = 7;

#[derive(Debug)]
pub struct Pages {
    lines: Vec<String>,
    top: usize,
    read: bool,
}

impl Pages {
    /// `text` with its lines already broken to the sheet's width.
    pub fn new(text: &str) -> Self {
        let lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        let read = lines.len() <= ROWS;
        Self {
            lines,
            top: 0,
            read,
        }
    }

    /// The lines on show.
    pub fn shown(&self) -> String {
        let end = (self.top + ROWS).min(self.lines.len());
        self.lines[self.top..end].join("\n")
    }

    /// Whether every line was on show.
    pub fn read(&self) -> bool {
        self.read
    }

    pub fn scrolls(&self) -> bool {
        self.lines.len() > ROWS
    }

    /// "8–14/40", or nothing when all of it shows at once.
    pub fn place(&self) -> Option<String> {
        let all = self.lines.len();
        let end = (self.top + ROWS).min(all);
        self.scrolls()
            .then(|| format!("{}–{end}/{all}", self.top + 1))
    }

    /// Moves by `lines`, down when positive, at most a page less one line.
    pub fn scroll(&mut self, lines: i32) {
        let step = (lines.unsigned_abs() as usize).min(ROWS - 1);
        let last = self.lines.len().saturating_sub(ROWS);
        self.top = if lines < 0 {
            self.top.saturating_sub(step)
        } else {
            (self.top + step).min(last)
        };
        self.read |= self.top == last;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(count: usize) -> Pages {
        let lines: Vec<String> = (1..=count).map(|i| i.to_string()).collect();
        Pages::new(&lines.join("\n"))
    }

    #[test]
    fn what_fits_is_read_at_once() {
        let pages = numbered(ROWS);
        assert!(pages.read() && !pages.scrolls());
        assert_eq!(pages.place(), None);
        assert_eq!(pages.shown(), "1\n2\n3\n4\n5\n6\n7");
    }

    #[test]
    fn a_long_text_is_read_only_once_every_line_was_on_show() {
        let mut pages = numbered(30);
        let mut seen: Vec<String> = Vec::new();
        assert_eq!(pages.place().unwrap(), "1–7/30");
        while !pages.read() {
            seen.extend(pages.shown().lines().map(str::to_owned));
            // However big the jump asked for, no line is passed over.
            pages.scroll(i32::MAX);
        }
        seen.extend(pages.shown().lines().map(str::to_owned));
        for i in 1..=30 {
            assert!(seen.contains(&i.to_string()), "line {i}");
        }
        assert_eq!(pages.place().unwrap(), "24–30/30");
        pages.scroll(i32::MIN);
        assert_eq!(pages.place().unwrap(), "18–24/30");
        assert!(pages.read(), "going back unreads nothing");
    }

    #[test]
    fn one_line_too_many_is_not_read() {
        let mut pages = numbered(ROWS + 1);
        assert!(!pages.read());
        pages.scroll(-3);
        assert!(!pages.read());
        pages.scroll(1);
        assert!(pages.read());
    }
}
