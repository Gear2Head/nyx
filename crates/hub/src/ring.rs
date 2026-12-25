//! The action wheel: a small window in the middle of the screen, opened by [`HOTKEY`]. It takes
//! the keyboard, so a game lets go of the pointer, and gives it back when it closes.

use std::{cell::RefCell, time::Duration};

use nyx_activity::ring::{Slot, label, ring};
use nyx_light::ui::RingWindow;
use slint::{ComponentHandle, ModelRc, PhysicalPosition, SharedString, Timer, TimerMode, VecModel};
use windows::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        GetForegroundWindow, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SetForegroundWindow,
    },
};

use crate::{
    command::{self, Action, Mode},
    island,
};

pub const HOTKEY: &str = "Win+Alt+X";
const STEP: i32 = 10;
/// A ticket no voice turn has; what these actions answer is not said.
const TICKET: u64 = u64::MAX - 2;

struct Open {
    window: RingWindow,
    /// The window that had the keyboard before, as a number.
    front: isize,
    /// Closes the wheel once another window takes the keyboard.
    _watch: Timer,
}

thread_local! {
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

fn foreground() -> isize {
    // SAFETY: plain query.
    unsafe { GetForegroundWindow() }.0 as isize
}

/// The hotkey: opens the wheel, or closes it.
pub fn toggle() {
    if OPEN.with_borrow(Option::is_some) {
        return close(true);
    }
    if let Err(e) = open() {
        eprintln!("Eylem çarkı açılamadı: {e}");
    }
}

fn open() -> Result<(), String> {
    // The sheet has the keys.
    if crate::voice::approving() {
        return Ok(());
    }
    let front = foreground();
    let game = island::covered_now();
    let slots = ring(game);
    let window = RingWindow::new().map_err(|e| e.to_string())?;
    let place = if game { "Oyun" } else { "Masaüstü" };
    window.set_heading(format!("{place} · {HOTKEY}").into());
    let labels: Vec<SharedString> = slots.iter().map(|s| label(*s).into()).collect();
    window.set_slots(ModelRc::new(VecModel::from(labels)));
    window.on_pick(move |i| {
        let slot = usize::try_from(i).ok().and_then(|i| slots.get(i).copied());
        if let Some(slot) = slot {
            // Not here: the window is still running this call.
            Timer::single_shot(Duration::ZERO, move || {
                close(true);
                act(slot);
            });
        }
    });
    window.on_dismiss(|| Timer::single_shot(Duration::ZERO, || close(true)));
    window.window().on_close_requested(|| {
        Timer::single_shot(Duration::ZERO, || close(true));
        slint::CloseRequestResponse::KeepWindowShown
    });
    window.show().map_err(|e| e.to_string())?;
    // SAFETY: plain queries.
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let size = window.window().size();
    window.window().set_position(PhysicalPosition::new(
        (w - size.width as i32) / 2,
        (h - size.height as i32) / 2,
    ));
    let watch = Timer::default();
    let mut had = false;
    watch.start(TimerMode::Repeated, Duration::from_millis(200), move || {
        let own = OPEN.with_borrow(|o| {
            o.as_ref()
                .and_then(|o| nyx_clip::hwnd(o.window.window()))
                .map(|h| h.0 as isize)
        });
        match own {
            Some(own) if own == foreground() => had = true,
            _ if had => Timer::single_shot(Duration::ZERO, || close(false)),
            _ => {}
        }
    });
    OPEN.set(Some(Open {
        window,
        front,
        _watch: watch,
    }));
    Ok(())
}

/// Closes the wheel; `back` gives the keyboard to the window that had it.
pub fn close(back: bool) {
    let Some(open) = OPEN.take() else { return };
    let _ = open.window.hide();
    if back && open.front != 0 {
        // SAFETY: a stale handle only makes the call fail.
        let _ = unsafe { SetForegroundWindow(HWND(open.front as *mut _)) };
    }
}

fn act(slot: Slot) {
    let light = |mode| {
        command::run(Action::Mode(mode), String::new(), TICKET);
    };
    match slot {
        Slot::PlayPause => {
            let _ = island::media(island::Button::Toggle, None);
        }
        Slot::Next => {
            let _ = island::media(island::Button::Next, None);
        }
        Slot::Previous => {
            let _ = island::media(island::Button::Previous, None);
        }
        Slot::VolumeUp => volume(STEP),
        Slot::VolumeDown => volume(-STEP),
        Slot::GameLight => light(Mode::Game),
        Slot::MusicLight => light(Mode::Music),
        Slot::LightOff => light(Mode::Off),
        // Each of these waits until the wheel is off the screen.
        Slot::CommandBar => Timer::single_shot(Duration::from_millis(100), crate::bar::toggle),
        Slot::FindText => island::find_text(),
        Slot::ReadQr => island::read_qr(),
    }
}

fn volume(delta: i32) {
    let spawned = std::thread::Builder::new()
        .name("ring-volume".into())
        .spawn(move || {
            if let Err(e) = island::volume::change(|now| now + delta) {
                eprintln!("Ses değiştirilemedi: {e}");
            }
        });
    if let Err(e) = spawned {
        eprintln!("Ses değiştirilemedi: {e}");
    }
}
