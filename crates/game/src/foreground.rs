//! Finds out whether the foreground window is a game. Reads only window and file names.

use windows::Win32::Foundation::{CloseHandle, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
    MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GA_ROOT, GW_HWNDNEXT, GWL_STYLE, GetAncestor, GetClassNameW, GetClientRect,
    GetForegroundWindow, GetTopWindow, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, WS_CAPTION, WindowFromPoint,
};
use windows::core::{PWSTR, w};

use crate::config::Profile;
use crate::games;
use crate::process::{self, Process};
use crate::vision::Region;
use crate::watcher::GameInfo;

/// Programs that cover the whole monitor without being games.
const NOT_GAMES: &[&str] = &[
    // Shell and lock screen
    "explorer.exe",
    "lockapp.exe",
    "logonui.exe",
    "searchhost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "applicationframehost.exe",
    "textinputhost.exe",
    "dwm.exe",
    "screenclippinghost.exe",
    "snippingtool.exe",
    "lantern.exe",
    // Browsers
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "opera_gx.exe",
    "vivaldi.exe",
    "arc.exe",
    "zen.exe",
    "librewolf.exe",
    "chromium.exe",
    "msedgewebview2.exe",
    // Video and music
    "vlc.exe",
    "mpv.exe",
    "mpc-hc.exe",
    "mpc-hc64.exe",
    "mpc-be64.exe",
    "potplayer.exe",
    "potplayermini64.exe",
    "kodi.exe",
    "plex.exe",
    "microsoft.media.player.exe",
    "video.ui.exe",
    "wmplayer.exe",
    "netflix.exe",
    "spotify.exe",
    "stremio.exe",
    // Work, chat and launchers
    "code.exe",
    "devenv.exe",
    "powerpnt.exe",
    "obs64.exe",
    "discord.exe",
    "ms-teams.exe",
    "zoom.exe",
    "steam.exe",
    "steamwebhelper.exe",
    "epicgameslauncher.exe",
    "mstsc.exe",
    "windowsterminal.exe",
    "acrobat.exe",
    "photos.exe",
];

pub(crate) const NOT_GAME_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "XamlExplorerHostIslandWindow",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub(crate) hwnd: HWND,
    pub monitor: HMONITOR,
    /// Executable file name.
    pub exe: String,
    pub process: Process,
    pub title: String,
    pub covers_monitor: bool,
}

pub(crate) fn foreground_hwnd() -> HWND {
    // SAFETY: no arguments; a null handle is a valid answer and is checked by the callers.
    unsafe { GetForegroundWindow() }
}

/// Monitor of the window in use. `None` for the shell, for this program, which is opened only to
/// change settings, and when no window is in front.
pub(crate) fn active_monitor() -> Option<HMONITOR> {
    let hwnd = foreground_hwnd();
    if hwnd.is_invalid() {
        return None;
    }
    let (mut pid, mut buf) = (0, [0u16; 64]);
    // SAFETY: the pointers refer to live locals, and stale handles only yield errors.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let len = GetClassNameW(hwnd, &mut buf);
        let shell = NOT_GAME_CLASSES.contains(&text(&buf, len).as_str());
        (pid != std::process::id() && !shell)
            .then(|| MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST))
    }
}

pub fn primary_monitor() -> HMONITOR {
    // SAFETY: no pointers.
    unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) }
}

/// Physical screen area of a monitor, or `None` once it is unplugged.
pub fn monitor_rect(monitor: HMONITOR) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a live local of the given size.
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info.rcMonitor)
}

/// Describes the foreground window. `None` on the lock screen, the desktop, or when the
/// owning process may not be queried.
pub fn current() -> Option<Window> {
    describe(foreground_hwnd())
}

/// Describes a window the user could see. `None` once it is closed, hidden or minimised.
pub(crate) fn describe(hwnd: HWND) -> Option<Window> {
    // SAFETY: stale and null handles only yield false.
    if hwnd.is_invalid() || unsafe { !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() }
    {
        return None;
    }
    let mut buf = [0u16; 512];
    // SAFETY: every out-pointer refers to a live local, and stale handles only yield errors.
    unsafe {
        let len = GetClassNameW(hwnd, &mut buf);
        if NOT_GAME_CLASSES.contains(&text(&buf, len).as_str()) {
            return None;
        }
        let len = GetWindowTextW(hwnd, &mut buf);
        let title = text(&buf, len);
        // Packaged apps sit inside a frame window that belongs to another process.
        let owner =
            FindWindowExW(Some(hwnd), None, w!("Windows.UI.Core.CoreWindow"), None).unwrap_or(hwnd);
        let mut pid = 0;
        GetWindowThreadProcessId(owner, Some(&mut pid));
        let (exe, process) = program(pid)?;

        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut rect = RECT::default();
        let screen = monitor_rect(monitor).filter(|_| GetWindowRect(hwnd, &mut rect).is_ok());
        let caption = GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0;
        let zoomed = IsZoomed(hwnd).as_bool();
        let covers_monitor = full_screen(caption, zoomed, &rect, screen.as_ref());
        Some(Window {
            hwnd,
            monitor,
            exe,
            process,
            title,
            covers_monitor,
        })
    }
}

pub(crate) fn text(buf: &[u16], len: i32) -> String {
    String::from_utf16_lossy(&buf[..(len.max(0) as usize).min(buf.len())])
}

/// A maximised window covers the monitor when the taskbar hides itself, with a title bar or
/// without one (as many Electron apps draw their own), so only a window that is not maximised
/// and has no title bar counts as full screen.
fn full_screen(caption: bool, zoomed: bool, window: &RECT, screen: Option<&RECT>) -> bool {
    !caption && !zoomed && screen.is_some_and(|screen| covers(window, screen))
}

fn covers(window: &RECT, monitor: &RECT) -> bool {
    window.left <= monitor.left
        && window.top <= monitor.top
        && window.right >= monitor.right
        && window.bottom >= monitor.bottom
}

/// The executable file name of the process `pid`, and which run of it this is.
fn program(pid: u32) -> Option<(String, Process)> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: the handle is closed on every path, and `len` is the size of `buf`.
    let started = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let started = process::started(process);
        let _ = CloseHandle(process);
        result.ok()?;
        started.ok()?
    };
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    let exe = path.rsplit('\\').next()?.to_owned();
    Some((exe, Process::new(pid, started)))
}

/// The window's drawing area in physical screen pixels.
pub(crate) fn client_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    let mut origin = POINT::default();
    // SAFETY: both pointers refer to live locals.
    let ok = unsafe {
        GetClientRect(hwnd, &mut rect).is_ok() && ClientToScreen(hwnd, &mut origin).as_bool()
    };
    (ok && rect.right > 0 && rect.bottom > 0).then_some(RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x + rect.right,
        bottom: origin.y + rect.bottom,
    })
}

/// Whether the window itself is what the user sees at points spread over its drawing area and
/// over `region`. Click-through overlays are looked through, as the mouse does.
// shortcut: a small window that sits between the points is missed, walk the windows above the
// game and compare rectangles if that ever shows up in the colours.
pub(crate) fn is_uncovered(hwnd: HWND, region: Option<Region>) -> bool {
    let Some(area) = client_rect(hwnd) else {
        return false;
    };
    let on_top = |x: f32, y: f32| {
        let point = POINT {
            x: area.left + ((area.right - area.left - 1) as f32 * x) as i32,
            y: area.top + ((area.bottom - area.top - 1) as f32 * y) as i32,
        };
        // SAFETY: plain queries; a null handle only yields another null handle.
        unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) == hwnd }
    };
    let spread = [0.02, 0.26, 0.5, 0.74, 0.98];
    spread.iter().all(|&x| spread.iter().all(|&y| on_top(x, y)))
        && region.is_none_or(|r| {
            let ends = [0.0, 0.5, 1.0];
            ends.iter()
                .all(|&x| ends.iter().all(|&y| on_top(r.x + r.w * x, r.y + r.h * y)))
        })
}

/// Looks for a listed game among the open windows, for a watcher that starts after the game.
pub(crate) fn find_running(
    profiles: &[Profile],
    excluded: &[String],
) -> Option<(Window, GameInfo)> {
    // SAFETY: plain queries; a window that closes meanwhile ends the walk.
    let next = |hwnd: &HWND| unsafe { GetWindow(*hwnd, GW_HWNDNEXT) }.ok();
    // SAFETY: as above.
    std::iter::successors(unsafe { GetTopWindow(None) }.ok(), next)
        .take(4096)
        .filter_map(describe)
        .filter(|w| is_listed(w, profiles))
        .find_map(|w| classify(&w, profiles, excluded).map(|info| (w, info)))
}

/// Whether the window is a game by name and not only because it covers the monitor.
pub(crate) fn is_listed(window: &Window, profiles: &[Profile]) -> bool {
    games::find(&window.exe, &window.title).is_some()
        || own_profile(profiles, &window.exe).is_some()
}

pub(crate) fn excludes(excluded: &[String], exe: &str) -> bool {
    let exe = exe.to_lowercase();
    excluded.iter().any(|e| e.to_lowercase() == exe)
}

/// An exclusion wins, then a user profile, then the table of known games, then any unlisted window that covers
/// its monitor.
pub fn classify(window: &Window, profiles: &[Profile], excluded: &[String]) -> Option<GameInfo> {
    if excludes(excluded, &window.exe) {
        return None;
    }
    let known = games::find(&window.exe, &window.title);
    let info = |name: &str| GameInfo {
        exe: window.exe.to_lowercase(),
        name: name.to_owned(),
        process: window.process,
        known: known.is_some(),
    };
    if let Some(p) = own_profile(profiles, &window.exe) {
        return Some(info(if p.name.is_empty() {
            &window.exe
        } else {
            &p.name
        }));
    }
    if let Some(game) = known {
        return Some(info(game.name));
    }
    let listed = NOT_GAMES.contains(&window.exe.to_lowercase().as_str());
    (window.covers_monitor && !listed).then(|| {
        info(if window.title.is_empty() {
            &window.exe
        } else {
            &window.title
        })
    })
}

/// The profile that makes `exe` a game. It names only the executable, which says nothing about a
/// shared one.
pub(crate) fn own_profile<'a>(profiles: &'a [Profile], exe: &str) -> Option<&'a Profile> {
    find_profile(profiles, exe).filter(|_| !games::is_shared(&exe.to_lowercase()))
}

pub(crate) fn find_profile<'a>(profiles: &'a [Profile], exe: &str) -> Option<&'a Profile> {
    let exe = exe.to_lowercase();
    profiles
        .iter()
        .find(|p| !p.exe.is_empty() && p.exe.to_lowercase() == exe)
}

#[cfg(test)]
pub(crate) mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        WINDOW_EX_STYLE, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };

    use super::*;
    use crate::GameConfig;

    pub(crate) fn window(exe: &str, title: &str, covers_monitor: bool) -> Window {
        Window {
            hwnd: HWND::default(),
            monitor: HMONITOR::default(),
            exe: exe.into(),
            process: Process::default(),
            title: title.into(),
            covers_monitor,
        }
    }

    #[test]
    fn classification() {
        let name = |w: &Window, p: &[Profile]| classify(w, p, &[]).map(|g| g.name);
        assert_eq!(
            name(&window("cs2.exe", "", false), &[]).unwrap(),
            "Counter-Strike 2"
        );
        assert_eq!(
            name(&window("Indie.exe", "Indie", true), &[]).unwrap(),
            "Indie"
        );
        assert_eq!(name(&window("Indie.exe", "Indie", false), &[]), None);
        assert_eq!(name(&window("Chrome.exe", "Video", true), &[]), None);
        assert_eq!(name(&window("javaw.exe", "IDE", false), &[]), None);
        let profile = Profile {
            exe: "INDIE.exe".into(),
            name: "Mine".into(),
            health: None,
        };
        assert_eq!(
            name(&window("Indie.exe", "", false), &[profile]).unwrap(),
            "Mine"
        );
        assert_eq!(name(&window("", "", false), &[Profile::default()]), None);
        // A marked Minecraft must not turn every Java program into a game.
        let java = [Profile {
            exe: "javaw.exe".into(),
            name: "Minecraft: Java Edition".into(),
            health: None,
        }];
        assert_eq!(name(&window("javaw.exe", "IDE", false), &java), None);
        assert!(name(&window("javaw.exe", "Minecraft 1.21", false), &java).is_some());
        let mut config = GameConfig {
            excluded: vec!["CS2.exe".into()],
            ..GameConfig::default()
        };
        let cs2 = window("cs2.exe", "", true);
        assert_eq!(classify(&cs2, &[], &config.excluded), None);
        assert!(config.excludes("cs2.exe") && !config.excludes("indie.exe"));
        // By name, or only as it fills the screen.
        assert!(config.lists(&classify(&cs2, &[], &[]).unwrap()));
        let indie = classify(&window("Indie.exe", "", true), &[], &[]).unwrap();
        let java = classify(&window("javaw.exe", "IDE", true), &[], &[]).unwrap();
        assert!(!config.lists(&indie));
        config.profiles = ["Indie.exe", "javaw.exe"]
            .map(|exe| Profile {
                exe: exe.into(),
                ..Profile::default()
            })
            .into();
        assert!(config.lists(&indie) && !config.lists(&java));
    }

    /// A real window far outside every monitor, so nothing shows up on the desktop.
    pub(crate) struct Popup(pub(crate) HWND);
    impl Popup {
        pub(crate) fn new(x: i32, y: i32, w: i32, h: i32, style: WINDOW_EX_STYLE) -> Self {
            use windows::Win32::Foundation::COLORREF;
            use windows::Win32::UI::WindowsAndMessaging::*;
            // SAFETY: a built-in class and no pointers; the window belongs to this thread.
            unsafe {
                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | style,
                    w!("EDIT"),
                    w!(""),
                    WS_POPUP,
                    x,
                    y,
                    w,
                    h,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                if style.contains(WS_EX_LAYERED) {
                    SetLayeredWindowAttributes(hwnd, COLORREF(0), 200, LWA_ALPHA).unwrap();
                }
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                Popup(hwnd)
            }
        }
    }
    impl Drop for Popup {
        fn drop(&mut self) {
            // SAFETY: created by this thread and destroyed once.
            unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0) }.unwrap();
        }
    }

    #[test]
    fn a_window_on_top_is_noticed_and_a_click_through_overlay_is_not() {
        // SAFETY: affects only this test thread.
        unsafe {
            windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            )
        };
        let none = WINDOW_EX_STYLE(0);
        let health = Region {
            x: 0.3,
            y: 0.9,
            w: 0.06,
            h: 0.05,
        };
        let game = Popup::new(-30_000, -30_000, 800, 450, none);
        assert!(is_uncovered(game.0, Some(health)));
        let overlay = Popup::new(
            -30_000,
            -30_000,
            800,
            450,
            WS_EX_LAYERED | WS_EX_TRANSPARENT,
        );
        assert!(is_uncovered(game.0, Some(health)), "click-through overlay");
        drop(overlay);
        let beside = Popup::new(-29_200, -30_000, 300, 450, none);
        assert!(is_uncovered(game.0, Some(health)), "window beside the game");
        drop(beside);
        // Only over the health number, between the spread points.
        let small = Popup::new(-30_000 + 250, -30_000 + 400, 45, 30, none);
        assert!(!is_uncovered(game.0, Some(health)));
        assert!(is_uncovered(game.0, None));
        drop(small);
        let half = Popup::new(-30_000, -30_000, 400, 450, none);
        assert!(!is_uncovered(game.0, None));
        drop(half);
        assert!(is_uncovered(game.0, Some(health)));
        assert!(describe(game.0).is_some());
        let handle = game.0;
        drop(game);
        assert!(!is_uncovered(handle, None));
        assert!(describe(handle).is_none());
    }

    #[test]
    fn exclusions_are_lower_case() {
        assert!(NOT_GAMES.iter().all(|e| **e == e.to_lowercase()));
    }

    #[test]
    fn covering_handles_negative_monitor_origins() {
        let r = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        assert!(covers(&r(-1920, 0, 0, 1080), &r(-1920, 0, 0, 1080)));
        assert!(!covers(&r(-1920, 0, 0, 1040), &r(-1920, 0, 0, 1080)));
        let (screen, window) = (r(0, 0, 1920, 1080), r(-8, -8, 1928, 1088));
        assert!(full_screen(false, false, &window, Some(&screen)), "a game");
        assert!(
            !full_screen(true, false, &window, Some(&screen)),
            "a title bar"
        );
        assert!(
            !full_screen(false, true, &window, Some(&screen)),
            "a maximised app with its own title bar over a hidden taskbar"
        );
        assert!(!full_screen(false, false, &window, None), "monitor gone");
    }
}
