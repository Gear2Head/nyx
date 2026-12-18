use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    time::{Duration, Instant},
};

/// Windows ends a normal wait on its 15.6 ms clock.
const COARSE: Duration = Duration::from_millis(17);
/// Waits longer than this are for housekeeping, not for an animation.
const PRECISE_BELOW: Duration = Duration::from_millis(100);

/// Receives until `at`, or without a limit. The last part of a short wait is a sleep, which uses
/// a high-resolution timer of its own: animations get even frames without raising the system's
/// timer rate. A message that arrives during that part waits for its end.
pub fn recv_until<T>(inbox: &Receiver<T>, at: Option<Instant>) -> Result<T, RecvTimeoutError> {
    let Some(at) = at else {
        return inbox.recv().map_err(|_| RecvTimeoutError::Disconnected);
    };
    let left = at.saturating_duration_since(Instant::now());
    if left > PRECISE_BELOW {
        return inbox.recv_timeout(left);
    }
    if left > COARSE {
        match inbox.recv_timeout(left - COARSE) {
            Err(RecvTimeoutError::Timeout) => {}
            other => return other,
        }
    }
    std::thread::sleep(at.saturating_duration_since(Instant::now()));
    inbox.try_recv().map_err(|e| match e {
        TryRecvError::Empty => RecvTimeoutError::Timeout,
        TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
    })
}
