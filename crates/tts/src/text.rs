//! What a voice reads: markup and links stripped, Turkish numbers, dates and times spelled out,
//! cut into sentences of bounded length. A port of `tr_norm.py`.

/// The most of a reply that is ever spoken, in characters.
pub const MAX_CHARS: usize = 600;
/// A longer sentence is cut at a comma or a space, so one request stays short.
const MAX_SENTENCE: usize = 220;
/// Above this many digits a number is read digit by digit.
const MAX_DIGITS: usize = 12;

const ONES: [&str; 10] = [
    "", "bir", "iki", "üç", "dört", "beş", "altı", "yedi", "sekiz", "dokuz",
];
const TENS: [&str; 10] = [
    "", "on", "yirmi", "otuz", "kırk", "elli", "altmış", "yetmiş", "seksen", "doksan",
];
const MONTHS: [&str; 12] = [
    "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim",
    "Kasım", "Aralık",
];
/// Whole words, matched case-sensitively; a suffix after an apostrophe is kept.
const WORDS: [(&str, &str); 14] = [
    ("Nyx", "Niks"),
    ("GB", "gigabayt"),
    ("MB", "megabayt"),
    ("ms", "milisaniye"),
    ("VRAM", "vi ram"),
    ("GPU", "ci pi yu"),
    ("CPU", "si pi yu"),
    ("RAM", "ram"),
    ("GGUF", "ci ci yu ef"),
    ("API", "ey pi ay"),
    ("WebSocket", "Veb Soket"),
    ("Rust", "Rast"),
    ("streaming", "striming"),
    ("Spotify", "Spotifay"),
];
/// Abbreviations that end in a dot, which they take with them.
const SHORT: [(&str, &str); 5] = [
    ("Prof", "Profesör"),
    ("Dr", "Doktor"),
    ("vb", "ve benzeri"),
    ("vs", "vesaire"),
    ("örn", "örneğin"),
];

/// Turkish lowercase: I is ı and İ is i, which `to_lowercase` gets wrong.
pub fn tr_lower(text: &str) -> String {
    text.replace('I', "ı").replace('İ', "i").to_lowercase()
}

fn tr_upper(text: &str) -> String {
    text.replace('i', "İ").replace('ı', "I").to_uppercase()
}

/// A number in words; "bir" is dropped before "yüz" and "bin".
pub fn num(mut n: u64) -> String {
    if n == 0 {
        return "sıfır".into();
    }
    let mut parts = Vec::new();
    for (value, name) in [
        (1_000_000_000, "milyar"),
        (1_000_000, "milyon"),
        (1000, "bin"),
    ] {
        let q = n / value;
        n %= value;
        if q == 1 && value == 1000 {
            parts.push(name.to_owned());
        } else if q > 0 {
            parts.push(format!("{} {name}", num(q)));
        }
    }
    let (h, rest) = (n / 100, n % 100);
    if h == 1 {
        parts.push("yüz".into());
    } else if h > 1 {
        parts.push(format!("{} yüz", ONES[h as usize]));
    }
    for word in [TENS[(rest / 10) as usize], ONES[(rest % 10) as usize]] {
        if !word.is_empty() {
            parts.push(word.into());
        }
    }
    parts.join(" ")
}

/// Digits as a number, or one by one when there are too many.
fn digits(text: &str) -> String {
    match text.parse::<u64>() {
        Ok(n) if text.len() <= MAX_DIGITS => num(n),
        _ => text
            .chars()
            .filter_map(|c| c.to_digit(10))
            .map(|d| num(d.into()))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// A fraction read as a number, its leading zeros one by one: "05" is "sıfır beş".
fn fraction(text: &str) -> String {
    let rest = text.trim_start_matches('0');
    let mut words = vec!["sıfır"; text.len() - rest.len()].join(" ");
    if !rest.is_empty() {
        if !words.is_empty() {
            words.push(' ');
        }
        words.push_str(&digits(rest));
    }
    words
}

/// Markup, links and control characters out, spaces collapsed, at most [`MAX_CHARS`].
pub fn sanitize(text: &str) -> String {
    // Far more than is ever spoken; bounds the tag search below.
    let chars: Vec<char> = text.chars().take(MAX_CHARS * 8).collect();
    let mut plain = String::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        // A tag starts with a letter or a slash and closes; "< 20" is text.
        let opens = chars[i] == '<'
            && chars
                .get(i + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == '/');
        if let Some(close) = opens
            .then(|| chars[i..].iter().position(|c| *c == '>'))
            .flatten()
        {
            plain.push(' ');
            i += close + 1;
        } else {
            plain.push(chars[i]);
            i += 1;
        }
    }
    let mut out = String::with_capacity(plain.len().min(MAX_CHARS * 4));
    for word in plain.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("www.")
        {
            continue;
        }
        let mut kept = String::new();
        for c in word.chars() {
            match c {
                '<' | '>' | '*' | '_' | '#' | '`' | '~' | '|' | '[' | ']' | '{' | '}' | '«'
                | '»' | '"' | '“' | '”' => {}
                _ if c.is_control() => {}
                _ => kept.push(c),
            }
        }
        if !kept.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&kept);
        }
    }
    if out.chars().count() > MAX_CHARS {
        let cut: String = out.chars().take(MAX_CHARS).collect();
        out = match cut.rfind(' ') {
            Some(space) => cut[..space].to_owned(),
            None => cut,
        };
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

/// Reads `n` ASCII digits at `at`, if exactly that many are there.
fn run_of(chars: &[char], at: usize) -> usize {
    chars[at..]
        .iter()
        .take_while(|c| c.is_ascii_digit())
        .count()
}

fn text_of(chars: &[char], from: usize, to: usize) -> String {
    chars[from..to].iter().collect()
}

/// A number token at `at`: its words and where it ends.
fn number(chars: &[char], at: usize) -> (String, usize) {
    let first = run_of(chars, at);
    let digit_at = |i: usize| chars.get(i).is_some_and(char::is_ascii_digit);
    // 19.12.2026
    if (1..=2).contains(&first) && chars.get(at + first) == Some(&'.') {
        let m = run_of(chars, at + first + 1);
        let y_at = at + first + 1 + m + 1;
        if (1..=2).contains(&m) && chars.get(y_at - 1) == Some(&'.') && run_of(chars, y_at) == 4 {
            let day = text_of(chars, at, at + first).parse::<u64>().unwrap_or(0);
            let month = text_of(chars, at + first + 1, at + first + 1 + m)
                .parse::<usize>()
                .unwrap_or(0);
            if (1..=31).contains(&day) && (1..=12).contains(&month) {
                let year = text_of(chars, y_at, y_at + 4);
                return (
                    format!("{} {} {}", num(day), MONTHS[month - 1], digits(&year)),
                    y_at + 4,
                );
            }
        }
    }
    // 14:30
    if (1..=2).contains(&first)
        && chars.get(at + first) == Some(&':')
        && run_of(chars, at + first + 1) == 2
    {
        let hour = text_of(chars, at, at + first).parse::<u64>().unwrap_or(99);
        let minute = text_of(chars, at + first + 1, at + first + 3)
            .parse::<u64>()
            .unwrap_or(99);
        if hour < 24 && minute < 60 {
            let words = if minute == 0 {
                num(hour)
            } else {
                format!("{} {}", num(hour), num(minute))
            };
            return (words, at + first + 3);
        }
    }
    // 1.250 and 98,5
    let mut end = at + first;
    let mut whole: String = text_of(chars, at, end);
    if first <= 3 {
        while chars.get(end) == Some(&'.') && run_of(chars, end + 1) == 3 && !digit_at(end + 4) {
            whole.push_str(&text_of(chars, end + 1, end + 4));
            end += 4;
        }
    }
    let mut words = digits(&whole);
    if chars.get(end) == Some(&',') && digit_at(end + 1) {
        let n = run_of(chars, end + 1);
        words = format!(
            "{words} virgül {}",
            fraction(&text_of(chars, end + 1, end + 1 + n))
        );
        end += 1 + n;
    }
    (words, end)
}

/// Spells out numbers, dates, times, percentages and known words, as `tr_norm.normalize` does.
pub fn normalize(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let starts_numeric = chars
        .first()
        .is_some_and(|c| c.is_ascii_digit() || *c == '%');
    let mut out = String::with_capacity(text.len() * 2);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let after_word = i > 0 && is_word(chars[i - 1]);
        if c.is_alphabetic() && !after_word {
            let end = i + chars[i..].iter().take_while(|c| is_word(**c)).count();
            let word = text_of(&chars, i, end);
            if chars.get(end) == Some(&'.')
                && let Some((_, long)) = SHORT.iter().find(|(short, _)| *short == word)
            {
                out.push_str(long);
                i = end + 1;
                continue;
            }
            match WORDS.iter().find(|(short, _)| *short == word) {
                Some((_, long)) => out.push_str(long),
                None => out.push_str(&word),
            }
            i = end;
            continue;
        }
        let percent = c == '%' && {
            let next = i + 1 + usize::from(chars.get(i + 1) == Some(&' '));
            chars.get(next).is_some_and(char::is_ascii_digit)
        };
        if percent || (c.is_ascii_digit() && !after_word) {
            let start = if percent {
                i + 1 + usize::from(chars[i + 1] == ' ')
            } else {
                i
            };
            let (words, mut end) = number(&chars, start);
            if percent {
                out.push_str("yüzde ");
            }
            out.push_str(&words);
            // 9'da is "dokuzda": a spelled-out number takes its suffix without the apostrophe.
            if matches!(chars.get(end), Some('\'' | '’'))
                && chars.get(end + 1).is_some_and(|c| c.is_alphabetic())
            {
                end += 1;
            }
            i = end;
            continue;
        }
        out.push(c);
        i += 1;
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if starts_numeric {
        let mut rest = out.chars();
        rest.next()
            .map(|first| tr_upper(&first.to_string()) + rest.as_str())
            .unwrap_or_default()
    } else {
        out
    }
}

/// Cuts after `.`, `!`, `?` or `…` followed by a space, then cuts sentences longer than
/// [`MAX_SENTENCE`] at a comma or space. Sentences without a letter or digit are dropped.
pub fn sentences(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        current.push(c);
        let ends = matches!(c, '.' | '!' | '?' | '…');
        if ends && chars.peek().is_none_or(|next| next.is_whitespace()) {
            found.push(std::mem::take(&mut current));
        }
    }
    found.push(current);
    let mut out = Vec::new();
    for sentence in found {
        let mut rest = sentence.trim();
        while rest.chars().count() > MAX_SENTENCE {
            let limit = rest
                .char_indices()
                .nth(MAX_SENTENCE)
                .map_or(rest.len(), |(at, _)| at);
            let head = &rest[..limit];
            let cut = head
                .rfind(", ")
                .map(|at| at + 1)
                .or_else(|| head.rfind(' '))
                .filter(|at| *at > 0)
                .unwrap_or(limit);
            out.push(rest[..cut].trim().to_owned());
            rest = rest[cut..].trim();
        }
        out.push(rest.to_owned());
    }
    out.retain(|s| s.chars().any(char::is_alphanumeric));
    out
}

/// Everything a voice is given for `text`, sentence by sentence.
pub fn prepare(text: &str) -> Vec<String> {
    sentences(&normalize(&sanitize(text)))
}

/// What Pocket reads, the way the `pocket_tts_turkish` frontend prepares it: no apostrophes, a
/// lowercase start behind a comma that steadies its first word.
pub fn for_pocket(sentence: &str) -> String {
    let plain: String = sentence
        .chars()
        .filter(|c| !matches!(c, '\'' | '’'))
        .collect();
    let mut rest = plain.chars();
    let first = rest
        .next()
        .map(|c| tr_lower(&c.to_string()))
        .unwrap_or_default();
    format!(", {first}{}", rest.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_as_tr_norm_reads_them() {
        assert_eq!(num(1240), "bin iki yüz kırk");
        assert_eq!(num(2026), "iki bin yirmi altı");
        assert_eq!(num(100), "yüz");
        assert_eq!(num(1_000_000), "bir milyon");
        assert_eq!(num(5070), "beş bin yetmiş");
        assert_eq!(num(19), "on dokuz");
        assert_eq!(num(0), "sıfır");
        assert_eq!(tr_lower("IĞDIR İZMİR"), "ığdır izmir");
        assert_eq!(
            digits("1234567890123"),
            "bir iki üç dört beş altı yedi sekiz dokuz sıfır bir iki üç"
        );
    }

    #[test]
    fn normalize_matches_the_python_reference() {
        assert_eq!(normalize("Nyx'e"), "Niks'e");
        assert_eq!(normalize("Nyx'in"), "Niks'in");
        assert_eq!(normalize("ben Nyx;"), "ben Niks;");
        assert_eq!(normalize("x %98,5"), "x yüzde doksan sekiz virgül beş");
        assert_eq!(normalize("%100"), "Yüzde yüz");
        assert_eq!(
            normalize("19.12.2026"),
            "On dokuz Aralık iki bin yirmi altı"
        );
        assert_eq!(
            normalize("1.240 ms altında"),
            "Bin iki yüz kırk milisaniye altında"
        );
        assert_eq!(normalize("saat 14:30'da"), "saat on dört otuzda");
        assert_eq!(
            normalize("sabah 9'da, 1.250'yi"),
            "sabah dokuzda, bin iki yüz elliyi"
        );
        assert_eq!(normalize("3,05"), "Üç virgül sıfır beş");
        assert_eq!(normalize("Rustacean"), "Rustacean");
        assert_eq!(normalize("Prof. Dr. Ali"), "Profesör Doktor Ali");
        assert_eq!(normalize("saat 9:00"), "saat dokuz");
        assert_eq!(normalize("mp3 çal"), "mp3 çal");
        assert_eq!(normalize("ışık %40"), "ışık yüzde kırk");
    }

    #[test]
    fn sanitize_strips_markup_links_and_caps_length() {
        assert_eq!(
            sanitize("**Tamam**, <b>açtım</b> «lutheus.fun»\n https://lutheus.fun bak `x`"),
            "Tamam, açtım lutheus.fun bak x"
        );
        assert_eq!(sanitize("  \u{7}  "), "");
        assert_eq!(
            sanitize("Sıcaklık < 20 derece, nem > 40. <br/>Bitti <a href=\"x\">link</a>"),
            "Sıcaklık 20 derece, nem 40. Bitti link"
        );
        assert_eq!(sanitize("a <b yarım"), "a b yarım");
        let long = "kelime ".repeat(200);
        let cut = sanitize(&long);
        assert!(cut.chars().count() <= MAX_CHARS);
        assert!(cut.ends_with("kelime"));
    }

    #[test]
    fn sentences_split_and_stay_short() {
        assert_eq!(
            sentences("Tamamdır, ışıkları kıstım. Başka bir şey ister misin? lutheus.fun açık"),
            [
                "Tamamdır, ışıkları kıstım.",
                "Başka bir şey ister misin?",
                "lutheus.fun açık"
            ]
        );
        assert!(sentences(" … !").is_empty());
        let long = format!("{}, {}", "a".repeat(150), "b ".repeat(100));
        let parts = sentences(&long);
        assert!(parts.len() > 1);
        assert!(parts.iter().all(|p| p.chars().count() <= MAX_SENTENCE));
        assert!(parts[0].ends_with(','));
        let no_space = "x".repeat(500);
        assert!(
            sentences(&no_space)
                .iter()
                .all(|p| p.chars().count() <= MAX_SENTENCE)
        );
    }

    #[test]
    fn pocket_input_matches_its_frontend() {
        assert_eq!(
            for_pocket("Niks'in yerel arayüzü."),
            ", niksin yerel arayüzü."
        );
        assert_eq!(for_pocket("Işık açık."), ", ışık açık.");
        assert_eq!(
            prepare("Tamamdır, ışıkları %40'a kıstım."),
            ["Tamamdır, ışıkları yüzde kırka kıstım."]
        );
    }
}
