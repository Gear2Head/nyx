//! Which sentences are about the to-do list, whose items have no time: "yapılacaklara süt
//! almayı ekle", "listemde ne var", "süt almayı yaptım".

use crate::phrase::{MAX_SAID, wants_reminder};

/// What a sentence asks of the to-do list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Task {
    /// [`crate::Agenda::add_todo`] for each of [`items`]; ask what to add when empty.
    Add(Vec<String>),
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

/// The most items one sentence adds.
pub const MAX_AT_ONCE: usize = 10;

/// Things to buy, folded. Only a run of these is surely several items: a comma or a "ve" alone may
/// be part of one task ("annemi ara ve randevu al", "Ali ve Ayşe'yi ara").
/// shortcut: a thing missing here keeps the sentence as one item; add it when that is noticed.
const GOODS: &str = "süt|ekmek|yumurta|peynir|beyaz peynir|kaşar|yoğurt|ayran|kefir|tereyağı|margarin|\
    zeytin|zeytinyağı|zeytin yağı|ayçiçek yağı|sıvı yağ|bal|reçel|tahin|pekmez|helva|çikolata|\
    bisküvi|kraker|cips|gofret|dondurma|kek|simit|poğaça|yufka|makarna|makarna sosu|pirinç|bulgur|\
    mercimek|nohut|fasulye|un|şeker|tuz|karabiber|pul biber|kimyon|nane|kekik|maya|sirke|salça|\
    domates salçası|ketçap|mayonez|sos|çay|kahve|su|maden suyu|soda|kola|gazoz|meyve suyu|domates|\
    salatalık|biber|patlıcan|patates|soğan|sarımsak|havuç|kabak|ıspanak|marul|maydanoz|dereotu|roka|\
    limon|elma|armut|muz|portakal|mandalina|çilek|karpuz|kavun|üzüm|şeftali|kiraz|avokado|mantar|\
    lahana|karnabahar|brokoli|pırasa|et|kıyma|tavuk|balık|sucuk|salam|sosis|pastırma|deterjan|\
    çamaşır suyu|yumuşatıcı|sabun|şampuan|diş macunu|diş fırçası|peçete|kağıt havlu|tuvalet kağıdı|\
    ıslak mendil|mendil|sünger|çöp poşeti|poşet|folyo|bebek bezi|kedi maması|köpek maması|kedi kumu|\
    pil|ampul";
/// Words that go before a thing: how much of it, or which.
const AMOUNT: &[&str] = &[
    "bir", "iki", "uc", "dort", "bes", "alti", "yedi", "sekiz", "dokuz", "on", "yarim", "ceyrek",
    "kilo", "kg", "gram", "litre", "lt", "paket", "kutu", "sise", "tane", "adet", "demet", "koli",
    "taze", "yagsiz",
];

/// The separate things in `said`: several only when all of it reads as a run of things to buy,
/// else `said` as one item. Empty and repeated ones are left out.
pub fn items(said: &str) -> Vec<String> {
    let edge = |c: char| ",.;:!?…-".contains(c) || c.is_whitespace();
    let said = said.trim_matches(edge);
    if said.is_empty() {
        return Vec::new();
    }
    split(said).unwrap_or_else(|| vec![said.to_owned()])
}

fn split(said: &str) -> Option<Vec<String>> {
    static KNOWN: std::sync::LazyLock<std::collections::HashSet<String>> =
        std::sync::LazyLock::new(|| GOODS.split('|').map(nyx_intent::fold).collect());
    // `None` is where one thing ends for sure: a comma or "ve".
    let mut words: Vec<Option<(&str, String)>> = Vec::new();
    for part in said.split([',', ';']) {
        for raw in part.split_whitespace() {
            let word = nyx_intent::fold(raw);
            words.push((word != "ve").then_some((raw, word)));
        }
        words.push(None);
    }
    let word = |i: usize| words.get(i).and_then(Option::as_ref);
    let (mut found, mut seen) = (Vec::new(), Vec::new());
    let mut i = 0;
    while i < words.len() {
        let Some((_, first)) = word(i) else {
            i += 1;
            continue;
        };
        // "süt ve bir de ekmek"
        if first == "bir" && word(i + 1).is_some_and(|w| w.1 == "de") {
            i += 2;
            continue;
        }
        let mut at = i;
        while word(at).is_some_and(|(_, w)| {
            AMOUNT.contains(&w.as_str()) || w.bytes().all(|b| b.is_ascii_digit())
        }) {
            at += 1;
        }
        let end = (1..=2).rev().map(|n| at + n).find(|&end| {
            let name: Option<Vec<&str>> =
                (at..end).map(|i| word(i).map(|w| w.1.as_str())).collect();
            name.is_some_and(|name| KNOWN.contains(&name.join(" ")))
        })?;
        let said: Vec<&str> = (i..end).filter_map(|i| word(i).map(|w| w.0)).collect();
        let said = said.join(" ");
        let folded = nyx_intent::fold(&said);
        if !seen.contains(&folded) {
            seen.push(folded);
            found.push(said.trim_end_matches(['.', '!', '?', '…']).to_owned());
        }
        i = end;
    }
    (!found.is_empty()).then_some(found)
}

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
        // There is one list, so "alışveriş listesi" is it.
        let shop = |w: &str| w == "alisveris" || w == "market";
        let named = LIST.contains(&word.as_str())
            || (shop(word) && (LIST.contains(&next) || next.starts_with("liste")))
            || (word.starts_with("liste") && shop(before))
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
        return Some(Task::Add(items(&rest(words))));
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
        let add = |t: &str| Some(Task::Add(vec![t.to_owned()]));
        let many = |t: &[&str]| Some(Task::Add(t.iter().map(|t| (*t).to_owned()).collect()));
        let tick = |t: &str| Some(Task::Tick(t.to_owned()));
        for (text, want) in [
            ("Yapılacaklara süt almayı ekle", add("süt almayı")),
            ("listeme fatura öde yaz", add("fatura öde")),
            ("yapılacaklar listeme süt ekle lütfen", add("süt")),
            ("Süt almayı listeme ekler misin?", add("Süt almayı")),
            ("listeme ekle", many(&[])),
            (
                "listeme süt ve ekmek ekleyebilir misin",
                many(&["süt", "ekmek"]),
            ),
            ("alışveriş listeme süt ekle", add("süt")),
            ("alışveriş listesine süt ekle", add("süt")),
            ("listeme alışveriş ekle", add("alışveriş")),
            ("alışveriş listemde ne var", Some(Task::List)),
            (
                "listeme süt, ekmek ve yumurta ekle",
                many(&["süt", "ekmek", "yumurta"]),
            ),
            (
                "Listeme süt ekmek ve yumurta ekle.",
                many(&["süt", "ekmek", "yumurta"]),
            ),
            (
                "listeme iki ekmek, 2 litre süt ve bir de diş macunu ekle",
                many(&["iki ekmek", "2 litre süt", "diş macunu"]),
            ),
            ("listeme süt, süt ve ekmek, ekle", many(&["süt", "ekmek"])),
            (
                "listeme annemi ara ve randevu al ekle",
                add("annemi ara ve randevu al"),
            ),
            ("listeye Ali ve Ayşe'yi ara ekle", add("Ali ve Ayşe'yi ara")),
            (
                "listeme süt ve ekmek almayı ekle",
                add("süt ve ekmek almayı"),
            ),
            (
                "listeme ekmek makinesi ve süt tozu ekle",
                add("ekmek makinesi ve süt tozu"),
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
