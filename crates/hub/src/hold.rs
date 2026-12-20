//! The island's approval sheet as one asker sees it: "İptal" is the default button, "Onayla"
//! counts only once held by the pointer or a key, and the sheet denies on its own after a
//! minute. Kübra and the screen agent both ask through it.

use std::time::Instant;

use nyx_kubra::approval::{Approval, Verdict};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_RETURN, VK_SPACE, VK_TAB};

#[derive(Clone, Copy, Debug)]
pub struct Hold {
    approval: Approval,
    /// The keyboard's button: 0 "İptal", 1 "Onayla".
    pub focus: i32,
    /// The key holding "Onayla", until it is let go.
    pub key: Option<u16>,
}

impl Hold {
    pub fn new(now: Instant) -> Self {
        Self {
            approval: Approval::new(now),
            focus: 0,
            key: None,
        }
    }

    /// A pointer went down on "Onayla".
    pub fn press(&mut self, now: Instant) {
        self.approval.press(now);
    }

    pub fn release(&mut self) {
        self.approval.release();
        self.key = None;
    }

    /// Tab moves between the buttons; Enter or Space on "İptal" cancels (true), held on
    /// "Onayla" holds.
    pub fn key(&mut self, key: u16, now: Instant) -> bool {
        if key == VK_TAB.0 {
            self.focus = 1 - self.focus;
            false
        } else if (key == VK_RETURN.0 || key == VK_SPACE.0) && self.focus == 1 {
            self.approval.press(now);
            self.key = Some(key);
            false
        } else {
            key == VK_RETURN.0 || key == VK_SPACE.0
        }
    }

    /// Where the sheet stands at `now`; a key let go since ends its hold.
    pub fn at(&mut self, now: Instant) -> Verdict {
        if self.key.is_some_and(|key| !held(key)) {
            self.release();
        }
        self.approval.at(now)
    }
}

/// Whether `key` is still down.
/// shortcut: injected input (SendInput) from a program of the same user can still hold
/// "Onayla"; filter LLKHF_INJECTED / LLMHF_INJECTED with low-level hooks while the sheet shows if
/// that threat matters.
fn held(key: u16) -> bool {
    // SAFETY: a plain query.
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyboard_holds_only_on_onayla() {
        let now = Instant::now();
        let mut hold = Hold::new(now);
        assert!(hold.key(VK_RETURN.0, now), "Enter on İptal cancels");
        assert!(!hold.key(VK_TAB.0, now));
        assert!(!hold.key(VK_SPACE.0, now));
        assert_eq!((hold.focus, hold.key), (1, Some(VK_SPACE.0)));
        hold.release();
        assert_eq!(hold.key, None);
    }
}
