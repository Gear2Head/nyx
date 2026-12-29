//! The clipboard, lent for one paste: the text goes on it marked as nothing to keep, and what the
//! user had comes back. Pasting this way is adapted from Coucou's Flow dictation, MIT,
//! Copyright (c) 2026 Louis Raillé; see THIRD-PARTY-NOTICES.md.

use crate::board::{self, Kept};

/// What the user had on the clipboard while Nyx's text is there.
pub struct Lent(Kept);

/// Puts `text` on the clipboard, out of its history and the cloud. `None`, with the clipboard as it
/// was, when what is there is marked private or could not be put back whole.
pub fn lend(text: &str) -> Option<Lent> {
    let (kept, before) = board::keep()?;
    board::lend(text, kept, before).map(Lent)
}

impl Lent {
    /// Whether Nyx's text still is what a paste would take; not once something else was copied.
    pub fn stands(&self) -> bool {
        board::lent()
    }

    /// Puts the user's own back, unless something was copied since. `false` when it could not be
    /// done whole.
    pub fn give_back(self) -> bool {
        board::give_back(self.0)
    }
}
