//! What speech recognition makes of "klasör" and of "the one just made".

use std::path::PathBuf;

use crate::index::{alias, words};

/// Whisper's "klasör", and whether the word is also a real one that may be meant as said.
const MISHEARD: &[(&str, bool)] = &[
    ("classroom", true),
    ("cluster", true),
    ("klaser", false),
    ("closor", false),
];
/// The endings "klasör" takes, folded and with "i" written as "u".
const ENDINGS: &[&str] = &[
    "", "u", "a", "e", "um", "umu", "un", "unu", "una", "une", "unde", "unda", "undeki", "undaki",
    "unden", "undan", "de", "da", "deki", "daki", "den", "dan", "ler", "leru", "lerunu",
];

/// The folded `word` as "klasor" with its ending, when it is a mishearing of it; then whether it
/// is also a real word.
pub(crate) fn klasor(word: &str) -> Option<(String, bool)> {
    MISHEARD.iter().find_map(|&(heard, real)| {
        let ending = word.strip_prefix(heard)?.replace('i', "u");
        ENDINGS
            .contains(&ending.as_str())
            .then(|| (format!("klasor{ending}"), real))
    })
}

/// `text` with its misheard "klasör"s mended, or `None` when it has none. A real word such as
/// "classroom" is only mended where it can hardly be meant: with the ending of "X klasörünü", or
/// right after a chosen folder's name. "Google Classroom'u aç" stays as it is.
pub fn repair(text: &str, roots: &[PathBuf]) -> Option<String> {
    let names: Vec<String> = roots
        .iter()
        .filter_map(|root| root.file_name()?.to_str())
        .flat_map(|name| {
            words(name)
                .pop()
                .into_iter()
                .chain(alias(name).map(str::to_owned))
        })
        .collect();
    let mut before = String::new();
    let mut mended = false;
    let out: Vec<String> = text
        .split_whitespace()
        .map(|token| {
            // With the apostrophe's ending, which folding would drop.
            let whole = nyx_intent::fold(&token.replace(['\'', '’'], ""));
            let fixed = klasor(&whole).filter(|(fixed, real)| {
                !real
                    || (fixed.len() >= "klasorunu".len() && fixed.starts_with("klasorun"))
                    || names.contains(&before)
            });
            before = nyx_intent::fold(token);
            match fixed {
                Some((fixed, _)) => {
                    mended = true;
                    fixed
                }
                None => token.to_owned(),
            }
        })
        .collect();
    mended.then(|| out.join(" "))
}

/// A form of "oluştur" that tells of something made, not an order to make it.
pub(crate) fn made(word: &str) -> bool {
    word.starts_with("olusturdu") || word.starts_with("olusturul")
}
