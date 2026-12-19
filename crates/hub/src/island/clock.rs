//! The panel's calendar and clock, from the local time Windows keeps.

use std::time::Duration;

use windows::Win32::System::SystemInformation::GetLocalTime;

const MONTHS: [&str; 12] = [
    "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim",
    "Kasım", "Aralık",
];
const WEEKDAYS: [&str; 7] = ["Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Now {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
}

pub fn now() -> Now {
    // SAFETY: no arguments; it only fills the returned struct.
    let t = unsafe { GetLocalTime() };
    Now {
        year: i32::from(t.wYear),
        month: u32::from(t.wMonth),
        day: u32::from(t.wDay),
        hour: u32::from(t.wHour),
        minute: u32::from(t.wMinute),
        second: u32::from(t.wSecond),
        millis: u32::from(t.wMilliseconds),
    }
}

/// "Ocak" … "Aralık"; "—" for a month that does not exist.
pub fn month_name(month: u32) -> &'static str {
    month
        .checked_sub(1)
        .and_then(|i| MONTHS.get(i as usize))
        .copied()
        .unwrap_or("—")
}

/// "Cmt, 19 Aralık"; `weekday` is 0 for Monday.
pub fn date(month: u32, day: u32, weekday: usize) -> String {
    let weekday = WEEKDAYS.get(weekday).copied().unwrap_or("—");
    format!("{weekday}, {day} {}", month_name(month))
}

/// "09:05"
pub fn hhmm(now: Now) -> String {
    format!("{:02}:{:02}", now.hour, now.minute)
}

/// "03:04"; minutes run past 59 for long tracks.
pub fn mmss(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

/// Days since 1970-01-01, after Howard Hinnant's `days_from_civil`.
fn days(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The day of the month of `days` since 1970-01-01, after `civil_from_days`.
fn day_of_month(days: i64) -> u32 {
    let z = days + 719_468;
    let doe = z - z.div_euclid(146_097) * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    (doy - (153 * mp + 2) / 5 + 1) as u32
}

/// The days of the month from Monday to Sunday of the week holding the date, and where in it
/// the date falls (0 is Monday).
pub fn week(year: i32, month: u32, day: u32) -> ([u32; 7], usize) {
    let today = days(year, month.clamp(1, 12), day.clamp(1, 31));
    // 1970-01-01 was a Thursday.
    let weekday = (today + 3).rem_euclid(7);
    let monday = today - weekday;
    (
        std::array::from_fn(|i| day_of_month(monday + i as i64)),
        weekday as usize,
    )
}

/// How long until the clock next changes, or until the next second while a track's time runs.
pub fn next_tick(now: Now, playing: bool) -> Duration {
    let millis = now.millis.min(999);
    let minute = (60 - now.second.min(59)) * 1000 - millis;
    let wait = if playing {
        minute.min(1000 - millis)
    } else {
        minute
    };
    Duration::from_millis(u64::from(wait.max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(second: u32, millis: u32) -> Now {
        Now {
            year: 2026,
            month: 12,
            day: 19,
            hour: 9,
            minute: 5,
            second,
            millis,
        }
    }

    #[test]
    fn weeks_start_on_monday_across_months_and_years() {
        // Saturday 19 December 2026.
        assert_eq!(week(2026, 12, 19), ([14, 15, 16, 17, 18, 19, 20], 5));
        // A Monday.
        assert_eq!(week(2026, 12, 14), ([14, 15, 16, 17, 18, 19, 20], 0));
        // Thursday 1 January 2026 sits in a week that began in 2025.
        assert_eq!(week(2026, 1, 1), ([29, 30, 31, 1, 2, 3, 4], 3));
        // Sunday 1 March 2026, after a 28-day February.
        assert_eq!(week(2026, 3, 1), ([23, 24, 25, 26, 27, 28, 1], 6));
        // Leap year: Thursday 29 February 2024.
        assert_eq!(week(2024, 2, 29), ([26, 27, 28, 29, 1, 2, 3], 3));
        // New Year's Eve 2026 is a Thursday; the week runs into 2027.
        assert_eq!(week(2026, 12, 31), ([28, 29, 30, 31, 1, 2, 3], 3));
    }

    #[test]
    fn months_read_turkish() {
        assert_eq!(month_name(1), "Ocak");
        assert_eq!(month_name(2), "Şubat");
        assert_eq!(month_name(8), "Ağustos");
        assert_eq!(month_name(12), "Aralık");
        assert_eq!(date(12, 19, 5), "Cmt, 19 Aralık");
        assert_eq!(date(1, 2, 9), "—, 2 Ocak");
        assert_eq!(month_name(0), "—");
        assert_eq!(month_name(13), "—");
        assert_eq!(hhmm(at(0, 0)), "09:05");
        assert_eq!(mmss(Duration::from_millis(184_900)), "03:04");
        assert_eq!(mmss(Duration::from_secs(6001)), "100:01");
    }

    #[test]
    fn the_clock_wakes_on_the_minute_and_each_second_while_playing() {
        assert_eq!(next_tick(at(0, 0), false), Duration::from_secs(60));
        assert_eq!(next_tick(at(59, 900), false), Duration::from_millis(100));
        assert_eq!(next_tick(at(30, 250), true), Duration::from_millis(750));
        assert_eq!(next_tick(at(59, 999), true), Duration::from_millis(1));
    }
}
