//! What must hold before any input is sent, and the input itself.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromWindow};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetUserObjectInformationW,
    OpenInputDesktop, UOI_NAME,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest,
    IUIAutomationCondition, IUIAutomationElement, IUIAutomationTextPattern,
    IUIAutomationTreeWalker, TreeScope_Descendants, UIA_BoundingRectanglePropertyId,
    UIA_ButtonControlTypeId, UIA_CONTROLTYPE_ID, UIA_CheckBoxControlTypeId,
    UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId, UIA_DataItemControlTypeId,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_HelpTextPropertyId,
    UIA_HyperlinkControlTypeId, UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId, UIA_IsTextEditPatternAvailablePropertyId,
    UIA_IsValuePatternAvailablePropertyId, UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId,
    UIA_NamePropertyId, UIA_RadioButtonControlTypeId, UIA_SplitButtonControlTypeId,
    UIA_TabItemControlTypeId, UIA_TextPatternId, UIA_TreeItemControlTypeId,
    UIA_ValueIsReadOnlyPropertyId, UIA_WindowControlTypeId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT,
    SendInput, VIRTUAL_KEY, VK_CONTROL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GA_ROOT, GUITHREADINFO, GWL_STYLE, GetAncestor, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsWindow, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SetForegroundWindow, WindowFromPoint,
};

use windows::core::{Interface, w};

use crate::action::{Combo, absolute};

const ES_PASSWORD: i32 = 0x20;
const WHEEL_DELTA: i32 = 120;
/// The longest part of an element's name that is shown.
const MAX_NAME: usize = 40;
/// The most controls listed.
pub const MAX_ITEMS: usize = 50;
/// How long another program may take to tell its controls, in ms: a hung one gives none.
const LIST_MS: u32 = 1500;
/// How long one question to a program may take where the time is short, in ms.
const IMPATIENT_MS: u32 = 2000;
/// How far up from the element at a point the control is looked for that it is a part of.
const MAX_PARENTS: usize = 10;
/// The kinds of control that are listed, all to be clicked or edited, and the model's word for each.
const ROLES: [(UIA_CONTROLTYPE_ID, &str); 12] = [
    (UIA_ButtonControlTypeId, "button"),
    (UIA_SplitButtonControlTypeId, "button"),
    (UIA_CheckBoxControlTypeId, "checkbox"),
    (UIA_RadioButtonControlTypeId, "radio"),
    (UIA_ComboBoxControlTypeId, "combobox"),
    (UIA_EditControlTypeId, "field"),
    (UIA_HyperlinkControlTypeId, "link"),
    (UIA_MenuItemControlTypeId, "menuitem"),
    (UIA_TabItemControlTypeId, "tab"),
    (UIA_ListItemControlTypeId, "listitem"),
    (UIA_TreeItemControlTypeId, "treeitem"),
    (UIA_DataItemControlTypeId, "row"),
];
/// What a control says that sends, pays, deletes, signs in, accepts, installs, publishes or closes,
/// in the form of [`crate::apps::plain`]; a click on one is asked for each time. The Turkish ones
/// also with a polite ending.
const RISKS_TR: &[&str] = &[
    // Send and publish.
    "gonder",
    "paylas",
    "yayinla",
    "yayimla",
    "transfer et",
    // Pay.
    "ode",
    "odeme yap",
    "odemeyi yap",
    "odemeyi tamamla",
    "satin al",
    "siparis ver",
    "siparisi ver",
    "siparisimi ver",
    "siparisini ver",
    "siparisinizi ver",
    "siparisi tamamla",
    "siparisimi tamamla",
    "siparisini tamamla",
    "siparisinizi tamamla",
    "siparisi onayla",
    "alisverisi tamamla",
    "simdi al",
    "hemen al",
    "abone ol",
    // Delete.
    "sil",
    "kaldir",
    "bosalt",
    "cope at",
    "cope tasi",
    "cop kutusuna at",
    "cop kutusuna tasi",
    "cop sepetine at",
    "cop sepetine tasi",
    "geri donusum kutusuna at",
    "geri donusum kutusuna tasi",
    // An apostrophe parts the ending.
    "cop kutusu na at",
    "cop kutusu na tasi",
    "geri donusum kutusu na at",
    "geri donusum kutusu na tasi",
    "sifirla",
    "kaydetme",
    // Sign in.
    "oturum ac",
    "giris yap",
    // Accept.
    "kabul et",
    "kabul ed",
    "kabul ediyorum",
    "onayla",
    "onayliyorum",
    "izin ver",
    // Install.
    "yukle",
    "kur",
    // Close.
    "kapat",
    "cik",
    "cikis",
];
const RISKS_EN: &[&str] = &[
    // Send and publish.
    "send",
    "submit",
    "share",
    "post",
    "publish",
    "transfer",
    // Pay.
    "pay",
    "buy",
    "purchase",
    "checkout",
    "check out",
    "place order",
    "place your order",
    "place my order",
    "complete order",
    "complete your order",
    "order now",
    "subscribe",
    // Delete.
    "delete",
    "remove",
    "uninstall",
    "erase",
    "discard",
    "reset",
    "don t save",
    "dont save",
    "empty recycle bin",
    "empty the recycle bin",
    "empty trash",
    "empty the trash",
    "move to trash",
    "move to the trash",
    "move to bin",
    "move to the bin",
    "move to recycle bin",
    "move to the recycle bin",
    // Sign in.
    "sign in",
    "signin",
    "log in",
    "login",
    // Accept.
    "accept",
    "agree",
    "approve",
    "confirm",
    "allow",
    // Install.
    "install",
    // Close.
    "close",
    "quit",
    "exit",
    "sign out",
    "log out",
    "logout",
];
/// Formats a disk only as all that a button says; in a menu it is about text.
const RISKS_ALONE: &[&str] = &["bicimlendir", "format"];
/// What a button begins with that says yes to a question its name does not tell. A click on one by
/// its number is asked for again. The screen agent is not held up by these: its user agreed to the
/// task, and most tasks go through an "OK".
const CONFIRMS: &[&str] = &[
    "evet",
    "tamam",
    "devam et",
    "devam edin",
    "eminim",
    "yes",
    "ok",
    "okay",
    "continue",
    "proceed",
];
/// "Gönderin", "Siliniz", "Ödeyin": the endings of a polite order, folded.
const POLITE: &[&str] = &["in", "iniz", "un", "unuz", "yin", "yiniz", "yun", "yunuz"];
/// What a control is called whose name cannot be read, so that a click on it is asked for too.
const UNREADABLE: &str = "adı okunamayan bir öğe";
/// The same for one that has neither a name nor a help text.
const UNNAMED: &str = "adsız bir öğe";
/// What a question says in place of the focused control when the focus cannot be read.
const NO_FOCUS: &str = "okunamadı";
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
pub fn input_desktop_is_default() -> bool {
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

impl Win {
    pub fn pid(self) -> u32 {
        self.pid
    }
}

/// The live top-level window `hwnd`, if it is still one of process `pid`.
pub fn live(hwnd: HWND, pid: u32) -> Option<Win> {
    win(hwnd).filter(|w| w.pid == pid)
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

/// Whether `w` is mostly on the primary monitor, the only one a screenshot shows.
pub fn on_primary(w: Win) -> bool {
    // SAFETY: a stale handle only gives no monitor.
    let at = unsafe { MonitorFromWindow(w.hwnd, MONITOR_DEFAULTTONULL) };
    at == lantern_game::foreground::primary_monitor()
}

/// The middle of what `w` shows on the primary monitor, unless another window is there.
pub fn middle(w: Win) -> Option<(i32, i32)> {
    let (x, y) = centre(on_screen(place(w)?, crate::screen::primary_size())?);
    (root_at(x, y) == Some(w)).then_some((x, y))
}

/// Whether `w` is a browser's or an Explorer folder's window, where the keys for tabs, back,
/// forward and refresh mean that.
pub fn browses(w: Win) -> bool {
    crate::daemon::image_of(w.pid).is_some_and(|image| browser(&class_of(w), &image))
}

fn browser(class: &str, image: &str) -> bool {
    const BROWSERS: [&str; 7] = [
        "chrome.exe",
        "msedge.exe",
        "firefox.exe",
        "brave.exe",
        "opera.exe",
        "vivaldi.exe",
        "arc.exe",
    ];
    let program = program(image);
    // The desktop and the taskbar are Explorer's too.
    BROWSERS.contains(&program.as_str()) || (program == "explorer.exe" && class == "CabinetWClass")
}

fn class_of(w: Win) -> String {
    let mut class = [0u16; 64];
    // SAFETY: the buffer's length goes with it; a stale handle gives 0.
    let len = unsafe { GetClassNameW(w.hwnd, &mut class) }.max(0) as usize;
    String::from_utf16_lossy(&class[..len])
}

/// The file name of a program's path, in lower case.
fn program(image: &str) -> String {
    image
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Refuses a window nyxfall must never send input to: a console or terminal, where typed text
/// becomes a command (its own launching console among them), and the windows of `owner`, the
/// program that started it.
pub fn allowed(w: Win, owner: Option<u32>) -> Result<(), String> {
    if owner == Some(w.pid) || w.pid == std::process::id() {
        return Err("Nyx'in kendi penceresine dokunulmaz".into());
    }
    let image = crate::daemon::image_of(w.pid).ok_or("pencerenin programı denetlenemedi")?;
    if terminal(&class_of(w), &image) {
        return Err("komut penceresine yazılmaz ya da tıklanmaz".into());
    }
    Ok(())
}

/// Whether `w` asks for a password, a PIN or the rights of an administrator, or may do so because
/// its program cannot be read.
pub fn asks_credentials(w: Win) -> bool {
    // SAFETY: plain query for a child of that class.
    let old = unsafe { FindWindowExW(Some(w.hwnd), None, w!("SysCredential"), None) };
    old.is_ok_and(|child| !child.is_invalid())
        || crate::daemon::image_of(w.pid).is_none_or(|image| credentials(&class_of(w), &image))
}

/// Whether `w` belongs to one of `programs`, told by file name, or may do so because its program
/// cannot be read.
pub fn belongs(w: Win, programs: &[String]) -> bool {
    crate::daemon::image_of(w.pid).is_none_or(|image| listed(&image, programs))
}

fn listed(image: &str, programs: &[String]) -> bool {
    let image = program(image);
    programs
        .iter()
        .any(|name| name.eq_ignore_ascii_case(&image))
}

fn credentials(class: &str, image: &str) -> bool {
    const PROGRAMS: [&str; 4] = [
        "consent.exe",
        "credentialuibroker.exe",
        "lockapp.exe",
        "logonui.exe",
    ];
    class.eq_ignore_ascii_case("Credential Dialog Xaml Host")
        || PROGRAMS.contains(&program(image).as_str())
}

/// Whether `w` is a Chromium program's, which tells of its page only once it was asked.
pub fn wakes_late(w: Win) -> bool {
    class_of(w).starts_with("Chrome_WidgetWin")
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
    let program = program(image);
    CLASSES.iter().any(|c| c.eq_ignore_ascii_case(class)) || PROGRAMS.contains(&program.as_str())
}

/// Whether `w`, with `focus` in it, may hide a terminal that UI Automation does not tell of: another
/// computer's screen, a terminal program that draws itself, a Java window, or an editor that keeps
/// quiet about its controls.
pub fn hides_terminal(w: Win, uia: &Uia, focus: &Target) -> bool {
    crate::daemon::image_of(w.pid)
        .is_none_or(|image| veiled(&class_of(w), &image, uia.class(focus).as_deref()))
}

/// [`hides_terminal`] by the window's class, its program and the class of the focused control.
fn veiled(class: &str, image: &str, focus: Option<&str>) -> bool {
    const PROGRAMS: [&str; 24] = [
        // Screens of other computers.
        "anydesk.exe",
        "msrdc.exe",
        "mstsc.exe",
        "parsecd.exe",
        "rustdesk.exe",
        "teamviewer.exe",
        "tvnviewer.exe",
        "virtualboxvm.exe",
        "vmconnect.exe",
        "vmplayer.exe",
        "vmware.exe",
        "vncviewer.exe",
        // Terminals.
        "hyper.exe",
        "kitty.exe",
        "mobaxterm.exe",
        "rio.exe",
        "securecrt.exe",
        "tabby.exe",
        "termius.exe",
        "ttermpro.exe",
        "warp.exe",
        "wezterm.exe",
        "windterm.exe",
        "xshell.exe",
    ];
    const EDITORS: [&str; 6] = [
        "code.exe",
        "code - insiders.exe",
        "cursor.exe",
        "vscodium.exe",
        "windsurf.exe",
        "antigravity.exe",
    ];
    let program = program(image);
    // A Chromium program tells of the page alone until it was asked for its controls once.
    let bare = focus.is_none_or(|focus| focus.is_empty() || focus.starts_with("Chrome_"));
    PROGRAMS.contains(&program.as_str())
        || class.starts_with("SunAwt")
        || EDITORS.contains(&program.as_str()) && bare
}

/// Whether a control of this class is a terminal: xterm.js in editors and web pages ("xterm",
/// "integrated-terminal"), or the one of Windows Terminal and Visual Studio.
fn terminal_control(class: &str) -> bool {
    let class = class.to_ascii_lowercase();
    ["xterm", "terminal", "termcontrol"]
        .iter()
        .any(|name| class.contains(name))
}

/// Gives `w` the keyboard focus again, as after the approval dialog took it.
pub fn bring_to_front(w: Win) {
    // SAFETY: a failure only leaves the focus where it was, which the caller checks.
    let _ = unsafe { SetForegroundWindow(w.hwnd) };
}

/// UI Automation, for the password checks, the names of what is clicked and the list of controls.
/// Needs COM on the calling thread.
pub struct Uia {
    automation: IUIAutomation,
    /// Its own instance, as only the list is given up on so early.
    lister: Lister,
}

struct Lister {
    automation: IUIAutomation2,
    /// Which controls are listed.
    wanted: IUIAutomationCondition,
    /// What is asked about each, all in one call to the program. The value of a field is not.
    asked: IUIAutomationCacheRequest,
    walker: IUIAutomationTreeWalker,
}

/// A control of a window as it was read.
pub struct Item {
    element: IUIAutomationElement,
    /// On one line and cut short. It comes from another app: only to be shown and compared.
    pub name: String,
    pub role: &'static str,
    kind: UIA_CONTROLTYPE_ID,
    /// [`risky`] by its whole name.
    risky: bool,
    /// [`confirms`] by its whole name.
    pub confirms: bool,
    /// Its part inside the area that was asked about, such as the primary monitor.
    rect: RECT,
}

/// What a step acts on, kept to be compared right before the input.
pub struct Target {
    /// `None` when it cannot be read.
    element: Option<IUIAutomationElement>,
    /// As shown to the user.
    pub label: Option<String>,
    /// A field that text can be typed into.
    pub editable: bool,
}

impl Target {
    fn unreadable(label: &str) -> Self {
        Self {
            element: None,
            label: Some(label.into()),
            editable: false,
        }
    }
}

impl Item {
    pub fn centre(&self) -> (i32, i32) {
        centre(self.rect)
    }

    pub fn rect(&self) -> RECT {
        self.rect
    }

    /// As shown to the user, `"Kaydet" düğmesi`.
    pub fn label(&self) -> String {
        label(&self.name, self.kind).unwrap_or_else(|| self.name.clone())
    }
}

impl Lister {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: plain COM calls on objects made here.
        unsafe {
            let automation: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            automation.SetConnectionTimeout(LIST_MS)?;
            automation.SetTransactionTimeout(LIST_MS)?;
            let is =
                |property, value: VARIANT| automation.CreatePropertyCondition(property, &value);
            let mut wanted = automation.CreateFalseCondition()?;
            for (kind, _) in ROLES {
                let kind = is(UIA_ControlTypePropertyId, VARIANT::from(kind.0))?;
                wanted = automation.CreateOrCondition(&wanted, &kind)?;
            }
            for (property, value) in [
                (UIA_IsOffscreenPropertyId, false),
                (UIA_IsEnabledPropertyId, true),
                (UIA_IsPasswordPropertyId, false),
            ] {
                wanted =
                    automation.CreateAndCondition(&is(property, VARIANT::from(value))?, &wanted)?;
            }
            let asked = automation.CreateCacheRequest()?;
            for property in [
                UIA_ControlTypePropertyId,
                UIA_NamePropertyId,
                UIA_HelpTextPropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsEnabledPropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsPasswordPropertyId,
            ] {
                asked.AddProperty(property)?;
            }
            Ok(Self {
                walker: automation.ControlViewWalker()?,
                automation,
                wanted,
                asked,
            })
        }
    }

    /// The first `max` controls of `window` inside `area` whose name passes `keep`.
    fn find(
        &self,
        window: Win,
        area: RECT,
        max: usize,
        keep: &dyn Fn(&str) -> bool,
    ) -> windows::core::Result<Vec<Item>> {
        let mut items: Vec<Item> = Vec::new();
        // SAFETY: COM calls on live objects; the index stays below the array's length.
        unsafe {
            let found = self
                .automation
                .ElementFromHandle(window.hwnd)?
                .FindAllBuildCache(TreeScope_Descendants, &self.wanted, &self.asked)?;
            for i in 0..found.Length()? {
                if items.len() == max {
                    break;
                }
                let Ok(Some(item)) = item(found.GetElement(i)?, area) else {
                    continue;
                };
                // Some apps tell a control twice, once inside itself.
                let twice = |old: &Item| old.name == item.name && old.rect == item.rect;
                if keep(&item.name) && !items.iter().any(twice) {
                    items.push(item);
                }
            }
        }
        Ok(items)
    }

    /// The control a click at a point would press, if there is reason to ask: its name is
    /// [`risky`], or it has none.
    fn risk_at(&self, x: i32, y: i32) -> windows::core::Result<Option<Target>> {
        // SAFETY: COM calls on live objects and reads of cached properties, all asked for.
        unsafe {
            let mut element = self
                .automation
                .ElementFromPointBuildCache(POINT { x, y }, &self.asked)?;
            let mut named = false;
            // The text or the picture of a button may be what is hit.
            for depth in 0..MAX_PARENTS {
                let kind = element.CachedControlType()?;
                // The title of the page or the window around it says nothing of the click.
                if depth > 0 && [UIA_DocumentControlTypeId, UIA_WindowControlTypeId].contains(&kind)
                {
                    break;
                }
                let mut name = String::from_utf16_lossy(&element.CachedName()?);
                if clean(&name).is_none() {
                    name = String::from_utf16_lossy(&element.CachedHelpText()?);
                }
                named |= clean(&name).is_some();
                let listed = ROLES.iter().any(|(k, _)| *k == kind);
                let label = if risky(&name, kind) {
                    label(&name, kind)
                } else if listed && !named && kind != UIA_EditControlTypeId {
                    // A click on a field only puts the caret there; anything else might do a lot.
                    Some(UNNAMED.into())
                } else {
                    None
                };
                if label.is_some() {
                    return Ok(Some(Target {
                        element: Some(element),
                        label,
                        editable: false,
                    }));
                }
                if listed {
                    break;
                }
                element = match self
                    .walker
                    .GetParentElementBuildCache(&element, &self.asked)
                {
                    Ok(parent) => parent,
                    // No error but no element either: that was the desktop.
                    Err(e) if e.code().is_ok() => break,
                    Err(e) => return Err(e),
                };
            }
        }
        Ok(None)
    }

    /// `element`, which has the keyboard focus, and whether text can be typed into it. Its value
    /// is never read.
    fn field(&self, element: IUIAutomationElement) -> windows::core::Result<Target> {
        // SAFETY: COM property reads on a live object.
        unsafe {
            let is = |property| bool::try_from(&element.GetCurrentPropertyValue(property)?);
            let kind = element.CurrentControlType()?;
            let editable = if is(UIA_IsValuePatternAvailablePropertyId)? {
                // A web page is a document too, where a letter or a space may be a command.
                !is(UIA_ValueIsReadOnlyPropertyId)?
            } else {
                [
                    UIA_EditControlTypeId,
                    UIA_DocumentControlTypeId,
                    UIA_ComboBoxControlTypeId,
                ]
                .contains(&kind)
                    || is(UIA_IsTextEditPatternAvailablePropertyId)?
            };
            let label = label(&String::from_utf16_lossy(&element.CurrentName()?), kind);
            Ok(Target {
                element: Some(element),
                label,
                editable,
            })
        }
    }

    fn focus(&self) -> windows::core::Result<Target> {
        // SAFETY: COM call on a live object.
        self.field(unsafe { self.automation.GetFocusedElement() }?)
    }

    /// Whether both are the same control, unchanged.
    fn same(&self, a: &Target, b: &Target) -> bool {
        a.label == b.label
            && a.editable == b.editable
            && match (&a.element, &b.element) {
                (Some(a), Some(b)) => self.one(a, b),
                (None, None) => true,
                _ => false,
            }
    }

    fn one(&self, a: &IUIAutomationElement, b: &IUIAutomationElement) -> bool {
        // SAFETY: COM call on live objects.
        unsafe { self.automation.CompareElements(a, b) }.is_ok_and(|same| same.as_bool())
    }

    /// Whether `element` or one it is in is drawn as a terminal, as those inside editors are.
    fn in_terminal(&self, element: &IUIAutomationElement) -> windows::core::Result<bool> {
        let mut element = element.clone();
        for _ in 0..MAX_PARENTS {
            // SAFETY: COM calls on live objects.
            unsafe {
                if terminal_control(&String::from_utf16_lossy(&element.CurrentClassName()?)) {
                    return Ok(true);
                }
                element = match self.walker.GetParentElement(&element) {
                    Ok(parent) => parent,
                    // No error but no element either: that was the desktop.
                    Err(e) if e.code().is_ok() => break,
                    Err(e) => return Err(e),
                };
            }
        }
        Ok(false)
    }

    /// `item` as it is now in `area`; `None` when it is gone, is called otherwise or something else
    /// would take a click on its middle.
    fn again(&self, item: &Item, area: RECT) -> windows::core::Result<Option<Item>> {
        // SAFETY: COM calls on live objects.
        unsafe {
            let now = item.element.BuildUpdatedCache(&self.asked)?;
            let Some(now) = self::item(now, area)? else {
                return Ok(None);
            };
            if now.name != item.name || now.role != item.role {
                return Ok(None);
            }
            let (x, y) = now.centre();
            let mut hit = self.automation.ElementFromPoint(POINT { x, y })?;
            for _ in 0..MAX_PARENTS {
                if self
                    .automation
                    .CompareElements(&hit, &now.element)?
                    .as_bool()
                {
                    return Ok(Some(now));
                }
                hit = self.walker.GetParentElement(&hit)?;
            }
            Ok(None)
        }
    }
}

/// The control in `element`'s cache; `None` for one that is not to be listed.
fn item(element: IUIAutomationElement, area: RECT) -> windows::core::Result<Option<Item>> {
    // SAFETY: reads of cached properties, all of them asked for.
    unsafe {
        // A condition is only as good as the program that answers it.
        if element.CachedIsPassword()?.as_bool()
            || element.CachedIsOffscreen()?.as_bool()
            || !element.CachedIsEnabled()?.as_bool()
        {
            return Ok(None);
        }
        let kind = element.CachedControlType()?;
        let role = ROLES
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, role)| *role);
        let whole = String::from_utf16_lossy(&element.CachedName()?);
        let rect = part(element.CachedBoundingRectangle()?, area);
        Ok(match (role, clean(&whole), rect) {
            (Some(role), Some(name), Some(rect)) => Some(Item {
                element,
                name,
                role,
                kind,
                risky: risky(&whole, kind),
                confirms: confirms(&whole, kind),
                rect,
            }),
            _ => None,
        })
    }
}

fn centre(rect: RECT) -> (i32, i32) {
    (
        rect.left + (rect.right - rect.left) / 2,
        rect.top + (rect.bottom - rect.top) / 2,
    )
}

/// The part of `rect` on the primary monitor of size `screen`, if there is any.
fn on_screen(rect: RECT, screen: (u32, u32)) -> Option<RECT> {
    part(rect, monitor(screen))
}

/// The primary monitor of size `screen`: it begins at the origin.
fn monitor(screen: (u32, u32)) -> RECT {
    RECT {
        right: screen.0 as i32,
        bottom: screen.1 as i32,
        ..RECT::default()
    }
}

/// The part of `rect` inside `area`, if there is any.
pub fn part(rect: RECT, area: RECT) -> Option<RECT> {
    let cut = RECT {
        left: rect.left.max(area.left),
        top: rect.top.max(area.top),
        right: rect.right.min(area.right),
        bottom: rect.bottom.min(area.bottom),
    };
    (cut.left < cut.right && cut.top < cut.bottom).then_some(cut)
}

fn primary() -> RECT {
    monitor(crate::screen::primary_size())
}

/// All monitors together. It may begin left of or above the primary one.
pub fn desktop() -> RECT {
    // SAFETY: plain queries.
    let [left, top, w, h] = unsafe {
        [
            SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
            SM_CXVIRTUALSCREEN,
            SM_CYVIRTUALSCREEN,
        ]
        .map(|metric| GetSystemMetrics(metric))
    };
    RECT {
        left,
        top,
        right: left + w,
        bottom: top + h,
    }
}

/// Where `w` is, over all monitors.
pub fn place(w: Win) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: a live local; a stale handle only fails.
    unsafe { GetWindowRect(w.hwnd, &mut rect) }.ok()?;
    Some(rect)
}

impl Uia {
    /// [`Uia::new`] that gives up on a program that hangs well before Nyx gives up on this process,
    /// which may still have the user's clipboard to put back.
    pub fn impatient() -> Result<Self, String> {
        let failed = |e: windows::core::Error| format!("UI Automation: {e}");
        // SAFETY: plain COM calls on an object made here.
        let automation = unsafe {
            CoCreateInstance::<_, IUIAutomation2>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                .and_then(|automation| {
                    automation.SetConnectionTimeout(IMPATIENT_MS)?;
                    automation.SetTransactionTimeout(IMPATIENT_MS)?;
                    automation.cast()
                })
                .map_err(failed)?
        };
        Ok(Self {
            automation,
            lister: Lister::new().map_err(failed)?,
        })
    }

    pub fn new() -> Result<Self, String> {
        let failed = |e: windows::core::Error| format!("UI Automation: {e}");
        Ok(Self {
            // SAFETY: plain COM creation; the caller initialised COM on this thread.
            automation: unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                .map_err(failed)?,
            lister: Lister::new().map_err(failed)?,
        })
    }

    /// The controls of `window` that can be clicked or edited, at most [`MAX_ITEMS`]; none when
    /// its program does not answer in time, as the screenshot still shows them.
    pub fn list(&self, window: Win) -> Vec<Item> {
        self.lister
            .find(window, primary(), MAX_ITEMS, &|_| true)
            .unwrap_or_default()
    }

    /// The first `max` controls of `window` inside `area` and whether there are more; `None` without
    /// an answer in time.
    pub fn all(&self, window: Win, area: RECT, max: usize) -> Option<(Vec<Item>, bool)> {
        let mut found = self.lister.find(window, area, max + 1, &|_| true).ok()?;
        let more = found.len() > max;
        found.truncate(max);
        Some((found, more))
    }

    /// The one control of `window` called `wanted`, among all of them; `None` when there is none,
    /// more than one or no answer in time.
    pub fn only(&self, window: Win, wanted: &str) -> Option<Item> {
        // One name is enough to tell "two" from "one", so the search ends with the second.
        let mut found = self
            .lister
            .find(window, primary(), 2, &|name| {
                name.chars().count() < MAX_NAME && crate::apps::plain(name) == wanted
            })
            .ok()?;
        let one = found.pop()?;
        found.is_empty().then_some(one)
    }

    /// Reads `item` again: its middle now, or `None` when a click there would not reach it.
    pub fn again(&self, item: &Item) -> Option<(i32, i32)> {
        let now = self.lister.again(item, primary()).ok().flatten()?;
        Some(now.centre())
    }

    /// The middle of `item` when it is still where it was read in `area` and would take a click.
    pub fn unmoved(&self, item: &Item, area: RECT) -> Option<(i32, i32)> {
        let now = self.lister.again(item, area).ok().flatten()?;
        (now.rect == item.rect).then(|| now.centre())
    }

    /// The control a click at a point, meant for `item` if it was listed, would press, when its
    /// name says that the click does more than look around; also when it has no name or that
    /// cannot be read. A name comes from another app, so it may add a question but never spare one.
    pub fn risk(&self, x: i32, y: i32, item: Option<&Item>) -> Option<Target> {
        if let Some(item) = item.filter(|item| item.risky) {
            return Some(Target {
                element: Some(item.element.clone()),
                label: label(&item.name, item.kind),
                editable: false,
            });
        }
        let at = self.lister.risk_at(x, y);
        at.unwrap_or_else(|_| Some(Target::unreadable(UNREADABLE)))
    }

    /// What has the keyboard focus.
    pub fn focus(&self) -> Target {
        self.lister
            .focus()
            .unwrap_or_else(|_| Target::unreadable(NO_FOCUS))
    }

    /// Whether the keyboard focus `now` is still in the control it was in `before`. Its name does
    /// not count, as some programs change it with what is typed. One that cannot be read is another.
    pub fn stays(&self, before: &Target, now: &Target) -> bool {
        matches!((&before.element, &now.element), (Some(a), Some(b)) if self.lister.one(a, b))
    }

    /// Whether `target` is in a terminal inside another program; `None` when that cannot be told.
    pub fn in_terminal(&self, target: &Target) -> Option<bool> {
        self.lister.in_terminal(target.element.as_ref()?).ok()
    }

    /// The class of `target`; `None` when it cannot be read.
    fn class(&self, target: &Target) -> Option<String> {
        // SAFETY: COM call on a live object.
        let class = unsafe { target.element.as_ref()?.CurrentClassName() }.ok()?;
        Some(String::from_utf16_lossy(&class))
    }

    /// The text selected in `target` or in what it is in, at most `max` characters of each part;
    /// `None` when none is or the program does not tell.
    pub fn selected(&self, target: &Target, max: i32) -> Option<String> {
        let mut element = target.element.clone()?;
        for _ in 0..MAX_PARENTS {
            if let Some(text) = selection(&element, max) {
                return Some(text);
            }
            // SAFETY: COM call on a live object.
            element = unsafe { self.lister.walker.GetParentElement(&element) }.ok()?;
        }
        None
    }

    /// Whether a step still acts on what it was decided on or approved for.
    pub fn same(&self, before: Option<&Target>, now: Option<&Target>) -> bool {
        match (before, now) {
            (Some(before), Some(now)) => self.lister.same(before, now),
            (None, None) => true,
            _ => false,
        }
    }

    /// Refuses a password field at a point. A field that cannot be checked counts as one.
    pub fn no_password_at(&self, x: i32, y: i32) -> Result<(), String> {
        // SAFETY: COM call with a plain point.
        let element = unsafe { self.automation.ElementFromPoint(POINT { x, y }) };
        not_password(element)
    }

    /// What the element at a point is called, as `"Kaydet" düğmesi`; `None` without a name and
    /// for a password field. The name comes from another app: only to be shown.
    pub fn label_at(&self, x: i32, y: i32) -> Option<String> {
        // SAFETY: COM calls with a plain point and property reads.
        unsafe {
            let element = self.automation.ElementFromPoint(POINT { x, y }).ok()?;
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
        not_password(unsafe { self.automation.GetFocusedElement() })
    }
}

/// Whether `c` takes no place on the screen but can hide or turn around the text by it.
fn invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// Whether a control's name has one of the risks as whole words.
fn risky(name: &str, kind: UIA_CONTROLTYPE_ID) -> bool {
    // A letter may come apart from its dots or tail, which are then left out as in the folding.
    let bare: String = name
        .chars()
        .filter(|c| !invisible(*c) && !matches!(c, '\u{300}'..='\u{36f}'))
        .collect();
    let plain = crate::apps::plain(&bare);
    // Whether what follows a risk leaves it a whole word, or makes it a polite order.
    let polite = |rest: &str| {
        let ending = rest.split(' ').next().unwrap_or_default();
        ending.is_empty() || POLITE.contains(&ending)
    };
    let words = format!(" {plain} ");
    let turkish = |risk: &&str| {
        let start = format!(" {risk}");
        words
            .match_indices(&start)
            .any(|(at, _)| polite(&words[at + start.len()..]))
    };
    let button = [UIA_ButtonControlTypeId, UIA_SplitButtonControlTypeId].contains(&kind);
    RISKS_TR.iter().any(turkish)
        || RISKS_EN
            .iter()
            .any(|risk| words.contains(&format!(" {risk} ")))
        || (button
            && RISKS_ALONE.iter().any(|risk| {
                plain
                    .strip_prefix(risk)
                    .is_some_and(|rest| !rest.contains(' ') && polite(rest))
            }))
}

/// Whether a button says yes to something; see [`CONFIRMS`].
fn confirms(name: &str, kind: UIA_CONTROLTYPE_ID) -> bool {
    let bare: String = name.chars().filter(|c| !invisible(*c)).collect();
    let plain = crate::apps::plain(&bare);
    // Only at the beginning: "Sağ ok" is an arrow.
    [UIA_ButtonControlTypeId, UIA_SplitButtonControlTypeId].contains(&kind)
        && CONFIRMS.iter().any(|yes| {
            plain
                .strip_prefix(yes)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        })
}

/// An element's name on one line and cut short; `None` when nothing of it is left.
fn clean(name: &str) -> Option<String> {
    let name: String = name.chars().filter(|c| !invisible(*c)).collect();
    let line = name
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let short: String = line.chars().take(MAX_NAME).collect();
    let short = short.trim_end();
    (!short.is_empty()).then(|| short.to_owned())
}

/// An element's name, as [`clean`] leaves it, in quotes with the Turkish noun for what it is.
#[allow(
    non_upper_case_globals,
    reason = "the names Windows gives its constants"
)]
fn label(name: &str, kind: UIA_CONTROLTYPE_ID) -> Option<String> {
    let name = clean(name)?;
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
    Some(format!("\"{name}\"{noun}"))
}

/// More parts than anybody selects at once, as a column of a table may be.
const MAX_RANGES: i32 = 200;

fn selection(element: &IUIAutomationElement, max: i32) -> Option<String> {
    let mut parts = Vec::new();
    let mut left = max;
    // SAFETY: COM calls on live objects.
    unsafe {
        let pattern: IUIAutomationTextPattern =
            element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let ranges = pattern.GetSelection().ok()?;
        for n in 0..ranges.Length().ok()?.min(MAX_RANGES) {
            let part = ranges.GetElement(n).ok()?.GetText(left).ok()?;
            let part = String::from_utf16_lossy(&part);
            left -= i32::try_from(part.chars().count()).ok()?;
            parts.push(part);
            if left <= 0 {
                break;
            }
        }
    }
    let text = parts.join("\n");
    (!text.trim().is_empty()).then_some(text)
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

/// A left click on any monitor.
pub fn click_anywhere(x: i32, y: i32) -> Result<(), String> {
    let all = desktop();
    let size = (
        (all.right - all.left).max(0) as u32,
        (all.bottom - all.top).max(0) as u32,
    );
    let (x, y) = (x - all.left, y - all.top);
    send(
        &[MOUSEEVENTF_MOVE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP]
            .map(|flags| mouse(flags | MOUSEEVENTF_VIRTUALDESK, x, y, 0, size)),
    )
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

/// Presses Ctrl+V.
pub fn press_paste() -> Result<(), String> {
    press(&Combo {
        name: "ctrl+v".into(),
        modifiers: vec![VK_CONTROL.0],
        key: u16::from(b'V'),
    })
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
    use windows::Win32::UI::WindowsAndMessaging::{GW_CHILD, GW_HWNDNEXT, GetWindow};

    #[test]
    fn a_terminal_inside_an_editor_is_known_by_its_class() {
        for class in ["xterm-helper-textarea", "terminal xterm", "TermControl"] {
            assert!(terminal_control(class), "{class}");
        }
        for class in [
            "",
            "inputarea monaco-mouse-cursor-text",
            "Edit",
            "RichEditD2DPT",
        ] {
            assert!(!terminal_control(class), "{class}");
        }
    }

    #[test]
    fn a_window_that_asks_for_credentials_is_known() {
        let image = r"C:\Windows\System32\CredentialUIBroker.exe";
        assert!(credentials("anything", image));
        assert!(credentials(
            "$$$Secure UAP",
            r"C:\Windows\System32\consent.exe"
        ));
        assert!(credentials("Credential Dialog Xaml Host", "x.exe"));
        assert!(!credentials("Notepad", r"C:\Windows\notepad.exe"));
    }

    #[test]
    fn a_part_may_lie_on_a_monitor_left_of_the_primary_one() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let all = rect(-2560, -300, 1920, 1140);
        let button = rect(-2600, -310, -2400, -250);
        assert_eq!(part(button, all), Some(rect(-2560, -300, -2400, -250)));
        assert_eq!(part(rect(-3000, 0, -2560, 10), all), None);
    }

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
    fn a_name_that_says_more_than_looking_around_is_asked_for() {
        for name in [
            "Gönder",
            "GÖNDER",
            "Yanıtı gönder (Ctrl+Enter)",
            "Öde",
            "Hemen öde: 250 TL",
            "SATIN AL",
            "Sil",
            "SİL",
            "Kaldır",
            "KALDIR",
            "Oturum aç",
            "Kabul et",
            "Tümünü kabul et",
            "Yükle",
            "Paylaş",
            "Kapat",
            "Delete…",
            "Sign in",
            "Accept all",
            "Install now",
            "Don't send",
            "Yayımla",
            "Ödemeyi yap",
            "Geri Dönüşüm Kutusu'nu boşalt",
            "Empty Recycle Bin",
            "Empty trash",
            "Discard changes",
            "Sıfırla",
            "Reset",
            "Kaydetme",
            "Don’t save",
            "Abone ol",
            "Subscribe",
            "Transfer et",
            "Transfer",
            "Gönderin",
            "Siliniz",
            "Ödeyin",
            "Satın alın",
            "Kabul edin",
            "Kabul ediniz",
            "Yükleyiniz",
            "Kurun",
            "Kapatın ve çıkın",
            "Place your order",
            "Place order",
            "Complete order",
            "Order now",
            "Buy now",
            "Siparişinizi verin",
            "Siparişi ver",
            "Siparişinizi tamamlayın",
            "Alışverişi tamamla",
            "Şimdi Al",
            "Hemen alın",
            "Çöp kutusuna taşı",
            "Çöpe at",
            "Çöp Kutusu'na taşı",
            "Geri dönüşüm kutusuna at",
            "Geri Dönüşüm Kutusu'na taşı",
            "Move to trash",
            "Move to Recycle Bin",
            // Taken apart by marks that do not show.
            "Go\u{308}nder",
            "Payla\u{15f}",
            "Paylas\u{327}",
            "S\u{ad}il",
            "Gön\u{200b}der",
            &format!("{} sil", "çok uzun bir ad ".repeat(20)),
        ] {
            assert!(risky(name, UIA_MenuItemControlTypeId), "{name}");
        }
        for name in [
            "",
            "Kaydet",
            "Silgi",
            "Silinenler",
            "Kurumsal",
            "Kaydetmek için",
            "Biçimlendirme",
            "Format painter",
            "Kabul edilenler",
            "Ödeme geçmişi",
            "Gönderilenler",
            "Paylaşılan dosyalar",
            "Kapatma",
            "Yükleniyor",
            "Payment",
            "Postane",
            "Siparişlerim",
            "Siparişi verilenler",
            "Order history",
            "Şimdi alışveriş listesi",
            "Çöp kutusu",
            "Trash",
            "Tamam",
            "OK",
            "Evet",
            "Yes",
            "Closed",
            "Ara",
        ] {
            assert!(!risky(name, UIA_ButtonControlTypeId), "{name}");
        }
        for name in ["Biçimlendir", "Biçimlendirin", "Format"] {
            assert!(risky(name, UIA_ButtonControlTypeId), "{name}");
            assert!(!risky(name, UIA_MenuItemControlTypeId), "{name}");
        }
        assert_eq!(clean("a\u{202e}b\u{200b}").as_deref(), Some("ab"));
        for risk in [RISKS_TR, RISKS_EN, RISKS_ALONE, CONFIRMS].concat() {
            assert_eq!(crate::apps::plain(risk), risk, "written as it is compared");
        }
    }

    #[test]
    fn a_button_that_says_yes_is_told_from_near_words() {
        for name in [
            "Evet",
            "Evet, hepsi",
            "Tamam",
            "TAMAM",
            "Devam et",
            "Devam edin",
            "Eminim",
            "Yes",
            "Yes, continue",
            "OK",
            "&OK",
            "Okay",
            "Continue",
            "Proceed",
            "O\u{200b}K",
        ] {
            assert!(confirms(name, UIA_ButtonControlTypeId), "{name}");
            assert!(!confirms(name, UIA_ListItemControlTypeId), "{name}");
        }
        for name in [
            "",
            "Tamamlananlar",
            "Tamamla",
            "Okul",
            "Oku",
            "Sağ ok",
            "Yesterday",
            "Continued",
            "Devam eden işler",
            "Kaydet",
        ] {
            assert!(!confirms(name, UIA_ButtonControlTypeId), "{name}");
        }
    }

    #[test]
    fn a_program_is_known_by_its_file_name() {
        let programs = ["KeePass.exe".to_owned(), "Bitwarden.exe".to_owned()];
        assert!(listed(r"C:\Araçlar\keepass.EXE", &programs));
        assert!(listed("Bitwarden.exe", &programs));
        assert!(!listed(r"C:\KeePass.exe\notepad.exe", &programs));
        assert!(!listed("KeePass.exe.bak", &programs));
        assert!(!listed("KeePass.exe", &[]));
    }

    #[test]
    fn only_the_part_on_the_primary_monitor_counts() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let on = |r| on_screen(r, (1920, 1080));
        assert_eq!(on(rect(10, 20, 30, 40)), Some(rect(10, 20, 30, 40)));
        assert_eq!(on(rect(-50, 1000, 50, 2000)), Some(rect(0, 1000, 50, 1080)));
        for gone in [
            rect(1920, 0, 2000, 50),
            rect(-90, 0, 0, 50),
            rect(5, 5, 5, 9),
            rect(9, 9, 5, 5),
        ] {
            assert_eq!(on(gone), None, "{gone:?}");
        }
    }

    /// A small window of `controls` (class, name, style) that takes no focus. With `pumped` its
    /// thread answers messages until the sender is dropped, else it hangs until then.
    fn test_window(
        controls: &'static [(&str, &str, u32)],
        pumped: bool,
    ) -> (Win, std::sync::mpsc::Sender<()>) {
        use std::sync::mpsc::{TryRecvError, channel};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, HMENU, MSG, PM_REMOVE, PeekMessageW,
            WINDOW_STYLE, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
        };
        use windows::core::{HSTRING, w};
        let (made, window) = channel();
        let (keep, gone) = channel::<()>();
        std::thread::spawn(move || {
            // SAFETY: windows of this thread from system classes, destroyed at its end.
            unsafe {
                let parent = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    w!("Static"),
                    w!("nyxfall test"),
                    WS_POPUP | WS_VISIBLE,
                    60,
                    60,
                    240,
                    40 * controls.len() as i32,
                    None,
                    None::<HMENU>,
                    None,
                    None,
                )
                .unwrap();
                for (row, (class, name, style)) in (0..).zip(controls) {
                    CreateWindowExW(
                        Default::default(),
                        &HSTRING::from(*class),
                        &HSTRING::from(*name),
                        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(*style),
                        10,
                        5 + 40 * row,
                        200,
                        30,
                        Some(parent),
                        None::<HMENU>,
                        None,
                        None,
                    )
                    .unwrap();
                }
                made.send(parent.0 as isize).unwrap();
                while gone.try_recv() != Err(TryRecvError::Disconnected) {
                    let mut msg = MSG::default();
                    while pumped && PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                let _ = DestroyWindow(parent);
            }
        });
        let hwnd = HWND(window.recv().unwrap() as _);
        (win(hwnd).unwrap(), keep)
    }

    fn uia() -> Uia {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        // SAFETY: COM on this test's own thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // Two made at the same moment fail; the program makes only one.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        Uia::new().unwrap()
    }

    #[test]
    fn the_list_holds_what_can_be_clicked_and_no_password_nor_value() {
        const WS_DISABLED: u32 = 0x0800_0000;
        const ES_READONLY: u32 = 0x800;
        let (window, keep) = test_window(
            &[
                ("Button", "Kaydet", 0),
                ("Button", "Kapalı", WS_DISABLED),
                ("Edit", "gizli değer", ES_PASSWORD as u32),
                ("Edit", "yazılmış değer", 0),
                ("Static", "Yalnız yazı", 0),
                ("Button", "Koyu tema", 3),
                ("Button", "Sil", 0),
                ("Button", "Ara", 0),
                ("Button", "ARA", 0),
                ("Button", "SİL", 0),
                ("Button", "", 0),
                ("Edit", "salt okunur", ES_READONLY),
            ],
            true,
        );
        let uia = uia();
        let items = uia.list(window);
        let told: Vec<_> = items.iter().map(|i| (i.role, i.name.as_str())).collect();
        assert!(told.contains(&("button", "Kaydet")), "{told:?}");
        assert!(told.contains(&("checkbox", "Koyu tema")), "{told:?}");
        assert!(uia.only(window, "kaydet").is_some());
        assert!(uia.only(window, "ara").is_none(), "two of them");
        assert!(uia.only(window, "kay").is_none(), "no part of a name");
        for hidden in ["Kapalı", "gizli değer", "yazılmış değer"] {
            assert!(!told.iter().any(|(_, name)| *name == hidden), "{told:?}");
        }
        assert!(!told.contains(&("", "Yalnız yazı")));
        let (x, y) = items[0].centre();
        // Unless something on this desktop happens to cover the test's window.
        if root_at(x, y) == Some(window) {
            assert_eq!(uia.again(&items[0]), Some((x, y)));
            let renamed = Item {
                name: "Sil".into(),
                element: items[0].element.clone(),
                ..items[0]
            };
            assert_eq!(uia.again(&renamed), None);
            assert!(uia.risk(x, y, Some(&items[0])).is_none());
        } else {
            assert_eq!(uia.again(&items[0]), None, "it is covered");
        }
        let sil = items.iter().find(|i| i.name == "Sil").unwrap();
        let (x, y) = sil.centre();
        let listed = uia.risk(x, y, Some(sil)).unwrap();
        assert_eq!(listed.label.as_deref(), Some("\"Sil\" düğmesi"));
        if root_at(x, y) == Some(window) {
            let found = uia.risk(x, y, None).unwrap();
            assert!(
                uia.same(Some(&listed), Some(&found)),
                "without the list too"
            );
        }
        // The same name on another button is another button.
        let other = items.iter().find(|i| i.name == "SİL").unwrap();
        let (x, y) = other.centre();
        let mut other = uia.risk(x, y, Some(other)).unwrap();
        other.label.clone_from(&listed.label);
        assert!(!uia.same(Some(&listed), Some(&other)));
        assert!(!uia.same(Some(&listed), None) && uia.same(None, None));
        let unknown = Target::unreadable(NO_FOCUS);
        assert!(!unknown.editable && !uia.same(Some(&unknown), Some(&listed)));
        // The row below holds the button without a name.
        let y = y + 40;
        if root_at(x, y) == Some(window) {
            let unnamed = uia.risk(x, y, None).unwrap();
            assert_eq!(unnamed.label.as_deref(), Some(UNNAMED));
        }
        // What typing would go to, as if each child had the focus.
        let field = |row| {
            // SAFETY: a live child window of the test's.
            let element = unsafe {
                let mut child = GetWindow(window.hwnd, GW_CHILD).unwrap();
                for _ in 0..row {
                    child = GetWindow(child, GW_HWNDNEXT).unwrap();
                }
                uia.lister.automation.ElementFromHandle(child).unwrap()
            };
            uia.lister.field(element).unwrap()
        };
        let sil = field(6);
        assert_eq!(sil.label.as_deref(), Some("\"Sil\" düğmesi"));
        assert!(!sil.editable && field(3).editable && !field(11).editable);
        drop(keep);
        // Once the window is gone, so is the control.
        let start = Instant::now();
        while is_live(window) && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(uia.again(&items[0]), None);
    }

    #[test]
    fn a_window_that_hangs_gives_no_list_and_is_not_waited_for() {
        let (window, _keep) = test_window(&[("Button", "Kaydet", 0)], false);
        let uia = uia();
        let start = Instant::now();
        assert!(uia.list(window).is_empty());
        // Without a limit of its own a question to it takes 20 s.
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "{:?}",
            start.elapsed()
        );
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
    fn browsers_and_folders_are_known() {
        let explorer = r"C:\Windows\explorer.exe";
        let chrome = r"C:\Program Files\Google\Chrome\Application\Chrome.exe";
        assert!(browser("Chrome_WidgetWin_1", chrome));
        assert!(browser("CabinetWClass", explorer));
        for shell in ["Progman", "Shell_TrayWnd"] {
            assert!(!browser(shell, explorer), "{shell}");
        }
        assert!(!browser("Notepad", r"C:\Windows\notepad.exe"));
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

    #[test]
    fn a_window_whose_terminal_cannot_be_seen_is_known() {
        let code = r"C:\Users\x\AppData\Local\Programs\Microsoft VS Code\Code.exe";
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        let page = Some("Chrome_RenderWidgetHostHWND");
        for (class, image, focus, expected) in [
            (
                "TscShellContainerClass",
                r"C:\Windows\System32\mstsc.exe",
                Some("x"),
                true,
            ),
            ("KiTTY", r"C:\kitty\kitty.exe", Some("KiTTY"), true),
            (
                "SunAwtFrame",
                r"C:\JetBrains\bin\idea64.exe",
                Some("SunAwtFrame"),
                true,
            ),
            ("Chrome_WidgetWin_1", code, page, true),
            ("Chrome_WidgetWin_1", code, Some(""), true),
            ("Chrome_WidgetWin_1", code, None, true),
            (
                "Chrome_WidgetWin_1",
                code,
                Some("native-edit-context"),
                false,
            ),
            ("Chrome_WidgetWin_1", chrome, page, false),
            (
                "Notepad",
                r"C:\Windows\System32\notepad.exe",
                Some("Edit"),
                false,
            ),
        ] {
            assert_eq!(veiled(class, image, focus), expected, "{image} {focus:?}");
        }
    }
}
