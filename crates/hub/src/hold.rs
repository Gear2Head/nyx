//! The island's approval sheet as one asker sees it: "İptal" is the default button, "Onayla"
//! counts only once held by the pointer or a key, and the sheet denies on its own after a
//! minute. Kübra, the screen agent and the user's own tools ask through it.
//!
//! While a sheet may show, low-level hooks tell the user's own input from input another program
//! injects (SendInput), and only the user's own click or key moves or holds "Onayla". Without the
//! hooks nothing holds it: the sheet then only cancels or times out.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use nyx_kubra::approval::{Approval, TIMEOUT, Verdict};
use windows::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::{SystemInformation::GetTickCount64, Threading::GetCurrentProcessId},
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN,
            VK_SHIFT, VK_SPACE, VK_TAB,
        },
        WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, GetMessageW, GetWindowThreadProcessId,
            KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, SetTimer,
            SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN,
            WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
            WindowFromPoint,
        },
    },
};

#[derive(Clone, Copy, Debug)]
pub struct Hold {
    approval: Approval,
    /// The keyboard's button: 0 "İptal", 1 "Onayla".
    pub focus: i32,
    /// The key holding "Onayla", until it is let go.
    pub key: Option<u16>,
    /// The left button holds "Onayla", until it is let go.
    pointer: bool,
}

impl Hold {
    pub fn new(now: Instant) -> Self {
        watch(now);
        Self {
            approval: Approval::new(now),
            focus: 0,
            key: None,
            pointer: false,
        }
    }

    /// A pointer went down on "Onayla"; it counts only for the user's own click.
    pub fn press(&mut self, now: Instant) {
        self.press_if(take(&CLICK), now);
    }

    fn press_if(&mut self, real: bool, now: Instant) {
        if real {
            self.approval.press(now);
            self.pointer = true;
        }
    }

    pub fn release(&mut self) {
        self.approval.release();
        self.key = None;
        self.pointer = false;
    }

    /// Tab moves between the buttons; Enter or Space on "İptal" cancels (true), held on
    /// "Onayla" holds. Only the user's own key moves the focus or holds; any key cancels.
    pub fn key(&mut self, key: u16, now: Instant) -> bool {
        // A tap may be over before the sheet hears of it, so Tab goes by the hook's record.
        let real = if key == VK_TAB.0 {
            take(&TAB)
        } else {
            real_key(key)
        };
        self.key_if(key, real, now)
    }

    fn key_if(&mut self, key: u16, real: bool, now: Instant) -> bool {
        let press = key == VK_RETURN.0 || key == VK_SPACE.0;
        if key == VK_TAB.0 {
            if real {
                self.focus = 1 - self.focus;
            }
            false
        } else if press && self.focus == 1 {
            if real {
                self.approval.press(now);
                self.key = Some(key);
            }
            false
        } else {
            press
        }
    }

    /// Where the sheet stands at `now`; a key let go since, or pressed again by a program,
    /// ends its hold.
    pub fn at(&mut self, now: Instant) -> Verdict {
        self.at_with(now, BUTTON.load(Ordering::SeqCst) == REAL)
    }

    /// [`Hold::at`] with whether the user's own left button is down; a press posted to the
    /// window holds no longer than the real button.
    fn at_with(&mut self, now: Instant, button: bool) -> Verdict {
        if self.key.is_some_and(|key| !held(key)) || (self.pointer && !button) {
            self.release();
        }
        self.approval.at(now)
    }
}

/// Whether the user's own press of `key` is still down.
fn held(key: u16) -> bool {
    // SAFETY: a plain query.
    real_key(key) && unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

/// What the hooks last saw of a key or the left button.
const UP: u8 = 0;
const REAL: u8 = 1;
const INJECTED: u8 = 2;

/// The state after one event of a key: let go, or down by the user or by a program.
fn seen(down: bool, injected: bool) -> u8 {
    match (down, injected) {
        (false, _) => UP,
        (true, false) => REAL,
        (true, true) => INJECTED,
    }
}

static ENTER: AtomicU8 = AtomicU8::new(UP);
static SPACE: AtomicU8 = AtomicU8::new(UP);
/// When the user's own last Tab press came, like [`CLICK`].
static TAB: AtomicU64 = AtomicU64::new(0);
/// When the user's own last left-button press came, in [`GetTickCount64`] milliseconds; 0 for
/// none, an injected one, or one a sheet already took.
static CLICK: AtomicU64 = AtomicU64::new(0);
/// The left button as the hooks last saw it.
static BUTTON: AtomicU8 = AtomicU8::new(UP);
/// How old a click may be when the sheet hears of it. A press message posted straight to the
/// window passes no hook, so an older click of the user's elsewhere must not stand for it.
const CLICK_FRESH_MS: u64 = 1_000;

fn slot(key: u16) -> Option<&'static AtomicU8> {
    match key {
        k if k == VK_RETURN.0 => Some(&ENTER),
        k if k == VK_SPACE.0 => Some(&SPACE),
        _ => None,
    }
}

/// Records a key event as the keyboard hook saw it.
pub fn note_key(key: u16, down: bool, injected: bool) {
    if key == VK_TAB.0 {
        if down {
            note_press(&TAB, !injected);
        }
    } else if let Some(slot) = slot(key) {
        slot.store(seen(down, injected), Ordering::SeqCst);
    }
}

/// Whether a Tab event is recorded: an injected one always, as it ends the user's; the user's own
/// only as a fresh press of Tab alone. The sheet never gets Alt+Tab or a repeat, so their record
/// would stand for a message another program posts.
fn tab_counts(injected: bool, repeat: bool, modified: bool) -> bool {
    injected || (!repeat && !modified)
}

fn real_key(key: u16) -> bool {
    slot(key).is_some_and(|slot| slot.load(Ordering::SeqCst) == REAL)
}

/// Records a press in [`CLICK`] or [`TAB`]: when it came, or 0 unless it was the user's own.
fn note_press(press: &AtomicU64, real: bool) {
    // SAFETY: a plain query.
    let at = if real { unsafe { GetTickCount64() } } else { 0 };
    press.store(at, Ordering::SeqCst);
}

/// Whether the user's own left button just went down on the sheet, for a button that takes one
/// click; as with a hold, nothing counts without the hooks.
pub fn clicked() -> bool {
    guarded() && take(&CLICK)
}

/// Whether the last press in [`CLICK`] or [`TAB`] was the user's own and just now; each press
/// counts once, so a hook that Windows dropped cannot leave an old one standing.
fn take(press: &AtomicU64) -> bool {
    // SAFETY: a plain query.
    fresh(press.swap(0, Ordering::SeqCst), unsafe { GetTickCount64() })
}

fn fresh(press: u64, now: u64) -> bool {
    press != 0 && now.saturating_sub(press) <= CLICK_FRESH_MS
}

/// How long the hooks stay after the newest sheet opened: its whole life and a little more.
const WATCH: Duration = TIMEOUT.saturating_add(Duration::from_secs(5));

/// Until when the hooks are wanted, and whether their thread runs.
static WATCHED: Mutex<(Option<Instant>, bool)> = Mutex::new((None, false));
/// The last try to put the hooks in failed, so nothing can hold "Onayla" now.
static UNGUARDED: AtomicBool = AtomicBool::new(false);

/// Whether the hooks that tell the user's own input apart could be put in; without them the
/// sheet can only cancel or time out.
pub fn guarded() -> bool {
    !UNGUARDED.load(Ordering::SeqCst)
}

/// Keeps the hooks on for a sheet opened at `now`, starting their thread if it does not run.
fn watch(now: Instant) {
    // Tests drive the hold directly and leave the system's input alone.
    if cfg!(test) {
        return;
    }
    // A Tab or a click from before this sheet is not for it.
    TAB.store(0, Ordering::SeqCst);
    CLICK.store(0, Ordering::SeqCst);
    let mut watched = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
    let until = now + WATCH;
    watched.0 = Some(watched.0.map_or(until, |was| was.max(until)));
    if !watched.1 {
        let spawned = thread::Builder::new()
            .name("nyx-approval-hooks".into())
            .spawn(hooks);
        // Without the thread nothing is ever real: the sheet can only cancel.
        watched.1 = spawned.is_ok();
        UNGUARDED.store(spawned.is_err(), Ordering::SeqCst);
    }
}

/// Runs the low-level hooks until no sheet wants them, then forgets what they saw.
fn hooks() {
    // SAFETY: both hooks are made, pumped and ended on this thread; the callbacks only store
    // atomics and pass every event on.
    let hooks = unsafe {
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0);
        let keys = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), None, 0);
        match (mouse, keys) {
            (Ok(m), Ok(k)) => Some((m, k)),
            (m, k) => {
                for hook in [m, k].into_iter().flatten() {
                    let _ = UnhookWindowsHookEx(hook);
                }
                None
            }
        }
    };
    UNGUARDED.store(hooks.is_none(), Ordering::SeqCst);
    let Some((mouse, keys)) = hooks else {
        return stop(&mut WATCHED.lock().unwrap_or_else(|e| e.into_inner()));
    };
    let mut msg = MSG::default();
    // SAFETY: the standard loop of this thread; a thread timer wakes it once a second.
    unsafe {
        // Without the timer nothing would ever end the hooks.
        let timed = SetTimer(None, 0, 1000, None) != 0;
        loop {
            // -1 is an error, not a message.
            let more = timed && GetMessageW(&mut msg, None, 0, 0).0 > 0;
            if !more || msg.message == WM_TIMER {
                let mut watched = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
                if !more || watched.0.is_none_or(|until| Instant::now() >= until) {
                    // A broken message loop, not the end of the sheets: nothing holds now.
                    UNGUARDED.store(!more, Ordering::SeqCst);
                    // Ended under the lock, so a sheet opening now starts a new thread.
                    let _ = UnhookWindowsHookEx(mouse);
                    let _ = UnhookWindowsHookEx(keys);
                    return stop(&mut watched);
                }
            }
            DispatchMessageW(&msg);
        }
    }
}

/// Forgets what the hooks saw and marks their thread ended; called with the lock held.
fn stop(watched: &mut (Option<Instant>, bool)) {
    for slot in [&ENTER, &SPACE, &BUTTON] {
        slot.store(UP, Ordering::SeqCst);
    }
    CLICK.store(0, Ordering::SeqCst);
    TAB.store(0, Ordering::SeqCst);
    *watched = (None, false);
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let message = wparam.0 as u32;
    if code >= 0 && matches!(message, WM_LBUTTONDOWN | WM_LBUTTONUP) {
        // SAFETY: for WH_MOUSE_LL, lparam points to this struct.
        let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let injected = info.flags & LLMHF_INJECTED != 0;
        let down = message == WM_LBUTTONDOWN;
        BUTTON.store(seen(down, injected), Ordering::SeqCst);
        if down {
            // Only the user's own click on one of Nyx's windows can be a press on the sheet.
            // SAFETY: plain queries.
            let ours = unsafe {
                let mut pid = 0;
                GetWindowThreadProcessId(WindowFromPoint(info.pt), Some(&mut pid));
                pid == GetCurrentProcessId()
            };
            note_press(&CLICK, !injected && ours);
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let message = wparam.0 as u32;
    let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
    if code >= 0 && (down || matches!(message, WM_KEYUP | WM_SYSKEYUP)) {
        // SAFETY: for WH_KEYBOARD_LL, lparam points to this struct.
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if let Ok(key) = u16::try_from(info.vkCode) {
            let injected = (info.flags & LLKHF_INJECTED).0 != 0;
            // The hook runs before this event counts, so a key already down is an auto-repeat.
            // SAFETY: a plain query.
            let is_down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 };
            let modified = || [VK_MENU, VK_CONTROL, VK_SHIFT, VK_LWIN, VK_RWIN].map(is_down);
            if key != VK_TAB.0 || tab_counts(injected, is_down(VK_TAB), modified().contains(&true))
            {
                note_key(key, down, injected);
            }
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyboard_holds_only_on_onayla() {
        let now = Instant::now();
        let mut hold = Hold::new(now);
        assert!(
            hold.key_if(VK_RETURN.0, true, now),
            "Enter on İptal cancels"
        );
        assert!(!hold.key_if(VK_TAB.0, true, now));
        assert!(!hold.key_if(VK_SPACE.0, true, now));
        assert_eq!((hold.focus, hold.key), (1, Some(VK_SPACE.0)));
        hold.release();
        assert_eq!(hold.key, None);
    }

    #[test]
    fn injected_input_never_moves_or_holds_onayla() {
        let now = Instant::now();
        let mut hold = Hold::new(now);
        assert!(!hold.key_if(VK_TAB.0, false, now));
        assert_eq!(hold.focus, 0, "an injected Tab leaves the focus on İptal");
        assert!(
            hold.key_if(VK_RETURN.0, false, now),
            "any Enter on İptal cancels"
        );
        hold.focus = 1;
        assert!(!hold.key_if(VK_RETURN.0, false, now));
        assert_eq!(hold.key, None, "an injected Enter does not hold");
        hold.press_if(false, now);
        let later = now + nyx_kubra::approval::HOLD * 2;
        assert!(
            matches!(hold.at_with(later, true), Verdict::Waiting { held, .. } if held == 0.0),
            "an injected click does not hold"
        );
        hold.press_if(true, later);
        assert_eq!(
            hold.at_with(later + nyx_kubra::approval::HOLD, true),
            Verdict::Approved
        );
    }

    #[test]
    fn a_pointer_hold_ends_when_the_real_button_is_up() {
        let now = Instant::now();
        let mut hold = Hold::new(now);
        hold.press_if(true, now);
        let half = now + nyx_kubra::approval::HOLD / 2;
        assert!(matches!(hold.at_with(half, false), Verdict::Waiting { .. }));
        assert!(
            matches!(
                hold.at_with(now + nyx_kubra::approval::HOLD, true),
                Verdict::Waiting { held, .. } if held == 0.0
            ),
            "a posted press with the button up holds nothing"
        );
    }

    #[test]
    fn a_recorded_press_counts_once_and_only_if_the_users_own() {
        // Its own record: the statics are shared with tests on other threads.
        let press = AtomicU64::new(0);
        note_press(&press, true);
        assert!(take(&press));
        assert!(!take(&press), "one press counts once");
        note_press(&press, true);
        note_press(&press, false);
        assert!(!take(&press), "an injected press replaces the user's");
    }

    #[test]
    fn only_a_fresh_tab_alone_is_recorded_for_the_sheet() {
        assert!(tab_counts(false, false, false));
        assert!(!tab_counts(false, false, true), "Alt+Tab");
        assert!(!tab_counts(false, true, false), "Tab held since before");
        assert!(tab_counts(true, true, true), "an injected one wipes");
    }

    #[test]
    fn the_hooks_tell_the_users_keys_from_injected_ones() {
        assert_eq!(seen(true, false), REAL);
        assert_eq!(seen(true, true), INJECTED);
        assert_eq!(seen(false, false), UP);
        assert_eq!(
            seen(false, true),
            UP,
            "a key let go is up, whoever let it go"
        );
        assert!(fresh(5_000, 5_000 + CLICK_FRESH_MS));
        assert!(
            !fresh(5_000, 5_001 + CLICK_FRESH_MS),
            "an old click is not this press"
        );
        assert!(!fresh(0, 5_000), "no click, or an injected one");
        // F1 is not watched.
        note_key(0x70, true, false);
        assert!(!real_key(0x70));
    }
}
