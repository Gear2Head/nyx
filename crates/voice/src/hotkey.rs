use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
    RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY, WM_QUIT,
};

use crate::{Event, Input, VoiceError};

const ID: i32 = 1;
const WM_REBIND: u32 = WM_APP + 1;
const POLL: Duration = Duration::from_millis(15);
const REPLY_TIMEOUT: Duration = Duration::from_secs(2);

type Reply = (u16, Result<(), HotkeyError>);

/// Skips late answers to earlier requests that timed out.
fn await_reply(
    replies: &Receiver<Reply>,
    sequence: u16,
    timeout: Duration,
) -> Result<(), HotkeyError> {
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match replies.recv_timeout(left) {
            Ok((number, result)) if number == sequence => return result,
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => return Err(HotkeyError::Busy),
            Err(RecvTimeoutError::Disconnected) => return Err(HotkeyError::Stopped),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: u32,
    pub key: u16,
}

impl Default for Hotkey {
    /// Win+Alt+N: Ctrl+Alt is AltGr on Turkish Q keyboards, so it would swallow typed characters.
    fn default() -> Self {
        Self {
            modifiers: MOD_WIN.0 | MOD_ALT.0,
            key: u16::from(b'N'),
        }
    }
}

impl Hotkey {
    /// A bare key would fire while typing; F13-F24 have no typing use.
    fn check(self) -> Result<Self, HotkeyError> {
        let modifiers = MOD_CONTROL.0 | MOD_ALT.0 | MOD_SHIFT.0 | MOD_WIN.0;
        if self.modifiers & modifiers == 0 && !(0x7C..=0x87).contains(&self.key) {
            return Err(HotkeyError::NoModifier);
        }
        Ok(self)
    }

    /// Whether Ctrl, Shift, Alt and Win are held for it.
    pub fn held(self) -> (bool, bool, bool, bool) {
        let has = |key: HOT_KEY_MODIFIERS| self.modifiers & key.0 != 0;
        (has(MOD_CONTROL), has(MOD_SHIFT), has(MOD_ALT), has(MOD_WIN))
    }

    /// The key pressed with them.
    pub fn main(self) -> String {
        match self.key {
            0x20 => "Boşluk".to_owned(),
            key @ 0x70..=0x87 => format!("F{}", key - 0x6F),
            key => char::from(key as u8).to_string(),
        }
    }
}

/// As the user writes it: "Win+Alt+N".
impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (ctrl, shift, alt, win) = self.held();
        for (held, name) in [(ctrl, "Ctrl"), (win, "Win"), (shift, "Shift"), (alt, "Alt")] {
            if held {
                write!(f, "{name}+")?;
            }
        }
        f.write_str(&self.main())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    Empty,
    UnknownKey(String),
    MissingKey,
    TwoKeys,
    NoModifier,
    /// Usually another program already owns the combination.
    Register,
    /// The key is being held, so the listener could not answer in time.
    Busy,
    Stopped,
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("kısayol boş"),
            Self::UnknownKey(key) => write!(f, "bilinmeyen tuş: {key}"),
            Self::MissingKey => f.write_str("kısayolda ana tuş yok"),
            Self::TwoKeys => f.write_str("kısayolda birden fazla ana tuş var"),
            Self::NoModifier => {
                f.write_str("kısayolda Ctrl, Alt, Shift ya da Win olmalı (F13-F24 hariç)")
            }
            Self::Register => f.write_str("kısayol başka bir programda kullanılıyor"),
            Self::Busy => f.write_str("kısayol şu an basılı, sonra tekrar dene"),
            Self::Stopped => f.write_str("kısayol dinleyicisi durdu"),
        }
    }
}

impl FromStr for Hotkey {
    type Err = HotkeyError;

    /// Parses combinations such as `Ctrl+Alt+Space`, `Shift+F9` or `Win+N`.
    fn from_str(text: &str) -> Result<Self, HotkeyError> {
        if text.trim().is_empty() {
            return Err(HotkeyError::Empty);
        }
        let (mut modifiers, mut key) = (0, None);
        for part in text.split('+').map(str::trim) {
            let lower = part.to_ascii_lowercase();
            let modifier = match lower.as_str() {
                "ctrl" | "control" => MOD_CONTROL,
                "alt" => MOD_ALT,
                "shift" => MOD_SHIFT,
                "win" => MOD_WIN,
                _ => HOT_KEY_MODIFIERS(0),
            };
            if modifier.0 != 0 {
                modifiers |= modifier.0;
                continue;
            }
            let code =
                virtual_key(&lower).ok_or_else(|| HotkeyError::UnknownKey(part.to_owned()))?;
            if key.replace(code).is_some() {
                return Err(HotkeyError::TwoKeys);
            }
        }
        Self {
            modifiers,
            key: key.ok_or(HotkeyError::MissingKey)?,
        }
        .check()
    }
}

fn virtual_key(name: &str) -> Option<u16> {
    match name.as_bytes() {
        [c @ (b'a'..=b'z' | b'0'..=b'9')] => Some(u16::from(c.to_ascii_uppercase())),
        _ if name == "space" || name == "boşluk" => Some(0x20),
        [b'f', digits @ ..] => match std::str::from_utf8(digits).ok()?.parse::<u16>().ok()? {
            n @ 1..=24 => Some(0x6F + n),
            _ => None,
        },
        _ => None,
    }
}

/// Owns the hotkey registration on a thread with its own message queue.
pub struct Listener {
    thread_id: u32,
    /// Next request number and the replies, which carry the number they answer.
    replies: Mutex<(u16, Receiver<Reply>)>,
    /// The only request the thread may still apply; 0 once the caller gave up waiting.
    wanted: Arc<AtomicU32>,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    pub fn start(
        hotkey: Hotkey,
        input: SyncSender<Input>,
        events: Sender<Event>,
    ) -> Result<Self, VoiceError> {
        let (ready_tx, ready) = mpsc::channel();
        let (reply_tx, replies) = mpsc::channel();
        let wanted = Arc::new(AtomicU32::new(0));
        let thread = thread::Builder::new()
            .name("nyx-voice-hotkey".into())
            .spawn({
                let wanted = wanted.clone();
                move || run(hotkey, input, events, reply_tx, ready_tx, &wanted)
            })
            .map_err(|error| VoiceError::Thread(error.to_string()))?;
        let thread_id = ready
            .recv()
            .map_err(|error| VoiceError::Thread(error.to_string()))?;
        Ok(Self {
            thread_id,
            replies: Mutex::new((0, replies)),
            wanted,
            thread: Some(thread),
        })
    }

    pub fn set(&self, hotkey: Hotkey) -> Result<(), HotkeyError> {
        let hotkey = hotkey.check()?;
        let mut guard = self.replies.lock().map_err(|_| HotkeyError::Stopped)?;
        let (next, replies) = &mut *guard;
        *next = next.wrapping_add(1).max(1);
        let sequence = u32::from(*next);
        self.wanted.store(sequence, Ordering::SeqCst);
        let wparam = WPARAM(hotkey.modifiers as usize);
        let lparam = LPARAM((hotkey.key as isize) | ((*next as isize) << 16));
        unsafe { PostThreadMessageW(self.thread_id, WM_REBIND, wparam, lparam) }
            .map_err(|_| HotkeyError::Stopped)?;
        let result = await_reply(replies, *next, REPLY_TIMEOUT);
        if result == Err(HotkeyError::Busy) {
            // A Busy answer must not turn into a silent rebind later.
            if self
                .wanted
                .compare_exchange(sequence, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return await_reply(replies, *next, REPLY_TIMEOUT);
            }
        }
        result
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

fn register(hotkey: Hotkey) -> Result<(), HotkeyError> {
    let hotkey = hotkey.check()?;
    let modifiers = HOT_KEY_MODIFIERS(hotkey.modifiers) | MOD_NOREPEAT;
    unsafe { RegisterHotKey(None, ID, modifiers, hotkey.key.into()) }
        .map_err(|_| HotkeyError::Register)
}

fn run(
    mut hotkey: Hotkey,
    input: SyncSender<Input>,
    events: Sender<Event>,
    replies: Sender<Reply>,
    ready: Sender<u32>,
    wanted: &AtomicU32,
) {
    let mut msg = MSG::default();
    // Creates the queue before anyone posts to it.
    let _ = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) };
    if ready.send(unsafe { GetCurrentThreadId() }).is_err() {
        return;
    }
    let mut registered = register(hotkey).is_ok();
    if !registered {
        let _ = events.send(Event::Error(VoiceError::Hotkey(HotkeyError::Register)));
    }
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        match msg.message {
            WM_HOTKEY if msg.wParam.0 == ID as usize => {
                if input.send(Input::HotkeyDown).is_err() {
                    break;
                }
                // The high bit is set while the key is down.
                while unsafe { GetAsyncKeyState(hotkey.key.into()) } < 0 {
                    thread::sleep(POLL);
                }
                if input.send(Input::HotkeyUp).is_err() {
                    break;
                }
            }
            WM_REBIND => {
                let next = Hotkey {
                    modifiers: msg.wParam.0 as u32,
                    key: msg.lParam.0 as u16,
                };
                let sequence = ((msg.lParam.0 as usize) >> 16) as u16;
                if wanted
                    .compare_exchange(u32::from(sequence), 0, Ordering::SeqCst, Ordering::SeqCst)
                    .is_err()
                {
                    let _ = replies.send((sequence, Err(HotkeyError::Busy)));
                    continue;
                }
                if registered {
                    let _ = unsafe { UnregisterHotKey(None, ID) };
                }
                let result = register(next);
                if result.is_ok() {
                    hotkey = next;
                }
                registered = result.is_ok() || register(hotkey).is_ok();
                let _ = replies.send((sequence, result));
            }
            _ => {}
        }
    }
    if registered {
        let _ = unsafe { UnregisterHotKey(None, ID) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combinations() {
        assert_eq!("Win+Alt+N".parse(), Ok(Hotkey::default()));
        assert_eq!(
            "Ctrl+Alt+Space".parse::<Hotkey>().map(|hotkey| hotkey.key),
            Ok(0x20)
        );
        assert_eq!(
            " shift + f9 ".parse(),
            Ok(Hotkey {
                modifiers: MOD_SHIFT.0,
                key: 0x78
            })
        );
        assert_eq!(
            "Win+Control+n".parse(),
            Ok(Hotkey {
                modifiers: MOD_WIN.0 | MOD_CONTROL.0,
                key: u16::from(b'N')
            })
        );
        assert_eq!("F24".parse::<Hotkey>().map(|hotkey| hotkey.key), Ok(0x87));
        assert_eq!("f13".parse::<Hotkey>().map(|hotkey| hotkey.key), Ok(0x7C));
        for text in [
            "Win+Alt+N",
            "Ctrl+Shift+Boşluk",
            "F13",
            "Ctrl+Win+Shift+Alt+7",
        ] {
            assert_eq!(text.parse::<Hotkey>().unwrap().to_string(), text);
        }
    }

    #[test]
    fn rejects_bad_combinations() {
        assert_eq!("".parse::<Hotkey>(), Err(HotkeyError::Empty));
        assert_eq!("N".parse::<Hotkey>(), Err(HotkeyError::NoModifier));
        assert_eq!("F12".parse::<Hotkey>(), Err(HotkeyError::NoModifier));
        assert_eq!("Ctrl+Alt".parse::<Hotkey>(), Err(HotkeyError::MissingKey));
        assert_eq!("Ctrl+A+B".parse::<Hotkey>(), Err(HotkeyError::TwoKeys));
        assert_eq!(
            "Ctrl+F25".parse::<Hotkey>(),
            Err(HotkeyError::UnknownKey("F25".into()))
        );
        assert_eq!(
            "Ctrl+Ü".parse::<Hotkey>(),
            Err(HotkeyError::UnknownKey("Ü".into()))
        );
        assert_eq!(
            "Ctrl++".parse::<Hotkey>(),
            Err(HotkeyError::UnknownKey("".into()))
        );
    }

    #[test]
    fn replies_to_older_requests_are_skipped() {
        let (send, replies) = mpsc::channel();
        let short = Duration::from_millis(20);
        send.send((1, Err(HotkeyError::Register))).ok();
        send.send((2, Ok(()))).ok();
        assert_eq!(await_reply(&replies, 2, short), Ok(()));
        assert_eq!(await_reply(&replies, 3, short), Err(HotkeyError::Busy));
        send.send((3, Err(HotkeyError::Register))).ok();
        drop(send);
        assert_eq!(await_reply(&replies, 4, short), Err(HotkeyError::Stopped));
    }
}
