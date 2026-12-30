//! Hold to dictate: Ctrl and Win, or another [`Chord`], held together, told from the user's own keys
//! by a low-level hook. Pressed twice in a row, it dictates without being held, until a press or
//! Esc. The hook only watches, but for that Esc, which the program in front does not get. Alt is no
//! part of it, so AltGr on a Turkish Q keyboard, which Windows sends as Ctrl and Alt, cannot begin
//! it, nor can a shortcut with Win+Alt. What a program injects (SendInput) is never the user's key
//! and is left out.
//!
//! The key logic and the key that keeps the Start menu shut are adapted from Coucou's Flow
//! dictation, MIT, Copyright (c) 2026 Louis Raillé; see THIRD-PARTY-NOTICES.md.

use std::cell::RefCell;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LSHIFT,
    VK_LWIN, VK_MENU, VK_RCONTROL, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, KBDLLHOOKSTRUCT, KillTimer, LLKHF_INJECTED, MSG, PM_NOREMOVE,
    PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
};

use crate::{Event, VoiceError};

/// How long both keys are held before it begins, in milliseconds, so Ctrl+Win+Right and the like
/// never open the microphone.
const ARM: u32 = 200;
/// How often it is looked whether they still are: a locked screen swallows the release.
const LOOK: u32 = 100;
/// A press shorter than this is one of the two that dictate hands-free, and the second has to begin
/// this soon after it, in milliseconds.
const TAP: u32 = 400;
/// The scan code of the Ctrl that Windows makes up for AltGr.
const ALTGR_CTRL: u32 = 0x21D;
/// A key no keyboard has. Pressed while Win is held, letting Win go opens no Start menu.
const NO_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

/// What the held keys ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Began,
    /// Pressed twice: it goes on without the keys, see [`hands_free`].
    Twice,
    /// Let go, or pressed once more while hands-free: what was said is wanted.
    LetGo,
    /// Another key made a shortcut of it, its release was never seen, or Esc ended a hands-free one:
    /// nothing is wanted.
    Dropped,
}

/// The keys that are held to dictate. Win is in each: Windows keeps Ctrl+Shift and Alt+Shift for the
/// keyboard's language, Ctrl+Alt is AltGr, and Nyx's own shortcuts begin with Win+Alt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Chord {
    #[default]
    CtrlWin,
    ShiftWin,
    CtrlShiftWin,
}

impl Chord {
    pub const ALL: [Self; 3] = [Self::CtrlWin, Self::ShiftWin, Self::CtrlShiftWin];

    /// Whether Ctrl and Shift are held for it.
    pub fn keys(self) -> (bool, bool) {
        (self != Self::ShiftWin, self != Self::CtrlWin)
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::CtrlWin => "Ctrl+Win",
            Self::ShiftWin => "Shift+Win",
            Self::CtrlShiftWin => "Ctrl+Shift+Win",
        })
    }
}

/// The place in [`Chord::ALL`] of the keys that are watched.
static CHORD: AtomicU8 = AtomicU8::new(0);
/// A hands-free dictation is heard now.
static FREE: AtomicBool = AtomicBool::new(false);

/// Dictates while `chord` is held, from its next press on.
pub fn hold_with(chord: Chord) {
    CHORD.store(chord as u8, Ordering::Relaxed);
}

/// Whether a hands-free dictation is heard: while it is, the next press or Esc ends it. The hub
/// tells, as it also ends for reasons no key knows of.
pub fn hands_free(on: bool) {
    FREE.store(on, Ordering::Relaxed);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    /// Left and right are told apart, as either may be held.
    Ctrl(usize),
    Win(usize),
    Shift(usize),
    Esc,
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Idle,
    /// Both are held, but not for [`ARM`] yet.
    Arming,
    On,
    /// It ended with both still held; one has to be let go before the next.
    Spent,
}

/// What a key or a look changes for the timer and the listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Nothing,
    /// [`Keys::look`] is due after [`ARM`].
    Arm,
    Disarm,
    Tell(Hold),
}

/// What the keyboard says itself, whatever the hook saw or missed.
#[derive(Debug, Clone, Copy)]
struct Down {
    ctrl: bool,
    win: bool,
    shift: bool,
    alt: bool,
}

/// The user's own Ctrl, Win and Shift keys.
#[derive(Debug, Default)]
struct Keys {
    chord: Chord,
    ctrl: [bool; 2],
    win: [bool; 2],
    shift: [bool; 2],
    stage: Stage,
    /// When the press now held began, on the clock of the events.
    pressed: u32,
    /// When the last short press ended; nothing came since.
    tapped: Option<u32>,
    /// This press is the second of two.
    second: bool,
}

impl Keys {
    fn both(&self) -> bool {
        let (ctrl, shift) = self.chord.keys();
        self.win.contains(&true)
            && (!ctrl || self.ctrl.contains(&true))
            && (!shift || self.shift.contains(&true))
    }

    /// A key at `now`, while a dictation goes on hands-free if `free`.
    fn key(&mut self, key: Key, down: bool, now: u32, free: bool) -> Step {
        let step = self.turn(key, down, free);
        let soon = |since: u32| now.wrapping_sub(since) < TAP;
        match step {
            Step::Arm => {
                self.pressed = now;
                self.second = self.tapped.take().is_some_and(soon);
            }
            Step::Disarm | Step::Tell(Hold::LetGo)
                if self.stage == Stage::Idle && soon(self.pressed) =>
            {
                if self.second {
                    return Step::Tell(Hold::Twice);
                }
                self.tapped = Some(now);
                // Too short to have said anything.
                if step != Step::Disarm {
                    return Step::Tell(Hold::Dropped);
                }
            }
            _ => {}
        }
        step
    }

    fn turn(&mut self, key: Key, down: bool, free: bool) -> Step {
        let (ctrl, shift) = self.chord.keys();
        // One that is no part of the chord makes another shortcut of it.
        let key = match key {
            Key::Ctrl(_) if !ctrl => Key::Other,
            Key::Shift(_) if !shift => Key::Other,
            key => key,
        };
        match key {
            Key::Ctrl(side) => self.ctrl[side] = down,
            Key::Win(side) => self.win[side] = down,
            Key::Shift(side) => self.shift[side] = down,
            Key::Esc if down && free => return Step::Tell(Hold::Dropped),
            Key::Esc | Key::Other if down => {
                self.tapped = None;
                return match self.stage {
                    Stage::Idle | Stage::Spent => Step::Nothing,
                    Stage::Arming => self.to(Stage::Spent, Step::Disarm),
                    Stage::On => self.to(Stage::Spent, Step::Tell(Hold::Dropped)),
                };
            }
            Key::Esc | Key::Other => return Step::Nothing,
        }
        match (self.stage, self.both()) {
            (Stage::Idle, true) if free => self.to(Stage::Spent, Step::Tell(Hold::LetGo)),
            (Stage::Idle, true) => self.to(Stage::Arming, Step::Arm),
            (Stage::Arming, false) => self.to(Stage::Idle, Step::Disarm),
            (Stage::On, false) => self.to(Stage::Idle, Step::Tell(Hold::LetGo)),
            (Stage::Spent, false) => self.to(Stage::Idle, Step::Nothing),
            _ => Step::Nothing,
        }
    }

    /// The timer went off: it begins, or ends when the keys are up though nobody said so.
    fn look(&mut self, down: Down) -> Step {
        let (ctrl, shift) = self.chord.keys();
        let held = down.win && (!ctrl || down.ctrl) && (!shift || down.shift);
        let more = down.alt || (!ctrl && down.ctrl) || (!shift && down.shift);
        match self.stage {
            Stage::Idle | Stage::Spent => Step::Disarm,
            Stage::Arming if held && !more && self.second => {
                self.to(Stage::Spent, Step::Tell(Hold::Twice))
            }
            Stage::Arming if held && !more => self.to(Stage::On, Step::Tell(Hold::Began)),
            Stage::Arming if held => self.to(Stage::Spent, Step::Disarm),
            Stage::On if held => Step::Nothing,
            stage => {
                *self = Self {
                    chord: self.chord,
                    ..Self::default()
                };
                if stage == Stage::On {
                    Step::Tell(Hold::Dropped)
                } else {
                    Step::Disarm
                }
            }
        }
    }

    fn to(&mut self, stage: Stage, step: Step) -> Step {
        self.stage = stage;
        step
    }
}

/// The key of a hook's event; `None` for one that counts for nothing.
fn told(key: u32, scan: u32, injected: bool) -> Option<Key> {
    let is = |of: VIRTUAL_KEY| key == u32::from(of.0);
    if injected || scan == ALTGR_CTRL {
        None
    } else if is(VK_LCONTROL) {
        Some(Key::Ctrl(0))
    } else if is(VK_RCONTROL) {
        Some(Key::Ctrl(1))
    } else if is(VK_LWIN) {
        Some(Key::Win(0))
    } else if is(VK_RWIN) {
        Some(Key::Win(1))
    } else if is(VK_LSHIFT) {
        Some(Key::Shift(0))
    } else if is(VK_RSHIFT) {
        Some(Key::Shift(1))
    } else if is(VK_ESCAPE) {
        Some(Key::Esc)
    } else {
        Some(Key::Other)
    }
}

/// What the hook's thread holds; Windows calls the hook on that thread.
struct Watch {
    keys: Keys,
    timer: Option<usize>,
    events: Sender<Event>,
    /// Esc ended a dictation and is still down; its repeats are kept from the program in front too,
    /// which would close a window with them.
    esc: bool,
}

thread_local! {
    static WATCH: RefCell<Option<Watch>> = const { RefCell::new(None) };
}

impl Watch {
    /// Takes the keys the user chose since, once none of the old ones is at work.
    fn follow(&mut self) {
        let chord = Chord::ALL[usize::from(CHORD.load(Ordering::Relaxed)) % Chord::ALL.len()];
        if self.keys.chord != chord && self.keys.stage == Stage::Idle {
            self.keys = Keys {
                chord,
                ..Keys::default()
            };
        }
    }

    fn take(&mut self, step: Step) {
        match step {
            Step::Nothing => {}
            Step::Arm => self.every(Some(ARM)),
            Step::Disarm => self.every(None),
            Step::Tell(hold) => {
                self.every((hold == Hold::Began).then_some(LOOK));
                // Fails only once nobody listens any more.
                let _ = self.events.send(Event::Hold(hold));
            }
        }
    }

    /// Looks every so many milliseconds from now on, or no more.
    fn every(&mut self, ms: Option<u32>) {
        // SAFETY: this thread's own timers.
        unsafe {
            if let Some(timer) = self.timer.take() {
                let _ = KillTimer(None, timer);
            }
            self.timer = ms
                .map(|ms| SetTimer(None, 0, ms, None))
                .filter(|id| *id != 0);
        }
    }
}

fn down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: plain query; the high bit is set while the key is down.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let pressed = match wparam.0 as u32 {
        WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
        WM_KEYUP | WM_SYSKEYUP => Some(false),
        _ => None,
    };
    if let Some(pressed) = pressed.filter(|_| code >= 0) {
        // SAFETY: for WH_KEYBOARD_LL, lparam points to this struct.
        let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let injected = (info.flags & LLKHF_INJECTED).0 != 0;
        if let Some(key) = told(info.vkCode, info.scanCode, injected) {
            let told = WATCH.with(|watch| {
                // Taken only while a look is under way, which this cannot interrupt.
                let mut watch = watch.try_borrow_mut().ok()?;
                let watch = watch.as_mut()?;
                let free = FREE.load(Ordering::Relaxed);
                watch.follow();
                let step = watch.keys.key(key, pressed, info.time, free);
                let mut mine = false;
                if key == Key::Esc {
                    mine = watch.esc || step == Step::Tell(Hold::Dropped) && free;
                    watch.esc = mine && pressed;
                }
                watch.take(step);
                // A short second press never comes to a look, which does it for the others.
                let second = step == Step::Arm && watch.keys.second;
                let start = pressed && (second || step == Step::Tell(Hold::LetGo));
                Some((mine, start))
            });
            match told {
                Some((true, _)) => return LRESULT(1),
                Some((_, true)) => keep_start_shut(),
                _ => {}
            }
        }
    }
    // SAFETY: passes the event on unchanged.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn look() {
    let now = Down {
        ctrl: down(VK_CONTROL),
        win: down(VK_LWIN) || down(VK_RWIN),
        shift: down(VK_SHIFT),
        alt: down(VK_MENU),
    };
    let step = WATCH.with_borrow_mut(|watch| {
        let watch = watch.as_mut()?;
        let step = watch.keys.look(now);
        watch.take(step);
        Some(step)
    });
    // Outside the borrow, as Windows hands the hook this key too.
    if let Some(Step::Tell(Hold::Began | Hold::Twice)) = step {
        keep_start_shut();
    }
}

fn keep_start_shut() {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: NO_KEY,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let keys = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
    // SAFETY: the inputs are whole. Refused, the Start menu opens at worst.
    unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
}

/// Watches the keys on a thread of its own until dropped.
pub struct Listener {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    pub fn start(events: Sender<Event>) -> Result<Self, VoiceError> {
        let failed = |why: String| VoiceError::Hold(why);
        let (ready_tx, ready) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("nyx-voice-hold".into())
            .spawn(move || run(events, &ready_tx))
            .map_err(|error| failed(error.to_string()))?;
        let thread_id = ready
            .recv()
            .map_err(|error| failed(error.to_string()))?
            .map_err(|error| failed(error.to_string()))?;
        Ok(Self {
            thread_id,
            thread: Some(thread),
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // Fails only if the thread already ended, which the join then confirms.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(events: Sender<Event>, ready: &Sender<windows::core::Result<u32>>) {
    let mut msg = MSG::default();
    WATCH.set(Some(Watch {
        keys: Keys::default(),
        timer: None,
        events,
        esc: false,
    }));
    // SAFETY: the hook lives as long as this thread, which pumps its messages; the queue is made
    // before anyone posts to it.
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0) {
            Ok(hook) => hook,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        if ready.send(Ok(GetCurrentThreadId())).is_ok() {
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.message == WM_TIMER {
                    look();
                }
            }
        }
        let _ = UnhookWindowsHookEx(hook);
    }
    WATCH.set(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Key = Key::Ctrl(0);
    const WIN: Key = Key::Win(0);
    const HELD: Down = Down {
        ctrl: true,
        win: true,
        shift: false,
        alt: false,
    };
    const UP: Down = Down {
        ctrl: false,
        win: false,
        shift: false,
        alt: false,
    };

    /// A press at 0, or a release when it is long since.
    fn press(keys: &mut Keys, key: Key, down: bool) -> Step {
        keys.key(key, down, if down { 0 } else { TAP }, false)
    }

    fn arming() -> Keys {
        let mut keys = Keys::default();
        assert_eq!(press(&mut keys, CTRL, true), Step::Nothing);
        assert_eq!(press(&mut keys, WIN, true), Step::Arm);
        keys
    }

    fn on() -> Keys {
        let mut keys = arming();
        assert_eq!(keys.look(HELD), Step::Tell(Hold::Began));
        keys
    }

    #[test]
    fn it_begins_once_both_were_held_and_ends_when_either_is_let_go() {
        for first in [CTRL, WIN] {
            let mut keys = on();
            assert_eq!(keys.look(HELD), Step::Nothing, "still held");
            assert_eq!(press(&mut keys, first, false), Step::Tell(Hold::LetGo));
            let last = if first == CTRL { WIN } else { CTRL };
            assert_eq!(press(&mut keys, last, false), Step::Nothing, "told once");
        }
        let mut keys = Keys::default();
        assert_eq!(press(&mut keys, Key::Win(1), true), Step::Nothing);
        assert_eq!(
            press(&mut keys, Key::Ctrl(1), true),
            Step::Arm,
            "the right ones"
        );
    }

    #[test]
    fn a_repeating_key_changes_nothing() {
        let mut keys = arming();
        assert_eq!(press(&mut keys, WIN, true), Step::Nothing);
        assert_eq!(keys.look(HELD), Step::Tell(Hold::Began));
        for key in [WIN, CTRL, WIN] {
            assert_eq!(press(&mut keys, key, true), Step::Nothing);
        }
        assert_eq!(press(&mut keys, WIN, false), Step::Tell(Hold::LetGo));
    }

    #[test]
    fn a_short_press_begins_nothing() {
        let mut keys = arming();
        assert_eq!(press(&mut keys, WIN, false), Step::Disarm);
        assert_eq!(keys.look(UP), Step::Disarm, "a late timer");
        assert_eq!(press(&mut keys, WIN, true), Step::Arm, "Ctrl is still held");
    }

    #[test]
    fn another_key_makes_it_a_shortcut() {
        let mut keys = arming();
        assert_eq!(press(&mut keys, Key::Other, true), Step::Disarm);
        assert_eq!(press(&mut keys, Key::Other, false), Step::Nothing);
        assert_eq!(keys.look(HELD), Step::Disarm, "not until let go");
        assert_eq!(press(&mut keys, CTRL, true), Step::Nothing, "a repeat");
        assert_eq!(press(&mut keys, CTRL, false), Step::Nothing);
        assert_eq!(press(&mut keys, CTRL, true), Step::Arm);

        let mut keys = on();
        assert_eq!(
            press(&mut keys, Key::Other, true),
            Step::Tell(Hold::Dropped)
        );
        assert_eq!(
            press(&mut keys, WIN, false),
            Step::Nothing,
            "no paste after that"
        );
    }

    #[test]
    fn alt_or_shift_held_before_keeps_it_from_beginning() {
        for more in [
            Down { alt: true, ..HELD },
            Down {
                shift: true,
                ..HELD
            },
        ] {
            let mut keys = arming();
            assert_eq!(keys.look(more), Step::Disarm);
            assert_eq!(keys.look(HELD), Step::Disarm);
        }
    }

    #[test]
    fn two_short_presses_dictate_hands_free_and_one_more_ends_it() {
        // The second may be let go at once or stay down.
        for stays in [false, true] {
            let mut keys = Keys::default();
            keys.key(CTRL, true, 1000, false);
            assert_eq!(keys.key(WIN, true, 1000, false), Step::Arm);
            assert_eq!(keys.key(WIN, false, 1100, false), Step::Disarm);
            assert_eq!(keys.key(WIN, true, 1300, false), Step::Arm);
            if stays {
                assert_eq!(keys.look(HELD), Step::Tell(Hold::Twice));
                assert_eq!(keys.key(WIN, false, 2000, true), Step::Nothing);
            } else {
                let twice = keys.key(WIN, false, 1400, false);
                assert_eq!(twice, Step::Tell(Hold::Twice));
            }
            assert_eq!(
                keys.key(Key::Other, true, 2500, true),
                Step::Nothing,
                "typing"
            );
            assert_eq!(keys.key(WIN, true, 3000, true), Step::Tell(Hold::LetGo));
            assert_eq!(keys.key(WIN, false, 3050, false), Step::Nothing);
            assert_eq!(keys.key(WIN, true, 3100, false), Step::Arm);
            assert_eq!(
                keys.key(WIN, false, 3150, false),
                Step::Disarm,
                "not the second"
            );
        }
    }

    #[test]
    fn a_late_second_press_or_a_key_between_is_no_double_press() {
        for (key, at) in [(None, 1100 + TAP), (Some(Key::Other), 1200)] {
            let mut keys = Keys::default();
            keys.key(CTRL, true, 1000, false);
            keys.key(WIN, true, 1000, false);
            keys.key(WIN, false, 1100, false);
            if let Some(key) = key {
                keys.key(key, true, 1150, false);
            }
            keys.key(WIN, true, at, false);
            assert_eq!(keys.key(WIN, false, at + 50, false), Step::Disarm);
        }
    }

    #[test]
    fn a_press_that_just_began_to_listen_counts_as_short() {
        let mut keys = on();
        assert_eq!(keys.key(WIN, false, 300, false), Step::Tell(Hold::Dropped));
        assert_eq!(keys.key(WIN, true, 400, false), Step::Arm);
        assert_eq!(keys.look(HELD), Step::Tell(Hold::Twice));
    }

    #[test]
    fn esc_ends_only_a_hands_free_one() {
        let mut keys = Keys::default();
        assert_eq!(keys.key(Key::Esc, true, 0, false), Step::Nothing);
        let ends = keys.key(Key::Esc, true, 0, true);
        assert_eq!(ends, Step::Tell(Hold::Dropped));
        assert_eq!(keys.key(Key::Esc, false, 0, true), Step::Nothing);
    }

    #[test]
    fn another_chord_needs_its_own_keys() {
        const SHIFT: Key = Key::Shift(0);
        for chord in Chord::ALL {
            let (ctrl, shift) = chord.keys();
            let mut keys = Keys {
                chord,
                ..Keys::default()
            };
            let mut arms = Step::Nothing;
            for key in [ctrl.then_some(CTRL), shift.then_some(SHIFT), Some(WIN)] {
                assert_eq!(arms, Step::Nothing);
                arms = key.map_or(arms, |key| press(&mut keys, key, true));
            }
            assert_eq!(arms, Step::Arm, "{chord}");
            let held = Down {
                ctrl,
                shift,
                ..HELD
            };
            assert_eq!(keys.look(held), Step::Tell(Hold::Began), "{chord}");
        }
        assert_eq!(Chord::ALL.map(|chord| chord as usize), [0, 1, 2]);
    }

    #[test]
    fn a_release_nobody_saw_never_begins_or_pastes() {
        // Win+L: the lock screen gets the release of Win.
        let mut keys = Keys::default();
        press(&mut keys, WIN, true);
        assert_eq!(press(&mut keys, CTRL, true), Step::Arm);
        let ctrl = Down { win: false, ..HELD };
        assert_eq!(keys.look(ctrl), Step::Disarm);
        assert_eq!(
            press(&mut keys, CTRL, true),
            Step::Nothing,
            "Win is forgotten"
        );

        let mut keys = on();
        assert_eq!(keys.look(UP), Step::Tell(Hold::Dropped));
        assert_eq!(press(&mut keys, CTRL, true), Step::Nothing);
    }

    #[test]
    fn only_the_user_s_own_keys_count() {
        let (ctrl, win) = (u32::from(VK_LCONTROL.0), u32::from(VK_LWIN.0));
        assert_eq!(told(ctrl, 0x1D, false), Some(CTRL));
        assert_eq!(told(win, 0x5B, false), Some(WIN));
        assert_eq!(told(u32::from(b'V'), 0x2F, false), Some(Key::Other));
        for key in [ctrl, win, u32::from(b'V'), u32::from(NO_KEY.0)] {
            assert_eq!(told(key, 0, true), None, "injected");
        }
    }

    #[test]
    fn altgr_with_win_is_not_ctrl_with_win() {
        let mut keys = Keys::default();
        press(&mut keys, WIN, true);
        assert_eq!(told(u32::from(VK_LCONTROL.0), ALTGR_CTRL, false), None);
        let alt = told(0xA5, 0x38, false).expect("a key");
        assert_eq!(press(&mut keys, alt, true), Step::Nothing);
        assert_eq!(keys.stage, Stage::Idle);
    }
}
