//! A repeat rule and its next moment.

use serde::{Deserialize, Serialize};

use crate::time::{Wall, Zone, day_number, month_len, weekday};

/// The days a reminder comes back on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Every {
    /// Bit 0 = Monday ... bit 6 = Sunday.
    Days(u8),
    /// The day of the month, or the last one of a shorter month.
    Month(u8),
    /// Month and day; 29 February is the 28th in other years.
    Year(u8, u8),
}

impl Every {
    pub(crate) const DAY: Self = Self::Days(0x7F);

    fn valid(self) -> bool {
        match self {
            Every::Days(mask) => (1..=0x7F).contains(&mask),
            Every::Month(day) => (1..=31).contains(&day),
            // 2024 has a 29 February.
            Every::Year(month, day) => day_number(2024, month.into(), day.into()).is_some(),
        }
    }

    /// The first day from day `from` on that fits; with `clamp` a month too short for the day
    /// gives its last one instead of being passed over.
    pub(crate) fn day_from(self, from: i64, clamp: bool) -> Option<i64> {
        let (year, month, _) = Wall::on(from, 0).date();
        let on = |y: i64, m: i64, d: u8| {
            let d = i64::from(d);
            day_number(y, m, if clamp { d.min(month_len(y, m)) } else { d })
        };
        match self {
            Every::Days(mask) => (from..from + 7).find(|d| mask >> weekday(*d) & 1 == 1),
            Every::Month(day) => (month - 1..month + 12)
                .filter_map(|m| on(year + m / 12, m % 12 + 1, day))
                .find(|d| *d >= from),
            // At most eight years lie between two leap days.
            Every::Year(month, day) => (year..=year + 8)
                .filter_map(|y| on(y, month.into(), day))
                .find(|d| *d >= from),
        }
    }
}

/// Comes back on [`Every`] such day at this time on the wall clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repeat {
    pub every: Every,
    pub hour: u8,
    pub minute: u8,
}

impl Repeat {
    pub(crate) fn valid(&self) -> bool {
        self.every.valid() && self.hour < 24 && self.minute < 60
    }

    /// The first moment after `after`; `None` for a rule that names no day.
    pub fn next(&self, after: i64, zone: &Zone) -> Option<i64> {
        let secs = i64::from(self.hour) * 3600 + i64::from(self.minute) * 60;
        let mut day = zone.wall(after).day();
        loop {
            day = self.every.day_from(day, true)?;
            let moment = zone.utc(Wall::on(day, secs));
            if moment > after {
                return Some(moment);
            }
            day += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::tests::{berlin, istanbul, wall};

    fn repeat(every: Every, hour: u8, minute: u8) -> Repeat {
        Repeat {
            every,
            hour,
            minute,
        }
    }

    #[test]
    fn the_next_moment_of_each_rule() {
        let zone = istanbul();
        let tuesday = wall(2026, 12, 22, 12, 0);
        for (every, hour, next) in [
            (Every::DAY, 13, wall(2026, 12, 22, 13, 0)),
            (Every::DAY, 12, wall(2026, 12, 23, 12, 0)),
            (Every::Days(0x1F), 8, wall(2026, 12, 23, 8, 0)),
            (Every::Days(1), 8, wall(2026, 12, 28, 8, 0)),
            (Every::Days(2), 8, wall(2026, 12, 29, 8, 0)),
            (Every::Month(22), 13, wall(2026, 12, 22, 13, 0)),
            (Every::Month(22), 8, wall(2027, 1, 22, 8, 0)),
            (Every::Month(31), 8, wall(2026, 12, 31, 8, 0)),
            (Every::Year(12, 25), 8, wall(2026, 12, 25, 8, 0)),
            (Every::Year(1, 1), 0, wall(2027, 1, 1, 0, 0)),
            (Every::Year(12, 22), 8, wall(2027, 12, 22, 8, 0)),
        ] {
            let found = repeat(every, hour, 0).next(zone.utc(tuesday), &zone);
            assert_eq!(found.map(|t| zone.wall(t)), Some(next), "{every:?} {hour}");
        }
    }

    #[test]
    fn short_months_give_their_last_day() {
        let zone = istanbul();
        let rent = repeat(Every::Month(31), 9, 0);
        let mut at = zone.utc(wall(2027, 12, 31, 9, 0));
        for (y, m, d) in [(2028, 1, 31), (2028, 2, 29), (2028, 3, 31), (2028, 4, 30)] {
            at = rent.next(at, &zone).unwrap();
            assert_eq!(zone.wall(at), wall(y, m, d, 9, 0));
        }
        let leap = repeat(Every::Year(2, 29), 9, 0);
        let mut at = zone.utc(wall(2027, 1, 1, 0, 0));
        for (y, d) in [(2027, 28), (2028, 29), (2029, 28)] {
            at = leap.next(at, &zone).unwrap();
            assert_eq!(zone.wall(at), wall(y, 2, d, 9, 0));
        }
    }

    #[test]
    fn the_wall_clock_time_stays_over_a_daylight_saving_change() {
        let zone = berlin();
        let daily = repeat(Every::DAY, 8, 0);
        let mut at = zone.utc(wall(2027, 3, 27, 8, 0));
        at = daily.next(at, &zone).unwrap();
        assert_eq!(zone.wall(at), wall(2027, 3, 28, 8, 0));
        // The night it is shown twice, 02:30 still comes once.
        let night = repeat(Every::DAY, 2, 30);
        let first = night
            .next(zone.utc(wall(2026, 10, 25, 0, 0)), &zone)
            .unwrap();
        assert_eq!(zone.wall(first), wall(2026, 10, 25, 2, 30));
        let second = night.next(first, &zone).unwrap();
        assert_eq!(zone.wall(second), wall(2026, 10, 26, 2, 30));
        // The night it is skipped it comes an hour later, once.
        let skipped = night
            .next(zone.utc(wall(2027, 3, 28, 0, 0)), &zone)
            .unwrap();
        assert_eq!(zone.wall(skipped), wall(2027, 3, 28, 3, 30));
        let after = night.next(skipped, &zone).unwrap();
        assert_eq!(zone.wall(after), wall(2027, 3, 29, 2, 30));
    }

    #[test]
    fn a_rule_without_a_day_is_not_valid_and_never_comes() {
        let zone = istanbul();
        assert_eq!(repeat(Every::Days(0), 8, 0).next(0, &zone), None);
        for bad in [
            repeat(Every::Days(0), 8, 0),
            repeat(Every::Days(0x80), 8, 0),
            repeat(Every::Month(0), 8, 0),
            repeat(Every::Month(32), 8, 0),
            repeat(Every::Year(2, 30), 8, 0),
            repeat(Every::Year(13, 1), 8, 0),
            repeat(Every::DAY, 24, 0),
            repeat(Every::DAY, 8, 60),
        ] {
            assert!(!bad.valid(), "{bad:?}");
        }
        assert!(repeat(Every::Year(2, 29), 0, 0).valid());
    }
}
