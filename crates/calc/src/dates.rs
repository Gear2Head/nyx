//! Days between dates, the weekday of a date and the date some days away.

use nyx_intent::fold;

use crate::words::{
    self, Case,
    Item::{self, Num, Word},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

/// The name and its folded stems; "Ocak" is also "ocağa".
const MONTHS: [(&str, &str); 12] = [
    ("Ocak", "ocak ocag"),
    ("Şubat", "subat"),
    ("Mart", "mart"),
    ("Nisan", "nisan"),
    ("Mayıs", "mayis"),
    ("Haziran", "haziran"),
    ("Temmuz", "temmuz"),
    ("Ağustos", "agustos"),
    ("Eylül", "eylul"),
    ("Ekim", "ekim"),
    ("Kasım", "kasim"),
    ("Aralık", "aralik aralig"),
];
/// From Monday on.
const WEEKDAYS: [&str; 7] = [
    "Pazartesi",
    "Salı",
    "Çarşamba",
    "Perşembe",
    "Cuma",
    "Cumartesi",
    "Pazar",
];
/// Folded, with the day and month they are always on.
const HOLIDAYS: &[(&str, u32, u32)] = &[
    ("yilbasi", 1, 1),
    ("yeni yil", 1, 1),
    ("sevgililer gunu", 14, 2),
    ("kadinlar gunu", 8, 3),
    ("cocuk bayrami", 23, 4),
    ("isci bayrami", 1, 5),
    ("genclik bayrami", 19, 5),
    ("demokrasi bayrami", 15, 7),
    ("zafer bayrami", 30, 8),
    ("cumhuriyet bayrami", 29, 10),
    ("cadilar bayrami", 31, 10),
    ("ogretmenler gunu", 24, 11),
    ("noel", 25, 12),
];
/// A religious holiday: its name, the folded words before "bayramı" and its first days.
type Feast = (&'static str, &'static str, &'static [(i32, u32, u32)]);
/// They follow the moon, so only days that are announced are here, never reckoned ones. From the
/// site of the Diyanet, vakithesaplama.diyanet.gov.tr; add the later years from there.
const FEASTS: [Feast; 2] = [
    (
        "Ramazan Bayramı",
        "ramazan seker",
        &[
            (2026, 3, 20),
            (2027, 3, 9),
            (2028, 2, 26),
            (2029, 2, 14),
            (2030, 2, 4),
            (2031, 1, 24),
            (2032, 1, 14),
            (2033, 1, 2),
            (2033, 12, 23),
            (2034, 12, 12),
            (2035, 12, 1),
        ],
    ),
    (
        "Kurban Bayramı",
        "kurban",
        &[
            (2026, 5, 27),
            (2027, 5, 16),
            (2028, 5, 5),
            (2029, 4, 24),
            (2030, 4, 13),
            (2031, 4, 2),
            (2032, 3, 22),
            (2033, 3, 11),
            (2034, 3, 1),
            (2035, 2, 18),
        ],
    ),
];
const CASES: &str = "\
    a e na ne ya ye da de ta te nda nde dan den tan ten ndan nden in un nin nun daki deki taki teki \
    ndaki ndeki";
/// The furthest day told: some 270 years.
const MAX_DAYS: f64 = 100_000.0;

impl Date {
    /// `None` for a day that is in no calendar.
    pub fn new(year: i32, month: u32, day: u32) -> Option<Self> {
        let date = Self { year, month, day };
        ((1..=12).contains(&month)
            && (1..=31).contains(&day)
            && Self::from_days(date.days()) == date)
            .then_some(date)
    }

    /// Days since 1970-01-01, after Howard Hinnant's `days_from_civil`.
    fn days(self) -> i64 {
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let m = i64::from(self.month);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(self.day) - 1;
        era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
    }

    /// The other way, after `civil_from_days`.
    fn from_days(days: i64) -> Self {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        Self {
            year: (yoe + era * 400 + i64::from(month <= 2)) as i32,
            month: month as u32,
            day: (doy - (153 * mp + 2) / 5 + 1) as u32,
        }
    }

    fn weekday(self) -> &'static str {
        // 1970 began on a Thursday.
        WEEKDAYS[(self.days() + 3).rem_euclid(7) as usize]
    }

    /// "29 Ekim", with its year when that is not today's.
    pub(crate) fn told(self, today: Date) -> String {
        let month = MONTHS[(self.month - 1) as usize].0;
        if self.year == today.year {
            format!("{} {month}", self.day)
        } else {
            format!("{} {month} {}", self.day, self.year)
        }
    }

    /// The same day `months` later, or the last of a shorter month.
    fn after_months(self, months: i32) -> Option<Self> {
        let month = self.year * 12 + self.month as i32 - 1 + months;
        let (year, month) = (month.div_euclid(12), month.rem_euclid(12) as u32 + 1);
        (0..4).find_map(|less| Self::new(year, month, self.day.checked_sub(less)?))
    }
}

/// A date as said; without a year it is the next one, or the last one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Said {
    Today,
    Day {
        day: u32,
        month: u32,
        year: Option<i32>,
    },
    /// "ayın 29'u": the day of this number in a month that has one.
    Nth(u32),
    /// One of [`FEASTS`], or whichever is the closest.
    Feast(Option<usize>),
}

/// A day of the calendar as said: "29 Aralık", "yılbaşı", "Kurban Bayramı".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Named(Said);

impl Named {
    /// "29.12.2026", also when no calendar has such a day.
    pub fn on(day: u32, month: u32, year: Option<i32>) -> Self {
        Self(Said::Day { day, month, year })
    }

    /// How many days after `today`, in days since 1970, it comes next; negative when its year has
    /// it gone by. `None` when there is no such day or its date is not known.
    pub fn ahead(self, today: i64) -> Option<i64> {
        let date = self.0.near(Date::from_days(today), false)?;
        Some(date.days() - today)
    }
}

/// The one day that `items` are, whole. "bayram" alone does not say which.
pub(crate) fn named(items: &[Item]) -> Option<Named> {
    match date(items)? {
        (Said::Today | Said::Feast(None), _) => None,
        (said, []) => Some(Named(said)),
        _ => None,
    }
}

/// The day of a month said by its number: "29'unda", "ayın yirmi dokuzunda", "aralığın 29'u".
pub(crate) fn numbered(phrase: &str) -> Option<Named> {
    const ENDS: [&str; 13] = [
        "", "na", "ne", "nda", "nde", "ndan", "nden", "ndaki", "ndeki", "nin", "nun", "ni", "nu",
    ];
    let (before, last) = phrase.rsplit_once(' ').unwrap_or(("", phrase));
    let last: String = last.chars().filter(|c| c.is_alphanumeric()).collect();
    let last = fold(&last);
    let stems = ENDS.iter().filter_map(|end| last.strip_suffix(end));
    let mut stems = stems.flat_map(|stem| ["si", "i", "u"].map(|its| stem.strip_suffix(its)));
    stems.find_map(|stem| {
        let stem = stem.filter(|stem| !stem.is_empty())?;
        let said = words::read(&format!("{before} {stem}"))?;
        if said.tokens.len() != phrase.split_whitespace().count() {
            return None;
        }
        let items = said.items();
        let (Num(day, Case::None), month) = items.split_last()? else {
            return None;
        };
        // None in a calendar is refused later, never passed over.
        let day = whole(*day).unwrap_or(0);
        let month = match month {
            // "birinde" is "in one of them".
            [] if before.is_empty() && !stem.bytes().all(|b| b.is_ascii_digit()) => return None,
            // "5'i" without its month is a clock or a share, not "the 5th".
            [] if !["na", "ne", "nda", "nde", "ndan", "nden", "ndaki", "ndeki"]
                .iter()
                .any(|end| last.ends_with(end)) =>
            {
                return None;
            }
            [] | [Word("ayin")] => return Some(Named(Said::Nth(day))),
            [Word(month)] | [Word(month), Word("ayinin")] => month_of(month)?,
            _ => return None,
        };
        Some(Named::on(day, month, None))
    })
}

/// The feasts `which` stands for, each day with its name.
fn feasts(which: Option<usize>) -> impl Iterator<Item = (Date, &'static str)> {
    let meant = move |at: &usize| which.is_none_or(|which| which == *at);
    let feasts = (0..FEASTS.len()).filter(meant).map(|at| FEASTS[at]);
    feasts.flat_map(|(name, _, days)| {
        let date = |&(year, month, day)| Date { year, month, day };
        days.iter().map(move |day| (date(day), name))
    })
}

impl Said {
    /// Its first day from `from` on, or, `back`, its last until `from`. 29 February may be eight
    /// years off. `None` also for a feast beyond the known ones.
    fn near(self, from: Date, back: bool) -> Option<Date> {
        let (day, month, year) = match self {
            Self::Today => return Some(from),
            // A month without this day is followed by one that has it.
            Self::Nth(day) => {
                return (0..=2).find_map(|n| {
                    let month = from.year * 12 + from.month as i32 - 1 + if back { -n } else { n };
                    let (year, month) = (month.div_euclid(12), month.rem_euclid(12) as u32 + 1);
                    Date::new(year, month, day)
                        .filter(|date| if back { *date <= from } else { *date >= from })
                });
            }
            Self::Feast(which) => {
                let days = feasts(which).map(|(date, _)| date);
                return if back {
                    days.filter(|date| *date <= from).max()
                } else {
                    days.filter(|date| *date >= from).min()
                };
            }
            Self::Day { day, month, year } => (day, month, year),
        };
        if year.is_some() {
            return Date::new(year?, month, day);
        }
        (0..=8).find_map(|n| {
            let year = if back { from.year - n } else { from.year + n };
            Date::new(year, month, day).filter(|d| if back { *d <= from } else { *d >= from })
        })
    }

    /// The one closest to `today`, before or after it.
    fn nearest(self, today: Date) -> Option<Date> {
        let both = [self.near(today, false), self.near(today, true)];
        // The unknown one may be the closer.
        if matches!(self, Self::Feast(_)) && both.contains(&None) {
            return None;
        }
        both.into_iter()
            .flatten()
            .min_by_key(|date| (date.days() - today.days()).abs())
    }

    /// The name of the feast on `date`, when one is meant.
    fn feast(self, date: Date) -> Option<&'static str> {
        let Self::Feast(which) = self else {
            return None;
        };
        feasts(which).find(|(day, _)| *day == date).map(|f| f.1)
    }

    /// `date`, which this is, with the name of a feast.
    fn told_on(self, date: Date, today: Date) -> String {
        match self.feast(date) {
            Some(name) => format!("{} {name}", date.told(today)),
            None => date.told(today),
        }
    }

    fn told(self) -> String {
        match self {
            Self::Today => "Bugün".into(),
            Self::Nth(day) => format!("Ayın {day}. günü"),
            Self::Feast(which) => which.map_or("Bayram", |at| FEASTS[at].0).into(),
            Self::Day { day, month, year } => {
                let year = year.map(|y| format!(" {y}")).unwrap_or_default();
                format!("{day} {}{year}", MONTHS[(month - 1) as usize].0)
            }
        }
    }
}

fn listed(list: &str, word: &str) -> bool {
    list.split(' ').any(|w| w == word)
}

fn is(word: &str, stem: &str) -> bool {
    word.strip_prefix(stem)
        .is_some_and(|end| end.is_empty() || listed(CASES, end))
}

fn whole(value: f64) -> Option<u32> {
    (value.fract() == 0.0 && (0.0..=MAX_DAYS).contains(&value)).then_some(value as u32)
}

/// The number of the month whose name `word` is, in any case.
fn month_of(word: &str) -> Option<u32> {
    let stem = |stems: &str| stems.split(' ').any(|stem| is(word, stem));
    Some(MONTHS.iter().position(|(_, stems)| stem(stems))? as u32 + 1)
}

/// The date `items` begin with, and the rest.
fn date<'a, 'b>(items: &'a [Item<'b>]) -> Option<(Said, &'a [Item<'b>])> {
    match items {
        [Num(day, Case::None), Word(month), rest @ ..] => {
            let day = whole(*day).filter(|day| (1..=31).contains(day))?;
            let month = month_of(month)?;
            let year = match rest {
                [Num(year, _), ..] if (1900.0..=2200.0).contains(year) => {
                    Some(whole(*year)? as i32)
                }
                _ => None,
            };
            let rest = &rest[usize::from(year.is_some())..];
            Some((Said::Day { day, month, year }, rest))
        }
        [Word(word), rest @ ..] if is(word, "bugun") => Some((Said::Today, rest)),
        [Word(word), rest @ ..] => {
            let found = |(name, day, month): &(&str, u32, u32)| {
                let rest = match (name.split_once(' '), rest) {
                    (None, _) if is(word, name) => rest,
                    (Some((first, last)), [Word(second), rest @ ..])
                        if *word == first && is(second, last) =>
                    {
                        rest
                    }
                    _ => return None,
                };
                let (day, month) = (*day, *month);
                let year = None;
                Some((Said::Day { day, month, year }, rest))
            };
            let feast = || match rest {
                _ if is(word, "bayram") => Some((Said::Feast(None), rest)),
                [Word(second), rest @ ..] if is(second, "bayrami") => {
                    let at = FEASTS
                        .iter()
                        .position(|(_, names, _)| listed(names, word))?;
                    Some((Said::Feast(Some(at)), rest))
                }
                _ => None,
            };
            HOLIDAYS.iter().find_map(found).or_else(feast)
        }
        _ => None,
    }
}

/// Folded questions, whole.
const HOW_LONG: &[&str] = &[
    "kac gun",
    "kac gun var",
    "kac gun kaldi",
    "kac gun daha var",
    "daha kac gun var",
    "kac gun eder",
    "kac gundur",
    "ne kadar var",
    "ne kadar kaldi",
    "ne kadar zaman var",
    "ne kadar zaman kaldi",
    "ne kadar sure var",
    "ne kadar sure kaldi",
];
/// Those that ask how long a feast lasts, unless it is said "bayrama".
const LASTS: &[&str] = &["kac gun", "kac gun eder", "kac gundur"];
/// Only of a day gone by.
const HOW_LONG_AGO: &[&str] = &["kac gun gecti", "kac gun gecmis", "kac gun oldu"];
const WHICH_DAY: &[&str] = &[
    "hangi gun",
    "hangi gune denk geliyor",
    "hangi gune geliyor",
    "hangi gune denk gelir",
    "gunlerden ne",
    "gunlerden hangi gun",
    "ne zaman",
];
const WHICH_DAY_WAS: &[&str] = &["hangi gundu", "gunlerden neydi", "hangi gune denk geldi"];
const WHICH_DATE: &[&str] = &[
    "ne",
    "hangi gun",
    "hangi gun olur",
    "gunlerden ne",
    "gunlerden ne olur",
    "ayin kaci",
    "ayin kaci olur",
    "hangi tarih",
    "hangi tarih olur",
    "tarih ne",
    "ne gun",
    "neydi",
    "hangi gundu",
    "gunlerden neydi",
    "ayin kaciydi",
    "hangi tarihti",
];

pub fn answer(items: &[Item], today: Date) -> Option<String> {
    away(items, today)
        .or_else(|| between(items, today))
        .or_else(|| one(items, today))
}

fn joined(items: &[Item]) -> Option<String> {
    let words = items.iter().map(|item| match item {
        Word(word) => Some(*word),
        _ => None,
    });
    Some(words.collect::<Option<Vec<_>>>()?.join(" "))
}

fn day_line(date: Date, today: Date) -> String {
    format!("{} {} günü.", date.told(today), date.weekday())
}

/// "45 gün sonra ne", "3 hafta önce hangi gündü"
fn away(items: &[Item], today: Date) -> Option<String> {
    let [
        Num(count, Case::None),
        Word(unit),
        Word(way @ ("sonra" | "once" | "sonrasi" | "oncesi")),
        rest @ ..,
    ] = items
    else {
        return None;
    };
    let count_days = match *unit {
        "gun" => 1.0,
        "hafta" => 7.0,
        "ay" => 30.0,
        "yil" | "sene" => 365.0,
        _ => return None,
    };
    if !WHICH_DATE.contains(&joined(rest)?.as_str()) || count.fract() != 0.0 {
        return None;
    }
    if count * count_days > MAX_DAYS {
        return Some("Bu kadar uzak bir günü söyleyemem.".into());
    }
    let count = *count as i32 * if way.starts_with("son") { 1 } else { -1 };
    let date = match *unit {
        "gun" | "hafta" => Date::from_days(today.days() + i64::from(count) * count_days as i64),
        "ay" => today.after_months(count)?,
        _ => today.after_months(count * 12)?,
    };
    Some(day_line(date, today))
}

fn missing(said: Said) -> String {
    let told = said.told();
    match said {
        Said::Feast(None) => "Sorduğun bayramın tarihini bilmiyorum.".into(),
        Said::Feast(_) => format!("Sorduğun {told}'nın tarihini bilmiyorum."),
        _ => format!("{told} diye bir gün yok."),
    }
}

/// "3 Mart ile 10 Mayıs arası kaç gün", "bugünden 1 Mayıs'a kaç gün var"
fn between(items: &[Item], today: Date) -> Option<String> {
    let (first, rest) = date(items)?;
    let (joined_by, rest) = match rest {
        [Word("ile" | "ve"), rest @ ..] => (true, rest),
        _ => (false, rest),
    };
    let (second, rest) = date(rest)?;
    let question = joined(rest)?;
    let question = match question.split_once(' ') {
        Some(("arasi" | "arasinda", question)) if joined_by => question,
        _ if !joined_by => &question,
        _ => return None,
    };
    let until_today = matches!(second, Said::Today);
    if !HOW_LONG.contains(&question) && !(until_today && HOW_LONG_AGO.contains(&question)) {
        return None;
    }
    // "20 Aralık ile bugün" goes either way, "1 Ocak'tan bugüne" only back. Before a
    // year said only at the end comes the last one: "3 Mart ile 10 Mayıs 2026" is that March.
    let from = match (first, second) {
        (Said::Day { year: None, .. } | Said::Feast(_), Said::Day { year: Some(_), .. }) => {
            let Some(to) = second.near(today, false) else {
                return Some(missing(second));
            };
            match first {
                // Beyond the known feasts the last of them need not be the one before `to`.
                Said::Feast(_) => first.near(to, false).and_then(|_| first.near(to, true)),
                // "1 Mayıs'tan 1 Mayıs 2027'ye" is a year, not nothing.
                _ => first.near(Date::from_days(to.days() - 1), true),
            }
        }
        _ if until_today && joined_by => first.nearest(today),
        _ => first.near(today, until_today),
    };
    let Some(from) = from else {
        return Some(missing(first));
    };
    let to = match (first, second) {
        (_, Said::Today) => Some(today),
        (Said::Today, second) if joined_by => second.nearest(today),
        (_, second) => second.near(from, false),
    };
    let Some(to) = to else {
        return Some(missing(second));
    };
    let days = (to.days() - from.days()).abs();
    let (from, to) = (first.told_on(from, today), second.told_on(to, today));
    Some(format!("{from} ile {to} arası {days} gün."))
}

/// "yılbaşına kaç gün var", "29 Ekim hangi gün"
fn one(items: &[Item], today: Date) -> Option<String> {
    // "kaç gün kaldı yılbaşına"
    let at = items
        .iter()
        .enumerate()
        .find_map(|(at, _)| Some((at, date(&items[at..])?)));
    let (at, (said, rest)) = at?;
    if at > 0 && !rest.is_empty() {
        return None;
    }
    let question = joined(if at > 0 { &items[..at] } else { rest })?;
    let question = question.as_str();
    let was = WHICH_DAY_WAS.contains(&question);
    let long = HOW_LONG.contains(&question);
    if !(was || long || WHICH_DAY.contains(&question)) || matches!(said, Said::Today) {
        return None;
    }
    if matches!(said, Said::Feast(_)) && LASTS.contains(&question) {
        let last = items[..items.len() - rest.len()].last();
        if !matches!(last, Some(Word("bayrama" | "bayramina"))) {
            return None;
        }
    }
    let Some(date) = said.near(today, was) else {
        return Some(missing(said));
    };
    if let Some(name) = said.feast(date) {
        let line = day_line(date, today);
        return Some(match date.days() - today.days() {
            _ if !long => format!("{name} {line}"),
            0 => format!("Bugün {name}'nın ilk günü."),
            days => format!("{name}'na {days} gün var: {line}"),
        });
    }
    if !long {
        return Some(day_line(date, today));
    }
    let days = date.days() - today.days();
    let (told, weekday) = (date.told(today), date.weekday());
    Some(match days {
        0 => format!("Bugün {told}."),
        1.. => format!("{told} {weekday} gününe {days} gün var."),
        _ => format!("{told} {weekday} gününün üzerinden {} gün geçti.", -days),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{TODAY, told};

    #[test]
    fn days_and_dates_go_both_ways() {
        for days in -200_000..200_000 {
            let date = Date::from_days(days);
            assert_eq!(date.days(), days);
        }
        assert_eq!(TODAY.weekday(), "Çarşamba");
        assert_eq!(Date::new(2028, 2, 29).map(Date::weekday), Some("Salı"));
        for (year, month, day) in [(2027, 2, 29), (2026, 4, 31), (2026, 13, 1), (2026, 1, 0)] {
            assert_eq!(Date::new(year, month, day), None);
        }
    }

    #[test]
    fn questions_about_dates_are_answered() {
        for (sentence, answer) in [
            (
                "yılbaşına kaç gün var",
                "1 Ocak 2027 Cuma gününe 9 gün var.",
            ),
            (
                "Yılbaşı'na kaç gün kaldı?",
                "1 Ocak 2027 Cuma gününe 9 gün var.",
            ),
            (
                "kaç gün kaldı yılbaşına",
                "1 Ocak 2027 Cuma gününe 9 gün var.",
            ),
            (
                "yeni yıla kaç gün var",
                "1 Ocak 2027 Cuma gününe 9 gün var.",
            ),
            (
                "31 Aralık'a kaç gün var",
                "31 Aralık Perşembe gününe 8 gün var.",
            ),
            ("23 Aralık'a kaç gün var", "Bugün 23 Aralık."),
            ("29 Ekim hangi gün", "29 Ekim 2027 Cuma günü."),
            ("29 Ekim hangi gündü", "29 Ekim Perşembe günü."),
            (
                "29 Ekim 2026'ya kaç gün var",
                "29 Ekim Perşembe gününün üzerinden 55 gün geçti.",
            ),
            ("Cumhuriyet Bayramı ne zaman", "29 Ekim 2027 Cuma günü."),
            (
                "on dokuz mayıs hangi güne denk geliyor",
                "19 Mayıs 2027 Çarşamba günü.",
            ),
            ("1 ocağa kaç gün var", "1 Ocak 2027 Cuma gününe 9 gün var."),
            ("29 Şubat hangi gün", "29 Şubat 2028 Salı günü."),
            ("31 Nisan hangi gün", "31 Nisan diye bir gün yok."),
            ("29 Şubat 2027 hangi gün", "29 Şubat 2027 diye bir gün yok."),
            ("45 gün sonra ne", "6 Şubat 2027 Cumartesi günü."),
            ("45 gün sonra günlerden ne?", "6 Şubat 2027 Cumartesi günü."),
            ("iki hafta önce hangi gündü", "9 Aralık Çarşamba günü."),
            ("2 ay sonra ayın kaçı", "23 Şubat 2027 Salı günü."),
            ("1 yıl önce hangi gündü", "23 Aralık 2025 Salı günü."),
            (
                "1 milyon gün sonra ne",
                "Bu kadar uzak bir günü söyleyemem.",
            ),
            (
                "3 Mart ile 10 Mayıs arası kaç gün",
                "3 Mart 2027 ile 10 Mayıs 2027 arası 68 gün.",
            ),
            ("3 Mart'la 10 Mayıs arası kaç gün", ""),
            (
                "29 Ekim ile 1 Ocak arasında kaç gün var",
                "29 Ekim 2027 ile 1 Ocak 2028 arası 64 gün.",
            ),
            (
                "bugün ile 1 Ocak arası kaç gün",
                "23 Aralık ile 1 Ocak 2027 arası 9 gün.",
            ),
            (
                "bugünden 1 Ocak'a kaç gün var",
                "23 Aralık ile 1 Ocak 2027 arası 9 gün.",
            ),
        ] {
            let answer = (!answer.is_empty()).then(|| answer.to_owned());
            assert_eq!(told(sentence), answer, "{sentence}");
        }
        for (sentence, answer) in [
            (
                "20 Aralık ile bugün arası kaç gün",
                "20 Aralık ile 23 Aralık arası 3 gün.",
            ),
            (
                "bugün ile 20 Aralık arasında kaç gün var",
                "23 Aralık ile 20 Aralık arası 3 gün.",
            ),
            (
                "bugünden 20 Aralık'a kaç gün var",
                "23 Aralık ile 20 Aralık 2027 arası 362 gün.",
            ),
            (
                "1 Ocak'tan bugüne kaç gün geçti",
                "1 Ocak ile 23 Aralık arası 356 gün.",
            ),
            ("23 Aralık hangi gündü", "23 Aralık Çarşamba günü."),
            // A year behind the second date only: the first is the last one before it.
            (
                "1 Ocak'tan 1 Ocak 2028'e kaç gün var",
                "1 Ocak 2027 ile 1 Ocak 2028 arası 365 gün.",
            ),
            (
                "Ramazan Bayramı ile 1 Ocak 2040 arası kaç gün",
                "Sorduğun Ramazan Bayramı'nın tarihini bilmiyorum.",
            ),
            (
                "3 Mart ile 10 Mayıs 2026 arası kaç gün",
                "3 Mart ile 10 Mayıs arası 68 gün.",
            ),
            (
                "1 Ocak'tan 31 Aralık 2030'a kaç gün var",
                "1 Ocak 2030 ile 31 Aralık 2030 arası 364 gün.",
            ),
            (
                "29 Ekim ile 1 Ocak 2027 arası kaç gün",
                "29 Ekim ile 1 Ocak 2027 arası 64 gün.",
            ),
            (
                "Kurban Bayramı ile 29 Ekim 2026 arası kaç gün",
                "27 Mayıs Kurban Bayramı ile 29 Ekim arası 155 gün.",
            ),
            (
                "bugün ile 1 Mart 2028 arası kaç gün",
                "23 Aralık ile 1 Mart 2028 arası 434 gün.",
            ),
            (
                "31 Nisan ile 10 Mayıs 2026 arası kaç gün",
                "31 Nisan diye bir gün yok.",
            ),
            (
                "3 Mart ile 31 Nisan 2026 arası kaç gün",
                "31 Nisan 2026 diye bir gün yok.",
            ),
        ] {
            assert_eq!(told(sentence).as_deref(), Some(answer), "{sentence}");
        }
        for musing in [
            "bayram kaç gün",
            "Kurban Bayramı kaç gün",
            "ramazana kaç gün var",
        ] {
            assert_eq!(told(musing), None, "{musing}");
        }
        for musing in ["10 yıl sonra ne olur", "bugünden 1 Ocak'a kaç gün geçti"] {
            assert_eq!(told(musing), None, "{musing}");
        }
        let end = Date::new(2027, 1, 31).unwrap();
        assert_eq!(end.after_months(1), Date::new(2027, 2, 28));
        assert_eq!(end.after_months(-2), Date::new(2026, 11, 30));
    }

    #[test]
    fn the_religious_holidays_are_told_as_far_as_they_are_known() {
        let on = |year, month, day| Date::new(year, month, day).unwrap();
        let ramazan = "Ramazan Bayramı'na 76 gün var: 9 Mart 2027 Salı günü.";
        let kurban = "Kurban Bayramı'na 144 gün var: 16 Mayıs 2027 Pazar günü.";
        for (sentence, today, line) in [
            ("kurban bayramına kaç gün var", TODAY, kurban),
            ("Kurban Bayramı'na kaç gün kaldı?", TODAY, kurban),
            ("kurban bayramina kac gun var", TODAY, kurban),
            ("kaç gün kaldı kurban bayramına", TODAY, kurban),
            ("kurban bayramına kaç gün", TODAY, kurban),
            ("ramazan bayramına ne kadar kaldı", TODAY, ramazan),
            ("şeker bayramına kaç gün var", TODAY, ramazan),
            ("bayrama kaç gün var", TODAY, ramazan),
            ("bayrama kaç gün", TODAY, ramazan),
            (
                "bayrama kaç gün var",
                on(2027, 3, 10),
                "Kurban Bayramı'na 67 gün var: 16 Mayıs Pazar günü.",
            ),
            (
                "bayrama kaç gün var",
                on(2027, 3, 9),
                "Bugün Ramazan Bayramı'nın ilk günü.",
            ),
            (
                "ramazan bayramı ne zaman",
                TODAY,
                "Ramazan Bayramı 9 Mart 2027 Salı günü.",
            ),
            (
                "ramazan bayramı hangi gün",
                TODAY,
                "Ramazan Bayramı 9 Mart 2027 Salı günü.",
            ),
            (
                "bayram ne zaman",
                TODAY,
                "Ramazan Bayramı 9 Mart 2027 Salı günü.",
            ),
            (
                "kurban bayramı hangi gündü",
                TODAY,
                "Kurban Bayramı 27 Mayıs Çarşamba günü.",
            ),
            // Twice in one year.
            (
                "ramazan bayramı ne zaman",
                on(2033, 1, 3),
                "Ramazan Bayramı 23 Aralık Cuma günü.",
            ),
            (
                "bugünden kurban bayramına kaç gün var",
                TODAY,
                "23 Aralık ile 16 Mayıs 2027 Kurban Bayramı arası 144 gün.",
            ),
            (
                "ramazan bayramı ile kurban bayramı arası kaç gün",
                TODAY,
                "9 Mart 2027 Ramazan Bayramı ile 16 Mayıs 2027 Kurban Bayramı arası 68 gün.",
            ),
            (
                "ramazan bayramı ne zaman",
                on(2035, 12, 1),
                "Ramazan Bayramı 1 Aralık Cumartesi günü.",
            ),
            (
                "ramazan bayramı ne zaman",
                on(2035, 12, 2),
                "Sorduğun Ramazan Bayramı'nın tarihini bilmiyorum.",
            ),
            (
                "kurban bayramına kaç gün var",
                on(2035, 2, 19),
                "Sorduğun Kurban Bayramı'nın tarihini bilmiyorum.",
            ),
            (
                "bugün ile kurban bayramı arası kaç gün",
                on(2035, 12, 10),
                "Sorduğun Kurban Bayramı'nın tarihini bilmiyorum.",
            ),
            (
                "bayrama kaç gün var",
                on(2036, 1, 1),
                "Sorduğun bayramın tarihini bilmiyorum.",
            ),
            (
                "kurban bayramı hangi gündü",
                on(2026, 1, 1),
                "Sorduğun Kurban Bayramı'nın tarihini bilmiyorum.",
            ),
        ] {
            let said = crate::ask(sentence, today);
            assert_eq!(said, Some(crate::Ask::Answer(line.into())), "{sentence}");
        }
        for (_, _, days) in FEASTS {
            assert!(days.is_sorted());
            for &(year, month, day) in days {
                assert!(Date::new(year, month, day).is_some());
            }
        }
    }

    #[test]
    fn a_phrase_is_a_day_only_when_all_of_it_is() {
        let ahead = |phrase: &str| crate::day(phrase)?.ahead(TODAY.days());
        for (phrase, days) in [
            ("29 aralıkta", 6),
            ("yirmi dokuz aralık", 6),
            ("29 Aralık 2025", -359),
            ("Yılbaşı'nda", 9),
            ("yeni yılda", 9),
            ("Kurban Bayramı'nda", 144),
            ("29'unda", 6),
            ("29'una", 6),
            ("ayın 29'u", 6),
            ("ayın 23'ü", 0),
            ("ayın 22'sinde", 30),
            ("ayın dördünde", 12),
            ("yirmi altısında", 3),
            ("ocağın 6'sı", 14),
            ("Aralık ayının yirmi dokuzunda", 6),
        ] {
            assert_eq!(ahead(phrase), Some(days), "{phrase}");
        }
        for phrase in [
            "",
            "bugün",
            "bayramda",
            "aralıkta",
            "29",
            "bana 29 aralıkta",
            "29 aralıkta hava",
            "31 nisan",
            "31'i nisanın",
            "nisanın 31'i",
            "ayın 32'si",
            "ayın 0'ı",
            "ayın 9999999999'unda",
            "birinde",
            "altısında",
            "5'i",
            "50'si",
            "3'ün",
            "29'da",
            "8'de",
            "ayın 29'unda hava",
        ] {
            assert_eq!(ahead(phrase), None, "{phrase}");
        }
        // In January, February has no 30th.
        let last = Date::new(2027, 1, 31).unwrap();
        let next = Said::Nth(30).near(last, false);
        assert_eq!(next, Date::new(2027, 3, 30));
        assert_eq!(Said::Nth(31).near(last, true), Some(last));
        assert_eq!(crate::day(&format!("29 aralık{}", " ".repeat(200))), None);
    }
}
