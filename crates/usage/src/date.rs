//! Calendar days as a count since 1970-01-01, so streaks and weeks are plain arithmetic.

/// Days since 1970-01-01 of a date in the Gregorian calendar.
pub fn day(year: i32, month: u32, day: u32) -> i32 {
    let y = year - i32::from(month <= 2);
    let era = y.div_euclid(400);
    let of_era = y.rem_euclid(400);
    let month = month as i32;
    let of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day as i32 - 1;
    let of_cycle = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    era * 146_097 + of_cycle - 719_468
}

/// 0 for Monday … 6 for Sunday.
pub fn weekday(day: i32) -> usize {
    (day + 3).rem_euclid(7) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_weekdays() {
        assert_eq!(day(1970, 1, 1), 0);
        assert_eq!(day(2000, 3, 1), 11_017);
        assert_eq!(day(2024, 3, 1) - day(2024, 2, 28), 2);
        assert_eq!(day(2027, 1, 1) - day(2026, 12, 31), 1);
        // A Friday.
        assert_eq!(weekday(day(2026, 12, 25)), 4);
        assert_eq!(weekday(-1), 2);
    }
}
