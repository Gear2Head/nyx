//! What Nyx says aloud now. Her voice tells it here, and the engine asks it whether a word the
//! microphone heard over her voice may be her own, come back from the speakers.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::vosk::Word;
use crate::wake::backs_nyx;

/// How long after her voice ended the microphone may still hear it: the room's echo, and the pause
/// before the next sentence of an answer, so a word said across it is not lost.
const TAIL: Duration = Duration::from_millis(500);
/// How long after her voice was cut the room still echoes it.
const ECHO: Duration = Duration::from_millis(200);
/// More sentences than are said within the gate's longest speech.
const KEPT: usize = 16;

/// The sentences said last, oldest first, and when the last one ended.
#[derive(Debug)]
struct Said {
    lines: VecDeque<(Instant, String)>,
    speaking: bool,
    quiet_at: Option<Instant>,
}

#[derive(Debug)]
pub struct Hers(Mutex<Said>);

/// The one voice of this process.
pub static HERS: Hers = Hers::new();

impl Hers {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(Said::new()))
    }

    fn said(&self) -> MutexGuard<'_, Said> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `sentence`, as it is read, is about to sound.
    pub fn saying(&self, sentence: &str) {
        self.said().begin(sentence, Instant::now());
    }

    /// A voice of its own for a test, long since saying `sentence`.
    #[cfg(test)]
    pub(crate) fn already_saying(sentence: &str) -> &'static Self {
        let hers = Box::leak(Box::new(Self::new()));
        let begun = Instant::now().checked_sub(Duration::from_secs(60));
        hers.said()
            .begin(sentence, begun.expect("a minute of uptime"));
        hers
    }

    /// Her voice ended or was cut.
    pub fn silent(&self) {
        self.said().end(Instant::now());
    }

    /// Whether the microphone may hear her now.
    pub(crate) fn audible(&self) -> bool {
        self.said().audible(Instant::now())
    }

    /// Her words, folded, while something heard `from` to `to` sounded, with the sentence before,
    /// as its last word may still have been in the room.
    pub(crate) fn words(&self, from: Instant, to: Instant) -> Vec<String> {
        self.said().words(from, to)
    }

    /// Whether what was `heard` after the name `called` over her voice may be only the rest of what
    /// she was saying; its last word ended `at`, when that is known.
    pub(crate) fn rest(&self, heard: &str, called: Instant, at: Option<Instant>) -> bool {
        self.said().rest(heard, called, at)
    }
}

impl Said {
    const fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            speaking: false,
            quiet_at: None,
        }
    }

    fn begin(&mut self, sentence: &str, now: Instant) {
        if self.lines.len() == KEPT {
            self.lines.pop_front();
        }
        self.lines.push_back((now, sentence.to_owned()));
        self.speaking = true;
    }

    fn end(&mut self, now: Instant) {
        if self.speaking {
            self.speaking = false;
            self.quiet_at = Some(now);
        }
    }

    fn audible(&self, now: Instant) -> bool {
        self.speaking
            || self
                .quiet_at
                .is_some_and(|at| now.saturating_duration_since(at) < TAIL)
    }

    fn words(&self, from: Instant, to: Instant) -> Vec<String> {
        let during = self.lines.partition_point(|(begun, _)| *begun <= from);
        self.lines
            .iter()
            .skip(during.saturating_sub(2))
            .filter(|(begun, _)| *begun <= to)
            .flat_map(|(_, line)| fold(line))
            .collect()
    }

    /// Words alone do not tell "ışıkları kapat" from her "ışıkları kapattım", but once she is cut
    /// only the user goes on.
    fn rest(&self, heard: &str, called: Instant, at: Option<Instant>) -> bool {
        let quiet = self.quiet_at.filter(|_| !self.speaking);
        let after = at.zip(quiet).is_some_and(|(at, quiet)| at > quiet + ECHO);
        !after && may_be_hers(heard, &self.words(called, at.unwrap_or(called)))
    }
}

/// The words of `text` in plain lower-case letters, Turkish ones as their nearest, with a suffix
/// after an apostrophe kept on its word.
pub(crate) fn fold(text: &str) -> Vec<String> {
    text.replace('I', "ı")
        .replace('İ', "i")
        .to_lowercase()
        // Vosk writes a dotted İ as i and a combining dot.
        .replace(['\'', '’', '\u{307}'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| {
            word.chars()
                .map(|c| match c {
                    'ı' | 'î' => 'i',
                    'ü' | 'û' => 'u',
                    'ö' => 'o',
                    'â' => 'a',
                    'ş' => 's',
                    'ç' => 'c',
                    'ğ' => 'g',
                    _ => c,
                })
                .collect()
        })
        .collect()
}

/// Whether what was `heard` may be nothing but words of hers, given folded, in her order: each is
/// one of them, or begins as one does, as an echo loses words and loses or changes endings.
pub(crate) fn may_be_hers(heard: &str, hers: &[String]) -> bool {
    /// Letters two forms of one word share at least.
    const STEM: usize = 4;
    let alike = |a: &str, b: &str| {
        let shared = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
        a == b || shared >= STEM
    };
    let mut hers = hers.iter();
    fold(heard)
        .iter()
        .all(|word| hers.any(|her| alike(word, her)))
}

/// The word that silences her when said alone over her voice.
pub(crate) const STOP: &str = "dur";

/// How the words of hers that the recognizers take for [`STOP`] begin, folded: "durum", and "turu",
/// as T and D sound alike.
const LIKE_STOP: [&str; 2] = ["dur", "turu"];

/// What a word of hers that the recognizers take for "Nyx" holds, folded: "Netflix", "teknik",
/// "neyi eksik", "yüksek", "müzik".
const LIKE_NYX: [&str; 4] = ["nik", "x", "ks", "muzi"];

/// Whether `stop`, a [`STOP`] heard over her voice, was the user's and said alone: none of her
/// words sounds like it, free decoding wrote it too, and the words next to it are hers or nothing
/// it is sure of.
pub(crate) fn said_alone(stop: &Word, heard: &[Word], hers: &[String]) -> bool {
    const SURE: f32 = 0.5;
    /// Words of one sentence follow each other closer than this, in seconds.
    const NEAR: f64 = 0.3;
    let backed = |word: &Word| {
        word.word == STOP
            && word.confidence >= SURE
            && word.end > stop.start
            && word.start < stop.end
    };
    let mut beside = heard.iter().filter(|word| {
        word.confidence >= SURE
            && word.end > stop.start - NEAR
            && word.start < stop.end + NEAR
            && word.word != "[unk]"
    });
    !hers
        .iter()
        .any(|word| LIKE_STOP.iter().any(|like| word.starts_with(like)))
        && heard.iter().any(backed)
        && beside.all(|word| word.word == STOP || may_be_hers(&word.word, hers))
}

fn mostly_inside(word: &Word, from: f64, to: f64) -> bool {
    word.end.min(to) - word.start.max(from) > (word.end - word.start) / 2.0
}

/// Whether a "Nyx" the wake grammar heard `from` to `to` over her own voice was the user's. None of
/// `hers`, her words then, may be like it. Free decoding wrote "minik" for the name, unsure to sure,
/// and never for her echo. It is unsure of a garbled echo too ("atmosferdeki gaz" came out as "iki"
/// at 0.38), so besides [`backs_nyx`] any other word there must begin or end like the name.
pub(crate) fn calls_over_her(heard: &[Word], from: f64, to: f64, hers: &[String]) -> bool {
    let there = |test: fn(&str) -> bool| {
        heard
            .iter()
            .any(|word| mostly_inside(word, from, to) && test(&word.word))
    };
    let named = |word: &str| {
        word.starts_with(['n', 'm']) || ["ks", "x"].iter().any(|end| word.ends_with(end))
    };
    !hers
        .iter()
        .any(|word| LIKE_NYX.iter().any(|like| word.contains(like)))
        && (there(|word| word == "minik") || there(named) && backs_nyx(heard, from, to, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folded(text: &str) -> Vec<String> {
        fold(text)
    }

    #[test]
    fn words_fold_to_plain_letters_with_their_suffixes() {
        assert_eq!(
            folded("Işıkları AÇTIM; İstanbul'da, Ankara’dır!"),
            ["isiklari", "actim", "istanbulda", "ankaradir"]
        );
        assert_eq!(folded("i\u{307}stanbul"), ["istanbul"]);
        assert!(folded(" … !").is_empty());
    }

    #[test]
    fn only_her_own_words_may_be_her_echo() {
        let hers = folded("Işıkları kapattım, başka bir şey ister misin?");
        assert!(may_be_hers("ışıkları kapattı", &hers));
        assert!(may_be_hers("", &hers), "nothing was said");
        assert!(may_be_hers("ışıkları bir şey", &hers), "words are lost");
        assert!(!may_be_hers("kapat ışıkları", &hers), "not her order");
        assert!(!may_be_hers("ışıkları aç", &hers));
        assert!(!may_be_hers("bira", &hers), "three letters are chance");
        assert!(!may_be_hers("dur", &[]));
    }

    #[test]
    fn she_is_audible_until_her_echo_dies() {
        let start = Instant::now();
        let ms = |ms| start + Duration::from_millis(ms);
        let mut said = Said::new();
        assert!(!said.audible(ms(0)), "never spoke");
        said.end(ms(0));
        assert!(!said.audible(ms(0)), "an end without a beginning is none");
        said.begin("Merhaba.", ms(100));
        assert!(said.audible(ms(60_000)));
        said.end(ms(60_000));
        // A second end does not stretch the tail.
        said.end(ms(60_400));
        assert!(said.audible(ms(60_499)));
        assert!(!said.audible(ms(60_500)));
    }

    #[test]
    fn a_sound_is_held_against_the_sentences_around_it() {
        let start = Instant::now();
        let ms = |ms| start + Duration::from_millis(ms);
        let mut said = Said::new();
        assert!(said.words(ms(0), ms(1)).is_empty());
        for (at, line) in [(0, "Bir."), (1000, "İki."), (2000, "Üç."), (3000, "Dört.")] {
            said.begin(line, ms(at));
        }
        assert_eq!(said.words(ms(2100), ms(2300)), ["iki", "uc"]);
        assert_eq!(said.words(ms(2900), ms(3100)), ["iki", "uc", "dort"]);
        assert_eq!(said.words(ms(500), ms(600)), ["bir"]);
        said.end(ms(4000));
        assert_eq!(said.words(ms(4100), ms(4200)), ["uc", "dort"], "her tail");
        for i in 0..100 {
            said.begin("Söz.", ms(5000 + i));
        }
        assert_eq!(said.lines.len(), KEPT);
    }

    #[test]
    fn a_command_that_goes_on_after_she_is_cut_is_the_user_s() {
        let start = Instant::now();
        let ms = |ms| start + Duration::from_millis(ms);
        let mut said = Said::new();
        said.begin("Işıkları kapattım.", ms(0));
        let rest = |said: &Said, heard, at: u64| said.rest(heard, ms(900), Some(ms(at)));
        assert!(rest(&said, "ışıkları kapat", 5000), "she still speaks");
        said.end(ms(1800));
        assert!(rest(&said, "kapattı", 1700), "her last word before the cut");
        assert!(rest(&said, "kapattı", 2000), "and its echo");
        assert!(
            !rest(&said, "ışıkları kapat", 2300),
            "her words, said later"
        );
        assert!(!rest(&said, "ışığı kapat", 1700), "not her words");
        assert!(said.rest("kapattı", ms(900), None), "no word was timed");
    }

    fn timed(words: &[(&str, f32, f64, f64)]) -> Vec<Word> {
        words
            .iter()
            .map(|&(word, confidence, start, end)| Word {
                word: word.to_owned(),
                confidence,
                start,
                end,
            })
            .collect()
    }

    #[test]
    fn dur_counts_over_her_voice_only_when_said_alone() {
        let hers = fold("Yarın öğleden sonra yağmur bekleniyor.");
        let alone = |heard: &[(&str, f32, f64, f64)]| {
            said_alone(&timed(&[(STOP, 1.0, 1.0, 1.2)])[0], &timed(heard), &hers)
        };
        assert!(alone(&[("dur", 0.96, 1.0, 1.2)]));
        // Her own words around it, garbled or not, are not the user's.
        assert!(alone(&[
            ("yağmurun", 0.9, 0.5, 1.0),
            ("dur", 0.6, 1.0, 1.2),
            ("bekle", 0.8, 1.2, 1.5),
            ("kırgın", 0.3, 1.2, 1.4),
        ]));
        // A word of a sentence: "müziği durdur", "biraz dur", "dur artık".
        assert!(!alone(&[
            ("müziği", 0.98, 0.7, 1.0),
            ("durdur", 0.99, 1.0, 1.36)
        ]));
        assert!(!alone(&[("biraz", 1.0, 0.65, 1.0), ("dur", 0.8, 1.0, 1.2)]));
        assert!(!alone(&[
            ("dur", 1.0, 1.0, 1.2),
            ("artık", 0.99, 1.25, 1.6)
        ]));
        // One said well after another sentence is alone again.
        assert!(alone(&[("biraz", 1.0, 0.2, 0.6), ("dur", 0.8, 1.0, 1.2)]));
        // Free decoding has to write it, there and with some certainty.
        assert!(!alone(&[]));
        assert!(!alone(&[("dur", 0.4, 1.0, 1.2)]));
        assert!(!alone(&[("dur", 0.9, 2.0, 2.2)]));
    }

    #[test]
    fn dur_like_a_word_of_hers_is_her_echo() {
        let heard = timed(&[(STOP, 0.99, 1.0, 1.3)]);
        let stopped = |hers: &str| said_alone(&heard[0], &heard, &fold(hers));
        for hers in [
            "Müziği durdurdum.",
            "Uzmanlar durumun değiştiğini söylüyor.",
            "Bir turu bir yıl sürer.",
        ] {
            assert!(!stopped(hers), "{hers}");
        }
        assert!(stopped("Türkiye'nin başkenti Ankara'dır."));
    }

    #[test]
    fn nyx_over_her_voice_needs_a_word_like_her_name_and_none_of_hers() {
        let calls = |heard: &[(&str, f32, f64, f64)], hers: &str| {
            calls_over_her(&timed(heard), 1.0, 1.4, &fold(hers))
        };
        let weather = "Yarın öğleden sonra yağmur bekleniyor.";
        // What free decoding made of the name over a quiet echo.
        for heard in [
            ("müzik", 0.23, 1.0, 1.4),
            ("nike", 0.37, 0.98, 1.34),
            ("mi", 0.13, 1.0, 1.21),
            ("lüks", 0.36, 1.0, 1.35),
            ("niks", 0.95, 1.0, 1.4),
            ("minik", 0.94, 1.0, 1.36),
        ] {
            assert!(calls(&[heard], weather), "{heard:?}");
            for hers in [
                "Merhaba, ben Niks.",
                "Netfliks'te yeni bir dizi var.",
                "Teknik destek ekibi onayladı.",
                "En yüksek sıcaklık on derece.",
                "Müziği açtım.",
            ] {
                assert!(!calls(&[heard], hers), "{heard:?} over {hers}");
            }
        }
        // Her own sentence before the name is no talk that makes it unlikely.
        let hers = ("yağmur", 0.98, 0.3, 0.95);
        assert!(calls(&[hers, ("müzik", 0.23, 1.0, 1.4)], weather));
        // Her echo it is unsure of, or sure of, or too short to hold a word.
        assert!(!calls(&[("iki", 0.38, 1.05, 1.3)], weather));
        assert!(!calls(&[("müzik", 0.98, 1.0, 1.4)], weather));
        assert!(!calls(&[("içmek", 0.39, 0.8, 1.15)], weather));
        assert!(!calls(&[], weather));
    }
}
