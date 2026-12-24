//! The command bar: a small window low on the screen, opened by [`HOTKEY`] or the tray, in which any
//! command can be typed or said. It only shows what the island is told and hands on what is typed:
//! [`voice::typed`] runs it as if it was said, and approvals stay on the island's sheet alone.
//!
//! Commands and the screen agent act on the window in front, and the agent touches none of Nyx's
//! own. So the bar remembers the window it was opened over, steps aside on Enter and brings that
//! one back before the sentence goes out; then it shows how it went without taking the keyboard.
//! While a screen task of its own runs it stays away: a window of the backend that lets clicks
//! through turns into a layered one that this renderer does not paint, and the island's pill shows
//! the steps already. The hotkey still brings it, with the step and "Durdur".

use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

use lantern_game::foreground;
use nyx_light::ui::{BarMark, BarWindow, NyxState, Theme};
use slint::{
    CloseRequestResponse, ComponentHandle, PhysicalPosition, Timer, TimerMode,
    winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent},
};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Gdi::{
            GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        },
    },
    System::SystemInformation::GetTickCount,
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
        WindowsAndMessaging::{
            GW_HWNDNEXT, GWL_EXSTYLE, GetForegroundWindow, GetTopWindow, GetWindow, GetWindowLongW,
            GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
            SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        },
    },
};

use crate::{island, screen, voice};

pub const HOTKEY: &str = "Win+Alt+Boşluk";
/// The bar's width and its gap to the work area's end, in DIP.
const WIDTH: f32 = 560.0;
const GAP: f32 = 24.0;
/// Where the window waits while it steps aside. Hidden, it would come back with the focus and,
/// as the renderer paints only what changed, with parts of it blank.
const ASIDE: i32 = -32000;
/// How many sentences Up and Down walk through.
const RECENT: usize = 5;
/// An answer stays at least this long, and longer the more there is to read.
const LINGER: Duration = Duration::from_secs(4);
/// How often a window that is not there or not in front yet is looked for, and how many times.
const POLL: Duration = Duration::from_millis(20);
const TRIES: u32 = 25;
/// A question or a failure takes the keyboard back only this soon after Enter, and only while the
/// user touched nothing since; letting go of Enter does not count.
const STILL_HERE: Duration = Duration::from_secs(20);
const KEY_UP_MS: u32 = 400;
const NOT_IN_FRONT: &str = "Önceki pencere öne gelmedi. Ona tıkla, sonra yeniden dene.";

/// The last sentences, only in memory.
#[derive(Default)]
struct Recent {
    list: Vec<String>,
    /// How many steps back the field shows; 0 is what was being typed, kept in `draft`.
    back: usize,
    draft: String,
}

impl Recent {
    fn add(&mut self, text: &str) {
        self.back = 0;
        self.list.retain(|old| old != text);
        if self.list.len() == RECENT {
            self.list.remove(0);
        }
        self.list.push(text.to_owned());
    }

    /// The sentence one step older (-1) or newer than the one shown; `None` at either end.
    fn step(&mut self, by: i32, shown: &str) -> Option<String> {
        let back = if by < 0 {
            self.back + 1
        } else {
            self.back.checked_sub(1)?
        };
        if back > self.list.len() {
            return None;
        }
        if self.back == 0 {
            shown.clone_into(&mut self.draft);
        }
        self.back = back;
        Some(match back {
            0 => std::mem::take(&mut self.draft),
            _ => self.list[self.list.len() - back].clone(),
        })
    }
}

#[derive(Default)]
struct Bar {
    window: Option<BarWindow>,
    /// The window the bar was opened over, 0 for none.
    front: isize,
    /// The window stands off the screen, for a sentence, a screen task or an approval.
    aside: bool,
    /// An approval sent it aside; it comes back when the sheet closes.
    sheet: bool,
    /// Its own sentence is under way and nothing came of it yet.
    waits: bool,
    /// That sentence started a screen task.
    task: bool,
    focused: bool,
    hovered: bool,
    /// The bar itself takes the keyboard now, so `front` is known.
    activating: bool,
    /// When Enter was pressed, and Windows' tick count then.
    sent: Option<(Instant, u32)>,
    /// The typed sentence at hand.
    sentence: String,
    /// What the island was told last: a state that is not idle, and what the bar makes of it.
    nyx: bool,
    mark: BarMark,
    line: String,
    said: String,
    share: Option<f32>,
    recent: Recent,
    /// Another program holds the hotkey.
    taken: bool,
}

thread_local! {
    static BAR: RefCell<Bar> = RefCell::default();
    /// Closes the bar once its answer was read.
    static LEAVE: Timer = Timer::default();
}

fn with<R>(f: impl FnOnce(&mut Bar) -> R) -> R {
    BAR.with_borrow_mut(f)
}

fn window() -> Option<BarWindow> {
    with(|b| b.window.as_ref().map(ComponentHandle::clone_strong))
}

fn hwnd() -> Option<HWND> {
    window().and_then(|w| nyx_clip::hwnd(w.window()))
}

/// Whether the hotkey could be registered; the settings page says so when not.
pub fn hotkey(registered: bool) {
    with(|b| b.taken = !registered);
}

/// What the settings page should say about the bar, empty when all is well.
pub fn note() -> String {
    if with(|b| b.taken) {
        format!(
            "{HOTKEY} kısayolunu başka bir uygulama kullanıyor; komut çubuğunu bildirim alanındaki \"Nyx'e yaz\" açar."
        )
    } else {
        String::new()
    }
}

/// The hotkey: opens the bar, takes the keyboard to one that has it not, or closes it.
pub fn toggle() {
    let (shown, focused) = with(|b| (b.window.is_some() && !b.aside, b.focused));
    if shown && focused {
        return leave();
    }
    // SAFETY: plain query.
    open(unsafe { GetForegroundWindow() });
}

/// The tray's "Nyx'e yaz": its menu is in front by now, so the window behind it is meant.
pub fn from_tray() {
    open(behind());
}

fn open(front: HWND) {
    // The sheet has the keys, and Kübra's code is never typed.
    if voice::approving() || voice::typable("").is_err() {
        return;
    }
    if hwnd() != Some(front) {
        with(|b| b.front = front.0 as isize);
    }
    if window().is_some() {
        reveal();
        return activate();
    }
    with(|b| {
        b.recent.back = 0;
        b.waits = false;
        b.task = false;
        b.aside = false;
        if !b.nyx {
            clear(b);
        }
    });
    let made = BarWindow::new().and_then(|window| {
        bind(&window);
        // Made where it belongs, so it is not seen anywhere else first.
        if let Some(area) = area() {
            let (x, y, ..) = spot(area.0, area.1, window.get_wanted());
            window.window().set_position(PhysicalPosition::new(x, y));
        }
        with(|b| b.window = Some(window.clone_strong()));
        push();
        window.show()
    });
    match made {
        Ok(()) => settle(TRIES),
        Err(e) => {
            close();
            nyx_light::win::error_box(&format!("Komut çubuğu açılamadı: {e}"));
        }
    }
}

/// Windows makes the window a moment after it was asked to show; then it gets its place, its round
/// corners and the keyboard.
fn settle(tries: u32) {
    let Some(window) = window() else { return };
    if hwnd().is_none() && tries > 0 {
        return Timer::single_shot(POLL, move || settle(tries - 1));
    }
    nyx_clip::round(window.window());
    window.window().with_winit_window(|w| {
        use slint::winit_030::winit::platform::windows::WindowExtWindows;
        w.set_skip_taskbar(true);
    });
    unseen();
    place();
    activate();
}

fn activate() {
    let Some(window) = window() else { return };
    with(|b| b.activating = true);
    nyx_clip::to_front(window.window());
    window.invoke_start();
}

fn bind(window: &BarWindow) {
    window
        .global::<Theme>()
        .set_calm(!nyx_light::win::animations_enabled());
    window.on_submit(|text, screen| submit(&text, screen));
    window.on_stop(stop);
    window.on_mic(mic);
    window.on_dismiss(|| nyx_clip::later(leave));
    window.on_recall(|by| {
        let Some(window) = self::window() else { return };
        if let Some(text) = with(|b| b.recent.step(by, &window.get_typed())) {
            window.invoke_write(text.into());
        }
    });
    window.on_cut(|text| {
        text.chars()
            .take(voice::MAX_TYPED)
            .collect::<String>()
            .into()
    });
    window.on_resized(|| nyx_clip::later(place));
    window.window().on_close_requested(|| {
        nyx_clip::later(leave);
        CloseRequestResponse::KeepWindowShown
    });
    window.window().on_winit_window_event(|_, event| {
        match event {
            WindowEvent::Focused(on) => focus(*on),
            WindowEvent::CursorEntered { .. } => with(|b| b.hovered = true),
            WindowEvent::CursorLeft { .. } => with(|b| b.hovered = false),
            // The backend resized it for the other monitor.
            WindowEvent::ScaleFactorChanged { .. } => nyx_clip::later(place),
            _ => {}
        }
        EventResult::Propagate
    });
}

fn focus(on: bool) {
    let clicked = with(|b| {
        b.focused = on;
        on && !std::mem::take(&mut b.activating)
    });
    if clicked {
        let front = behind();
        with(|b| b.front = front.0 as isize);
    }
    if let Some(window) = window() {
        window.set_focused(on);
    }
    if !on {
        nyx_clip::later(blurred);
    }
}

/// The user went on elsewhere: a bar with nothing under way and nothing left to do in it goes.
fn blurred() {
    let Some(window) = window() else { return };
    let idle = with(|b| !b.focused && !b.aside && !b.nyx && b.mark != BarMark::Failed);
    if idle && window.get_typed().is_empty() && !busy() {
        close();
    }
}

/// Esc, the hotkey or the button: the keyboard goes back, and the bar with it. The result of its
/// own screen task still brings it back.
fn leave() {
    let focused = with(|b| b.focused);
    if with(|b| b.task && b.waits) && screen::running() {
        step_aside();
    } else {
        close();
    }
    if focused {
        give_back();
    }
}

/// Frees the window, at the end or when it is done with.
pub fn close() {
    LEAVE.with(Timer::stop);
    let window = with(|b| {
        b.waits = false;
        b.task = false;
        b.sheet = false;
        b.aside = false;
        b.focused = false;
        b.hovered = false;
        b.sentence.clear();
        if !b.nyx {
            clear(b);
        }
        b.window.take()
    });
    if let Some(window) = window {
        // Nothing is left to hide if this fails, because the window is dropped next.
        let _ = window.hide();
    }
}

fn clear(b: &mut Bar) {
    b.mark = BarMark::Idle;
    b.line.clear();
    b.said.clear();
}

// --- What is typed ------------------------------------------------------------------------

fn submit(text: &str, screen: bool) {
    if !text.chars().any(char::is_alphanumeric) {
        return;
    }
    let text = match voice::typable(text) {
        Ok(text) => text.to_owned(),
        Err(why) => return refused(why),
    };
    // SAFETY: plain query.
    let now = (Instant::now(), unsafe { GetTickCount() });
    // An answer means nothing on its own, and a password is not kept.
    let kept = !voice::asks() && !nyx_memory::looks_secret(&text);
    with(|b| {
        if kept {
            b.recent.add(&text);
        }
        b.recent.back = 0;
        b.sentence.clone_from(&text);
        b.sent = Some(now);
        b.waits = true;
    });
    if let Some(window) = window() {
        window.invoke_write(text.as_str().into());
    }
    LEAVE.with(Timer::stop);
    step_aside();
    give_back();
    hand_over(text, screen, TRIES);
}

/// Why a sentence did not go out; it stays in the field, unless it may be Kübra's code.
fn refused(why: &str) {
    if voice::typable("").is_err()
        && let Some(window) = window()
    {
        window.invoke_write("".into());
    }
    with(|b| {
        b.waits = false;
        b.mark = BarMark::Failed;
        why.clone_into(&mut b.line);
        b.said.clear();
    });
    reveal();
}

/// Sends the sentence out once the remembered window is in front again.
fn hand_over(text: String, screen: bool, tries: u32) {
    let front = with(|b| b.front);
    let there = front == 0 || !exists(front) || nyx_clip::in_front(front);
    if !there && tries > 0 {
        return Timer::single_shot(POLL, move || hand_over(text, screen, tries - 1));
    }
    // Closed meanwhile, or a newer sentence came.
    if with(|b| !b.waits || b.sentence != text) {
        return;
    }
    let looks = screen || screen::question(&text) || screen::goal(&text).is_some();
    if !there && looks {
        refused(NOT_IN_FRONT);
        return activate();
    }
    let ran = screen::running();
    if let Err(why) = voice::typed(&text, screen) {
        return refused(why);
    }
    let task = screen::running() && (looks || !ran);
    with(|b| b.task = task);
    if !task && with(|b| b.waits && b.nyx) {
        reveal();
    }
}

/// The microphone: the window behind gets the keyboard back first, as what is said may be for it.
fn mic() {
    with(|b| {
        b.sentence.clear();
        b.sent = None;
        b.waits = true;
    });
    give_back();
    voice::mic_or_answer();
}

fn stop() {
    if screen::running() {
        screen::stop();
    } else {
        voice::quiet();
    }
}

// --- What the island is told ----------------------------------------------------------------

/// As [`island::voice`]; an answer stays after the island's went.
pub fn voice(state: NyxState, line: &str) {
    let mark = match state {
        NyxState::Idle | NyxState::Sleeping => BarMark::Idle,
        NyxState::Listening if voice::asks() && !voice::hears() => BarMark::Asking,
        NyxState::Listening => BarMark::Listening,
        NyxState::Thinking => BarMark::Working,
        NyxState::Speaking | NyxState::Happy => BarMark::Done,
        NyxState::Error => BarMark::Failed,
    };
    let ended = mark == BarMark::Idle;
    let dropped = with(|b| {
        b.nyx = !ended;
        if !ended {
            b.mark = mark;
            line.clone_into(&mut b.line);
            return false;
        }
        let told = matches!(b.mark, BarMark::Done | BarMark::Failed);
        if b.window.is_none() || !told {
            clear(b);
        }
        // Nothing came of what was under way: stopped, or no answer.
        !told
    });
    let Some(window) = window() else { return };
    if ended {
        push();
        // What it waits for in a screen task or behind a sheet is still to come.
        let task = screen::running() && with(|b| b.task && b.waits);
        if dropped && !task && !with(|b| b.sheet) {
            nyx_clip::later(dropped_now);
        }
        return;
    }
    if matches!(mark, BarMark::Done | BarMark::Asking) {
        let sentence = with(|b| b.sentence.clone());
        if !sentence.is_empty() && window.get_typed() == sentence.as_str() {
            window.invoke_write("".into());
        }
    }
    if mark == BarMark::Asking {
        // The answer to a question goes to it, not to the screen agent.
        window.set_screen(false);
    }
    let told = matches!(mark, BarMark::Done | BarMark::Failed | BarMark::Asking);
    let running = with(|b| b.task) && screen::running();
    let comes = told && !running && with(|b| !b.sheet && b.waits);
    if comes {
        with(|b| {
            b.waits = false;
            b.task = false;
        });
        reveal();
        if mark != BarMark::Done && undisturbed() {
            activate();
        }
    } else {
        push();
    }
    if mark == BarMark::Done {
        linger(LINGER.max(island::reading(line)));
    } else {
        LEAVE.with(Timer::stop);
    }
}

/// There is nothing to show any more: the bar goes, unless the user is in it or left words there.
fn dropped_now() {
    let Some(window) = window() else { return };
    let gone = with(|b| {
        let gone = !b.nyx && b.mark == BarMark::Idle;
        b.waits &= !gone;
        gone
    });
    if !gone {
        return;
    }
    if with(|b| b.focused) || !window.get_typed().is_empty() {
        reveal();
    } else {
        close();
    }
}

/// Closes the bar after `time`, unless it is being used or more is on its way.
fn linger(time: Duration) {
    LEAVE.with(|t| {
        t.start(TimerMode::SingleShot, time, || {
            let read =
                with(|b| !b.focused && !b.hovered && !b.nyx && !b.aside && b.mark == BarMark::Done);
            if read {
                close();
            } else if with(|b| b.mark == BarMark::Done) {
                linger(Duration::from_secs(1));
            }
        });
    });
}

/// As [`island::said`].
pub fn said(text: &str) {
    with(|b| text.clone_into(&mut b.said));
    push();
}

/// As [`island::task`]. The agent gets the screen to itself from its first look on.
pub fn task(progress: Option<f32>) {
    let begins = with(|b| {
        let begins = b.share.is_none() && progress.is_some() && b.window.is_some() && !b.aside;
        b.share = progress;
        b.waits |= begins;
        b.task |= begins;
        begins
    });
    unseen();
    push();
    if begins {
        let focused = with(|b| b.focused);
        step_aside();
        if focused {
            give_back();
        }
    }
}

/// An approval sheet is up and has taken the keys.
pub fn asked() {
    if window().is_none() || with(|b| b.aside) {
        return;
    }
    let focused = with(|b| {
        b.sheet = true;
        b.focused
    });
    step_aside();
    if focused {
        give_back();
    }
}

/// The sheet is gone. What it was about goes on; during a screen task only its end shows.
pub fn sheet_closed() {
    let back = with(|b| std::mem::take(&mut b.sheet) && !(b.task && b.waits));
    if back {
        reveal();
    }
}

// --- The window ----------------------------------------------------------------------------

fn busy() -> bool {
    let mark = with(|b| b.mark);
    screen::running()
        || matches!(
            mark,
            BarMark::Listening | BarMark::Working | BarMark::Asking
        )
}

/// Shows what the bar knows, if its window is there.
fn push() {
    let Some(window) = window() else { return };
    let (mark, line, said, share) = with(|b| {
        (
            b.mark,
            b.line.clone(),
            b.said.clone(),
            b.share.unwrap_or(-1.0),
        )
    });
    window.set_mark(mark);
    window.set_said(said.into());
    window.set_line(line.into());
    window.set_share(share);
    window.set_busy(busy());
}

/// Keeps the bar out of the screen agent's pictures while a task runs, as the island does.
fn unseen() {
    let task = with(|b| b.share.is_some());
    if let Some(window) = window() {
        window
            .window()
            .with_winit_window(|w| w.set_content_protected(task));
    }
}

/// Brings the bar back to its place without taking the keyboard.
fn reveal() {
    with(|b| {
        b.aside = false;
        b.sheet = false;
    });
    push();
    place();
}

fn step_aside() {
    with(|b| {
        b.aside = true;
        b.hovered = false;
    });
    if let Some(hwnd) = hwnd() {
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        // SAFETY: the window belongs to this thread.
        let _ = unsafe { SetWindowPos(hwnd, None, ASIDE, ASIDE, 0, 0, flags) };
    }
}

/// Puts the remembered window in front again.
fn give_back() {
    let front = with(|b| b.front);
    if exists(front) {
        // SAFETY: a stale handle only makes the call fail.
        let _ = unsafe { SetForegroundWindow(HWND(front as *mut _)) };
    }
}

fn exists(window: isize) -> bool {
    // SAFETY: plain query on whatever the handle is by now.
    window != 0 && unsafe { IsWindow(Some(HWND(window as *mut _))) }.as_bool()
}

/// Whether the user is still where Enter left them, waiting for what comes of it.
fn undisturbed() -> bool {
    let Some((at, tick)) = with(|b| b.sent) else {
        return false;
    };
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure is a live local with its size set.
    let known = unsafe { GetLastInputInfo(&mut last) }.as_bool();
    // Input from before Enter counts backwards.
    let since = last.dwTime.wrapping_sub(tick) as i32;
    known && at.elapsed() < STILL_HERE && since <= KEY_UP_MS as i32
}

/// Puts the bar low on the monitor of the window it was opened over, as high as it needs.
fn place() {
    let (Some(window), Some(hwnd)) = (window(), hwnd()) else {
        return;
    };
    if with(|b| b.aside) {
        return;
    }
    let Some((work, scale)) = area() else { return };
    let (x, y, w, h) = spot(work, scale, window.get_wanted());
    let flags = SWP_NOZORDER | SWP_NOACTIVATE;
    // SAFETY: the window belongs to this thread.
    let _ = unsafe { SetWindowPos(hwnd, None, x, y, w, h, flags) };
}

/// The bar's corner and size in pixels: centred, [`GAP`] above the end of the work area.
fn spot(work: RECT, scale: f32, height: f32) -> (i32, i32, i32, i32) {
    let px = |dip: f32| (dip * scale).round() as i32;
    let (w, h) = (px(WIDTH), px(height));
    let x = work.left + (work.right - work.left - w) / 2;
    let y = work.bottom - px(GAP) - h;
    (x.max(work.left), y.max(work.top), w, h)
}

/// The work area and the scale of the monitor the remembered window is on.
fn area() -> Option<(RECT, f32)> {
    let front = with(|b| b.front);
    let monitor: HMONITOR = if exists(front) {
        // SAFETY: plain query; the nearest monitor is always there.
        unsafe { MonitorFromWindow(HWND(front as *mut _), MONITOR_DEFAULTTONEAREST) }
    } else {
        foreground::primary_monitor()
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: every pointer refers to a live local.
    unsafe {
        GetMonitorInfoW(monitor, &mut info)
            .as_bool()
            .then_some(())?;
        // Failing leaves the 96 of an unscaled monitor.
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
    }
    Some((info.rcWork, dpi as f32 / 96.0))
}

/// The topmost ordinary window of another program: what the user had in front before Nyx.
fn behind() -> HWND {
    /// More windows than anybody has; the order may change while it is walked.
    const MOST: usize = 2000;
    // SAFETY: plain queries; a window that is gone by then only yields false.
    unsafe {
        let mut next = GetTopWindow(None);
        for _ in 0..MOST {
            let Ok(hwnd) = next else { break };
            if ordinary(hwnd) {
                return hwnd;
            }
            next = GetWindow(hwnd, GW_HWNDNEXT);
        }
    }
    HWND::default()
}

unsafe fn ordinary(hwnd: HWND) -> bool {
    // SAFETY: as in `behind`; the pointers refer to live locals.
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && style & (WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) == 0
            && pid != std::process::id()
            && cloaked == 0
            && GetWindowTextLengthW(hwnd) > 0
    }
}

#[cfg(all(test, feature = "fake-light"))]
mod tests {
    use std::{path::PathBuf, rc::Rc};

    use slint::{
        PhysicalSize, PlatformError, Rgb8Pixel, SharedString,
        platform::{
            Key, Platform, WindowAdapter,
            software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        },
    };

    use super::*;
    use crate::commands_log;

    struct Offscreen(Rc<MinimalSoftwareWindow>);

    impl Platform for Offscreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }
    }

    /// The bar on a window without a screen, opened over no window.
    fn opened() -> (Rc<MinimalSoftwareWindow>, BarWindow) {
        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();
        voice::show(NyxState::Idle, "", false);
        open(HWND::default());
        settle(0);
        screen.set_size(PhysicalSize::new(560, 260));
        let window = window().unwrap();
        window.global::<Theme>().set_calm(true);
        focus(true);
        (screen, window)
    }

    fn later() {
        std::thread::sleep(Duration::from_millis(5));
        slint::platform::update_timers_and_animations();
    }

    fn press(screen: &MinimalSoftwareWindow, key: Key) {
        let text = SharedString::from(key);
        screen.dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
        screen.dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
    }

    #[test]
    fn up_and_down_walk_the_last_sentences_and_back_to_the_draft() {
        let mut recent = Recent::default();
        assert_eq!(recent.step(-1, "x"), None);
        for text in ["bir", "iki", "üç", "dört", "beş", "altı", "iki"] {
            recent.add(text);
        }
        assert_eq!(recent.list, ["üç", "dört", "beş", "altı", "iki"]);
        assert_eq!(recent.step(1, "yarım"), None, "nothing is newer");
        assert_eq!(recent.step(-1, "yarım").as_deref(), Some("iki"));
        assert_eq!(recent.step(-1, "iki").as_deref(), Some("altı"));
        assert_eq!(recent.step(1, "altı").as_deref(), Some("iki"));
        assert_eq!(recent.step(1, "iki").as_deref(), Some("yarım"));
        for _ in 0..RECENT {
            assert!(recent.step(-1, "").is_some());
        }
        assert_eq!(recent.step(-1, "üç"), None, "nothing is older");
    }

    #[test]
    fn the_bar_stands_centred_above_the_taskbar_at_every_scale() {
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        assert_eq!(
            spot(rect(0, 0, 1920, 1032), 1.0, 100.0),
            (680, 908, 560, 100)
        );
        assert_eq!(
            spot(rect(0, 0, 2560, 1368), 1.5, 100.0),
            (860, 1182, 840, 150)
        );
        assert_eq!(
            spot(rect(-1920, -200, 0, 832), 1.0, 260.0),
            (-1240, 548, 560, 260),
            "a monitor left of and above another"
        );
        assert_eq!(
            spot(rect(0, 0, 500, 200), 1.0, 260.0),
            (0, 0, 560, 260),
            "never off a small screen's corner"
        );
    }

    #[test]
    fn a_typed_sentence_runs_and_its_answer_stays() {
        let (_, window) = opened();
        commands_log::recorded();
        window.invoke_submit("saat kaç".into(), false);
        assert_eq!(window.get_mark(), BarMark::Done);
        assert!(!window.get_line().is_empty());
        assert_eq!(window.get_typed(), "", "ready for the next");
        assert_eq!(window.get_said(), "saat kaç");
        assert!(!with(|b| b.aside));
        let line = window.get_line();
        voice::show(NyxState::Idle, "", false);
        assert_eq!(window.get_line(), line, "the island's went, this one stays");
        window.invoke_recall(-1);
        assert_eq!(window.get_typed(), "saat kaç");
        // Left alone with nothing in the field, it goes.
        window.invoke_write("".into());
        focus(false);
        later();
        assert!(self::window().is_none());
        assert!(with(|b| b.line.is_empty()));
    }

    #[test]
    fn a_failure_keeps_the_sentence_and_kubra_s_is_neither_run_nor_kept() {
        let (_, window) = opened();
        commands_log::recorded();
        voice::tests::shown();
        window.invoke_submit("Kübra bilgisayarı kapat".into(), false);
        assert_eq!(window.get_mark(), BarMark::Failed);
        assert!(window.get_line().contains("sesle"));
        assert!(with(|b| b.recent.list.is_empty()));
        assert!(commands_log::recorded().is_empty());
        assert!(
            voice::tests::shown().is_empty(),
            "the island hears nothing of it"
        );
        window.invoke_submit("   ".into(), false);
        window.invoke_submit("zıvırt gümbür".into(), false);
        assert_eq!(window.get_mark(), BarMark::Failed);
        assert_eq!(window.get_typed(), "zıvırt gümbür", "for another try");
        voice::show(NyxState::Idle, "", false);
        focus(false);
        later();
        assert!(self::window().is_some(), "a failure waits to be read");
        close();
    }

    #[test]
    fn a_screen_task_and_an_approval_send_the_bar_away_until_there_is_news() {
        let (_, window) = opened();
        focus(false);
        screen::run_for_test(true);
        task(Some(0.2));
        voice::task_line("3/15 · tıkla", true);
        assert!(with(|b| b.aside), "the agent has the screen");
        open(HWND::default());
        assert!(!with(|b| b.aside), "the hotkey brings it");
        assert_eq!(window.get_line(), "3/15 · tıkla");
        assert!(window.get_busy());
        focus(true);
        toggle();
        assert!(with(|b| b.aside), "and sends it back");
        focus(false);
        asked();
        sheet_closed();
        assert!(with(|b| b.aside), "only the end shows");
        screen::run_for_test(false);
        task(None);
        voice::show(NyxState::Happy, "Hedefe ulaşıldı.", true);
        assert!(!with(|b| b.aside));
        assert_eq!(window.get_line(), "Hedefe ulaşıldı.");
        // Another's approval over the open bar.
        asked();
        assert!(with(|b| b.aside));
        sheet_closed();
        assert!(!with(|b| b.aside));
        voice::show(NyxState::Idle, "", false);
        close();
    }

    #[test]
    fn stopped_with_nothing_to_tell_the_bar_goes() {
        let (_, window) = opened();
        voice::show(NyxState::Thinking, "Düşünüyorum…", false);
        assert!(window.get_busy());
        window.invoke_stop();
        later();
        assert!(
            self::window().is_some(),
            "with the keyboard it waits for more"
        );
        assert_eq!(window.get_mark(), BarMark::Idle);
        assert!(!window.get_busy());
        focus(false);
        later();
        assert!(self::window().is_none());
    }

    #[test]
    fn the_keys_of_the_field_do_what_they_say() {
        let (screen, window) = opened();
        with(|b| b.recent.add("sesi kıs"));
        press(&screen, Key::Tab);
        assert!(window.get_screen());
        press(&screen, Key::Tab);
        assert!(!window.get_screen());
        press(&screen, Key::UpArrow);
        assert_eq!(window.get_typed(), "sesi kıs");
        press(&screen, Key::DownArrow);
        assert_eq!(window.get_typed(), "");
        window.invoke_write("saat kaç".into());
        press(&screen, Key::Return);
        assert_eq!(window.get_mark(), BarMark::Done);
        press(&screen, Key::Escape);
        later();
        assert!(self::window().is_none());
        voice::show(NyxState::Idle, "", false);
    }

    /// Draws every state and writes PNGs when `BAR_SHOTS=<folder>` is set.
    #[test]
    fn bar_shots() {
        let Some(out) = std::env::var_os("BAR_SHOTS").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&out).unwrap();
        let (screen, window) = opened();
        let long = "Ankara'da bugün parçalı bulutlu, en yüksek 18, en düşük 7 derece. Öğleden sonra hafif yağmur bekleniyor, yağış ihtimali yüzde 60; şemsiyeni almayı unutma. Akşam rüzgâr güneybatıdan saatte 25 kilometre hızla esecek ve gece sis görülebilir. Yarın hava açık, en yüksek 21 derece olacak, hafta sonu ise sıcaklık düşüyor. ".repeat(3);
        // Name, mark, line, said, field, screen, share, focused.
        type Shot<'a> = (&'a str, BarMark, &'a str, &'a str, &'a str, bool, f32, bool);
        let shots: [Shot; 13] = [
            ("empty", BarMark::Idle, "", "", "", false, -1.0, true),
            (
                "typing",
                BarMark::Idle,
                "",
                "",
                "Spotify'da sakin bir şeyler çal",
                false,
                -1.0,
                true,
            ),
            ("screen-mode", BarMark::Idle, "", "", "", true, -1.0, true),
            (
                "listening",
                BarMark::Listening,
                "Dinliyorum…",
                "",
                "",
                false,
                -1.0,
                true,
            ),
            (
                "working",
                BarMark::Working,
                "Düşünüyorum…",
                "yarın hava nasıl",
                "yarın hava nasıl",
                false,
                -1.0,
                false,
            ),
            (
                "screen-task",
                BarMark::Working,
                "3/15 · tıkla: Dosya menüsü",
                "not defterini aç",
                "",
                true,
                0.2,
                true,
            ),
            (
                "asking",
                BarMark::Asking,
                "\"Işıkları pembe yap\" mı dedin?",
                "ışıkları penbe yap",
                "",
                false,
                -1.0,
                false,
            ),
            (
                "asking-focused",
                BarMark::Asking,
                "Hangisi: rapor.pdf mi, rapor-son.pdf mi?",
                "raporu aç",
                "",
                false,
                -1.0,
                true,
            ),
            (
                "done",
                BarMark::Done,
                "Spotify açılıyor.",
                "Spotify'ı aç",
                "",
                false,
                -1.0,
                false,
            ),
            (
                "done-long",
                BarMark::Done,
                &long,
                "Yarın hava nasıl?",
                "",
                false,
                -1.0,
                false,
            ),
            (
                "failed",
                BarMark::Failed,
                "Anlamadım: «zıvırt gümbür»",
                "zıvırt gümbür",
                "zıvırt gümbür",
                false,
                -1.0,
                true,
            ),
            (
                "refused",
                BarMark::Failed,
                "Kübra yalnız sesle çalışır; adını söyle, sonra isteğini.",
                "",
                "Kübra bilgisayarı kapat",
                false,
                -1.0,
                true,
            ),
            (
                "long-field",
                BarMark::Idle,
                "",
                "",
                "tarayıcıda açık olan sekmelerden haber sitelerini kapat ve geri kalanları ada göre sırala",
                true,
                -1.0,
                true,
            ),
        ];
        for (name, mark, line, said, text, on, share, focused) in shots {
            for (tag, dark) in [("light", false), ("dark", true)] {
                window.global::<Theme>().set_dark(dark);
                window.set_mark(mark);
                window.set_line(line.into());
                window.set_said(said.into());
                window.set_screen(on);
                window.set_share(share);
                window.set_focused(focused);
                window.set_busy(matches!(
                    mark,
                    BarMark::Listening | BarMark::Working | BarMark::Asking
                ));
                window.invoke_write(text.into());
                for scale in [1.0, 2.0] {
                    let (w, h) = (
                        (WIDTH * scale) as u32,
                        (window.get_wanted() * scale).round() as u32,
                    );
                    screen.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                        scale_factor: scale,
                    });
                    screen.set_size(PhysicalSize::new(w, h));
                    screen.request_redraw();
                    let mut px = vec![Rgb8Pixel::default(); (w * h) as usize];
                    screen.draw_if_needed(|r| {
                        r.render(&mut px, w as usize);
                    });
                    let bytes = px.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
                    let image: image::RgbImage = image::ImageBuffer::from_raw(w, h, bytes).unwrap();
                    image
                        .save(out.join(format!("{name}-{scale}x-{tag}.png")))
                        .unwrap();
                }
            }
        }
        close();
    }
}
