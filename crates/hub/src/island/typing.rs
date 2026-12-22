//! What Nyx says, written out letter by letter in the desktop mate's bubbles and the voice pill,
//! and how long it stays so it can be read. The speech thread tells only that it speaks, not how
//! far it is, so the pace is fixed.

use std::time::{Duration, Instant};

/// Time per character: a quick reader's pace, ahead of the voice.
const PER_CHAR: Duration = Duration::from_millis(40);
/// The longest a text takes to write; longer ones go faster.
const LONGEST: Duration = Duration::from_secs(12);
/// How long the end of a text stays after it is written, and what each character adds.
const READ: Duration = Duration::from_millis(1500);
const READ_CHAR: Duration = Duration::from_millis(15);

#[derive(Clone, Debug)]
pub struct Typing {
    text: String,
    chars: u32,
    began: Instant,
}

impl Typing {
    pub fn new(text: String, now: Instant) -> Self {
        let chars = text.chars().count().try_into().unwrap_or(u32::MAX);
        Self {
            text,
            chars,
            began: now,
        }
    }

    /// Writes `text` from its start, or goes on when it is what is being written.
    pub fn set(&mut self, text: String, now: Instant) {
        if text != self.text {
            *self = Self::new(text, now);
        }
    }

    /// The part written by `now`, never ending in the middle of a character, and whether more comes.
    pub fn shown(&self, now: Instant) -> (&str, bool) {
        let time = writing(self.chars);
        let since = now.saturating_duration_since(self.began);
        if since >= time {
            return (&self.text, false);
        }
        let share = since.as_secs_f64() / time.as_secs_f64();
        let count = (share * f64::from(self.chars)) as usize + 1;
        match self.text.char_indices().nth(count) {
            Some((end, _)) => (self.text[..end].trim_end(), true),
            None => (&self.text, false),
        }
    }

    /// How long until it is written and read.
    pub fn left(&self, now: Instant) -> Duration {
        reading(self.chars).saturating_sub(now.saturating_duration_since(self.began))
    }
}

fn writing(chars: u32) -> Duration {
    PER_CHAR.saturating_mul(chars).min(LONGEST)
}

/// How long a text of `chars` characters takes to write and read; none for no text.
pub fn reading(chars: u32) -> Duration {
    if chars == 0 {
        return Duration::ZERO;
    }
    writing(chars) + READ + READ_CHAR.saturating_mul(chars).min(LONGEST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turkish_text_is_written_letter_by_letter_and_whole_at_the_end() {
        let t0 = Instant::now();
        let text = "Işığı açtım, «çok» güzel… 🌙 oldu";
        let typing = Typing::new(text.into(), t0);
        assert_eq!(typing.shown(t0), ("I", true));
        let mut last = 0;
        for ms in 0..2000 {
            let (part, more) = typing.shown(t0 + Duration::from_millis(ms));
            assert!(text.starts_with(part) && part.len() >= last, "{part}");
            assert_eq!(more, part != text, "{part}");
            last = part.len();
        }
        assert_eq!(last, text.len());
        assert_eq!(Typing::new(String::new(), t0).shown(t0), ("", false));
    }

    #[test]
    fn a_new_text_starts_over_and_the_same_one_goes_on() {
        let t0 = Instant::now();
        let later = t0 + Duration::from_secs(5);
        let mut typing = Typing::new("Tamam.".into(), t0);
        typing.set("Tamam.".into(), later);
        assert_eq!(typing.shown(later), ("Tamam.", false));
        typing.set("Dinliyorum…".into(), later);
        assert_eq!(typing.shown(later), ("D", true));
    }

    #[test]
    fn a_long_text_is_capped_and_stays_until_it_was_read() {
        let t0 = Instant::now();
        let typing = Typing::new("a".repeat(100_000), t0);
        assert!(!typing.shown(t0 + LONGEST).1);
        assert!(typing.left(t0 + LONGEST) >= READ);
        assert_eq!(typing.left(t0 + Duration::from_secs(60)), Duration::ZERO);
        assert_eq!(reading(0), Duration::ZERO);
        assert!(reading(15) < Duration::from_secs(3), "a short answer");
        assert!(reading(300) > Duration::from_secs(15), "a long one");
        assert!(reading(u32::MAX) < Duration::from_secs(30));
    }
}
