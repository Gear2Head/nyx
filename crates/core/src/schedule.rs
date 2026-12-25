use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::action::{LightAction, check_actions, check_labels};

const DAY: i64 = 86_400;
/// A later run is skipped: lights changing hours after a resume would surprise.
const GRACE: i64 = 10 * 60;
/// A smaller backwards step is a clock correction or daylight saving and must not repeat a run.
const CLOCK_RESET: i64 = 2 * 3600;

/// Wall-clock time as seconds since 1970-01-01 00:00 *local* time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalTime(i64);

impl LocalTime {
    pub fn now() -> Self {
        // SAFETY: takes no arguments and returns a plain struct by value.
        let t = unsafe { GetLocalTime() };
        Self::new(
            t.wYear.into(),
            t.wMonth.into(),
            t.wDay.into(),
            t.wHour.into(),
            t.wMinute.into(),
            t.wSecond.into(),
        )
    }

    pub fn new(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> Self {
        // Years are counted from March so that the leap day is the last day of a year.
        let y = if month <= 2 { year - 1 } else { year };
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let days = y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + day_of_year
            - 719_468;
        Self(days * DAY + hour * 3600 + minute * 60 + second)
    }

    pub(crate) fn hms(self) -> (u8, u8, u8) {
        let s = self.0.rem_euclid(DAY);
        ((s / 3600) as u8, (s / 60 % 60) as u8, (s % 60) as u8)
    }

    /// 0 = Monday ... 6 = Sunday. 1970-01-01 was a Thursday.
    pub(crate) fn weekday(self) -> u8 {
        (self.0.div_euclid(DAY) + 3).rem_euclid(7) as u8
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub id: String,
    pub name: String,
    pub hour: u8,
    pub minute: u8,
    /// Bit 0 = Monday ... bit 6 = Sunday. Zero means once, at the next occurrence.
    pub weekday_mask: u8,
    pub actions: Vec<LightAction>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Runs on the controller's own clock, without this app.
    #[serde(default)]
    pub on_controller: bool,
}

pub(crate) fn yes() -> bool {
    true
}

impl Schedule {
    pub fn validate(&self) -> Result<(), &'static str> {
        check_labels(&self.id, &self.name)?;
        if self.hour > 23 || self.minute > 59 || self.weekday_mask > 0x7F {
            return Err("invalid time or weekday mask");
        }
        check_actions(&self.actions)?;
        if self.on_controller && self.controller_power().is_none() {
            return Err("only a single recurring on/off action can run on the controller");
        }
        Ok(())
    }

    /// The on/off value if this schedule is simple enough for the controller's own timer.
    pub fn controller_power(&self) -> Option<bool> {
        match self.actions[..] {
            [LightAction::Power { on }] if self.weekday_mask != 0 => Some(on),
            _ => None,
        }
    }

    /// How long from `from` until it runs next.
    pub fn due_in(&self, from: LocalTime) -> Duration {
        Duration::from_secs(self.next_after(from).0.abs_diff(from.0))
    }

    pub fn next_after(&self, from: LocalTime) -> LocalTime {
        let midnight = from.0.div_euclid(DAY) * DAY;
        let time = i64::from(self.hour) * 3600 + i64::from(self.minute) * 60;
        (0..8)
            .map(|day| LocalTime(midnight + day * DAY + time))
            .find(|t| {
                let day_ok = self.weekday_mask == 0 || (self.weekday_mask >> t.weekday()) & 1 == 1;
                day_ok && *t > from
            })
            // Unreachable for a validated mask.
            .unwrap_or(LocalTime(from.0 + 7 * DAY))
    }
}

/// Tracks the next due time of every enabled in-app schedule.
#[derive(Default)]
pub(crate) struct Scheduler {
    armed: Vec<(Schedule, LocalTime)>,
    last: Option<LocalTime>,
}

impl Scheduler {
    /// Adopts the current list. Unchanged schedules keep their due time.
    pub fn sync(&mut self, items: &[Schedule], now: LocalTime) {
        let old = std::mem::take(&mut self.armed);
        self.armed = items
            .iter()
            .filter(|s| s.enabled && !s.on_controller)
            .map(|s| {
                let kept = old.iter().find(|(o, _)| o == s).map(|(_, due)| *due);
                (s.clone(), kept.unwrap_or_else(|| s.next_after(now)))
            })
            .collect();
    }

    /// Schedules that came due, with `true` for those missed by more than the grace period.
    pub fn take_due(&mut self, now: LocalTime) -> Vec<(Schedule, bool)> {
        let reset = self.last.is_some_and(|last| now.0 < last.0 - CLOCK_RESET);
        self.last = Some(now);
        let mut due = Vec::new();
        for (schedule, at) in &mut self.armed {
            if reset {
                *at = schedule.next_after(now);
            } else if now >= *at {
                due.push((schedule.clone(), now.0 - at.0 > GRACE));
                *at = schedule.next_after(now);
            }
        }
        due
    }

    /// shortcut: wakes at least every 30 s while a schedule is armed, because relative waits do not
    /// follow system sleep or clock changes. Use an absolute waitable timer if that ever matters.
    pub fn wait(&self, now: LocalTime) -> Option<Duration> {
        let next = self.armed.iter().map(|(_, at)| at.0).min()?;
        Some(Duration::from_secs((next - now.0).clamp(0, 30) as u64))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sched(hour: u8, weekday_mask: u8) -> Schedule {
        Schedule {
            id: "a".into(),
            name: "n".into(),
            hour,
            minute: 0,
            weekday_mask,
            actions: vec![LightAction::Power { on: false }],
            enabled: true,
            on_controller: false,
        }
    }

    fn at(month: i64, day: i64, hour: i64, minute: i64) -> LocalTime {
        LocalTime::new(2026, month, day, hour, minute, 0)
    }

    #[test]
    fn civil_dates_and_weekdays() {
        assert_eq!(LocalTime::new(1970, 1, 1, 0, 0, 0).0, 0);
        assert_eq!(LocalTime::new(2024, 2, 29, 0, 0, 0).0, 1_709_164_800);
        assert_eq!(LocalTime::new(2000, 3, 1, 0, 0, 0).0, 951_868_800);
        assert_eq!(at(10, 30, 0, 0).weekday(), 4);
        assert_eq!(LocalTime::new(2026, 1, 2, 3, 4, 5).hms(), (3, 4, 5));
    }

    #[test]
    fn next_occurrence() {
        let daily = sched(22, 0x7F);
        assert_eq!(daily.next_after(at(10, 30, 21, 0)), at(10, 30, 22, 0));
        assert_eq!(daily.next_after(at(10, 30, 22, 0)), at(10, 31, 22, 0));
        assert_eq!(sched(22, 1).next_after(at(10, 30, 12, 0)), at(11, 2, 22, 0));
        let new_year = LocalTime::new(2027, 1, 1, 0, 0, 0);
        assert_eq!(sched(0, 0x7F).next_after(at(12, 31, 23, 59)), new_year);
        // Same weekday, already past: a full week away.
        let fridays = sched(22, 1 << 4);
        assert_eq!(fridays.next_after(at(10, 30, 22, 0)), at(11, 6, 22, 0));
    }

    #[test]
    fn invalid_fields_are_rejected() {
        assert!(sched(24, 1).validate().is_err());
        assert!(sched(1, 200).validate().is_err());
        let bad = |f: fn(&mut Schedule)| {
            let mut s = sched(1, 1);
            s.on_controller = true;
            assert!(s.validate().is_ok());
            f(&mut s);
            assert!(s.validate().is_err());
        };
        bad(|s| s.minute = 60);
        bad(|s| s.actions.clear());
        bad(|s| s.name = " ".into());
        bad(|s| s.weekday_mask = 0);
        bad(|s| s.actions = vec![LightAction::Brightness { percent: 4 }]);
    }

    #[test]
    fn json_uses_the_old_field_names() {
        let json = serde_json::to_value(sched(22, 3)).unwrap();
        assert_eq!(json["weekdayMask"], 3);
        assert_eq!(json["onController"], false);
        let back: Schedule = serde_json::from_value(json).unwrap();
        assert_eq!(back, sched(22, 3));
    }

    #[test]
    fn runs_once_then_waits_for_the_next_day() {
        let mut s = Scheduler::default();
        s.sync(&[sched(22, 0x7F)], at(10, 30, 21, 59));
        assert!(s.take_due(at(10, 30, 21, 59)).is_empty());
        let wait = s.wait(at(10, 30, 21, 59));
        assert_eq!(wait, Some(Duration::from_secs(30)));
        assert_eq!(s.take_due(at(10, 30, 22, 0)).len(), 1);
        assert!(s.take_due(at(10, 30, 22, 1)).is_empty());
    }

    #[test]
    fn a_run_slept_through_is_reported_as_missed() {
        let mut s = Scheduler::default();
        s.sync(&[sched(22, 0x7F)], at(10, 30, 21, 0));
        assert!(s.take_due(at(10, 31, 8, 0))[0].1);
        assert!(!s.take_due(at(10, 31, 22, 0))[0].1);
    }

    #[test]
    fn clock_changes() {
        let mut s = Scheduler::default();
        s.sync(&[sched(22, 0x7F)], at(10, 30, 21, 59));
        assert_eq!(s.take_due(at(10, 30, 22, 0)).len(), 1);
        // One hour back does not repeat the run, one day back re-arms.
        assert!(s.take_due(at(10, 30, 21, 1)).is_empty());
        assert!(s.take_due(at(10, 30, 22, 0)).is_empty());
        assert!(s.take_due(at(10, 29, 21, 0)).is_empty());
        assert_eq!(s.take_due(at(10, 29, 22, 0)).len(), 1);
    }
}
