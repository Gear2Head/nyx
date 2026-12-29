//! What a voice reads in English: numbers, times and units spelled out, cut into sentences.

use crate::text::{sanitize, sentences};

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
/// Above this many digits a number is read digit by digit.
const MAX_DIGITS: usize = 12;
/// Abbreviations whose dot ends no sentence.
const SHORT: [(&str, &str); 7] = [
    ("Dr.", "Doctor"),
    ("Mr.", "Mister"),
    ("Mrs.", "Missis"),
    ("Prof.", "Professor"),
    ("e.g.", "for example"),
    ("i.e.", "that is"),
    ("etc.", "and so on"),
];
/// What stands behind a number, apart or stuck to it, for one and for many.
const UNITS: [(&str, &str, &str); 20] = [
    ("%", "percent", "percent"),
    ("°C", "degree Celsius", "degrees Celsius"),
    ("°", "degree", "degrees"),
    ("km", "kilometer", "kilometers"),
    ("m", "meter", "meters"),
    ("cm", "centimeter", "centimeters"),
    ("mm", "millimeter", "millimeters"),
    ("kg", "kilogram", "kilograms"),
    ("g", "gram", "grams"),
    ("KB", "kilobyte", "kilobytes"),
    ("MB", "megabyte", "megabytes"),
    ("GB", "gigabyte", "gigabytes"),
    ("TB", "terabyte", "terabytes"),
    ("min", "minute", "minutes"),
    ("h", "hour", "hours"),
    ("ms", "millisecond", "milliseconds"),
    ("Hz", "hertz", "hertz"),
    ("GHz", "gigahertz", "gigahertz"),
    ("km/h", "kilometer an hour", "kilometers an hour"),
    ("TL", "lira", "lira"),
];

/// A number in words.
pub fn num(n: u64) -> String {
    for (value, name) in [
        (1_000_000_000, "billion"),
        (1_000_000, "million"),
        (1000, "thousand"),
        (100, "hundred"),
    ] {
        if n >= value {
            let (head, rest) = (num(n / value), n % value);
            return if rest == 0 {
                format!("{head} {name}")
            } else {
                format!("{head} {name} {}", num(rest))
            };
        }
    }
    let n = n as usize;
    match ONES.get(n) {
        Some(word) => (*word).to_owned(),
        None if n.is_multiple_of(10) => TENS[n / 10].to_owned(),
        None => format!("{}-{}", TENS[n / 10], ONES[n % 10]),
    }
}

fn one_by_one(digits: &str) -> String {
    let words: Vec<_> = digits
        .bytes()
        .map(|b| ONES[usize::from(b.saturating_sub(b'0')).min(9)])
        .collect();
    words.join(" ")
}

fn whole(digits: &str) -> String {
    match digits.parse() {
        Ok(n) if digits.len() <= MAX_DIGITS && (digits == "0" || !digits.starts_with('0')) => {
            num(n)
        }
        _ => one_by_one(digits),
    }
}

/// A year in pairs: "nineteen ninety-nine", but "two thousand five".
fn year(n: u64) -> Option<String> {
    let (first, last) = (n / 100, n % 100);
    match n {
        1100..=1999 | 2010..=2099 if last == 0 => Some(format!("{} hundred", num(first))),
        1100..=1999 | 2010..=2099 if last < 10 => Some(format!("{} oh {}", num(first), num(last))),
        1100..=1999 | 2010..=2099 => Some(format!("{} {}", num(first), num(last))),
        _ => None,
    }
}

fn ordinal(n: u64) -> String {
    let words = num(n);
    let at = words.rfind([' ', '-']).map_or(0, |at| at + 1);
    let (before, last) = words.split_at(at);
    let last = match last {
        "one" => "first".to_owned(),
        "two" => "second".to_owned(),
        "three" => "third".to_owned(),
        "five" => "fifth".to_owned(),
        "eight" => "eighth".to_owned(),
        "nine" => "ninth".to_owned(),
        "twelve" => "twelfth".to_owned(),
        _ => match last.strip_suffix('y') {
            Some(stem) => format!("{stem}ieth"),
            None => format!("{last}th"),
        },
    };
    format!("{before}{last}")
}

fn unit(text: &str, one: bool) -> Option<&'static str> {
    let (_, single, many) = UNITS.iter().find(|(short, ..)| *short == text)?;
    Some(if one { single } else { many })
}

/// The number `text` as it is read, and whether it is one: "14:30", "3.5", "1,240", "2nd", "1999".
fn number(text: &str, before: &str) -> Option<(String, bool)> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if let Some((hour, minute)) = text.split_once(':') {
        if !(digits(hour) && digits(minute) && hour.len() <= 2 && minute.len() == 2) {
            return None;
        }
        let (hour, minute) = (hour.parse::<u64>().ok()?, minute.parse::<u64>().ok()?);
        return Some((
            match minute {
                0 => format!("{} o'clock", num(hour)),
                1..=9 => format!("{} oh {}", num(hour), num(minute)),
                _ => format!("{} {}", num(hour), num(minute)),
            },
            false,
        ));
    }
    for ending in ["st", "nd", "rd", "th"] {
        if let Some(n) = text.strip_suffix(ending).filter(|n| digits(n)) {
            return Some((ordinal(n.parse().ok().filter(|n| *n < 1_000_000)?), false));
        }
    }
    // "1,240" is 1240.
    let joined = |text: &str| {
        let mut groups = text.split(',');
        let first = groups.next().is_some_and(|g| digits(g) && g.len() <= 3);
        let grouped = first && groups.all(|g| g.len() == 3 && digits(g));
        (digits(text) || grouped).then(|| text.replace(',', ""))
    };
    if let Some((n, fraction)) = text.split_once('.') {
        let n = joined(n).filter(|_| digits(fraction))?;
        return Some((
            format!("{} point {}", whole(&n), one_by_one(fraction)),
            false,
        ));
    }
    if text.contains(',') {
        return Some((whole(&joined(text)?), false));
    }
    if !digits(text) {
        return None;
    }
    // "In 1999" and "December 1999" are years, "1999 files" are not told apart.
    const YEARLY: [&str; 18] = [
        "in",
        "since",
        "of",
        "until",
        "from",
        "by",
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    if text.len() == 4
        && YEARLY.contains(&before.trim_matches(',').to_lowercase().as_str())
        && let Some(year) = text.parse().ok().and_then(year)
    {
        return Some((year, false));
    }
    Some((whole(text), text == "1"))
}

/// One word of a sentence as it is read; `next` may be its unit, which `true` says is taken.
fn word(text: &str, before: &str, next: Option<&str>) -> (String, bool) {
    if let Some((_, full)) = SHORT.iter().find(|(short, _)| *short == text) {
        return ((*full).to_owned(), false);
    }
    let start = text.find(|c: char| c.is_ascii_digit());
    let Some(start) = start.filter(|at| text[..*at].chars().all(|c| "(-+$€£'".contains(c)))
    else {
        return (text.to_owned(), false);
    };
    let (lead, rest) = text.split_at(start);
    let core = rest.trim_end_matches(['.', ',', '!', '?', ';', ':', ')', '\'']);
    let tail = &rest[core.len()..];
    let end = core
        .rfind(|c: char| c.is_ascii_digit())
        .map_or(0, |at| at + 1);
    let (digits, stuck) = core.split_at(end);
    let sign = if lead.contains('-') { "minus " } else { "" };
    let sign = format!("{}{sign}", if lead.contains('(') { "(" } else { "" });
    let coin = ["$", "€", "£"].iter().position(|coin| lead.contains(coin));
    let coin = |one: bool| {
        coin.map(|at| {
            [
                ["dollar", "dollars"],
                ["euro", "euros"],
                ["pound", "pounds"],
            ][at][usize::from(!one)]
        })
    };
    // "2nd" is a number as a whole, "5km" one and its unit.
    if let Some((words, one)) = number(core, before) {
        let bare = |next: &str| {
            next.trim_end_matches(['.', ',', '!', '?', ';', ':', ')'])
                .to_owned()
        };
        if let Some(coin) = coin(one) {
            return (format!("{sign}{words} {coin}{tail}"), false);
        }
        if tail.is_empty()
            && let Some(next) = next
            && let Some(unit) = unit(&bare(next), one)
        {
            let tail = &next[bare(next).len()..];
            return (format!("{sign}{words} {unit}{tail}"), true);
        }
        return (format!("{sign}{words}{tail}"), false);
    }
    // "$5m" is money, not meters.
    if let Some(coin) = coin(false) {
        let many = match stuck {
            "k" | "K" => "thousand",
            "m" | "M" => "million",
            "b" | "B" | "bn" => "billion",
            _ => return (text.to_owned(), false),
        };
        return match number(digits, before) {
            Some((words, _)) => (format!("{sign}{words} {many} {coin}{tail}"), false),
            None => (text.to_owned(), false),
        };
    }
    match (number(digits, before), unit(stuck, digits == "1")) {
        (Some((words, _)), Some(unit)) => (format!("{sign}{words} {unit}{tail}"), false),
        _ => (text.to_owned(), false),
    }
}

/// `text` with everything a voice would stumble on spelled out.
pub fn normalize(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let mut at = 0;
    while at < words.len() {
        let before = at.checked_sub(1).map_or("", |at| words[at]);
        let (said, took) = word(words[at], before, words.get(at + 1).copied());
        out.push(said);
        at += 1 + usize::from(took);
    }
    out.join(" ")
}

/// The sentences to say of `text`, at most as much as [`crate::text::prepare`] gives.
pub fn prepare(text: &str) -> Vec<String> {
    sentences(&normalize(&sanitize(text)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_in_english() {
        for (n, words) in [
            (0, "zero"),
            (13, "thirteen"),
            (42, "forty-two"),
            (100, "one hundred"),
            (1240, "one thousand two hundred forty"),
            (2_000_005, "two million five"),
        ] {
            assert_eq!(num(n), words);
        }
        for (n, words) in [
            (1, "first"),
            (12, "twelfth"),
            (20, "twentieth"),
            (23, "twenty-third"),
        ] {
            assert_eq!(ordinal(n), words);
        }
    }

    #[test]
    fn what_a_voice_stumbles_on_is_spelled_out() {
        for (text, said) in [
            ("It is 14:30.", "It is fourteen thirty."),
            ("At 9:05, or 10:00?", "At nine oh five, or ten o'clock?"),
            ("The volume is 30%.", "The volume is thirty percent."),
            (
                "It is -3 °C, 1 km away.",
                "It is minus three degrees Celsius, one kilometer away.",
            ),
            (
                "Run 5km in 25 min.",
                "Run five kilometers in twenty-five minutes.",
            ),
            ("It ended in 1945.", "It ended in nineteen forty-five."),
            ("Since 2005", "Since two thousand five"),
            ("Pi is 3.14, about.", "Pi is three point one four, about."),
            (
                "It costs $5 or 1,240 TL.",
                "It costs five dollars or one thousand two hundred forty lira.",
            ),
            ("The 2nd one (3)", "The second one (three)"),
            (
                "It is 1,234.5 or 1234.5.",
                "It is one thousand two hundred thirty-four point five or one thousand two \
                 hundred thirty-four point five.",
            ),
            (
                "The price is $5m for 5m.",
                "The price is five million dollars for five meters.",
            ),
            ("Call 0532", "Call zero five three two"),
            (
                "Dr. Brown uses an i7 and v2.",
                "Doctor Brown uses an i7 and v2.",
            ),
            ("I'm 1 of 7b", "I'm one of 7b"),
        ] {
            assert_eq!(normalize(text), said);
        }
        assert_eq!(
            prepare("**Hello!** See https://a.b/c now. Dr. Brown is in."),
            ["Hello!", "See now.", "Doctor Brown is in."]
        );
        assert!(prepare("...").is_empty());
    }
}
