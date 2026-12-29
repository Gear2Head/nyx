//! Requests that wait for the sheet, first come first served. Each keeps the time it may wait
//! until; whatever leaves without its turn is dropped, which leaves it to its terminal.

use std::{collections::VecDeque, time::Instant};

/// The most that wait behind the one on show.
pub const MAX: usize = 5;

#[derive(Debug)]
pub struct Queue<T>(VecDeque<(Instant, T)>);

impl<T> Queue<T> {
    pub const fn new() -> Self {
        Self(VecDeque::new())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Puts `item` last, to wait until `until`; `false`, with `item` dropped, when full.
    pub fn push(&mut self, until: Instant, item: T) -> bool {
        let room = self.0.len() < MAX;
        if room {
            self.0.push_back((until, item));
        }
        room
    }

    /// Drops those whose time is up at `now` and those that are `gone`.
    pub fn expire(&mut self, now: Instant, gone: impl Fn(&T) -> bool) {
        self.0.retain(|(until, item)| now < *until && !gone(item));
    }

    /// The one whose turn it is; [`Queue::expire`] first.
    pub fn pop(&mut self) -> Option<T> {
        self.0.pop_front().map(|(_, item)| item)
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn turns_come_in_order_and_the_sixth_is_turned_away() {
        let later = Instant::now() + Duration::from_secs(60);
        let mut queue = Queue::new();
        for i in 0..MAX {
            assert!(queue.push(later, i));
        }
        assert!(!queue.push(later, 99));
        let turns: Vec<usize> = std::iter::from_fn(|| queue.pop()).collect();
        assert_eq!(turns, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn each_waits_only_its_own_time_and_only_while_its_caller_does() {
        let now = Instant::now();
        let s = Duration::from_secs;
        let mut queue = Queue::new();
        queue.push(now + s(100), "long");
        queue.push(now + s(20), "short");
        queue.push(now + s(100), "left");
        queue.expire(now + s(19), |_| false);
        assert_eq!(queue.len(), 3);
        queue.expire(now + s(20), |item| *item == "left");
        assert_eq!((queue.pop(), queue.pop()), (Some("long"), None));
    }
}
