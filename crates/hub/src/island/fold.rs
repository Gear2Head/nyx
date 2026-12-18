//! When the island is a pill and when it is the open panel.

use std::time::Duration;

/// How long the panel stays after the pointer left it, so a brief slip does not close it.
pub const LINGER: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The pointer came onto the island.
    Enter,
    /// The pointer left the island; the shell starts the [`LINGER`] timer.
    Leave,
    /// The [`LINGER`] time after a leave ran out.
    Linger,
    /// A click on the line at the top pins the panel open or lets it go.
    Click,
    /// The island hid for a full-screen window, so the pointer cannot be on it.
    Hide,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fold {
    hovered: bool,
    pinned: bool,
    lingering: bool,
}

impl Fold {
    pub fn open(self) -> bool {
        self.pinned || self.hovered || self.lingering
    }

    pub fn pinned(self) -> bool {
        self.pinned
    }

    /// Returns whether the [`LINGER`] timer has to start.
    pub fn step(&mut self, event: Event) -> bool {
        match event {
            Event::Enter => {
                self.hovered = true;
                self.lingering = false;
            }
            Event::Leave => {
                let was_hovered = std::mem::replace(&mut self.hovered, false);
                self.lingering = was_hovered && !self.pinned;
                return self.lingering;
            }
            Event::Linger => self.lingering = false,
            Event::Click => self.pinned = !self.pinned,
            Event::Hide => {
                self.hovered = false;
                self.lingering = false;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::{Event::*, *};

    fn run(events: &[Event]) -> (Fold, Vec<bool>) {
        let mut fold = Fold::default();
        let timers = events.iter().map(|&e| fold.step(e)).collect();
        (fold, timers)
    }

    #[test]
    fn hover_opens_and_leaving_closes_only_after_the_delay() {
        let (fold, timers) = run(&[Enter]);
        assert!(fold.open() && timers == [false]);
        let (fold, timers) = run(&[Enter, Leave]);
        assert!(fold.open(), "still open while the delay runs");
        assert_eq!(timers, [false, true]);
        let (fold, _) = run(&[Enter, Leave, Linger]);
        assert!(!fold.open());
    }

    #[test]
    fn coming_back_within_the_delay_keeps_it_open() {
        let (fold, _) = run(&[Enter, Leave, Enter, Linger]);
        assert!(
            fold.open(),
            "a late timer of the first leave changes nothing"
        );
        let (fold, _) = run(&[Enter, Leave, Enter, Linger, Leave, Linger]);
        assert!(!fold.open());
    }

    #[test]
    fn a_pin_holds_it_open_until_clicked_again() {
        let (fold, timers) = run(&[Enter, Click, Leave]);
        assert!(fold.open() && fold.pinned());
        assert_eq!(timers, [false, false, false], "no delay while pinned");
        let (fold, _) = run(&[Enter, Click, Leave, Linger]);
        assert!(fold.open());
        // Unpinned under the pointer: open until the pointer leaves and the delay ends.
        let (fold, _) = run(&[Enter, Click, Click]);
        assert!(fold.open() && !fold.pinned());
        let (fold, timers) = run(&[Enter, Click, Click, Leave, Linger]);
        assert!(!fold.open());
        assert!(timers[3]);
    }

    #[test]
    fn hiding_forgets_the_pointer_but_not_the_pin() {
        let (fold, _) = run(&[Enter, Hide]);
        assert!(!fold.open());
        let (fold, _) = run(&[Enter, Click, Hide]);
        assert!(fold.open() && fold.pinned());
        // A stray leave without an enter starts no timer.
        let (fold, timers) = run(&[Leave]);
        assert!(!fold.open() && timers == [false]);
    }
}
