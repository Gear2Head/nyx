//! The approval sheet's timing, as a pure state machine the hub drives with its clock: "Onayla"
//! counts only once held for [`HOLD`] without letting go, and the sheet denies on its own after
//! [`TIMEOUT`]. The countdown before a shutdown or restart works the same way.

use std::time::{Duration, Instant};

pub const HOLD: Duration = Duration::from_millis(1200);
pub const TIMEOUT: Duration = Duration::from_secs(60);
pub const COUNTDOWN: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    /// Still open: how far the hold is, 0 to 1, and whole seconds left before it denies.
    Waiting {
        held: f32,
        left: u64,
    },
    Approved,
    TimedOut,
}

#[derive(Clone, Copy, Debug)]
pub struct Approval {
    opened: Instant,
    held_since: Option<Instant>,
}

impl Approval {
    pub fn new(now: Instant) -> Self {
        Self {
            opened: now,
            held_since: None,
        }
    }

    /// The pointer or the key went down on "Onayla". A press that is already held goes on.
    pub fn press(&mut self, now: Instant) {
        self.held_since.get_or_insert(now);
    }

    /// Let go before the hold was full: it starts again from zero.
    pub fn release(&mut self) {
        self.held_since = None;
    }

    pub fn at(&self, now: Instant) -> Verdict {
        let deadline = self.opened + TIMEOUT;
        if let Some(since) = self.held_since {
            let done = since + HOLD;
            if done <= now && done <= deadline {
                return Verdict::Approved;
            }
        }
        if now >= deadline {
            return Verdict::TimedOut;
        }
        let held = self.held_since.map_or(0.0, |since| {
            now.saturating_duration_since(since).as_secs_f32() / HOLD.as_secs_f32()
        });
        Verdict::Waiting {
            held: held.clamp(0.0, 1.0),
            left: (deadline - now).as_secs_f32().ceil() as u64,
        }
    }
}

/// Whole seconds left of a countdown started at `start`, or `None` once it ran out.
pub fn countdown(start: Instant, now: Instant) -> Option<u64> {
    let end = start + COUNTDOWN;
    (now < end).then(|| (end - now).as_secs_f32().ceil() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    #[test]
    fn a_full_hold_approves() {
        let t0 = Instant::now();
        let mut sheet = Approval::new(t0);
        assert_eq!(
            sheet.at(t0),
            Verdict::Waiting {
                held: 0.0,
                left: 60
            }
        );
        sheet.press(t0 + MS(500));
        assert!(
            matches!(sheet.at(t0 + MS(1100)), Verdict::Waiting { held, .. } if (held - 0.5).abs() < 0.01)
        );
        // A second press while held does not restart the hold.
        sheet.press(t0 + MS(1000));
        assert!(matches!(sheet.at(t0 + MS(1699)), Verdict::Waiting { .. }));
        assert_eq!(sheet.at(t0 + MS(1700)), Verdict::Approved);
    }

    #[test]
    fn letting_go_early_starts_over() {
        let t0 = Instant::now();
        let mut sheet = Approval::new(t0);
        sheet.press(t0);
        sheet.release();
        assert!(matches!(sheet.at(t0 + MS(5000)), Verdict::Waiting { held, .. } if held == 0.0));
        sheet.press(t0 + MS(5000));
        sheet.release();
        sheet.press(t0 + MS(5100));
        assert!(matches!(sheet.at(t0 + MS(6200)), Verdict::Waiting { .. }));
        assert_eq!(sheet.at(t0 + MS(6300)), Verdict::Approved);
    }

    #[test]
    fn the_sheet_denies_after_a_minute() {
        let t0 = Instant::now();
        let mut sheet = Approval::new(t0);
        assert!(matches!(
            sheet.at(t0 + MS(59_001)),
            Verdict::Waiting { left: 1, .. }
        ));
        assert_eq!(sheet.at(t0 + TIMEOUT), Verdict::TimedOut);
        // A hold that would only finish after the minute does not count.
        sheet.press(t0 + MS(59_500));
        assert_eq!(sheet.at(t0 + MS(60_700)), Verdict::TimedOut);
        // One that finished in time does, even when looked at late.
        let mut late = Approval::new(t0);
        late.press(t0 + MS(58_000));
        assert_eq!(late.at(t0 + MS(61_000)), Verdict::Approved);
    }

    #[test]
    fn the_countdown_runs_ten_seconds() {
        let t0 = Instant::now();
        assert_eq!(countdown(t0, t0), Some(10));
        assert_eq!(countdown(t0, t0 + MS(9_001)), Some(1));
        assert_eq!(countdown(t0, t0 + COUNTDOWN), None);
    }
}
