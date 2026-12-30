//! Who may speak commands now. Times are milliseconds from any fixed start.

use crate::decide::Verdict;

/// How long an owner's short or unclear sentence still counts as the owner's.
pub const OWNER_GRACE: u64 = 5 * 60_000;
/// Wrong codes before a wait; the wait doubles up to [`MAX_WAIT`] and never becomes a lock.
const FREE_TRIES: u32 = 3;
const FIRST_WAIT: u64 = 30_000;
pub const MAX_WAIT: u64 = 5 * 60_000;
/// How long a typed code opens the harmless commands for a voice that is not clearly the owner's.
pub const CODE_COVERS: u64 = 2 * 60_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    Owner,
    Guest,
    Stranger,
}

/// What to do with a spoken sentence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Admit {
    /// Every command; `greet` the first time.
    Owner { greet: bool },
    /// The owner's time or code, but not clearly their voice: harmless ones, else ask the code.
    Grace,
    /// Only harmless ones.
    Guest,
    /// Ask for the code; nothing is recorded.
    AskCode,
    /// Ask name and code and record.
    Intrude,
    /// A code is being waited for: the sentence is dropped.
    Refuse,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CodeResult {
    Opened {
        greet: bool,
    },
    Wrong,
    /// Too many wrong ones: try again after these milliseconds.
    Wait(u64),
}

/// What wrong codes brought, kept over a restart and a changed setting.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Penalty {
    pub wrong: u32,
    /// Milliseconds of the wait still to go.
    pub left: u64,
}

#[derive(Debug, Default)]
pub struct Session {
    owner_until: Option<u64>,
    code_until: Option<u64>,
    pending: Option<Level>,
    wrong: u32,
    wait_until: u64,
}

impl Session {
    /// A new one that still waits for the wrong codes of an earlier one, never past [`MAX_WAIT`].
    pub fn after(penalty: Penalty, now: u64) -> Self {
        Self {
            wrong: penalty.wrong,
            wait_until: now + penalty.left.min(MAX_WAIT),
            ..Self::default()
        }
    }

    pub fn penalty(&self, now: u64) -> Penalty {
        Penalty {
            wrong: self.wrong,
            left: self.waits(now).unwrap_or(0),
        }
    }

    fn open(&mut self, now: u64) -> bool {
        let greet = self.owner_until.is_none_or(|until| now >= until);
        self.owner_until = Some(now + OWNER_GRACE);
        self.pending = None;
        greet
    }

    pub fn owner(&self, now: u64) -> bool {
        self.owner_until.is_some_and(|until| now < until)
    }

    /// Who a code is asked of now.
    pub fn pending(&self) -> Option<Level> {
        self.pending
    }

    pub fn heard(&mut self, verdict: Verdict, guests: bool, now: u64) -> Admit {
        let typed = self.code_until.is_some_and(|until| now < until);
        let verdict = match verdict {
            Verdict::Unseen if typed => Verdict::Owner,
            Verdict::Unseen => Verdict::Unsure,
            other => other,
        };
        // The owner's own voice always ends a question for a code.
        if verdict == Verdict::Owner {
            return Admit::Owner {
                greet: self.open(now),
            };
        }
        if guests {
            self.pending = None;
            return Admit::Guest;
        }
        // A stranger after an unanswered question is still recorded.
        let escalates = verdict == Verdict::Stranger && self.pending == Some(Level::Guest);
        if self.pending.is_some() && !escalates {
            return Admit::Refuse;
        }
        match verdict {
            // Only the owner's own voice opens more, code or not.
            Verdict::Unsure | Verdict::Unknown if typed => Admit::Grace,
            Verdict::Unsure if self.owner(now) => Admit::Grace,
            Verdict::Unsure | Verdict::Unknown => {
                self.pending = Some(Level::Guest);
                Admit::AskCode
            }
            _ => {
                self.owner_until = None;
                self.code_until = None;
                self.pending = Some(Level::Stranger);
                Admit::Intrude
            }
        }
    }

    /// A typed code, `right` once it was checked. Ask [`Session::waits`] before checking.
    pub fn code(&mut self, right: bool, now: u64) -> CodeResult {
        if let Some(wait) = self.waits(now) {
            return CodeResult::Wait(wait);
        }
        if right {
            self.wrong = 0;
            self.code_until = Some(now + CODE_COVERS);
            return CodeResult::Opened {
                greet: self.open(now),
            };
        }
        self.wrong = self.wrong.saturating_add(1);
        if self.wrong < FREE_TRIES {
            return CodeResult::Wrong;
        }
        let wait = (FIRST_WAIT << (self.wrong - FREE_TRIES).min(8)).min(MAX_WAIT);
        self.wait_until = now + wait;
        CodeResult::Wait(wait)
    }

    pub fn waits(&self, now: u64) -> Option<u64> {
        (now < self.wait_until).then(|| self.wait_until - now)
    }

    /// A sentence in the owner's time asked for more than it may: the code is asked.
    pub fn challenge(&mut self) {
        self.pending = Some(Level::Guest);
    }

    /// The question went unanswered; the next sentence is judged anew.
    pub fn forget_pending(&mut self) {
        self.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_is_greeted_once_and_keeps_an_unclear_sentence() {
        let mut s = Session::default();
        assert_eq!(
            s.heard(Verdict::Owner, false, 0),
            Admit::Owner { greet: true }
        );
        assert_eq!(s.heard(Verdict::Unsure, false, 1), Admit::Grace);
        assert_eq!(
            s.heard(Verdict::Owner, false, 2),
            Admit::Owner { greet: false }
        );
        assert_eq!(
            s.heard(Verdict::Unsure, false, 2 + OWNER_GRACE),
            Admit::AskCode
        );
    }

    #[test]
    fn unsure_asks_and_stranger_records_and_both_refuse_meanwhile() {
        let mut s = Session::default();
        assert_eq!(s.heard(Verdict::Unsure, false, 0), Admit::AskCode);
        assert_eq!(s.heard(Verdict::Unsure, false, 1), Admit::Refuse);
        s.forget_pending();
        assert_eq!(s.heard(Verdict::Stranger, false, 2), Admit::Intrude);
        assert_eq!(s.pending(), Some(Level::Stranger));
        assert_eq!(s.heard(Verdict::Unsure, false, 3), Admit::Refuse);
        assert_eq!(
            s.heard(Verdict::Owner, false, 4),
            Admit::Owner { greet: true }
        );
        assert_eq!(s.pending(), None);
    }

    #[test]
    fn a_voice_unlike_the_owner_s_gets_no_grace() {
        let mut s = Session::default();
        s.heard(Verdict::Owner, false, 0);
        assert_eq!(s.heard(Verdict::Unknown, false, 1), Admit::AskCode);
        // And a stranger's voice after that question is still recorded, once.
        assert_eq!(s.heard(Verdict::Stranger, false, 2), Admit::Intrude);
        assert_eq!(s.heard(Verdict::Stranger, false, 3), Admit::Refuse);
    }

    #[test]
    fn a_typed_code_opens_only_the_harmless_for_an_unclear_or_unknown_voice() {
        let mut s = Session::default();
        assert_eq!(s.heard(Verdict::Unknown, false, 0), Admit::AskCode);
        s.code(true, 10);
        assert_eq!(s.heard(Verdict::Unknown, false, 11), Admit::Grace);
        assert_eq!(s.heard(Verdict::Unsure, false, 12), Admit::Grace);
        let full = Admit::Owner { greet: false };
        assert_eq!(s.heard(Verdict::Owner, false, 13), full);
        let later = 10 + CODE_COVERS;
        assert_eq!(s.heard(Verdict::Unsure, false, later), Admit::Grace);
        assert_eq!(s.heard(Verdict::Unknown, false, later), Admit::AskCode);
        s.code(true, later);
        assert_eq!(s.heard(Verdict::Stranger, false, later + 1), Admit::Intrude);
        s.forget_pending();
        assert_eq!(s.heard(Verdict::Unknown, false, later + 2), Admit::AskCode);
    }

    #[test]
    fn an_unseen_owner_needs_the_code_also_among_guests() {
        let mut s = Session::default();
        assert_eq!(s.heard(Verdict::Unseen, true, 0), Admit::Guest);
        assert_eq!(s.heard(Verdict::Unseen, false, 0), Admit::AskCode);
        s.code(true, 10);
        let owner = Admit::Owner { greet: false };
        assert_eq!(s.heard(Verdict::Unseen, true, 11), owner);
        assert_eq!(s.heard(Verdict::Unseen, false, 12), owner);
        // The code does not make another's voice the owner's.
        assert_eq!(s.heard(Verdict::Unsure, false, 13), Admit::Grace);
        let later = 10 + CODE_COVERS;
        assert_eq!(s.heard(Verdict::Unseen, false, later), Admit::Grace);
    }

    #[test]
    fn wrong_codes_count_on_after_a_restart() {
        let mut s = Session::default();
        for _ in 0..FREE_TRIES {
            s.code(false, 1_000);
        }
        let kept = s.penalty(1_000 + 10_000);
        assert_eq!((kept.wrong, kept.left), (FREE_TRIES, FIRST_WAIT - 10_000));
        let mut again = Session::after(kept, 5);
        assert_eq!(again.code(true, 5), CodeResult::Wait(kept.left));
        let now = 5 + kept.left;
        assert_eq!(again.code(false, now), CodeResult::Wait(FIRST_WAIT * 2));
        // A clock set back does not make the owner wait for days.
        let far = Penalty {
            wrong: 9,
            left: u64::MAX,
        };
        assert_eq!(Session::after(far, 5).waits(5), Some(MAX_WAIT));
    }

    #[test]
    fn a_challenge_holds_until_answered() {
        let mut s = Session::default();
        s.heard(Verdict::Owner, false, 0);
        s.challenge();
        assert_eq!(s.heard(Verdict::Unsure, false, 1), Admit::Refuse);
    }

    #[test]
    fn a_stranger_ends_the_owner_s_grace() {
        let mut s = Session::default();
        s.heard(Verdict::Owner, false, 0);
        assert_eq!(s.heard(Verdict::Stranger, false, 1), Admit::Intrude);
        assert!(!s.owner(2));
    }

    #[test]
    fn in_guest_mode_nobody_is_asked_or_recorded() {
        let mut s = Session::default();
        assert_eq!(s.heard(Verdict::Stranger, true, 0), Admit::Guest);
        assert_eq!(s.heard(Verdict::Unsure, true, 1), Admit::Guest);
        assert_eq!(s.pending(), None);
        assert_eq!(
            s.heard(Verdict::Owner, true, 2),
            Admit::Owner { greet: true }
        );
    }

    #[test]
    fn wrong_codes_wait_longer_but_never_lock() {
        let mut s = Session::default();
        assert_eq!(s.code(false, 0), CodeResult::Wrong);
        assert_eq!(s.code(false, 0), CodeResult::Wrong);
        assert_eq!(s.code(false, 0), CodeResult::Wait(FIRST_WAIT));
        // Even the right one waits, so guessing cannot go on.
        assert_eq!(s.code(true, 1), CodeResult::Wait(FIRST_WAIT - 1));
        let mut now = FIRST_WAIT;
        for _ in 0..20 {
            let CodeResult::Wait(wait) = s.code(false, now) else {
                panic!("still waits");
            };
            assert!(wait <= MAX_WAIT);
            now += wait;
        }
        assert_eq!(s.code(true, now), CodeResult::Opened { greet: true });
        assert_eq!(s.code(false, now), CodeResult::Wrong, "counted anew");
    }
}
