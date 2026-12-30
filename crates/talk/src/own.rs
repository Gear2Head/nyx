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
/// People of anybody's life, by how the word begins. The user's own ("babam") tell by their ending.
const PEOPLE: &[&str] = &[
    "anne",
    "baba",
    "abisi",
    "abla",
    "kardeş",
    "teyze",
    "amca",
    "yengesi",
    "enişte",
    "kuzen",
    "yeğen",
    "torun",
    "ninesi",
    "dedesi",
    "dayısı",
    "halası",
    "kocası",
    "karısı",
    "oğlu",
    "çocuk",
    "çocuğ",
    "bebek",
    "bebeğ",
    "sevgili",
    "nişanlı",
    "arkadaş",
    "dostu",
    "komşu",
    "patron",
    "müdür",
    "akraba",
    "kayınv",
    "kayınp",
    "kayınb",
    "aile",
    "ebeveyn",
    "öğretmeni",
    "hocası",
    "doktoru",
    "damad",
    "gelini",
];
/// The same for short words that others begin with: "eşit", "kızıl".
const PEOPLE_WHOLE: &[&str] = &[
    "eş",
    "eşi",
    "eşin",
    "eşinin",
    "eşine",
    "eşini",
    "eşiyle",
    "kız",
    "kızı",
    "kızın",
    "kızının",
    "kızına",
    "kızını",
    "kızıyla",
    "abi",
    "dede",
    "nine",
    "dayı",
    "yenge",
    "koca",
];
/// Days named after them, which are in every calendar.
const DAYS: &[&str] = &[
    "anneler günü",
    "babalar günü",
    "sevgililer günü",
    "çocuk bayramı",
    "öğretmenler günü",
];
/// What is told of somebody rather than of the world, once it has an owner or took place.
const TROUBLES: &[&str] = &["maaş", "sınav", "kavga", "düğün"];
/// Health, death, sexuality, crime, lost work, debt and separation, by how the word begins: all of
/// it stays at home but a plain question of knowledge.
const SENSITIVE: &[&str] = &[
    "ameliyat",
    "hasta",
    "kanser",
    "tümör",
    "lösemi",
    "hiv",
    "hıv",
    "aids",
    "aıds",
    "depresyon",
    "psikiyatr",
    "tedavi",
    "taburcu",
    "felç",
    "kürtaj",
    "hamile",
    "gebelik",
    "cenaze",
    "vefat",
    "öldü",
    "ölmüş",
    "ölüyor",
    "ölecek",
    "ölüm",
    "ölen",
    "intihar",
    "cinsel",
    "eşcinsel",
    "tecavüz",
    "taciz",
    "istismar",
    "dayak",
    "dövdü",
    "dövmüş",
    "dövüyor",
    "tutukla",
    "gözaltı",
    "hapis",
    "hapse",
    "uyuşturucu",
    "bıçakla",
    "mahkeme",
    "dava",
    "kovul",
    "kovdu",
    "kovmuş",
    "işten",
    "işsiz",
    "tazminat",
    "istifa",
    "borç",
    "borc",
    "icra",
    "iflas",
    "haciz",
    "boşan",
    "ayrıl",
    "aldat",
    "nafaka",
    "velayet",
];
/// The same for short words that others begin with: "seksen".
const SENSITIVE_WHOLE: &[&str] = &["seks", "gebe", "şiddet", "şiddete"];
/// What is private once it is a certain person's.
const LETTERS: &[&str] = &[
    "mesaj", "sms", "mail", "eposta", "posta", "mektup", "mektub",
];
/// The same, and private too once it is the user's own.
const MONEY: &[&str] = &["maaş", "banka", "kredi"];
/// Names with a capital that are no person's.
const APPS: &[&str] = &[
    "whatsapp",
    "telegram",
    "google",
    "gmail",
    "outlook",
    "spotify",
    "youtube",
    "instagram",
    "discord",
    "chrome",
    "windows",
    "excel",
    "word",
    "drive",
];
/// What a verb is that a sentence about something past, present or to come ends in.
const TENSES: &[&str] = &[
    "dı", "di", "du", "dü", "tı", "ti", "tu", "tü", "mış", "miş", "muş", "müş", "yor", "acak",
    "ecek", "lar", "ler", "var", "yok", "değil",
];
/// Words that only end like one.
const UNTENSED: &[&str] = &["kedi", "şimdi", "hadi", "haydi", "yedi", "kendi"];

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
    "kıdem",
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

/// Whether `text` names somebody of anybody's life, or a trouble that is somebody's.
pub(crate) fn people(text: &str) -> bool {
    let mut text = normalize(text);
    for day in DAYS {
        text = text.replace(day, "");
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let trouble = |word: &str| begins(word, TROUBLES);
    related(&words)
        || owned(&words, &trouble)
        || (words.iter().any(|word| trouble(word)) && words.iter().any(|word| happened(word)))
}

fn begins(word: &str, starts: &[&str]) -> bool {
    // "Maaşallah" is no "maaş".
    !word.starts_with("maaşallah") && starts.iter().any(|start| word.starts_with(start))
}

fn related(words: &[&str]) -> bool {
    words
        .iter()
        .any(|word| PEOPLE_WHOLE.contains(word) || begins(word, PEOPLE))
}

fn sensitive(word: &str) -> bool {
    SENSITIVE_WHOLE.contains(&word) || begins(word, SENSITIVE)
}

/// Whether any word of `text` is about health, money or another sensitive matter, whoever's it is:
/// for what is written down, where a word too many only leaves a line out.
pub fn touchy(text: &str) -> bool {
    const STARTS: &[&str] = &[
        "doktor", "psikolog", "ilaç", "ilac", "ağrı", "reçete", "fatura", "ödeme", "iban", "ıban",
        "lira", "lıra", "dolar", "euro", "kira", "vergi", "borsa", "bakiye", "havale", "tansiyon",
        "nabız", "nabz", "tahlil", "muayene", "eczane", "migren", "diyabet", "alerji",
    ];
    const WHOLE: &[&str] = &[
        "para", "parası", "param", "paramı", "parayı", "paraya", "paranın", "parayla", "paramda",
        "paramdan", "paramla", "parama", "parana", "parasız", "öde", "tl", "tlye", "tlyi", "tlden",
        "tlnin", "tlsi", "tlsini", "tlyle", "eft", "eftsi", "eftyi", "eftye", "kimlik",
    ];
    const INFLECTED: &[&str] = &[
        "paralar", "paramız", "parasın", "paranız", "ödedi", "ödüyor", "ödeye", "kimliğ", "kartım",
    ];
    secret_word(text)
        || normalize(text).split_whitespace().any(|word| {
            sensitive(word)
                || begins(word, MONEY)
                || begins(word, STARTS)
                || begins(word, INFLECTED)
                || WHOLE.contains(&word)
        })
}

/// Whether `text` speaks of a password, a PIN or the number of a card, an account or an identity:
/// what never goes to a cloud, whoever's it is.
pub fn secret_word(text: &str) -> bool {
    const PIN: &[&str] = &[
        // "PIN" in capitals is read the Turkish way.
        "pın", "pınim", "pin", "pini", "pinim", "pinimi", "pinin", "pinimiz", "pinkodu", "pinkodum",
        "tckn",
    ];
    const NUMBERED: &[&str] = &["kimlik", "kimliğ", "kart", "tc"];
    let normal = normalize(text);
    let words: Vec<&str> = normal.split_whitespace().collect();
    words.iter().any(|word| {
        begins(word, &["parola", "cvv", "cvc", "iban", "ıban"])
            // "Şifrelemek" is a thing to know about, "şifrelerim" are the user's.
            || begins(word, &["şifre", "sifre", "sıfre"])
                && !begins(word, &["şifrelem", "şifrelen", "sifrelem", "sifrelen"])
            || PIN.contains(word)
    }) || words.windows(2).any(|pair| {
        begins(pair[0], NUMBERED)
            && !["kartal", "kartvizit", "kartpostal", "kimliksiz"]
                .iter()
                .any(|other| pair[0].starts_with(other))
            && (pair[1] == "no" || pair[1].starts_with("nosu") || pair[1].starts_with("numara"))
    })
}

/// "Mertin hastalığı": a `thing` right after what owns it.
fn owned(words: &[&str], thing: &dyn Fn(&str) -> bool) -> bool {
    words.windows(2).any(|pair| {
        let owner = ["ın", "in", "un", "ün"]
            .iter()
            .any(|end| pair[0].ends_with(end))
            // They only end like an owner.
            && !["yakın", "için", "bugün"].contains(&pair[0]);
        owner && !thing(pair[0]) && thing(pair[1])
    })
}

/// A verb of something that took place, goes on or will.
fn happened(word: &str) -> bool {
    tensed(word)
        && !["var", "yok", "değil"].contains(&word)
        // "Tazminatı" only looks it.
        && !word.starts_with("tazminat")
        && !["lar", "ler"].iter().any(|end| word.ends_with(end))
}

/// Whether a name with a capital inside `text`, or one with an ending set off, may be a person's.
fn named(text: &str) -> bool {
    let app = |word: &str| begins(word, APPS);
    words(text).iter().any(|(word, named)| *named && !app(word))
        || text.split_whitespace().any(|raw| {
            raw.starts_with(char::is_uppercase)
                && raw.contains(['\'', '’'])
                && !app(&normalize(raw))
        })
}

/// Whether `text` tells of a sensitive matter or asks it of somebody. A plain question of
/// knowledge opens with the matter, or asks what it is, and nothing in it took place.
// shortcut: a question that opens another way ("Sigara kanser yapar mı") stays at home too.
pub(crate) fn delicate(text: &str) -> bool {
    const LEADS: &[&str] = &["kıdem", "ihbar", "bir", "en"];
    let normal = normalize(text);
    let words: Vec<&str> = normal.split_whitespace().collect();
    let (Some(first), Some(last)) = (words.first(), words.last()) else {
        return false;
    };
    if !words.iter().any(|word| sensitive(word)) {
        return false;
    }
    let who = related(&words) || own(text) || owned(&words, &sensitive);
    let counted = normal.contains("kaç kişi");
    if who || (!counted && words.iter().any(|word| happened(word))) {
        return true;
    }
    // "Hamile mi", "ameliyat ne zaman": of somebody both speakers know.
    let of_somebody = ["zaman", "kaçta", "nerede", "nerde", "nereye"].contains(last)
        || words
            .windows(2)
            .any(|pair| ["mı", "mi", "mu", "mü"].contains(&pair[1]) && sensitive(pair[0]));
    let opens = sensitive(first) || (LEADS.contains(first) && words.len() > 2);
    let what = ["nedir", "nelerdir", "demek"].contains(last);
    let knowledge = counted || what || (opens && !of_somebody);
    let asks = text.trim_end().ends_with('?')
        || words.iter().any(|word| {
            [
                "ne", "neden", "nasıl", "kaç", "hangi", "mı", "mi", "mu", "mü",
            ]
            .contains(word)
        })
        || what;
    !(asks && knowledge)
}

/// [`own`] without the "I" that only asks politely: "araştırmanı istiyorum", "gösterebilir miyim",
/// "benim için". "Çekmek istiyorum" does tell of the user.
fn own_matter(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    let plain = |at: usize| {
        words
            .get(at)
            .map(|word| normalize(word))
            .unwrap_or_default()
    };
    let polite = |at: usize| {
        let before = at.checked_sub(1).map(plain).unwrap_or_default();
        match plain(at).as_str() {
            "istiyorum" | "isterim" => !before.ends_with("mek") && !before.ends_with("mak"),
            "miyim" => before.ends_with("bilir"),
            "benim" => plain(at + 1) == "için",
            _ => false,
        }
    };
    let kept: Vec<&str> = (0..words.len())
        .filter(|&at| !polite(at))
        .map(|at| words[at])
        .collect();
    own(&kept.join(" "))
}

/// Whether an order carries what is somebody's own business: the messages or the money of a certain
/// person, the user's own money, or a sensitive matter that is the user's, a person's or took place.
/// The files, mails and plans of the user are none, nor is a person who only comes along.
pub(crate) fn confided(text: &str) -> bool {
    let normal = normalize(text);
    let words: Vec<&str> = normal.split_whitespace().collect();
    let any = |test: &dyn Fn(&str) -> bool| words.iter().any(|word| test(word));
    let money = |word: &str| begins(word, MONEY);
    let letter = |word: &str| begins(word, LETTERS) || begins(word, TROUBLES) || money(word);
    let person = related(&words) || named(text);
    (any(&letter) && (person || owned(&words, &letter)))
        || (any(&money) && own_matter(text))
        || (any(&sensitive) && (person || own(text) || owned(&words, &sensitive) || any(&happened)))
}

/// Whether a sentence that ends in `word` tells how something is or was.
pub(crate) fn tensed(word: &str) -> bool {
    !UNTENSED.contains(&word)
        && word.chars().count() > 2
        && (TENSES.iter().any(|end| word.ends_with(end)) || first_person(word))
}

/// "açar mısın", "temizleyebilir misin", "açmaz mısın", "açsana": the forms of a request, whatever
/// the verb. What only she herself can do or feel ("anlatır mısın", "sever misin") is none.
pub(crate) fn requests(words: &[&str]) -> bool {
    const HERS: &[&str] = &[
        "söyle", "anlat", "açıkla", "oku", "öner", "sev", "iste", "inan", "bil", "iç", "yer",
        "konuş", "düşün", "tanı", "kız", "küs", "özle", "kork", "uyu", "gül", "hatırla", "dinle",
        "sus", "ol", "evlen", "güldür", "neşelen", "sarıl",
    ];
    let deed = |word: &str| !HERS.iter().any(|verb| word.starts_with(verb));
    words.windows(2).any(|pair| {
        let asked = [
            "mısın",
            "misin",
            "musun",
            "müsün",
            "mısınız",
            "misiniz",
            "musunuz",
            "müsünüz",
        ]
        .contains(&pair[1]);
        asked && ["r", "maz", "mez"].iter().any(|end| pair[0].ends_with(end)) && deed(pair[0])
    }) || words.iter().any(|word| {
        word.chars().count() > 5
            && ["sana", "sene", "sanıza", "senize"]
                .iter()
                .any(|end| word.ends_with(end))
            && deed(word)
    })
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
        "aç",
        "çal",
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
    let plain: Vec<&str> = words.iter().map(|(word, _)| word.as_str()).collect();
    let wish = requests(&plain) || plain.iter().any(|word| WISHES.contains(word));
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

    #[test]
    fn only_plain_secrets_never_leave() {
        for text in [
            "wifi şifresi ne",
            "sifrem neydi",
            "şifrelerimi göster",
            "PIN'im 1234",
            "IBAN'ımı oku",
            "TC kimlik numaram kaç",
            "kart no yaz",
        ] {
            assert!(secret_word(text), "{text}");
        }
        for text in [
            "Dolar kaç lira?",
            "Borsa nasıl?",
            "fatura ne zaman gelir",
            "Pınar kimdir",
            "kartal numarası kaç",
            "şifreleme nasıl çalışır",
            "sifreleme nedir",
            "kimliksiz kimseler",
        ] {
            assert!(!secret_word(text), "{text}");
        }
    }

    #[test]
    fn health_and_money_are_touchy_whoever_s_they_are() {
        for text in [
            "Doktora randevu al",
            "ilaç saatini kur",
            "başım ağrıyor",
            "hastaneyi ara",
            "Maaşım yattı mı",
            "kredi kartı borcunu göster",
            "100 dolar kaç lira",
            "500 liraya bilet al",
            "tansiyonumu ölç",
            "PARAYI gönder",
            "IBAN'ımı oku",
            "paralarım nerede",
            "ödemem gecikti",
            "300 TL'ye aldım",
            "EFT'si geldi mi",
            "şifremi söyle",
            "Parolanız değişti",
            "pin kodunu yaz",
            "CVV kaç",
            "kimlik no yaz",
            "kartımın numarası",
        ] {
            assert!(touchy(text), "{text}");
        }
        for text in [
            "ışığı kapat",
            "kartal resmi bul",
            "Pınar'ı ara",
            "kimliksiz bir yorum",
            "kartvizit no ekle",
            "paralel evren nedir",
            "şifreleme nedir",
            "parçayı değiştir",
            "parlaklığı artır",
            "ödevimi aç",
            "perdeleri aç",
            "maaşallah de",
        ] {
            assert!(!touchy(text), "{text}");
        }
    }
}
