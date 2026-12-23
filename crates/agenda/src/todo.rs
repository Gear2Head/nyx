//! Which sentences are about the to-do list, whose items have no time: "yapılacaklara süt
//! almayı ekle", "listemde ne var", "süt almayı yaptım".

use crate::phrase::{MAX_SAID, wants_reminder};

/// What a sentence asks of the to-do list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Task {
    /// [`crate::Agenda::add_todo`]; ask what to add when empty.
    Add(String),
    /// [`crate::Agenda::todos`], spoken by [`crate::todos`].
    List,
    /// [`crate::Agenda::tick`] with these words. With no list named ("süt almayı yaptım"),
    /// [`crate::Cancelled::Nothing`] means the sentence was not about the list.
    Tick(String),
}

/// The list, with its ending; "yapılacaklar" before one of these goes with it.
const LIST: &[&str] = &[
    "listeme",
    "listeye",
    "listem",
    "listemde",
    "listede",
    "listemden",
    "listeden",
    "listemi",
    "listeyi",
];
/// Other lists, which are not this one.
const OTHER: &[&str] = &[
    "calma", "sarki", "muzik", "parca", "album", "izleme", "okuma", "engel", "bekleme", "spotify",
];
const ADD: &[&str] = &[
    "ekle",
    "ekler",
    "eklesene",
    "ekleyin",
    "ekleyebilir",
    "yaz",
    "yazar",
    "yazsana",
    "yazabilir",
    "koy",
    "koyar",
    "koysana",
    "koyabilir",
    "kaydet",
];
/// Ticking an item of a named list.
const TICK: &[&str] = &[
    "sil",
    "siler",
    "silsene",
    "silebilir",
    "cikar",
    "cikarir",
    "cikarabilir",
    "kaldir",
    "isaretle",
    "isaretler",
    "tamamla",
];
/// Ticking with or without the list named.
const DID: &[&str] = &["yaptim", "tamamladim", "hallettim", "bitirdim"];
const ASK: &[&str] = &[
    "ne", "neler", "neleri", "nedir", "var", "oku", "soyle", "goster", "say",
];
const POLITE: &[&str] = &["lutfen", "misin", "musun", "misiniz", "bana", "sunu"];

/// What `text` asks of the list, if it is about it. Ask this before [`crate::parse`] and
/// [`crate::Agenda::cancel`]. A sentence that wants a reminder is never about the list.
pub fn task(text: &str) -> Option<Task> {
    if text.chars().take(MAX_SAID + 1).count() > MAX_SAID || wants_reminder(text) {
        return None;
    }
    // Each word as said and as compared.
    let mut words: Vec<(&str, String)> = text
        .split_whitespace()
        .map(|raw| (raw, nyx_intent::fold(&raw.replace(['\'', '’'], ""))))
        .filter(|(_, word)| !word.is_empty())
        .collect();
    let polite = |word: &(&str, String)| POLITE.contains(&word.1.as_str());
    while words.last().is_some_and(polite) {
        words.pop();
    }
    while words.first().is_some_and(polite) {
        words.remove(0);
    }
    let whole = words.len();
    let all = |w: &str| w.starts_with("yapilacaklar");
    // Takes the words that name the list.
    let mut kept: Vec<(&str, String)> = Vec::new();
    for (i, (raw, word)) in words.iter().enumerate() {
        let before = i.checked_sub(1).map_or("", |i| words[i].1.as_str());
        let next = words.get(i + 1).map_or("", |w| w.1.as_str());
        let named = LIST.contains(&word.as_str())
            || all(word)
            || (word.starts_with("liste") && (before == "yapilacak" || all(before)))
            || (word == "yapilacak" && next.starts_with("liste"));
        if !named {
            kept.push((raw, word.clone()));
        }
    }
    let listed = kept.len() < whole;
    if listed
        && kept
            .iter()
            .any(|(_, w)| OTHER.iter().any(|o| w.starts_with(o)))
    {
        return None;
    }
    let is = |word: Option<&(&str, String)>, list: &[&str]| {
        word.is_some_and(|w| list.contains(&w.1.as_str()))
    };
    let rest = |words: &[(&str, String)]| {
        let said: Vec<&str> = words
            .iter()
            .filter(|(_, w)| !["olarak", "yapildi", "diye"].contains(&w.as_str()))
            .map(|(raw, _)| *raw)
            .collect();
        let said = said.join(" ");
        said.trim_matches(|c: char| ",.;:!?…-".contains(c) || c.is_whitespace())
            .to_owned()
    };
    // The verb is said last, or first: "ekle süt almayı".
    let verb = |list: &[&str]| {
        if is(kept.last(), list) {
            Some(&kept[..kept.len() - 1])
        } else if is(kept.first(), list) {
            Some(&kept[1..])
        } else {
            None
        }
    };
    if let Some(words) = verb(DID) {
        let said = rest(words);
        return (listed || !said.is_empty()).then_some(Task::Tick(said));
    }
    if !listed {
        return None;
    }
    if let Some(words) = verb(ADD) {
        return Some(Task::Add(rest(words)));
    }
    if let Some(words) = verb(TICK) {
        return Some(Task::Tick(rest(words)));
    }
    let asked = kept.iter().any(|(_, w)| ASK.contains(&w.as_str()));
    asked.then_some(Task::List)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_about_the_list() {
        let add = |t: &str| Some(Task::Add(t.to_owned()));
        let tick = |t: &str| Some(Task::Tick(t.to_owned()));
        for (text, want) in [
            ("Yapılacaklara süt almayı ekle", add("süt almayı")),
            ("listeme fatura öde yaz", add("fatura öde")),
            ("yapılacaklar listeme süt ekle lütfen", add("süt")),
            ("Süt almayı listeme ekler misin?", add("Süt almayı")),
            ("listeme ekle", add("")),
            (
                "listeme süt ve ekmek ekleyebilir misin",
                add("süt ve ekmek"),
            ),
            ("yapılacaklarım ne", Some(Task::List)),
            ("yapılacaklar listemde neler var", Some(Task::List)),
            ("listemi oku", Some(Task::List)),
            ("süt almayı yaptım", tick("süt almayı")),
            ("süt almayı listeden sil", tick("süt almayı")),
            ("listemden faturayı çıkar", tick("faturayı")),
            (
                "yapılacaklardan süt almayı yapıldı olarak işaretle",
                tick("süt almayı"),
            ),
            // Not the list's.
            ("süt almayı hatırlat", None),
            ("listeme annemi aramayı ekle ve hatırlat", None),
            ("bu şarkıyı listeme ekle", None),
            ("çalma listeme ekle", None),
            ("listeme ekleme", None),
            ("yaptım", None),
            ("yarın 9'da toplantı", None),
            ("ışığı kapat", None),
            ("", None),
        ] {
            assert_eq!(task(text), want, "{text:?}");
        }
        assert_eq!(task(&"listeme süt ekle ".repeat(100)), None);
    }
}
