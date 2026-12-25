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
/// Units written on their number, as in "5km"; those of [`WORDS`] count too.
const UNITS: [(&str, &str); 22] = [
    ("KB", "kilobayt"),
    ("kB", "kilobayt"),
    ("TB", "terabayt"),
    ("km", "kilometre"),
    ("m", "metre"),
    ("cm", "santimetre"),
    ("mm", "milimetre"),
    ("kg", "kilogram"),
    ("g", "gram"),
    ("gr", "gram"),
    ("mg", "miligram"),
    ("lt", "litre"),
    ("L", "litre"),
    ("ml", "mililitre"),
    ("dk", "dakika"),
    ("sn", "saniye"),
    ("TL", "lira"),
    ("W", "vat"),
    ("kW", "kilovat"),
    ("Hz", "hertz"),
    ("MHz", "megahertz"),
    ("GHz", "gigahertz"),
];
/// Endings a number takes, with every a, ı and their like as in [`flat`].
const ENDINGS: [&str; 27] = [
    "a", "ya", "i", "yi", "si", "da", "ta", "dan", "tan", "in", "nin", "la", "yla", "li", "lik",
    "ligi", "likta", "ar", "sar", "inci", "nci", "sini", "sina", "sinin", "sinda", "sindan", "dir",
];
/// Names that follow an ordinal, so "2. Dünya Savaşı" is neither two sentences nor a list.
const NUMBERED: [&str; 33] = [
    "Dünya",
    "Balkan",
    "Haçlı",
    "Körfez",
    "İnönü",
    "Viyana",
    "Kosova",
    "Meşrutiyet",
    "Cumhuriyet",
    "Lig",
    "Ordu",
    "Kolordu",
    "Cadde",
    "Sokak",
    "Levent",
    "Murat",
    "Mehmet",
    "Mehmed",
    "Mustafa",
    "Mahmut",
    "Mahmud",
    "Osman",
    "Ahmet",
    "Ahmed",
    "Selim",
    "Süleyman",
    "Bayezid",
    "Beyazıt",
    "Abdülhamid",
    "Abdülhamit",
    "Abdülmecid",
    "Abdülmecit",
    "Kılıçarslan",
];
/// Words before a time of day, which tell "saat 9.30" from the decimal "9.30".
const TIMES: [&str; 8] = [
    "saat", "saati", "saatler", "sabah", "öğle", "öğlen", "akşam", "gece",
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

/// A number that counts nothing, such as "0532", is read digit by digit.
fn one_by_one(text: &str) -> String {
    text.bytes()
        .map(|b| num(u64::from(b.saturating_sub(b'0'))))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The words of a number as its ordinal: "on beş" is "on beşinci".
fn ordinal(words: &str) -> String {
    let (before, last) = match words.rfind(' ') {
        Some(space) => words.split_at(space + 1),
        None => ("", words),
    };
    let ending = match last {
        "iki" | "yedi" | "yirmi" | "elli" => "nci",
        "altı" => "ncı",
        "bir" | "beş" | "sekiz" | "yetmiş" | "seksen" | "bin" => "inci",
        "üç" | "yüz" => "üncü",
        "dört" => return format!("{before}dördüncü"),
        "dokuz" | "on" | "otuz" | "milyon" => "uncu",
        _ => "ıncı",
    };
    format!("{words}{ending}")
}

/// Lower-case letters without what vowel harmony changes, so one entry stands for all forms.
fn flat(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'ı' | 'u' | 'ü' => 'i',
            'e' => 'a',
            'ğ' => 'g',
            _ => c,
        })
        .collect()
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

/// Where the letters and digits from `at` on end.
fn word_end(chars: &[char], at: usize) -> usize {
    at + chars[at.min(chars.len())..]
        .iter()
        .take_while(|c| is_word(**c))
        .count()
}

/// Whether the number at `at`, as in "14.30", stands where a time of day does: after a word such
/// as "saat", or with the ending of one at `end`.
fn is_time(chars: &[char], at: usize, end: usize) -> bool {
    if matches!(chars.get(end), Some('\'' | '’')) {
        let ending = flat(&text_of(chars, end + 1, word_end(chars, end + 1)));
        if matches!(ending.as_str(), "a" | "ya" | "da" | "ta" | "dan" | "tan") {
            return true;
        }
    }
    // The start of a range such as "14.30-16.00" speaks for its end.
    let token = chars[..at]
        .iter()
        .rposition(|c| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '–')))
        .map_or(0, |i| i + 1);
    let before: String = chars[..token].iter().collect();
    let word = before.trim_end().rsplit(' ').next().unwrap_or_default();
    TIMES.contains(&tr_lower(word).as_str())
}

/// The hour and minute at `at`, written with `mark` between them, and where they end.
fn clock(chars: &[char], at: usize, mark: char) -> Option<(String, usize)> {
    let first = run_of(chars, at);
    if !(1..=2).contains(&first)
        || chars.get(at + first) != Some(&mark)
        || run_of(chars, at + first + 1) != 2
    {
        return None;
    }
    let end = at + first + 3;
    let hour = text_of(chars, at, at + first).parse::<u64>().ok()?;
    let minute = text_of(chars, end - 2, end).parse::<u64>().ok()?;
    (hour < 24 && minute < 60).then(|| {
        let words = if minute == 0 {
            num(hour)
        } else {
            format!("{} {}", num(hour), num(minute))
        };
        (words, end)
    })
}

/// The groups of digits with a dot between each two from `at` on, and where they end.
fn dotted(chars: &[char], at: usize) -> (Vec<String>, usize) {
    let mut end = at + run_of(chars, at);
    let mut groups = vec![text_of(chars, at, end)];
    while chars.get(end) == Some(&'.') && run_of(chars, end + 1) > 0 {
        let next = end + 1 + run_of(chars, end + 1);
        groups.push(text_of(chars, end + 1, next));
        end = next;
    }
    (groups, end)
}

/// A number token at `at`: its words, where it ends and whether it is a plain whole number, which
/// alone can be an ordinal.
fn number(chars: &[char], at: usize) -> (String, usize, bool) {
    let (groups, mut end) = dotted(chars, at);
    // 19.12.2026
    if let [day, month, year] = groups.as_slice()
        && day.len() <= 2
        && month.len() <= 2
        && year.len() == 4
        && let (Ok(day @ 1..=31), Ok(month @ 1..=12)) = (day.parse(), month.parse::<usize>())
    {
        let words = format!("{} {} {}", num(day), MONTHS[month - 1], digits(year));
        return (words, end, false);
    }
    if let Some((words, end)) = clock(chars, at, ':') {
        return (words, end, false);
    }
    if groups.len() == 2
        && let Some((words, end)) = clock(chars, at, '.')
        && is_time(chars, at, end)
    {
        return (words, end, false);
    }
    // 1.250 and 98,5
    let first = &groups[0];
    let thousands =
        first.len() <= 3 && !first.starts_with('0') && groups[1..].iter().all(|g| g.len() == 3);
    if groups.len() > 1 && !thousands {
        // 1.75, or a version such as 1.2.3
        let words = match groups.as_slice() {
            [whole, part] => format!("{} virgül {}", digits(whole), fraction(part)),
            _ => groups
                .iter()
                .map(|g| fraction(g))
                .collect::<Vec<_>>()
                .join(" nokta "),
        };
        return (words, end, false);
    }
    if groups.len() == 1 && first.len() > 1 && first.starts_with('0') {
        return (one_by_one(first), end, false);
    }
    let words = digits(&groups.concat());
    if chars.get(end) == Some(&',') && run_of(chars, end + 1) > 0 {
        let from = end + 1;
        end = from + run_of(chars, from);
        let part = fraction(&text_of(chars, from, end));
        return (format!("{words} virgül {part}"), end, false);
    }
    (words, end, true)
}

/// What the dot at `at` after a whole number, `words`, makes of it and where reading goes on;
/// `None` when the dot ends a sentence. `opens` when the number begins one.
fn dot(chars: &[char], at: usize, words: &str, opens: bool) -> Option<(String, usize)> {
    let mut next = at + 1;
    match chars.get(next)? {
        ',' | ';' => return Some((ordinal(words), next)),
        // 3.sü, and 3.'sü
        '\'' | '’' => next += 1,
        ' ' => {
            let word = text_of(chars, next + 1, word_end(chars, next + 1));
            let small = word.starts_with(char::is_lowercase);
            return if small || NUMBERED.contains(&word.as_str()) {
                Some((ordinal(words), next))
            } else {
                // "1. Süt": a number alone is no sentence.
                (opens && !word.is_empty()).then(|| (format!("{words},"), next))
            };
        }
        _ => {}
    }
    let word = text_of(chars, next, word_end(chars, next));
    if ENDINGS.contains(&flat(&word).as_str()) {
        Some((ordinal(words), next))
    } else if word.starts_with(char::is_lowercase) || NUMBERED.contains(&word.as_str()) {
        // 3.sınıf
        Some((ordinal(words) + " ", next))
    } else {
        None
    }
}

/// What is written on a number at `at`: a unit in words, an ending as it is, anything else apart.
fn stuck(chars: &[char], at: usize) -> (String, usize) {
    let end = word_end(chars, at);
    let word = text_of(chars, at, end);
    if ENDINGS.contains(&flat(&word).as_str()) {
        return (word, end);
    }
    let unit = UNITS.iter().chain(&WORDS).find(|(short, _)| *short == word);
    (format!(" {}", unit.map_or(word.as_str(), |u| u.1)), end)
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
            let (words, mut end, whole) = number(&chars, start);
            if percent {
                out.push_str("yüzde ");
            }
            if whole && !percent && chars.get(end) == Some(&'.') {
                let opens = out
                    .trim_end()
                    .chars()
                    .last()
                    .is_none_or(|c| matches!(c, '.' | '!' | '?' | '…'));
                if let Some((words, next)) = dot(&chars, end, &words, opens) {
                    out.push_str(&words);
                    i = next;
                    continue;
                }
            }
            out.push_str(&words);
            if chars.get(end).is_some_and(|c| c.is_alphabetic()) {
                let (words, next) = stuck(&chars, end);
                out.push_str(&words);
                i = next;
                continue;
            }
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

/// The number a list's line begins with and where the line's text starts, behind any markup.
fn item(line: &str) -> Option<(u32, usize)> {
    let marks = |c: char| c.is_whitespace() || "*_#>-•".contains(c);
    let text = line.trim_start_matches(marks);
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    let digits = &text[..text.len() - rest.len()];
    let body = rest.strip_prefix(['.', ')'])?;
    let inner = body.trim_start_matches(marks);
    let apart = body[..body.len() - inner.len()].contains(char::is_whitespace);
    let number = digits.parse().ok()?;
    (digits.len() <= 2 && apart && !inner.is_empty()).then_some((number, line.len() - inner.len()))
}

/// Whether `line` closes with a mark a voice pauses at.
fn closed(line: &str) -> bool {
    line.trim_end_matches(|c: char| c.is_whitespace() || "*_`\")”’".contains(c))
        .ends_with(['.', '!', '?', '…', ':', ';', ','])
}

/// Makes a sentence of each line of a numbered list: "1. Süt" is "1, süt." Lines are lost later on.
fn listed(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let items: Vec<Option<(u32, usize)>> = lines.iter().map(|line| item(line)).collect();
    let numbers: Vec<u32> = items.iter().flatten().map(|(n, _)| *n).collect();
    let listed = |line: &str, (n, from): (u32, usize)| {
        let body = &line[from..];
        let word: String = body.chars().take_while(|c| is_word(*c)).collect();
        let run = numbers.contains(&(n + 1)) || n > 0 && numbers.contains(&(n - 1));
        // "2. Dünya Savaşı" and "3. katta" are ordinals, unless they stand in a list of short lines.
        (run && !closed(line))
            || !(word.starts_with(char::is_lowercase) || NUMBERED.contains(&word.as_str()))
    };
    let mut out = String::with_capacity(text.len() + 2 * lines.len());
    for (line, item) in lines.iter().zip(&items) {
        match item.filter(|item| listed(line, *item)) {
            Some((n, from)) => {
                if !out.trim_end().is_empty() && !closed(&out) {
                    out.push('.');
                }
                out.push_str(&format!("\n{n}, {}", small_start(&line[from..])));
                if !closed(line) {
                    out.push('.');
                }
            }
            None => {
                out.push('\n');
                out.push_str(line);
            }
        }
    }
    out
}

/// `text` going on after a comma: its first word small, unless it is a name read by [`WORDS`],
/// an abbreviation or a single letter.
fn small_start(text: &str) -> String {
    let word: String = text.chars().take_while(|c| is_word(*c)).collect();
    let mut rest = text.chars();
    let known = WORDS.iter().chain(&SHORT).any(|(short, _)| *short == word);
    match rest.next() {
        Some(first) if !known && word.chars().nth(1).is_some_and(char::is_lowercase) => {
            tr_lower(&first.to_string()) + rest.as_str()
        }
        _ => text.to_owned(),
    }
}

/// Everything a voice is given for `text`, sentence by sentence.
pub fn prepare(text: &str) -> Vec<String> {
    sentences(&normalize(&sanitize(&listed(text))))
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
    fn a_dot_after_a_number_makes_it_an_ordinal() {
        for (text, read) in [
            (
                "2. Dünya Savaşı uzun sürdü.",
                "İkinci Dünya Savaşı uzun sürdü.",
            ),
            (
                "Osmanlı 15. yüzyılda büyüdü.",
                "Osmanlı on beşinci yüzyılda büyüdü.",
            ),
            ("Toplantın 3. katta.", "Toplantın üçüncü katta."),
            ("Yarışta 3.sü oldun.", "Yarışta üçüncüsü oldun."),
            ("Yarışta 2.'si oldun.", "Yarışta ikincisi oldun."),
            ("Yarışta 1.liği aldın.", "Yarışta birinciliği aldın."),
            ("4.sınıf, 3.yıl", "Dördüncü sınıf, üçüncü yıl"),
            ("1., 2. ve 6. sıra", "Birinci, ikinci ve altıncı sıra"),
            ("2-3. sınıf", "İki-üçüncü sınıf"),
            ("Bu 1.000. gün.", "Bu bininci gün."),
            ("Bu 100. gün.", "Bu yüzüncü gün."),
        ] {
            assert_eq!(prepare(text), [read]);
        }
        // Each word a number can end with.
        for (n, read) in [
            (7, "yedinci"),
            (8, "sekizinci"),
            (9, "dokuzuncu"),
            (10, "onuncu"),
            (20, "yirminci"),
            (30, "otuzuncu"),
            (40, "kırkıncı"),
            (50, "ellinci"),
            (60, "altmışıncı"),
            (70, "yetmişinci"),
            (80, "sekseninci"),
            (90, "doksanıncı"),
            (0, "sıfırıncı"),
            (1_000_000, "bir milyonuncu"),
        ] {
            assert_eq!(ordinal(&num(n)), read);
        }
    }

    #[test]
    fn a_number_that_ends_a_sentence_still_ends_it() {
        assert_eq!(
            prepare("Saat 14. Sonra gel."),
            ["Saat on dört.", "Sonra gel."]
        );
        assert_eq!(prepare("Sonuç 42. Başka?"), ["Sonuç kırk iki.", "Başka?"]);
        assert_eq!(prepare("Sonuç: 42. Başka?"), ["Sonuç: kırk iki.", "Başka?"]);
        assert_eq!(prepare("Yıl 1990."), ["Yıl bin dokuz yüz doksan."]);
        assert_eq!(prepare("Işık %40. sonra"), ["Işık yüzde kırk.", "sonra"]);
    }

    #[test]
    fn dotted_numbers_are_times_decimals_or_thousands() {
        for (text, read) in [
            ("Saat 14.30'da", "Saat on dört otuzda"),
            ("Toplantı 14.30'da", "Toplantı on dört otuzda"),
            ("Buluşma saat 18.30.", "Buluşma saat on sekiz otuz."),
            ("saat 09.05", "saat dokuz beş"),
            ("sabah 9.30", "sabah dokuz otuz"),
            ("saat 14.30-16.00 arası", "saat on dört otuz-on altı arası"),
            ("1.75 metre", "Bir virgül yetmiş beş metre"),
            ("Boyu 1.75'e çıktı", "Boyu bir virgül yetmiş beşe çıktı"),
            ("yaklaşık 3.5 kilo", "yaklaşık üç virgül beş kilo"),
            ("yaklaşık 9.30 kilo", "yaklaşık dokuz virgül otuz kilo"),
            ("0.125", "Sıfır virgül yüz yirmi beş"),
            ("1.250.000 kişi", "Bir milyon iki yüz elli bin kişi"),
            ("1.250,50 lira", "Bin iki yüz elli virgül elli lira"),
            ("sürüm 1.0.3", "sürüm bir nokta sıfır nokta üç"),
        ] {
            assert_eq!(normalize(text), read);
        }
    }

    #[test]
    fn what_is_written_on_a_number_is_read_after_it() {
        for (text, read) in [
            ("16GB", "On altı gigabayt"),
            ("16GB'lık kart", "On altı gigabayt'lık kart"),
            ("yol 5km", "yol beş kilometre"),
            ("9da gel", "Dokuzda gel"),
            ("saat 3te", "saat üçte"),
            ("4K ekran", "Dört K ekran"),
            ("mp3 çal", "mp3 çal"),
        ] {
            assert_eq!(normalize(text), read);
        }
    }

    #[test]
    fn leading_zeros_are_not_lost() {
        assert_eq!(normalize("0532"), "Sıfır beş üç iki");
        assert_eq!(normalize("kod 007"), "kod sıfır sıfır yedi");
        assert_eq!(normalize("05.02.2026"), "Beş Şubat iki bin yirmi altı");
        assert_eq!(normalize("saat 09:00"), "saat dokuz");
        assert_eq!(normalize("0,5"), "Sıfır virgül beş");
    }

    #[test]
    fn a_numbered_list_is_read_line_by_line() {
        assert_eq!(prepare("1. Süt"), ["Bir, süt."]);
        assert_eq!(prepare("3. Ocağı kapat."), ["Üç, ocağı kapat."]);
        assert_eq!(
            prepare("Alışveriş listen:\n1. **Süt**\n2. ekmek\n3) İki yumurta\n\nHepsi bu"),
            [
                "Alışveriş listen: bir, süt.",
                "iki, ekmek.",
                "üç, iki yumurta.",
                "Hepsi bu"
            ]
        );
        assert_eq!(
            prepare("Uygulamalar\n**1. Spotify**\n2. Nyx"),
            ["Uygulamalar.", "bir, Spotifay.", "iki, Niks."]
        );
        assert_eq!(
            prepare("1. Murat\n2. Mehmet"),
            ["Bir, murat.", "iki, mehmet."]
        );
        // Lines that only begin with an ordinal are no list.
        assert_eq!(
            prepare("1. katta market var.\n2. katta kafe var."),
            ["Birinci katta market var.", "ikinci katta kafe var."]
        );
        assert_eq!(prepare("2. Dünya Savaşı"), ["İkinci Dünya Savaşı"]);
        assert_eq!(
            prepare("1. Dünya Savaşı 1914'te başladı.\n2. Dünya Savaşı 1939'da."),
            [
                "Birinci Dünya Savaşı bin dokuz yüz on dörtte başladı.",
                "ikinci Dünya Savaşı bin dokuz yüz otuz dokuzda."
            ]
        );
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
