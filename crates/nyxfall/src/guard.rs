//! What must hold before any input is sent, and the input itself.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HWND, POINT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetUserObjectInformationW,
    OpenInputDesktop, UOI_NAME,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, UIA_ButtonControlTypeId,
    UIA_CONTROLTYPE_ID, UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId,
    UIA_EditControlTypeId, UIA_HyperlinkControlTypeId, UIA_ListItemControlTypeId,
    UIA_MenuItemControlTypeId, UIA_TabItemControlTypeId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GUITHREADINFO, GWL_STYLE, GetAncestor, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW, GetWindowThreadProcessId, IsWindow,
    SetForegroundWindow, WindowFromPoint,
};

use crate::action::{Combo, absolute};

const ES_PASSWORD: i32 = 0x20;
const WHEEL_DELTA: i32 = 120;
/// The longest part of an element's name that is shown.
const MAX_NAME: usize = 40;
/// The longest the cursor takes to its target, in this many moves.
pub const GLIDE: Duration = Duration::from_millis(160);
const GLIDE_MOVES: usize = 9;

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
#[cfg_attr(test, derive(Default))]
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

/// UI Automation, for the password checks and the names of what is clicked. Needs COM on the
/// calling thread.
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

    /// What the element at a point is called, as `"Kaydet" düğmesi`; `None` without a name and
    /// for a password field. The name comes from another app: only to be shown.
    pub fn label_at(&self, x: i32, y: i32) -> Option<String> {
        // SAFETY: COM calls with a plain point and property reads.
        unsafe {
            let element = self.0.ElementFromPoint(POINT { x, y }).ok()?;
            if element.CurrentIsPassword().ok()?.as_bool() {
                return None;
            }
            let kind = element.CurrentControlType().ok()?;
            let name = String::from_utf16_lossy(&element.CurrentName().ok()?);
            label(&name, kind)
        }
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

/// An element's name on one line and cut short, in quotes, with the Turkish noun for what it is.
#[allow(
    non_upper_case_globals,
    reason = "the names Windows gives its constants"
)]
fn label(name: &str, kind: UIA_CONTROLTYPE_ID) -> Option<String> {
    let line = name
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let short: String = line.chars().take(MAX_NAME).collect();
    if short.is_empty() {
        return None;
    }
    let noun = match kind {
        UIA_ButtonControlTypeId => " düğmesi",
        UIA_EditControlTypeId => " kutusu",
        UIA_HyperlinkControlTypeId => " bağlantısı",
        UIA_MenuItemControlTypeId => " menü öğesi",
        UIA_TabItemControlTypeId => " sekmesi",
        UIA_CheckBoxControlTypeId => " onay kutusu",
        UIA_ListItemControlTypeId => " öğesi",
        UIA_ComboBoxControlTypeId => " listesi",
        _ => "",
    };
    Some(format!("\"{}\"{noun}", short.trim_end()))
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

/// The points the cursor passes from `from` to `to`, slowing down as it comes near; all of them on
/// the screen, as `from` may be on another monitor.
fn path(from: (i32, i32), to: (i32, i32), screen: (u32, u32)) -> [(i32, i32); GLIDE_MOVES] {
    std::array::from_fn(|i| {
        let left = 1.0 - (i + 1) as f32 / GLIDE_MOVES as f32;
        let eased = 1.0 - left.powi(3);
        let at = |from: i32, to: i32, side: u32| {
            let v = from as f32 + (to - from) as f32 * eased;
            (v.round() as i32).clamp(0, side.max(1) as i32 - 1)
        };
        (at(from.0, to.0, screen.0), at(from.1, to.1, screen.1))
    })
}

/// Moves the real cursor to a point on the primary monitor of size `screen` in small steps, so the
/// user sees where it goes. Ends early once `halted`; the caller checks again before it clicks.
pub fn glide(x: i32, y: i32, screen: (u32, u32), halted: &dyn Fn() -> bool) -> Result<(), String> {
    let mut from = POINT::default();
    // SAFETY: plain query into a live local.
    if unsafe { GetCursorPos(&mut from) }.is_err() {
        // Only the show is lost: the click moves the cursor by itself.
        return Ok(());
    }
    let start = Instant::now();
    for (i, (px, py)) in path((from.x, from.y), (x, y), screen)
        .into_iter()
        .enumerate()
    {
        if halted() {
            return Ok(());
        }
        send(&[mouse(MOUSEEVENTF_MOVE, px, py, 0, screen)])?;
        let next = GLIDE * (i as u32 + 1) / (GLIDE_MOVES as u32 + 1);
        std::thread::sleep(next.saturating_sub(start.elapsed()));
    }
    Ok(())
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
    fn an_element_is_called_by_its_name_and_kind() {
        for (name, kind, expected) in [
            ("Kaydet", UIA_ButtonControlTypeId, "\"Kaydet\" düğmesi"),
            (" Ara\r\n...\t", UIA_EditControlTypeId, "\"Ara ...\" kutusu"),
            (
                "a\u{1b}[31mb",
                UIA_TabItemControlTypeId,
                "\"a [31mb\" sekmesi",
            ),
            (
                "Koyu tema",
                UIA_CheckBoxControlTypeId,
                "\"Koyu tema\" onay kutusu",
            ),
            ("Belge", UIA_CONTROLTYPE_ID(50030), "\"Belge\""),
        ] {
            assert_eq!(label(name, kind).as_deref(), Some(expected));
        }
        for none in ["", "  \n", "\u{0}\u{7}"] {
            assert_eq!(label(none, UIA_ButtonControlTypeId), None);
        }
        let long = label(&"ş".repeat(500), UIA_ListItemControlTypeId).unwrap();
        assert_eq!(long, format!("\"{}\" öğesi", "ş".repeat(MAX_NAME)));
    }

    #[test]
    fn the_cursor_glides_to_its_target_and_slows_down() {
        let screen = (1920, 1080);
        let way = path((100, 1000), (1000, 100), screen);
        assert_eq!(way[GLIDE_MOVES - 1], (1000, 100), "it ends on the target");
        let steps: Vec<i32> = [(100, 1000)]
            .iter()
            .chain(&way)
            .zip(&way)
            .map(|(a, b)| b.0 - a.0)
            .collect();
        assert!(
            steps.is_sorted_by(|a, b| a >= b) && steps[8] >= 0,
            "{steps:?}"
        );
        // From another monitor, to a corner and without moving.
        for (from, to) in [
            ((-1500, 300), (0, 0)),
            ((4000, 2000), (1919, 1079)),
            ((5, 5), (5, 5)),
        ] {
            let way = path(from, to, screen);
            assert!(
                way.iter()
                    .all(|(x, y)| (0..1920).contains(x) && (0..1080).contains(y))
            );
            assert_eq!(way[GLIDE_MOVES - 1], to);
        }
        assert_eq!(
            path((0, 0), (9, 9), (0, 0))[0],
            (0, 0),
            "no screen, no panic"
        );
    }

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
