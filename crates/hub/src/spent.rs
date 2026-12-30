//! What Claude Code spent, for the Kullanım page and the "Ajanlar" window: its transcripts are
//! read on a thread of their own, and only while one of the two is looked at.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use nyx_bridge::{
    cost::{self, Ledger, Totals},
    limits,
};

use crate::{agents, gate, island};

/// The least between two looks at the transcripts.
const EVERY: Duration = Duration::from_secs(60);

/// What the last look found.
#[derive(Clone, Default)]
pub enum Spent {
    #[default]
    Unread,
    /// There are no transcripts here.
    Missing,
    /// The sums, and whether more was there than was read.
    Known(Totals, bool),
}

static SPENT: Mutex<(Option<Instant>, Spent)> = Mutex::new((None, Spent::Unread));
/// Held for as long as a look takes, so there is one at a time.
static LEDGER: Mutex<Option<Ledger>> = Mutex::new(None);

fn state() -> MutexGuard<'static, (Option<Instant>, Spent)> {
    SPENT.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn known() -> Spent {
    state().1.clone()
}

/// Reads what is new, unless that was done a moment ago; whatever shows it follows.
pub fn look() {
    let mut state = state();
    if state.0.is_some_and(|at| at.elapsed() < EVERY) || gate::pass("spent").is_err() {
        return;
    }
    state.0 = Some(Instant::now());
    drop(state);
    let ahead = ahead();
    let spawned = thread::Builder::new()
        .name("nyx-spent".into())
        .spawn(move || {
            // One that is still at it tells when it is done.
            let Ok(mut ledger) = LEDGER.try_lock() else {
                return;
            };
            let ledger = ledger.get_or_insert_default();
            let found = read(ledger, ahead);
            if let Spent::Known(totals, _) = &found {
                agents::spent(cost::brief(totals));
            }
            self::state().1 = found;
            let _ = slint::invoke_from_event_loop(agents::changed_quota);
        });
    if let Err(e) = spawned {
        eprintln!("spent: {e}");
    }
}

fn read(ledger: &mut Ledger, ahead: i64) -> Spent {
    let Some(folder) = cost::folder().filter(|folder| folder.is_dir()) else {
        return Spent::Missing;
    };
    while ledger.look(&folder, limits::now()) {}
    Spent::Known(ledger.totals(limits::now(), ahead), ledger.short)
}

/// Seconds the clock on the wall is ahead of UTC. The days before a change to or from summer
/// time are off by that hour.
fn ahead() -> i64 {
    let now = island::clock::now();
    let day = nyx_usage::date::day(now.year, now.month, now.day);
    let wall = i64::from(day) * 86_400 + i64::from(now.hour * 3600 + now.minute * 60 + now.second);
    // Zones differ by quarters of an hour; the two clocks are not read at the same moment.
    let quarter = 15 * 60;
    (wall - limits::now() as i64 + quarter / 2).div_euclid(quarter) * quarter
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zone_is_one_that_exists() {
        assert!((-12 * 3600..=14 * 3600).contains(&ahead()), "{}", ahead());
    }
}
