//! Days and hours as they are said, written the way the Turkish parsers read them: "tomorrow at
//! half past five" is "yarın 5:30'da". An hour that may be before or after noon stays open, so
//! that those parsers ask about it as they always did.

use crate::{
    number::{days, small, span, tens, whole},
    tokens::Token,
};

const WEEKDAYS: [(&str, &str); 7] = [
    ("monday", "pazartesi"),
    ("tuesday", "salı"),
    ("wednesday", "çarşamba"),
    ("thursday", "perşembe"),
    ("friday", "cuma"),
    ("saturday", "cumartesi"),
    ("sunday", "pazar"),
];
const MONTHS: [(&str, &str); 12] = [
    ("january", "ocak"),
    ("february", "şubat"),
    ("march", "mart"),
    ("april", "nisan"),
    ("may", "mayıs"),
    ("june", "haziran"),
    ("july", "temmuz"),
    ("august", "ağustos"),
    ("september", "eylül"),
    ("october", "ekim"),
    ("november", "kasım"),
    ("december", "aralık"),
];
const ORDINALS: [&str; 20] = [
    "first",
    "second",
    "third",
    "fourth",
    "fifth",
    "sixth",
    "seventh",
    "eighth",
    "ninth",
    "tenth",
    "eleventh",
    "twelfth",
    "thirteenth",
    "fourteenth",
    "fifteenth",
    "sixteenth",
    "seventeenth",
    "eighteenth",
    "nineteenth",
    "twentieth",
];

fn word(tokens: &[Token], at: usize) -> &str {
    tokens.get(at).map_or("", |t| t.word.as_str())
}

fn is(tokens: &[Token], at: usize, words: &[&str]) -> bool {
    words
        .iter()
        .enumerate()
        .all(|(n, w)| word(tokens, at + n) == *w)
}

pub fn weekday(word: &str) -> Option<&'static str> {
    let one = word.strip_suffix('s').unwrap_or(word);
    WEEKDAYS
        .iter()
        .find(|(en, _)| *en == one)
        .map(|(_, tr)| *tr)
}

/// "'da", "'de", "'ta" or "'te" after a number.
fn at_number(n: u64) -> &'static str {
    match (n % 10, n % 100) {
        (_, 0) | (1 | 2 | 7 | 8, _) | (_, 20 | 50 | 80) => "'de",
        (3..=5, _) | (_, 70) => "'te",
        (_, 40 | 60) => "'ta",
        _ => "'da",
    }
}

/// The day of a month that is said: "3rd", "the third", "twenty first", "5".
fn day_number(tokens: &[Token], at: usize) -> Option<(usize, u64)> {
    let the = usize::from(word(tokens, at) == "the");
    let at = at + the;
    let first = word(tokens, at);
    let ordinal = |w: &str| ORDINALS.iter().position(|o| *o == w).map(|n| n as u64 + 1);
    let (len, day) = if let Some(n) = first.strip_suffix("th").and_then(|n| n.parse().ok()) {
        (1, n)
    } else if let Some(n) = ordinal(first) {
        (1, n)
    } else if first == "thirtieth" {
        (1, 30)
    } else if let Some((ten, one)) = tens(first).zip(ordinal(word(tokens, at + 1))) {
        (2, ten + one)
    } else if let Some((ten, one)) = first
        .split_once('-')
        .and_then(|(a, b)| tens(a).zip(ordinal(b)))
    {
        (1, ten + one)
    } else {
        whole(tokens, at)?
    };
    (1..=31).contains(&day).then_some((the + len, day))
}

/// A date: "March 3rd", "the 3rd of March 2027", as "3 mart 2027".
pub fn date(tokens: &[Token], at: usize) -> Option<(usize, String)> {
    let month = |w: &str| {
        let short = |en: &str| w.len() >= 3 && w != "mar" && en.starts_with(w) && w.len() <= 4;
        MONTHS
            .iter()
            .find(|(en, _)| *en == w || short(en))
            .map(|(_, tr)| *tr)
    };
    let (len, day, name) = if let Some(name) = month(word(tokens, at)) {
        let (len, day) = day_number(tokens, at + 1)?;
        (len + 1, day, name)
    } else {
        let (len, day) = day_number(tokens, at)?;
        let of = usize::from(word(tokens, at + len) == "of");
        (len + of + 1, day, month(word(tokens, at + len + of))?)
    };
    let year = whole(tokens, at + len).filter(|(_, y)| (1900..2200).contains(y));
    Some(match year {
        Some((more, year)) => (len + more, format!("{day} {name} {year}")),
        None => (len, format!("{day} {name}")),
    })
}

/// A day, every such day, or so many days away.
fn day(tokens: &[Token], at: usize) -> Option<(usize, String)> {
    let some = |len, text: &str| Some((len, text.to_owned()));
    for (said, meant) in [
        (&["the", "day", "after", "tomorrow"][..], "öbür gün"),
        (&["day", "after", "tomorrow"], "öbür gün"),
        (&["every", "single", "day"], "her gün"),
        (&["every", "day"], "her gün"),
        (&["everyday"], "her gün"),
        (&["daily"], "her gün"),
        (&["every", "weekday"], "hafta içi her gün"),
        (&["on", "weekdays"], "hafta içi her gün"),
        (&["every", "week"], "her hafta"),
        (&["every", "month"], "her ay"),
        (&["today"], "bugün"),
        (&["tomorrow"], "yarın"),
        (&["next", "week"], "haftaya"),
        (&["in", "a", "week"], "1 hafta sonra"),
        (&["a", "week", "from", "now"], "1 hafta sonra"),
    ] {
        if is(tokens, at, said) {
            return some(said.len(), meant);
        }
    }
    let first = word(tokens, at);
    if first == "every"
        && let Some(name) = weekday(word(tokens, at + 1))
    {
        return some(2, &format!("her {name}"));
    }
    if first == "next"
        && let Some(name) = weekday(word(tokens, at + 1))
    {
        return some(2, &format!("haftaya {name}"));
    }
    if first == "in" {
        let (len, amount) = days(tokens, at + 1)?;
        return some(len + 1, &format!("{amount} sonra"));
    }
    let on = usize::from(["on", "this", "coming"].contains(&first));
    if let Some(name) = weekday(word(tokens, at + on)) {
        // "On Mondays" is every one of them.
        let every = word(tokens, at + on).ends_with('s');
        return some(
            on + 1,
            &if every {
                format!("her {name}")
            } else {
                name.to_owned()
            },
        );
    }
    let on = usize::from(first == "on");
    let (len, date) = date(tokens, at + on)?;
    some(on + len, &date)
}

/// The part of the day: "in the morning", "tonight". "At night" of an hour is its own.
fn part(tokens: &[Token], at: usize) -> Option<(usize, &'static str)> {
    [
        (&["in", "the", "morning"][..], "sabah"),
        (&["this", "morning"], "bu sabah"),
        (&["every", "morning"], "her sabah"),
        (&["morning"], "sabah"),
        (&["in", "the", "afternoon"], "öğleden sonra"),
        (&["this", "afternoon"], "bugün öğleden sonra"),
        (&["afternoon"], "öğleden sonra"),
        (&["in", "the", "evening"], "akşam"),
        (&["this", "evening"], "bu akşam"),
        (&["every", "evening"], "her akşam"),
        (&["every", "night"], "her gece"),
        (&["evening"], "akşam"),
        (&["at", "night"], "gece"),
        (&["tonight"], "bu akşam"),
        (&["night"], "gece"),
    ]
    .into_iter()
    .find(|(said, _)| is(tokens, at, said))
    .map(|(said, meant)| (said.len(), meant))
}

/// The hour and the minutes said at `at`, and how many words they take.
fn hour(tokens: &[Token], at: usize) -> Option<(usize, u64, u64)> {
    let first = word(tokens, at);
    if let Some((h, m)) = first.split_once(':').or_else(|| first.split_once('.')) {
        let (h, m) = (h.parse().ok()?, (m.len() == 2).then(|| m.parse().ok())??);
        return (h < 24 && m < 60).then_some((1, h, m));
    }
    let number = |at: usize| {
        let word = word(tokens, at);
        let written = word.bytes().all(|b| b.is_ascii_digit()) && !word.is_empty();
        if written {
            return word.parse().ok().map(|n: u64| (1, n));
        }
        let ten = tens(word);
        let one = small(super::time::word(tokens, at + 1)).filter(|n| (1..10).contains(n));
        match (ten, one) {
            (Some(ten), Some(one)) => Some((2, ten + one)),
            (Some(ten), None) => Some((1, ten)),
            _ => small(word).map(|n| (1, n)),
        }
    };
    // "Half past five", "a quarter to six", "ten past nine"
    let a = usize::from(first == "a");
    let (len, minutes) = match word(tokens, at + a) {
        "half" => (a + 1, 30),
        "quarter" => (a + 1, 15),
        _ => number(at).unwrap_or((0, 0)),
    };
    let minute = usize::from(["minutes", "minute"].contains(&word(tokens, at + len)));
    let link = word(tokens, at + len + minute);
    if len > 0
        && (1..60).contains(&minutes)
        && ["past", "after", "to", "before", "till"].contains(&link)
        && let Some((more, hour)) =
            number(at + len + minute + 1).filter(|(_, h)| (1..=12).contains(h))
    {
        let len = len + minute + 1 + more;
        return Some(if ["past", "after"].contains(&link) {
            (len, hour, minutes)
        } else {
            (len, if hour == 1 { 12 } else { hour - 1 }, 60 - minutes)
        });
    }
    let (len, hour) = number(at).filter(|(_, h)| *h < 24)?;
    // "Five thirty", "five oh five"
    let zero = usize::from(["oh", "o"].contains(&word(tokens, at + len)));
    let minutes = number(at + len + zero).filter(|(_, m)| {
        if zero > 0 {
            (1..10).contains(m)
        } else {
            (10..60).contains(m)
        }
    });
    // "5 30" in digits may be two numbers.
    let words = small(first).is_some() || tens(first).is_some();
    Some(match minutes.filter(|_| words) {
        Some((more, minutes)) => (len + zero + more, hour, minutes),
        None => (len, hour, 0),
    })
}

/// A time on the clock with its ending, "17:00'de"; an open one is "5:30'da".
fn clock(tokens: &[Token], at: usize) -> Option<(usize, String)> {
    let lead = ["at", "by", "around", "about", "for"].contains(&word(tokens, at));
    let from = at + usize::from(lead);
    let write = |h: u64, m: u64| {
        let end = at_number(if m == 0 { h } else { m });
        // The dative nobody hears: "00" is read "sıfır sıfır".
        format!("{h:02}:{m:02}{end}")
    };
    match word(tokens, from) {
        "noon" | "midday" => return Some((from - at + 1, "öğlen 12'de".to_owned())),
        "midnight" => return Some((from - at + 1, "gece yarısı".to_owned())),
        _ => {}
    }
    let (len, h, m) = hour(tokens, from)?;
    let mut end = from + len;
    end += usize::from(word(tokens, end) == "oclock");
    let (text, sure) = match word(tokens, end) {
        "am" if (1..=12).contains(&h) => {
            end += 1;
            let h = h % 12;
            let text = if h == 0 {
                write(0, m)
            } else if m == 0 {
                format!("sabah {h}{}", at_number(h))
            } else {
                format!("sabah {h}:{m:02}{}", at_number(m))
            };
            (text, true)
        }
        "pm" if (1..=12).contains(&h) => {
            end += 1;
            (write(h % 12 + 12, m), true)
        }
        _ if h == 0 || h > 12 => (write(h, m), true),
        _ if m == 0 => (format!("{h}{}", at_number(h)), false),
        _ => (format!("{h}:{m:02}{}", at_number(m)), false),
    };
    // Without "at" and "pm" a bare number is no time: "remind me to buy 5".
    let told = lead || sure || end > from + len || m > 0;
    told.then_some((end - at, text))
}

/// When something is to happen, in the order Turkish has it: the day, its part, the clock. Every
/// way to read it is given, the longest first.
pub fn when(tokens: &[Token], at: usize) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    // "In 10 minutes", "10 minutes from now", "after half an hour"
    let lead = usize::from(["in", "after"].contains(&word(tokens, at)));
    if let Some((len, amount)) = span(tokens, at + lead) {
        let from_now = is(tokens, at + lead + len, &["from", "now"]);
        let later = word(tokens, at + lead + len) == "later";
        if lead == 1 || from_now || later {
            let more = if from_now { 2 } else { usize::from(later) };
            return vec![(lead + len + more, format!("{amount} sonra"))];
        }
    }
    let (mut said_day, mut said_part, mut said_clock) = (None, None, None);
    let mut end = at;
    for _ in 0..3 {
        if said_clock.is_none()
            && let Some((len, text)) = clock(tokens, end)
        {
            said_clock = Some(text);
            end += len;
        } else if said_part.is_none()
            && let Some((len, text)) = part(tokens, end)
        {
            said_part = Some(text);
            end += len;
        } else if said_day.is_none()
            && let Some((len, text)) = day(tokens, end)
        {
            said_day = Some(text);
            end += len;
        } else {
            break;
        }
        let mut words: Vec<&str> = Vec::new();
        words.extend(said_day.as_deref());
        // "Tomorrow morning"; the clock may tell the part itself: "at 7 am in the morning".
        let told = said_clock
            .as_deref()
            .is_some_and(|c| c.starts_with("sabah"));
        let part = said_part.filter(|p| !(told && p.ends_with("sabah")));
        words.extend(match part {
            Some("bu akşam") if said_day.is_some() => Some("akşam"),
            part => part,
        });
        words.extend(said_clock.as_deref());
        found.push((end - at, words.join(" ")));
    }
    found.reverse();
    found
}

/// A day the weather is asked for, and its part.
pub fn weather_day(tokens: &[Token], at: usize) -> Option<(usize, String)> {
    for (said, meant) in [
        (&["right", "now"][..], "şu an"),
        (&["now"], "şu an"),
        (&["at", "the", "moment"], "şu an"),
        (&["currently"], "şu an"),
        (&["this", "weekend"], "hafta sonu"),
        (&["over", "the", "weekend"], "hafta sonu"),
        (&["on", "the", "weekend"], "hafta sonu"),
        (&["at", "the", "weekend"], "hafta sonu"),
        (&["this", "week"], "bu hafta"),
        (&["for", "the", "week"], "bu hafta"),
        (&["later", "today"], "bugün"),
        (&["for", "today"], "bugün"),
        (&["for", "tomorrow"], "yarın"),
    ] {
        if is(tokens, at, said) {
            return Some((said.len(), meant.to_owned()));
        }
    }
    let found = when(tokens, at);
    let (len, text) = found.into_iter().next()?;
    (!text.contains("her ") && !text.contains("dakika") && !text.contains("saat"))
        .then_some((len, text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::tokens;

    fn said(text: &str) -> String {
        let tokens = tokens(text).unwrap();
        match when(&tokens, 0).into_iter().next() {
            Some((len, text)) if len == tokens.len() => text,
            _ => "none".to_owned(),
        }
    }

    #[test]
    fn a_time_is_written_the_turkish_way() {
        for (text, meant) in [
            ("at 5 pm", "17:00'de"),
            ("at 5pm tomorrow", "yarın 17:00'de"),
            ("tomorrow at half past five", "yarın 5:30'da"),
            ("at half past five", "5:30'da"),
            ("at quarter to six in the evening", "akşam 5:45'te"),
            ("at a quarter past nine", "9:15'te"),
            ("at ten to one", "12:50'de"),
            ("at five thirty", "5:30'da"),
            ("at five oh five", "5:05'te"),
            ("at 7 o'clock", "7'de"),
            ("at 7 am", "sabah 7'de"),
            ("tomorrow morning at 7", "yarın sabah 7'de"),
            ("at 7 tomorrow morning", "yarın sabah 7'de"),
            ("at 12 am", "00:00'de"),
            ("at 17:30", "17:30'da"),
            ("at 9 tonight", "bu akşam 9'da"),
            ("at noon", "öğlen 12'de"),
            ("in 10 minutes", "10 dakika sonra"),
            ("half an hour from now", "30 dakika sonra"),
            ("on Friday at 3 pm", "cuma 15:00'te"),
            ("next monday at 9", "haftaya pazartesi 9'da"),
            ("every day at 8 am", "her gün sabah 8'de"),
            ("every Monday at 10", "her pazartesi 10'da"),
            ("on the 3rd of March at noon", "3 mart öğlen 12'de"),
            ("on December 25th", "25 aralık"),
            ("on May twenty first", "21 mayıs"),
            ("in 3 days", "3 gün sonra"),
            ("the day after tomorrow", "öbür gün"),
            ("5", "none"),
            ("at 25", "none"),
            ("may", "none"),
            ("milk", "none"),
        ] {
            assert_eq!(said(text), meant, "{text}");
        }
    }
}
