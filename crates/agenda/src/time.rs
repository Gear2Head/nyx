//! Wall-clock times, and time zones by the Win32 functions, which know each year's daylight
//! saving rules.

use windows::{
    Win32::{
        Foundation::SYSTEMTIME,
        Globalization::{UErrorCode, ucal_getWindowsTimeZoneID},
        System::{
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RegGetValueW},
            Time::{
                DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation,
                SystemTimeToTzSpecificLocalTimeEx,
            },
        },
    },
    core::{HSTRING, w},
};

pub(crate) const DAY: i64 = 86_400;
/// What `GetDynamicTimeZoneInformation` answers when it fails.
const INVALID: u32 = u32::MAX;
/// Where Windows keeps its zones, by key name.
const ZONES: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones";

/// A zone's `TZI` value there (`REG_TZI_FORMAT`).
#[repr(C)]
#[derive(Default)]
struct Rules {
    bias: i32,
    standard_bias: i32,
    daylight_bias: i32,
    standard_date: SYSTEMTIME,
    daylight_date: SYSTEMTIME,
}

/// A time on some wall clock, in seconds since 1970-01-01 00:00 on that clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Wall(pub(crate) i64);

impl Wall {
    /// `None` when there is no such day or time.
    pub fn new(
        year: i64,
        month: i64,
        day: i64,
        hour: i64,
        minute: i64,
        second: i64,
    ) -> Option<Self> {
        let clock =
            (0..24).contains(&hour) && (0..60).contains(&minute) && (0..60).contains(&second);
        let secs = hour * 3600 + minute * 60 + second;
        clock
            .then(|| day_number(year, month, day))?
            .map(|d| Self::on(d, secs))
    }

    /// `secs` after the midnight that starts day `day`.
    pub(crate) fn on(day: i64, secs: i64) -> Self {
        Self(day * DAY + secs)
    }

    /// Days since 1970-01-01.
    pub(crate) fn day(self) -> i64 {
        self.0.div_euclid(DAY)
    }

    /// Year, month and day of the month.
    pub fn date(self) -> (i64, i64, i64) {
        // Years are counted from March, so that the leap day is the last day of a year.
        let days = self.day() + 719_468;
        let era = days.div_euclid(146_097);
        let of_era = days.rem_euclid(146_097);
        let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
        let of_year = of_era - (365 * year + year / 4 - year / 100);
        let shifted = (5 * of_year + 2) / 153;
        let month = if shifted < 10 {
            shifted + 3
        } else {
            shifted - 9
        };
        (
            year + era * 400 + i64::from(month <= 2),
            month,
            of_year - (153 * shifted + 2) / 5 + 1,
        )
    }

    /// Hour, minute and second.
    pub fn clock(self) -> (i64, i64, i64) {
        let s = self.0.rem_euclid(DAY);
        (s / 3600, s / 60 % 60, s % 60)
    }

    /// 0 = Monday ... 6 = Sunday.
    pub fn weekday(self) -> i64 {
        weekday(self.day())
    }
}

/// 0 = Monday ... 6 = Sunday. 1970-01-01 was a Thursday.
pub(crate) fn weekday(day: i64) -> i64 {
    (day + 3).rem_euclid(7)
}

pub(crate) fn month_len(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01; `None` when there is no such day.
pub(crate) fn day_number(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=month_len(year, month)).contains(&day) {
        return None;
    }
    let y = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    Some(y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + of_year - 719_468)
}

/// The same day `months` later, or that month's last day when it is shorter.
pub(crate) fn add_months(day: i64, months: i64) -> i64 {
    let (y, m, d) = Wall::on(day, 0).date();
    let index = y * 12 + m - 1 + months;
    let (y, m) = (index.div_euclid(12), index.rem_euclid(12) + 1);
    // The day is cut to the month's length, so it is always there.
    day_number(y, m, d.min(month_len(y, m))).unwrap_or(day)
}

/// A time zone with its daylight saving rules.
#[derive(Clone, Debug)]
pub struct Zone(Option<DYNAMIC_TIME_ZONE_INFORMATION>);

impl Zone {
    /// UTC, without a call to Windows.
    pub(crate) const UTC: Self = Self(None);

    /// The computer's zone; `None` when Windows cannot tell. It is a snapshot, so ask again after
    /// `WM_TIMECHANGE`, or before each use.
    pub fn local() -> Option<Self> {
        let mut info = DYNAMIC_TIME_ZONE_INFORMATION::default();
        // SAFETY: `info` is a valid place for the answer.
        let answer = unsafe { GetDynamicTimeZoneInformation(&mut info) };
        (answer != INVALID).then_some(Self(Some(info)))
    }

    /// The zone with this Windows key name ("Turkey Standard Time") or IANA name
    /// ("Europe/Istanbul"), if Windows knows it.
    pub fn named(name: &str) -> Option<Self> {
        let name = name.trim();
        // The name comes from a calendar file and goes into a registry path.
        if name.is_empty() || name.len() > 100 || name.contains(['\\', '\0']) {
            return None;
        }
        Self::keyed(name).or_else(|| Self::keyed(&windows_key(name)?))
    }

    /// The zone under this key name in the registry. `EnumDynamicTimeZoneInformation` reads the
    /// same place, but takes near half a second for all zones.
    fn keyed(key: &str) -> Option<Self> {
        let path = HSTRING::from(format!(r"{ZONES}\{key}"));
        let mut rules = Rules::default();
        let mut size = size_of::<Rules>() as u32;
        // SAFETY: `rules` is plain data and `size` is its real size.
        let read = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &path,
                w!("TZI"),
                RRF_RT_REG_BINARY,
                None,
                Some((&raw mut rules).cast()),
                Some(&mut size),
            )
        };
        if read.is_err() || size as usize != size_of::<Rules>() {
            return None;
        }
        let mut info = DYNAMIC_TIME_ZONE_INFORMATION {
            Bias: rules.bias,
            StandardBias: rules.standard_bias,
            DaylightBias: rules.daylight_bias,
            StandardDate: rules.standard_date,
            DaylightDate: rules.daylight_date,
            ..Default::default()
        };
        // The last unit stays zero.
        for (to, from) in info.TimeZoneKeyName[..127]
            .iter_mut()
            .zip(key.encode_utf16())
        {
            *to = from;
        }
        Some(Self(Some(info)))
    }

    /// What the wall clock in this zone shows at the moment `utc`.
    pub fn wall(&self, utc: i64) -> Wall {
        let Some(info) = &self.0 else {
            return Wall(utc);
        };
        let there = Wall(utc);
        let ((year, month, day), (hour, minute, second)) = (there.date(), there.clock());
        // A year Windows has no time for (before 1601) gets the zone's plain offset.
        let plain = Wall(utc - i64::from(info.Bias) * 60);
        let Ok(year) = u16::try_from(year) else {
            return plain;
        };
        let utc = SYSTEMTIME {
            wYear: year,
            wMonth: month as u16,
            wDay: day as u16,
            wHour: hour as u16,
            wMinute: minute as u16,
            wSecond: second as u16,
            ..Default::default()
        };
        let mut local = SYSTEMTIME::default();
        // SAFETY: all three point at live structs of the right type.
        let done = unsafe { SystemTimeToTzSpecificLocalTimeEx(Some(info), &utc, &mut local) };
        done.ok()
            .and_then(|()| {
                Wall::new(
                    local.wYear.into(),
                    local.wMonth.into(),
                    local.wDay.into(),
                    local.wHour.into(),
                    local.wMinute.into(),
                    local.wSecond.into(),
                )
            })
            .unwrap_or(plain)
    }

    /// What the clock is ahead of UTC on day `day`; `None` when it changes on or near that day.
    pub(crate) fn steady(&self, day: i64) -> Option<i64> {
        let offset = |day: i64| self.wall(day * DAY).0 - day * DAY;
        let before = offset(day - 1);
        (before == offset(day + 2)).then_some(before)
    }

    /// The moment the wall clock shows `wall`. A time the clock skips in spring is moved on by
    /// the skipped hour, one it shows twice in autumn is the first of the two, as in iCalendar.
    pub fn utc(&self, wall: Wall) -> i64 {
        // Offsets are under a day, so these two are the ones before and after any change nearby.
        let offset = |utc: i64| self.wall(utc).0 - utc;
        let before = wall.0 - offset(wall.0 - DAY);
        let after = wall.0 - offset(wall.0 + DAY);
        if self.wall(before) != wall && self.wall(after) == wall {
            after
        } else {
            before
        }
    }
}

/// The Windows key name for an IANA zone name, by the ICU that ships with Windows.
fn windows_key(name: &str) -> Option<String> {
    let id: Vec<u16> = name.encode_utf16().collect();
    let mut out = [0u16; 128];
    let mut status = UErrorCode(0);
    // SAFETY: both buffers are live and their real lengths are given.
    let len = unsafe {
        ucal_getWindowsTimeZoneID(
            id.as_ptr(),
            id.len() as i32,
            out.as_mut_ptr(),
            out.len() as i32,
            &mut status,
        )
    };
    let len = usize::try_from(len)
        .ok()
        .filter(|n| (1..=out.len()).contains(n))?;
    // Above zero is an error, below it only a warning.
    (status.0 <= 0).then(|| String::from_utf16_lossy(&out[..len]))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn istanbul() -> Zone {
        Zone::named("Europe/Istanbul").expect("Windows knows Istanbul")
    }

    pub fn berlin() -> Zone {
        Zone::named("Europe/Berlin").expect("Windows knows Berlin")
    }

    pub fn wall(y: i64, m: i64, d: i64, h: i64, min: i64) -> Wall {
        Wall::new(y, m, d, h, min, 0).expect("a real date")
    }

    #[test]
    fn dates_go_there_and_back() {
        for (y, m, d) in [
            (1970, 1, 1),
            (1969, 12, 31),
            (2000, 2, 29),
            (2024, 2, 29),
            (2026, 12, 31),
            (2027, 1, 1),
            (2100, 3, 1),
            (1604, 2, 29),
        ] {
            assert_eq!(wall(y, m, d, 7, 5).date(), (y, m, d));
            assert_eq!(wall(y, m, d, 7, 5).clock(), (7, 5, 0));
        }
        for day in -800_000..800_000 {
            let (y, m, d) = Wall::on(day, 0).date();
            assert_eq!(day_number(y, m, d), Some(day));
        }
        assert_eq!(wall(2026, 12, 22, 0, 0).weekday(), 1);
        assert_eq!(Wall::new(2027, 2, 29, 0, 0, 0), None);
        assert_eq!(Wall::new(2100, 2, 29, 0, 0, 0), None);
        assert_eq!(Wall::new(2026, 13, 1, 0, 0, 0), None);
        assert_eq!(Wall::new(2026, 1, 0, 0, 0, 0), None);
        assert_eq!(Wall::new(2026, 1, 1, 24, 0, 0), None);
    }

    #[test]
    fn months_are_added_up_to_the_last_day() {
        let day = |y, m, d| day_number(y, m, d).unwrap();
        assert_eq!(add_months(day(2027, 1, 31), 1), day(2027, 2, 28));
        assert_eq!(add_months(day(2028, 1, 31), 1), day(2028, 2, 29));
        assert_eq!(add_months(day(2026, 12, 22), 1), day(2027, 1, 22));
        assert_eq!(add_months(day(2028, 2, 29), 12), day(2029, 2, 28));
    }

    #[test]
    fn zones_are_found_by_either_name() {
        let noon = wall(2026, 12, 22, 12, 0);
        for (name, hours) in [
            ("Europe/Istanbul", 3),
            ("Asia/Istanbul", 3),
            ("Turkey Standard Time", 3),
            ("turkey standard time", 3),
            ("Europe/Berlin", 1),
            ("W. Europe Standard Time", 1),
            ("America/New_York", -5),
            ("Eastern Standard Time", -5),
            ("Asia/Kolkata", 5),
            ("UTC", 0),
            ("Etc/UTC", 0),
        ] {
            let zone = Zone::named(name).unwrap_or_else(|| panic!("{name}"));
            let offset = noon.0 - zone.utc(noon);
            assert_eq!(offset.div_euclid(3600), hours, "{name}");
        }
        for name in [
            "",
            " ",
            "Mars/Olympus",
            "Customized Time Zone",
            r"UTC\..\UTC",
            &"x".repeat(500),
        ] {
            assert!(Zone::named(name).is_none(), "{name}");
        }
        assert!(Zone::local().is_some());
        assert_eq!(Zone::UTC.utc(noon), noon.0);
        assert_eq!(Zone::UTC.wall(noon.0), noon);
    }

    #[test]
    fn daylight_saving_changes_are_followed() {
        let zone = berlin();
        // Clocks go from 02:00 to 03:00 on 2027-03-28.
        assert_eq!(
            zone.utc(wall(2027, 3, 28, 1, 59)),
            wall(2027, 3, 28, 0, 59).0
        );
        assert_eq!(zone.utc(wall(2027, 3, 28, 3, 0)), wall(2027, 3, 28, 1, 0).0);
        // 02:30 is skipped, so it is 03:30.
        let skipped = zone.utc(wall(2027, 3, 28, 2, 30));
        assert_eq!(zone.wall(skipped), wall(2027, 3, 28, 3, 30));
        // Clocks go from 03:00 to 02:00 on 2026-10-25; 02:30 comes twice and the first counts.
        assert_eq!(
            zone.utc(wall(2026, 10, 25, 2, 30)),
            wall(2026, 10, 25, 0, 30).0
        );
        assert_eq!(
            zone.wall(wall(2026, 10, 25, 1, 30).0),
            wall(2026, 10, 25, 2, 30)
        );
        assert_eq!(
            zone.utc(wall(2026, 10, 25, 3, 0)),
            wall(2026, 10, 25, 2, 0).0
        );
        // The days around a change are not steady, and on all others the offset is the same.
        for day in wall(2026, 1, 1, 0, 0).day()..wall(2027, 12, 31, 0, 0).day() {
            for secs in [0, 2 * 3600 + 1800, DAY - 1] {
                let at = Wall::on(day, secs);
                if let Some(offset) = zone.steady(day) {
                    assert_eq!(zone.utc(at), at.0 - offset);
                }
            }
        }
        assert_eq!(zone.steady(wall(2027, 3, 28, 0, 0).day()), None);
        // Istanbul stopped changing its clocks in 2016.
        assert_eq!(
            istanbul().utc(wall(2026, 7, 1, 12, 0)),
            wall(2026, 7, 1, 9, 0).0
        );
        assert_eq!(
            istanbul().utc(wall(2014, 1, 15, 12, 0)),
            wall(2014, 1, 15, 10, 0).0
        );
    }
}
