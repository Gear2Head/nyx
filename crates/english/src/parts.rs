//! The parts of a pattern that are read by themselves: a colour, an amount, a time, a name. Each
//! gives what may be meant and how many words it takes, the likeliest first.

use crate::{number, time, tokens::Token};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Color,
    Level,
    /// Any number.
    Number,
    /// "10 minutes"
    Span,
    When,
    /// A day the weather is asked for.
    Day,
    Date,
    /// One of the apps the Turkish table knows.
    App,
    /// A name of up to four words, of no thing in the room.
    Name,
    /// A [`Kind::Name`] that is nothing one does: "start walking".
    Program,
    City,
    /// An address: "github.com".
    Site,
    /// What to search for or to play, up to eight words.
    Query,
    /// Words of the user's that must reach the calendar or the list as they are.
    Held,
    /// Any words at all.
    Text,
    /// A calculation.
    Sum,
    Money,
    Unit,
    Tongue,
    Folder,
}

impl Kind {
    pub fn of(name: &str) -> Option<Self> {
        Some(match name {
            "color" => Self::Color,
            "level" => Self::Level,
            "n" => Self::Number,
            "span" => Self::Span,
            "when" => Self::When,
            "day" => Self::Day,
            "date" => Self::Date,
            "app" => Self::App,
            "name" => Self::Name,
            "program" => Self::Program,
            "city" => Self::City,
            "site" => Self::Site,
            "q" => Self::Query,
            "held" => Self::Held,
            "text" => Self::Text,
            "sum" => Self::Sum,
            "money" => Self::Money,
            "unit" => Self::Unit,
            "tongue" => Self::Tongue,
            "folder" => Self::Folder,
            _ => return None,
        })
    }
}

const COLORS: &[(&str, &str)] = &[
    ("warm white", "sıcak beyaz"),
    ("soft white", "sıcak beyaz"),
    ("cool white", "soğuk beyaz"),
    ("cold white", "soğuk beyaz"),
    ("red", "kırmızı"),
    ("blue", "mavi"),
    ("green", "yeşil"),
    ("yellow", "sarı"),
    ("orange", "turuncu"),
    ("purple", "mor"),
    ("violet", "mor"),
    ("pink", "pembe"),
    ("white", "beyaz"),
    ("turquoise", "turkuaz"),
    ("cyan", "turkuaz"),
    ("teal", "turkuaz"),
    ("navy blue", "lacivert"),
    ("navy", "lacivert"),
    ("burgundy", "bordo"),
    ("maroon", "bordo"),
    ("lilac", "lila"),
    ("lavender", "lila"),
];

/// As they are said, and what the Turkish table calls them.
const APPS: &[(&str, &str)] = &[
    ("google chrome", "Chrome"),
    ("chrome", "Chrome"),
    ("chrome browser", "Chrome"),
    ("visual studio code", "VS Code"),
    ("vscode", "VS Code"),
    ("spotify", "Spotify"),
    ("discord", "Discord"),
    ("steam", "Steam"),
    ("microsoft edge", "Edge"),
    ("edge", "Edge"),
    ("firefox", "Firefox"),
    ("terminal", "Terminal"),
    ("windows terminal", "Terminal"),
    ("command prompt", "Terminal"),
    ("notepad", "Not Defteri"),
    ("calculator", "Hesap Makinesi"),
    ("file explorer", "Dosya Gezgini"),
    ("windows explorer", "Dosya Gezgini"),
    ("explorer", "Dosya Gezgini"),
    ("whatsapp", "WhatsApp"),
    ("telegram", "Telegram"),
    ("obs", "OBS"),
    ("obs studio", "OBS"),
    ("settings", "Ayarlar"),
    ("windows settings", "Ayarlar"),
    ("epic games", "Epic Games"),
    ("epic games launcher", "Epic Games"),
    ("epic", "Epic Games"),
    ("lychnos", "Lychnos"),
    ("youtube", "YouTube"),
];

const MONEY: &[(&str, &str)] = &[
    ("canadian dollars", "kanada doları"),
    ("canadian dollar", "kanada doları"),
    ("australian dollars", "avustralya doları"),
    ("australian dollar", "avustralya doları"),
    ("us dollars", "dolar"),
    ("us dollar", "dolar"),
    ("american dollars", "dolar"),
    ("dollars", "dolar"),
    ("dollar", "dolar"),
    ("bucks", "dolar"),
    ("usd", "dolar"),
    ("euros", "euro"),
    ("euro", "euro"),
    ("eur", "euro"),
    ("british pounds", "sterlin"),
    ("pounds sterling", "sterlin"),
    ("sterling", "sterlin"),
    ("gbp", "sterlin"),
    ("pounds", "sterlin"),
    ("pound", "sterlin"),
    ("turkish liras", "lira"),
    ("turkish lira", "lira"),
    ("liras", "lira"),
    ("lira", "lira"),
    ("try", "lira"),
    ("tl", "lira"),
    ("yen", "yen"),
    ("swiss francs", "frank"),
    ("francs", "frank"),
];

const UNITS: &[(&str, &str)] = &[
    ("square meters", "metrekare"),
    ("square meter", "metrekare"),
    ("cubic meters", "metreküp"),
    ("cubic meter", "metreküp"),
    ("nautical miles", "deniz mili"),
    ("miles", "mil"),
    ("mile", "mil"),
    ("kilometers", "kilometre"),
    ("kilometer", "kilometre"),
    ("km", "kilometre"),
    ("kms", "kilometre"),
    ("meters", "metre"),
    ("meter", "metre"),
    ("centimeters", "santimetre"),
    ("centimeter", "santimetre"),
    ("cm", "santimetre"),
    ("millimeters", "milimetre"),
    ("millimeter", "milimetre"),
    ("mm", "milimetre"),
    ("inches", "inç"),
    ("inch", "inç"),
    ("feet", "fit"),
    ("foot", "fit"),
    ("ft", "fit"),
    ("yards", "yarda"),
    ("yard", "yarda"),
    ("kilograms", "kilo"),
    ("kilogram", "kilo"),
    ("kilos", "kilo"),
    ("kilo", "kilo"),
    ("kg", "kilo"),
    ("grams", "gram"),
    ("gram", "gram"),
    ("ounces", "ons"),
    ("ounce", "ons"),
    ("pounds", "libre"),
    ("pound", "libre"),
    ("lbs", "libre"),
    ("lb", "libre"),
    ("liters", "litre"),
    ("liter", "litre"),
    ("milliliters", "mililitre"),
    ("ml", "mililitre"),
    ("gallons", "galon"),
    ("gallon", "galon"),
    ("degrees fahrenheit", "fahrenhayt"),
    ("fahrenheit", "fahrenhayt"),
    ("f", "fahrenhayt"),
    ("degrees celsius", "santigrat"),
    ("degrees", "derece"),
    ("celsius", "santigrat"),
    ("c", "santigrat"),
    ("kelvin", "kelvin"),
    ("seconds", "saniye"),
    ("second", "saniye"),
    ("minutes", "dakika"),
    ("minute", "dakika"),
    ("hours", "saat"),
    ("hour", "saat"),
    ("days", "gün"),
    ("day", "gün"),
    ("weeks", "hafta"),
    ("week", "hafta"),
    ("months", "ay"),
    ("month", "ay"),
    ("years", "yıl"),
    ("year", "yıl"),
    ("megabytes", "megabayt"),
    ("mb", "megabayt"),
    ("gigabytes", "gigabayt"),
    ("gigabyte", "gigabayt"),
    ("gb", "gigabayt"),
    ("terabytes", "terabayt"),
    ("terabyte", "terabayt"),
    ("tb", "terabayt"),
    ("megabits", "megabit"),
];

const TONGUES: &[(&str, &str)] = &[
    ("english", "ingilizce"),
    ("german", "almanca"),
    ("french", "fransızca"),
    ("spanish", "ispanyolca"),
    ("italian", "italyanca"),
    ("russian", "rusça"),
    ("arabic", "arapça"),
    ("turkish", "türkçe"),
];

const FOLDERS: &[(&str, &str)] = &[
    ("downloads", "indirilenler"),
    ("download", "indirilenler"),
    ("documents", "belgeler"),
    ("pictures", "resimler"),
    ("photos", "resimler"),
    ("desktop", "masaüstü"),
    ("videos", "videolar"),
    ("music", "müzik"),
];

/// With one of these in it, what is opened or started is no program, file or site.
const NO_NAME: &[&str] = &[
    "please",
    "now",
    "a",
    "about",
    "again",
    "all",
    "an",
    "and",
    "any",
    "anything",
    "as",
    "at",
    "bag",
    "book",
    "bottle",
    "box",
    "but",
    "by",
    "can",
    "car",
    "curtains",
    "day",
    "door",
    "doors",
    "eye",
    "eyes",
    "fire",
    "for",
    "fridge",
    "from",
    "gate",
    "her",
    "him",
    "his",
    "if",
    "in",
    "is",
    "it",
    "its",
    "jar",
    "lid",
    "life",
    "me",
    "mind",
    "mouth",
    "my",
    "nothing",
    "of",
    "off",
    "on",
    "or",
    "our",
    "out",
    "over",
    "present",
    "presents",
    "so",
    "something",
    "that",
    "the",
    "their",
    "them",
    "then",
    "these",
    "this",
    "those",
    "to",
    "up",
    "us",
    "wide",
    "wine",
    "with",
    "you",
    "your",
    "yourself",
    "not",
    "nobody",
    "everything",
    "someone",
    "window",
    "again",
    "when",
    "oven",
    "umbrella",
    "present",
    "sesame",
];

/// What is played without any music: "play with the kids", "play football".
const NO_TUNE: &[&str] = &[
    "me",
    "when",
    "if",
    "him",
    "with",
    "along",
    "dead",
    "dumb",
    "fair",
    "football",
    "soccer",
    "basketball",
    "tennis",
    "chess",
    "cards",
    "poker",
    "outside",
    "inside",
    "together",
    "tricks",
    "nice",
    "games",
    "around",
    "the",
    "guitar",
    "piano",
    "drums",
    "hide",
    "tag",
    "it",
    "at",
    "by",
    "house",
    "golf",
    "cool",
    "safe",
    "against",
    "for",
];
/// After "the" these are played with the hands or the feet, not from a playlist.
const NO_TUNES: &[&str] = &[
    "lottery", "guitar", "piano", "drums", "violin", "game", "games", "role", "part", "fool",
    "field", "market", "victim", "hero", "long", "flute", "stock",
];

/// No city: "in here", "in my room".
const NO_CITY: &[&str] = &[
    "here",
    "my",
    "the",
    "this",
    "it",
    "a",
    "an",
    "there",
    "your",
    "our",
    "his",
    "her",
    "general",
    "today",
    "tomorrow",
    "tonight",
    "now",
    "me",
    "us",
    "space",
    "hell",
    "bed",
    "summer",
    "winter",
    "spring",
    "autumn",
    "morning",
    "evening",
    "night",
    "weekend",
    "week",
    "home",
    "and",
    "work",
    "what",
    "that",
    "which",
    "degrees",
    "celsius",
    "fahrenheit",
];

type Read = Vec<(usize, String)>;

pub fn read(kind: Kind, tokens: &[Token], at: usize) -> Read {
    if at >= tokens.len() {
        return Vec::new();
    }
    let one = |found: Option<(usize, String)>| found.into_iter().collect();
    match kind {
        Kind::Color => listed(COLORS, tokens, at),
        Kind::Level => number::level(tokens, at),
        Kind::Number => one(number::number(tokens, at)),
        Kind::Span => one(number::span(tokens, at)),
        Kind::When => time::when(tokens, at),
        Kind::Day => one(time::weather_day(tokens, at)),
        Kind::Date => one(time::date(tokens, at)),
        Kind::App => listed(APPS, tokens, at),
        Kind::Money => listed(MONEY, tokens, at),
        Kind::Unit => listed(UNITS, tokens, at),
        Kind::Tongue => listed(TONGUES, tokens, at),
        Kind::Folder => listed(FOLDERS, tokens, at),
        Kind::Sum => one(sum(tokens, at)),
        Kind::Name => words(tokens, at, 4, |w, _| !NO_NAME.contains(&w)),
        Kind::Program => words(tokens, at, 4, |w, _| {
            !NO_NAME.contains(&w) && !w.ends_with("ing")
        }),
        Kind::City => words(tokens, at, 3, |w, _| {
            !NO_CITY.contains(&w)
                && time::weekday(w).is_none()
                && w.starts_with(char::is_alphabetic)
        }),
        Kind::Site => {
            let raw = tokens[at].raw.trim_end_matches(['.', ',', '!', '?']);
            let named = raw
                .split_once('.')
                .is_some_and(|(a, b)| !a.is_empty() && b.len() >= 2);
            let plain = raw
                .chars()
                .all(|c| c.is_alphanumeric() || ".-/".contains(c));
            let letters = raw.contains(char::is_alphabetic);
            one((named && plain && letters).then(|| (1, raw.to_owned())))
        }
        Kind::Query => {
            let first = tokens[at].word.as_str();
            let second = tokens.get(at + 1).map_or("", |t| t.word.as_str());
            if NO_TUNE.contains(&first) && !(first == "the" && !NO_TUNES.contains(&second)) {
                return Vec::new();
            }
            words(tokens, at, 8, |_, _| true)
        }
        Kind::Held => words(tokens, at, 30, |_, _| true),
        Kind::Text => words(tokens, at, 70, |_, _| true),
    }
}

/// The names of `list` that stand at `at`, the longest first.
fn listed(list: &[(&str, &str)], tokens: &[Token], at: usize) -> Read {
    let mut found: Read = list
        .iter()
        .filter_map(|(name, meant)| {
            let len = name.split(' ').count();
            let mut said = tokens.get(at..at + len)?.iter();
            name.split(' ')
                .all(|w| said.next().is_some_and(|t| t.word == w))
                .then(|| (len, (*meant).to_owned()))
        })
        .collect();
    found.sort_by_key(|(len, _)| std::cmp::Reverse(*len));
    found
}

/// Up to `most` words as they were said, the fewest first, as long as each of them `may` be one.
fn words(tokens: &[Token], at: usize, most: usize, may: impl Fn(&str, usize) -> bool) -> Read {
    let mut out = Read::new();
    let mut said = String::new();
    for (n, token) in tokens[at..].iter().take(most).enumerate() {
        if !may(&token.word, n) {
            break;
        }
        if !token.raw.is_empty() {
            if !said.is_empty() {
                said.push(' ');
            }
            said.push_str(&token.raw);
        }
        let edge = |c: char| c.is_whitespace() || ".,;:!?…\"“”«»".contains(c);
        let bare = said.trim_matches(edge);
        if !bare.is_empty() {
            out.push((n + 1, bare.to_owned()));
        }
    }
    out
}

/// "5 plus 3 times 2" as "5 artı 3 çarpı 2"; there has to be something to work out.
fn sum(tokens: &[Token], at: usize) -> Option<(usize, String)> {
    let word = |i: usize| tokens.get(i).map_or("", |t| t.word.as_str());
    let (mut end, first) = number::number(tokens, at).map(|(len, n)| (at + len, n))?;
    let mut out = first;
    let mut steps = 0;
    loop {
        let (len, sign) = match (word(end), word(end + 1)) {
            ("plus" | "+", _) => (1, "artı"),
            ("minus" | "-", _) => (1, "eksi"),
            ("times" | "x" | "*" | "×", _) => (1, "çarpı"),
            ("multiplied", "by") => (2, "çarpı"),
            ("divided", "by") => (2, "bölü"),
            ("over" | "/" | "÷", _) => (1, "bölü"),
            ("to", "the") if word(end + 2) == "power" && word(end + 3) == "of" => (4, "üzeri"),
            ("squared", _) => {
                out.push_str(" üzeri 2");
                (steps, end) = (steps + 1, end + 1);
                continue;
            }
            ("cubed", _) => {
                out.push_str(" üzeri 3");
                (steps, end) = (steps + 1, end + 1);
                continue;
            }
            _ => break,
        };
        let Some((more, n)) = number::number(tokens, end + len) else {
            break;
        };
        out = format!("{out} {sign} {n}");
        steps += 1;
        end += len + more;
    }
    (steps > 0).then(|| (end - at, out))
}

/// `value` with a Turkish ending after its apostrophe: "London'da", "Discord'un".
pub fn with_ending(value: &str, ending: &str) -> String {
    if ending.is_empty() {
        return value.to_owned();
    }
    let lower = value.to_lowercase();
    let last = lower.chars().last().unwrap_or('a');
    // A silent "e" at the end of an English name is not heard, but it is what is written.
    let vowel = lower
        .chars()
        .rev()
        .find(|c| "aeıioöuü".contains(*c))
        .unwrap_or('e');
    let front = "eiöü".contains(vowel);
    let hard = "fstkçşhp".contains(last);
    let open = "aeıioöuüy".contains(last);
    let narrow = match vowel {
        'a' | 'ı' => 'ı',
        'e' | 'i' => 'i',
        'o' | 'u' => 'u',
        _ => 'ü',
    };
    match ending {
        "da" => format!(
            "{value}'{}{}",
            if hard { 't' } else { 'd' },
            if front { 'e' } else { 'a' }
        ),
        "ya" => format!("{value}y{}", if front { 'e' } else { 'a' }),
        "nin" => format!("{value}'{}{narrow}n", if open { "n" } else { "" }),
        _ => value.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::tokens;

    #[test]
    fn endings_follow_the_name() {
        for (name, ending, whole) in [
            ("London", "da", "London'da"),
            ("Berlin", "da", "Berlin'de"),
            ("New York", "da", "New York'ta"),
            ("Discord", "nin", "Discord'un"),
            ("Chrome", "nin", "Chrome'nin"),
            ("Spotify", "nin", "Spotify'nin"),
        ] {
            assert_eq!(with_ending(name, ending), whole);
        }
    }

    #[test]
    fn a_name_is_no_thing_in_the_room() {
        let one = |kind, text: &str| {
            let said = tokens(text).unwrap();
            read(kind, &said, 0)
                .into_iter()
                .any(|(len, _)| len == said.len())
        };
        assert!(one(Kind::Name, "Rocket League") && one(Kind::Name, "github.com"));
        assert!(!one(Kind::Name, "your mouth") && !one(Kind::Name, "the door"));
        assert!(one(Kind::Query, "The Wall") && one(Kind::Query, "despacito"));
        assert!(!one(Kind::Query, "the lottery") && !one(Kind::Query, "with the kids"));
        assert!(one(Kind::City, "New York") && !one(Kind::City, "my room"));
        assert!(one(Kind::Sum, "5 plus 3 times 2") && !one(Kind::Sum, "5"));
    }
}
