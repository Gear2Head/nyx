//! Draws the popup and the screen overlay offscreen. With `CLIP_SHOTS=<folder>` the pictures are
//! saved there as PNG to look at.

use std::{cell::RefCell, fs::File, io::BufWriter, path::Path, rc::Rc};

use slint::{
    ComponentHandle, Image, LogicalPosition, ModelRc, PhysicalSize, PlatformError, Rgba8Pixel,
    SharedPixelBuffer, SharedString, VecModel,
    platform::{
        Key, Platform, PointerEventButton, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel},
    },
};

use crate::ui::{ClipPopup, OcrOverlay, PinWindow, Theme};

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

/// The desktop the popup floats over.
const DESK: Rgb565Pixel = Rgb565Pixel(0x3186);

fn draw(screen: &MinimalSoftwareWindow, w: u32, h: u32) -> Vec<Rgb565Pixel> {
    screen.request_redraw();
    let mut px = vec![DESK; (w * h) as usize];
    let mut drawn = false;
    screen.draw_if_needed(|r| {
        r.render(&mut px, w as usize);
        drawn = true;
    });
    assert!(drawn, "nothing was drawn");
    px
}

fn save(dir: Option<&Path>, name: &str, w: u32, h: u32, px: &[Rgb565Pixel]) {
    let Some(dir) = dir else { return };
    std::fs::create_dir_all(dir).unwrap();
    let rgba: Vec<u8> = px
        .iter()
        .flat_map(|p| [p.red(), p.green(), p.blue(), 255])
        .collect();
    let file = BufWriter::new(File::create(dir.join(format!("{name}.png"))).unwrap());
    let mut e = png::Encoder::new(file, w, h);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().unwrap().write_image_data(&rgba).unwrap();
}

fn key(screen: &MinimalSoftwareWindow, key: Key) {
    let text = SharedString::from(key);
    screen.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    screen.dispatch_event(WindowEvent::KeyReleased { text });
}

fn distinct(px: &[Rgb565Pixel]) -> usize {
    let mut seen: Vec<u16> = px.iter().map(|p| p.0).collect();
    seen.sort_unstable();
    seen.dedup();
    seen.len()
}

#[test]
fn popup_and_overlay_draw_and_answer_keys() {
    let out = std::env::var_os("CLIP_SHOTS").map(std::path::PathBuf::from);
    let dir = out.as_deref();
    let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();

    let (w, h) = (420, 440);
    screen.set_size(PhysicalSize::new(w, h));
    let popup = ClipPopup::new().unwrap();
    let picked = Rc::new(RefCell::new(Vec::new()));
    let seen = picked.clone();
    popup.on_pick(move |i| seen.borrow_mut().push(i));
    popup.show().unwrap();
    popup.invoke_start();

    let empty = draw(&screen, w, h);
    save(dir, "popup-empty-light", w, h, &empty);
    let rows: Vec<SharedString> = [
        "https://lutheus.fun",
        "cargo test --workspace --target-dir target/test",
        "Toplantı yarın saat 14:00'te, Gökhan'ın odasında. Notları unutma, sunum dosyası paylaşılan klasörde duruyor ve son hali bu…",
        "Merhaba Dünya",
        "SELECT * FROM users WHERE id = 42;",
    ]
    .map(SharedString::from)
    .to_vec();
    popup.set_rows(ModelRc::new(VecModel::from(rows)));
    let light = draw(&screen, w, h);
    assert_ne!(light, empty, "rows show");
    save(dir, "popup-light", w, h, &light);

    key(&screen, Key::DownArrow);
    key(&screen, Key::DownArrow);
    key(&screen, Key::UpArrow);
    assert_eq!(popup.get_current(), 1);
    key(&screen, Key::Return);
    assert_eq!(*picked.borrow(), vec![1]);

    popup.global::<Theme>().set_dark(true);
    popup.set_paused(true);
    let dark = draw(&screen, w, h);
    assert!(distinct(&dark) > 4);
    save(dir, "popup-dark-paused", w, h, &dark);
    screen.dispatch_event(WindowEvent::KeyPressed { text: "d".into() });
    assert_eq!(popup.get_query(), "d", "typing goes to the search");
    popup.hide().unwrap();
    drop(popup);

    let (w, h) = (640, 360);
    screen.set_size(PhysicalSize::new(w, h));
    let overlay = OcrOverlay::new().unwrap();
    let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    for (i, p) in picture.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let ink = (y / 12) % 3 == 1 && (x / 6) % 5 != 0;
        *p = if ink {
            Rgba8Pixel::new(30, 30, 30, 255)
        } else {
            Rgba8Pixel::new(235, 238, 242, 255)
        };
    }
    overlay.set_shot(Image::from_rgba8(picture));
    let area = Rc::new(RefCell::new(None));
    let got = area.clone();
    overlay.on_picked(move |x, y, w, h| *got.borrow_mut() = Some([x, y, w, h]));
    overlay.show().unwrap();
    overlay.invoke_start();
    save(dir, "overlay-idle", w, h, &draw(&screen, w, h));
    let at = |x, y| LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    screen.dispatch_event(WindowEvent::PointerMoved {
        position: at(100., 80.),
    });
    screen.dispatch_event(WindowEvent::PointerPressed {
        position: at(100., 80.),
        button,
    });
    screen.dispatch_event(WindowEvent::PointerMoved {
        position: at(420., 200.),
    });
    let dragging = draw(&screen, w, h);
    save(dir, "overlay-drag", w, h, &dragging);
    screen.dispatch_event(WindowEvent::PointerReleased {
        position: at(420., 200.),
        button,
    });
    assert_eq!(*area.borrow(), Some([100., 80., 320., 120.]));

    // For a picture the control under the pointer is offered, and a click takes it.
    overlay.set_picture(true);
    let pointed = Rc::new(RefCell::new(None));
    let got = pointed.clone();
    overlay.on_pointed(move |x, y| *got.borrow_mut() = Some((x, y)));
    screen.dispatch_event(WindowEvent::PointerMoved {
        position: at(200., 90.),
    });
    assert_eq!(*pointed.borrow(), Some((200., 90.)));
    let bare = draw(&screen, w, h);
    // Height, width, x and y.
    overlay.set_control((60., 160., 120., 70.));
    let offered = draw(&screen, w, h);
    save(dir, "overlay-control", w, h, &offered);
    let pixel = |px: &[Rgb565Pixel], x: u32, y: u32| px[(y * w + x) as usize];
    assert_ne!(pixel(&bare, 150, 100), pixel(&offered, 150, 100), "lit");
    assert_eq!(pixel(&bare, 50, 100), pixel(&offered, 50, 100), "beside it");
    overlay.hide().unwrap();

    pinned(&screen, dir);
}

/// The pinned picture draws one to one, tells what is drawn on it, and Esc lets go of the tool
/// before it closes.
fn pinned(screen: &MinimalSoftwareWindow, dir: Option<&Path>) {
    let pin = PinWindow::new().unwrap();
    let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(700, 200);
    for (i, p) in picture.make_mut_slice().iter_mut().enumerate() {
        let red = if i % 2 == 0 { 255 } else { 0 };
        *p = Rgba8Pixel::new(red, 0, 0, 255);
    }
    pin.set_shot(Image::from_rgba8(picture));
    let (w, h) = (700, 244);
    screen.set_size(PhysicalSize::new(w, h));
    let drawn = Rc::new(RefCell::new(Vec::new()));
    let got = drawn.clone();
    pin.on_drawn(move |tool, a, b, c, d| got.borrow_mut().push((tool, [a, b, c, d])));
    let closed = Rc::new(RefCell::new(0));
    let count = closed.clone();
    pin.on_dismiss(move || *count.borrow_mut() += 1);
    pin.show().unwrap();
    pin.invoke_start();
    pin.set_tool(1);
    let px = draw(screen, w, h);
    save(dir, "pin", w, h, &px);
    assert_eq!((px[0].red(), px[1].red()), (255, 0), "no pixel is blended");
    let button = PointerEventButton::Left;
    let at = |x, y| LogicalPosition::new(x, y);
    let position = at(40., 30.);
    screen.dispatch_event(WindowEvent::PointerMoved { position });
    screen.dispatch_event(WindowEvent::PointerPressed { position, button });
    let position = at(200., 120.);
    screen.dispatch_event(WindowEvent::PointerMoved { position });
    save(dir, "pin-arrow", w, h, &draw(screen, w, h));
    screen.dispatch_event(WindowEvent::PointerReleased { position, button });
    assert_eq!(*drawn.borrow(), [(1, [40., 30., 200., 120.])]);
    key(screen, Key::Escape);
    assert_eq!((pin.get_tool(), *closed.borrow()), (0, 0));
    key(screen, Key::Escape);
    assert_eq!(*closed.borrow(), 1);
    // With the keyboard on a button the keys still belong to the picture.
    let undone = Rc::new(RefCell::new(0));
    let count = undone.clone();
    pin.on_undo(move || *count.borrow_mut() += 1);
    key(screen, Key::Tab);
    key(screen, Key::Return);
    assert_eq!(pin.get_tool(), 1, "the first button has the focus");
    key(screen, Key::Tab);
    let text: SharedString = Key::Control.into();
    screen.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    let z: SharedString = "z".into();
    screen.dispatch_event(WindowEvent::KeyPressed { text: z.clone() });
    screen.dispatch_event(WindowEvent::KeyReleased { text: z });
    screen.dispatch_event(WindowEvent::KeyReleased { text });
    assert_eq!(*undone.borrow(), 1);
    key(screen, Key::Escape);
    assert_eq!((pin.get_tool(), *closed.borrow()), (0, 1));
    // Left alone it is only the picture.
    pin.set_active(false);
    screen.set_size(PhysicalSize::new(700, 200));
    save(dir, "pin-alone", 700, 200, &draw(screen, 700, 200));
}
