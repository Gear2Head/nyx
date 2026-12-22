//! Whether a word speaks of the user: "telefonum", "maaşımı", "yaptım", "kalmıştık", "benim". Turkish
//! marks both the owner and the doer on the word itself, so the endings tell it without a list of
//! things people own. What a list is needed for are the nouns that only end alike.

use nyx_intent::normalize;

const PRONOUNS: &[&str] = &[
    "ben", "beni", "bana", "bende", "benden", "benim", "benimle", "benimki", "bence", "biz",
    "bizi", "bize", "bizde", "bizden", "bizim", "bizimle", "bizimki", "kendim", "kendimi", "miyiz",
    "mıyız", "muyuz", "müyüz",
];
/// Relatives keep their meaning when written with a capital: "dün Annem ne dedi".
const KIN: &[&str] = &[
    "annem",
    "babam",
    "abim",
    "ablam",
    "kardeşim",
    "eşim",
    "dedem",
    "teyzem",
    "amcam",
    "halam",
    "dayım",
];
/// Common nouns, and names a sentence may begin with, whose own last letters look like "my": matched
/// as the part up to the "m". A noun that is missing here only keeps a question at home.
const NOUNS: &[&str] = &[
    "akşam",
    "tamam",
    "devam",
    "anlam",
    "reklam",
    "bayram",
    "yaşam",
    "ortam",
    "toplam",
    "rakam",
    "gram",
    "adam",
    "program",
    "telegram",
    "instagram",
    "vietnam",
    "vitam",
    "dönem",
    "önem",
    "kalem",
    "işlem",
    "eylem",
    "önlem",
    "gündem",
    "sistem",
    "ekosistem",
    "problem",
    "deprem",
    "krem",
    "eklem",
    "yöntem",
    "modem",
    "kasım",
    "tarım",
    "yarım",
    "yatırım",
    "bakım",
    "yapım",
    "basım",
    "satım",
    "dağıtım",
    "anlatım",
    "yazılım",
    "donanım",
    "kullanım",
    "tanım",
    "tasarım",
    "yıldırım",
    "ulaşım",
    "kısım",
    "takım",
    "yardım",
    "resim",
    "isim",
    "mevsim",
    "bilim",
    "dilim",
    "iklim",
    "eğitim",
    "öğretim",
    "üretim",
    "tüketim",
    "yönetim",
    "iletişim",
    "gelişim",
    "değişim",
    "erişim",
    "girişim",
    "seçim",
    "biçim",
    "çizim",
    "terim",
    "verim",
    "birim",
    "hekim",
    "ekim",
    "teslim",
    "çekim",
    "deneyim",
    "evrim",
    "devrim",
    "rejim",
    "cisim",
    "durum",
    "kurum",
    "konum",
    "yorum",
    "toplum",
    "uyum",
    "forum",
    "albüm",
    "sunum",
    "doğum",
    "tohum",
    "uçurum",
    "maksimum",
    "minimum",
    "kuantum",
    "bölüm",
    "ölüm",
    "çözüm",
    "görünüm",
    "üzüm",
    "hüküm",
    "dönüşüm",
    "sürüm",
    "parfüm",
    "atom",
    "selim",
    "kerem",
    "meryem",
    "ekrem",
    "ibrahim",
    "müslüm",
    "okum",
    "aram",
    "ödem",
    "denem",
];
/// Whole words that only end like "we did", "if we" or "my".
const WORDS: &[&str] = &[
    "artık",
    "sandık",
    "fındık",
    "fıstık",
    "lastik",
    "plastik",
    "istatistik",
    "akustik",
    "taktik",
    "optik",
    "yüksek",
    "yasak",
];
/// What may follow "my" and "our": cases, "with" and "was".
const TAILS: &[&str] = &[
    "", "ı", "i", "u", "ü", "a", "e", "da", "de", "dan", "den", "ın", "in", "un", "ün", "la", "le",
    "dı", "di", "du", "dü", "ki", "ız", "iz", "uz", "üz", "ızı", "izi", "uzu", "üzü", "ıza", "ize",
    "uza", "üze", "ızda", "izde", "uzda", "üzde", "ızdan", "izden", "uzdan", "üzden", "ızın",
    "izin", "uzun", "üzün", "ızla", "izle", "uzla", "üzle",
];

fn vowel(c: char) -> bool {
    "aeıioöuüâîû".contains(c)
}

/// Whether a word as [`normalize`] writes it is in the first person or owned by it.
fn first_person(word: &str) -> bool {
    if PRONOUNS.contains(&word) {
        return true;
    }
    if WORDS.contains(&word) || word.chars().count() < 4 {
        return false;
    }
    // "gidiyoruz", "yapacağız", "kalmışız", "gideriz".
    let we = [
        "yoruz",
        "acağız",
        "eceğiz",
        "malıyız",
        "meliyiz",
        "mışız",
        "mişiz",
        "muşuz",
        "müşüz",
    ];
    if we.iter().any(|end| word.ends_with(end)) {
        return true;
    }
    // "gittik" and "kalmıştık", but not "matematik": the ending is hard only after a hard letter.
    let did = |ends: &[&str]| {
        ends.iter()
            .find_map(|end| word.strip_suffix(end)?.chars().last())
    };
    if did(&["dık", "dik", "duk", "dük"]).is_some_and(|c| !"pçtkfhsş".contains(c))
        || did(&["tık", "tik", "tuk", "tük"]).is_some_and(|c| "pçtkfhsş".contains(c))
    {
        return true;
    }
    TAILS.iter().any(|tail| {
        let Some(stem) = word.strip_suffix(tail) else {
            return false;
        };
        let mut back = stem.chars().rev();
        back.next() == Some('m')
            && back.next().is_some_and(vowel)
            && stem.chars().count() >= 4
            && !NOUNS.contains(&stem)
            // "uygulama" and "yükleme" are deeds, not things.
            && !(matches!(*tail, "a" | "e") && (stem.ends_with("lam") || stem.ends_with("lem")))
    })
}

/// The words of `text` in small letters, each with whether it is a name: capitalised inside a
/// sentence.
fn words(text: &str) -> Vec<(String, bool)> {
    let mut start = true;
    let mut out = Vec::new();
    for raw in text.split_whitespace() {
        let upper = raw
            .chars()
            .find(|c| c.is_alphabetic())
            .is_some_and(char::is_uppercase);
        let shouted = raw.chars().filter(|c| c.is_uppercase()).count() > 1;
        for word in normalize(raw).split_whitespace() {
            out.push((word.to_owned(), upper && !start && !shouted));
        }
        start = raw.ends_with(['.', '!', '?', '…', ':']);
    }
    out
}

/// Whether the user speaks of themselves. "Bana" with a wish to be told or given something is only
/// politeness.
pub(crate) fn own(text: &str) -> bool {
    const WISHES: &[&str] = &[
        "anlat",
        "anlatsana",
        "anlatır",
        "açıkla",
        "açıklar",
        "söyle",
        "söyler",
        "söylesene",
        "planla",
        "planlar",
        "planlasana",
        "hazırla",
        "hazırlar",
        "göster",
        "gösterir",
        "bul",
        "bulur",
        "öner",
        "önerir",
        "ver",
        "verir",
        "oku",
        "okur",
        "yap",
        "yapar",
        "araştır",
        "araştırır",
        "özetle",
        "özetler",
    ];
    let words = words(text);
    let wish = words
        .iter()
        .any(|(word, _)| WISHES.contains(&word.as_str()));
    let name = |at: usize| {
        words
            .get(at)
            .is_some_and(|(word, _)| ["ne", "neydi", "nedir"].contains(&word.as_str()))
    };
    words.iter().enumerate().any(|(at, (word, named))| {
        if word == "bana" && wish {
            return false;
        }
        // "Adım ne" asks for a name, "adım adım" goes step by step.
        if word == "adım" {
            return name(at + 1);
        }
        (!named || KIN.iter().any(|kin| word.starts_with(kin))) && first_person(word)
    })
}

/// Whether the user speaks of themselves alone: "yoruldum", not "gidiyoruz", which whoever talks in
/// the room says as well.
pub(crate) fn mine(text: &str) -> bool {
    let we = |word: &str| {
        word.starts_with("biz")
            || word.ends_with(['z', 'k'])
            || word.ends_with("alım")
            || word.ends_with("elim")
            || ["mız", "miz", "muz", "müz"]
                .iter()
                .any(|our| word.contains(our))
    };
    words(text)
        .iter()
        .any(|(word, named)| !named && first_person(word) && !we(word))
}

/// Whether the user asks what to do, not what is: "ne yapsam", "nasıl kutlayayım", "gitmeli miyim".
pub(crate) fn advice(text: &str) -> bool {
    let words = words(text);
    // "Neredeyim" and "kaç yaşındayım" tell where one is; "gideyim" and "edeyim" only look so.
    let place = |word: &str| {
        ["dayım", "deyim", "tayım", "teyim"]
            .iter()
            .any(|end| word.ends_with(end))
            && !["gideyim", "edeyim"].iter().any(|end| word.ends_with(end))
    };
    let should = words
        .iter()
        .any(|(word, _)| word.ends_with("malı") || word.ends_with("meli"));
    words.iter().any(|(word, named)| {
        let ends = |ends: &[&str]| ends.iter().any(|end| word.ends_with(end));
        !named
            && ((first_person(word)
                && !place(word)
                && ends(&[
                    "ayım",
                    "eyim",
                    "alım",
                    "elim",
                    "sam",
                    "sem",
                    "malıyım",
                    "meliyim",
                    "saydım",
                    "seydim",
                    "malıyız",
                    "meliyiz",
                ]))
                || (ends(&["sak", "sek"]) && word.len() > 4 && !WORDS.contains(&word.as_str()))
                || (should && ["mıyım", "miyim", "mıyız", "miyiz"].contains(&word.as_str())))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endings_tell_what_is_the_users_own() {
        for word in [
            "telefonum",
            "telefonumu",
            "maaşım",
            "maaşımı",
            "annemin",
            "arabama",
            "doktorumdu",
            "evimde",
            "işim",
            "toplantımız",
            "evimizin",
            "mesajlarım",
            "yaptım",
            "düştüm",
            "gidiyorum",
            "gidiyoruz",
            "yapacağım",
            "yapacağız",
            "kalmıştık",
            "gittik",
            "konuştuk",
            "konuşuyorduk",
            "yapacaktık",
            "söylediğim",
            "bana",
            "beni",
            "benim",
            "mıyım",
            "kaldım",
            "yaparım",
        ] {
            assert!(first_person(word), "{word}");
        }
        for word in [
            "yarım",
            "akşam",
            "akşamı",
            "bölüm",
            "bölümde",
            "resim",
            "resmi",
            "kim",
            "kimi",
            "kimin",
            "film",
            "filmin",
            "sistem",
            "sistemi",
            "programı",
            "seçimi",
            "durumu",
            "depremde",
            "eğitimin",
            "artık",
            "matematik",
            "politik",
            "plastik",
            "fıstık",
            "temiz",
            "kırmızı",
            "deniz",
            "domuz",
            "temmuz",
            "yemin",
            "zemin",
            "vitamin",
            "cümle",
            "uygulama",
            "güncelleme",
            "okuma",
            "yüksek",
            "yasak",
            "kriz",
            "önemli",
            "hangi",
            "türkiye",
            "başkenti",
            "romantik",
            "pratik",
        ] {
            assert!(!first_person(word), "{word}");
        }
        assert!(own("Dün Annem ne dedi?") && !own("Bugün Meltem kaçta geldi?"));
        assert!(own("Adım ne?") && !own("Adım adım anlat."));
        assert!(own("Bana kim yazdı?") && !own("Bana kuantumu anlatır mısın?"));
        assert!(
            advice("Sence nasıl kutlayayım?") && advice("Gitmeli miyim?") && advice("Ne yapsak?")
        );
        assert!(
            !advice("Bu akşam maç var mı?") && !advice("Selim kim?") && !advice("Dün ne yaptım?")
        );
    }
}
