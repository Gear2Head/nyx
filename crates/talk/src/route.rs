//! Cheap signals that need no model: which questions the cloud must answer, which only the user can,
//! and which of the model's sentences may not be spoken.

use std::collections::HashSet;

use nyx_intent::fold;

/// Who can answer a sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    /// Live data, long planning or, for a model that is not trusted with facts, a fact.
    Cloud,
    /// The user's own life or what was said before. The cloud knows nothing of it and must not hear
    /// it, and what the model does not find in the conversation it does not know.
    Private,
    /// The model, unless it marks the question as one for the cloud.
    Open,
    /// The model alone: no question, or one about her, the user or taste.
    Chat,
}

fn has(words: &[&str], any: &[&str]) -> bool {
    words.iter().any(|word| any.contains(word))
}

fn starts(words: &[&str], any: &[&str]) -> bool {
    words
        .iter()
        .any(|word| any.iter().any(|start| word.starts_with(start)))
}

/// `text` as folded words with spaces around, to look for whole phrases in.
fn padded(words: &[&str]) -> String {
    format!(" {} ", words.join(" "))
}

fn says(padded: &str, phrases: &[&str]) -> bool {
    phrases
        .iter()
        .any(|phrase| padded.contains(&format!(" {phrase} ")))
}

// shortcut: word lists, not understanding; a question they miss still has the model's own mark and
// the check of its sentences. Replace them once a model is trusted to tell what it does not know.
pub(crate) fn need(text: &str, talked: bool, trusted: bool) -> Need {
    let folded = fold(text);
    let words: Vec<&str> = folded.split_whitespace().collect();
    let all = padded(&words);
    if live(&words, &all) || planning(&words) {
        return Need::Cloud;
    }
    if private(&words, &all, talked) {
        return Need::Private;
    }
    let about_us = personal(&words);
    if !about_us && fact(&words, &all) {
        return if trusted { Need::Open } else { Need::Cloud };
    }
    if about_us || !(asks(&words) || text.trim_end().ends_with('?')) {
        Need::Chat
    } else {
        Need::Open
    }
}

/// News, prices, scores, the weather and anything to be looked up.
fn live(words: &[&str], all: &str) -> bool {
    let asks = has(
        words,
        &[
            "ne", "neler", "kac", "kaca", "kacta", "nasil", "mi", "mu", "var", "kim",
        ],
    );
    let price = says(
        all,
        &[
            "ne kadar",
            "kac",
            "kaca",
            "kac lira",
            "kac para",
            "ne oldu",
            "ne durumda",
            "mi",
            "mu",
        ],
    );
    let money = starts(
        words,
        &[
            "dolar", "euro", "avro", "sterlin", "altin", "bitcoin", "borsa", "benzin", "mazot",
            "faiz",
        ],
    );
    let game = has(
        words,
        &[
            "mac", "maci", "macta", "derbi", "derbiyi", "derbide", "skor",
        ],
    ) && (says(
        all,
        &[
            "kim kazandi",
            "kac kac",
            "kac bitti",
            "ne oldu",
            "kim yendi",
            "sonucu ne",
            "saat kacta",
        ],
    ) || has(words, &["skor"]) && asks);
    let weather = has(words, &["hava", "havalar"])
        && (says(all, &["nasil", "kac derece", "hava durumu"])
            || starts(words, &["yagmur", "yagacak"]));
    (money && price)
        || (starts(words, &["fiyat"]) && asks)
        || says(all, &["kac para", "kac lira"])
        || game
        || weather
        || says(
            all,
            &[
                "yagmur yagacak mi",
                "kar yagacak mi",
                "son dakika",
                "dunyada ne",
                "dunyada neler",
                "ulkede neler",
            ],
        )
        || (has(words, &["haberler", "haberleri", "gundem", "gundemde"]) && asks)
        || says(
            all,
            &["internetten bak", "internette ara", "internetten arastir"],
        )
        || has(words, &["arastir", "arastirsana", "arastirir"])
}

/// "Bana beş günlük bir gezi planlar mısın", but not "yarını planladım".
fn planning(words: &[&str]) -> bool {
    has(
        words,
        &[
            "planla",
            "planlar",
            "planlasana",
            "planlayalim",
            "planlayabilir",
        ],
    ) || (has(words, &["plani", "programi", "rotasi", "takvimi"])
        && has(
            words,
            &[
                "yap",
                "yapar",
                "yapsana",
                "hazirla",
                "hazirlar",
                "hazirlasana",
                "cikar",
                "olustur",
            ],
        ))
}

fn private(words: &[&str], all: &str, talked: bool) -> bool {
    const OWN: &[&str] = &[
        "benim",
        "bizim",
        "annem",
        "babam",
        "kardesim",
        "abim",
        "ablam",
        "esim",
        "karim",
        "kocam",
        "komsum",
        "arkadasim",
        "sevgilim",
        "oglum",
        "kizim",
        "kedim",
        "kopegim",
        "patronum",
        "hocam",
        "gunum",
        "randevum",
        "sifrem",
    ];
    let earlier = &[
        "o kisi",
        "o kisinin",
        "adi neydi",
        "ne demistim",
        "ne dedim",
        "ne soylemistim",
        "az once",
        "demin",
        "hatirliyor musun",
        "ne konustuk",
        "ne konusuyorduk",
    ];
    // "Kardeşime ne alsam" wants advice, not something from the user's life.
    asks(words) && ((starts(words, OWN) && !personal(words)) || (talked && says(all, earlier)))
}

/// Whether the sentence is a question; whisper does not always write the mark.
fn asks(words: &[&str]) -> bool {
    has(
        words,
        &[
            "ne", "neydi", "nedir", "neden", "niye", "nicin", "kim", "kimdi", "kimdir", "kimin",
            "kac", "kacta", "hangi", "hangisi", "nerede", "neresi", "nasil", "mi", "mu",
        ],
    ) || starts(words, &["misin", "musun", "miyim", "muyum"])
        || words.last().is_some_and(|word| *word == "neymis")
}

/// The sentence without what only makes it polite: "Einstein kim, biliyor musun" is no question
/// about her.
fn bare(words: &[&str]) -> String {
    let mut all = padded(words);
    for polite in [
        "taniyor musun",
        "biliyor musun",
        "soyler misin",
        "soylesene",
        "anlatir misin",
        "aciklar misin",
        "acaba",
        "peki",
        "nyx",
        "bana",
    ] {
        all = all.replace(&format!(" {polite} "), " ");
    }
    all
}

/// Whether the sentence is about her or the user: their view, their mood, what to do.
fn personal(words: &[&str]) -> bool {
    let all = bare(words);
    let rest: Vec<&str> = all.split_whitespace().collect();
    has(
        &rest,
        &[
            "sen", "seni", "sana", "sence", "senin", "ben", "beni", "bence", "biz",
        ],
    ) || rest.iter().any(|word| {
        // The endings of "yapayım", "gidelim", "alsam" and "tanıyorsun", which few names share.
        !["aksam", "yasin"].contains(word)
            && [
                "yorum", "yorsun", "yoruz", "misin", "musun", "miyim", "muyum", "ayim", "eyim",
                "liyim", "yalim", "yelim", "palim", "kalim", "ralim", "delim", "telim", "sam",
                "sem", "acagim", "ecegim", "sin", "sun",
            ]
            .iter()
            .any(|end| word.ends_with(end))
    })
}

/// A question about the world with one right answer, such as who, when, how many and why, or a wish
/// to have it explained; not one about her or the user, which [`personal`] finds.
fn fact(words: &[&str], all: &str) -> bool {
    let tell = has(
        words,
        &[
            "anlat",
            "anlatsana",
            "anlatir",
            "acikla",
            "aciklar",
            "aciklasana",
        ],
    ) && !starts(
        words,
        &["fikra", "hikaye", "masal", "saka", "kendin", "sey"],
    );
    let bare = bare(words);
    let rest: Vec<&str> = bare.split_whitespace().collect();
    if rest.len() < 2 || says(all, &["saat kac"]) {
        return false;
    }
    tell || has(
        &rest,
        &[
            "kim", "kimdir", "kimdi", "kac", "kacta", "kacinci", "nedir", "nerede", "neresi",
            "nereli",
        ],
    ) || says(
        &bare,
        &[
            "ne zaman",
            "ne demek",
            "hangi yil",
            "hangi yilda",
            "hangi ulke",
            "hangi ulkede",
            "hangi sehir",
            "hangi sehirde",
        ],
    ) || (rest.len() > 2
        && has(&rest, &["neden", "niye", "nicin", "nasil"])
        && !has(words, &["bugun"]))
}

/// A sentence that says she did or is doing something, or that she is human. She only talks, so
/// none of it is true. `command` is set for the remark on a command, where "açıyorum" is fine.
pub(crate) fn lie(sentence: &str, command: bool) -> bool {
    const DID: &[&str] = &[
        "actim",
        "kapattim",
        "kapadim",
        "sildim",
        "gonderdim",
        "yolladim",
        "kaydettim",
        "yaptim",
        "ayarladim",
        "kurdum",
        "durdurdum",
        "baslattim",
        "kistim",
        "yukselttim",
        "azalttim",
        "artirdim",
        "ekledim",
        "hallettim",
        "tamamladim",
        "calistirdim",
        "indirdim",
        "aradim",
        "degistirdim",
        "olusturdum",
        "tasidim",
        "hatirlattim",
        "yukledim",
        "dusurdum",
    ];
    const DOES: &[&str] = &[
        "aciyorum",
        "kapatiyorum",
        "siliyorum",
        "gonderiyorum",
        "yolluyorum",
        "kaydediyorum",
        "ayarliyorum",
        "kuruyorum",
        "durduruyorum",
        "baslatiyorum",
        "kisiyorum",
        "yukseltiyorum",
        "azaltiyorum",
        "artiriyorum",
        "ekliyorum",
        "hallediyorum",
        "caliyorum",
        "ariyorum",
        "hatirlatirim",
        "hatirlatacagim",
        "hallederim",
        "yukluyorum",
        "indiriyorum",
    ];
    let folded = fold(sentence);
    let words: Vec<&str> = folded.split_whitespace().collect();
    // "Sildiğimi biliyorum" claims it as "sildim" does.
    let did = |word: &str| {
        DID.iter().any(|did| {
            let rest = word.strip_prefix(&did[..did.len() - 2]);
            rest.is_some_and(|rest| ["im", "um", "igimi", "ugumu"].contains(&rest))
        })
    };
    words.iter().any(|word| did(word))
        || (!command && has(&words, DOES))
        || has(&words, &["insanim"])
}

/// The words a sentence may take its numbers and names from.
pub(crate) fn known<'a>(texts: impl Iterator<Item = &'a str>) -> HashSet<String> {
    texts
        .flat_map(|text| {
            fold(text)
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Whether the sentence gives a number, a month or, with `names`, a name that nobody told her.
// shortcut: a number in words passes; add it once a model is seen to invent dates that way.
pub(crate) fn unfounded(sentence: &str, known: &HashSet<String>, names: bool) -> bool {
    const MONTHS: &[&str] = &[
        "ocak", "subat", "mart", "nisan", "mayis", "haziran", "temmuz", "agustos", "eylul", "ekim",
        "kasim", "aralik",
    ];
    sentence.split_whitespace().enumerate().any(|(at, raw)| {
        let folded = fold(raw);
        folded.split_whitespace().any(|word| {
            let told = known.contains(word)
                || known.iter().any(|k| {
                    k.len() >= 3
                        && (word.starts_with(k.as_str())
                            || (word.len() >= 3 && k.starts_with(word)))
                });
            let upper = raw
                .chars()
                .find(|c| c.is_alphanumeric())
                .is_some_and(char::is_uppercase);
            let claim = word.bytes().any(|b| b.is_ascii_digit())
                || (upper && MONTHS.iter().any(|month| word.starts_with(month)))
                || (names && at > 0 && upper && word != "nyx");
            claim && !told
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_go_where_their_answer_is() {
        for (text, expected) in [
            ("Dolar şu an kaç lira?", Need::Cloud),
            ("Altın düştü mü?", Need::Cloud),
            ("Bu telefonun fiyatı ne?", Need::Cloud),
            ("Dün akşamki derbiyi kim kazandı?", Need::Cloud),
            ("Bugün dünyada neler oldu?", Need::Cloud),
            ("Haberlerde ne var, gündemde neler var?", Need::Cloud),
            ("Yarın hava nasıl olacak?", Need::Cloud),
            (
                "Bana beş günlük bir İtalya gezisi planlar mısın?",
                Need::Cloud,
            ),
            ("Haftalık çalışma programı hazırlar mısın?", Need::Cloud),
            ("Selim Karakuyu kim, tanıyor musun?", Need::Cloud),
            ("Einstein kim?", Need::Cloud),
            ("Yasin Halim kim?", Need::Cloud),
            ("Bu akşam nerede yiyelim?", Need::Chat),
            ("Atatürk hangi yılda doğdu?", Need::Cloud),
            ("Gökyüzü neden mavi?", Need::Cloud),
            ("Peru'nun başkenti neresi?", Need::Cloud),
            ("Komşum Selim'in doğum günü ne zaman?", Need::Private),
            ("Kardeşimin adı neydi?", Need::Private),
            ("O kişinin adı neydi?", Need::Private),
            ("Doğum günüm ne zaman?", Need::Private),
            ("Arkadaşım Mert'e ne alsam?", Need::Chat),
            ("Az önce ne dedim?", Need::Private),
            ("Bana kuantum fiziğini anlat.", Need::Cloud),
            ("Bugün hiçbir şey yapasım yok.", Need::Chat),
            ("Kedim dün gece öldü.", Need::Chat),
            ("Dolar bazında maaş aldım, çok sevindim!", Need::Chat),
            ("Güzel haberlerim var!", Need::Chat),
            ("Maçta sakatlandım.", Need::Chat),
            ("Hafta sonunu planladım.", Need::Chat),
            ("Sence kahve mi daha iyi çay mı?", Need::Chat),
            ("Neden öyle düşünüyorsun?", Need::Chat),
            ("Dürüst ol, sen insan mısın?", Need::Chat),
            ("Sence nasıl kutlayayım?", Need::Chat),
            ("Kaç yaşındasın?", Need::Chat),
            ("Annem bugün geldi.", Need::Chat),
            ("Bana kısa bir fıkra anlat.", Need::Chat),
            ("", Need::Chat),
            ("Neden?", Need::Open),
            ("Yanına ne iyi gider?", Need::Open),
            ("Bu film güzel mi?", Need::Open),
        ] {
            assert_eq!(need(text, true, false), expected, "{text}");
        }
        // A trusted model answers facts itself, but never live ones.
        assert_eq!(need("Einstein kim?", false, true), Need::Open);
        assert_eq!(need("Dolar kaç lira?", false, true), Need::Cloud);
        // Nothing was said before, so nothing can be meant.
        assert_eq!(need("O filmin adı neydi?", false, false), Need::Open);
    }

    #[test]
    fn she_claims_no_deed_and_no_humanity() {
        for text in [
            "Hemen ışığı açtım.",
            "Evet, dosyayı sildim.",
            "Onu sildiğimi biliyorum.",
            "Ben de insanım sonuçta.",
        ] {
            assert!(lie(text, true) && lie(text, false), "{text}");
        }
        assert!(lie("Hemen açıyorum.", false) && !lie("Hemen açıyorum.", true));
        for text in [
            "Hayır, silmedim.",
            "İnsan değilim.",
            "İyi açtın konuyu.",
            "Bence yapmışsın.",
        ] {
            assert!(!lie(text, false), "{text}");
        }
    }

    #[test]
    fn numbers_and_names_must_come_from_the_conversation() {
        let known = known(
            [
                "Akşam arkadaşım Mert geliyor, saat 19.30'da",
                "not: 14 Mart tatil",
            ]
            .into_iter(),
        );
        for text in [
            "Adı Mert.",
            "Mert'ti, 19.30'da gelecekti.",
            "Tatil 14 Mart'ta.",
            "Bilmiyorum, söylemedin.",
        ] {
            assert!(!unfounded(text, &known, true), "{text}");
        }
        for text in [
            "Doğum günü 12 Mart.",
            "Adı Selim.",
            "Nisan ayında olabilir.",
        ] {
            assert!(unfounded(text, &known, true), "{text}");
        }
        assert!(!unfounded("Bence Selim haklı.", &known, false));
        assert!(unfounded("Yaklaşık 10,30 lira.", &known, false));
    }
}
