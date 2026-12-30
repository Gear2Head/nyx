//! English sentences, while English is the chosen language: each is turned into the Turkish one the
//! rules know (`nyx-english`) before anything looks at it, so all that is checked for Turkish is
//! checked for it as well. One that is no sentence of those is only ever talk: no rule sees it, no
//! model may make a command of it, and a cloud gets it only when it surely just asks something about
//! the world.

use std::borrow::Cow;
use std::{cell::RefCell, collections::VecDeque};

use nyx_english::HELD;
use nyx_lang::Language;

use crate::{agenda::Wish, language};

/// The most sentences kept to be shown and logged as they were said.
const MAX_READ: usize = 16;

/// A sentence as it was said and as the rules got it.
struct Read {
    said: String,
    turkish: String,
    /// Some of it is the user's own words, which nothing judged.
    free: bool,
}

#[derive(Default)]
struct State {
    read: VecDeque<Read>,
    /// The latest one nothing knew, with and without her name before it.
    unread: [String; 2],
    /// A line of hers that is not to be put into English.
    as_is: String,
    /// The latest lines that were, whatever name or file stands in them.
    made: VecDeque<String>,
    /// What [`HELD`] stands for in the latest sentence that has it.
    held: String,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// What she waits for as a sentence comes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Nothing,
    /// An answer, or a new sentence instead.
    Question,
    /// What a reminder or the list is about: any words.
    Words,
    /// Words that are taken letter by letter: a file's name, a text to translate.
    Letters,
}

pub fn on() -> bool {
    language::current() == Language::English
}

/// `said` as the rules read it, with her name still before it: as it is in Turkish, and in English
/// also when nothing knows it, which [`unread`] tells then.
pub fn heard(said: &str, open: Open) -> String {
    if !on() || !said.chars().any(char::is_alphanumeric) {
        return said.to_owned();
    }
    let said = said.trim();
    let (name, rest) = name(said);
    let known = |turkish: String, free: bool| {
        let whole = format!("{name}{turkish}");
        STATE.with_borrow_mut(|s| {
            s.unread = Default::default();
            for (turkish, said) in [(&turkish, rest), (&whole, said)] {
                s.read.retain(|r| r.turkish != *turkish);
                s.read.push_front(Read {
                    said: said.to_owned(),
                    turkish: turkish.clone(),
                    free,
                });
            }
            s.read.truncate(MAX_READ);
        });
        whole
    };
    let answer = (open != Open::Nothing)
        .then(|| nyx_english::answer(rest))
        .flatten();
    let ends = |answer: &String| ["vazgeç", "hayır"].contains(&answer.as_str());
    let picks =
        |answer: &String| ends(answer) || answer.ends_with("inci") || answer.ends_with("üncü");
    match open {
        Open::Letters => {
            return match answer.filter(picks) {
                Some(answer) => known(answer, false),
                None => said.to_owned(),
            };
        }
        Open::Words => {
            if let Some(answer) = answer.filter(ends) {
                return known(answer, false);
            }
        }
        Open::Nothing | Open::Question => {
            if let Some(answer) = answer {
                return known(answer, false);
            }
        }
    }
    if let Some(read) = nyx_english::read(rest) {
        if let Some(held) = read.held {
            STATE.with_borrow_mut(|s| s.held = held);
        }
        return known(read.turkish, read.free);
    }
    if open == Open::Words {
        STATE.with_borrow_mut(|s| rest.clone_into(&mut s.held));
        return known(HELD.to_owned(), true);
    }
    STATE.with_borrow_mut(|s| s.unread = [said.to_owned(), rest.to_owned()]);
    said.to_owned()
}

/// Her name at the beginning of `said`, and what follows it.
fn name(said: &str) -> (&str, &str) {
    let mut at = 0;
    for word in ["hey", "nyx"] {
        let rest = &said[at..];
        let first = rest.split_whitespace().next().unwrap_or_default();
        if nyx_intent::fold(first) == word {
            let next = rest[first.len()..].trim_start();
            at = said.len() - next.len();
        } else if word == "nyx" {
            return ("", said);
        }
    }
    if at == said.len() {
        ("", said)
    } else {
        said.split_at(at)
    }
}

/// Whether `text` is English that nothing knows, so that no Turkish rule may look at it.
pub fn unread(text: &str) -> bool {
    let text = text.trim();
    on() && !text.is_empty() && STATE.with_borrow(|s| s.unread.iter().any(|said| said == text))
}

/// Whether nothing here can tell that `text` is not private: English is chosen, and it is no
/// sentence of the rules, or one with words of the user's in it, and not surely a question about the
/// world.
pub fn unjudged(text: &str) -> bool {
    let text = text.trim();
    on() && !nyx_english::public(text)
        && !STATE.with_borrow(|s| s.read.iter().any(|r| !r.free && r.turkish == text))
}

/// `text` as it was said, for what is shown, logged and remembered.
pub fn original(text: &str) -> String {
    let known = |s: &State| {
        let read = s.read.iter().find(|r| r.turkish == text.trim())?;
        Some(read.said.clone())
    };
    on().then(|| STATE.with_borrow(known))
        .flatten()
        .unwrap_or_else(|| text.to_owned())
}

/// `line`, shown next, is no reply of hers but a translation, a file's text or Kübra's: it stays as
/// it is.
pub fn as_is(line: &str) {
    STATE.with_borrow_mut(|s| line.clone_into(&mut s.as_is));
}

/// Whether `line` is the one [`as_is`] was told of.
pub fn stays(line: &str) -> bool {
    STATE.with_borrow(|s| !line.is_empty() && s.as_is == line)
}

/// `line` is shown: another one than [`as_is`] was told of ends that.
pub fn shown(line: &str) {
    STATE.with_borrow_mut(|s| {
        if s.as_is != line {
            s.as_is.clear();
        }
    });
}

/// `line`, a reply of hers, in the chosen language. One the English side does not know stays
/// Turkish, whole.
pub fn reply(line: &str) -> Cow<'_, str> {
    let known = on() && !stays(line);
    match known.then(|| nyx_english::reply(line)).flatten() {
        Some(english) => {
            STATE.with_borrow_mut(|s| {
                if !s.made.contains(&english) {
                    s.made.push_front(english.clone());
                    s.made.truncate(MAX_READ);
                }
            });
            english.into()
        }
        None => line.into(),
    }
}

/// The language `line` is to be read out in.
pub fn spoken(line: &str) -> Language {
    let made = || STATE.with_borrow(|s| s.made.iter().any(|made| made == line));
    if on() && (made() || nyx_english::spoken(line)) {
        Language::English
    } else {
        Language::Turkish
    }
}

/// Whether nothing more has to be waited for after `text`; on the engine's thread.
pub fn whole(text: &str) -> bool {
    nyx_english::whole_sentence(name(text.trim()).1)
}

/// Whether `text` breaks off, in the chosen language; on the engine's thread.
pub fn unfinished(text: &str) -> bool {
    if on() {
        nyx_english::unfinished(text)
    } else {
        nyx_intent::unfinished(text)
    }
}

/// Whether `text` only ends a dictation.
pub fn ends_dictation(text: &str) -> bool {
    const ENDS: &[&str] = &[
        "stop dictation",
        "stop dictating",
        "end dictation",
        "finish dictation",
    ];
    on() && ENDS.contains(&nyx_intent::fold(text).as_str())
}

/// Whether `text` only asks for the last dictated text once more.
pub fn pastes_again(text: &str) -> bool {
    const ASKS: &[&str] = &[
        "paste my last dictation",
        "paste the last dictation",
        "paste that again",
    ];
    on() && ASKS.contains(&nyx_intent::fold(text).as_str())
}

/// Whether `text` seems to hold a code the way English says one.
pub fn secret(text: &str) -> bool {
    on() && nyx_english::secret(text)
}

/// Puts the user's own words back into what a reminder or the list is asked for.
pub fn put_back(wish: Wish) -> Wish {
    if !on() {
        return wish;
    }
    let held = STATE.with_borrow(|s| s.held.clone());
    wish.with_words(&|text| text.replace(HELD, &held), &|item| {
        if item == HELD {
            nyx_english::items(&held)
        } else {
            vec![item.replace(HELD, &held)]
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turkish_is_left_as_it_is() {
        for text in ["Işıkları kapat.", "turn off the lights", "yes"] {
            assert_eq!(heard(text, Open::Question), text);
            assert!(!unread(text) && !unjudged(text) && !secret(text), "{text}");
            assert_eq!(original(text), text);
        }
    }

    #[test]
    fn an_english_sentence_is_the_turkish_one_and_is_shown_as_said() {
        language::test(Language::English);
        assert_eq!(
            heard("Turn off the lights.", Open::Nothing),
            "ışıkları kapat"
        );
        assert_eq!(original("ışıkları kapat"), "Turn off the lights.");
        assert!(!unjudged("ışıkları kapat"));
        assert_eq!(
            heard("Hey Nyx, turn off the lights", Open::Nothing),
            "Hey Nyx, ışıkları kapat"
        );
        assert_eq!(heard("yes please", Open::Question), "evet");
        // Without a question a yes is nothing.
        heard("yes please", Open::Nothing);
        assert!(unread("yes please"));
        // Words of the user's own were judged by nobody.
        assert!(unjudged(&heard("google my rash", Open::Nothing)));
        assert!(unjudged("my doctor called") && unjudged("ışıkları kapattım"));
    }

    #[test]
    fn what_is_taken_letter_by_letter_stays() {
        language::test(Language::English);
        assert_eq!(
            heard("turn off the lights", Open::Letters),
            "turn off the lights"
        );
        assert!(!unread("turn off the lights"));
        assert_eq!(heard("never mind", Open::Letters), "vazgeç");
        assert_eq!(heard("call mum on Monday", Open::Words), HELD);
    }
}
