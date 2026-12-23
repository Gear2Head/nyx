use std::time::Duration;

use crate::vosk::{Recognition, Word};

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

/// Whether free decoding wrote one of `word`'s one-word spellings.
pub fn hears(word: WakeWord, recognition: &Recognition) -> bool {
    WakeWord::SPELLINGS
        .iter()
        .filter(|(wake, _)| *wake == word)
        .flat_map(|(_, spellings)| spellings.iter())
        .any(|spelling| {
            recognition
                .words
                .iter()
                .any(|heard| heard.word == *spelling)
        })
}

/// Whether free decoding of a Nyx hit's span, `from` to `to` seconds, backs it. The small model
/// has no "Nyx", so it writes her name as an n-word and a "ks" ("neyi eksik") or as words it is
/// unsure of ("müzik" at 0.27); plain speech the wake grammar forced into "ni x" comes out as
/// sure words ("müziği durdur" at 0.99). Unclear talk in the room is unsure all along, so unsure
/// words back a hit only where an utterance begins.
pub fn sounds_like_nyx(heard: &[Word], from: f64, to: f64) -> bool {
    backs_nyx(heard, from, to, false)
}

/// [`sounds_like_nyx`]; `over_her` own voice, which is the talk before the hit, unsure words back
/// one anywhere.
pub(crate) fn backs_nyx(heard: &[Word], from: f64, to: f64, over_her: bool) -> bool {
    // Measured on the fixtures: her name 0.17 to 0.27 when unspelled, forced speech 0.99.
    const UNSURE: f32 = 0.5;
    // Seconds before her name at which nobody spoke yet; a "hey" is shorter. Measured on made
    // speech: it keeps "hey Nyx" and drops most hits inside a sentence.
    const LEAD: f64 = 0.4;
    let over: Vec<&Word> = heard
        .iter()
        .filter(|word| word.end > from && word.start < to && word.word != "[unk]")
        .collect();
    let Some(first) = over.first() else {
        return false;
    };
    let joined: String = over.iter().map(|word| word.word.as_str()).collect();
    // A sure neighbour the decoder stretched a little into the span vetoes nothing.
    let mostly_inside =
        |word: &&&Word| word.end.min(to) - word.start.max(from) > (word.end - word.start) / 2.0;
    let inside: Vec<&&Word> = over.iter().filter(mostly_inside).collect();
    // A span across two words with neither mostly inside is judged by both, not by none.
    let judged = if inside.is_empty() {
        over.iter().collect()
    } else {
        inside
    };
    // A word over most of the hit is her name itself, however early the decoder began it.
    let name = |word: &Word| word.end.min(to) - word.start.max(from) > (to - from) / 2.0;
    let speaking = |at: f64| {
        heard
            .iter()
            .any(|word| word.start <= at && word.end > at && word.word != "[unk]" && !name(word))
    };
    (first.word.starts_with('n') && (joined.contains("ks") || joined.contains('x')))
        || (judged.iter().all(|word| word.confidence < UNSURE)
            && (over_her || !speaking(from - LEAD)))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub word: WakeWord,
    pub confidence: f32,
    /// Seconds from the start of the decoded audio.
    pub start: f64,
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

    /// `now` is audio time, so the debounce holds however fast audio is processed. A hit `confirm`
    /// rejects counts as not heard.
    pub fn pick(
        &mut self,
        words: &[Word],
        now: Duration,
        mut confirm: impl FnMut(&Hit) -> bool,
    ) -> Option<Hit> {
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
                        start: matched[0].start,
                        end,
                    };
                    hits.push((matched[0].start, hit));
                }
            }
        }
        hits.retain(|(_, hit)| confirm(hit));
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

    fn all(_: &Hit) -> bool {
        true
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
        assert_eq!(detector.pick(&[word("kübra", 0.7, 0.0)], now, all), None);
        let hit = detector.pick(
            &[
                word("[unk]", 1.0, 0.0),
                word("ni", 0.9, 0.5),
                word("x", 0.7, 0.6),
            ],
            now,
            all,
        );
        assert_eq!(
            hit.map(|hit| (hit.word, hit.confidence, hit.end)),
            Some((WakeWord::Nyx, 0.7, 1.0))
        );
        assert_eq!(
            detector.pick(
                &[word("x", 1.0, 0.0), word("ni", 1.0, 0.5)],
                now + Duration::from_secs(1),
                all
            ),
            None
        );
        let later = now + Duration::from_secs(2);
        assert_eq!(
            detector
                .pick(&[word("kübra", 0.9, 0.0)], later, all)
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
            all,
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
            all,
        );
        assert_eq!(hit.map(|hit| hit.word), Some(WakeWord::Nyx));
    }

    #[test]
    fn a_rejected_hit_leaves_the_other_word_and_no_debounce() {
        let mut detector = fresh();
        let words = [
            word("kübra", 0.99, 0.0),
            word("ni", 0.9, 0.1),
            word("x", 0.9, 0.2),
        ];
        let no_kubra = |hit: &Hit| hit.word != WakeWord::Kubra;
        let hit = detector.pick(&words, Duration::ZERO, no_kubra);
        assert_eq!(hit.map(|hit| hit.word), Some(WakeWord::Nyx));
        let mut detector = fresh();
        let now = Duration::ZERO;
        assert_eq!(
            detector.pick(&[word("kübra", 0.99, 0.0)], now, no_kubra),
            None
        );
        let later = now + Duration::from_millis(100);
        assert!(
            detector
                .pick(&[word("kübra", 0.99, 0.0)], later, all)
                .is_some()
        );
    }

    #[test]
    fn free_decoding_must_spell_the_word() {
        let heard = |words: &[&str]| Recognition {
            text: words.join(" "),
            words: words.iter().map(|text| word(text, 0.5, 0.0)).collect(),
        };
        assert!(hears(WakeWord::Kubra, &heard(&["kübra", "ışıkları", "aç"])));
        assert!(hears(WakeWord::Kubra, &heard(&["kubra"])));
        assert!(!hears(
            WakeWord::Kubra,
            &heard(&["i̇brahim", "ışıkları", "aç"])
        ));
        assert!(!hears(WakeWord::Kubra, &heard(&[])));
    }

    #[test]
    fn free_decoding_backs_only_a_nyx_like_span() {
        let heard = |words: &[(&str, f32, f64, f64)]| -> Vec<Word> {
            words
                .iter()
                .map(|&(word, confidence, start, end)| Word {
                    word: word.to_owned(),
                    confidence,
                    start,
                    end,
                })
                .collect()
        };
        // What libvosk wrote for the fixtures' "Nyx", alone and before "ışıkları aç".
        assert!(sounds_like_nyx(
            &heard(&[("müzik", 0.27, 0.24, 0.6)]),
            0.24,
            0.69
        ));
        assert!(sounds_like_nyx(
            &heard(&[("mi\u{307}t", 0.17, 4.0, 4.48)]),
            4.0,
            4.45
        ));
        assert!(sounds_like_nyx(
            &heard(&[
                ("neyi", 0.90, 8.84, 9.17),
                ("eksik", 0.86, 9.17, 9.51),
                ("ışıkları", 0.99, 9.51, 9.9),
            ]),
            8.84,
            9.49
        ));
        assert!(sounds_like_nyx(
            &heard(&[("niks", 0.95, 1.0, 1.4)]),
            1.0,
            1.4
        ));
        assert!(sounds_like_nyx(
            &heard(&[("ni", 0.95, 1.0, 1.2), ("x", 0.95, 1.2, 1.4)]),
            1.0,
            1.4
        ));
        // Plain talk the wake grammar forced into "ni x" at 0.81 to 0.84.
        assert!(!sounds_like_nyx(
            &heard(&[
                ("müziği", 1.0, 18.97, 19.39),
                ("durdur", 0.99, 19.39, 19.81)
            ]),
            18.97,
            19.57
        ));
        assert!(!sounds_like_nyx(
            &heard(&[("bu", 0.98, 0.0, 0.2), ("niye", 0.93, 0.2, 0.6)]),
            0.2,
            0.6
        ));
        // A sure word mostly inside the span outweighs an unsure one; one that only grazes it does not.
        assert!(sounds_like_nyx(
            &heard(&[("müzik", 0.27, 0.24, 0.6), ("ışıkları", 0.99, 0.6, 1.0)]),
            0.24,
            0.69
        ));
        assert!(!sounds_like_nyx(
            &heard(&[("müzik", 0.3, 0.0, 0.3), ("durdur", 0.99, 0.3, 0.6)]),
            0.0,
            0.6
        ));
        // A span straddling two sure words, neither mostly inside it, is sure speech; two unsure ones are not.
        let straddled = |confidence| {
            heard(&[
                ("bunu", confidence, 0.4, 1.0),
                ("kapat", confidence, 1.0, 1.6),
            ])
        };
        assert!(!sounds_like_nyx(&straddled(0.99), 0.75, 1.25));
        assert!(sounds_like_nyx(&straddled(0.2), 0.75, 1.25));
        // Words outside the span, or nothing heard at all, back nothing.
        assert!(!sounds_like_nyx(
            &heard(&[("müzik", 0.27, 0.0, 0.5)]),
            0.6,
            1.0
        ));
        assert!(!sounds_like_nyx(
            &heard(&[("[unk]", 0.1, 0.0, 1.0)]),
            0.0,
            1.0
        ));
        assert!(!sounds_like_nyx(&[], 0.0, 1.0));
        // Unsure words inside a sentence are unclear talk; her name spelled out counts there too.
        let after = |before: (&str, f32, f64, f64), name: &[(&str, f32, f64, f64)]| {
            sounds_like_nyx(&heard(&[&[before], name].concat()), 1.0, 1.4)
        };
        let unsure = [("mis", 0.2, 1.0, 1.4)];
        let spelled = [("neyi", 0.6, 1.0, 1.2), ("eksik", 0.5, 1.2, 1.5)];
        assert!(!after(("konuşuruz", 1.0, 0.4, 0.94), &unsure));
        assert!(!after(("yumruk", 0.2, 0.4, 0.94), &unsure));
        assert!(after(("konuşuruz", 1.0, 0.4, 0.94), &spelled));
        // One word over the hit is her name, though it began early.
        let early = heard(&[("müzik", 0.27, 0.5, 1.4)]);
        assert!(sounds_like_nyx(&early, 1.0, 1.4));
        // "Hey Nyx", whose "hey" it writes as "bir", and her name after a pause.
        assert!(after(("bir", 0.44, 0.64, 0.79), &unsure));
        assert!(after(("canım", 0.94, 0.27, 0.57), &unsure));
    }

    #[test]
    fn a_hit_keeps_where_its_word_starts() {
        let hit = fresh().pick(
            &[
                word("[unk]", 1.0, 0.0),
                word("ni", 0.9, 0.5),
                word("x", 0.9, 0.6),
            ],
            Duration::ZERO,
            all,
        );
        assert_eq!(hit.map(|hit| (hit.start, hit.end)), Some((0.5, 1.0)));
    }

    #[test]
    fn repeats_within_debounce_are_dropped() {
        let now = Duration::ZERO;
        let mut detector = fresh();
        assert!(
            detector
                .pick(&[word("ni", 0.9, 0.0), word("x", 0.9, 0.1)], now, all)
                .is_some()
        );
        assert!(
            detector
                .pick(
                    &[word("kübra", 0.99, 0.0)],
                    now + Duration::from_millis(200),
                    all
                )
                .is_none()
        );
        assert!(
            detector
                .pick(
                    &[word("ni", 0.9, 0.0), word("x", 0.9, 0.1)],
                    now + Duration::from_millis(350),
                    all
                )
                .is_some()
        );
        assert!(
            detector
                .pick(
                    &[word("hello", 1.0, 0.0)],
                    now + Duration::from_secs(5),
                    all
                )
                .is_none()
        );
    }
}
