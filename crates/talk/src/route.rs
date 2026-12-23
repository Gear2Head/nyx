//! Cheap signals that need no model: which questions the cloud must answer, which only the user can,
//! and which of the model's sentences may not be spoken.

use std::collections::HashSet;

use nyx_intent::{fold, normalize};

use crate::own::{advice, confided, delicate, mine, own, people, requests, tensed};

/// Who can answer a sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    /// Live data, long planning or, for a model that is not trusted with facts, a fact.
    Cloud,
    /// The user's own life or what was said before. The cloud must not hear it, and what neither the
    /// notes nor the conversation tell, she does not know.
    Private,
    /// The state of this PC: what plays, whether the light is on. Only the facts tell.
    Here,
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

// shortcut: word lists and endings, not understanding; a question they miss still has the model's
// own mark and the check of its sentences. Replace them once a model is trusted to tell what it does
// not know.
pub(crate) fn need(text: &str, talked: bool, trusted: bool) -> Need {
    if story(text) {
        return Need::Chat;
    }
    // "Güzel oldu, değil mi" asks for a nod, not for a fact.
    let folded = padded(&[&fold(text)]).replace(" degil mi ", " ");
    let words: Vec<&str> = folded.split_whitespace().collect();
    let all = padded(&words);
    let nod = text.trim_end_matches(['?', ' ']).ends_with("değil mi");
    let mark = text.trim_end().ends_with('?') && !nod;
    if remark(&words, &all, mark) {
        return Need::Chat;
    }
    let ask = asks(&words) || (mark && !words.is_empty());
    // "Bilgisayarım kaç derece" is about the PC, however much it is the user's.
    let own = own(&without_device(text)) || people(text) || delicate(text);
    if ask && here(&words, &all) && !own {
        return Need::Here;
    }
    // Before all that goes to the cloud, so that nothing below can send the user's life away.
    if own || (ask && implied(&words, &all, talked)) {
        // Asked to do something about it, she can only talk.
        return if ask && !advice(text) && !deed(text) && !likes(&words) {
            Need::Private
        } else {
            Need::Chat
        };
    }
    if ask && (calendar(&words, &all) || (!advice(text) && somebody(&words, &all))) {
        return Need::Private;
    }
    let tell = starts(&words, &["soyle", "oku", "ozetle", "goster"]);
    if planning(&words)
        || searching(&words, &all)
        || ((ask || tell) && live(&words, &all) && !likes(&words))
    {
        return Need::Cloud;
    }
    if happened(&words) {
        return Need::Private;
    }
    if ask && today(&words, &all) && !likes(&words) {
        return Need::Cloud;
    }
    if personal(&words) || advice(text) {
        return Need::Chat;
    }
    if fact(&words, &all) {
        return if trusted { Need::Open } else { Need::Cloud };
    }
    if ask { Need::Open } else { Need::Chat }
}

/// Words of a question in a sentence that asks nothing: "kim bilir", "ne güzel".
fn remark(words: &[&str], all: &str, mark: bool) -> bool {
    says(
        all,
        &[
            "kim bilir",
            "ne bileyim",
            "bir bilsen",
            "ne yazik ki",
            "ne de olsa",
            "ne var ki",
        ],
    ) || words
        .last()
        .is_some_and(|word| ["bilsen", "bilseniz", "bilsek"].contains(word))
        || (!mark
            && says(
                all,
                &[
                    "ne guzel",
                    "ne iyi",
                    "ne kotu",
                    "ne mutlu",
                    "ne gun",
                    "ne gundu",
                    "ne kadar da",
                    "nasil da",
                    "nasil ama",
                    "ne zor",
                    "ne kadar guzel",
                    "ne kadar iyi",
                ],
            ))
}

/// News, prices, scores, the weather and anything else that was different yesterday. Whether it is
/// asked for is checked by the caller.
fn live(words: &[&str], all: &str) -> bool {
    let money = starts(
        words,
        &[
            "dolar",
            "euro",
            "avro",
            "sterlin",
            "bitcoin",
            "kripto",
            "borsa",
            "benzin",
            "mazot",
            "faiz",
            "fiyat",
            "asgari",
            "ucret",
            "maas",
            "emekli",
            "enflasyon",
            "doviz",
            "petrol",
            "vergi",
        ],
    ) || has(
        words,
        &[
            "altin", "altini", "altinin", "kur", "zam", "zamlar", "kira", "kiralar",
        ],
    ) || says(all, &["kac para", "kac lira"]);
    let sport = starts(
        words,
        &[
            "fenerbahce",
            "galatasaray",
            "besiktas",
            "trabzonspor",
            "basaksehir",
            "derbi",
            "skor",
            "sampiyon",
            "transfer",
            "yendi",
            "yenildi",
            "berabere",
        ],
    ) || has(
        words,
        &[
            "mac", "maci", "macin", "macta", "maclar", "maclari", "macini", "lig", "ligi", "ligde",
            "gol", "golu", "kazandi",
        ],
    ) || says(all, &["milli takim", "puan durumu"]);
    let weather = starts(words, &["yagmur", "yagis", "sicaklik", "firtina", "ruzgar"])
        || has(words, &["hava", "havalar", "havasi", "kar", "sis"])
        || says(all, &["kac derece"]);
    let news = starts(
        words,
        &[
            "deprem", "haber", "gundem", "secim", "yangin", "patlama", "savas",
        ],
    ) || has(words, &["sel", "kaza"])
        || says(
            all,
            &[
                "son dakika",
                "dunyada ne",
                "dunyada neler",
                "ulkede ne",
                "ulkede neler",
            ],
        );
    let town = starts(
        words,
        &[
            "vizyon",
            "sinemada",
            "tiyatroda",
            "konser",
            "nobetci",
            "eczane",
            "trafik",
            "ucus",
            "sefer",
            "metro",
            "otobus",
            "iftar",
            "ezan",
        ],
    ) || says(all, &["televizyonda ne", "tv de ne", "yol durumu"]);
    let newest = says(
        all,
        &[
            "en yeni",
            "en son",
            "son surum",
            "son surumu",
            "son model",
            "yeni cikan",
            "cikti mi",
            "cikacak mi",
            "ne zaman cikacak",
            "ne zaman cikiyor",
            "su anki",
            "simdiki",
        ],
    ) || starts(words, &["guncel"]);
    money || sport || weather || news || town || newest
}

/// "Kargo geldi mi", "bugün Mert aradı mı": whether something took place is, unless it is in the
/// news, a matter of the user's own day.
fn happened(words: &[&str]) -> bool {
    words.windows(2).any(|pair| {
        ["mi", "mu"].contains(&pair[1])
            && ["di", "du", "ti", "tu"]
                .iter()
                .any(|end| pair[0].ends_with(end))
    })
}

fn searching(words: &[&str], all: &str) -> bool {
    starts(words, &["arastir"]) || says(all, &["internetten bak", "internette ara"])
}

/// A question about a day or this moment has another answer tomorrow, whatever it names. The clock
/// on show tells the date.
fn today(words: &[&str], all: &str) -> bool {
    (has(
        words,
        &[
            "dun", "bugun", "yarin", "simdi", "bugunku", "dunku", "yarinki",
        ],
    ) || says(
        all,
        &[
            "su an", "su anda", "bu hafta", "bu ay", "bu yil", "bu sene", "bu gece",
        ],
    )) && !says(all, &["saat kac", "ayin kaci"])
        && !has(words, &["gunlerden", "tarih"])
        && !personal(words)
}

/// "Fenerbahçe'yi seviyor musun" asks for her taste, whatever it names.
fn likes(words: &[&str]) -> bool {
    let bare = bare(words);
    let words: Vec<&str> = bare.split_whitespace().collect();
    words
        .windows(2)
        .any(|pair| pair[0].ends_with("yor") && pair[1] == "musun")
        || words.iter().any(|word| word.ends_with("yorsun"))
}

/// "Bana beş günlük bir gezi planlar mısın", but not "yarını planladım".
fn planning(words: &[&str]) -> bool {
    has(words, &["planla", "planlar", "planlasana", "planlayabilir"])
        || (has(words, &["plani", "programi", "rotasi", "takvimi"])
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

/// What points at something said before.
const EARLIER: &[&str] = &[
    "o kisi",
    "o kisinin",
    "adi neydi",
    "az once",
    "demin",
    "hatirliyor musun",
    "ne konusuyorduk",
    "nerede kalmistik",
    "ne demistim",
    "ne dedim",
    "ne soylemistim",
];

pub(crate) fn points_back(text: &str) -> bool {
    says(&padded(&[&fold(text)]), EARLIER)
}

/// Questions about the user's life or this conversation that no ending gives away.
fn implied(words: &[&str], all: &str, talked: bool) -> bool {
    // Who wrote a book is no secret, who wrote today is.
    let someone = has(words, &["kim", "kimler", "kimse", "biri"])
        && (starts(
            words,
            &["arad", "aray", "geldi", "gelecek", "ugra", "mesaj"],
        ) || (starts(words, &["yazdi"]) && has(words, &["bugun", "dun"])));
    someone || (talked && says(all, EARLIER))
}

/// The user's day: no name of an owner in it, and yet nobody else's business.
fn calendar(words: &[&str], all: &str) -> bool {
    (starts(words, &["toplanti", "randevu", "ajanda", "hatirlatici"])
        && !says(all, &["ne demek"])
        && !has(words, &["nedir"]))
        || says(
            all,
            &[
                "bugun ne var",
                "yarin ne var",
                "bugun neler var",
                "yarin neler var",
                "aksama ne var",
            ],
        )
}

/// Where somebody is, what they do or said, how they are and how to reach them. No name tells it:
/// speech has no capitals and a place has one too, so the shape of the question decides, and the
/// few things that are asked about in the same shape are named.
// shortcut: "Everest nerede" and "Tarkan kaç yaşında" stay at home too, and "Ayşe kim" does not;
// better once the names of the user's people are known here.
fn somebody(words: &[&str], all: &str) -> bool {
    const THINGS: &[&str] = &[
        "otobus",
        "metro",
        "tren",
        "vapur",
        "tramvay",
        "trafik",
        "yol",
        "eczane",
        "hava",
        "havalar",
        "kar",
        "yagmur",
        "firtina",
        "deprem",
        "dolar",
        "euro",
        "altin",
        "borsa",
        "bitcoin",
        "zam",
        "zamlar",
        "mac",
        "derbi",
        "konser",
        "secim",
        "bayram",
        "film",
        "dizi",
        "kitap",
        "oyun",
        "fenerbahce",
        "galatasaray",
        "besiktas",
        "trabzonspor",
    ];
    const SAYS: &[&str] = &[
        "yapiyor",
        "yapti",
        "yapacak",
        "yapiyormus",
        "yapmis",
        "dedi",
        "diyor",
        "demis",
        "istiyor",
        "istedi",
        "istemis",
        "soyledi",
        "soylemis",
        "yazdi",
        "yazmis",
    ];
    const MOVES: &[&str] = &[
        "gel", "gid", "git", "don", "ara", "ugra", "uyu", "uyan", "kalk", "yas", "calis", "otur",
        "agl", "kiz", "kus", "bagir",
    ];
    const TENSES: &[&str] = &[
        "iyor", "uyor", "yor", "di", "ti", "du", "tu", "ecek", "acak", "mis", "mus", "ecekti",
        "acakti", "iyordu", "uyordu", "iyormus", "uyormus",
    ];
    const STATES: &[&str] = &[
        "evli",
        "bekar",
        "hasta",
        "iyi",
        "musait",
        "mesgul",
        "uyanik",
        "hamile",
        "ayakta",
        "yalniz",
        "disarida",
        "burada",
        "orada",
        "uzgun",
        "kizgin",
        "sinirli",
        "mutsuz",
        "hastanede",
    ];
    let small = words.len() <= 3;
    // "Bu ne yapıyor" points at a thing, "bu akşam" at none.
    let shown = has(words, &["bunun", "sunun"])
        || words.windows(2).any(|pair| {
            ["bu", "su"].contains(&pair[0])
                && ![
                    "an", "anda", "aksam", "sabah", "gece", "hafta", "ay", "yil", "sene", "saatte",
                    "ara", "aralar",
                ]
                .contains(&pair[1])
        });
    let place = words.windows(2).any(|pair| {
        let at = ["da", "de", "ta", "te"]
            .iter()
            .any(|end| pair[0].ends_with(end));
        pair[1] == "mi" && at && pair[0].len() > 3
    });
    let state = small
        && !shown
        && words
            .windows(2)
            .any(|pair| ["mi", "mu"].contains(&pair[1]) && STATES.contains(&pair[0]));
    let why = has(words, &["neden", "niye"]) && words.last().is_some_and(|w| STATES.contains(w));
    if place || state || why || has(words, &["kiminle", "kimle"]) {
        return true;
    }
    if says(all, &["dogum gunu", "telefonu kac", "telefonu ne"]) && !says(all, &["ne kadar"])
        || has(words, &["numarasi", "adresi"])
        || words.last() == Some(&"yasinda")
    {
        return true;
    }
    if shown || has(words, THINGS) {
        return false;
    }
    let moves = |word: &str| {
        MOVES
            .iter()
            .filter_map(|stem| word.strip_prefix(stem))
            .any(|rest| {
                // "geliyor", "ar(a)yacak", "uyuyor".
                TENSES.iter().any(|end| {
                    rest == *end || rest.strip_suffix(end).is_some_and(|rest| rest.len() <= 1)
                })
            })
    };
    has(
        words,
        &[
            "nerede",
            "nerde",
            "nereye",
            "neredeydi",
            "neredeymis",
            "nerelerde",
        ],
    ) || words
        .windows(2)
        .any(|pair| pair[0] == "ne" && SAYS.contains(&pair[1]))
        || (small
            && words
                .last()
                .is_some_and(|word| ["nasil", "nasildi"].contains(word)))
        || words.iter().any(|word| *word == "ariyor" || moves(word))
}

/// What the PC itself does right now.
fn here(words: &[&str], all: &str) -> bool {
    let plays = has(words, &["caliyor", "calan"]);
    let state = has(
        words,
        &["acik", "kapali", "kacta", "seviyesi", "dolu", "sarjda"],
    ) || says(all, &["yuzde kac", "ne kadar kaldi", "ne durumda"]);
    let warm = starts(
        words,
        &[
            "derece", "sicak", "isin", "isindi", "yavas", "dolu", "kullan",
        ],
    ) || says(all, &["ne kadar", "yuzde kac"]);
    plays
        || (warm && has_part(words))
        || (state
            && (starts(
                words,
                &[
                    "isik",
                    "isig",
                    "ses",
                    "ekran",
                    "bilgisayar",
                    "bluetooth",
                    "disk",
                ],
            ) || has(
                words,
                &["pil", "pilin", "sarj", "sarji", "wifi", "internet"],
            )))
}

/// Whether the machine or a part of it is named, with whatever ending.
fn has_part(words: &[&str]) -> bool {
    words.iter().any(|word| pc(word))
}

fn pc(word: &str) -> bool {
    ["bilgisayar", "islemci", "bellek", "bellegi"]
        .iter()
        .any(|start| word.starts_with(start))
        || ["ram", "rami", "ramin", "fan", "fani", "fanlar"].contains(&word)
}

/// The PC and what it shows, plays and lights: "my" before one tells nothing about the user.
fn device(word: &str) -> bool {
    pc(word)
        || [
            "masaustu",
            "klasor",
            "indirilen",
            "ekran",
            "monitor",
            "isik",
            "isig",
            "lamba",
            "muzi",
            "sarki",
            "pencere",
            "sekme",
            "tarayici",
            "klavye",
            "hoparlor",
            "disk",
            "bluetooth",
            "wifi",
            "internet",
        ]
        .iter()
        .any(|start| word.starts_with(start))
}

/// `text` without the words for the PC.
fn without_device(text: &str) -> String {
    let mut before = String::new();
    text.split_whitespace()
        .filter(|word| {
            let word = fold(word);
            let playlist = before == "calma" && word.starts_with("listem");
            let drop = playlist || word.split(' ').any(device);
            before = word;
            !drop
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether `text` tells or asks of the user's own life or of somebody in it, whatever it wants done
/// about it. It must stay on this PC, whoever cannot answer it here.
// shortcut: the same word lists as `need`; a stranger's name alone ("Selin kim") is not caught.
pub fn life(text: &str) -> bool {
    own(&without_device(text))
        || people(text)
        || delicate(text)
        || need(text, true, false) == Need::Private
}

/// Whether the order `text` carries what is somebody's own business: a person's messages, health,
/// trouble, money or relationships, or the user's own money. "My" on another thing is none of it.
pub fn secret(text: &str) -> bool {
    confided(text)
}

/// Whether `text` asks for a plan.
pub fn plans(text: &str) -> bool {
    planning(&fold(text).split_whitespace().collect::<Vec<_>>())
}

/// Whether `text` only tells how something is or was: it asks nothing and ends in a verb of that.
pub fn states(text: &str) -> bool {
    let folded = fold(text);
    let words: Vec<&str> = folded.split_whitespace().collect();
    !asks(&words)
        && !text.trim_end().ends_with('?')
        && normalize(text)
            .split_whitespace()
            .last()
            .is_some_and(tensed)
}

/// Whether only the world outside can answer `text`.
pub fn worldly(text: &str) -> bool {
    need(text, true, false) == Need::Cloud
}

/// Whether `text` asks for something to be done on the PC, told by the form of the request. A plan
/// ("bir gezi planlar mısın") is thought up, not done.
pub fn deed(text: &str) -> bool {
    // Bare orders end like many nouns, so these few verbs must have an object: "masaüstünü topla".
    const ORDERS: &[&str] = &[
        "sil",
        "bul",
        "taşı",
        "kur",
        "kaldır",
        "çıkar",
        "indir",
        "gönder",
        "yedekle",
        "araştır",
        "oku",
        "ayır",
    ];
    /// These need a word before them that is no "this" or "last": "mail at", but not "geçen yaz".
    const SHORT: &[&str] = &["at", "et", "yaz", "ekle", "gönder"];
    const BEFORE: &[&str] = &[
        "bu", "şu", "o", "en", "bir", "her", "geçen", "gelecek", "güzel",
    ];
    if plans(text) {
        return false;
    }
    let normal = normalize(text);
    let words: Vec<&str> = normal.split_whitespace().collect();
    let Some((last, before)) = words.split_last() else {
        return false;
    };
    let object = before
        .iter()
        .any(|word| word.chars().count() > 3 && word.ends_with(['ı', 'i', 'u', 'ü']));
    let order = (last.chars().count() > 3 && (last.ends_with("la") || last.ends_with("le")))
        || ORDERS.contains(last);
    let short = SHORT.contains(last) && before.last().is_some_and(|word| !BEFORE.contains(word));
    let look = *last == "bak"
        && before
            .last()
            .is_some_and(|word| word.chars().count() > 4 && word.ends_with(['a', 'e']));
    // "Maillerimi okur musun", but not "bana masal okur musun".
    let read = object
        && words
            .windows(2)
            .any(|pair| pair[0] == "okur" && pair[1].starts_with("mu"));
    requests(&words) || (object && order) || short || look || read
}

/// Whether a joke or a story is asked for, which takes longer than any other answer.
pub(crate) fn story(text: &str) -> bool {
    let folded = fold(text);
    let words: Vec<&str> = folded.split_whitespace().collect();
    starts(&words, &["fikra", "hikaye", "masal", "saka", "espri"]) && starts(&words, TELL)
}

/// "Bir tane daha anlat" after one.
pub(crate) fn another(text: &str) -> bool {
    let folded = fold(text);
    let words: Vec<&str> = folded.split_whitespace().collect();
    words.contains(&"daha") && words.len() < 6 && (starts(&words, TELL) || words.contains(&"tane"))
}

const TELL: &[&str] = &["anlat", "soyle", "patlat", "yap", "uydur"];

/// Whether `text`, heard after her `answer` with no name called, clearly goes on with it: it names
/// her, picks up a word of hers, points back or begins as only a next question does.
pub fn follows(text: &str, answer: &str) -> bool {
    const BEGINS: &[&str] = &["peki", "baska", "yani", "ayrica"];
    const BACK: &[&str] = &[
        "onun", "ondan", "onunla", "bunun", "bundan", "orasi", "orada",
    ];
    /// A question of nothing but these can only be about what was just said.
    const BARE: &[&str] = &[
        "neden",
        "niye",
        "nasil",
        "ne",
        "zaman",
        "kim",
        "kac",
        "nerede",
        "hangisi",
        "yani",
        "oyle",
        "mi",
        "gercekten",
        "sahi",
        "sonra",
        "ya",
        "sence",
    ];
    /// In too many sentences to tie two of them.
    const COMMON: &[&str] = &[
        "bugun",
        "yarin",
        "simdi",
        "guzel",
        "zaman",
        "neden",
        "nasil",
        "degil",
        "kadar",
        "daha",
        "sonra",
        "icin",
        "olur",
        "oldu",
        "biraz",
        "boyle",
        "soyle",
        "oyle",
        "gibi",
        "bence",
        "evet",
        "hayir",
        "tamam",
        "belki",
        "herkes",
        "bilmiyorum",
        "bana",
        "sana",
        "beni",
        "seni",
    ];
    let (text, answer) = (fold(text), fold(answer));
    let words: Vec<&str> = text.split_whitespace().collect();
    let hers: Vec<&str> = answer.split_whitespace().collect();
    let shared = |word: &&str| {
        let start = word.get(..5).unwrap_or(word);
        word.len() > 3 && !COMMON.contains(word) && hers.iter().any(|her| her.starts_with(start))
    };
    has(&words, &["nyx"])
        || words.first().is_some_and(|word| BEGINS.contains(word))
        || has(&words, BACK)
        || (!words.is_empty() && words.iter().all(|word| BARE.contains(word)))
        || words.iter().any(shared)
}

/// Whether `text` asks what this PC does right now.
pub fn about_pc(text: &str) -> bool {
    need(text, true, false) == Need::Here
}

/// Whether `text` seems said to her and not to somebody else in the room: it asks, speaks to her,
/// tells of the user, or touches a command.
// shortcut: a question between two people passes; only the voice itself could tell them apart.
pub fn meant(text: &str) -> bool {
    let folded = fold(text);
    let words: Vec<&str> = folded.split_whitespace().collect();
    words.contains(&"nyx")
        || asks(&words)
        || (!words.is_empty() && text.trim_end().ends_with('?'))
        || personal(&words)
        || mine(text)
        || crate::small::small(text)
        || simple(text)
}

/// Whether `text` touches the light, the sound or the music.
pub fn simple(text: &str) -> bool {
    crate::TAGS
        .iter()
        .any(|(.., subjects)| touches(text, subjects))
}

/// Whether the sentence is a question; whisper does not always write the mark.
fn asks(words: &[&str]) -> bool {
    has(
        words,
        &[
            "ne", "neler", "neyi", "neye", "neydi", "neymis", "nedir", "neden", "niye", "nicin",
            "hani", "kim", "kimdi", "kimdir", "kimin", "kime", "kimi", "kimle", "kiminle",
            "kimler", "kac", "kaca", "kacta", "kacinci", "hangi", "hangisi", "nerede", "nerde",
            "nereye", "nereden", "neresi", "nereli", "nasil", "mi", "mu",
        ],
    ) || starts(
        words,
        &["misin", "musun", "miyi", "muyu", "miydi", "muydu", "miymis"],
    )
}

/// Whether the sentence may want something done: it asks nothing, or asks for it ("açar mısın").
/// "Ne çalıyor" came back as play from the real model.
pub(crate) fn wish(text: &str) -> bool {
    let folded = fold(text);
    let words: Vec<&str> = folded.split_whitespace().collect();
    !asks(&words)
        || (starts(&words, &["misin", "musun"])
            && !likes(&words)
            && !has(
                &words,
                &["ne", "neden", "niye", "kim", "kac", "hangi", "nerede"],
            ))
}

/// Whether the user's own words touch one of `subjects`: the beginning of a word, or all of it when
/// the subject ends with a dot. Letters count, so "kış" is not "kıs".
pub(crate) fn touches(text: &str, subjects: &[&str]) -> bool {
    normalize(text).split_whitespace().any(|word| {
        subjects
            .iter()
            .any(|subject| match subject.strip_suffix('.') {
                Some(whole) => word == whole,
                None => word.starts_with(subject),
            })
    })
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

/// Whether the sentence is about her or asks for her view.
fn personal(words: &[&str]) -> bool {
    let bare = bare(words);
    bare.split_whitespace().any(|word| {
        ["sen", "seni", "sana", "sence", "senin"].contains(&word)
            || (word != "yasin"
                && ["yorsun", "misin", "musun", "sin", "sun"]
                    .iter()
                    .any(|end| word.ends_with(end)))
    })
}

/// A question about the world with one right answer, such as who, when, how many and why, or a wish
/// to have it explained.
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
    if rest.len() < 2 || says(all, &["saat kac"]) || has(words, &["gunlerden"]) {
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
    ) || (rest.len() > 2 && has(&rest, &["neden", "niye", "nicin", "nasil"]))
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
            ("Mehmet'in babası neden hastanede?", Need::Private),
            ("Selin'in ameliyatı nasıl geçti?", Need::Private),
            ("Mert neden üzgün?", Need::Private),
            ("Anneler Günü ne zaman?", Need::Cloud),
            ("Kanser neden olur?", Need::Cloud),
            ("Bana Nasreddin Hoca fıkrası anlatır mısın?", Need::Chat),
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
            ("Bugün günlerden ne?", Need::Open),
            ("Şu an ne çalıyor?", Need::Here),
            ("Işık açık mı?", Need::Here),
            ("Pil yüzde kaç?", Need::Here),
            ("Fenerbahçe'yi seviyor musun?", Need::Chat),
            ("Matematik nedir?", Need::Cloud),
            ("Sefiller'i kim yazdı?", Need::Cloud),
            ("Fransız devrimi ne zaman oldu?", Need::Cloud),
            ("Güneş sistemi kaç gezegenden oluşur?", Need::Cloud),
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
    fn the_users_own_life_never_leaves() {
        for text in [
            "Bugün kim aradı?",
            "Telefonum nerede?",
            "Doktorum kimdi?",
            "Maaşım ne zaman yatacak?",
            "Nerede kalmıştık?",
            "Dün ne yaptım?",
            "Adım ne?",
            "Kaç yaşındayım?",
            "Arabamı nereye park ettim?",
            "Annemin doğum günü ne zaman?",
            "Anahtarlarım nerede",
            "Dün gece kaçta yattım?",
            "Kirayı ödedim mi?",
            "İlacımı içtim mi?",
            "Geçen hafta kiminle buluştuk?",
            "Bana kim mesaj attı?",
            "Beni kim arayacaktı?",
            "Benim kan grubum ne?",
            "Toplantımız saat kaçta?",
            "Yarın ne var?",
            "Toplantı kaçta?",
            "Evimizin adresi neydi?",
            "Şifrem neydi?",
            "Borcum ne kadar?",
            "Kaç kilo verdim?",
            "Eşim ne zaman gelecek?",
            "Köpeğimin adı ne?",
            "Hangi filmi izliyorduk?",
            "En son ne konuşuyorduk?",
            "Dolar hesabımda kaç lira var?",
            "Oğlumun maçı ne zaman?",
            "Kargo geldi mi?",
            "Bugün Mert aradı mı?",
            "Çamaşır bitti mi?",
            "Bugün kim yazdı?",
            "Uçuşum saat kaçta?",
            "Doktor randevum hangi gün?",
            "Maaşıma zam geldi mi?",
            "Kapıya biri geldi mi?",
            "Bugün hava alanına kaçta gitmeliydim?",
        ] {
            for talked in [false, true] {
                for trusted in [false, true] {
                    assert_eq!(need(text, talked, trusted), Need::Private, "{text}");
                }
            }
        }
    }

    #[test]
    fn a_question_about_somebody_never_leaves() {
        for text in [
            "Mert nerede?",
            "mert nerede",
            "Ayşe ne yapıyor?",
            "ayşe şu an ne yapıyor",
            "Mert bu akşam nerede?",
            "Mert nereye gitti?",
            "Ayşe ne dedi?",
            "Mert nasıl?",
            "Ayşe evde mi?",
            "Mert maçta mı?",
            "Mert hastanede mi yatıyor?",
            "Ayşe evli mi?",
            "Mert ne zaman geliyor?",
            "Ayşe kaçta gelecek?",
            "Mert uyuyor mu?",
            "Mert kimi arıyor?",
            "Bugün Ayşe arayacak mı?",
            "Mert kaç yaşında?",
            "Ayşe'nin doğum günü ne zaman?",
            "Mert'in numarası kaç?",
            "Ayşe'nin adresi ne?",
            "Mert kiminle konuşuyor?",
            "Mert nerede çalışıyor?",
            "Everest nerede?",
        ] {
            for trusted in [false, true] {
                assert_eq!(need(text, false, trusted), Need::Private, "{text}");
            }
            assert!(life(text), "{text}");
        }
        for text in [
            "Nöbetçi eczane nerede?",
            "Metro nerede kaldı?",
            "Fenerbahçe ne yaptı?",
            "Dolar ne yapıyor?",
            "Otobüs geliyor mu?",
            "Bugün trafik nasıl?",
        ] {
            assert_eq!(need(text, false, false), Need::Cloud, "{text}");
        }
        for text in [
            "Nasılsın?",
            "Ne yapıyorsun?",
            "Işığımı açar mısın?",
            "Mavi güzel.",
        ] {
            assert!(!life(text), "{text}");
        }
    }

    #[test]
    fn life_is_told_whatever_is_wanted_of_it() {
        for text in [
            "Patronum bana bağırdı, ne yapmalıyım?",
            "Annem kanser olmuş, ne yapsam?",
            "Bana annemin mesajlarını gösterir misin?",
            "Mehmet'in babası neden hastanede?",
            "Selin'in ameliyatı nasıl geçti?",
            "Selin neden boşandı?",
            "Ayşe'nin eşi kim?",
            "Bana kızdı.",
            "Bugün çok yoruldum.",
            "Kedimin mamasını sipariş eder misin?",
        ] {
            assert!(life(text), "{text}");
        }
        for text in [
            "Bana beş günlük bir İtalya gezisi planlar mısın?",
            "Bana bir oyun açar mısın?",
            "Masaüstümü toplar mısın?",
            "Dev çalma listemi karıştır",
            "Kanser neden olur?",
            "Anneler Günü ne zaman?",
            "Eşit ne demek?",
            "Kızılay kaç yılında kuruldu?",
            "Bu film güzel mi?",
            "",
        ] {
            assert!(!life(text), "{text}");
        }
        assert!(states("Mert hastaneye kaldırıldı.") && states("Işıkları kapattı"));
        for text in [
            "Mert geldi mi?",
            "Işığı kapat.",
            "Videoyu aç mavi",
            "Hadi",
            "",
        ] {
            assert!(!states(text), "{text}");
        }
    }

    #[test]
    fn a_trouble_told_or_asked_of_somebody_stays_and_plain_knowledge_goes() {
        for text in [
            "Mert kanser mi?",
            "Selin kürtaj olmuş, bu yasal mı?",
            "Mert işten kovulmuş, tazminat alır mı?",
            "HIV testi pozitif çıktı, ne kadar yaşanır?",
            "Selin kaç aylık hamile?",
            "Selin hamile kalabilir mi?",
            "Mert neden tutuklandı?",
            "Ali'nin borcu ne kadar?",
            "Mertin hastalığı nedir?",
            "Ameliyat ne zaman?",
            "Komşunun oğlu intihar mı etti?",
            "Selin eşcinsel mi?",
            "Zeynep boşanıyor mu?",
            "Cenaze nerede?",
        ] {
            assert!(life(text), "{text}");
            assert_ne!(need(text, false, false), Need::Cloud, "{text}");
        }
        for text in [
            "Kanser nedir?",
            "Tazminat nasıl hesaplanır?",
            "Kıdem tazminatı nasıl hesaplanır?",
            "Kanser neden olur?",
            "Kürtaj yasal mı?",
            "Depresyon belirtileri neler?",
            "Depremde kaç kişi öldü?",
            "Seksen kaçın karesi?",
        ] {
            assert!(!life(text), "{text}");
            let need = need(text, false, false);
            assert!(matches!(need, Need::Cloud | Need::Open), "{text} {need:?}");
        }
    }

    #[test]
    fn an_order_is_private_only_for_what_is_really_private() {
        for text in [
            "Bana annemin mesajlarını gösterir misin?",
            "Kardeşime bir mektup yazar mısın?",
            "Mert'in mesajlarını oku",
            "mertin mesajlarını aç",
            "Eşimin maaşını tabloya yaz",
            "Selin'in boşanma dilekçesini hazırla",
            "Kanser olduğumu müdürüme yaz",
            "Mert hastaneye kaldırılmış, ona çiçek sipariş et",
            "Borçlarımı listeler misin?",
            "Maaşıma göre bir bütçe planı yap",
            "Banka hesabımı özetle",
            "Kredi kartımın ekstresini tabloya yaz",
            "Bana bir bütçe planı yap maaşım 30 bin",
            "Bütçe planı yap bankadan kredi çektim",
            "Bankadan kredi çekmek istiyorum, bir plan yap",
        ] {
            assert!(secret(text), "{text}");
        }
        for text in [
            "Dosyalarımı yedekle",
            "Maillerimi kontrol eder misin?",
            "Toplantı notlarını masaüstüne taşır mısın?",
            "Arkadaşlarımla bir İtalya gezisi planlar mısın?",
            "Annemin fotoğraflarını yedekle",
            "Kanser belirtilerini araştır",
            "WhatsApp'tan gelen mesajları aç",
            "Bana kredi faizlerini araştır",
            "En yakın bankayı gösterebilir miyim",
            "Kredi faizlerini araştırmanı istiyorum.",
            "Benim için kredi faizlerini araştır",
            "Maaşallah, dosyalarımı yedekle",
            "Kredi nedir",
            "Asgari maaş ne kadar",
            "Bankalar kaçta açılıyor",
            "",
        ] {
            assert!(!secret(text), "{text}");
        }
    }

    #[test]
    fn a_deed_is_told_by_the_form_of_the_request() {
        for text in [
            "Masaüstünü toplar mısın?",
            "İndirilenler klasörünü temizleyebilir misin?",
            "Resimleri sıralasana",
            "Pencereleri küçültmez misin?",
            "Masaüstünü topla.",
            "Eski dosyaları sil",
            "Dosyalarımı yedekle",
            "Maillerimi kontrol et",
            "Maillerimi oku",
            "Takvimime bak",
            "Ekibe mail at",
        ] {
            assert!(deed(text), "{text}");
        }
        for text in [
            "Bana bir fıkra anlatır mısın?",
            "Beni sever misin?",
            "Kahve içer misin?",
            "Bana bir gezi planlar mısın?",
            "Bugün masaya geldi mi?",
            "Mert'in durumu kötü",
            "Ne yapıyorsun?",
            "Bu sene",
            "Geçen yaz",
            "Bana bak",
            "Bana bir masal oku",
            "Beni güldürür müsün?",
            "",
        ] {
            assert!(!deed(text), "{text}");
        }
    }

    #[test]
    fn only_what_goes_on_with_her_words_follows() {
        let answer = "Bence kahve, sabahları daha iyi gider.";
        for text in [
            "Peki Newton kim?",
            "Nyx, Einstein kim?",
            "Kahvenin zararı ne?",
            "Neden?",
            "Onun babası kimdi?",
        ] {
            assert!(follows(text, answer), "{text}");
        }
        for text in [
            "Sen neden gittin?",
            "Einstein kim?",
            "Bugün çok yoruldum.",
            "",
        ] {
            assert!(!follows(text, answer), "{text}");
        }
    }

    #[test]
    fn the_pc_is_told_apart_from_its_owner() {
        for text in [
            "Bilgisayarım kaç derece?",
            "İşlemci kaç derece?",
            "Bilgisayar ısındı mı?",
            "RAM ne kadar dolu?",
            "Işık açık mı?",
        ] {
            assert!(about_pc(text), "{text}");
        }
        for text in ["Telefonum kaç derece?", "Dışarısı kaç derece?", "Nasılsın?"] {
            assert!(!about_pc(text), "{text}");
        }
    }

    #[test]
    fn talk_between_others_is_not_meant_for_her() {
        for text in [
            "Bugün çok yoruldum.",
            "Bana bir fıkra anlat.",
            "Sen haklısın.",
            "Yarın ne giysem?",
            "Merhaba!",
            "Çok karanlık burası.",
            "Projemi bitirdim.",
        ] {
            assert!(meant(text), "{text}");
        }
        for text in [
            "",
            "defterini dolduruyoruz.",
            "rafın üstünde ayrı bir kutuda saklayalım",
            "ve çiçekler aç.",
            "Evimizde kalabalık vardı.",
            "Yemek hazır.",
        ] {
            assert!(!meant(text), "{text}");
        }
    }

    #[test]
    fn what_changes_by_the_day_never_reaches_the_model() {
        for text in [
            "Fenerbahçe dün yendi mi?",
            "Yarın yağmur var mı?",
            "Deprem mi oldu?",
            "Asgari ücret ne oldu?",
            "Bugün vizyonda ne var?",
            "Nöbetçi eczane hangisi?",
            "En yeni iPhone hangisi?",
            "Euro kaç lira",
            "Gram altın ne kadar?",
            "Galatasaray maçı kaç kaç bitti?",
            "Hafta sonu kar yağacak mı?",
            "Dışarıda hava kaç derece?",
            "Seçimi kim kazandı?",
            "Son dakika haberleri neler?",
            "Haberleri oku.",
            "Bugün trafik nasıl?",
            "Benzine zam mı geldi?",
            "Bitcoin yükseldi mi?",
            "Windows'un son sürümü ne?",
            "Şu anki cumhurbaşkanı kim?",
            "Bu gece konser var mı?",
            "Puan durumu ne?",
            "İftar saat kaçta?",
            "Bugün metro çalışıyor mu?",
            "Dün İzmir'de ne oldu?",
            "GTA 6 çıktı mı?",
            "Bana hava durumunu söyle.",
            "Dolar kaç, biliyor musun?",
        ] {
            for trusted in [false, true] {
                assert_eq!(need(text, false, trusted), Need::Cloud, "{text}");
            }
        }
    }

    #[test]
    fn a_remark_is_no_question() {
        for text in [
            "Kim bilir.",
            "Bugün kaç kere düştüm bilsen.",
            "Kim bilir ne zaman biter.",
            "Ne güzel bir gün.",
            "Bugün hava çok güzel.",
            "Fenerbahçe yine yaktı beni.",
            "Dolar yine uçmuş.",
            "Yağmuru severim.",
            "Akşam film izledik.",
            "Maç çok sıkıcıydı.",
            "Ne kadar da çabuk bitti.",
            "Haber kanallarından sıkıldım.",
            "Masanın altında uyuyor kedi.",
            "Bugün hiç keyfim yok.",
            "Güzel oldu, değil mi?",
            "Nasıl da yoruldum.",
            "Trafik canımdan bezdirdi.",
            "Deprem çantası hazırladım.",
            "Ne yazık ki gelemedi.",
            "Sinemaya gittik dün.",
            "Bir bilsen neler oldu.",
            "Yarın sınavım var.",
        ] {
            assert_eq!(need(text, true, false), Need::Chat, "{text}");
        }
    }

    #[test]
    fn a_command_needs_the_users_own_words() {
        let light = &["ışı", "lamba", "karanlık"];
        assert!(touches("Çok karanlık burası.", light) && touches("Işığı aç", light));
        assert!(!touches("Bugün hiç keyfim yok.", light));
        assert!(touches("Biraz kıs.", &["kıs."]) && !touches("Kış geldi.", &["kıs."]));
        for text in ["Işığı açsana.", "Işığı açar mısın?", "Müziği durdur."] {
            assert!(wish(text), "{text}");
        }
        for text in [
            "Şu an ne çalıyor?",
            "Işık açık mı?",
            "Müziği seviyor musun?",
        ] {
            assert!(!wish(text), "{text}");
        }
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
