//! What must hold before any input is sent, and the input itself.

use windows::Win32::Foundation::{HANDLE, HWND, POINT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetUserObjectInformationW,
    OpenInputDesktop, UOI_NAME,
};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationElement};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GUITHREADINFO, GWL_STYLE, GetAncestor, GetClassNameW, GetForegroundWindow,
    GetGUIThreadInfo, GetWindowLongW, GetWindowThreadProcessId, IsWindow, SetForegroundWindow,
    WindowFromPoint,
};

use crate::action::{Combo, absolute};

const ES_PASSWORD: i32 = 0x20;
const WHEEL_DELTA: i32 = 120;

/// Refuses the secure desktop (UAC, the lock screen) and a full-screen window such as a game.
pub fn environment() -> Result<(), String> {
    if !input_desktop_is_default() {
        return Err("güvenli masaüstü (UAC ya da kilit ekranı) açık".into());
    }
    let primary = lantern_game::foreground::primary_monitor();
    if lantern_game::foreground::current().is_some_and(|w| w.covers_monitor && w.monitor == primary)
    {
        return Err("önde tam ekran bir pencere (oyun) var".into());
    }
    // An elevated window in front would not let this process see Esc.
    let front = foreground_root().ok_or("önde bir pencere yok")?;
    let them = crate::token::of(front.pid).map_err(|_| "öndeki pencere denetlenemedi")?;
    if them.integrity > crate::token::own()?.integrity {
        return Err("önde yönetici olarak çalışan bir pencere var".into());
    }
    Ok(())
}

/// Whether the desktop receiving input is the user's normal one. Opening it fails on the UAC
/// prompt's secure desktop, which counts as no.
fn input_desktop_is_default() -> bool {
    // SAFETY: the handle is closed once; the buffer's length is passed with it.
    unsafe {
        let Ok(desktop) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
        else {
            return false;
        };
        let mut name = [0u16; 64];
        let mut needed = 0;
        let read = GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            (name.len() * 2) as u32,
            Some(&mut needed),
        );
        let _ = CloseDesktop(desktop);
        let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        read.is_ok() && String::from_utf16_lossy(&name[..len]).eq_ignore_ascii_case("Default")
    }
}

/// A live top-level window and its process, so a reused handle is not taken for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Win {
    pub hwnd: HWND,
    pid: u32,
}

fn win(hwnd: HWND) -> Option<Win> {
    // SAFETY: plain queries; stale handles only give null or false.
    unsafe {
        let hwnd = GetAncestor(hwnd, GA_ROOT);
        if hwnd.is_invalid() || !IsWindow(Some(hwnd)).as_bool() {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (pid != 0).then_some(Win { hwnd, pid })
    }
}

/// The top-level window at a screen point.
pub fn root_at(x: i32, y: i32) -> Option<Win> {
    // SAFETY: plain query.
    win(unsafe { WindowFromPoint(POINT { x, y }) })
}

/// The top-level window with the keyboard focus.
pub fn foreground_root() -> Option<Win> {
    // SAFETY: plain query.
    win(unsafe { GetForegroundWindow() })
}

/// Whether `w` still exists as the same process's window.
pub fn is_live(w: Win) -> bool {
    win(w.hwnd) == Some(w)
}

/// Refuses a window nyxfall must never send input to: a console or terminal, where typed text
/// becomes a command (its own launching console among them), and the windows of `owner`, the
/// program that started it.
pub fn allowed(w: Win, owner: Option<u32>) -> Result<(), String> {
    if owner == Some(w.pid) || w.pid == std::process::id() {
        return Err("Nyx'in kendi penceresine dokunulmaz".into());
    }
    let mut class = [0u16; 64];
    // SAFETY: the buffer's length goes with it; a stale handle gives 0.
    let len = unsafe { GetClassNameW(w.hwnd, &mut class) }.max(0) as usize;
    let class = String::from_utf16_lossy(&class[..len]);
    let image = crate::daemon::image_of(w.pid).ok_or("pencerenin programı denetlenemedi")?;
    if terminal(&class, &image) {
        return Err("komut penceresine yazılmaz ya da tıklanmaz".into());
    }
    Ok(())
}

/// Whether a window of `class` from the program at `image` is a console or terminal.
fn terminal(class: &str, image: &str) -> bool {
    const CLASSES: [&str; 6] = [
        "ConsoleWindowClass",
        "CASCADIA_HOSTING_WINDOW_CLASS",
        "PseudoConsoleWindow",
        "mintty",
        "VirtualConsoleClass",
        "PuTTY",
    ];
    const PROGRAMS: [&str; 14] = [
        "cmd.exe",
        "powershell.exe",
        "powershell_ise.exe",
        "pwsh.exe",
        "windowsterminal.exe",
        "wt.exe",
        "conhost.exe",
        "openconsole.exe",
        "mintty.exe",
        "conemu.exe",
        "conemu64.exe",
        "alacritty.exe",
        "wezterm-gui.exe",
        "putty.exe",
    ];
    let program = image
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    CLASSES.iter().any(|c| c.eq_ignore_ascii_case(class)) || PROGRAMS.contains(&program.as_str())
}

/// Gives `w` the keyboard focus again, as after the approval dialog took it.
pub fn bring_to_front(w: Win) {
    // SAFETY: a failure only leaves the focus where it was, which the caller checks.
    let _ = unsafe { SetForegroundWindow(w.hwnd) };
}

/// UI Automation, for the password checks. Needs COM on the calling thread.
pub struct Uia(IUIAutomation);

impl Uia {
    pub fn new() -> Result<Self, String> {
        // SAFETY: plain COM creation; the caller initialised COM on this thread.
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .map(Self)
            .map_err(|e| format!("UI Automation: {e}"))
    }

    /// Refuses a password field at a point. A field that cannot be checked counts as one.
    pub fn no_password_at(&self, x: i32, y: i32) -> Result<(), String> {
        // SAFETY: COM call with a plain point.
        let element = unsafe { self.0.ElementFromPoint(POINT { x, y }) };
        not_password(element)
    }

    /// Refuses when the keyboard focus is in a password field, by its edit style or UI
    /// Automation; a focus that cannot be checked counts as one.
    pub fn no_password_focused(&self) -> Result<(), String> {
        // SAFETY: plain queries into a zeroed struct of the given size.
        unsafe {
            let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if thread != 0 && GetGUIThreadInfo(thread, &mut info).is_ok() {
                let focus = info.hwndFocus;
                let mut class = [0u16; 64];
                let len = GetClassNameW(focus, &mut class).max(0) as usize;
                let class = String::from_utf16_lossy(&class[..len]).to_ascii_lowercase();
                if class.contains("edit") && GetWindowLongW(focus, GWL_STYLE) & ES_PASSWORD != 0 {
                    return Err("odak bir parola alanında".into());
                }
            }
        }
        // SAFETY: COM call.
        not_password(unsafe { self.0.GetFocusedElement() })
    }
}

fn not_password(element: windows::core::Result<IUIAutomationElement>) -> Result<(), String> {
    let unknown = |e: windows::core::Error| format!("parola alanı denetlenemedi: {e}");
    let element = element.map_err(unknown)?;
    // SAFETY: COM property read.
    if unsafe { element.CurrentIsPassword() }
        .map_err(unknown)?
        .as_bool()
    {
        Err("bir parola alanı".into())
    } else {
        Ok(())
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS, x: i32, y: i32, data: i32, screen: (u32, u32)) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: absolute(x, screen.0),
                dy: absolute(y, screen.1),
                mouseData: data as u32,
                dwFlags: flags | MOUSEEVENTF_ABSOLUTE,
                ..Default::default()
            },
        },
    }
}

fn key(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn send(inputs: &[INPUT]) -> Result<(), String> {
    // SAFETY: complete input events of the given size.
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err("girdi engellendi (yönetici penceresi olabilir)".into())
    }
}

/// A left click on the primary monitor of size `screen`.
pub fn click(x: i32, y: i32, screen: (u32, u32)) -> Result<(), String> {
    send(&[
        mouse(MOUSEEVENTF_MOVE, x, y, 0, screen),
        mouse(MOUSEEVENTF_LEFTDOWN, x, y, 0, screen),
        mouse(MOUSEEVENTF_LEFTUP, x, y, 0, screen),
    ])
}

pub fn scroll(x: i32, y: i32, notches: i32, screen: (u32, u32)) -> Result<(), String> {
    send(&[
        mouse(MOUSEEVENTF_MOVE, x, y, 0, screen),
        mouse(MOUSEEVENTF_WHEEL, x, y, notches * WHEEL_DELTA, screen),
    ])
}

/// Types `text` as Unicode characters, whatever the keyboard layout.
pub fn type_text(text: &str) -> Result<(), String> {
    let inputs: Vec<INPUT> = text
        .encode_utf16()
        .flat_map(|unit| {
            [
                key(0, unit, KEYEVENTF_UNICODE),
                key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
            ]
        })
        .collect();
    send(&inputs)
}

pub fn press(combo: &Combo) -> Result<(), String> {
    let mut inputs: Vec<INPUT> = combo
        .modifiers
        .iter()
        .map(|m| key(*m, 0, KEYBD_EVENT_FLAGS(0)))
        .collect();
    inputs.push(key(combo.key, 0, KEYBD_EVENT_FLAGS(0)));
    inputs.push(key(combo.key, 0, KEYEVENTF_KEYUP));
    inputs.extend(
        combo
            .modifiers
            .iter()
            .rev()
            .map(|m| key(*m, 0, KEYEVENTF_KEYUP)),
    );
    send(&inputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consoles_and_terminals_are_known_by_class_or_program() {
        for (class, image, expected) in [
            (
                "ConsoleWindowClass",
                r"C:\Windows\System32\conhost.exe",
                true,
            ),
            (
                "CASCADIA_HOSTING_WINDOW_CLASS",
                r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal\WindowsTerminal.exe",
                true,
            ),
            ("Notepad", r"C:\Program Files\PowerShell\7\pwsh.exe", true),
            ("mintty", r"C:\Program Files\Git\usr\bin\mintty.exe", true),
            ("Notepad", r"C:\Windows\System32\notepad.exe", false),
            (
                "Chrome_WidgetWin_1",
                r"C:\Program Files\Google\Chrome\chrome.exe",
                false,
            ),
        ] {
            assert_eq!(terminal(class, image), expected, "{class} {image}");
        }
    }
}
