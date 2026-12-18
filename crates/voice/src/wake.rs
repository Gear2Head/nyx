use std::time::Duration;

use crate::vosk::Word;

pub const DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WakeWord {
    Nyx,
    Kubra,
}

impl WakeWord {
    /// Spellings tried against the model vocabulary, best first; the small Turkish model only has "ni x" for "niks".
    pub const SPELLINGS: [(Self, &[&str]); 2] = [
        (Self::Nyx, &["nyx", "niks", "ni x"]),
        (Self::Kubra, &["kübra", "kubra"]),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    pub nyx: f32,
    pub kubra: f32,
}

impl Default for Thresholds {
    fn default() -> Self {
        // Kübra is a common name in Turkish speech, so it needs more certainty.
        Self {
            nyx: 0.6,
            kubra: 0.85,
        }
    }
}

impl Thresholds {
    fn of(&self, word: WakeWord) -> f32 {
        match word {
            WakeWord::Nyx => self.nyx,
            WakeWord::Kubra => self.kubra,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub word: WakeWord,
    pub confidence: f32,
    /// Seconds from the start of the decoded audio.
    pub end: f64,
}

/// Picks the wake word to act on and suppresses repeats within `DEBOUNCE`.
#[derive(Debug)]
pub struct Detector {
    pub thresholds: Thresholds,
    /// Vocabulary spelling of each wake word.
    pub spellings: Vec<(String, WakeWord)>,
    last: Option<Duration>,
}

impl Detector {
    pub fn new(thresholds: Thresholds, spellings: Vec<(String, WakeWord)>) -> Self {
        Self {
            thresholds,
            spellings,
            last: None,
        }
    }

    /// `now` is audio time, so the debounce holds however fast audio is processed.
    pub fn pick(&mut self, words: &[Word], now: Duration) -> Option<Hit> {
        let mut hits = Vec::new();
        for at in 0..words.len() {
            for (spelling, wake) in &self.spellings {
                let tokens = spelling.split_whitespace();
                let Some(matched) = words.get(at..at + tokens.clone().count()) else {
                    continue;
                };
                if !matched.iter().map(|word| word.word.as_str()).eq(tokens) {
                    continue;
                }
                let confidence = matched
                    .iter()
                    .map(|word| word.confidence)
                    .fold(1.0, f32::min);
                if confidence >= self.thresholds.of(*wake) {
                    let end = matched.last().map_or(0.0, |word| word.end);
                    let hit = Hit {
                        word: *wake,
                        confidence,
                        end,
                    };
                    hits.push((matched[0].start, hit));
                }
            }
        }
        let first = hits.first()?.0;
        let window = DEBOUNCE.as_secs_f64();
        // When both words fire together, the one furthest above its own threshold wins.
        let hit = hits
            .iter()
            .filter(|(start, _)| start - first < window)
            .map(|(_, hit)| *hit)
            .max_by(|a, b| {
                let margin = |hit: &Hit| hit.confidence - self.thresholds.of(hit.word);
                margin(a).total_cmp(&margin(b))
            })?;
        if self
            .last
            .is_some_and(|last| now.saturating_sub(last) < DEBOUNCE)
        {
            return None;
        }
        self.last = Some(now);
        Some(hit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(word: &str, confidence: f32, start: f64) -> Word {
        Word {
            word: word.to_owned(),
            confidence,
            start,
            end: start + 0.4,
        }
    }

    fn fresh() -> Detector {
        Detector::new(
            Thresholds::default(),
            vec![
                ("ni x".into(), WakeWord::Nyx),
                ("kübra".into(), WakeWord::Kubra),
            ],
        )
    }

    #[test]
    fn thresholds_are_per_word() {
        let now = Duration::ZERO;
        let mut detector = fresh();
        assert_eq!(detector.pick(&[word("kübra", 0.7, 0.0)], now), None);
        let hit = detector.pick(
            &[
                word("[unk]", 1.0, 0.0),
                word("ni", 0.9, 0.5),
                word("x", 0.7, 0.6),
            ],
            now,
        );
        assert_eq!(
            hit.map(|hit| (hit.word, hit.confidence, hit.end)),
            Some((WakeWord::Nyx, 0.7, 1.0))
        );
        assert_eq!(
            detector.pick(
                &[word("x", 1.0, 0.0), word("ni", 1.0, 0.5)],
                now + Duration::from_secs(1)
            ),
            None
        );
        let later = now + Duration::from_secs(2);
        assert_eq!(
            detector
                .pick(&[word("kübra", 0.9, 0.0)], later)
                .map(|hit| hit.word),
            Some(WakeWord::Kubra)
        );
    }

    #[test]
    fn both_words_together_keep_the_stronger_margin() {
        let now = Duration::ZERO;
        let mut detector = fresh();
        let hit = detector.pick(
            &[
                word("ni", 0.65, 0.0),
                word("x", 0.65, 0.1),
                word("kübra", 0.99, 0.2),
            ],
            now,
        );
        assert_eq!(hit.map(|hit| hit.word), Some(WakeWord::Kubra));
        let mut detector = fresh();
        let hit = detector.pick(
            &[
                word("ni", 0.65, 0.0),
                word("x", 0.65, 0.1),
                word("kübra", 0.99, 0.5),
            ],
            now,
        );
        assert_eq!(hit.map(|hit| hit.word), Some(WakeWord::Nyx));
    }

    #[test]
    fn repeats_within_debounce_are_dropped() {
        let now = Duration::ZERO;
        let mut detector = fresh();
        assert!(
            detector
                .pick(&[word("ni", 0.9, 0.0), word("x", 0.9, 0.1)], now)
                .is_some()
        );
        assert!(
            detector
                .pick(
                    &[word("kübra", 0.99, 0.0)],
                    now + Duration::from_millis(200)
                )
                .is_none()
        );
        assert!(
            detector
                .pick(
                    &[word("ni", 0.9, 0.0), word("x", 0.9, 0.1)],
                    now + Duration::from_millis(350)
                )
                .is_some()
        );
        assert!(
            detector
                .pick(&[word("hello", 1.0, 0.0)], now + Duration::from_secs(5))
                .is_none()
        );
    }
}
