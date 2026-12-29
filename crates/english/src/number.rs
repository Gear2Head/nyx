//! Numbers and spans of time as they are said: "twenty five", "two and a half", "1,500.50", "an
//! hour and a half". They are written the Turkish way, with a decimal comma.

use crate::tokens::Token;

const UNITS: &[&str] = &[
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
const TENS: &[&str] = &[
    "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

fn word(tokens: &[Token], at: usize) -> &str {
    tokens.get(at).map_or("", |t| t.word.as_str())
}

/// The number below twenty that `word` is.
pub fn small(word: &str) -> Option<u64> {
    UNITS.iter().position(|u| *u == word).map(|n| n as u64)
}

pub fn tens(word: &str) -> Option<u64> {
    let word = if word == "fourty" { "forty" } else { word };
    TENS.iter()
        .position(|t| *t == word)
        .map(|n| 20 + 10 * n as u64)
}

/// Up to 99 in words, and how many it took: "twenty five", "twenty-five".
fn pair(tokens: &[Token], at: usize) -> Option<(usize, u64)> {
    let first = word(tokens, at);
    if let Some((a, b)) = first.split_once('-') {
        return Some((1, tens(a)? + small(b).filter(|n| (1..10).contains(n))?));
    }
    if let Some(ten) = tens(first) {
        let one = small(word(tokens, at + 1)).filter(|n| (1..10).contains(n));
        return Some(one.map_or((1, ten), |one| (2, ten + one)));
    }
    small(first).map(|n| (1, n))
}

/// A whole number, in digits or words: "45", "a hundred and five", "two thousand".
pub fn whole(tokens: &[Token], at: usize) -> Option<(usize, u64)> {
    let first = word(tokens, at);
    if first.starts_with(|c: char| c.is_ascii_digit()) {
        return first.parse().ok().map(|n| (1, n));
    }
    let (mut total, mut part, mut end) = (0u64, None::<u64>, at);
    loop {
        let now = word(tokens, end);
        let big = match now {
            "hundred" => 100,
            "thousand" => 1_000,
            "million" => 1_000_000,
            "billion" => 1_000_000_000,
            _ => 1,
        };
        if big > 1 {
            let count = part.take()?;
            if big == 100 {
                part = Some(count.checked_mul(100)?);
            } else {
                total = total.checked_add(count.checked_mul(big)?)?;
                part = Some(0);
            }
            end += 1;
            continue;
        }
        // "a hundred", but not "a light".
        if now == "a"
            && end == at
            && ["hundred", "thousand", "million"].contains(&word(tokens, end + 1))
        {
            part = Some(1);
            end += 1;
            continue;
        }
        let and = usize::from(now == "and" && end > at);
        let grown = part.is_none_or(|p| p % 100 == 0 && (end > at));
        match pair(tokens, end + and).filter(|_| grown && (and == 0 || part.is_some())) {
            Some((len, n)) => {
                part = Some(part.unwrap_or(0) + n);
                end += and + len;
            }
            None => break,
        }
    }
    let part = part?;
    (end > at).then(|| (end - at, total + part))
}

/// Any number as Turkish writes it, and how many words it took: "2,5", "eksi 5", "1500,5".
pub fn number(tokens: &[Token], at: usize) -> Option<(usize, String)> {
    let first = word(tokens, at);
    if ["minus", "negative", "-"].contains(&first) {
        let (len, n) = number(tokens, at + 1)?;
        return (!n.starts_with("eksi")).then(|| (len + 1, format!("eksi {n}")));
    }
    if let Some(n) = first.strip_prefix('-').and_then(digits) {
        return Some((1, format!("eksi {n}")));
    }
    let (mut len, mut n) = if let Some(n) = digits(first) {
        (1, n)
    } else if first == "half" && word(tokens, at + 1) == "a" && word(tokens, at + 2) == "million" {
        return Some((3, "500000".to_owned()));
    } else {
        let (len, n) = whole(tokens, at)?;
        (len, n.to_string())
    };
    // "1.5 million"
    let big = match word(tokens, at + len) {
        "thousand" => " bin",
        "million" => " milyon",
        "billion" => " milyar",
        _ => "",
    };
    if !big.is_empty() {
        return Some((len + 1, format!("{n}{big}")));
    }
    if word(tokens, at + len) == "point" {
        let mut part = String::new();
        while let Some(d) = small(word(tokens, at + len + 1 + part.len())).filter(|d| *d < 10) {
            part.push_str(&d.to_string());
        }
        let digit = word(tokens, at + len + 1);
        if part.is_empty() && !digit.is_empty() && digit.bytes().all(|b| b.is_ascii_digit()) {
            return Some((len + 2, format!("{n},{digit}")));
        }
        if !part.is_empty() {
            return Some((len + 1 + part.len(), format!("{n},{part}")));
        }
    }
    if [
        word(tokens, at + len),
        word(tokens, at + len + 1),
        word(tokens, at + len + 2),
    ] == ["and", "a", "half"]
        && !n.contains(',')
    {
        len += 3;
        n.push_str(",5");
    }
    Some((len, n))
}

/// "1,500.50" as "1500,50"; `None` for a clock time and what is no number.
fn digits(word: &str) -> Option<String> {
    if !word.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let (whole, part) = word
        .split_once('.')
        .map_or((word, None), |(w, p)| (w, Some(p)));
    let mut groups = whole.split(',');
    let first = groups.next().unwrap_or_default();
    let grouped = first.len() <= 3;
    let mut out = first.to_owned();
    for group in groups {
        if !grouped || group.len() != 3 {
            return None;
        }
        out.push_str(group);
    }
    if let Some(part) = part {
        out.push(',');
        out.push_str(part);
    }
    let fine = |c: char| c.is_ascii_digit() || c == ',';
    (out.chars().all(fine) && out.matches(',').count() <= 1 && !out.ends_with(',')).then_some(out)
}

/// The Turkish unit of time that `word` is.
fn time_unit(word: &str) -> Option<&'static str> {
    Some(match word {
        "second" | "seconds" | "sec" | "secs" => "saniye",
        "minute" | "minutes" | "min" | "mins" => "dakika",
        "hour" | "hours" | "hr" | "hrs" => "saat",
        _ => return None,
    })
}

/// A span of time as the timers read it: "1 saat 30 dakika".
pub fn span(tokens: &[Token], at: usize) -> Option<(usize, String)> {
    let is = |from: usize, words: &[&str]| {
        words
            .iter()
            .enumerate()
            .all(|(n, w)| word(tokens, from + n) == *w)
    };
    for (said, meant) in [
        (&["half", "an", "hour"][..], "30 dakika"),
        (&["half", "a", "minute"], "30 saniye"),
        (&["half", "hour"], "30 dakika"),
        (&["an", "hour", "and", "a", "half"], "1 saat 30 dakika"),
        (&["a", "minute", "and", "a", "half"], "1 dakika 30 saniye"),
        (&["a", "quarter", "of", "an", "hour"], "15 dakika"),
        (&["quarter", "of", "an", "hour"], "15 dakika"),
        (&["three", "quarters", "of", "an", "hour"], "45 dakika"),
    ] {
        if is(at, said) {
            return Some((said.len(), meant.to_owned()));
        }
    }
    let mut parts: Vec<String> = Vec::new();
    let mut end = at;
    while parts.len() < 3 {
        let and = usize::from(!parts.is_empty() && word(tokens, end) == "and");
        let from = end + and;
        let one = ["a", "an"].contains(&word(tokens, from))
            && time_unit(word(tokens, from + 1)).is_some();
        let (len, n) = if one {
            (1, "1".to_owned())
        } else {
            match number(tokens, from) {
                Some(found) => found,
                None => break,
            }
        };
        let Some(unit) = time_unit(word(tokens, from + len)) else {
            break;
        };
        let name = |part: &String| part.ends_with(unit);
        if n.starts_with("eksi") || parts.iter().any(name) {
            break;
        }
        // "One and a half hours", "1.5 hours"
        match (n.strip_suffix(",5"), unit) {
            (Some(n), "saat") => parts.push(format!("{n} saat 30 dakika")),
            (Some(n), "dakika") => parts.push(format!("{n} dakika 30 saniye")),
            _ if n.contains(',') => break,
            _ => parts.push(format!("{n} {unit}")),
        }
        end = from + len + 1;
        // "Two hours and a half"
        if unit == "saat" && is(end, &["and", "a", "half"]) {
            parts.push("30 dakika".to_owned());
            end += 3;
            break;
        }
    }
    (end > at).then(|| (end - at, parts.join(" ")))
}

/// Days, weeks, months and years: "3 gün", "1 hafta".
pub fn days(tokens: &[Token], at: usize) -> Option<(usize, String)> {
    let (len, n) = match word(tokens, at) {
        "a" | "an" => (1, 1),
        _ => whole(tokens, at)?,
    };
    let unit = match word(tokens, at + len) {
        "day" | "days" => "gün",
        "week" | "weeks" => "hafta",
        "month" | "months" => "ay",
        "year" | "years" => "yıl",
        _ => return None,
    };
    Some((len + 1, format!("{n} {unit}")))
}

/// How bright or loud, in percent, 0 to 100: "40", "forty percent", "half", "the maximum".
pub fn level(tokens: &[Token], at: usize) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    if let Some((len, n)) = whole(tokens, at).filter(|(_, n)| *n <= 100) {
        if word(tokens, at + len) == "percent" {
            out.push((len + 1, n.to_string()));
        }
        // A number alone may still turn out to be another's: the pattern decides.
        out.push((len, n.to_string()));
        return out;
    }
    let the = usize::from(["the", "its", "a"].contains(&word(tokens, at)));
    let n = match word(tokens, at + the) {
        "half" | "halfway" => 50,
        "max" | "maximum" | "full" | "highest" => 100,
        "quarter" => 25,
        _ => return out,
    };
    let more = ["brightness", "volume", "power", "level"].contains(&word(tokens, at + the + 1));
    if more {
        out.push((the + 2, n.to_string()));
    }
    out.push((the + 1, n.to_string()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::tokens;

    fn read(f: impl Fn(&[Token], usize) -> Option<(usize, String)>, text: &str) -> String {
        let said = tokens(text).unwrap();
        match f(&said, 0) {
            Some((len, n)) if len == said.len() => n,
            _ => "none".to_owned(),
        }
    }

    #[test]
    fn numbers_are_read_in_digits_and_words() {
        for (text, n) in [
            ("5", "5"),
            ("twenty five", "25"),
            ("twenty-five", "25"),
            ("a hundred and five", "105"),
            ("one hundred twenty", "120"),
            ("two thousand twenty six", "2026"),
            ("a thousand", "1000"),
            ("three million two hundred thousand", "3200000"),
            ("two and a half", "2,5"),
            ("three point one four", "3,14"),
            ("3 point 14", "3,14"),
            ("1,500.50", "1500,50"),
            ("1.5 million", "1,5 milyon"),
            ("minus five", "eksi 5"),
            ("-5", "eksi 5"),
            ("half a million", "500000"),
            ("ten five", "none"),
            ("twenty thirty", "none"),
            ("1,50", "none"),
            ("5:30", "none"),
            ("a light", "none"),
            ("hundred", "none"),
        ] {
            assert_eq!(read(number, text), n, "{text}");
        }
    }

    #[test]
    fn spans_are_read_as_the_timers_write_them() {
        for (text, n) in [
            ("10 minutes", "10 dakika"),
            ("half an hour", "30 dakika"),
            ("an hour", "1 saat"),
            ("an hour and a half", "1 saat 30 dakika"),
            ("one and a half hours", "1 saat 30 dakika"),
            ("two hours and a half", "2 saat 30 dakika"),
            ("2 hours and 15 minutes", "2 saat 15 dakika"),
            ("1 hour 5 minutes 10 seconds", "1 saat 5 dakika 10 saniye"),
            ("ninety seconds", "90 saniye"),
            ("5 minutes 5 minutes", "none"),
            ("5", "none"),
            ("minutes", "none"),
        ] {
            assert_eq!(read(span, text), n, "{text}");
        }
        assert_eq!(read(days, "3 days"), "3 gün");
        assert_eq!(read(days, "a week"), "1 hafta");
    }

    #[test]
    fn a_level_is_at_most_a_hundred() {
        let one = |text: &str| read(|t, at| level(t, at).into_iter().next(), text);
        for (text, n) in [
            ("40", "40"),
            ("forty percent", "40"),
            ("half", "50"),
            ("half brightness", "50"),
            ("the maximum", "100"),
            ("a hundred percent", "100"),
            ("120", "none"),
            ("a hundred and one", "none"),
        ] {
            assert_eq!(one(text), n, "{text}");
        }
    }
}
