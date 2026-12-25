//! Lengths, weights, volumes, temperatures, areas, speeds, times and data in other units.

use crate::{
    number::{TOO_BIG, about, settled, tiny},
    words::{
        Case,
        Item::{self, Num, Word},
    },
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Length,
    Weight,
    Volume,
    Temperature,
    Area,
    Speed,
    Time,
    Data,
}

use Kind::*;

#[derive(Debug, PartialEq)]
struct Unit {
    kind: Kind,
    /// How many of the kind's first unit one is, after [`Unit::shift`] is added.
    size: f64,
    shift: f64,
    name: &'static str,
    /// Folded, parted by spaces.
    said: &'static str,
}

const fn unit(kind: Kind, size: f64, name: &'static str, said: &'static str) -> Unit {
    Unit {
        kind,
        size,
        shift: 0.0,
        name,
        said,
    }
}

const fn heat(size: f64, shift: f64, name: &'static str, said: &'static str) -> Unit {
    Unit {
        kind: Temperature,
        size,
        shift,
        name,
        said,
    }
}

const HOUR: f64 = 3600.0;
const DAY: f64 = 24.0 * HOUR;
/// A year is 365 days here and a month its twelfth.
const YEAR: f64 = 365.0 * DAY;
const KB: f64 = 1024.0;

const UNITS: &[Unit] = &[
    unit(Length, 1.0, "metre", "metre m"),
    unit(Length, 0.001, "milimetre", "milimetre milim mm"),
    unit(Length, 0.01, "santimetre", "santimetre santim cm"),
    unit(Length, 1000.0, "kilometre", "kilometre km"),
    unit(Length, 1609.344, "mil", "mil"),
    unit(Length, 1852.0, "deniz mili", "denizmil"),
    unit(Length, 0.0254, "inç", "inc inch"),
    unit(Length, 0.3048, "fit", "fit feet foot ft"),
    unit(Length, 0.9144, "yarda", "yarda yard"),
    unit(Weight, 1.0, "kilo", "kilo kilogram kg"),
    unit(Weight, 1e-6, "miligram", "miligram mg"),
    unit(Weight, 0.001, "gram", "gram gr g"),
    unit(Weight, 1000.0, "ton", "ton"),
    unit(Weight, 0.453_592_37, "libre", "libre pound lb lbs"),
    unit(Weight, 0.028_349_523_125, "ons", "ons"),
    unit(Volume, 1.0, "litre", "litre lt l"),
    unit(Volume, 0.001, "mililitre", "mililitre ml cc"),
    unit(Volume, 0.01, "santilitre", "santilitre cl"),
    unit(Volume, 0.1, "desilitre", "desilitre dl"),
    unit(Volume, 1000.0, "metreküp", "metrekup m3"),
    unit(
        Volume,
        0.001,
        "santimetreküp",
        "santimetrekup santimkup cm3",
    ),
    unit(Volume, 3.785_411_784, "galon", "galon gallon"),
    heat(1.0, 0.0, "kelvin", "kelvin k"),
    heat(
        1.0,
        273.15,
        "derece",
        "derece santigrat celsius selsius selsiyus c",
    ),
    heat(5.0 / 9.0, 459.67, "fahrenhayt", "fahrenhayt fahrenheit f"),
    unit(Area, 1.0, "metrekare", "metrekare m2"),
    unit(
        Area,
        1e-4,
        "santimetrekare",
        "santimetrekare santimkare cm2",
    ),
    unit(Area, 1e6, "kilometrekare", "kilometrekare km2"),
    unit(Area, 1000.0, "dönüm", "donum"),
    unit(Area, 1000.0, "dekar", "dekar"),
    unit(Area, 10_000.0, "hektar", "hektar ha"),
    unit(Area, 4_046.856_422_4, "akre", "akre acre"),
    unit(
        Speed,
        1000.0 / HOUR,
        "saatte kilometre",
        "km/h km/sa km/saat kilometre/saat kmh",
    ),
    unit(Speed, 1609.344 / HOUR, "saatte mil", "mph mil/saat"),
    unit(Speed, 1.0, "saniyede metre", "m/s m/sn metre/saniye"),
    unit(Speed, 1000.0, "saniyede kilometre", "km/sn"),
    unit(Speed, 1852.0 / HOUR, "knot", "knot"),
    unit(Time, 0.001, "milisaniye", "milisaniye ms"),
    unit(Time, 1.0, "saniye", "saniye sn"),
    unit(Time, 60.0, "dakika", "dakika dk"),
    unit(Time, HOUR, "saat", "saat"),
    unit(Time, DAY, "gün", "gun"),
    unit(Time, 7.0 * DAY, "hafta", "hafta"),
    unit(Time, YEAR / 12.0, "ay", "ay"),
    unit(Time, YEAR, "yıl", "yil sene"),
    unit(Data, 1.0, "bayt", "bayt byte"),
    unit(Data, 0.125, "bit", "bit"),
    unit(Data, KB, "kilobayt", "kilobayt kilobyte kb"),
    unit(Data, KB * KB, "megabayt", "megabayt megabyte mega mb"),
    unit(Data, KB * KB * KB, "gigabayt", "gigabayt gigabyte giga gb"),
    unit(
        Data,
        KB * KB * KB * KB,
        "terabayt",
        "terabayt terabyte tera tb",
    ),
    unit(Data, KB / 8.0, "kilobit", "kilobit kbit"),
    unit(Data, KB * KB / 8.0, "megabit", "megabit mbit"),
    unit(Data, KB * KB * KB / 8.0, "gigabit", "gigabit gbit"),
];

const CASES: &str = "i u yi yu si su in un nin nun a e ya ye da de ta te dir dur tir tur";
const ENDS: [&str; 5] = ["eder", "ediyor", "yapar", "olur", "var"];
/// "5 mili kilometreye çevir"
const TURNS: [&str; 4] = ["cevir", "cevirir", "donustur", "cevirsene"];

/// The unit `items` begin with and how many of them it takes.
fn find(items: &[Item]) -> Option<(&'static Unit, usize)> {
    let one = |word: &str| {
        // An abbreviation takes no case; "ay" is a whole word.
        let is = |name: &str| {
            word == name
                || (name.len() > 2 || name == "ay")
                    && word
                        .strip_prefix(name)
                        .is_some_and(|end| CASES.split(' ').any(|case| case == end))
        };
        let exact = |unit: &&Unit| unit.said.split(' ').any(|name| name == word);
        (UNITS.iter().find(exact)).or_else(|| UNITS.iter().find(|u| u.said.split(' ').any(is)))
    };
    let [Word(first), rest @ ..] = items else {
        return None;
    };
    if let [Word(second), ..] = rest {
        // "metre kare", "deniz mili"
        if let Some(unit) = one(&format!("{first}{second}")) {
            return Some((unit, 2));
        }
        // "derece fahrenhayt", "santigrat derece"
        let pair = (one(first), one(second));
        if let (Some(a), Some(b)) = pair
            && a.kind == Temperature
            && b.kind == Temperature
            && (a.name == "derece" || b.name == "derece")
        {
            return Some((if a.name == "derece" { b } else { a }, 2));
        }
    }
    one(first).map(|unit| (unit, 1))
}

/// A length told as a speed: "saatte 100 kilometre".
fn speed(per: &str, unit: &'static Unit) -> Option<&'static Unit> {
    let name = format!("{per} {}", unit.name);
    UNITS.iter().find(|u| u.kind == Speed && u.name == name)
}

/// "saatte" and "saniyede", and the items after it.
fn per<'a, 'b>(items: &'a [Item<'b>]) -> (Option<&'b str>, &'a [Item<'b>]) {
    match items {
        [Word(per @ ("saatte" | "saniyede")), rest @ ..] => (Some(per), rest),
        _ => (None, items),
    }
}

/// `value` of `unit` in words: "saatte 100 kilometre", "5 mil".
fn told(value: &str, unit: &Unit) -> String {
    match unit.name.split_once(' ') {
        Some((per, name)) if unit.kind == Speed => format!("{per} {value} {name}"),
        _ => format!("{value} {}", unit.name),
    }
}

pub fn answer(items: &[Item]) -> Option<String> {
    let mut items = items;
    while let [rest @ .., Word(last)] = items
        && ENDS.contains(last)
    {
        items = rest;
    }
    let (from_per, mut rest) = per(items);
    let below = matches!(rest, [Word("-"), ..]);
    if below {
        rest = &rest[1..];
    }
    // "1 saat 30 dakika", "5 fit 11 inç"
    let mut parts: Vec<(f64, &'static Unit)> = Vec::new();
    while let [Num(value, Case::None), after @ ..] = rest {
        let (unit, taken) = find(after)?;
        let unit = match from_per {
            Some(per) => speed(per, unit)?,
            None => unit,
        };
        parts.push((if below { -value } else { *value }, unit));
        rest = &after[taken..];
    }
    let (_, from) = *parts.first()?;
    let single = matches!(from.kind, Temperature | Speed);
    if parts.iter().any(|(_, unit)| unit.kind != from.kind)
        || parts.len() > 1 && single
        || below && from.kind != Temperature
    {
        return None;
    }
    let to = asked(rest, from)?;
    if to.kind != from.kind || to == from && parts.len() == 1 {
        return None;
    }
    let base: f64 = parts.iter().map(|(v, u)| (v + u.shift) * u.size).sum();
    if base < 0.0 {
        return Some("Mutlak sıfırın altında sıcaklık olmaz.".into());
    }
    let value = settled(base / to.size - to.shift, base / to.size, to.shift);
    if value.abs() >= TOO_BIG || parts.iter().any(|(v, _)| v.abs() >= TOO_BIG) {
        return Some(crate::math::HUGE.into());
    }
    if tiny(value) {
        return Some(crate::math::TINY.into());
    }
    // No month has just as many days as another, and not every year.
    let months = |unit: &Unit| unit.kind == Time && unit.size >= YEAR / 12.0;
    let rough = parts.iter().any(|(_, unit)| months(unit) != months(to));
    let from: Vec<String> = (parts.iter())
        .map(|(value, unit)| told(&about(*value, 2, false), unit))
        .collect();
    let split = if rough { None } else { mixed(base, to) };
    let result = split.unwrap_or_else(|| {
        let places = if to.kind == Temperature { 1 } else { 2 };
        told(&about(value, places, rough), to)
    });
    let line = format!("{}, {result} eder.", from.join(" "));
    Some(crate::number::sentence(&line))
}

/// The unit asked for behind the amount: "kaç kilometre", "saniyede kaç metre", "kilometreye çevir".
fn asked(items: &[Item], from: &Unit) -> Option<&'static Unit> {
    let (to_per, mut rest) = per(items);
    match rest {
        [Word("kac"), after @ ..] => rest = after,
        [before @ .., Word(turn)] if TURNS.contains(turn) => rest = before,
        _ => return None,
    }
    let (unit, taken) = find(rest)?;
    if taken != rest.len() {
        return None;
    }
    // "saatte 60 mil kaç kilometre": by the hour too
    let same = (from.kind == Speed && unit.kind == Length)
        .then(|| from.name.split_once(' ').map(|(per, _)| per))
        .flatten();
    match to_per.or(same) {
        Some(per) => speed(per, unit),
        None => Some(unit),
    }
}

/// "16 saat 40 dakika" for a time that is no whole number of `to`.
fn mixed(seconds: f64, to: &Unit) -> Option<String> {
    let (name, size) = match to.name {
        "dakika" => ("saniye", 1.0),
        "saat" => ("dakika", 60.0),
        "gün" => ("saat", HOUR),
        "hafta" => ("gün", DAY),
        _ => return None,
    };
    let small = seconds / size;
    let ratio = to.size / size;
    let whole = (small / ratio).floor();
    let rest = small - whole * ratio;
    // Only when it comes out even; "yaklaşık" does for the others.
    (whole >= 1.0 && rest >= 1.0 && (rest - rest.round()).abs() < 1e-6 && rest.round() < ratio)
        .then(|| {
            format!(
                "{} {} {} {name}",
                about(whole, 0, false),
                to.name,
                rest.round()
            )
        })
}

#[cfg(test)]
mod tests {
    use crate::tests::told;

    #[test]
    fn units_are_converted() {
        for (sentence, answer) in [
            (
                "5 mil kaç kilometre",
                "5 mil, yaklaşık 8,05 kilometre eder.",
            ),
            (
                "Beş mil kaç kilometre eder?",
                "5 mil, yaklaşık 8,05 kilometre eder.",
            ),
            (
                "70 fahrenhayt kaç derece",
                "70 fahrenhayt, yaklaşık 21,1 derece eder.",
            ),
            (
                "70°F kaç santigrat derece",
                "70 fahrenhayt, yaklaşık 21,1 derece eder.",
            ),
            (
                "100 derece fahrenhayt kaç santigrat",
                "100 fahrenhayt, yaklaşık 37,8 derece eder.",
            ),
            ("20 derece kaç fahrenhayt", "20 derece, 68 fahrenhayt eder."),
            (
                "eksi 40 derece kaç fahrenhayt",
                "Eksi 40 derece, eksi 40 fahrenhayt eder.",
            ),
            (
                "0 kelvin kaç derece",
                "0 kelvin, yaklaşık eksi 273,2 derece eder.",
            ),
            (
                "eksi 300 derece kaç kelvin",
                "Mutlak sıfırın altında sıcaklık olmaz.",
            ),
            ("yarım kilo kaç gram", "0,5 kilo, 500 gram eder."),
            ("1 kiloda kaç gram var", "1 kilo, 1.000 gram eder."),
            ("10 pound kaç kilo", "10 libre, yaklaşık 4,54 kilo eder."),
            ("5kg kaç gram", "5 kilo, 5.000 gram eder."),
            ("2 litre kaç mililitre", "2 litre, 2.000 mililitre eder."),
            ("3 metreküp kaç litre", "3 metreküp, 3.000 litre eder."),
            (
                "5 fit 11 inç kaç santim",
                "5 fit 11 inç, 180,34 santimetre eder.",
            ),
            ("2 dönüm kaç metrekare", "2 dönüm, 2.000 metrekare eder."),
            ("100 metre kare kaç dönüm", "100 metrekare, 0,1 dönüm eder."),
            (
                "10 m² kaç cm²",
                "10 metrekare, 100.000 santimetrekare eder.",
            ),
            (
                "10 deniz mili kaç kilometre",
                "10 deniz mili, 18,52 kilometre eder.",
            ),
            (
                "saatte 60 mil kaç kilometre",
                "Saatte 60 mil, saatte yaklaşık 96,56 kilometre eder.",
            ),
            (
                "36 km/h saniyede kaç metre",
                "Saatte 36 kilometre, saniyede 10 metre eder.",
            ),
            ("20 knot kaç km/h", "20 knot, saatte 37,04 kilometre eder."),
            ("90 dakika kaç saat", "90 dakika, 1 saat 30 dakika eder."),
            ("120 dakika kaç saat", "120 dakika, 2 saat eder."),
            ("10 dakika kaç saat", "10 dakika, yaklaşık 0,167 saat eder."),
            (
                "1 saat 30 dakika kaç dakika",
                "1 saat 30 dakika, 90 dakika eder.",
            ),
            ("bir buçuk saat kaç dakika", "1,5 saat, 90 dakika eder."),
            ("3 gün kaç saat", "3 gün, 72 saat eder."),
            ("1 ay kaç gün", "1 ay, yaklaşık 30,42 gün eder."),
            ("1 ayda kaç gün var", "1 ay, yaklaşık 30,42 gün eder."),
            ("6 ayı yıla çevir", "6 ay, 0,5 yıl eder."),
            ("60 gün kaç ay", "60 gün, yaklaşık 1,97 ay eder."),
            ("2 yıl kaç ay", "2 yıl, 24 ay eder."),
            ("18 ay kaç yıl", "18 ay, 1,5 yıl eder."),
            ("32 fahrenhayt kaç derece", "32 fahrenhayt, 0 derece eder."),
            ("1 bit kaç terabayt", "Sonuç sıfıra çok yakın."),
            ("1 yıl kaç gün", "1 yıl, yaklaşık 365 gün eder."),
            (
                "2 gigabayt kaç megabayt",
                "2 gigabayt, 2.048 megabayt eder.",
            ),
            (
                "100 megabit kaç megabayt",
                "100 megabit, 12,5 megabayt eder.",
            ),
            (
                "5 mili kilometreye çevirir misin",
                "5 mil, yaklaşık 8,05 kilometre eder.",
            ),
        ] {
            assert_eq!(told(sentence).as_deref(), Some(answer), "{sentence}");
        }
    }

    #[test]
    fn units_that_do_not_go_together_are_left_alone() {
        for sentence in [
            "5 kilo kaç metre",
            "5 mil kaç mil",
            "eksi 5 kilo kaç gram",
            "5 kilo 3 metre kaç gram",
            "10 derece 5 fahrenhayt kaç derece",
            "saatte 5 kilo kaç gram",
            "bir saatte kaç kilometre",
            "5 mil kaç kilometre yol",
            "2 saat kaç",
        ] {
            assert_eq!(told(sentence), None, "{sentence}");
        }
        let huge = told("999 trilyon trilyon ton kaç gram");
        assert_eq!(huge, None);
        assert_eq!(
            told("999 trilyon ton kaç gram").as_deref(),
            Some(crate::math::HUGE)
        );
    }
}
