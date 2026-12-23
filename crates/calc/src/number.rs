//! Turkish numbers, read from words and digits and written back.

use crate::words::{Case, Token, cuts};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    /// "sıfır" to "dokuz" and "on" to "doksan".
    Small(u16),
    Hundred,
    /// "bin", "milyon" …
    Scale(f64),
    /// "buçuk", after a number.
    AndHalf,
    Half,
    Quarter,
    Point,
}

const PARTS: &[(&str, Part)] = &[
    ("sifir", Part::Small(0)),
    ("bir", Part::Small(1)),
    ("iki", Part::Small(2)),
    ("uc", Part::Small(3)),
    ("dort", Part::Small(4)),
    ("dord", Part::Small(4)),
    ("bes", Part::Small(5)),
    ("alti", Part::Small(6)),
    ("yedi", Part::Small(7)),
    ("sekiz", Part::Small(8)),
    ("dokuz", Part::Small(9)),
    ("on", Part::Small(10)),
    ("yirmi", Part::Small(20)),
    ("otuz", Part::Small(30)),
    ("kirk", Part::Small(40)),
    ("elli", Part::Small(50)),
    ("altmis", Part::Small(60)),
    ("yetmis", Part::Small(70)),
    ("seksen", Part::Small(80)),
    ("doksan", Part::Small(90)),
    ("yuz", Part::Hundred),
    ("bin", Part::Scale(1e3)),
    ("milyon", Part::Scale(1e6)),
    ("milyar", Part::Scale(1e9)),
    ("trilyon", Part::Scale(1e12)),
    ("bucuk", Part::AndHalf),
    ("bucug", Part::AndHalf),
    ("yarim", Part::Half),
    ("ceyrek", Part::Quarter),
    ("ceyreg", Part::Quarter),
    ("virgul", Part::Point),
];

/// Also "his", "her" and "somebody": numbers only behind another number word.
const PRONOUNS: [&str; 6] = ["onu", "onun", "ona", "ondan", "onla", "biri"];

/// The number word `word` is, whole or in a case.
pub fn part(word: &str) -> Option<(Part, Case)> {
    let find = |word: &str| PARTS.iter().find(|(w, _)| *w == word).map(|(_, p)| *p);
    match find(word) {
        Some(part) => Some((part, Case::None)),
        None => cuts(word).find_map(|(base, case)| Some((find(base)?, case))),
    }
}

pub fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// The number `tokens` begin with, its case and how many of them it takes.
pub fn number(tokens: &[Token]) -> Option<(f64, Case, usize)> {
    if let [Token::Named(part, case), ..] = tokens
        && *case != Case::None
        && let Some((word, _)) = PARTS.iter().find(|(_, p)| p == part)
        && PRONOUNS
            .iter()
            .any(|p| cuts(p).any(|(base, c)| base == *word && c == *case))
    {
        return None;
    }
    let (mut total, mut limit, mut at) = (0.0, f64::INFINITY, 0);
    let mut last = Case::None;
    while last == Case::None {
        let (mut value, mut case, mut taken) = match (chunk(&tokens[at..]), tokens.get(at)) {
            (Some(chunk), _) => chunk,
            // "bin", but "bir milyon"
            (None, Some(Token::Named(Part::Scale(1e3), _))) => (1.0, Case::None, 0),
            _ => break,
        };
        let mut scaled = false;
        if case == Case::None
            && let Some(Token::Named(Part::Scale(scale), c)) = tokens.get(at + taken)
        {
            if *scale >= limit {
                return None;
            }
            (value, limit, case, scaled) = (value * scale, *scale, *c, true);
            taken += 1;
        } else if value >= limit {
            return None;
        }
        total += value;
        at += taken;
        last = case;
        if !scaled {
            break;
        }
    }
    (at > 0).then_some((total, last, at))
}

/// A number without "bin" and above: "yüz yirmi beş", "250", "iki buçuk", "3 virgül 14".
fn chunk(tokens: &[Token]) -> Option<(f64, Case, usize)> {
    let (value, case, taken) = match tokens.first()? {
        Token::Digits(digits, case) => (digits.parse().ok()?, *case, 1),
        Token::Named(Part::Half, case) => return Some((0.5, *case, 1)),
        Token::Named(Part::Quarter, case) => return Some((0.25, *case, 1)),
        _ => small(tokens)?,
    };
    if case != Case::None {
        return Some((value, case, taken));
    }
    match tokens.get(taken) {
        Some(Token::Named(Part::AndHalf, case)) => Some((value + 0.5, *case, taken + 1)),
        // "üç çeyrek"
        Some(Token::Named(Part::Quarter, case)) => Some((value / 4.0, *case, taken + 1)),
        Some(Token::Named(Part::Point, Case::None)) if value.fract() == 0.0 => {
            let (part, case, more) = fraction(&tokens[taken + 1..])?;
            let value = format!("{value}.{part}").parse().ok()?;
            Some((value, case, taken + 1 + more))
        }
        _ => Some((value, case, taken)),
    }
}

/// What follows "virgül", as digits: "sıfır beş" is "05".
fn fraction(tokens: &[Token]) -> Option<(String, Case, usize)> {
    let mut part = String::new();
    let mut at = 0;
    while let Some(Token::Named(Part::Small(0), case)) = tokens.get(at) {
        part.push('0');
        at += 1;
        if *case != Case::None {
            return Some((part, *case, at));
        }
    }
    let (rest, case, taken) = match tokens.get(at) {
        Some(Token::Digits(d, case)) if digits(d) => (d.clone(), *case, 1),
        _ => match small(&tokens[at..]) {
            Some((value, case, taken)) => (value.to_string(), case, taken),
            None if at > 0 => (String::new(), Case::None, 0),
            None => return None,
        },
    };
    Some((part + &rest, case, at + taken))
}

/// Number words below a thousand.
fn small(tokens: &[Token]) -> Option<(f64, Case, usize)> {
    let (mut value, mut last, mut taken) = (0, Case::None, 0);
    // What comes next must be smaller than this.
    let mut below = 1000;
    while let (Case::None, Some(Token::Named(part, case))) = (last, tokens.get(taken)) {
        match part {
            Part::Small(0) if taken == 0 => below = 0,
            Part::Small(n @ 1..=9) if below > 1 => (value, below) = (value + n, 1),
            Part::Small(n @ 10..) if below > 10 => (value, below) = (value + n, 10),
            Part::Hundred if taken == 0 => (value, below) = (100, 100),
            Part::Hundred if taken == 1 && (2..=9).contains(&value) => {
                (value, below) = (value * 100, 100);
            }
            _ => break,
        }
        last = *case;
        taken += 1;
    }
    (taken > 0).then_some((f64::from(value), last, taken))
}

/// From here on a result is only said to be too big.
pub const TOO_BIG: f64 = 1e18;

/// Above this not every whole number has a place of its own.
pub const WHOLE: f64 = 9_007_199_254_740_992.0;

/// Too close to zero for the decimals of [`written`].
pub fn tiny(value: f64) -> bool {
    value != 0.0 && value.abs() < 5e-13
}

/// The sum or difference `value` of `a` and `b` without the noise of their last digits:
/// "100,1 eksi 100" is 0,1 and "0,1 artı 0,2 eksi 0,3" is nothing.
pub fn settled(value: f64, a: f64, b: f64) -> f64 {
    if value.fract() == 0.0 || !value.is_finite() {
        return value;
    }
    let digits = a.abs().max(b.abs()).log10().floor() as i32;
    let unit = 10f64.powi(digits - 14).max(f64::MIN_POSITIVE);
    (value / unit).round() * unit
}

/// `value`, which is below [`TOO_BIG`], as it is said, and whether it had to be rounded. At most
/// `places` decimals, but always a few digits of a small one.
pub fn written(value: f64, places: usize) -> (String, bool) {
    let size = value.abs();
    let (scale, name) = match size {
        1e15.. => (1e15, " katrilyon"),
        1e12.. => (1e12, " trilyon"),
        _ => (1.0, ""),
    };
    let scaled = size / scale;
    let close = |places: usize| {
        let ten = 10f64.powi(places as i32);
        let rounded = (scaled * ten).round() / ten;
        let off = (rounded * scale - size).abs();
        (rounded, size < WHOLE && off <= (size * 1e-14).min(0.5))
    };
    let places = if scaled > 0.0 && scaled < 1.0 {
        // Three digits after the zeros.
        ((-scaled.log10()).floor() as usize + 3).min(12)
    } else if places == 2 && scaled < 100.0 && close(3).1 {
        3
    } else {
        places
    };
    let (rounded, exact) = close(places);
    let text = format!("{rounded:.places$}");
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let part = part.trim_end_matches('0');
    let mut out = String::new();
    if value < 0.0 && rounded > 0.0 {
        // A minus sign is easily lost in speech.
        out += "eksi ";
    }
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(digit);
    }
    if !part.is_empty() {
        out.push(',');
        out += part;
    }
    (out + name, !exact)
}

/// [`written`] with "yaklaşık" before a rounded one, or one that is `rough` already.
pub fn about(value: f64, places: usize, rough: bool) -> String {
    let (text, rounded) = written(value, places);
    if rounded || rough {
        format!("yaklaşık {text}")
    } else {
        text
    }
}

/// `line` with its first letter as a sentence begins; "yaklaşık" and "eksi" need no more.
pub fn sentence(line: &str) -> String {
    let mut chars = line.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::{Item, read};

    #[test]
    fn numbers_are_read_from_words_and_digits() {
        for (text, value) in [
            ("sıfır", 0.0),
            ("on yedi", 17.0),
            ("yüz yirmi beş", 125.0),
            ("üç yüz", 300.0),
            ("bin dokuz yüz doksan dokuz", 1999.0),
            ("iki bin yirmi altı", 2026.0),
            ("beş yüz bin", 500_000.0),
            ("bir milyon iki yüz bin üç", 1_200_003.0),
            ("5 bin 200", 5200.0),
            ("1,5 milyon", 1_500_000.0),
            ("iki buçuk milyon", 2_500_000.0),
            ("iki buçuk", 2.5),
            ("yarım", 0.5),
            ("çeyrek", 0.25),
            ("üç çeyrek", 0.75),
            ("üç virgül on yedi", 3.17),
            ("3 virgül 17", 3.17),
            ("sıfır virgül sıfır beş", 0.05),
            ("3 virgül 05", 3.05),
            ("bir virgül sıfır", 1.0),
            ("1.250", 1250.0),
            ("1.234.567,89", 1_234_567.89),
            ("3,5", 3.5),
            ("3.5", 3.5),
            ("0.250", 0.25),
            ("1,250", 1.25),
        ] {
            let said = read(text).expect(text);
            assert_eq!(said.items(), [Item::Num(value, Case::None)], "{text}");
        }
        for text in [
            "beş dört",
            "yirmi otuz",
            "yüz yüz",
            "bir yüz",
            "bin milyon",
            "iki buçuk üç",
            "buçuk",
            "virgül beş",
            "üç virgül",
            "onu",
            "biri",
            "sıfır beş",
        ] {
            let said = read(text).expect(text);
            assert!(!matches!(said.items()[..], [Item::Num(..)]), "{text}");
        }
        for text in ["1.2.3", "1,2,3", "1,250.75", "12.34,5", "29.10.2026"] {
            assert!(read(text).is_none(), "{text}");
        }
    }

    #[test]
    fn numbers_are_written_as_they_are_said() {
        for (value, text) in [
            (84.0, "84"),
            (0.0, "0"),
            (-0.0, "0"),
            (-5.0, "eksi 5"),
            (0.1 + 0.2, "0,3"),
            (2.125, "2,125"),
            (10.0 / 3.0, "yaklaşık 3,33"),
            (1.0 / 3.0, "yaklaşık 0,333"),
            (0.000_123_45, "yaklaşık 0,000123"),
            (0.9999, "yaklaşık 1"),
            (999.999, "yaklaşık 1.000"),
            (1_234_567.5, "1.234.567,5"),
            (1e12, "1 trilyon"),
            (2.5e15, "2,5 katrilyon"),
            (1_234_567_890_123.0, "yaklaşık 1,23 trilyon"),
            (1.23e15, "1,23 katrilyon"),
            (1e12 + 1.0, "yaklaşık 1 trilyon"),
            (1e15 + 1.0, "yaklaşık 1 katrilyon"),
            (1_234_567.891, "yaklaşık 1.234.567,89"),
        ] {
            assert_eq!(about(value, 2, false), text, "{value}");
        }
        assert_eq!(about(21.111, 1, false), "yaklaşık 21,1");
    }
}
