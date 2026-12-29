//! The clipboard, lent for one paste: the text goes on it marked as nothing to keep, and what the
//! user had comes back. Pasting this way is adapted from Coucou's Flow dictation, MIT,
//! Copyright (c) 2026 Louis Raillé; see THIRD-PARTY-NOTICES.md.

use crate::board::{self, Kept};

/// What the user had on the clipboard while Nyx's text is there.
pub struct Lent {
    kept: Kept,
    /// The clipboard's number with Nyx's text on it.
    number: u32,
}

/// Puts `text` on the clipboard, out of its history and the cloud. `None`, with the clipboard as it
/// was, when what is there is marked private or could not be put back whole.
pub fn lend(text: &str) -> Option<Lent> {
    let (kept, before) = board::keep()?;
    match board::write_private(text, before) {
        Some(true) => Some(Lent {
            kept,
            number: board::number(),
        }),
        Some(false) => {
            // Half of it stands there, which nobody should get.
            board::restore(kept, board::number(), 0);
            None
        }
        None => None,
    }
}

impl Lent {
    /// Puts the user's own back, unless something was copied since. The clipboard's number then, for
    /// [`crate::put_back`]; `None` when it could not be done whole.
    pub fn give_back(self) -> Option<u32> {
        board::restore(self.kept, self.number, 0).then(board::number)
    }
}
