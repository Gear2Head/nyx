use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

const NOUN: &[(&str, usize)] = &[
    ("larini", 3),
    ("lerini", 3),
    ("lari", 3),
    ("leri", 3),
    ("lar", 3),
    ("ler", 3),
    ("ini", 3),
    ("unu", 3),
    ("ina", 3),
    ("ine", 3),
    ("una", 3),
    ("une", 3),
    ("un", 3),
    ("yi", 3),
    ("yu", 3),
    ("ya", 3),
    ("ye", 3),
    ("i", 3),
    ("u", 3),
    ("a", 4),
    ("e", 4),
];
const VERB: &[(&str, usize)] = &[
    ("sana", 2),
    ("sene", 2),
    ("iver", 2),
    ("uver", 2),
    ("abilir", 2),
    ("ebilir", 2),
    ("yabilir", 2),
    ("yebilir", 2),
    ("abilirsin", 2),
    ("ebilirsin", 2),
    ("alim", 2),
    ("elim", 2),
    ("sek", 3),
    ("sak", 3),
    ("in", 2),
    ("ar", 2),
    ("er", 2),
    ("ir", 2),
    ("ur", 2),
];
const STOP: &[&str] = &[
    "da",
    "de",
    "ta",
    "te",
    "mi",
    "mu",
    "misin",
    "musun",
    "misiniz",
    "musunuz",
    "lutfen",
    "bana",
    "hadi",
    "sey",
    "bi",
    "ya",
    "acaba",
    "zahmet",
    "rica",
    "edersen",
    "bakalim",
    "biraz",
    "simdi",
    "su",
    "tum",
    "butun",
    "tekrar",
    "simdilik",
    "artik",
    "tik",
    "hemen",
    "tamam",
    "tesekurler",
];
const OTHER_DEVICES: &[&str] = &[
    "araba",
    "televizyon",
    "tv",
    "telefon",
    "klima",
    "ocak",
    "fırın",
    "çamaşır",
    "radyo",
    "kombi",
    "perde",
    "kamera",
    "bulaşık",
    "buzdolabı",
    "tablet",
    "robot",
    "süpürge",
];
const BRANDS: &[&str] = &["youtube", "spotify"];

pub fn tr_lower(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            'İ' => o.push('i'),
            'I' => o.push('ı'),
            '\u{307}' => {}
            _ => o.extend(c.to_lowercase()),
        }
    }
    o
}

const CASE: &[&str] = &[
    "da", "de", "ta", "te", "dan", "den", "tan", "ten", "a", "e", "ya", "ye", "i", "ı", "u", "ü",
    "yi", "yı", "yu", "yü", "in", "ın", "un", "ün", "nin", "nın", "nun", "nün", "la", "le", "yla",
    "yle", "ki", "ndan", "nden", "nda", "nde", "na", "ne", "ına", "ine", "una", "üne", "ını",
    "ini", "unu", "ünü", "si", "sı", "su", "sü", "ları", "leri", "lar", "ler",
];
const NEG_WORDS: &[&str] = &[
    "sakin", "degil", "asla", "hayir", "etme", "etmeyin", "etmesene",
];

/// Endings a name takes besides [`CASE`]: whose it is, what it is like, a question and "is".
const MORE: &[&str] = &[
    "m", "im", "ım", "um", "üm", "n", "miz", "mız", "muz", "müz", "imiz", "ımız", "umuz", "ümüz",
    "niz", "nız", "nuz", "nüz", "iniz", "ınız", "unuz", "ünüz", "li", "lı", "lu", "lü", "siz",
    "sız", "suz", "süz", "lik", "lık", "luk", "lük", "ca", "ce", "mi", "mı", "mu", "mü", "dir",
    "dır", "dur", "dür", "tir", "tır", "tur", "tür", "ydi", "ydı", "ydu", "ydü",
];
/// The longest run of endings looked at, in bytes: "'larımızdakilerden".
const MAX_TAIL: usize = 24;

/// Whether `word`, a raw one of [`split`], ends as a name does: bare or with endings after its
/// apostrophe, unlike "youtube'daç".
pub fn is_cased(word: &str) -> bool {
    word.split_once('\'')
        .is_none_or(|(name, tail)| name.is_empty() || tail.len() <= MAX_TAIL && endings(tail))
}

/// Whether `tail` is nothing but endings, one after another: "daki", "umdan".
fn endings(tail: &str) -> bool {
    // Every place an ending may stop, so a long tail is walked once.
    let mut stops = vec![false; tail.len() + 1];
    stops[0] = true;
    for at in 0..tail.len() {
        if stops[at] {
            for end in CASE.iter().chain(MORE) {
                if tail[at..].starts_with(end) {
                    stops[at + end.len()] = true;
                }
            }
        }
    }
    stops[tail.len()]
}

/// Words as (raw, command form). Raw keeps apostrophes (for query text); the command form drops
/// Turkish case suffixes after an apostrophe ("youtube'da" -> "youtube") and removes other apostrophes.
pub fn split(s: &str, placeholders: bool) -> Vec<(String, String)> {
    fn push(cur: &mut String, out: &mut Vec<(String, String)>) {
        let raw = std::mem::take(cur).trim_end_matches('\'').to_string();
        if raw.is_empty() {
            return;
        }
        let cmd = match raw.split_once('\'') {
            Some((b, r)) if !b.is_empty() && CASE.contains(&r) => b.to_string(),
            _ => raw.replace('\'', ""),
        };
        out.push((raw, cmd));
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let low = tr_lower(&s.nfkc().collect::<String>());
    for c in low.chars() {
        if c.is_alphanumeric() || (placeholders && (c == '{' || c == '}')) {
            cur.push(c);
        } else if c == '\'' || c == '’' {
            if !cur.is_empty() {
                cur.push('\'');
            }
        } else if !('\u{300}'..='\u{36f}').contains(&c) {
            push(&mut cur, &mut out);
            if c == '%' {
                out.push(("yüzde".into(), "yüzde".into()));
            }
        }
    }
    push(&mut cur, &mut out);
    out
}

/// [`split`] for a transcript, whose last word whisper may write twice ("aç, aç").
pub fn said(s: &str) -> Vec<(String, String)> {
    let mut words = split(s, false);
    while words.len() > 2 && words[words.len() - 1] == words[words.len() - 2] {
        words.pop();
    }
    words
}

pub fn words(s: &str, placeholders: bool) -> Vec<String> {
    split(s, placeholders).into_iter().map(|w| w.1).collect()
}

pub fn normalize(s: &str) -> String {
    words(s, false).join(" ")
}

/// Fixed negative words; verb forms ("kapatma", "kapatmasana") are checked against the table's verb roots.
pub fn is_negative(folded: &str) -> bool {
    NEG_WORDS.contains(&folded)
}

pub fn fold_str(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'ı' | 'î' => 'i',
            'ş' => 's',
            'ç' => 'c',
            'ğ' => 'g',
            'ö' => 'o',
            'ü' | 'û' => 'u',
            'â' => 'a',
            _ => c,
        })
        .collect()
}

pub fn fold(s: &str) -> String {
    fold_str(&normalize(s))
}

fn suffixes() -> &'static [(String, usize)] {
    static T: OnceLock<Vec<(String, usize)>> = OnceLock::new();
    T.get_or_init(|| {
        let mut v: Vec<_> = NOUN
            .iter()
            .chain(VERB)
            .map(|&(s, m)| (s.to_string(), m))
            .collect();
        for a in ["ar", "er", "ir", "ur", ""] {
            for q in ["misin", "musun", "misiniz", "musunuz"] {
                v.push((format!("{a}{q}"), 2));
            }
        }
        v.sort_by_key(|(s, _)| std::cmp::Reverse(s.len()));
        v
    })
}

/// Strips common Turkish suffixes from one folded token.
pub fn stem(tok: &str) -> String {
    if tok.starts_with('{') {
        return tok.into();
    }
    if tok.starts_with(|c: char| c.is_ascii_digit()) {
        let n = tok.bytes().take_while(u8::is_ascii_digit).count();
        return if tok.len() - n <= 3 {
            tok[..n].into()
        } else {
            tok.into()
        };
    }
    let mut t = tok.to_string();
    for _ in 0..3 {
        let Some((s, _)) = suffixes()
            .iter()
            .find(|(s, m)| t.len() >= s.len() + m && t.ends_with(s.as_str()))
        else {
            break;
        };
        t.truncate(t.len() - s.len());
        // vowel-initial suffix softens k to g (ışık -> ışığı)
        if s.starts_with(['a', 'e', 'i', 'o', 'u']) && t.ends_with('g') {
            t.pop();
            t.push('k');
        }
    }
    // aorist "eder" loses its t (et-er)
    if t == "ed" {
        t = "et".into();
    }
    t
}

pub fn lev(a: &[u8], b: &[u8], row: &mut Vec<usize>) -> usize {
    row.clear();
    row.extend(0..=b.len());
    for (i, &ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// Typo-tolerant token similarity in 0..=1 (negative verb forms are rejected before this runs).
pub fn similar(a: &str, b: &str, row: &mut Vec<usize>) -> f32 {
    if a == b {
        return 1.0;
    }
    let max = a.len().max(b.len());
    let allow = match max {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    };
    // a typo may not add or drop an "m": that would turn "kapatma" (negative) into "kapat"
    let ms = |x: &str| x.bytes().filter(|c| *c == b'm').count();
    if ms(a) != ms(b) || a.len().abs_diff(b.len()) > allow {
        return 0.0;
    }
    let d = lev(a.as_bytes(), b.as_bytes(), row);
    if d <= allow {
        1.0 - d as f32 / max as f32
    } else {
        0.0
    }
}

/// Brand names arrive with case suffixes and typos ("youtubda", "spotfyda").
fn brand(f: &str) -> Option<&'static str> {
    let mut row = Vec::new();
    BRANDS.iter().copied().find(|b| {
        ["", "da", "de", "dan", "den"].iter().any(|s| {
            f.strip_suffix(s)
                .is_some_and(|r| r.len() >= 5 && lev(r.as_bytes(), b.as_bytes(), &mut row) <= 1)
        })
    })
}

/// "artırr" -> "artır": doubled letters are typos or spelling variants, so keys ignore them.
pub fn collapse(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if !(o.ends_with(c) && c.is_alphabetic()) {
            o.push(c);
        }
    }
    o
}

/// The word that forbids whatever follows: "sakın modu kapat". Folded it would be "sakin", which
/// is only calm.
pub fn forbids(word: &str) -> bool {
    word == "sakın"
}

/// Turns the whole order down when the sentence ends in it: "daha yüksek ses istemiyorum".
pub fn refuses(folded: &str) -> bool {
    ["istemiyorum", "istemiyoruz", "istemem"].contains(&folded)
}

/// Whether the folded words after such a verb make it a time: "(kalkacağım) zaman …", "(misafirim
/// var) saat yedide …". "Saat kaç" is a question of its own and "saat geç oldu" a remark.
pub fn when(after: &[String]) -> bool {
    let asks = ["kac", "ne", "gec", "cok", "epey", "su", "erken"];
    let joins = ["zaman", "vakit", "saatte", "gun", "sirada"];
    after.first().is_some_and(|w| joins.contains(&w.as_str()))
        || after.iter().enumerate().any(|(at, w)| {
            let next = after.get(at + 1);
            w == "saat" && next.is_some_and(|w| !asks.contains(&w.as_str()))
        })
}

/// The verb of a folded word that tells what is or will be: "kalkacagim" is "kalk". "var" and "yok"
/// are such verbs themselves.
pub fn tells(folded: &str) -> Option<&str> {
    if ["var", "yok"].contains(&folded) {
        return Some(folded);
    }
    [
        "acak", "acagim", "acagiz", "ecek", "ecegim", "ecegiz", "yor", "yorum", "yoruz", "riz",
        "ruz", "icam", "icem", "ucam", "ucem",
    ]
    .iter()
    .find_map(|end| folded.strip_suffix(end))
    .map(|verb| verb.trim_end_matches(['a', 'e', 'i', 'u', 'y']))
    .filter(|verb| verb.len() > 1)
}

/// The verb of a folded word that says what one has to do, before `next`: "kalkmam lazim" is
/// "kalk".
pub fn must<'a>(folded: &'a str, next: &str) -> Option<&'a str> {
    if !["lazim", "gerek", "gerekiyor", "gerekecek"].contains(&next) {
        return None;
    }
    ["mam", "mem", "mamiz", "memiz"]
        .iter()
        .find_map(|end| folded.strip_suffix(end))
        .filter(|verb| verb.len() > 1)
}

/// The verb of a folded word that tells or asks what took place: "kapattin" is "kapat".
pub fn past(folded: &str) -> Option<&str> {
    // Six, seven and "own" only look like one.
    if ["alti", "yedi", "kendi"].contains(&folded) {
        return None;
    }
    ["", "m", "n", "k", "niz", "nuz", "lar", "ler"]
        .iter()
        .find_map(|who| {
            let did = folded.strip_suffix(who)?;
            ["di", "du", "ti", "tu"]
                .iter()
                .find_map(|end| did.strip_suffix(end))
        })
        .filter(|verb| verb.len() > 1)
}

/// Matching key of one raw word; empty for filler words.
pub fn key_token(raw: &str) -> String {
    let f = fold_str(raw);
    // The stem would make "yarı" of "tomorrow", and take "sana" off the numbers as off "açsana".
    match f.as_str() {
        "yarin" => return f,
        "seksene" => return "seksen".into(),
        "doksana" => return "doksan".into(),
        _ => {}
    }
    if STOP.contains(&collapse(&f).as_str()) {
        return String::new();
    }
    if let Some(b) = brand(&f) {
        b.into()
    } else {
        stem(&collapse(&stem(&f)))
    }
}

pub fn key(s: &str) -> String {
    let k: Vec<_> = words(s, false)
        .iter()
        .map(|w| key_token(w))
        .filter(|k| !k.is_empty())
        .collect();
    k.join(" ")
}

/// True when a key names a device the table does not control; fuzzy matching must not guess then.
pub fn is_other_device(k: &str) -> bool {
    static T: OnceLock<Vec<String>> = OnceLock::new();
    T.get_or_init(|| OTHER_DEVICES.iter().map(|d| key(d)).collect())
        .iter()
        .any(|d| k == d || (d.len() >= 4 && k.starts_with(d.as_str())))
}
