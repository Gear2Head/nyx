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

use crate::ui::{ClipPopup, OcrOverlay, Theme};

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
    popup.on_pick(move |i, plain| seen.borrow_mut().push((i, plain)));
    let looked = Rc::new(RefCell::new(Vec::new()));
    let seen = looked.clone();
    popup.on_look(move |i| seen.borrow_mut().push(i));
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
    screen.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    key(&screen, Key::Return);
    screen.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Shift.into(),
    });
    assert_eq!(*picked.borrow(), vec![(1, false), (1, true)]);

    // Space shows the chosen one large and the arrows go on; the search keeps the keys.
    key(&screen, Key::Space);
    assert!(popup.get_looking());
    popup.set_large("Toplantı yarın saat 14:00'te.\n\n  - Notlar\n  - Sunum".into());
    popup.set_rich(true);
    let looks = draw(&screen, w, h);
    assert_ne!(looks, light);
    save(dir, "popup-look", w, h, &looks);
    key(&screen, Key::DownArrow);
    assert_eq!(*looked.borrow(), vec![1, 2]);
    key(&screen, Key::Escape);
    assert!(!popup.get_looking(), "Esc closes only that");
    screen.dispatch_event(WindowEvent::KeyPressed { text: "a".into() });
    key(&screen, Key::Space);
    assert_eq!(
        (popup.get_query().as_str(), popup.get_looking()),
        ("a ", false)
    );
    popup.invoke_start();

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
}
