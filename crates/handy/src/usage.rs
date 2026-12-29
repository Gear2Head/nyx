//! Screen time: seconds in front, per app and per day. Kept in one file on this computer, never
//! sent anywhere.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Period, names};

/// Days kept, today among them.
const KEPT: i64 = 90;
/// Apps counted apart in one day; the rest of the day goes under [`OTHER`].
const MAX_APPS: usize = 200;
const OTHER: &str = "diğer";
const WEEKDAYS: [&str; 7] = [
    "Pazartesi",
    "Salı",
    "Çarşamba",
    "Perşembe",
    "Cuma",
    "Cumartesi",
    "Pazar",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    /// Counting; off until the user turns it on.
    pub on: bool,
    /// Days since 1970, then seconds by app.
    pub days: BTreeMap<i64, BTreeMap<String, u64>>,
}

/// Days since 1970 of a date of the Gregorian calendar.
pub fn day_number(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let month = i64::from(month);
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    of_era * 365 + of_era / 4 - of_era / 100 + of_year + era * 146_097 - 719_468
}

/// The name an app is kept under: its program's file name without ".exe".
pub fn app_name(exe: &str) -> String {
    let lower = exe.to_lowercase();
    names::spoken(lower.strip_suffix(".exe").unwrap_or(&lower))
}

impl Usage {
    /// Adds `seconds` of `app` on `today` and drops the days too old to keep.
    pub fn add(&mut self, today: i64, app: &str, seconds: u64) {
        self.days.retain(|day, _| *day > today - KEPT);
        let apps = self.days.entry(today).or_default();
        let app = if apps.contains_key(app) || apps.len() < MAX_APPS {
            app
        } else {
            OTHER
        };
        *apps.entry(app.to_owned()).or_default() += seconds;
    }

    /// The answer to a question about `period`, of one `app` or all.
    /// The most used apps of the last `days` days with their seconds, the longest first.
    pub fn top(&self, today: i64, days: i64) -> Vec<(String, u64)> {
        let mut apps: BTreeMap<&str, u64> = BTreeMap::new();
        for (_, day) in self.days.range(today - days + 1..=today) {
            for (name, seconds) in day {
                *apps.entry(name).or_default() += seconds;
            }
        }
        let mut top: Vec<(String, u64)> = apps
            .into_iter()
            .map(|(name, s)| (name.to_owned(), s))
            .collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top
    }

    pub fn report(&self, today: i64, period: Period, app: Option<&str>) -> String {
        let (from, to, when) = match period {
            Period::Today => (today, today, "Bugün"),
            Period::Yesterday => (today - 1, today - 1, "Dün"),
            Period::Week => (today - 6, today, "Son yedi günde"),
        };
        let mut apps: BTreeMap<&str, u64> = BTreeMap::new();
        for (_, day) in self.days.range(from..=to) {
            for (name, seconds) in day {
                *apps.entry(name).or_default() += seconds;
            }
        }
        if let Some(said) = app {
            let known: Vec<&str> = apps.keys().copied().collect();
            let fits = match names::pick(said, &known) {
                names::Pick::One(i) => vec![i],
                names::Pick::Many(all) => all,
                names::Pick::None => {
                    return format!("{when} «{}» için kayıt yok.", names::spoken(said));
                }
            };
            let seconds = fits.iter().map(|&i| apps[known[i]]).sum();
            return format!("{when} {}: {}.", names::spoken(said), span(seconds));
        }
        let total: u64 = apps.values().sum();
        if total == 0 {
            return format!("{when} için ekran süresi kaydı yok.");
        }
        let mut top: Vec<(&str, u64)> = apps.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let top: Vec<String> = top
            .iter()
            .take(3)
            .map(|(name, seconds)| format!("{name} {}", span(*seconds)))
            .collect();
        let mut out = format!(
            "{when} ekran süren {}. En çok: {}.",
            span(total),
            top.join(", ")
        );
        if period == Period::Week {
            let by_day: Vec<String> = self
                .days
                .range(from..=to)
                .map(|(day, apps)| {
                    // Day 0 was a Thursday.
                    let weekday = WEEKDAYS[(day + 3).rem_euclid(7) as usize];
                    format!("{weekday} {}", span(apps.values().sum()))
                })
                .collect();
            out.push_str(&format!(" Günler: {}.", by_day.join(", ")));
        }
        out
    }
}

/// "2 saat 5 dakika"
fn span(seconds: u64) -> String {
    let minutes = seconds / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "1 dakikadan az".to_owned(),
        (0, m) => format!("{m} dakika"),
        (h, 0) => format!("{h} saat"),
        (h, m) => format!("{h} saat {m} dakika"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_numbered_as_the_calendar_goes() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2000, 3, 1), 11_017);
        assert_eq!(day_number(2026, 12, 25), 20_812);
        assert_eq!(day_number(2027, 1, 1) - day_number(2026, 12, 31), 1);
    }

    #[test]
    fn time_adds_up_by_app_and_day_and_old_days_go() {
        let today = day_number(2026, 12, 25);
        let mut usage = Usage::default();
        usage.add(today - KEPT, "eski", 60);
        usage.add(today - 1, &app_name("Chrome.exe"), 3600);
        usage.add(today, "chrome", 120);
        usage.add(today, "code", 7500);
        assert_eq!(usage.days.len(), 2);
        assert_eq!(
            usage.report(today, Period::Today, None),
            "Bugün ekran süren 2 saat 7 dakika. En çok: code 2 saat 5 dakika, chrome 2 dakika."
        );
        assert_eq!(
            usage.report(today, Period::Yesterday, Some("chrome")),
            "Dün chrome: 1 saat."
        );
        assert_eq!(
            usage.report(today, Period::Today, Some("steam")),
            "Bugün «steam» için kayıt yok."
        );
        let week = usage.report(today, Period::Week, None);
        assert!(
            week.ends_with("Günler: Perşembe 1 saat, Cuma 2 saat 7 dakika."),
            "{week}"
        );
        assert_eq!(
            Usage::default().report(today, Period::Today, None),
            "Bugün için ekran süresi kaydı yok."
        );
    }

    #[test]
    fn a_day_holds_a_bounded_number_of_apps() {
        let mut usage = Usage::default();
        for i in 0..MAX_APPS + 5 {
            usage.add(1, &format!("app{i}"), 1);
        }
        assert_eq!(usage.days[&1].len(), MAX_APPS + 1);
        assert_eq!(usage.days[&1][OTHER], 5);
    }
}
