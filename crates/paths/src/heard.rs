//! What speech recognition makes of "klasör", of a kind of file and of "the one just made".

use std::path::PathBuf;

use crate::{
    index::{alias, words},
    resolve::ends,
    text::DOCUMENTS,
};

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

/// `said`, a file's name with the kind at its end, with that kind as a file has it: speech
/// recognition writes "rapor pdfini" and "rapor pdf ini" for "rapor pdf'ini", and a "belge" of a
/// kind is a file of it. `None` when there is nothing to mend.
pub fn spoken_kind(said: &str) -> Option<String> {
    let mut words: Vec<String> = said.split_whitespace().map(str::to_owned).collect();
    let last = nyx_intent::fold(&words.pop()?);
    let before = nyx_intent::fold(words.last().map_or("", String::as_str));
    let before = before.rsplit(' ').next().unwrap_or_default();
    let document = DOCUMENTS.contains(&before);
    if (document || before == "word") && last.strip_prefix("belge").is_some_and(ends) {
        words.push("dosyası".into());
    } else if !(document && ends(&last)) {
        // "rapor.pdfini" is one word up to here.
        let (name, last) = last.rsplit_once(' ').unwrap_or(("", &last));
        let kind = DOCUMENTS.iter().find(|kind| {
            last.strip_prefix(**kind)
                .is_some_and(|ending| !ending.is_empty() && ends(ending))
        })?;
        if !name.is_empty() {
            words.push(name.to_owned());
        }
        words.push((*kind).to_owned());
    }
    Some(words.join(" "))
}

/// A form of "oluştur" that tells of something made, not an order to make it.
pub(crate) fn made(word: &str) -> bool {
    word.starts_with("olusturdu") || word.starts_with("olusturul")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_without_its_apostrophe_is_mended_and_nothing_else() {
        for (said, mended) in [
            ("Özet pdfini", "Özet pdf"),
            ("rapor PDF ini", "rapor pdf"),
            ("rapor pdfi", "rapor pdf"),
            ("rapor pdf i", "rapor pdf"),
            ("rapor pdfsini", "rapor pdf"),
            ("rapor pdfyi", "rapor pdf"),
            ("rapor pdfinde", "rapor pdf"),
            ("rapor pdfindeki", "rapor pdf"),
            ("rapor pdf inde", "rapor pdf"),
            ("rapor.pdfini", "rapor pdf"),
            ("rapor docxunu", "rapor docx"),
            ("rapor docu", "rapor doc"),
            ("rapor word belgesini", "rapor word dosyası"),
            ("rapor pdf belgesinde", "rapor pdf dosyası"),
            ("pdfini", "pdf"),
        ] {
            let got = spoken_kind(said).map(|got| got.to_lowercase());
            assert_eq!(got, Some(mended.to_lowercase()), "{said}");
        }
        for said in [
            "",
            "rapor pdf",
            "rapor pdf'ini",
            "rapor pdf dosyasını",
            "rapor pdfleri",
            "rapor txti",
            "rapor doktoru",
            "nüfus belgesini",
            "word belgeselini",
            "word belgemi",
            "evin i",
        ] {
            assert_eq!(spoken_kind(said), None, "{said}");
        }
    }
}
