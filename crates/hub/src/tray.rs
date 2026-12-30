//! Notification area icon with a plain Win32 menu. Its hidden window lives on the main thread,
//! whose event loop delivers the messages.

use std::{cell::Cell, io, time::Duration};

use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{
                MOD_ALT, MOD_NOREPEAT, MOD_WIN, RegisterHotKey, UnregisterHotKey, VK_SPACE,
            },
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW,
                DefWindowProcW, DestroyMenu, DestroyWindow, FindWindowW, GetCursorPos,
                GetSystemMetrics, GetWindowThreadProcessId, HICON, IMAGE_ICON, LR_DEFAULTCOLOR,
                LoadImageW, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING,
                PostMessageW, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON,
                SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
                WM_APP, WM_CONTEXTMENU, WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONUP, WM_NULL,
                WM_RBUTTONUP, WNDCLASSW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
            },
        },
    },
    core::{HSTRING, PCWSTR, w},
};

use crate::{bar, interface::pick};

const CLASS: PCWSTR = w!("GearTech.Nyx.Tray");
const WM_ICON: u32 = WM_APP + 1;
const WM_OPEN: u32 = WM_APP + 2;
const ICON_ID: u32 = 1;
const BAR_KEY: i32 = 1;
/// The recording's hotkey.
const RECORD_KEY: i32 = 4;
/// The action wheel's hotkey.
const RING_KEY: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Open,
    /// The window of the coding agents.
    Agents,
    /// The window of the meeting notes.
    Meetings,
    /// Begins a recording of the screen, or ends the one that runs.
    Record {
        microphone: bool,
    },
    /// The window of the updates.
    Update,
    /// Nyx says hello on the island.
    Greet,
    Light,
    Game,
    Music,
    /// The island's short sounds.
    Sounds,
    Quit,
    /// Windows is shutting down or the user logs off; there is no time left after this returns.
    EndSession,
}

/// Which of the switches in the menu are on.
#[derive(Clone, Copy, Default)]
pub struct Checks {
    pub light: bool,
    pub game: bool,
    pub music: bool,
    pub sounds: bool,
    /// A meeting is written down now.
    pub meeting: bool,
    /// The screen is recorded now.
    pub recording: bool,
    /// Nyx can say hello now; else its entry is grey.
    pub greet: bool,
}

pub struct Handlers {
    pub checks: fn() -> Checks,
    pub run: fn(Command),
}

thread_local! {
    static HANDLERS: Cell<Option<&'static Handlers>> = const { Cell::new(None) };
    /// Explorer broadcasts this after it restarted and lost every icon.
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
    static ICON: Cell<HICON> = const { Cell::new(HICON(std::ptr::null_mut())) };
}

pub struct Tray(HWND);

impl Tray {
    pub fn new(handlers: &'static Handlers) -> io::Result<Self> {
        HANDLERS.set(Some(handlers));
        // SAFETY: plain window creation; every string is static and the procedure is `'static`.
        unsafe {
            let instance = HINSTANCE::from(GetModuleHandleW(None)?);
            TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
            let icon = LoadImageW(
                Some(instance),
                PCWSTR(std::ptr::without_provenance(ICON_ID as usize)),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR,
            )?;
            ICON.set(HICON(icon.0));
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(io::Error::last_os_error());
            }
            // Not a message-only window, because those do not get the TaskbarCreated broadcast.
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS,
                w!("Nyx"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?;
            // Explorer may still be starting; its broadcast adds the icon then.
            add_icon(hwnd);
            // One that another program holds only fails; the settings page then says so.
            let modifiers = MOD_WIN | MOD_ALT | MOD_NOREPEAT;
            let key = RegisterHotKey(Some(hwnd), BAR_KEY, modifiers, u32::from(VK_SPACE.0));
            bar::hotkey(key.is_ok());
            // Win+Alt+E, for "ekran"; one that another program holds only fails.
            let _ = RegisterHotKey(Some(hwnd), RECORD_KEY, modifiers, u32::from(b'E'));
            // Win+Alt+X; one that another program holds only fails.
            let _ = RegisterHotKey(Some(hwnd), RING_KEY, modifiers, u32::from(b'X'));
            Ok(Self(hwnd))
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let data = icon_data(self.0);
        // SAFETY: removes the icon and the window that `new` created on this thread.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            let _ = UnregisterHotKey(Some(self.0), BAR_KEY);
            let _ = UnregisterHotKey(Some(self.0), RECORD_KEY);
            let _ = UnregisterHotKey(Some(self.0), RING_KEY);
            let _ = DestroyWindow(self.0);
        }
    }
}

/// Asks the running instance to show its window. It may still be starting, for example with
/// Windows, so its tray window gets a few seconds to appear.
pub fn show_running_instance() {
    for _ in 0..50 {
        // SAFETY: the window may vanish in between, which only makes the calls fail.
        unsafe {
            if let Ok(hwnd) = FindWindowW(CLASS, None) {
                let mut process = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut process));
                let _ = AllowSetForegroundWindow(process);
                let _ = PostMessageW(Some(hwnd), WM_OPEN, WPARAM(0), LPARAM(0));
                return;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_ICON,
        hIcon: ICON.get(),
        ..Default::default()
    };
    for (slot, c) in data.szTip.iter_mut().zip("Nyx".encode_utf16()) {
        *slot = c;
    }
    data
}

fn add_icon(hwnd: HWND) {
    // SAFETY: the structure is complete and lives for the whole call.
    let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &icon_data(hwnd)) };
}

fn show_menu(hwnd: HWND, handlers: &Handlers) -> Option<Command> {
    let checks = (handlers.checks)();
    let update = crate::update::label();
    let record = if checks.recording {
        pick("Ekran kaydını bitir", "Stop screen recording")
    } else {
        pick("Ekranı kaydet", "Record the screen")
    };
    // Without a command it is the bar's, which the hub's window has no part in.
    let items = [
        (Some(Command::Open), pick("Aç", "Open"), false),
        (None, pick("Nyx'e yaz", "Type to Nyx"), false),
        (Some(Command::Agents), pick("Ajanlar", "Agents"), false),
        (
            Some(Command::Meetings),
            pick("Toplantı notları", "Meeting notes"),
            checks.meeting,
        ),
        (
            Some(Command::Record { microphone: false }),
            record,
            checks.recording,
        ),
        (
            Some(Command::Record { microphone: true }),
            pick(
                "Ekranı mikrofonla kaydet",
                "Record the screen with microphone",
            ),
            false,
        ),
        (
            Some(Command::Greet),
            pick("Karşılamayı göster", "Show greeting"),
            false,
        ),
        (
            Some(Command::Light),
            pick("Işık açık", "Light on"),
            checks.light,
        ),
        (
            Some(Command::Game),
            pick("Oyun tepkileri", "Game reactions"),
            checks.game,
        ),
        (
            Some(Command::Music),
            pick("Müzik ritmi", "Music rhythm"),
            checks.music,
        ),
        (
            Some(Command::Sounds),
            pick("Ada sesleri", "Island sounds"),
            checks.sounds,
        ),
        (Some(Command::Update), &update, false),
        (Some(Command::Quit), pick("Çık", "Quit"), false),
    ];
    // SAFETY: the menu is destroyed on every path after creation, and the strings outlive the
    // calls that copy them.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (i, (command, text, checked)) in items.iter().enumerate() {
            if matches!(command, Some(Command::Light | Command::Update)) {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
            let check = if *checked {
                MF_CHECKED
            } else if *command == Some(Command::Greet) && !checks.greet
                || *command == Some(Command::Record { microphone: true }) && checks.recording
            {
                MF_GRAYED
            } else {
                MENU_ITEM_FLAGS(0)
            };
            let _ = AppendMenuW(menu, MF_STRING | check, i + 1, &HSTRING::from(*text));
        }
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Without this the menu stays open when the user clicks elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            at.x,
            at.y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        let index = usize::try_from(chosen.0).ok()?.checked_sub(1)?;
        let (command, ..) = *items.get(index)?;
        if command.is_none() {
            // Once the menu has let go of the front.
            slint::Timer::single_shot(Duration::ZERO, bar::from_tray);
        }
        command
    }
}

extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_HOTKEY && w.0 == BAR_KEY as usize {
        bar::toggle();
        return LRESULT(0);
    }
    if message == WM_HOTKEY && w.0 == RECORD_KEY as usize {
        crate::recording::toggle(false);
        return LRESULT(0);
    }
    if message == WM_HOTKEY && w.0 == RING_KEY as usize {
        crate::ring::toggle();
        return LRESULT(0);
    }
    let command = HANDLERS.get().and_then(|handlers| {
        let command = match message {
            WM_OPEN => Some(Command::Open),
            WM_ENDSESSION if w.0 != 0 => Some(Command::EndSession),
            WM_ICON => match l.0 as u32 {
                WM_LBUTTONUP => Some(Command::Open),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd, handlers),
                _ => None,
            },
            _ => None,
        };
        command.map(|c| (handlers, c))
    });
    if let Some((handlers, command)) = command {
        (handlers.run)(command);
        return LRESULT(0);
    }
    if message != 0 && message == TASKBAR_CREATED.get() {
        add_icon(hwnd);
    }
    // SAFETY: forwards the arguments Windows passed in.
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}
