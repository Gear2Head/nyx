//! Clipboard history and text read off the screen, both only in memory.
//!
//! While it is on, a thread hears every copy and two hotkeys: [`HISTORY_HOTKEY`] opens the last
//! [`MAX_ENTRIES`] texts to search and paste, [`OCR_HOTKEY`] lets the user frame part of the
//! screen and puts its text on the clipboard. The history is dropped when it is turned off and at
//! the end; nothing copied or read is written to disk or to a log. A copy that holds a key (see
//! [`holds_key`]) is only told of: it never leaves the thread that read it.
//!
//! [`frame`] cuts a part out of the screen as a picture, and [`pin`] keeps a picture over the other
//! windows, to draw on and to copy or save again; neither needs the history.

mod board;
mod control;
mod history;
mod key;
mod lend;
mod mark;
mod ocr;
mod pin;
mod prefs;
mod select;
#[cfg(test)]
mod shots;
mod watch;

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use slint::{
    ComponentHandle, Image, ModelRc, PhysicalPosition, PhysicalSize, SharedPixelBuffer,
    SharedString, Timer, VecModel,
    winit_030::{EventResult, WinitWindowAccessor, winit},
};
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow},
};

pub use board::{Lost, write_text};
pub use history::{MAX_ENTRIES, MAX_TEXT};
pub use key::holds_key;
pub use lend::{Lent, lend};
pub use ocr::{Area, Shot, Word, capture, cut, max_side, words};
pub use pin::{Save, pin};
pub use prefs::DEFAULT_EXCLUDE;
pub use select::{Taken, take};

use control::Finder;
use history::History;
use prefs::Prefs;
use watch::{Event, Shared, Watcher};

pub mod ui {
    slint::include_modules!();
}

pub const HISTORY_HOTKEY: &str = watch::HISTORY_KEY.1;
pub const OCR_HOTKEY: &str = watch::OCR_KEY.1;
/// How often the paste looks whether the window is back in front, and how many times.
const PASTE_POLL: Duration = Duration::from_millis(20);
const PASTE_TRIES: u32 = 25;

const KEY_KEPT_OUT: &str = "Kopyaladığın metin bir anahtara benziyor; geçmişe almadım.";

/// What the settings page shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub on: bool,
    pub paused: bool,
    pub paste: bool,
    /// The excluded programs, comma-separated.
    pub exclude: String,
    pub count: usize,
    /// The last problem or result worth saying.
    pub note: String,
    /// It hears copies and its hotkeys.
    pub listening: bool,
    /// Its hotkeys another program holds.
    pub taken: Vec<&'static str>,
}

/// The frozen screen on which the user frames a part.
#[derive(Clone)]
struct Overlay {
    window: Rc<ui::OcrOverlay>,
    shot: Rc<Shot>,
    /// Who gets the framed part as a picture; without it, its text is read.
    framed: Option<fn(Shot)>,
    /// Finds the control under the pointer, and the one it found last.
    finder: Option<Rc<Finder>>,
    control: Option<Area>,
}

#[derive(Default)]
struct Clip {
    path: Option<PathBuf>,
    prefs: Prefs,
    paused: bool,
    history: History,
    shared: Arc<Shared>,
    watcher: Option<Watcher>,
    /// Counts watcher starts, so the events of a stopped one are dropped.
    generation: u64,
    popup: Option<ui::ClipPopup>,
    /// The history entries the popup lists, in its order.
    shown: Vec<usize>,
    /// The window that was in front when the popup opened.
    front: isize,
    overlay: Option<Overlay>,
    /// The thread reading a framed part; joined at the end.
    reading: Option<std::thread::JoinHandle<()>>,
    note: String,
    taken: Vec<&'static str>,
    /// Why the choices are not saved; stays in the note until the end.
    stuck: Option<String>,
    changed: Option<fn()>,
    key: Option<fn()>,
}

thread_local! {
    static CLIP: RefCell<Clip> = RefCell::default();
}

fn with<R>(f: impl FnOnce(&mut Clip) -> R) -> R {
    CLIP.with_borrow_mut(f)
}

/// Reads the choices kept at `prefs` and starts listening when it is on. `changed` is called
/// on the main thread whenever [`status`] changes, `key` when a key was copied.
pub fn start(prefs: PathBuf, changed: fn(), key: fn()) {
    let loaded = Prefs::load(&prefs);
    let on = loaded.prefs.on;
    with(|c| {
        *c.shared.exclude.lock().unwrap_or_else(|e| e.into_inner()) = loaded.prefs.exclude.clone();
        c.prefs = loaded.prefs;
        c.path = loaded.writable.then_some(prefs);
        if !loaded.writable {
            c.stuck.clone_from(&loaded.note);
        }
        c.note = loaded.note.unwrap_or_default();
        c.changed = Some(changed);
        c.key = Some(key);
    });
    if on {
        listen();
    }
}

/// Stops for good, also waiting for a reading under way; only after the event loop.
pub fn stop() {
    forget();
    pin::close_all();
    if let Some(reading) = with(|c| c.reading.take()) {
        let _ = reading.join();
    }
}

/// Stops listening and forgets everything copied. A reading under way goes on, as it may take
/// seconds; its result is dropped by the generation check in [`read_done`].
fn forget() {
    let (watcher, popup, overlay) = with(|c| {
        c.generation += 1;
        c.history.clear();
        c.shown.clear();
        (c.watcher.take(), c.popup.take(), c.overlay.take())
    });
    drop(watcher);
    drop(popup);
    drop(overlay);
}

pub fn status() -> Status {
    with(|c| Status {
        on: c.prefs.on,
        paused: c.paused,
        paste: c.prefs.paste,
        exclude: c.prefs.exclude.join(", "),
        count: c.history.len(),
        note: c.note.clone(),
        listening: c.watcher.is_some(),
        taken: c.taken.clone(),
    })
}

pub fn set_enabled(on: bool) {
    if !change(|p| p.on = on) {
        return;
    }
    if on {
        listen();
    } else {
        forget();
        tell(String::new());
    }
}

/// Stops taking new copies for now; not kept, so the next start takes them again.
pub fn set_paused(paused: bool) {
    with(|c| {
        c.paused = paused;
        c.shared.paused.store(paused, Ordering::Release);
    });
    notify();
}

pub fn set_paste(paste: bool) {
    change(|p| p.paste = paste);
}

/// Takes a typed list of program names; see [`prefs::parse_list`].
pub fn set_exclude(text: &str) {
    let list = prefs::parse_list(text);
    with(|c| *c.shared.exclude.lock().unwrap_or_else(|e| e.into_inner()) = list.clone());
    change(|p| p.exclude = list);
}

/// Forgets every entry.
pub fn clear() {
    with(|c| {
        c.history.clear();
        c.shown.clear();
    });
    refresh_popup("");
    tell("Pano geçmişi temizlendi.".into());
}

/// Puts `text` on the clipboard, as the user asked for it.
pub fn copy(text: &str) -> Result<(), String> {
    board::write_text(text).map_err(|e| format!("Panoya yazamadım: {e}"))
}

/// The text in a picture of `width` × `height` pixels with four bytes each. Blocks for as long as
/// Windows reads, so it runs off the main thread.
pub fn picture_text(rgba: &[u8], width: u32, height: u32) -> Result<String, String> {
    if rgba.len() as u128 != u128::from(width) * u128::from(height) * 4 {
        return Err("Resim okunamadı.".into());
    }
    ocr::read_all(&ocr::Shot {
        x: 0,
        y: 0,
        pixels: SharedPixelBuffer::clone_from_slice(rgba, width, height),
    })
}

/// [`picture_text`] for the picture on the clipboard; `None` when there is none.
pub fn copied_picture_text() -> Option<Result<String, String>> {
    board::picture().map(|shot| ocr::read_all(&shot))
}

/// Puts a picture on the clipboard, as the user asked for it.
pub fn copy_picture(shot: &Shot) -> Result<(), String> {
    board::write_picture(&shot.pixels).map_err(|e| format!("Panoya yazamadım: {e}"))
}

/// The one file on the clipboard, as copied in Explorer.
pub fn copied_file() -> Option<PathBuf> {
    board::file()
}

/// Applies `edit` and saves; returns false when nothing changed.
fn change(edit: impl FnOnce(&mut Prefs)) -> bool {
    let (path, prefs) = with(|c| {
        let before = c.prefs.clone();
        edit(&mut c.prefs);
        (c.path.clone(), (c.prefs != before).then(|| c.prefs.clone()))
    });
    let Some(prefs) = prefs else {
        return false;
    };
    let Some(path) = path else {
        notify();
        return true;
    };
    tell(match prefs.save(&path) {
        Ok(()) => String::new(),
        Err(e) => format!("Pano ayarı kaydedilemedi ({e}); yeniden başlatınca eski haline döner."),
    });
    true
}

fn tell(note: String) {
    with(|c| {
        c.note = match &c.stuck {
            Some(stuck) if note.is_empty() => stuck.clone(),
            _ => note,
        };
    });
    notify();
}

fn notify() {
    if let Some(changed) = with(|c| c.changed) {
        changed();
    }
}

fn listen() {
    let (shared, generation) = with(|c| {
        c.generation += 1;
        c.taken.clear();
        (c.shared.clone(), c.generation)
    });
    let started = Watcher::start(shared, move |event| {
        // Fails only when the loop has ended, and then nothing waits for the event.
        let _ = slint::invoke_from_event_loop(move || heard(generation, event));
    });
    match started {
        Ok(watcher) => {
            with(|c| c.watcher = Some(watcher));
            tell(String::new());
        }
        Err(e) => tell(e),
    }
}

fn heard(generation: u64, event: Event) {
    if with(|c| c.generation != generation || c.watcher.is_none()) {
        return;
    }
    match event {
        Event::Copied(text) => {
            // What was said of a key is of an older copy now.
            if with(|c| !c.paused && c.note == KEY_KEPT_OUT) {
                tell(String::new());
            }
            if with(|c| !c.paused && c.history.push(text)) {
                // Entry numbers moved; the popup lists them again for what is typed.
                let query = with(|c| c.popup.as_ref().map(|p| p.get_query()));
                if let Some(query) = query {
                    refresh_popup(&query);
                }
                notify();
            }
        }
        Event::Key => {
            // Paused since, it is as if it was not heard.
            if with(|c| c.paused) {
                return;
            }
            tell(KEY_KEPT_OUT.into());
            if let Some(key) = with(|c| c.key) {
                key();
            }
        }
        Event::History(front) => toggle_popup(front),
        Event::Ocr => start_ocr(),
        Event::Taken(keys) => {
            let note = format!(
                "{} kısayolunu başka bir uygulama kullanıyor.",
                keys.join(" ve ")
            );
            with(|c| c.taken = keys);
            tell(note);
        }
    }
}

// --- History popup -----------------------------------------------------------------------

/// The window's Win32 handle, once Windows made it.
pub fn hwnd(window: &slint::Window) -> Option<HWND> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    window
        .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        })
        .flatten()
}

fn to_front(window: &slint::Window) {
    if let Some(hwnd) = hwnd(window) {
        // SAFETY: a stale handle only makes the call fail.
        let _ = unsafe { SetForegroundWindow(hwnd) };
    }
}

/// Windows 11 rounds the popup like its own menus; older Windows keeps square corners.
pub fn round(window: &slint::Window) {
    use windows::Win32::Graphics::Dwm::{
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
    };
    if let Some(hwnd) = hwnd(window) {
        let round = DWMWCP_ROUND;
        // SAFETY: the value is a live local of the size given.
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const round).cast(),
                size_of_val(&round) as u32,
            )
        };
    }
}

fn toggle_popup(front: isize) {
    if with(|c| c.popup.is_some()) {
        return close_popup();
    }
    let made = ui::ClipPopup::new().and_then(|popup| {
        bind_popup(&popup);
        with(|c| {
            c.front = front;
            c.popup = Some(popup.clone_strong());
        });
        refresh_popup("");
        popup.show()?;
        round(popup.window());
        place_at_cursor(popup.window());
        to_front(popup.window());
        popup.invoke_start();
        Ok(())
    });
    if let Err(e) = made {
        close_popup();
        tell(format!("Pano geçmişi açılamadı: {e}"));
    }
}

fn bind_popup(popup: &ui::ClipPopup) {
    popup.on_search(|query| refresh_popup(&query));
    popup.on_pick(pick);
    popup.on_dismiss(|| later(close_popup));
    popup
        .window()
        .on_winit_window_event(|_, event| match event {
            // Clicking elsewhere closes it, like the Windows one.
            winit::event::WindowEvent::Focused(false) => {
                later(close_popup);
                EventResult::Propagate
            }
            _ => EventResult::Propagate,
        });
}

/// Runs `f` after the current event, so a window is never dropped inside its own callback.
pub fn later(f: fn()) {
    Timer::single_shot(Duration::ZERO, f);
}

fn close_popup() {
    let popup = with(|c| {
        c.shown.clear();
        c.popup.take()
    });
    if let Some(popup) = popup {
        let _ = popup.hide();
    }
}

fn refresh_popup(query: &str) {
    let (popup, rows, paused) = with(|c| {
        c.shown = c.history.find(query);
        let rows: Vec<SharedString> = c
            .shown
            .iter()
            .filter_map(|&i| c.history.get(i))
            .map(|t| history::preview(t).into())
            .collect();
        (
            c.popup.as_ref().map(ComponentHandle::clone_strong),
            rows,
            c.paused,
        )
    });
    if let Some(popup) = popup {
        popup.set_rows(ModelRc::new(VecModel::from(rows)));
        popup.set_paused(paused);
        if query.is_empty() {
            popup.set_current(0);
        }
    }
}

fn pick(row: i32) {
    let (text, front, paste) = with(|c| {
        let text = usize::try_from(row)
            .ok()
            .and_then(|r| c.shown.get(r))
            .and_then(|&i| c.history.get(i))
            .map(str::to_owned);
        (text, c.front, c.prefs.paste)
    });
    let Some(text) = text else { return };
    later(close_popup);
    if let Err(e) = board::write_text(&text) {
        return tell(format!("Panoya yazılamadı: {e}"));
    }
    let window = HWND(front as *mut _);
    // SAFETY: a stale handle only makes these calls fail.
    if paste && !window.is_invalid() && unsafe { IsWindow(Some(window)) }.as_bool() {
        let _ = unsafe { SetForegroundWindow(window) };
        Timer::single_shot(PASTE_POLL, move || paste_into(front, PASTE_TRIES));
    }
}

/// Presses Ctrl+V once `front` is in front again and the hotkey's keys are up; gives up after
/// `tries` more looks, so the text never lands in another window.
fn paste_into(front: isize, tries: u32) {
    match board::paste_step(board::in_front(front), board::keys_held(), tries) {
        board::Step::Go => board::press_paste(),
        board::Step::Wait => {
            Timer::single_shot(PASTE_POLL, move || paste_into(front, tries - 1));
        }
        board::Step::GiveUp => {
            tell(
                "Yapıştırılamadı: önceki pencere öne gelmedi. Metin panoda, Ctrl+V ile yapıştır."
                    .into(),
            );
        }
    }
}

/// Puts the window's top-left corner at the pointer, kept on the pointer's monitor.
fn place_at_cursor(window: &slint::Window) {
    let Some(area) = cursor_area() else { return };
    let size = window.size();
    let (w, h) = (size.width as i32, size.height as i32);
    let (x, y, right, bottom, px, py) = area;
    let x = px.min(right - w).max(x);
    let y = py.min(bottom - h).max(y);
    window.set_position(PhysicalPosition::new(x, y));
}

/// The work area of the pointer's monitor and the pointer, in pixels.
fn cursor_area() -> Option<(i32, i32, i32, i32, i32, i32)> {
    let (x, y) = control::pointer()?;
    let r = work_area((x, y))?;
    Some((r.left, r.top, r.right, r.bottom, x, y))
}

/// The work area of the monitor nearest to a point.
fn work_area((x, y): (i32, i32)) -> Option<RECT> {
    use windows::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain queries into a local struct.
    unsafe {
        let monitor = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).as_bool()
    }
    .then_some(info.rcWork)
}

// --- Text from the screen ------------------------------------------------------------------

fn start_ocr() {
    if let Err(e) = open_overlay(None) {
        tell(e);
    }
}

/// Lets the user frame part of the monitor under the pointer, or click a control on it; `framed`
/// gets that part. Works whether or not the history is on.
pub fn frame(framed: fn(Shot)) -> Result<(), String> {
    open_overlay(Some(framed))
}

fn open_overlay(framed: Option<fn(Shot)>) -> Result<(), String> {
    let busy =
        with(|c| c.overlay.is_some() || c.reading.as_ref().is_some_and(|r| !r.is_finished()));
    if busy {
        return Ok(());
    }
    let shot = Rc::new(ocr::capture()?);
    let made = ui::OcrOverlay::new().and_then(|overlay| {
        overlay.set_shot(Image::from_rgba8(shot.pixels.clone()));
        overlay.set_picture(framed.is_some());
        overlay.on_dismiss(|| later(close_overlay));
        overlay.on_picked(|x, y, w, h| picked([x, y, w, h]));
        overlay.on_pointed(pointed);
        let window = overlay.window();
        window.set_position(PhysicalPosition::new(shot.x, shot.y));
        window.set_size(PhysicalSize::new(shot.width(), shot.height()));
        let overlay = Rc::new(overlay);
        with(|c| {
            c.overlay = Some(Overlay {
                window: overlay.clone(),
                shot: shot.clone(),
                framed,
                finder: None,
                control: None,
            });
        });
        overlay.show()?;
        to_front(overlay.window());
        overlay.invoke_start();
        if framed.is_some() {
            later(find_controls);
        }
        Ok(())
    });
    made.map_err(|e| {
        close_overlay();
        format!("Ekran seçimi açılamadı: {e}")
    })
}

fn close_overlay() {
    if let Some(overlay) = with(|c| c.overlay.take()) {
        let _ = overlay.window.hide();
    }
}

fn overlay() -> Option<Overlay> {
    with(|c| c.overlay.clone())
}

/// Offers the control under the pointer from now on; the overlay's window is there by now.
fn find_controls() {
    let Some(open) = overlay() else { return };
    let Some(own) = hwnd(open.window.window()) else {
        return;
    };
    let own = own.0 as isize;
    let finder = Finder::start(own, move |found| {
        // Fails only when the loop has ended.
        let _ = slint::invoke_from_event_loop(move || offer(own, found));
    });
    if let (Some(finder), Some((x, y))) = (&finder, control::pointer()) {
        finder.ask(x, y);
    }
    with(|c| {
        if let Some(open) = &mut c.overlay {
            open.finder = finder.map(Rc::new);
        }
    });
}

/// The pointer moved to a point of the overlay, in logical pixels.
fn pointed(x: f32, y: f32) {
    if let Some(open) = overlay()
        && let Some(finder) = &open.finder
    {
        let ratio = open.ratio();
        let at = |v: f32| (v * ratio) as i32;
        finder.ask(open.shot.x + at(x), open.shot.y + at(y));
    }
}

/// Marks the control `found`, or none, on the overlay whose window is `own`. A late answer for one
/// that is closed by now says nothing about the next.
fn offer(own: isize, found: Option<RECT>) {
    let Some(open) = overlay() else { return };
    if hwnd(open.window.window()).is_none_or(|h| h.0 as isize != own) {
        return;
    }
    let area = found.and_then(|rect| open.shot.part(rect));
    let logical = |v: u32| v as f32 / open.ratio();
    let mark = area.map_or((0.0, 0.0, 0.0, 0.0), |a| {
        (
            logical(a.height),
            logical(a.width),
            logical(a.x),
            logical(a.y),
        )
    });
    open.window.set_control(mark);
    with(|c| {
        if let Some(open) = &mut c.overlay {
            open.control = area;
        }
    });
}

impl Overlay {
    /// How many of the picture's pixels one logical pixel of the window shows, even if Windows
    /// sized the window differently.
    fn ratio(&self) -> f32 {
        let window = self.window.window();
        let shown = window.size().width.max(1) as f32;
        window.scale_factor() * self.shot.width() as f32 / shown
    }
}

/// The user framed `logical` (x, y, width, height in the overlay's logical pixels).
fn picked(logical: [f32; 4]) {
    let Some(open) = overlay() else { return };
    let shot = &open.shot;
    let ratio = open.ratio();
    let [x, y, w, h] = logical.map(|v| (v.max(0.0) * ratio).round() as u32);
    let area = ocr::Area {
        x,
        y,
        width: w.min(shot.width().saturating_sub(x)),
        height: h.min(shot.height().saturating_sub(y)),
    };
    if let Some(framed) = open.framed {
        // A click takes the control that is marked; one beside all of them, or a strip too thin to
        // be a picture, waits for another try.
        let click = area.width < 4 && area.height < 4;
        let area = if click { open.control } else { Some(area) };
        let part = area.and_then(|area| ocr::crop(shot, area));
        if let Some(part) = part {
            later(close_overlay);
            framed(part);
        }
        return;
    }
    later(close_overlay);
    let Some((gray, width, height)) = ocr::cut(shot, area, ocr::max_side()) else {
        return tell("Seçilen yer metin okumak için çok küçük.".into());
    };
    drop(open);
    let generation = with(|c| c.generation);
    let spawned = std::thread::Builder::new()
        .name("nyx-clip-ocr".into())
        .spawn(move || {
            let result = ocr::read(&gray, width, height);
            drop(gray);
            // Fails only when the loop has ended.
            let _ = slint::invoke_from_event_loop(move || read_done(generation, result));
        });
    match spawned {
        Ok(thread) => with(|c| c.reading = Some(thread)),
        Err(e) => tell(format!("Metin okunamadı: {e}")),
    }
}

fn read_done(generation: u64, result: Result<String, String>) {
    // Turned off or ended while reading: the text goes nowhere.
    if with(|c| c.generation != generation || c.watcher.is_none()) {
        return;
    }
    let note = match result {
        Ok(text) if text.trim().is_empty() => "Seçilen yerde metin bulunamadı.".to_owned(),
        Ok(text) => match board::write_text(&text) {
            Ok(()) => "Okunan metin panoya kopyalandı.".to_owned(),
            Err(e) => format!("Panoya yazılamadı: {e}"),
        },
        Err(e) => e,
    };
    tell(note);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_s_size_is_checked_before_it_is_read() {
        let refused = |bytes: usize, w, h| picture_text(&vec![255; bytes], w, h).is_err();
        assert!(refused(4 * 63, 8, 8));
        assert!(refused(4, u32::MAX, u32::MAX));
        assert!(refused(4 * 16, 4, 4), "too small");
    }

    #[test]
    fn a_copied_key_is_noted_but_not_kept() {
        static TOLD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        with(|c| {
            c.key = Some(|| {
                TOLD.fetch_add(1, Ordering::SeqCst);
            });
            c.watcher = Some(Watcher::idle());
        });
        heard(0, Event::Copied("merhaba".into()));
        heard(0, Event::Key);
        assert_eq!((status().count, TOLD.load(Ordering::SeqCst)), (1, 1));
        assert_eq!(status().note, KEY_KEPT_OUT);
        heard(0, Event::Copied("yine".into()));
        assert_eq!(status().note, "");
        set_paused(true);
        heard(0, Event::Key);
        assert_eq!(TOLD.load(Ordering::SeqCst), 1, "paused");
        heard(1, Event::Key);
        assert_eq!(TOLD.load(Ordering::SeqCst), 1, "of a stopped watcher");
        stop();
    }

    #[test]
    fn turning_it_off_does_not_wait_for_a_reading() {
        let (done, wait) = std::sync::mpsc::channel::<()>();
        with(|c| {
            c.prefs.on = true;
            c.history.push("gizli".into());
            c.reading = Some(std::thread::spawn(move || {
                let _ = wait.recv_timeout(Duration::from_secs(60));
            }));
        });
        let started = std::time::Instant::now();
        set_enabled(false);
        assert!(started.elapsed() < Duration::from_secs(30));
        assert_eq!(
            status(),
            Status {
                exclude: status().exclude,
                paste: true,
                ..Status::default()
            }
        );
        assert!(with(|c| c.reading.is_some()), "the end still waits for it");
        drop(done);
        stop();
        assert!(with(|c| c.reading.is_none()));
    }
}
