//! The text selected in the program in front, taken with Ctrl+C where nothing else tells it. What
//! was on the clipboard is kept first and put back after, and neither of the two copies enters the
//! history. The caller has made sure that the window is no terminal and no password field.

use std::{thread, time::Duration};

use crate::board::{self, Hush, Kept};

/// How often the keyboard and the clipboard are looked at.
const LOOK: Duration = Duration::from_millis(20);
/// How many looks a held key gets to come up (2 s), and a program to copy (3 s): one that
/// copies later than that leaves its copy on the clipboard.
const HELD_LOOKS: u32 = 100;
const COPY_LOOKS: u32 = 150;

const MOVED: &str = "Öndeki pencere değişti, yeniden dene.";
const HELD: &str = "Ctrl, Alt, Shift ya da Windows tuşu basılı kaldı; bırakıp yeniden dene.";
const KEEP: &str = "Panondakini bozmadan seçileni alamıyorum; önce başka bir şey kopyala.";
const BUSY: &str = "Pano başka bir programda açık, yeniden dene.";
const PRIVATE: &str = "Bu program seçili metni gizli tutuyor, almadım.";
const LOST: &str = "Seçileni alamadım ve panondaki eski içeriği geri koyamadım.";

/// What Ctrl+C brought.
#[derive(Debug, PartialEq)]
pub struct Taken {
    /// `None` when no text was selected.
    pub text: Option<String>,
    /// Whether the clipboard holds what it held before.
    pub restored: bool,
}

/// What the clipboard holds right after the copy.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Copied {
    Text(String),
    /// No text, or a whole line that an editor copies when nothing is selected.
    Nothing,
    /// Marked as nothing to be read by others.
    Private,
}

/// The keyboard and the clipboard; tests have their own.
pub(crate) trait Desk {
    type Kept;
    fn in_front(&self) -> bool;
    /// A key is held that would make another shortcut of Ctrl+C.
    fn held(&self) -> bool;
    /// Changes with every change of the clipboard.
    fn number(&self) -> u32;
    /// All of the clipboard and its number; `None` when some of it could not be put back.
    fn keep(&mut self) -> Option<(Self::Kept, u32)>;
    fn press_copy(&mut self);
    /// What was copied and its number; `None` when it cannot be opened.
    fn read(&mut self) -> Option<(Copied, u32)>;
    /// Puts back what was kept, unless another program than the one in front has copied since
    /// `number`. Whether the clipboard is as the user left it.
    fn restore(&mut self, kept: Self::Kept, number: u32) -> bool;
    fn pause(&mut self);
}

/// The text selected in `window`, which has to be in front. Blocks for up to a few seconds, so it
/// runs off the main thread.
pub fn take(window: isize) -> Result<Taken, &'static str> {
    let _hush = Hush::new();
    copy(&mut Windows { window })
}

fn copy<D: Desk>(desk: &mut D) -> Result<Taken, &'static str> {
    let mut looks = HELD_LOOKS;
    while desk.held() {
        if looks == 0 {
            return Err(HELD);
        }
        looks -= 1;
        desk.pause();
    }
    if !desk.in_front() {
        return Err(MOVED);
    }
    let (kept, before) = desk.keep().ok_or(KEEP)?;
    // Keeping it may have taken a while.
    if desk.held() {
        return Err(HELD);
    }
    if !desk.in_front() {
        return Err(MOVED);
    }
    desk.press_copy();
    let copied = (0..COPY_LOOKS).any(|_| {
        desk.pause();
        desk.number() != before
    });
    if !copied {
        return Ok(Taken {
            text: None,
            restored: true,
        });
    }
    let (read, number) = desk.read().map_or_else(
        || (Err(BUSY), desk.number()),
        |(read, number)| (Ok(read), number),
    );
    let restored = desk.restore(kept, number);
    let text = match read {
        Ok(Copied::Text(text)) => Some(text).filter(|text| !text.trim().is_empty()),
        Ok(Copied::Nothing) => None,
        // The selection may be all that is on the clipboard now.
        _ if !restored => return Err(LOST),
        Ok(Copied::Private) => return Err(PRIVATE),
        Err(why) => return Err(why),
    };
    Ok(Taken { text, restored })
}

struct Windows {
    window: isize,
}

impl Desk for Windows {
    type Kept = Kept;

    fn in_front(&self) -> bool {
        board::in_front(self.window)
    }

    fn held(&self) -> bool {
        board::keys_held()
    }

    fn number(&self) -> u32 {
        board::number()
    }

    fn keep(&mut self) -> Option<(Kept, u32)> {
        board::keep()
    }

    fn press_copy(&mut self) {
        board::press_copy();
    }

    fn read(&mut self) -> Option<(Copied, u32)> {
        board::copied()
    }

    fn restore(&mut self, kept: Kept, number: u32) -> bool {
        board::restore(kept, number, self.window)
    }

    fn pause(&mut self) {
        thread::sleep(LOOK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program with `selected` in front of a clipboard that holds `board`.
    struct Fake {
        front: bool,
        /// How many looks a key stays down.
        held: std::cell::Cell<u32>,
        board: Copied,
        number: u32,
        keeps: bool,
        opens: bool,
        selected: Option<Copied>,
        /// How many looks the program takes to copy.
        slow: u32,
        pressed: Option<u32>,
        /// Another program copies this after the selection was read.
        other: Option<Copied>,
        looks: u32,
        /// The front window changes while the clipboard is kept.
        leaves: bool,
        /// What was kept cannot be put back.
        stuck: bool,
    }

    fn old() -> Copied {
        Copied::Text("eski".into())
    }

    fn fake(selected: Option<Copied>) -> Fake {
        Fake {
            front: true,
            held: 0.into(),
            board: old(),
            number: 7,
            keeps: true,
            opens: true,
            selected,
            slow: 2,
            pressed: None,
            other: None,
            looks: 0,
            leaves: false,
            stuck: false,
        }
    }

    impl Desk for Fake {
        type Kept = Copied;

        fn in_front(&self) -> bool {
            self.front
        }
        fn held(&self) -> bool {
            let left = self.held.get();
            self.held.set(left.saturating_sub(1));
            left > 0
        }
        fn number(&self) -> u32 {
            self.number
        }
        fn keep(&mut self) -> Option<(Copied, u32)> {
            self.front &= !self.leaves;
            self.keeps.then(|| (self.board.clone(), self.number))
        }
        fn press_copy(&mut self) {
            assert!(self.pressed.is_none(), "once");
            self.pressed = Some(self.looks);
        }
        fn read(&mut self) -> Option<(Copied, u32)> {
            let read = self.opens.then(|| (self.board.clone(), self.number));
            if let Some(other) = self.other.take() {
                self.board = other;
                self.number += 1;
            }
            read
        }
        fn restore(&mut self, kept: Copied, number: u32) -> bool {
            if self.stuck {
                return false;
            }
            if self.number == number {
                self.board = kept;
                self.number += 1;
            }
            true
        }
        fn pause(&mut self) {
            self.looks += 1;
            if self.pressed.is_some_and(|at| self.looks == at + self.slow)
                && let Some(selected) = self.selected.take()
            {
                self.board = selected;
                self.number += 1;
            }
        }
    }

    fn text(text: &str) -> Option<Copied> {
        Some(Copied::Text(text.into()))
    }

    #[test]
    fn the_selection_is_taken_and_the_clipboard_is_as_before() {
        let mut desk = fake(text("seçili"));
        let taken = Taken {
            text: Some("seçili".into()),
            restored: true,
        };
        assert_eq!(copy(&mut desk), Ok(taken));
        assert_eq!(desk.board, old());
    }

    #[test]
    fn nothing_selected_brings_nothing_and_leaves_the_clipboard_alone() {
        let nothing = || {
            Ok(Taken {
                text: None,
                restored: true,
            })
        };
        let mut desk = fake(None);
        assert_eq!(copy(&mut desk), nothing());
        assert_eq!((desk.looks, desk.number), (COPY_LOOKS, 7), "a short wait");
        for copied in [Copied::Nothing, Copied::Text(" \r\n".into())] {
            let mut desk = fake(Some(copied));
            assert_eq!(copy(&mut desk), nothing());
            assert_eq!(desk.board, old());
        }
    }

    #[test]
    fn what_another_program_copies_meanwhile_stays() {
        let mut desk = fake(text("seçili"));
        desk.other = text("yeni");
        assert_eq!(copy(&mut desk).unwrap().text.as_deref(), Some("seçili"));
        assert_eq!(Some(desk.board), text("yeni"));
    }

    #[test]
    fn ctrl_c_goes_out_only_when_it_is_safe() {
        let refused = |change: &dyn Fn(&mut Fake), why| {
            let mut desk = fake(text("seçili"));
            change(&mut desk);
            assert_eq!(copy(&mut desk), Err(why));
            assert_eq!(desk.pressed, None, "{why}");
            assert_eq!(desk.board, old(), "{why}");
        };
        refused(&|desk| desk.front = false, MOVED);
        refused(&|desk| desk.leaves = true, MOVED);
        refused(&|desk| desk.held.set(1000), HELD);
        refused(&|desk| desk.keeps = false, KEEP);
        // A key that comes up in time is waited for.
        let mut desk = fake(text("seçili"));
        desk.held.set(5);
        assert!(copy(&mut desk).is_ok());
        assert_eq!(desk.pressed, Some(5));
    }

    #[test]
    fn the_clipboard_comes_back_also_when_the_copy_is_not_taken() {
        let mut desk = fake(Some(Copied::Private));
        assert_eq!(copy(&mut desk), Err(PRIVATE));
        assert_eq!(desk.board, old());
        let mut desk = fake(text("seçili"));
        desk.opens = false;
        assert_eq!(copy(&mut desk), Err(BUSY));
        assert_eq!(desk.board, old());
    }

    #[test]
    fn a_clipboard_that_did_not_come_back_is_told_also_without_a_text() {
        let mut desk = fake(Some(Copied::Private));
        desk.stuck = true;
        assert_eq!(copy(&mut desk), Err(LOST));
        let mut desk = fake(text("seçili"));
        (desk.stuck, desk.opens) = (true, false);
        assert_eq!(copy(&mut desk), Err(LOST));
        let mut desk = fake(text("seçili"));
        desk.stuck = true;
        assert!(!copy(&mut desk).unwrap().restored);
    }
}
