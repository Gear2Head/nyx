//! What Nyx says, in English. Everything of hers answers in Turkish, as the rules read Turkish, and
//! the line is turned into English where it is shown and spoken. `data/replies.txt` holds the lines
//! as "Turkish = English" with holes for what is in them; a line that is not there stays as it is.

use std::sync::LazyLock;

/// More sentences than a line has.
const MAX_SENTENCES: usize = 12;
/// A longer line is no reply of hers but a text she read.
const MAX_LINE: usize = 700;

type Kind = fn(&str) -> Option<String>;

enum Part {
    Text(String),
    Hole(String, Kind),
}

struct Entry {
    turkish: Vec<Part>,
    english: String,
}

static LINES: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    parse(include_str!("../data/replies.txt")).expect("the embedded replies are valid")
});

fn parse(file: &str) -> Result<Vec<Entry>, String> {
    let lines = file.lines().map(str::trim);
    let mut entries: Vec<Entry> = lines
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (turkish, english) = line.split_once(" = ").ok_or(line)?;
            let turkish = parts(&small(bare(turkish))).ok_or(line)?;
            let known = |name: &str| {
                let is = |part: &Part| matches!(part, Part::Hole(hole, _) if hole == name);
                turkish.iter().any(is)
            };
            let holes = english.split('{').skip(1);
            let names: Option<Vec<_>> = holes.map(|h| Some(h.split_once('}')?.0)).collect();
            if !names.ok_or(line)?.into_iter().all(known) {
                return Err(line.to_owned());
            }
            Ok(Entry {
                turkish,
                english: bare(english).to_owned(),
            })
        })
        .collect::<Result<_, _>>()?;
    // "The game isn't making a sound" before "{name} isn't": what says more by itself goes first.
    let said = |entry: &Entry| -> usize {
        let len = |part: &Part| match part {
            Part::Text(text) => text.len(),
            Part::Hole(..) => 0,
        };
        entry.turkish.iter().map(len).sum()
    };
    entries.sort_by_key(|entry| std::cmp::Reverse(said(entry)));
    Ok(entries)
}

fn parts(text: &str) -> Option<Vec<Part>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((before, hole)) = rest.split_once('{') {
        let (hole, after) = hole.split_once('}')?;
        if !before.is_empty() {
            out.push(Part::Text(before.to_owned()));
        } else if matches!(out.last(), Some(Part::Hole(..))) {
            return None;
        }
        let (name, kind) = hole.split_once(':').unwrap_or((hole, "text"));
        let kind: Kind = match kind {
            "text" => |text| Some(text.to_owned()),
            "n" => count,
            "t" => signed,
            "when" => when,
            "span" => span,
            "at" => place,
            "sky" => sky,
            "rain" => rain,
            "list" => list,
            "color" => color,
            "days" => days,
            "date" => dated,
            "amount" => amount,
            _ => return None,
        };
        out.push(Part::Hole(name.to_owned(), kind));
        rest = after;
    }
    if !rest.is_empty() {
        out.push(Part::Text(rest.to_owned()));
    }
    (!out.is_empty()).then_some(out)
}

/// `text` without the dot at its end, which a line may have or not.
fn bare(text: &str) -> &str {
    let text = text.trim();
    match text.strip_suffix('.') {
        Some(rest) if !rest.ends_with('.') => rest,
        _ => text,
    }
}

/// `text` with a small first letter, the Turkish way.
fn small(text: &str) -> String {
    let mut chars = text.chars();
    let first = match chars.next() {
        Some('I') => "ı".to_owned(),
        Some('İ') => "i".to_owned(),
        Some(c) => c.to_lowercase().collect(),
        None => String::new(),
    };
    first + chars.as_str()
}

fn large(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
    first.unwrap_or_default() + chars.as_str()
}

/// The English of `line`, a reply of Nyx's; `None` when it is not known as a whole.
pub fn reply(line: &str) -> Option<String> {
    let line = line.trim();
    if line.is_empty() || line.len() > MAX_LINE {
        return None;
    }
    // Where a sentence may end; `out[i]` is what stands from `cuts[i]` on. A dot in the user's own
    // words ends none, so the longest sentence that is known counts.
    let mut cuts = vec![0];
    let mut chars = line.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        if matches!(c, '.' | '?' | '!' | '…' | ':')
            && let Some((at, ' ')) = chars.peek()
            && cuts.len() < MAX_SENTENCES
        {
            cuts.push(at + 1);
        }
    }
    let mut out: Vec<Option<String>> = vec![None; cuts.len()];
    for from in (0..cuts.len()).rev() {
        let ends = (from + 1..cuts.len()).rev();
        out[from] = sentence(&line[cuts[from]..]).or_else(|| {
            ends.into_iter().find_map(|to| {
                let rest = out[to].as_ref()?;
                let first = sentence(line[cuts[from]..cuts[to]].trim_end())?;
                Some(format!("{first} {rest}"))
            })
        });
    }
    out.swap_remove(0)
}

fn sentence(text: &str) -> Option<String> {
    let (inner, dot) = match bare(text) {
        inner if inner.len() < text.len() => (inner, "."),
        inner => (inner, ""),
    };
    let first = inner.chars().next()?;
    let inner = small(inner);
    let found = LINES.iter().find_map(|entry| {
        let mut held = Vec::new();
        if !fits(&entry.turkish, &inner, &mut held) {
            return None;
        }
        // A name at the beginning is written as it was: "YouTube", not "youTube".
        if let (Some(Part::Hole(name, _)), Some(lead)) =
            (entry.turkish.first(), inner.chars().next())
            && let Some((_, value)) = held.iter_mut().find(|(held, _)| held == name)
            && inner.starts_with(value.as_str())
        {
            *value = format!("{first}{}", &value[lead.len_utf8()..]);
        }
        Some(fill(&entry.english, &held))
    })?;
    let found = if first.is_uppercase() || !first.is_alphabetic() {
        large(&found)
    } else {
        found
    };
    Some(found + dot)
}

fn fits<'a>(parts: &'a [Part], text: &str, held: &mut Vec<(&'a str, String)>) -> bool {
    match parts {
        [] => text.is_empty(),
        [Part::Text(part), rest @ ..] => text
            .strip_prefix(part.as_str())
            .is_some_and(|text| fits(rest, text, held)),
        [Part::Hole(name, kind)] => {
            let Some(value) = (!text.is_empty()).then(|| kind(text)).flatten() else {
                return false;
            };
            held.push((name, value));
            true
        }
        [Part::Hole(name, kind), rest @ ..] => {
            // Two holes never stand side by side, so what follows is a text.
            let Some(Part::Text(next)) = rest.first() else {
                return false;
            };
            text.match_indices(next.as_str()).any(|(at, _)| {
                let Some(value) = (at > 0).then(|| kind(&text[..at])).flatten() else {
                    return false;
                };
                let before = held.len();
                held.push((name, value));
                let whole = fits(rest, &text[at..], held);
                if !whole {
                    held.truncate(before);
                }
                whole
            })
        }
    }
}

/// `english` with what the holes `held`: once, so braces in the user's own words are left alone.
fn fill(english: &str, held: &[(&str, String)]) -> String {
    let Some((before, hole)) = english.split_once('{') else {
        return english.to_owned();
    };
    let (name, after) = hole.split_once('}').unwrap_or((hole, ""));
    let value = held.iter().find(|(held, _)| *held == name);
    let value = value.map_or("", |(_, value)| value);
    let mut after = after.to_owned();
    // "1 timers" is "1 timer".
    if value == "1"
        && let Some(next) = after.strip_prefix(' ')
    {
        let end = next.find(|c: char| !c.is_alphabetic());
        let (word, tail) = next.split_at(end.unwrap_or(next.len()));
        if let Some(single) = word.strip_suffix('s').filter(|_| word != "is") {
            after = format!(" {single}{tail}");
        }
    }
    format!("{before}{value}{}", fill(&after, held))
}

// --- What a hole may hold ---------------------------------------------------------------------

fn count(text: &str) -> Option<String> {
    let digits = text.bytes().any(|b| b.is_ascii_digit())
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b',' || b == b'.');
    // "3,5" is written "3.5"; a dot groups thousands in Turkish.
    digits.then(|| {
        text.chars()
            .map(|c| match c {
                ',' => '.',
                '.' => ',',
                c => c,
            })
            .collect()
    })
}

fn signed(text: &str) -> Option<String> {
    match text.strip_prefix("eksi ") {
        Some(rest) => Some(format!("minus {}", count(rest)?)),
        None => count(text),
    }
}

/// "2 saat 5 dakika"
fn span(text: &str) -> Option<String> {
    if text == "1 dakikadan az" {
        return Some("less than a minute".into());
    }
    let words: Vec<&str> = text.split(' ').collect();
    if !words.len().is_multiple_of(2) {
        return None;
    }
    let each = words.chunks(2).map(|pair| {
        let unit = match pair[1] {
            "saniye" => "second",
            "dakika" => "minute",
            "saat" => "hour",
            "gün" => "day",
            "hafta" => "week",
            "ay" => "month",
            "yıl" => "year",
            _ => return None,
        };
        let many = if pair[0] == "1" { "" } else { "s" };
        Some(format!("{} {unit}{many}", count(pair[0])?))
    });
    Some(each.collect::<Option<Vec<_>>>()?.join(" "))
}

const WEEKDAYS: [(&str, &str); 7] = [
    ("pazartesi", "Monday"),
    ("salı", "Tuesday"),
    ("çarşamba", "Wednesday"),
    ("perşembe", "Thursday"),
    ("cuma", "Friday"),
    ("cumartesi", "Saturday"),
    ("pazar", "Sunday"),
];
const MONTHS: [(&str, &str); 12] = [
    ("Ocak", "January"),
    ("Şubat", "February"),
    ("Mart", "March"),
    ("Nisan", "April"),
    ("Mayıs", "May"),
    ("Haziran", "June"),
    ("Temmuz", "July"),
    ("Ağustos", "August"),
    ("Eylül", "September"),
    ("Ekim", "October"),
    ("Kasım", "November"),
    ("Aralık", "December"),
];

fn find(all: &[(&str, &'static str)], word: &str) -> Option<&'static str> {
    all.iter().find(|(tr, _)| *tr == word).map(|(_, en)| *en)
}

/// "pazartesi, salı ve cuma"
fn days(text: &str) -> Option<String> {
    each(text, |day| find(&WEEKDAYS, &small(day)).map(str::to_owned))
}

/// A list as Turkish joins it, each of its things through `say`.
fn each(text: &str, say: impl Fn(&str) -> Option<String>) -> Option<String> {
    let (most, last) = match text.rsplit_once(" ve ") {
        Some((most, last)) => (most.split(", ").collect(), last),
        None => (Vec::new(), text),
    };
    let most = most.into_iter().map(&say).collect::<Option<Vec<_>>>()?;
    let last = say(last)?;
    Some(if most.is_empty() {
        last
    } else {
        format!("{} and {last}", most.join(", "))
    })
}

/// "14:05'te": the time without its ending.
fn clock(text: &str) -> Option<&str> {
    let (time, ending) = text.split_once('\'').unwrap_or((text, "de"));
    let (hour, minute) = time.split_once(':')?;
    let two = |s: &str| s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit());
    (two(hour) && two(minute) && ["de", "da", "te", "ta"].contains(&ending)).then_some(time)
}

/// "5 Şubat 2027", "Ekim'de"
fn date(text: &str) -> Option<String> {
    let mut words = text.split(' ');
    let day = words
        .next()
        .filter(|d| d.bytes().all(|b| b.is_ascii_digit()))?;
    let month = words.next()?;
    let month = find(
        &MONTHS,
        month.split_once('\'').map_or(month, |(month, _)| month),
    )?;
    let year = match words.next() {
        Some(year) => format!(" {}", year.parse::<u16>().ok()?),
        None => String::new(),
    };
    words
        .next()
        .is_none()
        .then(|| format!("{day} {month}{year}"))
}

/// "yarın", "cuma günü", "her ayın 5'inde": a day or a rule, as it stands in a sentence.
fn day(text: &str) -> Option<String> {
    let text = &*small(text);
    let fixed = match text {
        "dün" => "yesterday",
        "bugün" => "today",
        "yarın" => "tomorrow",
        "bu hafta" => "this week",
        "önümüzdeki günlerde" => "in the coming days",
        "son yedi günde" => "in the last seven days",
        "her gün" => "every day",
        "hafta içi her gün" => "every weekday",
        "her hafta sonu" => "every weekend",
        "her ayın son günü" => "on the last day of every month",
        _ => "",
    };
    if !fixed.is_empty() {
        return Some(fixed.to_owned());
    }
    if let Some(name) = text.strip_suffix(" günü") {
        return Some(format!("on {}", find(&WEEKDAYS, name)?));
    }
    if let Some(on) = text.strip_prefix("her ayın ") {
        let day: u8 = on.split_once('\'')?.0.parse().ok()?;
        let ending = match (day % 10, day / 10) {
            (1, 0 | 2 | 3) => "st",
            (2, 0 | 2) => "nd",
            (3, 0 | 2) => "rd",
            _ => "th",
        };
        return Some(format!("on the {day}{ending} of every month"));
    }
    if let Some(on) = text.strip_prefix("her yıl ") {
        return Some(format!("every year on {}", date(on)?));
    }
    if let Some(names) = text.strip_prefix("her ") {
        return Some(format!("every {}", days(names)?));
    }
    Some(format!("on {}", date(text)?))
}

/// "yarın saat 19:00'da", "19:00'da", "yarın"
fn when(text: &str) -> Option<String> {
    if let Some(time) = clock(text) {
        return Some(format!("at {time}"));
    }
    match text.split_once(" saat ") {
        Some((on, at)) => Some(format!("{} at {}", day(on)?, clock(at)?)),
        None => day(text),
    }
}

/// A list of things to do, each with its time or without.
fn list(text: &str) -> Option<String> {
    each(text, |item| {
        if let Some(rest) = item.strip_suffix(" iş daha") {
            return Some(format!("{} more", count(rest)?));
        }
        if let Some(rest) = item.strip_prefix("bütün gün ") {
            return Some(format!("{rest} all day"));
        }
        // The time ends at the first word with an apostrophe behind a clock.
        let timed = item.match_indices(' ').find_map(|(at, _)| {
            let when = when(&item[..at]).filter(|_| item[..at].contains(':'))?;
            Some(format!("{} {when}", &item[at + 1..]))
        });
        Some(timed.unwrap_or_else(|| match item {
            "adsız bir iş" => "something without a name".to_owned(),
            item => item.to_owned(),
        }))
    })
}

/// "Ankara'da"
fn place(text: &str) -> Option<String> {
    let (name, ending) = text.rsplit_once('\'')?;
    ["da", "de", "ta", "te", "nda", "nde"]
        .contains(&ending)
        .then(|| format!("in {}", large(name)))
}

fn sky(text: &str) -> Option<String> {
    let sky = match text {
        "açık" => "clear",
        "az bulutlu" => "mostly clear",
        "parçalı bulutlu" => "partly cloudy",
        "çok bulutlu" => "cloudy",
        "sisli" => "foggy",
        "çisentili" => "drizzle",
        "dondurucu yağmurlu" => "freezing rain",
        "hafif yağmurlu" => "light rain",
        "yağmurlu" => "rain",
        "kuvvetli yağmurlu" => "heavy rain",
        "hafif kar yağışlı" => "light snow",
        "kar yağışlı" => "snow",
        "yoğun kar yağışlı" => "heavy snow",
        "sağanak yağışlı" => "showers",
        "kuvvetli sağanak yağışlı" => "heavy showers",
        "kar sağanaklı" => "snow showers",
        "gök gürültülü sağanak yağışlı" => "thunderstorms",
        "gök gürültülü ve dolu yağışlı" => "thunderstorms with hail",
        _ => return None,
    };
    Some(sky.into())
}

/// "öğleden sonra yağmur olasılığı yüzde 70"
fn rain(text: &str) -> Option<String> {
    if text == "yağış beklenmiyor" {
        return Some("no rain expected".into());
    }
    if let Some(days_) = ["yağış beklenen gün ", "yağış beklenen günler "]
        .iter()
        .find_map(|start| text.strip_prefix(start))
    {
        return Some(format!("rain or snow expected on {}", days(days_)?));
    }
    let (part, chance) = text.split_once(" olasılığı yüzde ")?;
    let (part, what) = part.rsplit_once(' ').unwrap_or(("", part));
    let what = match what {
        "yağmur" | "yağış" => "rain",
        "kar" => "snow",
        _ => return None,
    };
    let part = match part {
        "" => "",
        "gün boyu" => " all day",
        "gece" => " at night",
        "sabah" => " in the morning",
        "öğlen" | "öğle" => " at noon",
        "öğleden sonra" => " in the afternoon",
        "akşam" => " in the evening",
        _ => return None,
    };
    Some(format!("{}% chance of {what}{part}", count(chance)?))
}

fn color(text: &str) -> Option<String> {
    let known = match text {
        "kırmızı" => "red",
        "turuncu" => "orange",
        "sarı" => "yellow",
        "yeşil" => "green",
        "mavi" => "blue",
        "turkuaz" => "turquoise",
        "mor" => "purple",
        "pembe" => "pink",
        "beyaz" => "white",
        "lacivert" => "navy blue",
        "açık" => "on",
        "kapalı" => "off",
        _ => "",
    };
    if !known.is_empty() {
        return Some(known.into());
    }
    if let Some(rest) = text.strip_prefix('%') {
        return Some(format!("at {}%", count(rest)?));
    }
    let (first, second) = text.split_once(" ve ")?;
    Some(format!("{} and {}", color(first)?, color(second)?))
}

/// "3 Mart 2027 Çarşamba"
fn dated(text: &str) -> Option<String> {
    let (date_, weekday) = text.rsplit_once(' ')?;
    Some(format!(
        "{}, {}",
        find(&WEEKDAYS, &small(weekday))?,
        date(date_)?
    ))
}

/// "5 fit 11 inç", "saatte 100 kilometre", "3,5 dolar"
fn amount(text: &str) -> Option<String> {
    const UNITS: [(&str, &str, &str); 58] = [
        ("deniz mili", "nautical mile", "nautical miles"),
        ("metre", "meter", "meters"),
        ("milimetre", "millimeter", "millimeters"),
        ("santimetre", "centimeter", "centimeters"),
        ("kilometre", "kilometer", "kilometers"),
        ("mil", "mile", "miles"),
        ("inç", "inch", "inches"),
        ("fit", "foot", "feet"),
        ("yarda", "yard", "yards"),
        ("kilo", "kilo", "kilos"),
        ("miligram", "milligram", "milligrams"),
        ("gram", "gram", "grams"),
        ("ton", "ton", "tons"),
        ("libre", "pound", "pounds"),
        ("ons", "ounce", "ounces"),
        ("litre", "liter", "liters"),
        ("mililitre", "milliliter", "milliliters"),
        ("santilitre", "centiliter", "centiliters"),
        ("desilitre", "deciliter", "deciliters"),
        ("metreküp", "cubic meter", "cubic meters"),
        ("santimetreküp", "cubic centimeter", "cubic centimeters"),
        ("galon", "gallon", "gallons"),
        ("kelvin", "kelvin", "kelvin"),
        ("derece", "degree Celsius", "degrees Celsius"),
        ("fahrenhayt", "degree Fahrenheit", "degrees Fahrenheit"),
        ("metrekare", "square meter", "square meters"),
        ("santimetrekare", "square centimeter", "square centimeters"),
        ("kilometrekare", "square kilometer", "square kilometers"),
        ("hektar", "hectare", "hectares"),
        ("akre", "acre", "acres"),
        ("knot", "knot", "knots"),
        ("milisaniye", "millisecond", "milliseconds"),
        ("saniye", "second", "seconds"),
        ("dakika", "minute", "minutes"),
        ("saat", "hour", "hours"),
        ("gün", "day", "days"),
        ("hafta", "week", "weeks"),
        ("ay", "month", "months"),
        ("yıl", "year", "years"),
        ("bayt", "byte", "bytes"),
        ("bit", "bit", "bits"),
        ("kilobayt", "kilobyte", "kilobytes"),
        ("megabayt", "megabyte", "megabytes"),
        ("gigabayt", "gigabyte", "gigabytes"),
        ("terabayt", "terabyte", "terabytes"),
        ("kilobit", "kilobit", "kilobits"),
        ("megabit", "megabit", "megabits"),
        ("gigabit", "gigabit", "gigabits"),
        ("lira", "lira", "lira"),
        ("dolar", "dollar", "dollars"),
        ("euro", "euro", "euros"),
        ("sterlin", "pound sterling", "pounds sterling"),
        ("İsviçre frangı", "Swiss franc", "Swiss francs"),
        ("yen", "yen", "yen"),
        ("ruble", "ruble", "rubles"),
        ("yuan", "yuan", "yuan"),
        ("Kanada doları", "Canadian dollar", "Canadian dollars"),
        (
            "Avustralya doları",
            "Australian dollar",
            "Australian dollars",
        ),
    ];
    for (start, per) in [("saatte ", " an hour"), ("saniyede ", " a second")] {
        if let Some(rest) = text.strip_prefix(start) {
            return Some(amount(rest)? + per);
        }
    }
    // A number, its unit, and whatever smaller comes after them.
    let digit = |c: char| c.is_ascii_digit() || matches!(c, ',' | '.');
    let number = text.len() - text.strip_prefix("eksi ").unwrap_or(text).len();
    let end = number + text[number..].find(|c| !digit(c))?;
    let rest = text[end..].strip_prefix(' ')?;
    let next = rest
        .find(|c: char| c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (name, more) = rest.split_at(next);
    let (_, one, many) = UNITS.iter().find(|(tr, ..)| *tr == name.trim_end())?;
    let value = signed(&text[..end])?;
    let unit = if value == "1" { one } else { many };
    let first = format!("{value} {unit}");
    if more.is_empty() {
        Some(first)
    } else {
        Some(format!("{first} {}", amount(more)?))
    }
}

/// Whether `line`, which is none that [`reply`] made, is to be read out as English: with her answers a Turkish one may stand beside it.
pub fn spoken(line: &str) -> bool {
    const ENGLISH: &[&str] = &[
        "the", "a", "an", "i", "i'm", "it", "is", "are", "you", "your", "to", "of", "and", "in",
        "on", "at", "for", "not", "no", "there", "what", "that", "this", "my", "me",
    ];
    // Those that are written without a Turkish letter.
    const TURKISH: &[&str] = &[
        "bir", "bu", "ve", "ama", "da", "de", "mi", "ne", "var", "yok", "bunu", "onu", "ben",
        "sen", "senin", "benim", "daha", "sonra", "kadar", "ile", "gibi", "saat", "tamam", "evet",
        "olarak", "yeniden", "zaten", "hangi",
    ];
    let turkish = line.contains(['ı', 'ş', 'ğ', 'ç', 'ö', 'ü', 'İ', 'Ş', 'Ğ', 'Ç', 'Ö', 'Ü']);
    // A Turkish name may stand in an English line.
    let words = line.split_whitespace().map(|w| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    });
    let (mut english, mut other) = (0, 0);
    for word in words {
        english += usize::from(ENGLISH.contains(&word.as_str()));
        other += usize::from(TURKISH.contains(&word.as_str()) || word.ends_with("yorum"));
    }
    if turkish {
        english >= 2
    } else {
        english >= other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn her_lines_are_said_in_english() {
        for (turkish, english) in [
            ("Işıklar açıldı.", "The lights are on."),
            ("YouTube çalınıyor.", "Playing YouTube."),
            ("1 zamanlayıcı iptal edildi.", "Cancelled 1 timer."),
            ("3 zamanlayıcı iptal edildi.", "Cancelled 3 timers."),
            (
                "Tamam, yarın saat 19:00'da hatırlatacağım: call Dr. Brown.",
                "Okay, I'll remind you tomorrow at 19:00: call Dr. Brown.",
            ),
            (
                "Tamam, her pazartesi ve cuma saat 08:00'de hatırlatacağım: gym.",
                "Okay, I'll remind you every Monday and Friday at 08:00: gym.",
            ),
            (
                "Yarın 2 işin var: 14:00'te the dentist ve 16:00'da gym.",
                "Tomorrow you have 2 things: the dentist at 14:00 and gym at 16:00.",
            ),
            (
                "5 fit 11 inç, 180,34 santimetre eder.",
                "5 feet 11 inches is 180.34 centimeters.",
            ),
            (
                "Saatte 1 mil, yaklaşık saatte 1,61 kilometre eder.",
                "1 mile an hour is about 1.61 kilometers an hour.",
            ),
            (
                "1 Ocak 2027 Cuma gününe 3 gün var.",
                "3 days until Friday, 1 January 2027.",
            ),
            (
                "Ankara'da şu an eksi 3 derece, hafif yağmurlu. Bugün en çok 9, en az 1; \
                 öğleden sonra yağmur olasılığı yüzde 70. Şemsiyeni al.",
                "In Ankara it is minus 3 degrees now, light rain. Today's high is 9 and the low 1; \
                 70% chance of rain in the afternoon. Take your umbrella.",
            ),
        ] {
            assert_eq!(reply(turkish).as_deref(), Some(english), "{turkish}");
        }
        // Half a line in each language is none.
        assert_eq!(reply("Işıklar açıldı. Bilinmeyen bir şey oldu."), None);
        for text in ["", "The lights are on.", "Bilinmeyen bir şey."] {
            assert_eq!(reply(text), None, "{text}");
        }
        // Braces of the user's own are no holes.
        assert_eq!(
            reply("Listene ekledim: {a}.").as_deref(),
            Some("Added to your list: {a}.")
        );
    }

    #[test]
    fn every_line_is_whole_and_reached() {
        let filled = |entry: &Entry| {
            let whole = |part: &Part| match part {
                Part::Text(text) => Some(text.clone()),
                Part::Hole(..) => None,
            };
            entry.turkish.iter().map(whole).collect::<Option<String>>()
        };
        for entry in LINES.iter() {
            assert!(
                !entry.english.contains(['ı', 'ş', 'ğ', 'ç', 'ö', 'İ']),
                "{}",
                entry.english
            );
            // Two English lines for one Turkish line: the second would never be said.
            if let Some(turkish) = filled(entry) {
                let said = reply(&turkish).unwrap_or_default();
                assert_eq!(small(bare(&said)), small(&entry.english), "{turkish}");
            }
        }
    }

    #[test]
    fn a_line_is_read_in_its_own_language() {
        for text in [
            "Paused.",
            "Emma is here.",
            "I'll remind you: call Çiğdem at 5.",
        ] {
            assert!(spoken(text), "{text}");
        }
        for text in ["Işığı kapattım.", "Bunu yapamadım, ses aygıtı yok."] {
            assert!(!spoken(text), "{text}");
        }
    }
}
