//! Pictures kept over the other windows, to look at, move and draw on.

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
};

use slint::{
    CloseRequestResponse, ComponentHandle, Image, PhysicalPosition, Rgba8Pixel, SharedPixelBuffer,
    winit_030::{EventResult, WinitWindowAccessor, winit},
};

use crate::{
    board, later,
    mark::{Kind, Mark, Picture},
    ocr::Shot,
    to_front, ui, work_area,
};

/// Writes a picture as a file: over the one named, or as a new one, whose path it answers. Runs on
/// a thread of its own.
pub type Save = fn(&SharedPixelBuffer<Rgba8Pixel>, Option<&Path>) -> Result<PathBuf, String>;

/// The most pinned at once; each keeps its whole picture in memory.
const MAX_PINS: usize = 12;

struct Pin {
    id: u64,
    window: ui::PinWindow,
    picture: RefCell<Picture>,
    /// The file the picture came from or went to. Saving again replaces it, so no older one stays
    /// behind that still shows what a mosaic took away.
    file: RefCell<Option<PathBuf>>,
    /// Changed since the last saving began.
    changed: Cell<bool>,
}

thread_local! {
    static PINS: RefCell<Vec<Rc<Pin>>> = const { RefCell::new(Vec::new()) };
    static NEXT: Cell<u64> = const { Cell::new(0) };
}

/// Pins `shot` where it was taken. `file` is where it was saved already.
pub fn pin(shot: Shot, file: Option<PathBuf>, save: Save) -> Result<(), String> {
    if PINS.with_borrow(Vec::len) >= MAX_PINS {
        return Err("Çok fazla görüntü iğnelendi, önce birini kapat.".into());
    }
    let failed = |e: slint::PlatformError| format!("Görüntü iğnelenemedi: {e}");
    let window = ui::PinWindow::new().map_err(failed)?;
    let id = NEXT.replace(NEXT.get() + 1);
    let scale = window.window().scale_factor();
    let pen = (3.0 * scale).round();
    window.set_pen(pen / scale);
    window.set_shot(Image::from_rgba8(shot.pixels.clone()));
    let bar = (window.get_bar_height() * scale).ceil() as i32;
    let foot = shot.y + shot.height() as i32 + bar;
    let area = work_area((shot.x, shot.y));
    window.set_below(area.is_none_or(|area| foot <= area.bottom));
    bind(&window, id, save);
    window
        .window()
        .set_position(PhysicalPosition::new(shot.x, shot.y));
    let pin = Rc::new(Pin {
        id,
        window: window.clone_strong(),
        picture: RefCell::new(Picture::new(shot.pixels, pen)),
        file: RefCell::new(file),
        changed: Cell::new(false),
    });
    PINS.with_borrow_mut(|pins| pins.push(pin));
    if let Err(e) = window.show() {
        close(id);
        return Err(failed(e));
    }
    later(settle);
    Ok(())
}

/// Windows has made the newest one's window by now.
fn settle() {
    let Some(pin) = PINS.with_borrow(|pins| pins.last().cloned()) else {
        return;
    };
    let window = pin.window.window();
    window.with_winit_window(|w| {
        use winit::platform::windows::WindowExtWindows;
        w.set_skip_taskbar(true);
    });
    // The bar may be wider than the picture; its buttons stay on the monitor.
    let at = window.with_winit_window(|w| w.outer_position().ok());
    if let Some(at) = at.flatten()
        && let Some(area) = work_area((at.x, at.y))
    {
        let x =
            at.x.min(area.right - window.size().width as i32)
                .max(area.left);
        if x < at.x {
            window.set_position(PhysicalPosition::new(x, at.y));
        }
    }
    to_front(window);
    pin.window.invoke_start();
}

fn of(id: u64) -> Option<Rc<Pin>> {
    PINS.with_borrow(|pins| pins.iter().find(|p| p.id == id).cloned())
}

fn close(id: u64) {
    let pin = PINS.with_borrow_mut(|pins| {
        let at = pins.iter().position(|p| p.id == id)?;
        Some(pins.remove(at))
    });
    if let Some(pin) = pin {
        let _ = pin.window.hide();
    }
}

/// Closes all of them, at the end.
pub fn close_all() {
    for pin in PINS.take() {
        let _ = pin.window.hide();
    }
}

fn bind(window: &ui::PinWindow, id: u64, save: Save) {
    // A window is never dropped inside its own callback.
    let leave = move || slint::Timer::single_shot(std::time::Duration::ZERO, move || close(id));
    window.on_dismiss(leave);
    window.window().on_close_requested(move || {
        leave();
        CloseRequestResponse::KeepWindowShown
    });
    window.window().on_winit_window_event(move |_, event| {
        if let winit::event::WindowEvent::Focused(on) = event
            && let Some(pin) = of(id)
        {
            pin.window.set_active(*on);
        }
        EventResult::Propagate
    });
    window.on_move_window(move || {
        if let Some(pin) = of(id) {
            // It only stays where it is when this fails.
            pin.window.window().with_winit_window(|w| w.drag_window());
        }
    });
    window.on_drawn(move |tool, x0, y0, x1, y1| {
        let kind = match tool {
            1 => Kind::Arrow,
            2 => Kind::Frame,
            _ => Kind::Mosaic,
        };
        let mark = Mark {
            kind,
            from: (x0, y0),
            to: (x1, y1),
        };
        if let Some(pin) = of(id)
            && pin.picture.borrow_mut().add(mark)
        {
            pin.redraw();
        }
    });
    window.on_undo(move || {
        if let Some(pin) = of(id)
            && pin.picture.borrow_mut().undo()
        {
            pin.redraw();
        }
    });
    window.on_copy(move || {
        if let Some(pin) = of(id) {
            let done = board::write_picture(&pin.picture.borrow().flat());
            pin.window.set_note(match done {
                Ok(()) => "Kopyalandı.".into(),
                Err(e) => format!("Panoya yazılamadı: {e}").into(),
            });
        }
    });
    window.on_save(move || {
        if let Some(pin) = of(id) {
            pin.save(save);
        }
    });
}

impl Pin {
    fn redraw(&self) {
        let picture = self.picture.borrow();
        self.changed.set(true);
        self.window.set_shot(Image::from_rgba8(picture.flat()));
        self.window.set_marked(picture.marked());
        self.window.set_note("".into());
    }

    fn save(&self, save: Save) {
        if self.window.get_saving() {
            return;
        }
        let (id, flat) = (self.id, self.picture.borrow().flat());
        let file = self.file.borrow().clone();
        self.changed.set(false);
        self.window.set_saving(true);
        self.window.set_note("Kaydediliyor…".into());
        let spawned = std::thread::Builder::new()
            .name("nyx-clip-save".into())
            .spawn(move || {
                let saved = save(&flat, file.as_deref());
                // Fails only when the loop has ended.
                let _ = slint::invoke_from_event_loop(move || told(id, saved));
            });
        if let Err(e) = spawned {
            told(id, Err(e.to_string()));
        }
    }
}

fn told(id: u64, saved: Result<PathBuf, String>) {
    let Some(pin) = of(id) else { return };
    pin.window.set_saving(false);
    pin.window.set_note(match saved {
        Ok(path) => {
            pin.file.replace(Some(path));
            // What was drawn meanwhile, maybe a mosaic, is not in the file.
            if pin.changed.get() {
                "Son çizim kaydedilmedi.".into()
            } else {
                "Kaydedildi.".into()
            }
        }
        Err(e) => e.into(),
    });
}
