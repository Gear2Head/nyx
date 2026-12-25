//! Lends the hub the audio of the latest sentence, so it can tell who spoke. Off unless armed;
//! the audio stays in memory and only the newest is held.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Debug, Default)]
struct Shared {
    armed: AtomicBool,
    hurry: AtomicBool,
    audio: Mutex<Vec<i16>>,
}

#[derive(Clone, Debug, Default)]
pub struct Tap(Arc<Shared>);

impl Tap {
    pub fn arm(&self, on: bool) {
        self.0.armed.store(on, Ordering::Release);
        if !on {
            self.hurry(false);
            self.change(Vec::clear);
        }
    }

    pub fn armed(&self) -> bool {
        self.0.armed.load(Ordering::Acquire)
    }

    /// A wake word with nothing after it ends its listen soon, so a greeting can follow.
    pub fn hurry(&self, on: bool) {
        self.0.hurry.store(on, Ordering::Release);
    }

    pub(crate) fn hurries(&self) -> bool {
        self.0.hurry.load(Ordering::Acquire)
    }

    /// The audio of the sentence being ended, which is then gone from here.
    pub(crate) fn take(&self) -> Vec<i16> {
        let mut taken = Vec::new();
        self.change(|audio| std::mem::swap(audio, &mut taken));
        taken
    }

    pub(crate) fn set(&self, samples: &[i16]) {
        if self.armed() {
            self.change(|audio| {
                audio.clear();
                audio.extend_from_slice(samples);
            });
        }
    }

    pub(crate) fn add(&self, samples: &[i16]) {
        if self.armed() {
            self.change(|audio| audio.extend_from_slice(samples));
        }
    }

    fn change(&self, change: impl FnOnce(&mut Vec<i16>)) {
        change(&mut self.0.audio.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_nothing_until_armed_and_drops_all_when_disarmed() {
        let tap = Tap::default();
        tap.set(&[1]);
        assert!(tap.take().is_empty());
        tap.arm(true);
        tap.set(&[1]);
        tap.add(&[2]);
        assert_eq!(tap.take(), [1, 2]);
        assert!(tap.take().is_empty());
        tap.set(&[3]);
        tap.arm(false);
        assert!(tap.take().is_empty());
    }
}
