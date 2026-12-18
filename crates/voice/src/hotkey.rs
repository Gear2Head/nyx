use std::fmt;
use std::str::FromStr;
use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::sync::{Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: u32,
    pub key: u16,
}

impl Default for Hotkey {
    fn default() -> Self {
        Self {
            modifiers: MOD_CONTROL.0 | MOD_ALT.0,
            key: 0x20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyError {
    Empty,
    UnknownKey(String),
    MissingKey,
    TwoKeys,
    /// Usually another program already owns the combination.
    Register,
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("kısayol boş"),
            Self::UnknownKey(key) => write!(f, "bilinmeyen tuş: {key}"),
            Self::MissingKey => f.write_str("kısayolda ana tuş yok"),
            Self::TwoKeys => f.write_str("kısayolda birden fazla ana tuş var"),
            Self::Register => f.write_str("kısayol başka bir programda kullanılıyor"),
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
        Ok(Self {
            modifiers,
            key: key.ok_or(HotkeyError::MissingKey)?,
        })
    }
}

fn virtual_key(name: &str) -> Option<u16> {
    match name.as_bytes() {
        [c @ (b'a'..=b'z' | b'0'..=b'9')] => Some(u16::from(c.to_ascii_uppercase())),
        _ if name == "space" => Some(0x20),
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
    replies: Mutex<Receiver<Result<(), HotkeyError>>>,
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
        let thread = thread::Builder::new()
            .name("nyx-voice-hotkey".into())
            .spawn(move || run(hotkey, input, events, reply_tx, ready_tx))
            .map_err(|error| VoiceError::Thread(error.to_string()))?;
        let thread_id = ready
            .recv()
            .map_err(|error| VoiceError::Thread(error.to_string()))?;
        Ok(Self {
            thread_id,
            replies: Mutex::new(replies),
            thread: Some(thread),
        })
    }

    pub fn set(&self, hotkey: Hotkey) -> Result<(), HotkeyError> {
        let replies = self.replies.lock().map_err(|_| HotkeyError::Register)?;
        let wparam = WPARAM(hotkey.modifiers as usize);
        let lparam = LPARAM(hotkey.key as isize);
        unsafe { PostThreadMessageW(self.thread_id, WM_REBIND, wparam, lparam) }
            .map_err(|_| HotkeyError::Register)?;
        replies
            .recv_timeout(Duration::from_secs(2))
            .unwrap_or(Err(HotkeyError::Register))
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
    let modifiers = HOT_KEY_MODIFIERS(hotkey.modifiers) | MOD_NOREPEAT;
    unsafe { RegisterHotKey(None, ID, modifiers, hotkey.key.into()) }
        .map_err(|_| HotkeyError::Register)
}

fn run(
    mut hotkey: Hotkey,
    input: SyncSender<Input>,
    events: Sender<Event>,
    replies: Sender<Result<(), HotkeyError>>,
    ready: Sender<u32>,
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
                if registered {
                    let _ = unsafe { UnregisterHotKey(None, ID) };
                }
                let result = register(next);
                if result.is_ok() {
                    hotkey = next;
                }
                registered = result.is_ok() || register(hotkey).is_ok();
                let _ = replies.send(result);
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
        assert_eq!("Ctrl+Alt+Space".parse(), Ok(Hotkey::default()));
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
    }

    #[test]
    fn rejects_bad_combinations() {
        assert_eq!("".parse::<Hotkey>(), Err(HotkeyError::Empty));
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
}
