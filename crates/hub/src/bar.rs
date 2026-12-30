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
//!
//! In a dictation the field holds what [`crate::dictation`] is to write into the remembered window,
//! and Enter alone has it written: nothing in it is a command, and nothing of it is kept.
//!
//! In the chat the field writes to [`crate::chat`]: nothing in it is a command either, and the bar
//! neither steps aside for it nor closes by itself. It always opens for commands.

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
    Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    },
    System::SystemInformation::GetTickCount,
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
        WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos},
    },
};

use crate::{chat, dictation, island, screen, voice};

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
const NO_WINDOW: &str = "Yazacak bir pencere yok; önce yazacağın yere tıkla.";
const ENTER_HELD: &str = "Enter basılı kaldı; bırakıp yeniden dene.";
const KUBRA_HEARD: &str = "Kübra'nın adı geçince dinlemeyi bıraktım; buraya kadarki yazın duruyor.";
const KUBRA_WRITTEN: &str = "Kübra'nın adı geçen bir yazıyı yazmam; adını çıkarıp yeniden dene.";
/// Enter so soon after a refusal in a dictation was not meant as an answer to it.
const READ: Duration = Duration::from_millis(600);
/// Enter is up for good after this long; until then a second press lands in the bar, which ignores
/// it, and not in the window.
const UP: Duration = Duration::from_millis(300);
/// How many looks an Enter still down is waited for: two seconds.
const HELD_TRIES: u32 = 100;
/// The longest part of a window's title that is shown.
const MAX_TITLE: usize = 40;
const SCREEN_BUSY: &str = "Ekranda bir iş sürüyor; bitince yeniden dene.";
const APPROVE_FIRST: &str = "Önce ekrandaki onayı yanıtla.";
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

/// The window a dictation is for; with the process, as Windows gives a handle out again.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    window: isize,
    pid: u32,
}

impl Place {
    fn of(window: isize) -> Self {
        Self {
            window,
            pid: desk::owner(window),
        }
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
    /// The number of the last sentence, and whether that one still waits for `front`.
    turn: u64,
    pending: bool,
    /// Its own sentence is under way and nothing came of it yet.
    waits: bool,
    /// That sentence was meant for the screen, by the chip or Ctrl+Enter.
    screen: bool,
    /// That sentence started a screen task.
    task: bool,
    focused: bool,
    hovered: bool,
    /// The bar itself takes the keyboard now, so `front` is known.
    activating: bool,
    /// When Enter was pressed, and Windows' tick count then.
    sent: Option<(Instant, u32)>,
    /// The field holds a dictation for this window.
    dictation: Option<Place>,
    /// The field writes to the chat.
    chat: bool,
    /// When a dictation was last refused, or Enter came too soon after that.
    refused: Option<Instant>,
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
    /// What Nyx still lacks to work, shown in the empty bar until it was open once with it.
    lacks: String,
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

/// Whether another program holds the hotkey.
pub fn hotkey_taken() -> bool {
    with(|b| b.taken)
}

/// What the empty bar says instead of its examples; an empty text takes it back.
pub fn lacks(what: String) {
    with(|b| b.lacks = what);
    push();
}

/// What the settings page should say about the bar, empty when all is well.
pub fn note() -> String {
    if hotkey_taken() {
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
    open(desk::front());
}

/// The tray's "Nyx'e yaz": its menu is in front by now, so the window behind it is meant.
pub fn from_tray() {
    open(desk::behind());
}

/// Whether the bar is up and not stepped aside: the user may be typing into it. An open chat stays
/// for as long as the user likes, so only one with the keyboard counts.
pub fn in_use() -> bool {
    with(|b| b.window.is_some() && !b.aside && (!b.chat || b.focused))
}

fn open(front: isize) {
    // The user's own key comes before a coding agent's sheet.
    crate::agents::yield_sheet();
    // The sheet has the keys, and Kübra's code is never typed.
    if voice::approving() || voice::typable("").is_err() {
        return;
    }
    if desk::bar() != Some(front) {
        with(|b| b.front = front);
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
        // Windows gives a new window the keyboard.
        b.activating = true;
        if !b.nyx {
            clear(b);
        }
    });
    voice::warm();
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
    let bar = desk::bar();
    // Already in front, no focus event comes that would take the mark back.
    if bar != Some(desk::front()) {
        with(|b| b.activating = true);
        if let Some(bar) = bar {
            desk::raise(bar);
        }
        let there = bar == Some(desk::front());
        with(|b| b.activating &= there);
    }
    window.invoke_start();
}

fn bind(window: &BarWindow) {
    window
        .global::<Theme>()
        .set_calm(!nyx_light::win::animations_enabled());
    window.on_submit(|text, screen| submit(&text, screen));
    window.on_stop(stop);
    window.on_talk(talk);
    chat::bind(window);
    window.on_mic(mic);
    window.on_dictate(|on| {
        if !on {
            drop_dictation();
        } else if let Err(why) = dictate() {
            refused(why);
        }
    });
    window.on_dismiss(|| nyx_clip::later(leave));
    window.on_recall(|by| {
        let Some(window) = self::window() else { return };
        // A sentence for Nyx has no place in a text for elsewhere, nor the other way round.
        if with(|b| b.dictation.is_some() || b.chat) {
            return;
        }
        if let Some(text) = with(|b| b.recent.step(by, &window.get_typed())) {
            window.invoke_write(text.into());
        }
    });
    window.on_cut(|text| {
        let most = match with(|b| (b.chat, b.dictation)) {
            (true, _) => chat::MAX_TEXT,
            (_, Some(_)) => dictation::MAX_TEXT,
            (_, None) => voice::MAX_TYPED,
        };
        text.chars().take(most).collect::<String>().into()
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
        !std::mem::take(&mut b.activating) && on
    });
    if clicked {
        let front = desk::behind();
        with(|b| b.front = front);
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
    // `waits`: the microphone button gave the keyboard back, and the engine may take a while to begin.
    let idle = with(|b| {
        !b.focused && !b.aside && !b.nyx && !b.waits && !b.chat && b.mark != BarMark::Failed
    });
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
        if focused {
            give_back();
        }
        close();
    }
}

/// Frees the window, at the end or when it is done with.
pub fn close() {
    LEAVE.with(Timer::stop);
    if with(|b| std::mem::take(&mut b.chat)) {
        chat::leave();
    }
    let (window, dictated) = with(|b| {
        let dictated = b.dictation.take().is_some();
        b.pending = false;
        b.activating = false;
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
        (b.window.take(), dictated)
    });
    if dictated {
        desk::stop_writing();
        voice::leave_dictation();
    }
    if let Some(window) = window {
        with(|b| b.lacks.clear());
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
    if with(|b| b.chat) {
        return write_to_chat(text);
    }
    if with(|b| b.dictation.is_some()) {
        return write_out(text);
    }
    // One at a time: the one on its way would be lost, or the same one run twice.
    if !text.chars().any(char::is_alphanumeric) || with(|b| b.pending) {
        return;
    }
    let text = match voice::typable(text) {
        Ok(text) => text.to_owned(),
        Err(why) => return refused(why),
    };
    if dictation::wanted(&text) {
        if let Some(window) = window() {
            window.invoke_write("".into());
        }
        if let Err(why) = dictate() {
            refused(why);
        }
        return;
    }
    let now = moment();
    // An answer means nothing on its own, and a password is not kept.
    let answers = voice::asks() || voice::welcome::active();
    let kept = !answers && !nyx_memory::looks_secret(&text);
    let turn = with(|b| {
        // What the last one came to says nothing about this one.
        clear(b);
        b.turn += 1;
        b.pending = true;
        b.screen = false;
        if kept {
            b.recent.add(&text);
        }
        b.recent.back = 0;
        b.sentence.clone_from(&text);
        b.sent = Some(now);
        b.waits = true;
        b.turn
    });
    if let Some(window) = window() {
        window.invoke_write(text.as_str().into());
    }
    push();
    LEAVE.with(Timer::stop);
    give_back();
    step_aside();
    hand_over(turn, text, screen, TRIES);
}

/// Now, and Windows' tick count.
fn moment() -> (Instant, u32) {
    // SAFETY: plain query.
    (Instant::now(), unsafe { GetTickCount() })
}

/// Why a sentence did not go out; it stays in the field, unless it may be Kübra's code.
fn refused(why: &str) {
    // Nor does a pasted key stay in sight.
    if (voice::typable("").is_err() || why == voice::TYPED_KEY)
        && let Some(window) = window()
    {
        window.invoke_write("".into());
    }
    with(|b| {
        b.refused = b.dictation.map(|_| Instant::now());
        b.waits = false;
        b.mark = BarMark::Failed;
        why.clone_into(&mut b.line);
        b.said.clear();
    });
    retry_on_screen();
    reveal();
}

/// Puts the chip on again for a sentence that failed on the screen, so Enter alone tries it again.
fn retry_on_screen() {
    if with(|b| std::mem::take(&mut b.screen))
        && let Some(window) = window()
    {
        window.set_screen(true);
    }
}

/// Sends the sentence out once the remembered window is in front again.
fn hand_over(turn: u64, text: String, screen: bool, tries: u32) {
    // Closed meanwhile.
    if with(|b| !b.pending || b.turn != turn) {
        return;
    }
    let (front, now) = (with(|b| b.front), desk::front());
    let there = desk::bar() != Some(now) && (now == front || !desk::exists(front));
    if !there && tries > 0 {
        return Timer::single_shot(POLL, move || hand_over(turn, text, screen, tries - 1));
    }
    // The answer to a question goes to it, not to the screen agent.
    let screen = screen && !voice::asks();
    with(|b| {
        b.pending = false;
        b.screen = screen;
    });
    // The next one is for the screen only if this one fails or it is asked for again.
    if let Some(window) = window() {
        window.set_screen(false);
    }
    let looks = screen
        || screen::question(&text)
        || screen::goal(&text).is_some()
        || dictation::wants_again(&text)
        || crate::english::pastes_again(&text);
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
    if with(|b| b.pending) {
        return;
    }
    // The bar keeps the keyboard then, as what is heard is corrected in it.
    if with(|b| b.dictation.is_some()) {
        if !voice::leave_dictation()
            && let Err(why) = blocked().map_or_else(voice::dictate, Err)
        {
            refused(why);
        }
        return;
    }
    // No microphone, no reason to lose the question: it can still be answered here.
    if voice::asks()
        && let Some(why) = voice::deaf()
    {
        with(|b| {
            if !b.line.ends_with(why) {
                b.line = format!("{}\n{why}", b.line);
            }
        });
        return push();
    }
    with(|b| {
        b.sentence.clear();
        b.screen = false;
        b.sent = None;
        b.waits = true;
    });
    give_back();
    voice::mic_or_answer();
}

fn stop() {
    if with(|b| b.chat) {
        if !chat::picked_enough() {
            chat::stop();
        }
        return;
    }
    if screen::running() {
        screen::stop();
    } else {
        voice::quiet();
    }
}

// --- The chat -------------------------------------------------------------------------------

/// Turns the field over to the chat, or back to commands.
fn talk(on: bool) {
    // The sentence on its way still needs the bar as it is.
    if with(|b| b.pending || b.chat == on) {
        return;
    }
    if on {
        drop_dictation();
        LEAVE.with(Timer::stop);
    } else {
        chat::leave();
    }
    with(|b| {
        b.chat = on;
        b.sentence.clear();
        b.screen = false;
        if !b.nyx {
            clear(b);
        }
    });
    if let Some(window) = window() {
        window.set_screen(false);
        window.invoke_write("".into());
    }
    push();
    if on {
        chat::push();
        if let Some(window) = window() {
            window.invoke_chat_end();
        }
    }
    place();
}

fn write_to_chat(text: &str) {
    let sent = chat::send(text);
    let Some(window) = window() else { return };
    if !matches!(sent, Err(chat::Refused { wipe: false })) {
        window.invoke_write("".into());
    }
    if sent.is_ok() {
        window.invoke_chat_end();
    }
}

/// The window, while it shows the chat.
pub fn chat_window() -> Option<BarWindow> {
    window().filter(|_| with(|b| b.chat))
}

/// A message that came to nothing is back in the field, unless the user went on writing.
pub fn chat_back(text: &str) {
    if let Some(window) = chat_window().filter(|w| w.get_typed().is_empty()) {
        window.invoke_write(text.into());
    }
}

// --- Dictation -----------------------------------------------------------------------------

/// What has to end before anything is dictated or written.
fn blocked() -> Option<&'static str> {
    if voice::approving() {
        Some(APPROVE_FIRST)
    } else {
        screen::running().then_some(SCREEN_BUSY)
    }
}

/// "Yazıya dök", said: opens the bar over the window in front and listens for it.
pub fn dictation() -> Result<(), &'static str> {
    if let Some(why) = blocked() {
        return Err(why);
    }
    open(desk::front());
    let Some(window) = window() else {
        return Err("Komut çubuğu açılamadı.");
    };
    if with(|b| b.dictation.is_none()) {
        window.invoke_write("".into());
    }
    dictate()
}

/// Turns the field over to a dictation for the remembered window, and listens.
fn dictate() -> Result<(), &'static str> {
    if with(|b| b.pending) {
        return Ok(());
    }
    if let Some(why) = blocked() {
        return Err(why);
    }
    let front = with(|b| b.front);
    if !desk::exists(front) || front == desk::shell() {
        return Err(NO_WINDOW);
    }
    talk(false);
    with(|b| {
        clear(b);
        b.sentence.clear();
        b.waits = false;
        b.recent.back = 0;
        b.recent.draft.clear();
        b.dictation = Some(Place::of(front));
        b.refused = None;
    });
    LEAVE.with(Timer::stop);
    if let Some(window) = window() {
        window.set_screen(false);
    }
    let hears = voice::dictate();
    if hears.is_err() {
        with(|b| b.dictation = None);
    }
    push();
    hears
}

/// Ends a dictation with nothing written, and forgets what it held.
fn drop_dictation() {
    if with(|b| b.dictation.take()).is_none() {
        return;
    }
    desk::stop_writing();
    with(|b| {
        b.pending = false;
        clear(b);
    });
    if let Some(window) = window() {
        window.invoke_write("".into());
    }
    voice::leave_dictation();
    push();
}

/// What was heard for the dictation goes after what the field holds. Whether more is welcome.
pub fn dictated(text: &str) -> bool {
    let Some(window) = window().filter(|_| with(|b| b.dictation.is_some() && !b.pending)) else {
        return false;
    };
    if let Some(why) = voice::hers(text) {
        // While she waits for her code the field is emptied, so nothing is said to stay.
        refused(if voice::typable("").is_err() {
            why
        } else {
            KUBRA_HEARD
        });
        return false;
    }
    // Noise.
    if !text.chars().any(char::is_alphanumeric) {
        return true;
    }
    let old = window.get_typed();
    let (all, fits) = dictation::joined(&old, &dictation::corrected(text));
    let at = window.get_cursor();
    if usize::try_from(at).is_ok_and(|at| at < old.len()) {
        // The user is correcting something further ahead.
        window.invoke_put(all.into(), at);
    } else {
        window.invoke_write(all.into());
    }
    if !fits {
        refused("Yer kalmadı; bir seferde en çok 1000 karakter yazarım.");
    }
    fits
}

/// Enter in a dictation: the remembered window comes forward and gets the text.
fn write_out(text: &str) {
    let text = dictation::plain(text);
    let Some(place) = with(|b| b.dictation.filter(|_| !b.pending)) else {
        return;
    };
    if text.is_empty() {
        return;
    }
    let now = Instant::now();
    let unread = with(|b| {
        let unread = b.refused.is_some_and(|at| now.duration_since(at) < READ);
        if unread {
            b.refused = Some(now);
        }
        unread
    });
    if unread {
        return;
    }
    if let Some(why) = blocked() {
        return refused(why);
    }
    if let Some(why) = voice::hers(&text) {
        return refused(if voice::typable("").is_err() {
            why
        } else {
            KUBRA_WRITTEN
        });
    }
    let turn = with(|b| {
        b.turn += 1;
        b.pending = true;
        b.turn
    });
    voice::leave_dictation();
    dictation::remember(&text);
    let now = Place::of(with(|b| b.front));
    if now != place {
        with(|b| b.pending = false);
        if !desk::exists(now.window) || now.window == desk::shell() {
            return refused(NO_WINDOW);
        }
        with(|b| b.dictation = Some(now));
        return refused(&other_window(&desk::title(now.window)));
    }
    if let Some(window) = window() {
        window.invoke_write(text.as_str().into());
    }
    with(clear);
    push();
    let_go(turn, place, text, HELD_TRIES, None);
}

/// Asks whether the window `title` names is meant, after the user went there from another one.
fn other_window(title: &str) -> String {
    let title = dictation::plain(title);
    let mut short: String = title.chars().take(MAX_TITLE).collect();
    if short.len() < title.len() {
        short.push('…');
    }
    format!("Arada \"{short}\" penceresine geçtin; oraya yazılsın istiyorsan yeniden Enter'a bas.")
}

/// Brings the window forward once Enter is up, seen so `since`: held or pressed twice, it would go
/// there and send what the user has in it.
fn let_go(turn: u64, place: Place, text: String, tries: u32, since: Option<Instant>) {
    if with(|b| !b.pending || b.turn != turn) {
        return;
    }
    // The window must not take the keyboard from an approval.
    if let Some(why) = blocked() {
        return written(dictation::Written::failed(why));
    }
    let (tries, since) = if desk::enter_held() {
        if tries == 0 {
            return written(dictation::Written::failed(ENTER_HELD));
        }
        (tries - 1, None)
    } else {
        (tries, since.or_else(|| Some(Instant::now())))
    };
    if since.is_none_or(|at| at.elapsed() < UP) {
        return Timer::single_shot(POLL, move || let_go(turn, place, text, tries, since));
    }
    with(|b| b.sent = Some(moment()));
    desk::raise(place.window);
    step_aside();
    write_there(turn, place, text, TRIES);
}

/// Has the text written once its window is in front.
fn write_there(turn: u64, place: Place, text: String, tries: u32) {
    // Closed or dropped meanwhile.
    if with(|b| !b.pending || b.turn != turn) {
        return;
    }
    // One may have begun since Enter.
    if let Some(why) = blocked() {
        return written(dictation::Written::failed(why));
    }
    if desk::front() != place.window {
        if tries > 0 {
            return Timer::single_shot(POLL, move || write_there(turn, place, text, tries - 1));
        }
        return written(dictation::Written::failed(NOT_IN_FRONT));
    }
    if let Err(why) = desk::write(place.window, place.pid, &text) {
        written(dictation::Written::failed(&why));
    }
}

/// How the writing went; what was not written is back in the field.
pub fn written(how: dictation::Written) {
    let Some(window) = window().filter(|_| with(|b| b.dictation.is_some() && b.pending)) else {
        return;
    };
    with(|b| b.pending = false);
    let Some(why) = how.why else {
        window.invoke_write("".into());
        with(|b| {
            b.dictation = None;
            b.mark = BarMark::Done;
            "Yazıldı.".clone_into(&mut b.line);
        });
        reveal();
        return linger(LINGER);
    };
    if how.chars == 0 {
        refused(&why);
    } else {
        let left: String = window.get_typed().chars().skip(how.chars).collect();
        window.invoke_write(left.into());
        refused(&format!("{why} Kalanı burada."));
    }
    // An approval has the keyboard, and the screen agent needs its window in front.
    if blocked().is_none() && undisturbed() {
        activate();
    }
}

// --- What the island is told ----------------------------------------------------------------

/// As [`island::voice`]; an answer stays after the island's went.
pub fn voice(state: NyxState, line: &str) {
    let mark = match state {
        // To a typed sentence she asks idle, as no microphone is open.
        NyxState::Idle | NyxState::Listening
            if !line.is_empty() && voice::asks() && !voice::hears() =>
        {
            BarMark::Asking
        }
        NyxState::Idle | NyxState::Sleeping => BarMark::Idle,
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
        !told && !b.pending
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
    let comes = told && !running && with(|b| !b.sheet && !b.pending && b.waits);
    if comes {
        with(|b| {
            b.waits = false;
            b.task = false;
        });
        if mark == BarMark::Failed {
            retry_on_screen();
        }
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
        let gone = !b.nyx && !b.pending && b.mark == BarMark::Idle;
        b.waits &= !gone;
        gone
    });
    if !gone {
        return;
    }
    // A sentence that did run ("iptal et") is not words left there.
    let typed = window.get_typed();
    let left = !typed.is_empty() && with(|b| b.sentence != typed.as_str());
    if with(|b| b.focused && !b.aside || b.chat) || left {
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
            // A result of something else must not take a dictation along.
            if read && with(|b| b.dictation.is_none() && !b.chat) {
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
        step_aside();
    }
    // The bar is out of sight, so nobody would see that it still hears.
    if progress.is_some() && with(|b| b.dictation.is_some()) {
        voice::leave_dictation();
    }
}

/// An approval sheet is up and has taken the keys.
pub fn asked() {
    if window().is_none() || with(|b| b.aside) {
        return;
    }
    step_aside();
    with(|b| b.sheet = b.aside);
    if with(|b| b.dictation.is_some()) {
        voice::leave_dictation();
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
    let (mark, line, said, share, lacks) = with(|b| {
        (
            b.mark,
            b.line.clone(),
            b.said.clone(),
            b.share.unwrap_or(-1.0),
            b.lacks.clone(),
        )
    });
    window.set_mark(mark);
    window.set_said(said.into());
    window.set_line(line.into());
    window.set_share(share);
    window.set_lacks(lacks.into());
    window.set_busy(busy());
    window.set_dictating(with(|b| b.dictation.is_some()));
    window.set_chat(with(|b| b.chat));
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

/// Whether the bar is open; one that stepped aside comes back, for a line that must be read there.
pub fn shows() -> bool {
    let open = window().is_some();
    if open && with(|b| b.aside) {
        reveal();
    }
    open
}

/// Moves the bar off the screen, unless it would take the keyboard along.
fn step_aside() {
    if desk::bar() == Some(desk::front()) && !give_back() {
        return;
    }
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

/// Puts the remembered window in front again, or the next one, or else the desktop. The one that
/// takes the place of a window that is gone is remembered instead; one that only refuses is not
/// replaced, as a goal was meant for it. Whether the bar is without the keyboard then.
fn give_back() -> bool {
    let bar = desk::bar();
    let front = with(|b| b.front);
    for window in [front, desk::behind(), desk::shell()] {
        if desk::exists(window) {
            desk::raise(window);
            if bar != Some(desk::front()) {
                if !desk::exists(front) {
                    with(|b| b.front = window);
                }
                return true;
            }
        }
    }
    bar != Some(desk::front())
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

/// The window the user means by "bu pencere": the one in front, or the one behind Nyx's own.
pub fn target() -> isize {
    let front = desk::front();
    if desk::owner(front) == std::process::id() {
        desk::behind()
    } else {
        front
    }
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
    let monitor: HMONITOR = if desk::exists(front) {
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

/// The windows of the desktop. Tests have their own, as they must not touch the user's.
#[cfg(not(all(test, feature = "fake-light")))]
mod desk {
    use windows::Win32::{
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_RETURN},
        UI::WindowsAndMessaging::{
            GW_HWNDNEXT, GWL_EXSTYLE, GetForegroundWindow, GetShellWindow, GetTopWindow, GetWindow,
            GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
            IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST,
        },
    };

    use super::*;

    pub use crate::dictation::{stop as stop_writing, write};

    pub fn enter_held() -> bool {
        // SAFETY: plain query; the high bit is set while the key is down.
        unsafe { GetAsyncKeyState(i32::from(VK_RETURN.0)) < 0 }
    }

    /// What `window` calls itself; from another program, so only to be shown.
    pub fn title(window: isize) -> String {
        let mut title = [0; 256];
        // SAFETY: the buffer's length goes with it; a stale handle gives 0.
        let len = unsafe { GetWindowTextW(HWND(window as *mut _), &mut title) };
        String::from_utf16_lossy(&title[..usize::try_from(len).unwrap_or(0)])
    }

    /// The process of `window`, 0 for one that is gone.
    pub fn owner(window: isize) -> u32 {
        let mut pid = 0;
        // SAFETY: a stale handle only leaves the 0.
        unsafe { GetWindowThreadProcessId(HWND(window as *mut _), Some(&mut pid)) };
        pid
    }

    pub fn bar() -> Option<isize> {
        hwnd().map(|bar| bar.0 as isize)
    }

    pub fn front() -> isize {
        // SAFETY: plain query.
        unsafe { GetForegroundWindow() }.0 as isize
    }

    /// Windows may refuse; [`front`] tells.
    pub fn raise(window: isize) {
        // SAFETY: a stale handle only makes the call fail.
        let _ = unsafe { SetForegroundWindow(HWND(window as *mut _)) };
    }

    /// The desktop itself.
    pub fn shell() -> isize {
        // SAFETY: plain query.
        unsafe { GetShellWindow() }.0 as isize
    }

    pub fn exists(window: isize) -> bool {
        // SAFETY: plain query on whatever the handle is by now.
        window != 0 && unsafe { IsWindow(Some(HWND(window as *mut _))) }.as_bool()
    }

    /// The topmost ordinary window of another program: what the user had in front before Nyx.
    pub fn behind() -> isize {
        /// More windows than anybody has; the order may change while it is walked.
        const MOST: usize = 2000;
        // SAFETY: plain queries; a window that is gone by then only yields false.
        unsafe {
            let mut next = GetTopWindow(None);
            for _ in 0..MOST {
                let Ok(hwnd) = next else { break };
                if ordinary(hwnd) {
                    return hwnd.0 as isize;
                }
                next = GetWindow(hwnd, GW_HWNDNEXT);
            }
        }
        0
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
}

#[cfg(all(test, feature = "fake-light"))]
use tests::desk;

#[cfg(all(test, feature = "fake-light"))]
mod tests {
    use std::{cell::Cell, path::PathBuf, rc::Rc};

    use slint::{
        Model, PhysicalSize, PlatformError, Rgb8Pixel, SharedString,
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

    /// A desktop of numbers: the bar is 1, the shell 2, and those in `REFUSE` come not forward.
    pub mod desk {
        use super::*;

        pub const BAR: isize = 1;
        pub const SHELL: isize = 2;
        thread_local! {
            pub static FRONT: Cell<isize> = const { Cell::new(0) };
            pub static BEHIND: Cell<isize> = const { Cell::new(0) };
            pub static REFUSE: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
            pub static GONE: Cell<isize> = const { Cell::new(0) };
            pub static ENTER: Cell<bool> = const { Cell::new(false) };
            /// What was handed on to be written, and into which window.
            pub static WRITTEN: RefCell<Vec<(isize, String)>> = const { RefCell::new(Vec::new()) };
        }

        pub fn owner(window: isize) -> u32 {
            window as u32 + 100
        }

        pub fn write(window: isize, pid: u32, text: &str) -> Result<(), String> {
            assert_eq!(pid, owner(window));
            WRITTEN.with_borrow_mut(|w| w.push((window, text.to_owned())));
            Ok(())
        }

        pub fn stop_writing() {}

        pub fn enter_held() -> bool {
            ENTER.get()
        }

        pub fn title(window: isize) -> String {
            format!("Pencere {window}")
        }

        pub fn bar() -> Option<isize> {
            window().map(|_| BAR)
        }

        pub fn front() -> isize {
            FRONT.get()
        }

        pub fn raise(window: isize) {
            if !REFUSE.with_borrow(|r| r.contains(&window)) {
                FRONT.set(window);
            }
        }

        pub fn shell() -> isize {
            SHELL
        }

        pub fn exists(window: isize) -> bool {
            window != 0 && window != GONE.get()
        }

        pub fn behind() -> isize {
            BEHIND.get()
        }
    }

    const APP: isize = 5;
    const OTHER: isize = 6;

    /// The bar on a window without a screen, opened over no window.
    fn opened() -> (Rc<MinimalSoftwareWindow>, BarWindow) {
        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();
        // Not the language of the Windows it runs on.
        crate::language::apply(nyx_lang::Language::Turkish);
        voice::show(NyxState::Idle, "", false);
        open(0);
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
    fn what_nyx_lacks_is_told_until_the_bar_was_open_with_it() {
        lacks("Eksik var: Dinleme.".into());
        let (_, window) = opened();
        assert_eq!(window.get_lacks(), "Eksik var: Dinleme.");
        window.invoke_submit("Hangi sürümsün?".into(), false);
        assert_eq!(window.get_mark(), BarMark::Done);
        let version = format!("Sürümüm {}.", crate::check::VERSION);
        assert_eq!(window.get_line(), version);
        close();
        open(0);
        assert_eq!(super::window().unwrap().get_lacks(), "");
        close();
    }

    #[test]
    fn a_click_into_the_bar_after_a_refused_focus_remembers_the_window_clicked_from() {
        let (_, _window) = opened();
        // The hotkey over another window, but Windows gives the bar no focus.
        focus(false);
        desk::FRONT.set(APP);
        desk::REFUSE.set(vec![desk::BAR]);
        toggle();
        assert_eq!(with(|b| b.front), APP);
        desk::REFUSE.take();
        desk::BEHIND.set(OTHER);
        desk::FRONT.set(desk::BAR);
        focus(true);
        assert_eq!(with(|b| b.front), OTHER);
        // In front already, so no focus event follows; the click after the next blur counts.
        activate();
        focus(false);
        desk::BEHIND.set(APP);
        focus(true);
        assert_eq!(with(|b| b.front), APP);
        close();
    }

    #[test]
    fn a_sentence_that_ends_in_silence_takes_the_last_answer_and_the_bar_along() {
        let (_, window) = opened();
        window.invoke_submit("saat kaç".into(), false);
        assert_eq!(window.get_mark(), BarMark::Done);
        focus(false);
        window.invoke_submit("iptal et".into(), false);
        assert_eq!(window.get_mark(), BarMark::Idle);
        assert_eq!((window.get_line(), window.get_said()), Default::default());
        later();
        assert!(self::window().is_none(), "not left off the screen");
        assert!(!with(|b| b.aside || b.waits || b.pending));
    }

    #[test]
    fn the_bar_never_hides_with_the_keyboard() {
        let (_, window) = opened();
        // Nothing behind, then a window that closed: the desktop gets it.
        for front in [0, APP] {
            desk::GONE.set(APP);
            with(|b| b.front = front);
            desk::FRONT.set(desk::BAR);
            step_aside();
            assert!(with(|b| b.aside));
            assert_eq!(desk::FRONT.get(), desk::SHELL);
            reveal();
        }
        // With another window open that one gets it, and a goal runs there.
        desk::BEHIND.set(OTHER);
        with(|b| b.front = APP);
        desk::FRONT.set(desk::BAR);
        step_aside();
        assert_eq!((desk::FRONT.get(), with(|b| b.front)), (OTHER, OTHER));
        reveal();
        // One that is there but refuses stays the one that is meant.
        desk::GONE.set(0);
        desk::REFUSE.set(vec![APP]);
        with(|b| b.front = APP);
        desk::FRONT.set(desk::BAR);
        step_aside();
        assert_eq!((desk::FRONT.get(), with(|b| b.front)), (OTHER, APP));
        reveal();
        desk::BEHIND.set(0);
        // Nobody takes it: the bar stays, and only a sentence about the screen is held back.
        desk::GONE.set(0);
        desk::REFUSE.set(vec![APP, desk::SHELL]);
        desk::FRONT.set(desk::BAR);
        step_aside();
        assert!(!with(|b| b.aside));
        asked();
        assert!(!with(|b| b.aside || b.sheet));
        with(|b| b.pending = true);
        let turn = with(|b| b.turn);
        hand_over(turn, "ekranda ne var".into(), false, 0);
        assert_eq!(window.get_line(), NOT_IN_FRONT);
        with(|b| b.pending = true);
        hand_over(turn, "saat kaç".into(), false, 0);
        assert_eq!(window.get_mark(), BarMark::Done);
        voice::show(NyxState::Idle, "", false);
        close();
    }

    #[test]
    fn a_sentence_runs_once_and_none_is_lost_while_the_window_comes_forward() {
        let (_, window) = opened();
        commands_log::recorded();
        with(|b| b.front = APP);
        desk::REFUSE.set(vec![APP]);
        window.set_screen(true);
        window.invoke_submit("saat kaç".into(), false);
        window.invoke_submit("saat kaç".into(), false);
        window.invoke_submit("sesi kıs".into(), false);
        // An older answer's end must not take the new sentence away.
        voice::show(NyxState::Idle, "", false);
        later();
        assert!(with(|b| b.pending && b.sentence == "saat kaç"));
        assert!(window.get_screen(), "not accepted yet");
        voice::tests::shown();
        desk::REFUSE.take();
        desk::FRONT.set(APP);
        for _ in 0..3 {
            std::thread::sleep(POLL);
            later();
        }
        assert_eq!(window.get_mark(), BarMark::Done);
        assert_eq!(voice::tests::shown().len(), 1, "run once");
        assert!(!window.get_screen(), "off again once it was accepted");
        voice::show(NyxState::Idle, "", false);
        close();
    }

    #[test]
    fn a_sentence_that_fails_on_the_screen_keeps_the_chip_for_the_retry() {
        let (_, window) = opened();
        // The window does not come forward.
        with(|b| b.front = APP);
        desk::REFUSE.set(vec![APP]);
        window.invoke_submit("Not Defteri'ni aç".into(), true);
        let turn = with(|b| b.turn);
        hand_over(turn, "Not Defteri'ni aç".into(), true, 0);
        assert_eq!(window.get_line(), NOT_IN_FRONT);
        assert!(window.get_screen());
        // It does, but the task fails: without the island nothing could be approved.
        desk::REFUSE.take();
        window.set_screen(false);
        window.invoke_submit("Not Defteri'ni aç".into(), true);
        assert_eq!(window.get_mark(), BarMark::Failed);
        assert!(window.get_screen());
        assert_eq!(window.get_advice(), "Düzeltip Enter'a bas.");
        // One that was not for the screen leaves it off.
        window.set_screen(false);
        window.invoke_submit("zıvırt gümbür".into(), false);
        assert_eq!(window.get_mark(), BarMark::Failed);
        assert!(!window.get_screen());
        assert!(window.get_advice().contains("Ctrl+Enter"));
        voice::show(NyxState::Idle, "", false);
        close();
    }

    #[test]
    fn ctrl_enter_answers_an_open_question() {
        let (_, window) = opened();
        voice::tests::question("Hangisi?");
        window.invoke_submit("iptal".into(), true);
        assert!(!voice::asks(), "it got the answer");
        assert!(!screen::running());
        assert!(!window.get_screen());
        assert_ne!(window.get_line(), "Onay için dinamik adayı aç.");
        close();
    }

    #[test]
    fn a_question_outlives_a_microphone_that_is_off() {
        let (_, window) = opened();
        voice::tests::question("Hangisi?");
        assert_eq!(window.get_mark(), BarMark::Asking);
        window.invoke_mic();
        window.invoke_mic();
        assert!(voice::asks(), "still open");
        assert_eq!(window.get_mark(), BarMark::Asking);
        let line = window.get_line();
        assert_eq!(line.lines().count(), 2, "{line}");
        assert!(line.starts_with("Hangisi?"));
        window.invoke_submit("iptal".into(), false);
        assert!(!voice::asks());
        close();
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
        open(0);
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
        // Tab goes round all controls and comes back to the field.
        press(&screen, Key::Tab);
        assert!(!window.get_screen());
        press(&screen, Key::UpArrow);
        assert_eq!(window.get_typed(), "", "the field has not the keys");
        window.invoke_start();
        window.set_line("satır\n".repeat(40).into());
        press(&screen, Key::PageUp);
        assert_eq!(window.get_scrolled(), 0.0);
        press(&screen, Key::PageDown);
        let page = window.get_scrolled();
        assert!(page > 0.0);
        for _ in 0..20 {
            press(&screen, Key::PageDown);
        }
        let end = window.get_scrolled();
        assert!(end > page);
        press(&screen, Key::PageDown);
        assert_eq!(window.get_scrolled(), end);
        window.set_line("".into());
        // Ctrl+Enter is for the screen: without the island nothing there could be approved.
        window.invoke_write("Not Defteri'ni aç".into());
        let ctrl = SharedString::from(Key::Control);
        screen.dispatch_event(slint::platform::WindowEvent::KeyPressed { text: ctrl.clone() });
        press(&screen, Key::Return);
        screen.dispatch_event(slint::platform::WindowEvent::KeyReleased { text: ctrl });
        let why = crate::island::line_for_test(
            "Tam ekranda ekran ajanı çalışmaz.",
            "Onay için dinamik adayı aç.",
        );
        assert_eq!(window.get_line(), why);
        assert!(window.get_screen(), "on for the retry");
        window.set_screen(false);
        with(|b| b.recent.add("sesi kıs"));
        window.invoke_start();
        window.invoke_write("".into());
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

    /// The bar over `APP` with a dictation that listens.
    fn dictating() -> (Rc<MinimalSoftwareWindow>, BarWindow) {
        let (screen, window) = opened();
        desk::WRITTEN.take();
        voice::tests::HEARS.set(true);
        with(|b| b.front = APP);
        window.invoke_dictate(true);
        assert!(window.get_dictating() && voice::dictating());
        (screen, window)
    }

    /// As if the last refusal was read.
    fn read() {
        with(|b| b.refused = Instant::now().checked_sub(READ));
    }

    /// What is handed on to be written once Enter is up for good.
    fn handed() -> Vec<(isize, String)> {
        let started = Instant::now();
        while desk::WRITTEN.with_borrow(Vec::is_empty) && started.elapsed() < 10 * UP {
            std::thread::sleep(POLL);
            later();
        }
        desk::WRITTEN.take()
    }

    fn wrote(chars: usize, why: Option<&str>) {
        written(dictation::Written {
            chars,
            why: why.map(str::to_owned),
        });
    }

    #[test]
    fn a_dictation_is_written_only_by_enter_and_kept_nowhere() {
        let (screen, window) = dictating();
        commands_log::recorded();
        voice::tests::shown();
        assert!(dictated("Işıkları kapat."));
        assert!(dictated("..."), "noise is left out");
        assert!(dictated("Saat kaç?"));
        assert_eq!(window.get_typed(), "Işıkları kapat. Saat kaç?");
        // Corrected in the middle, the cursor stays there when more is heard.
        window.invoke_put("Işıkları kapat. Saat kaç?".into(), 3);
        assert!(dictated("Tamam."));
        assert_eq!(window.get_typed(), "Işıkları kapat. Saat kaç? Tamam.");
        assert_eq!(window.get_cursor(), 3);
        press(&screen, Key::UpArrow);
        assert_eq!(window.get_typed(), "Işıkları kapat. Saat kaç? Tamam.");
        assert!(desk::WRITTEN.with_borrow(Vec::is_empty));
        press(&screen, Key::Return);
        press(&screen, Key::Return);
        let text = "Işıkları kapat. Saat kaç? Tamam.";
        assert_eq!(handed(), [(APP, text.to_owned())], "once");
        assert!(!voice::dictating(), "it hears nothing more");
        assert!(!dictated("geç kalan"));
        wrote(text.chars().count(), None);
        assert_eq!(window.get_line(), "Yazıldı.");
        assert_eq!(window.get_typed(), "");
        assert!(!window.get_dictating());
        assert!(with(
            |b| b.recent.list.is_empty() && b.recent.draft.is_empty()
        ));
        assert!(commands_log::recorded().is_empty());
        let shown = voice::tests::shown().concat();
        assert!(!shown.contains("Saat"), "{shown}");
        close();
    }

    #[test]
    fn escape_and_closing_write_nothing_and_forget_the_text() {
        let (screen, window) = dictating();
        assert!(dictated("Gizli bir şey."));
        press(&screen, Key::Escape);
        assert!(!window.get_dictating() && !voice::dictating());
        assert_eq!(window.get_typed(), "");
        assert!(self::window().is_some(), "the bar itself stays");
        window.invoke_dictate(true);
        assert!(dictated("Gizli."));
        close();
        assert!(!voice::dictating());
        assert!(desk::WRITTEN.with_borrow(Vec::is_empty));
    }

    #[test]
    fn ctrl_d_and_the_typed_words_begin_a_dictation() {
        let (screen, window) = opened();
        voice::tests::HEARS.set(true);
        with(|b| b.front = APP);
        let ctrl = SharedString::from(Key::Control);
        let key = |text: SharedString| {
            screen.dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
            text
        };
        key(ctrl.clone());
        for on in [true, false] {
            let text = key("d".into());
            screen.dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
            assert_eq!(window.get_dictating(), on);
        }
        screen.dispatch_event(slint::platform::WindowEvent::KeyReleased { text: ctrl });
        window.invoke_submit("Yazıya dök.".into(), false);
        assert!(window.get_dictating() && voice::dictating());
        assert_eq!(window.get_typed(), "");
        assert!(with(|b| b.recent.list.is_empty()));
        close();
    }

    #[test]
    fn the_said_words_open_the_bar_over_the_window_in_front() {
        let (_, _window) = opened();
        close();
        voice::tests::HEARS.set(true);
        commands_log::recorded();
        desk::FRONT.set(APP);
        assert_eq!(voice::typed("Dikte et.", false), Ok(()));
        let window = self::window().unwrap();
        assert!(window.get_dictating() && voice::dictating());
        assert_eq!(with(|b| b.dictation), Some(Place::of(APP)));
        assert!(commands_log::recorded().is_empty());
        close();
        // Neither while the screen agent is at work, which types by itself.
        screen::run_for_test(true);
        assert_eq!(dictation(), Err(SCREEN_BUSY));
        screen::run_for_test(false);
        assert!(self::window().is_none());
    }

    #[test]
    fn a_held_or_double_enter_does_not_agree_to_another_window() {
        let (screen, window) = dictating();
        assert!(dictated("bir iki üç"));
        with(|b| b.front = OTHER);
        let enter = SharedString::from(Key::Return);
        screen.dispatch_event(slint::platform::WindowEvent::KeyPressed {
            text: enter.clone(),
        });
        for _ in 0..3 {
            screen.dispatch_event(slint::platform::WindowEvent::KeyPressRepeated {
                text: enter.clone(),
            });
        }
        screen.dispatch_event(slint::platform::WindowEvent::KeyReleased { text: enter });
        assert!(desk::WRITTEN.with_borrow(Vec::is_empty), "held");
        press(&screen, Key::Return);
        assert!(desk::WRITTEN.with_borrow(Vec::is_empty), "double");
        assert_eq!(window.get_typed(), "bir iki üç");
        read();
        press(&screen, Key::Return);
        assert_eq!(handed().len(), 1, "read, then agreed to");
        close();
    }

    #[test]
    fn the_window_comes_forward_only_once_enter_is_up() {
        let (_, window) = dictating();
        desk::FRONT.set(desk::BAR);
        desk::ENTER.set(true);
        window.invoke_submit("bir".into(), false);
        assert_eq!(desk::FRONT.get(), desk::BAR);
        // Up, but down again soon after: a double press.
        desk::ENTER.set(false);
        std::thread::sleep(POLL);
        later();
        assert_eq!(desk::FRONT.get(), desk::BAR);
        desk::ENTER.set(true);
        std::thread::sleep(UP);
        later();
        assert_eq!(desk::FRONT.get(), desk::BAR);
        desk::ENTER.set(false);
        assert_eq!(handed(), [(APP, "bir".to_owned())]);
        assert_eq!(desk::FRONT.get(), APP);
        wrote(0, Some("Olmadı."));
        // Never let go of.
        read();
        desk::ENTER.set(true);
        window.invoke_submit("bir".into(), false);
        let_go(with(|b| b.turn), Place::of(APP), "bir".into(), 0, None);
        assert_eq!(window.get_line(), ENTER_HELD);
        assert!(desk::WRITTEN.with_borrow(Vec::is_empty));
        close();
    }

    #[test]
    fn a_long_or_tricky_title_is_shown_short_and_plain() {
        let line = other_window(&format!("a\u{202e}b\n{}", "ş".repeat(300)));
        assert!(line.starts_with("Arada \"ab ş"));
        assert!(line.contains("…\"") && line.chars().count() < 140);
    }

    #[test]
    fn a_dictation_gives_way_to_a_screen_task_and_an_approval() {
        let (_, window) = dictating();
        assert!(dictated("bir"));
        asked();
        assert!(!voice::dictating(), "the sheet ends the listening");
        sheet_closed();
        assert_eq!(window.get_typed(), "bir");
        voice::dictate().unwrap();
        screen::run_for_test(true);
        task(Some(0.1));
        assert!(!voice::dictating(), "so does the task");
        open(0);
        with(|b| b.front = APP);
        window.invoke_submit("bir".into(), false);
        assert!(desk::WRITTEN.with_borrow(Vec::is_empty));
        assert_eq!(window.get_typed(), "bir");
        assert_eq!(window.get_line(), SCREEN_BUSY);
        window.invoke_mic();
        assert!(!voice::dictating(), "the microphone stays closed as well");
        // The task ends, and another begins while the text waits for Enter to come up.
        screen::run_for_test(false);
        task(None);
        read();
        desk::FRONT.set(desk::BAR);
        window.invoke_submit("bir".into(), false);
        assert!(with(|b| b.pending));
        screen::run_for_test(true);
        desk::FRONT.set(OTHER);
        std::thread::sleep(POLL);
        later();
        assert!(!with(|b| b.pending));
        assert_eq!(window.get_line(), SCREEN_BUSY);
        assert_eq!(desk::FRONT.get(), OTHER, "the window is not raised");
        assert!(desk::WRITTEN.with_borrow(Vec::is_empty));
        // Or while the text is being written, which then fails.
        screen::run_for_test(false);
        read();
        desk::FRONT.set(desk::BAR);
        window.invoke_submit("bir".into(), false);
        assert_eq!(handed().len(), 1);
        screen::run_for_test(true);
        desk::FRONT.set(OTHER);
        wrote(0, Some("Olmadı."));
        assert_eq!(window.get_typed(), "bir");
        assert_eq!(desk::FRONT.get(), OTHER, "the bar takes no keyboard");
        screen::run_for_test(false);
        voice::show(NyxState::Idle, "", false);
        close();
    }

    #[test]
    fn a_window_that_changed_is_asked_about_and_what_was_not_written_stays() {
        let (_, window) = dictating();
        assert!(dictated("bir iki üç"));
        with(|b| b.front = OTHER);
        window.invoke_submit(window.get_typed(), false);
        assert_eq!(window.get_line(), other_window("Pencere 6"));
        assert_eq!(window.get_typed(), "bir iki üç");
        assert!(desk::WRITTEN.with_borrow(Vec::is_empty));
        // A second Enter agrees.
        read();
        window.invoke_submit(window.get_typed(), false);
        assert_eq!(handed(), [(OTHER, "bir iki üç".to_owned())]);
        wrote(4, Some("İmleç başka bir yere geçti."));
        assert_eq!(window.get_typed(), "iki üç");
        assert_eq!(window.get_mark(), BarMark::Failed);
        assert_eq!(
            window.get_line(),
            "İmleç başka bir yere geçti. Kalanı burada."
        );
        assert!(!with(|b| b.aside));
        // It never comes forward.
        desk::FRONT.set(desk::BAR);
        desk::REFUSE.set(vec![OTHER]);
        read();
        window.invoke_submit(window.get_typed(), false);
        let turn = with(|b| b.turn);
        let place = Place::of(OTHER);
        write_there(turn, place, "iki üç".into(), 0);
        assert_eq!(window.get_line(), NOT_IN_FRONT);
        assert!(desk::WRITTEN.with_borrow(Vec::is_empty));
        close();
    }

    #[test]
    fn a_dictation_needs_a_window_a_microphone_and_leaves_kubra_out() {
        let (_, window) = opened();
        window.invoke_dictate(true);
        assert_eq!(window.get_line(), NO_WINDOW);
        with(|b| b.front = APP);
        window.invoke_dictate(true);
        assert!(!window.get_dictating());
        assert!(!window.get_line().is_empty(), "why nothing is heard");
        voice::tests::HEARS.set(true);
        window.invoke_dictate(true);
        assert!(dictated("Akşam gelirim."));
        assert!(!dictated("Kübra bilgisayarı kapat"));
        assert_eq!(window.get_line(), KUBRA_HEARD);
        assert_eq!(window.get_typed(), "Akşam gelirim.");
        read();
        window.invoke_submit("Kübra nasılsın".into(), false);
        assert_eq!(window.get_line(), KUBRA_WRITTEN);
        assert!(desk::WRITTEN.with_borrow(Vec::is_empty));
        // A text without room for more ends the listening.
        window.invoke_write("a".repeat(dictation::MAX_TEXT - 1).into());
        assert!(!dictated("uzun"));
        assert_eq!(window.get_typed().len(), dictation::MAX_TEXT);
        close();
    }

    #[test]
    fn the_chat_runs_no_command_and_stays_until_it_is_left() {
        use nyx_chat::Source;
        let (screen, window) = opened();
        commands_log::recorded();
        voice::tests::shown();
        let height = window.get_wanted();
        window.invoke_talk(true);
        assert!(window.get_chat() && window.get_wanted() > height);
        chat::tests::choose(Source::LmStudio, "gemma");
        window.invoke_write("sesi kıs".into());
        window.invoke_start();
        press(&screen, Key::Return);
        assert_eq!(window.get_typed(), "", "ready for the next");
        assert!(window.get_chat_busy() && !with(|b| b.aside || b.pending));
        assert_eq!(
            chat::tests::answered("Burada komut **çalışmaz**.").0,
            "sesi kıs"
        );
        assert_eq!(window.get_chat_lines().iter().count(), 3);
        assert!(!window.get_chat_busy());
        assert!(commands_log::recorded().is_empty() && voice::tests::shown().is_empty());
        assert!(with(|b| b.recent.list.is_empty()));
        // It is read beside another window, and an agent's sheet need not wait for it.
        focus(false);
        later();
        assert!(self::window().is_some() && !in_use());
        // Nyx's voice says something meanwhile.
        voice::show(NyxState::Happy, "Yağmur başlıyor.", true);
        voice::show(NyxState::Idle, "", false);
        later();
        assert!(self::window().is_some());
        focus(true);
        // Back to commands, and to the same conversation.
        window.invoke_talk(false);
        assert!(!window.get_chat());
        window.invoke_talk(true);
        assert_eq!(window.get_chat_lines().iter().count(), 3);
        press(&screen, Key::Escape);
        later();
        assert!(self::window().is_none());
        open(0);
        let window = self::window().unwrap();
        assert!(!window.get_chat(), "it opens for commands");
        window.invoke_submit("saat kaç".into(), false);
        assert_eq!(window.get_mark(), BarMark::Done);
        voice::show(NyxState::Idle, "", false);
        close();
    }

    #[test]
    fn escape_in_the_chat_ends_the_choice_then_the_answer_then_the_bar() {
        use nyx_chat::Source;
        let (screen, window) = opened();
        window.invoke_talk(true);
        chat::tests::choose(Source::LmStudio, "gemma");
        window.invoke_submit("Merhaba".into(), false);
        window.invoke_chat_pick(true);
        assert!(window.get_chat_picking());
        press(&screen, Key::Escape);
        assert!(!window.get_chat_picking() && window.get_chat_busy());
        press(&screen, Key::Escape);
        assert!(!window.get_chat_busy());
        assert_eq!(window.get_typed(), "Merhaba", "nothing came of it");
        press(&screen, Key::Escape);
        later();
        assert!(self::window().is_none());
    }

    #[test]
    fn a_dictation_and_the_chat_take_the_field_from_each_other() {
        let (_, window) = dictating();
        window.invoke_talk(true);
        assert!(window.get_chat() && !window.get_dictating() && !voice::dictating());
        desk::FRONT.set(APP);
        assert_eq!(dictation(), Ok(()));
        assert!(!window.get_chat() && window.get_dictating());
        close();
    }

    /// Draws the chat as [`bar_shots`] does.
    #[test]
    fn chat_shots() {
        use nyx_chat::Source;
        let Some(out) = std::env::var_os("BAR_SHOTS").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&out).unwrap();
        let (screen, window) = opened();
        window.invoke_talk(true);
        let shot = |name: &str| {
            for (tag, dark) in [("light", false), ("dark", true)] {
                window.global::<Theme>().set_dark(dark);
                let (w, h) = (WIDTH as u32 * 2, (window.get_wanted() * 2.0) as u32);
                screen.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                    scale_factor: 2.0,
                });
                screen.set_size(PhysicalSize::new(w, h));
                let mut px = vec![Rgb8Pixel::default(); (w * h) as usize];
                // The second time what was laid out in the first has its place.
                for _ in 0..2 {
                    later();
                    screen.request_redraw();
                    screen.draw_if_needed(|r| {
                        r.render(&mut px, w as usize);
                    });
                }
                let bytes = px.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
                let image: image::RgbImage = image::ImageBuffer::from_raw(w, h, bytes).unwrap();
                image
                    .save(out.join(format!("chat-{name}-{tag}.png")))
                    .unwrap();
            }
        };
        shot("empty");
        chat::tests::choose(Source::LmStudio, "gemma-4-12b-it");
        window.invoke_submit(
            "Rust'ta bir dosyayı satır satır nasıl okurum?".into(),
            false,
        );
        chat::tests::answered(
            "Bunun için `BufReader` kullan:\n\n```rust\nuse std::io::{BufRead, BufReader};\n\nlet file = std::fs::File::open(\"notlar.txt\")?;\nfor line in BufReader::new(file).lines() {\n    println!(\"{}\", line?);\n}\n```\n\n- **Bellek:** dosyanın tamamı yüklenmez.\n- *Hata:* her satır bir `Result` döner.",
        );
        window.invoke_chat_end();
        shot("answer");
        window.invoke_submit("Tabloyla özetle".into(), false);
        shot("working");
        chat::tests::answered(
            "## Özet\n\n| Yol | Bellek |\n|---|---|\n| `lines()` | az |\n| `read_to_string` | dosya kadar |\n\n> Büyük dosyada ilkini seç.\n\n---\n\nBaşka bir şey var mı?",
        );
        shot("table");
        window.invoke_chat_pick(true);
        shot("pick");
        chat::tests::choose(Source::Custom, "");
        chat::push();
        shot("pick-own");
        window.invoke_chat_pick(false);
        close();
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
        let shots: [Shot; 19] = [
            (
                "dictation-listening",
                BarMark::Listening,
                "Dinliyorum, söylediğini yazıya döküyorum.",
                "",
                "",
                false,
                -1.0,
                true,
            ),
            (
                "dictation-text",
                BarMark::Listening,
                "Dinliyorum, söylediğini yazıya döküyorum.",
                "",
                "Yarın öğleden sonra geliyorum. Akşam yemeğe çıkalım mı?",
                false,
                -1.0,
                true,
            ),
            (
                "dictation-ready",
                BarMark::Idle,
                "",
                "",
                "Yarın öğleden sonra geliyorum.",
                false,
                -1.0,
                true,
            ),
            (
                "dictation-empty",
                BarMark::Idle,
                "",
                "",
                "",
                false,
                -1.0,
                true,
            ),
            (
                "dictation-refused",
                BarMark::Failed,
                "Burası parola alanı olabilir, oraya yazmam.",
                "",
                "Yarın öğleden sonra geliyorum.",
                false,
                -1.0,
                true,
            ),
            ("empty", BarMark::Idle, "", "", "", false, -1.0, true),
            ("lacks", BarMark::Idle, "", "", "", false, -1.0, true),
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
                let lacks = "Eksik var: Dinleme, Konuşma tanıma. Sistem sayfasına bak.";
                window.set_lacks(if name == "lacks" { lacks } else { "" }.into());
                window.set_screen(on);
                window.set_dictating(name.starts_with("dictation"));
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
