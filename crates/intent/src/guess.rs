//! "Did you mean": the whole commands a sentence heard wrongly or in part may have been. The
//! sentence is compared, sound by sound, with every sentence Nyx knows; the caller asks before
//! it runs one.

use std::{collections::HashMap, iter, sync::PoisonError};

use crate::{
    Intents, MAX_INPUT, Match, REPAIRABLE, Slot, slots,
    sound::{Cut, Heard, NAMES, same_word, sounds},
    text,
};

/// What a guess may do beside what a repair may: nothing that cuts a radio, stops, cancels or
/// makes files.
const ALSO_GUESSED: &[&str] = &[
    "assistant.time",
    "media.next",
    "media.pause",
    "media.play",
    "media.prev",
    "mode.game",
    "mode.music",
    "mode.off",
    "mode.screen",
    "spotify.playlist",
    "volume.down",
    "volume.set",
    "volume.up",
];
/// A sentence with one of these asks, wonders or points at something said before; it is no order
/// heard in part.
const ASKING: &[&str] = &[
    "mi", "mu", "ne", "neden", "niye", "nicin", "nasil", "kim", "nerede", "nereye", "hangi", "onu",
    "bunu", "sunu",
];
/// A heard word, and what a guess then must not do: the opposite, or the same to another thing. A
/// word of four letters or more also counts with an ending ("kapatır").
const OPPOSITES: &[(&[&str], &[&str])] = &[
    (
        &["kapa", "sondur"],
        &[
            "app.open",
            "bluetooth.on",
            "light.on",
            "media.play",
            "mode.game",
            "mode.music",
            "mode.screen",
            "spotify.play",
            "spotify.playlist",
            "wifi.on",
        ],
    ),
    (
        &["ac", "acin", "acsana", "yak", "yaksana"],
        &[
            "light.down",
            "light.off",
            "media.pause",
            "mode.off",
            "screen.down",
            "volume.down",
        ],
    ),
    (
        &["artir", "arttir", "yukselt", "cogalt"],
        &["light.down", "screen.down", "volume.down"],
    ),
    (
        &["azalt", "kis", "kissana", "dusur", "indir", "alcalt"],
        &["light.up", "screen.up", "volume.up"],
    ),
    (
        &["durdur", "duraklat", "beklet", "bitir"],
        &["media.play", "mode.game", "mode.music", "mode.screen"],
    ),
    (&["baslat"], &["media.pause", "mode.off"]),
    (&["sonraki", "siradaki"], &["media.prev"]),
    (&["onceki"], &["media.next"]),
    (
        &["sus", "sustur"],
        &[
            "media.play",
            "mode.music",
            "spotify.play",
            "spotify.playlist",
            "volume.up",
        ],
    ),
    (
        &["ses", "sesi"],
        &[
            "light.brightness",
            "light.color",
            "light.down",
            "light.off",
            "light.on",
            "light.up",
            "screen.brightness",
            "screen.down",
            "screen.up",
        ],
    ),
    (
        &["isik", "isig", "lamba", "parlak"],
        &["volume.down", "volume.set", "volume.up"],
    ),
];
/// A longer sentence is talk, not a short order heard wrongly.
const MAX_WORDS: usize = 12;
const MAX_GUESSES: usize = 3;
const MAX_HISTORY: usize = 200;
/// The most candidates the rules are asked about.
const MAX_TRIED: usize = 40;
/// How far a candidate may be, a heard sound: to be asked before a model is tried, and at all.
const STRONG: f32 = 0.13;
const WEAK: f32 = 0.2;
/// How far an app's or a scene's name may be from where it was heard, a sound of the name.
const NAMED: f32 = 0.2;
/// What a lost beginning or end costs.
const CUT: f32 = 0.4;
/// The part of a candidate that must have been heard, and the fewest sounds.
const HEARD: f32 = 0.45;
const MIN_HEARD: usize = 5;
/// What each run of a sentence in the history takes off, to order equals.
const RUN: f32 = 0.001;
const MAX_RUNS: u32 = 10;

/// A command that may have been meant.
#[derive(Debug, Clone, PartialEq)]
pub struct Guess {
    /// Its `score` is 1 less the distance of the sentence.
    pub found: Match,
    /// The sentence to show.
    pub text: String,
    /// Close enough to ask before a model is tried.
    pub strong: bool,
}

/// The sounds of a table phrase around its placeholder, if it has one. Made once; what fills the
/// placeholder is added on each call, as `set_query_values` changes it.
pub(crate) struct Form {
    before: Vec<char>,
    after: Vec<char>,
}

impl Form {
    fn new(phrase: &str) -> Self {
        match phrase.split_once('{').and_then(|(before, rest)| {
            let (_, after) = rest.split_once('}')?;
            Some((before, after))
        }) {
            Some((before, after)) => Self {
                before: form(before),
                after: form(after),
            },
            None => Self {
                before: form(phrase),
                after: Vec::new(),
            },
        }
    }

    /// The sounds with `value` in the placeholder, into `out`.
    fn fill(&self, value: &[char], out: &mut Vec<char>) {
        out.clear();
        for &c in self.before.iter().chain(value).chain(&self.after) {
            // As `sounds` has it for one long word.
            if out.last() != Some(&c) {
                out.push(c);
            }
        }
    }
}

/// What was heard, as far as candidates need it.
struct Said {
    sounds: Vec<char>,
    /// The sounds of each word that is no filler.
    each: Vec<Vec<char>>,
    /// Words that are no filler.
    words: usize,
    color: Option<[u8; 3]>,
    /// The words of the heard level, as they were said.
    level: Option<String>,
    /// What a heard verb rules out.
    against: Vec<&'static str>,
}

/// The sounds of `sentence` without its filler words.
fn form(sentence: &str) -> Vec<char> {
    let words = text::words(sentence, false);
    let kept: String = words
        .iter()
        .filter(|w| !text::key_token(w).is_empty())
        .map(String::as_str)
        .collect();
    sounds(&kept)
}

/// The sounds of each word of `sentence` that is no filler.
fn word_forms(sentence: &str) -> Vec<Vec<char>> {
    text::words(sentence, false)
        .iter()
        .filter(|w| !text::key_token(w).is_empty())
        .map(|w| sounds(w))
        .collect()
}

/// Whether the two sentences are the same word for word, but for slips and what was cut off at
/// either end. A whole order the table does not know ("oyunu kapat") is none of its own with a
/// word more or another one ("senkronizasyonu kapat").
fn word_for_word(heard: &[Vec<char>], said: &[Vec<char>]) -> bool {
    let last = heard.len().saturating_sub(1);
    let cut = |at: usize| match at {
        0 => Cut::Start,
        _ if at == last => Cut::End,
        _ => Cut::No,
    };
    heard.len() == said.len()
        && heard
            .iter()
            .zip(said)
            .enumerate()
            .all(|(at, (heard, said))| same_word(heard, said, cut(at)))
}

fn guessable(intent: &str) -> bool {
    REPAIRABLE.contains(&intent) || ALSO_GUESSED.contains(&intent)
}

/// What the verbs heard in `input` rule out.
fn against(input: &str) -> Vec<&'static str> {
    let words: Vec<String> = text::words(input, false)
        .iter()
        .map(|w| text::fold(w))
        .collect();
    let heard = |verb: &str| {
        words
            .iter()
            .any(|w| w == verb || verb.len() >= 4 && w.starts_with(verb))
    };
    OPPOSITES
        .iter()
        .filter(|(verbs, _)| verbs.iter().any(|verb| heard(verb)))
        .flat_map(|(_, against)| against.iter().copied())
        .collect()
}

fn color_name(color: [u8; 3]) -> Option<&'static str> {
    slots::COLORS.iter().find(|c| c.1 == color).map(|c| c.0)
}

impl Intents {
    /// The commands `input` may have been, best first, at most three that differ. `history` holds
    /// the sentences that ran before, with how often.
    pub fn guesses(&self, input: &str, history: &[(String, u32)]) -> Vec<Guess> {
        let Some(said) = self.said_for_guess(input) else {
            return Vec::new();
        };
        let history = &history[..history.len().min(MAX_HISTORY)];
        let runs: HashMap<String, u32> = history
            .iter()
            .map(|(sentence, runs)| (text::normalize(sentence), *runs))
            .collect();
        let mut near: Vec<(f32, f32, String, Option<&str>)> = Vec::new();
        let (words, each, against) = (said.words, said.each, said.against);
        let mut heard = Heard::new(said.sounds);
        let h = heard.len();
        let mut weigh = |heard: &mut Heard,
                         candidate: &[char],
                         sentence: &dyn Fn() -> String,
                         of| {
            let c = candidate.len();
            // Too little of it was heard, or too much was said beside it.
            if (h as f32) < HEARD * c as f32 || h.saturating_sub(c) as f32 * 0.5 > WEAK * h as f32 {
                return;
            }
            let far = heard.lost_ends(candidate, CUT) / h as f32;
            if far <= WEAK {
                let sentence = sentence();
                let ran = runs.get(&text::normalize(&sentence)).copied();
                let rank = far - RUN * ran.unwrap_or(0).min(MAX_RUNS) as f32;
                near.push((rank, far, sentence, of));
            }
        };
        let forms = self
            .forms
            .get_or_init(|| self.written.iter().map(|w| Form::new(&w.0)).collect());
        let colors: Vec<(&str, Vec<char>)> = match said.color {
            Some(heard) => color_name(heard).into_iter().collect(),
            None => slots::COLORS.iter().map(|c| c.0).collect::<Vec<_>>(),
        }
        .into_iter()
        .map(|c| (c, form(c)))
        .collect();
        let level = said.level.as_deref().map(|l| (l, form(l)));
        let mut queries: HashMap<u32, Vec<(&str, Vec<char>)>> = HashMap::new();
        let mut filled = Vec::new();
        for ((phrase, entry), known) in self.written.iter().zip(forms) {
            let e = &self.entries[*entry as usize];
            if !guessable(&e.intent) {
                continue;
            }
            let (slot, values): (&str, &[(&str, Vec<char>)]) = if phrase.contains("{color}") {
                ("{color}", &colors)
            } else if phrase.contains("{level}") {
                ("{level}", level.as_slice())
            } else if phrase.contains("{query}") {
                let values = queries.entry(*entry).or_insert_with(|| {
                    let allowed = e.allowed.as_ref().filter(|a| !a.free);
                    let mut values: Vec<&str> = allowed
                        .map(|a| a.map.values().map(String::as_str).collect())
                        .unwrap_or_default();
                    values.sort_unstable();
                    values.dedup();
                    // A name nobody said is not made up: "uygulamasını aç" is not the calculator.
                    // An app is also heard as its name is said ("lihnos").
                    values
                        .into_iter()
                        .flat_map(|v| {
                            let said = NAMES.iter().find(|n| n.0 == v).map_or(&[][..], |n| n.1);
                            iter::once(v)
                                .chain(said.iter().copied())
                                .map(move |heard_as| (v, form(heard_as)))
                        })
                        .filter(|v| heard.holds(&v.1, NAMED))
                        .collect()
                });
                ("{query}", values)
            } else {
                weigh(&mut heard, &known.before, &|| phrase.clone(), None);
                continue;
            };
            for (value, sounds) in values {
                known.fill(sounds, &mut filled);
                // A name put into a phrase is no order of another kind: "lütfen youtube aç" is read
                // as a search for "lütfen".
                let of = (slot == "{query}").then_some(e.intent.as_str());
                weigh(&mut heard, &filled, &|| phrase.replace(slot, value), of);
            }
        }
        // Making the sounds of the whole history anew cost as much as the table. Only those of
        // this history are kept, so a forgotten sentence goes with the next guess.
        let mut recalled = self.recalled.lock().unwrap_or_else(PoisonError::into_inner);
        let mut kept = HashMap::with_capacity(history.len());
        for (sentence, _) in history {
            if sentence.len() > MAX_INPUT {
                continue;
            }
            let sounds = recalled.remove(sentence).unwrap_or_else(|| form(sentence));
            weigh(&mut heard, &sounds, &|| sentence.clone(), None);
            kept.insert(sentence.clone(), sounds);
        }
        *recalled = kept;
        drop(recalled);
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut out: Vec<Guess> = Vec::new();
        for (_, far, sentence, of) in near.into_iter().take(MAX_TRIED) {
            let Some(mut found) = self.match_text(&sentence) else {
                continue;
            };
            let same = |g: &Guess| g.found.intent == found.intent && g.found.slots == found.slots;
            let intent = found.intent.as_str();
            if !guessable(intent)
                || of.is_some_and(|of| of != intent)
                || against.contains(&intent)
                || out.iter().any(same)
            {
                continue;
            }
            found.score = 1.0 - far;
            // A lone noun names no command.
            let strong = far <= STRONG && words > 1 && word_for_word(&each, &word_forms(&sentence));
            out.push(Guess {
                found,
                text: sentence,
                strong,
            });
            if out.len() == MAX_GUESSES {
                break;
            }
        }
        out
    }

    /// [`Self::guesses`] with a second hearing of the same sentence: what both point at goes first.
    /// The second alone is never strong.
    pub fn guesses_with(&self, input: &str, also: &str, history: &[(String, u32)]) -> Vec<Guess> {
        // A "not" either hearing caught holds for the sentence.
        if self.forbids(input) || self.forbids(also) {
            return Vec::new();
        }
        let mut out = self.guesses(input, history);
        // Without a safe first hearing there is nothing to back up.
        if also.is_empty() || self.said_for_guess(input).is_none() {
            return out;
        }
        let mut other = self.guesses(also, history);
        // The verb of the first hearing holds for the second one too.
        let against = against(input);
        other.retain(|g| !against.contains(&g.found.intent.as_str()));
        let same = |a: &Guess, b: &Guess| {
            a.found.intent == b.found.intent && a.found.slots == b.found.slots
        };
        out.sort_by_key(|g| !other.iter().any(|o| same(g, o)));
        for mut guess in other {
            if !out.iter().any(|g| same(g, &guess)) {
                guess.strong = false;
                out.push(guess);
            }
        }
        out.truncate(MAX_GUESSES);
        out
    }

    /// A "not" in `input`, also one cut short ("kapatm").
    pub fn forbids(&self, input: &str) -> bool {
        if input.len() > MAX_INPUT {
            return true;
        }
        text::words(input, false).iter().any(|word| {
            let folded = text::collapse(&text::fold_str(word));
            self.is_negative(&folded)
                // "kapama", "açmayın": verbs the table's roots do not cover.
                || OPPOSITES.iter().flat_map(|o| o.0).any(|verb| {
                    folded.strip_prefix(verb).is_some_and(|rest| {
                        ["ma", "me", "mi", "my"].iter().any(|m| rest.starts_with(m))
                    })
                })
                || ["m", "ma", "me"].iter().any(|end| {
                    folded.strip_suffix(end).is_some_and(|verb| {
                        verb.len() > 1
                            && self
                                .roots
                                .iter()
                                .any(|r| r.starts_with(verb) && r.len() <= verb.len() + 1)
                    })
                })
        })
    }

    /// `input` ready to compare, or `None` for what no guess may come of.
    fn said_for_guess(&self, input: &str) -> Option<Said> {
        if input.len() > MAX_INPUT || self.forbids(input) {
            return None;
        }
        let words = text::said(input);
        if words.len() > MAX_WORDS || words.iter().any(|w| w.0 == "ve" || w.0 == "ama") {
            return None;
        }
        let (raw, mut keys): (Vec<&str>, Vec<String>) = words
            .iter()
            .map(|w| (w.0.as_str(), text::key_token(&w.1)))
            .filter(|w| !w.1.is_empty() || ASKING.contains(&text::fold(w.0).as_str()))
            .unzip();
        if raw.iter().any(|w| ASKING.contains(&text::fold(w).as_str()))
            || keys.iter().any(|k| text::is_other_device(k))
        {
            return None;
        }
        // "yüz elli" is "yüzde elli" with its end lost.
        for i in 0..keys.len() {
            if keys[i] == "yuz" && slots::find_level(&keys[i + 1..]).is_some_and(|l| l.0 == 0) {
                keys[i] = "yuzd".into();
            }
        }
        let (sub, found, _) = slots::substitute(&keys);
        // Two colours or two levels are two requests.
        if slots::find_color(&sub).is_some()
            || slots::find_level(&sub).is_some()
            || self.owned(&sub)
        {
            return None;
        }
        let level = slots::find_level(&keys).map(|(at, len, _)| {
            (at..at + len)
                .map(|i| if keys[i] == "yuzd" { "yüzde" } else { raw[i] })
                .collect::<Vec<_>>()
                .join(" ")
        });
        let color = match found.get("color") {
            Some(Slot::Color(c)) => Some(*c),
            _ => None,
        };
        let sounds = form(input);
        // A verb alone ("kapat") says too little to tell what was meant.
        if sounds.len() < MIN_HEARD || matches!(&keys[..], [one] if self.roots.contains(one)) {
            return None;
        }
        Some(Said {
            against: against(input),
            sounds,
            each: word_forms(input),
            words: keys.len(),
            color,
            level,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_table_phrase_is_ruled_out_by_its_own_verb() {
        let intents = Intents::builtin();
        for (phrase, entry) in &intents.written {
            let intent = intents.entries[*entry as usize].intent.as_str();
            assert!(
                !guessable(intent) || !against(phrase).contains(&intent),
                "{phrase} [{intent}]"
            );
        }
    }
}
