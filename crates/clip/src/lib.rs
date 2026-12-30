//! Clipboard history and text read off the screen.
//!
//! While it is on, a thread hears every copy and two hotkeys: [`HISTORY_HOTKEY`] opens the last
//! [`MAX_ENTRIES`] texts to search and paste, [`OCR_HOTKEY`] lets the user frame part of the
//! screen and puts its text on the clipboard. The history is only in memory and dropped when it is
//! turned off and at the end, unless the user has it kept on the disk too, encrypted (see [`disk`]);
//! nothing copied or read is written to a log. A copy that holds a key (see
//! [`holds_key`]) is only told of: it never leaves the thread that read it.

mod board;
mod disk;
mod history;
mod key;
mod lend;
mod ocr;
mod prefs;
mod rich;
mod select;
#[cfg(test)]
mod shots;
mod watch;

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::{Duration, SystemTime},
};

use slint::{
    ComponentHandle, Image, ModelRc, PhysicalPosition, PhysicalSize, SharedPixelBuffer,
    SharedString, Timer, VecModel,
    winit_030::{EventResult, WinitWindowAccessor, winit},
};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow},
};

pub use board::{Lost, write_text};
pub use disk::Seal;
pub use history::{MAX_ENTRIES, MAX_TEXT};
pub use key::holds_key;
pub use lend::{Lent, lend};
pub use ocr::{Area, Shot, Word, capture, cut, max_side, words};
pub use prefs::DEFAULT_EXCLUDE;
pub use select::{Taken, take};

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
/// A change is on the disk this much later, together with those that follow it closely.
const SAVE_AFTER: Duration = Duration::from_secs(2);

const KEY_KEPT_OUT: &str = "Kopyaladığın metin bir anahtara benziyor; geçmişe almadım.";

/// What the settings page shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub on: bool,
    pub paused: bool,
    /// The history is on the disk too.
    pub keep: bool,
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
    overlay: Option<(ui::OcrOverlay, Rc<ocr::Shot>)>,
    /// The thread reading a framed part; joined at the end.
    reading: Option<std::thread::JoinHandle<()>>,
    /// Where the history is kept on the disk, and how it is encrypted.
    store: Option<(PathBuf, Seal)>,
    /// A change waits to be saved.
    unsaved: bool,
    /// The thread that saves; joined before the file is touched again.
    saving: Option<std::thread::JoinHandle<()>>,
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

fn now() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |t| t.as_secs())
}

/// Reads the choices kept at `prefs` and starts listening when it is on; the history, if it is kept,
/// lies beside them, closed with `seal`. `changed` is called on the main thread whenever [`status`]
/// changes, `key` when a key was copied.
pub fn start(prefs: PathBuf, seal: Seal, changed: fn(), key: fn()) {
    let loaded = Prefs::load(&prefs);
    let on = loaded.prefs.on;
    let kept = on && loaded.prefs.keep;
    // With choices that could not be read, nobody has said that the file is to go.
    let sure = loaded.note.is_none();
    let store = prefs.with_file_name("clip-history.bin");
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
        c.store = Some((store, seal));
    });
    if on {
        listen();
    }
    if kept {
        restore();
    } else if sure {
        // One that is left from a deletion that failed.
        erase();
    }
}

/// Takes over the history of the last time.
fn restore() {
    let Some((path, seal)) = with(|c| c.store.clone()) else {
        return;
    };
    match disk::read(&path, seal) {
        Ok(copies) => {
            let read = copies.len();
            with(|c| c.history.load(copies, now()));
            if status().count != read {
                // What is too old by now leaves the disk as well.
                touched();
            }
            notify();
        }
        Err(e) => tell(format!(
            "Saklanan pano geçmişi açılamadı ({e}); yeni kopyalarla baştan başlıyor."
        )),
    }
}

/// The history changed: it is saved soon, if it is kept.
fn touched() {
    if with(|c| c.prefs.keep && c.prefs.on && !std::mem::replace(&mut c.unsaved, true)) {
        Timer::single_shot(SAVE_AFTER, save);
    }
}

fn save() {
    // Another try when the last one is still under way.
    if with(|c| c.unsaved && c.saving.as_ref().is_some_and(|s| !s.is_finished())) {
        return Timer::single_shot(SAVE_AFTER, save);
    }
    let Some(write) = unsaved() else { return };
    let spawned = std::thread::Builder::new()
        .name("nyx-clip-save".into())
        .spawn(move || {
            if let Err(e) = write() {
                // Fails only when the loop has ended.
                let _ = slint::invoke_from_event_loop(move || tell(e));
            }
        });
    match spawned {
        Ok(thread) => with(|c| c.saving = Some(thread)),
        Err(e) => tell(format!("Pano geçmişi saklanamadı: {e}")),
    }
}

/// What writes the change that waits, if one does.
fn unsaved() -> Option<impl FnOnce() -> Result<(), String> + Send + 'static> {
    let (copies, (path, seal)) = with(|c| {
        let due = std::mem::take(&mut c.unsaved) && c.prefs.keep && c.prefs.on;
        Some((due.then(|| c.history.all())?, c.store.clone()?))
    })?;
    Some(move || {
        disk::write(&path, seal, copies).map_err(|e| format!("Pano geçmişi saklanamadı: {e}"))
    })
}

/// Deletes the history on the disk; says so when that fails. What is in memory stays.
fn erase() -> bool {
    let (store, saving) = with(|c| {
        c.unsaved = false;
        (c.store.clone(), c.saving.take())
    });
    // Else it would come back right after.
    if let Some(saving) = saving {
        let _ = saving.join();
    }
    let Some((path, _)) = store else { return true };
    match disk::delete(&path) {
        Ok(()) => true,
        Err(e) => {
            tell(format!("Diskteki pano geçmişi silinemedi: {e}"));
            false
        }
    }
}

/// Stops for good, also waiting for a reading under way; only after the event loop.
pub fn stop() {
    if let Some(saving) = with(|c| c.saving.take()) {
        let _ = saving.join();
    }
    // Nobody is left to be told when it fails.
    let _ = unsaved().map(|write| write());
    forget();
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
        keep: c.prefs.keep,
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
        if erase() {
            tell(String::new());
        }
    }
}

/// Keeps the history on the disk too from now on, or deletes it there.
pub fn set_keep(keep: bool) {
    if !change(|p| p.keep = keep) {
        return;
    }
    if keep {
        touched();
    } else {
        erase();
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

/// Forgets every entry, on the disk too.
pub fn clear() {
    with(|c| {
        c.history.clear();
        c.shown.clear();
    });
    refresh_popup("");
    if erase() {
        tell("Pano geçmişi silindi.".into());
    }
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
        Event::Copied(copy) => {
            // What was said of a key is of an older copy now.
            if with(|c| !c.paused && c.note == KEY_KEPT_OUT) {
                tell(String::new());
            }
            if with(|c| !c.paused && c.history.push(copy)) {
                touched();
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
    popup.on_look(look);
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
    if with(|c| c.history.prune(now())) {
        touched();
    }
    let (popup, rows, paused) = with(|c| {
        c.shown = c.history.find(query);
        let rows: Vec<SharedString> = c
            .shown
            .iter()
            .filter_map(|&i| c.history.get(i))
            .map(|e| history::preview(&e.text).into())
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
        if popup.get_looking() {
            look(popup.get_current());
        }
    }
}

/// The entry the popup lists in `row`.
fn entry(c: &Clip, row: i32) -> Option<&rich::Copy> {
    let row = usize::try_from(row).ok()?;
    c.history.get(*c.shown.get(row)?)
}

/// Fills the large view with the entry in `row`.
fn look(row: i32) {
    let (popup, text, rich) = with(|c| {
        let entry = entry(c, row);
        (
            c.popup.as_ref().map(ComponentHandle::clone_strong),
            entry.map(|e| history::large(&e.text)),
            entry.is_some_and(rich::Copy::rich),
        )
    });
    if let Some(popup) = popup {
        popup.set_large(text.unwrap_or_default().into());
        popup.set_rich(rich);
    }
}

/// Copies the entry in `row`, only its text when `plain`, and pastes it if that is chosen.
fn pick(row: i32, plain: bool) {
    let (copy, front, paste) = with(|c| (entry(c, row).cloned(), c.front, c.prefs.paste));
    let Some(copy) = copy else { return };
    later(close_popup);
    let written = if plain {
        board::write_text(&copy.text)
    } else {
        board::write(&copy)
    };
    if let Err(e) = written {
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
    use windows::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        UI::WindowsAndMessaging::GetCursorPos,
    };
    // SAFETY: plain queries into local structs.
    unsafe {
        let mut p = POINT::default();
        GetCursorPos(&mut p).ok()?;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut info)
            .as_bool()
            .then_some(())?;
        let r = info.rcWork;
        Some((r.left, r.top, r.right, r.bottom, p.x, p.y))
    }
}

// --- Text from the screen ------------------------------------------------------------------

fn start_ocr() {
    let busy =
        with(|c| c.overlay.is_some() || c.reading.as_ref().is_some_and(|r| !r.is_finished()));
    if busy {
        return;
    }
    let shot = match ocr::capture() {
        Ok(shot) => Rc::new(shot),
        Err(e) => return tell(e),
    };
    let made = ui::OcrOverlay::new().and_then(|overlay| {
        overlay.set_shot(Image::from_rgba8(shot.pixels.clone()));
        overlay.on_dismiss(|| later(close_overlay));
        overlay.on_picked(|x, y, w, h| picked([x, y, w, h]));
        let window = overlay.window();
        window.set_position(PhysicalPosition::new(shot.x, shot.y));
        window.set_size(PhysicalSize::new(shot.width(), shot.height()));
        with(|c| c.overlay = Some((overlay.clone_strong(), shot.clone())));
        overlay.show()?;
        to_front(overlay.window());
        overlay.invoke_start();
        Ok(())
    });
    if let Err(e) = made {
        close_overlay();
        tell(format!("Ekran seçimi açılamadı: {e}"));
    }
}

fn close_overlay() {
    if let Some((overlay, _)) = with(|c| c.overlay.take()) {
        let _ = overlay.hide();
    }
}

/// The user framed `logical` (x, y, width, height in the overlay's logical pixels).
fn picked(logical: [f32; 4]) {
    let open = with(|c| {
        c.overlay
            .as_ref()
            .map(|(o, s)| (o.clone_strong(), s.clone()))
    });
    let Some((overlay, shot)) = open else {
        return;
    };
    let window = overlay.window();
    // Logical to the picture's pixels, even if Windows sized the window differently.
    let shown = window.size().width.max(1) as f32;
    let ratio = window.scale_factor() * shot.width() as f32 / shown;
    let [x, y, w, h] = logical.map(|v| (v.max(0.0) * ratio).round() as u32);
    let area = ocr::Area {
        x,
        y,
        width: w.min(shot.width().saturating_sub(x)),
        height: h.min(shot.height().saturating_sub(y)),
    };
    later(close_overlay);
    let Some((gray, width, height)) = ocr::cut(&shot, area, ocr::max_side()) else {
        return tell("Seçilen yer metin okumak için çok küçük.".into());
    };
    drop(shot);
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
        let copy = rich::Copy {
            at: now(),
            .."merhaba".into()
        };
        heard(0, Event::Copied(copy));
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

    /// Everything that reaches the history goes this way: the clipboard, the checks, the history, the
    /// file. What the checks hold back must be nowhere on the disk.
    #[test]
    fn what_is_held_back_never_reaches_the_disk() {
        use board::tests::{Lent, add, copy_as};
        let Some(_lent) = Lent::new() else {
            return eprintln!("skipped: the clipboard could not be put back");
        };
        // Leaves the bytes as they are, so that the test can look for them.
        let open = Seal {
            close: |plain| Ok(plain.to_vec()),
            open: |plain| Ok(plain.to_vec()),
        };
        let dir = disk::tests::folder("held");
        let file = dir.join("clip-history.bin");
        with(|c| {
            c.store = Some((file.clone(), open));
            c.watcher = Some(Watcher::idle());
            (c.prefs.on, c.prefs.keep) = (true, true);
        });
        let hear = |exclude: &[String]| {
            if let Some(event) = watch::news(HWND::default(), exclude) {
                heard(0, event);
            }
        };
        let secret = "gizli-kelime-481";
        for (mark, value) in [
            ("ExcludeClipboardContentFromMonitorProcessing", 1u32),
            ("Clipboard Viewer Ignore", 1),
            ("CanIncludeInClipboardHistory", 0),
        ] {
            board::write_text(&format!("{secret} {mark}")).unwrap();
            add(mark, &value.to_ne_bytes());
            hear(&[]);
        }
        // This program stands for a password manager on the list.
        let own = std::env::current_exe().unwrap();
        let own = own.file_name().unwrap().to_string_lossy().into_owned();
        let window = watch::window().unwrap();
        copy_as(window, &format!("{secret} program"));
        hear(&["KeePass.exe".into(), own]);
        let key = format!("ghp_{}", "a1B2".repeat(9));
        board::write_text(&format!("TOKEN={key}")).unwrap();
        hear(&[]);
        with(|c| c.paused = true);
        board::write_text(&format!("{secret} duraklatıldı")).unwrap();
        hear(&[]);
        with(|c| c.paused = false);
        assert_eq!(
            with(|c| c.history.all()),
            [],
            "none of it is in the history"
        );
        assert!(unsaved().is_none());
        assert_eq!(status().count, 0);
        // The same program is heard once it is off the list: it was the list that held it back.
        copy_as(window, "serbest");
        hear(&["KeePass.exe".into()]);
        assert_eq!(status().count, 1);
        // An allowed text whose formatting hides a key goes without it.
        board::write(&rich::Copy {
            rtf: Some(format!("{{\\rtf1 {key}}}")),
            .."bağlantı".into()
        })
        .unwrap();
        hear(&[]);
        unsaved().unwrap()().unwrap();
        let kept = std::fs::read_to_string(&file).unwrap();
        assert!(kept.contains("bağlantı"));
        for held in [secret, "ghp_", "TOKEN"] {
            assert!(!kept.contains(held), "{held}");
        }

        // SAFETY: made above on this thread.
        unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(window) }.unwrap();

        // It is there after a restart, and gone once the user wants that.
        with(|c| c.history.clear());
        restore();
        assert_eq!(status().count, 2);
        assert!(unsaved().is_none());
        with(|c| c.history.clear());
        disk::write(&file, open, vec!["eski".into()]).unwrap();
        restore();
        unsaved().unwrap()().unwrap();
        let kept = std::fs::read_to_string(&file).unwrap();
        assert!(
            !kept.contains("eski"),
            "a week later it is gone from the disk too"
        );
        clear();
        assert_eq!((status().count, file.exists()), (0, false));
        for off in [|| set_keep(false), || set_enabled(false)] {
            with(|c| (c.prefs.on, c.prefs.keep) = (true, true));
            std::fs::write(&file, "x").unwrap();
            off();
            assert!(!file.exists());
        }
        assert!(unsaved().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
