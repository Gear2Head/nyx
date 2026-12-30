//! How Nyx says moments, rules and lists in Turkish.

use crate::{
    repeat::{Every, Repeat},
    store::Due,
    time::{Wall, Zone, weekday},
};

const MONTHS: [&str; 12] = [
    "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim",
    "Kasım", "Aralık",
];
const WEEKDAYS: [&str; 7] = [
    "pazartesi",
    "salı",
    "çarşamba",
    "perşembe",
    "cuma",
    "cumartesi",
    "pazar",
];
/// The most items one list names, and the most reminders to tell at once.
pub const MAX_ITEMS: usize = 5;
/// A named item is cut to this many characters.
const ITEM_CHARS: usize = 80;

/// "'da", "'de", "'ta" or "'te" as `n` (0 to 59) is said: "10'da", "5'te".
fn at(n: i64) -> &'static str {
    match (n % 10, n / 10) {
        (0, 2 | 5) | (1 | 2 | 7 | 8, _) => "'de",
        (0, 4) => "'ta",
        (3..=5, _) => "'te",
        // sıfır, on, otuz, altı, dokuz
        _ => "'da",
    }
}

/// "15'inde", "6'sında": on that day of the month.
fn on(day: u8) -> String {
    let end = match (day % 10, day / 10) {
        (1 | 5 | 8, _) => "'inde",
        (2 | 7, _) | (0, 2) => "'sinde",
        (3 | 4, _) => "'ünde",
        (6, _) => "'sında",
        // dokuz, on, otuz
        _ => "'unda",
    };
    format!("{day}{end}")
}

/// "Aralık'ta", "Ekim'de"
fn in_month(month: u8) -> String {
    let end = match month {
        1..=3 | 5 | 8 | 12 => "'ta",
        9 | 10 => "'de",
        _ => "'da",
    };
    format!("{}{end}", month_name(month.into()))
}

fn month_name(month: i64) -> &'static str {
    usize::try_from(month - 1)
        .ok()
        .and_then(|m| MONTHS.get(m))
        .copied()
        .unwrap_or_default()
}

/// "10:00'da", "14:30'da", "07:00'de": the ending goes with the number said last.
fn clock(hour: i64, minute: i64) -> String {
    let last = if minute == 0 { hour } else { minute };
    format!("{hour:02}:{minute:02}{}", at(last))
}

/// "bugün", "yarın", "cuma günü" within the week, else "25 Aralık", with its year when that is
/// another one.
fn day_name(day: Wall, today: Wall) -> String {
    let (year, month, of_month) = day.date();
    match day.day() - today.day() {
        -1 => "dün".to_owned(),
        0 => "bugün".to_owned(),
        1 => "yarın".to_owned(),
        2..=6 => format!("{} günü", WEEKDAYS[weekday(day.day()) as usize]),
        _ if year == today.date().0 => format!("{of_month} {}", month_name(month)),
        _ => format!("{of_month} {} {year}", month_name(month)),
    }
}

/// "yarın saat 10:00'da"
pub fn when(moment: i64, now: i64, zone: &Zone) -> String {
    let (at, now) = (zone.wall(moment), zone.wall(now));
    let (hour, minute, _) = at.clock();
    format!("{} saat {}", day_name(at, now), clock(hour, minute))
}

/// "her gün saat 08:00'de", "hafta içi her gün saat 07:00'de", "her ayın 15'inde saat 09:00'da"
pub fn every(repeat: &Repeat) -> String {
    let days = match repeat.every {
        Every::Days(0x7F) => "her gün".to_owned(),
        Every::Days(0x1F) => "hafta içi her gün".to_owned(),
        Every::Days(0x60) => "her hafta sonu".to_owned(),
        Every::Days(mask) => {
            let days: Vec<&str> = (0..7)
                .filter(|d| mask >> d & 1 == 1)
                .map(|d| WEEKDAYS[d])
                .collect();
            format!("her {}", joined(&days))
        }
        Every::Month(31) => "her ayın son günü".to_owned(),
        Every::Month(day) => format!("her ayın {}", on(day)),
        Every::Year(month, day) => format!("her yıl {day} {}", in_month(month)),
    };
    format!(
        "{days} saat {}",
        clock(repeat.hour.into(), repeat.minute.into())
    )
}

/// One line of a list.
#[derive(Clone, Copy, Debug)]
pub struct Item<'a> {
    /// `None` for something that takes the whole day.
    pub at: Option<i64>,
    pub text: &'a str,
}

/// "bugün 3 işin var: 10:00'da toplantı, 14:30'da dişçi ve 19:00'da ilaç". `span` is what was
/// asked about ("bugün", "yarın", "bu hafta"); with items on more than one day each says its
/// own. Items are named in the order given.
pub fn list(span: &str, items: &[Item<'_>], now: i64, zone: &Zone) -> String {
    if items.is_empty() {
        return format!("{span} bir işin yok");
    }
    let mut days = items
        .iter()
        .filter_map(|i| i.at)
        .map(|at| zone.wall(at).day());
    let first = days.next();
    let one_day = days.all(|day| Some(day) == first);
    let mut lines: Vec<String> = items
        .iter()
        .take(MAX_ITEMS)
        .map(|item| {
            let text = short(item.text);
            match item.at {
                None => format!("bütün gün {text}"),
                Some(at) if one_day => {
                    let (hour, minute, _) = zone.wall(at).clock();
                    format!("{} {text}", clock(hour, minute))
                }
                Some(at) => format!("{} {text}", when(at, now, zone)),
            }
        })
        .collect();
    if items.len() > MAX_ITEMS {
        lines.push(format!("{} iş daha", items.len() - MAX_ITEMS));
    }
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    format!("{span} {} işin var: {}", items.len(), joined(&lines))
}

/// "yapılacaklar listende 2 iş var: süt almayı ve fatura öde"; items in the order given.
pub fn todos(texts: &[&str]) -> String {
    if texts.is_empty() {
        return "yapılacaklar listen boş".to_owned();
    }
    format!(
        "yapılacaklar listende {} iş var: {}",
        texts.len(),
        named(texts)
    )
}

/// "önceki günlerden 2 iş kaldı: süt almayı ve fatura öde"; some to-dos, in the order given.
pub fn left_over(texts: &[&str]) -> String {
    format!(
        "önceki günlerden {} iş kaldı: {}",
        texts.len(),
        named(texts)
    )
}

/// The first of `texts`, and how many more there are.
fn named(texts: &[&str]) -> String {
    let mut lines: Vec<String> = texts.iter().take(MAX_ITEMS).map(|t| short(t)).collect();
    if texts.len() > MAX_ITEMS {
        lines.push(format!("{} iş daha", texts.len() - MAX_ITEMS));
    }
    joined(&lines.iter().map(String::as_str).collect::<Vec<_>>())
}

/// "listene ekledim: süt ve ekmek", then what did not go on it.
pub fn added(kept: &[&str], left: &[&str]) -> String {
    let mut said = format!("listene ekledim: {}", named(kept));
    if !left.is_empty() {
        said += &format!(". Şunları ekleyemedim: {}", named(left));
    }
    said
}

/// "hatırlatmamı istemiştin: toplantıyı", or all that came at once; a missed one says when it was.
/// Only [`MAX_ITEMS`] are named, so give no more.
pub fn alert(due: &[Due], now: i64, zone: &Zone) -> String {
    let lines: Vec<String> = due
        .iter()
        .take(MAX_ITEMS)
        .map(|d| {
            let text = short(&d.reminder.text);
            if d.missed {
                format!("{} {text}", when(d.reminder.moment, now, zone))
            } else {
                text
            }
        })
        .collect();
    let head = match (due.len(), due.iter().all(|d| d.missed)) {
        (1, true) => "bir hatırlatmayı kaçırdın".to_owned(),
        (n, true) => format!("{n} hatırlatmayı kaçırdın"),
        (1, false) => "hatırlatmamı istemiştin".to_owned(),
        (n, false) => format!("{n} hatırlatman var"),
    };
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    format!("{head}: {}", joined(&lines))
}

/// "a, b ve c"
fn joined(parts: &[&str]) -> String {
    match parts {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [most @ .., last] => format!("{} ve {last}", most.join(", ")),
    }
}

fn short(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return "adsız bir iş".to_owned();
    }
    let mut cut: String = text.chars().take(ITEM_CHARS).collect();
    if cut.len() < text.len() {
        cut.push('…');
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::tests::{istanbul, wall};

    #[test]
    fn the_endings_go_with_the_number_as_said() {
        for (hour, minute, said) in [
            (0, 0, "00:00'da"),
            (1, 0, "01:00'de"),
            (2, 0, "02:00'de"),
            (3, 0, "03:00'te"),
            (4, 0, "04:00'te"),
            (5, 0, "05:00'te"),
            (6, 0, "06:00'da"),
            (7, 0, "07:00'de"),
            (8, 0, "08:00'de"),
            (9, 0, "09:00'da"),
            (10, 0, "10:00'da"),
            (13, 0, "13:00'te"),
            (20, 0, "20:00'de"),
            (14, 5, "14:05'te"),
            (14, 10, "14:10'da"),
            (14, 20, "14:20'de"),
            (14, 30, "14:30'da"),
            (14, 40, "14:40'ta"),
            (14, 50, "14:50'de"),
            (14, 56, "14:56'da"),
        ] {
            assert_eq!(clock(hour, minute), said);
        }
        let days: Vec<String> = (1..=31).map(on).collect();
        assert_eq!(
            days.join(" "),
            "1'inde 2'sinde 3'ünde 4'ünde 5'inde 6'sında 7'sinde 8'inde 9'unda 10'unda 11'inde \
             12'sinde 13'ünde 14'ünde 15'inde 16'sında 17'sinde 18'inde 19'unda 20'sinde 21'inde \
             22'sinde 23'ünde 24'ünde 25'inde 26'sında 27'sinde 28'inde 29'unda 30'unda 31'inde"
        );
        let months: Vec<String> = (1..=12).map(in_month).collect();
        assert_eq!(
            months.join(" "),
            "Ocak'ta Şubat'ta Mart'ta Nisan'da Mayıs'ta Haziran'da Temmuz'da Ağustos'ta Eylül'de \
             Ekim'de Kasım'da Aralık'ta"
        );
    }

    #[test]
    fn moments_are_named_from_today() {
        let zone = istanbul();
        let now = zone.utc(wall(2026, 12, 22, 15, 0));
        for (at, said) in [
            (wall(2026, 12, 22, 19, 30), "bugün saat 19:30'da"),
            (wall(2026, 12, 21, 19, 0), "dün saat 19:00'da"),
            (wall(2026, 12, 23, 10, 0), "yarın saat 10:00'da"),
            (wall(2026, 12, 25, 14, 30), "cuma günü saat 14:30'da"),
            (wall(2026, 12, 28, 9, 0), "pazartesi günü saat 09:00'da"),
            (wall(2026, 12, 29, 9, 0), "29 Aralık saat 09:00'da"),
            (wall(2027, 1, 15, 9, 0), "15 Ocak 2027 saat 09:00'da"),
        ] {
            assert_eq!(when(zone.utc(at), now, &zone), said);
        }
    }

    #[test]
    fn rules_are_said() {
        for (days, hour, minute, said) in [
            (Every::Days(0x7F), 8, 0, "her gün saat 08:00'de"),
            (Every::Days(0x1F), 7, 0, "hafta içi her gün saat 07:00'de"),
            (Every::Days(0x60), 10, 15, "her hafta sonu saat 10:15'te"),
            (Every::Days(1 << 4), 18, 30, "her cuma saat 18:30'da"),
            (
                Every::Days(0b10101),
                18,
                0,
                "her pazartesi, çarşamba ve cuma saat 18:00'de",
            ),
            (Every::Month(15), 9, 0, "her ayın 15'inde saat 09:00'da"),
            (Every::Month(31), 9, 0, "her ayın son günü saat 09:00'da"),
            (
                Every::Year(12, 25),
                9,
                0,
                "her yıl 25 Aralık'ta saat 09:00'da",
            ),
        ] {
            let repeat = Repeat {
                every: days,
                hour,
                minute,
            };
            assert_eq!(every(&repeat), said);
        }
    }

    #[test]
    fn what_is_due_is_told_together() {
        let zone = istanbul();
        let now = zone.utc(wall(2026, 12, 22, 10, 0));
        let due = |text: &str, moment, missed| Due {
            alert: 1,
            reminder: crate::Reminder {
                id: 1,
                text: text.to_owned(),
                moment,
                repeat: None,
                created: 0,
            },
            missed,
        };
        let meeting = due("toplantıyı", now, false);
        let bill = due("faturayı", zone.utc(wall(2026, 12, 21, 19, 0)), true);
        let say = |due: &[Due]| alert(due, now, &zone);
        assert_eq!(
            say(std::slice::from_ref(&meeting)),
            "hatırlatmamı istemiştin: toplantıyı"
        );
        assert_eq!(
            say(std::slice::from_ref(&bill)),
            "bir hatırlatmayı kaçırdın: dün saat 19:00'da faturayı"
        );
        assert_eq!(
            say(&[bill, meeting]),
            "2 hatırlatman var: dün saat 19:00'da faturayı ve toplantıyı"
        );
    }

    #[test]
    fn the_to_do_list_is_said() {
        assert_eq!(todos(&[]), "yapılacaklar listen boş");
        assert_eq!(
            todos(&["süt almayı", "fatura öde"]),
            "yapılacaklar listende 2 iş var: süt almayı ve fatura öde"
        );
        assert!(todos(&["süt"; 8]).ends_with("süt ve 3 iş daha"));
    }

    #[test]
    fn lists() {
        let zone = istanbul();
        let now = zone.utc(wall(2026, 12, 22, 8, 0));
        let item = |d, h, min, text| Item {
            at: Some(zone.utc(wall(2026, 12, d, h, min))),
            text,
        };
        let day = [
            item(22, 10, 0, "toplantı"),
            item(22, 14, 30, "dişçi"),
            item(22, 19, 0, "ilaç"),
        ];
        let say = |span: &str, items: &[Item<'_>]| list(span, items, now, &zone);
        assert_eq!(
            say("bugün", &day),
            "bugün 3 işin var: 10:00'da toplantı, 14:30'da dişçi ve 19:00'da ilaç"
        );
        assert_eq!(
            say("bugün", &day[..1]),
            "bugün 1 işin var: 10:00'da toplantı"
        );
        assert_eq!(say("yarın", &[]), "yarın bir işin yok");
        assert_eq!(
            say(
                "bu hafta",
                &[item(23, 10, 0, "toplantı"), item(25, 14, 30, " ")]
            ),
            "bu hafta 2 işin var: yarın saat 10:00'da toplantı ve cuma günü saat 14:30'da adsız \
             bir iş"
        );
        let holiday = Item {
            at: None,
            text: "tatil",
        };
        assert_eq!(
            say("bugün", &[holiday, day[1]]),
            "bugün 2 işin var: bütün gün tatil ve 14:30'da dişçi"
        );
        let many = [day[0]; 8];
        assert!(say("bugün", &many).ends_with("10:00'da toplantı ve 3 iş daha"));
        let long = "ç".repeat(200);
        let said = say("bugün", &[item(22, 10, 0, &long)]);
        assert!(said.ends_with("ç…") && said.chars().count() < 130);
    }
}
