//! Draws every state of the island without a screen and writes PNGs when `ISLAND_SHOTS=<folder>`
//! is set. Run: `cargo test -p nyx --features fake-light --target-dir target/test island_shots`.

use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use image::{ImageBuffer, Rgba};
use nyx_bridge::sessions::{Quota, Session, Window};
use nyx_light::ui::{Island, IslandWindow, NyxState, Theme};
use nyx_mate::{MateState, Tier, ui::MateWindow};
use slint::{
    Color, ComponentHandle, Image as SlintImage, LogicalPosition, ModelRc, PhysicalSize,
    PlatformError, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel,
    platform::{
        Platform, WindowAdapter, WindowEvent,
        software_renderer::{
            MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType, TargetPixel,
        },
    },
};

use super::{
    GIRL_SLOT, Reveal, extras, girl,
    girl::Sprite,
    mate::{self, Move},
    spring::{
        ACTIVITY, COMPACT, GREETING, HUD, INFO, MUSIC, MUSIC_LEAN, Motion, NOTCH, NOTCH_LEAN,
        PANEL, PANEL_TALL, PEEK, SHEET, SHEET_TALL, Shape, VOICE,
    },
};

const FORECAST: &str = "Ankara'da bugün parçalı bulutlu, en yüksek 18, en düşük 7 derece. Öğleden sonra hafif yağmur bekleniyor, yağış ihtimali yüzde 60; şemsiyeni almayı unutma. Akşam rüzgâr güneybatıdan saatte 25 kilometre hızla esecek ve gece sis görülebilir. Yarın hava açık, en yüksek 21 derece olacak, hafta sonu ise sıcaklık düşüyor.";
const PAD: f32 = 16.0;
const DARK: [u8; 3] = [0x10, 0x10, 0x14];
const LIGHT: [u8; 3] = [0xD9, 0xDE, 0xE6];

struct Offscreen(Rc<MinimalSoftwareWindow>);

thread_local! {
    static START: Instant = Instant::now();
    /// The time of the animations, for a test that sets it itself.
    static TIME: Cell<Option<Duration>> = const { Cell::new(None) };
}

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }

    fn duration_since_start(&self) -> Duration {
        TIME.get().unwrap_or_else(|| START.with(Instant::elapsed))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Px {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl TargetPixel for Px {
    fn blend(&mut self, c: PremultipliedRgbaColor) {
        let keep = u16::from(255 - c.alpha);
        let mix = |old: u8, new: u8| ((u16::from(old) * keep / 255) as u8).saturating_add(new);
        self.r = mix(self.r, c.red);
        self.g = mix(self.g, c.green);
        self.b = mix(self.b, c.blue);
        self.a = mix(self.a, c.alpha);
    }
    fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }
    fn background() -> Self {
        Self::default()
    }
}

struct Rig {
    screen: Rc<MinimalSoftwareWindow>,
    window: IslandWindow,
    out: PathBuf,
}

/// Puts the crescent where the view of that number has it.
fn place_moon(i: &Island, view: i32) {
    let state = match view {
        3 => super::IslandState::Panel,
        5 => super::IslandState::Live,
        9 => super::IslandState::Greeting,
        _ => super::IslandState::Compact,
    };
    super::put_moon(i, super::moon(state, i.get_girl()));
}

fn outline(s: Shape) -> (f32, f32) {
    super::outline(s)
}

impl Rig {
    fn new(out: PathBuf) -> Self {
        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();
        let rig = Self {
            screen,
            window: IslandWindow::new().unwrap(),
            out,
        };
        rig.window.show().unwrap();
        fill(&rig.island(), true);
        rig
    }

    fn island(&self) -> Island<'_> {
        self.window.global::<Island>()
    }

    fn shape(&self, s: Shape, view: i32) {
        let i = self.island();
        i.set_view(view);
        place_moon(&i, view);
        i.set_box_width(s.width);
        i.set_box_height(s.height);
        i.set_shoulder(s.shoulder);
        i.set_radius(s.radius);
    }

    /// The window's pixels, premultiplied, for a box of `w` × `h` DIP at `scale`.
    fn render(&self, w: f32, h: f32, scale: f32) -> (u32, u32, Vec<Px>) {
        let (pw, ph) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
        self.screen
            .window()
            .dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
            });
        self.screen.set_size(PhysicalSize::new(pw, ph));
        self.screen.request_redraw();
        let mut buf = vec![Px::default(); (pw * ph) as usize];
        let mut drawn = false;
        self.screen.draw_if_needed(|r| {
            r.render(&mut buf, pw as usize);
            drawn = true;
        });
        assert!(drawn, "nothing was drawn");
        (pw, ph, buf)
    }

    fn save(&self, name: &str, w: f32, h: f32, scale: f32, bg: [u8; 3], tag: &str) {
        let (pw, ph, px) = self.render(w, h, scale);
        self.write(name, &[(pw, ph, px)], scale, bg, tag);
    }

    /// Composites windows (stacked top to bottom) over `bg` with padding and writes the PNG.
    fn write(&self, name: &str, wins: &[(u32, u32, Vec<Px>)], scale: f32, bg: [u8; 3], tag: &str) {
        let pad = (PAD * scale) as u32;
        let width = wins.iter().map(|w| w.0).max().unwrap() + 2 * pad;
        let height: u32 = wins.iter().map(|w| w.1 + pad).sum();
        let mut img = ImageBuffer::from_pixel(width, height, Rgba([bg[0], bg[1], bg[2], 255]));
        let mut top = 0;
        for (pw, ph, px) in wins {
            let left = (width - pw) / 2;
            for y in 0..*ph {
                for x in 0..*pw {
                    let p = px[(y * pw + x) as usize];
                    let inv = 255 - u16::from(p.a);
                    let over =
                        |s: u8, b: u8| (u16::from(s) + u16::from(b) * inv / 255).min(255) as u8;
                    img.put_pixel(
                        left + x,
                        top + y,
                        Rgba([over(p.r, bg[0]), over(p.g, bg[1]), over(p.b, bg[2]), 255]),
                    );
                }
            }
            top += ph + pad;
        }
        let file = self.out.join(format!("{name}-{scale}x-{tag}.png"));
        img.save(&file).unwrap();
        println!("{} {}x{}", file.display(), width, height);
    }

    /// The voice pill, as tall as its text.
    fn pill(&self, name: &str) {
        // Without its animations the shot shows where they end.
        self.window.global::<Theme>().set_calm(true);
        self.shape(VOICE, 5);
        let height = self.window.get_pill_height();
        assert!(
            height >= VOICE.height && height + 6.0 <= mate::PILL,
            "{name}: {height}"
        );
        let shape = Shape { height, ..VOICE };
        self.shape(shape, 5);
        let (w, h) = outline(shape);
        self.both(name, w, h);
        self.window.global::<Theme>().set_calm(false);
    }

    fn both(&self, name: &str, w: f32, h: f32) {
        for scale in [1.0, 2.0] {
            self.save(name, w, h, scale, DARK, "dark");
            self.save(name, w, h, scale, LIGHT, "light");
        }
    }

    fn strip(&self, name: &str, frames: &[(Shape, i32, f32)]) {
        for scale in [1.0, 2.0] {
            let wins: Vec<_> = frames
                .iter()
                .map(|&(s, v, content)| {
                    self.shape(s, v);
                    self.island().set_content(content);
                    let (w, h) = outline(s);
                    self.render(w, h, scale)
                })
                .collect();
            self.write(name, &wins, scale, DARK, "dark");
            self.write(name, &wins, scale, LIGHT, "light");
        }
    }
}

fn art() -> SlintImage {
    let mut b = SharedPixelBuffer::<Rgba8Pixel>::new(96, 96);
    for (i, p) in b.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i % 96) as u32, (i / 96) as u32);
        *p = Rgba8Pixel::new(
            (200 - y * 70 / 96) as u8,
            (40 + x * 60 / 96) as u8,
            (50 + y * 40 / 96) as u8,
            255,
        );
    }
    SlintImage::from_rgba8(b)
}

fn fill(i: &Island<'_>, media: bool) {
    i.set_media(media);
    i.set_playing(media);
    i.set_title("Blinding Lights".into());
    i.set_artist("The Weeknd".into());
    i.set_art(art());
    i.set_has_art(true);
    i.set_can_previous(media);
    i.set_can_toggle(media);
    i.set_can_next(media);
    i.set_elapsed("01:24".into());
    i.set_total("03:20".into());
    i.set_progress(0.42);
    i.set_date("Cmt, 19 Aralık".into());
    i.set_week(ModelRc::new(VecModel::from(vec![
        14, 15, 16, 17, 18, 19, 20,
    ])));
    i.set_today(5);
    i.set_clock("21:47".into());
    i.set_cpu("%34".into());
    i.set_cpu_level(0);
    i.set_cpu_share(0.34);
    i.set_ghz("3,9 GHz".into());
    i.set_gpu("%57".into());
    i.set_gpu_level(1);
    i.set_gpu_share(0.57);
    i.set_gpu_temp("54°".into());
    i.set_can_seek(media);
    i.set_ram("%62".into());
    i.set_ram_level(1);
    i.set_ram_share(0.62);
    i.set_ram_detail("9,9/16 GB".into());
    i.set_disk("%91".into());
    i.set_disk_level(2);
    i.set_disk_share(0.91);
    i.set_disk_detail("C: 456/500 GB".into());
    i.set_volume(64);
    i.set_accent(Color::from_rgb_u8(0xE4, 0x5A, 0x6A));
}

#[test]
fn her_voice_shows_on_the_face_over_any_mood_and_the_mood_comes_back() {
    let rig = Rig::new(PathBuf::new());
    rig.window.global::<Theme>().set_calm(true);
    // The pill's face, left of its line, and the panel's, above it.
    let face = |shape: Shape, view, area: [usize; 4], nyx, talking| {
        rig.shape(shape, view);
        let i = rig.island();
        i.set_nyx(nyx);
        i.set_listening(nyx == NyxState::Listening);
        i.set_talking(talking);
        i.set_voice(if talking { 0.8 } else { 0.0 });
        let (w, h) = outline(shape);
        let (width, _, px) = rig.render(w, h, 1.0);
        let [x, y, w, h] = area;
        let x = x + ((width as f32 - shape.width) / 2.0) as usize;
        let rows = (y..y + h).flat_map(|y| &px[y * width as usize + x..][..w]);
        rows.map(|p| [p.r, p.g, p.b, p.a]).collect::<Vec<_>>()
    };
    for (shape, view, area) in [(VOICE, 5, [4, 0, 40, 34]), (PANEL, 3, [336, 0, 168, 92])] {
        let face = |nyx, talking| face(shape, view, area, nyx, talking);
        let speaks = face(NyxState::Speaking, true);
        for mood in [NyxState::Happy, NyxState::Error, NyxState::Listening] {
            let before = face(mood, false);
            assert!(before != speaks, "{view} {mood:?}");
            assert!(face(mood, true) == speaks, "{view} {mood:?} speaks");
            assert!(face(mood, false) == before, "{view} {mood:?} again");
        }
    }
}

#[test]
fn a_new_cover_comes_in_over_the_old_one() {
    let at = |ms| TIME.set(Some(Duration::from_millis(ms)));
    at(0);
    let rig = Rig::new(PathBuf::new());
    let plain = |r, g, b| {
        let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(8, 8);
        buffer.make_mut_slice().fill(Rgba8Pixel::new(r, g, b, 255));
        SlintImage::from_rgba8(buffer)
    };
    let i = rig.island();
    i.set_art(plain(255, 0, 0));
    rig.shape(PANEL, 3);
    let (w, h) = outline(PANEL);
    let cover = || {
        slint::platform::update_timers_and_animations();
        let (width, _, px) = rig.render(w, h, 1.0);
        let left = ((width as f32 - PANEL.width) / 2.0) as usize;
        let p = px[60 * width as usize + left + 64];
        (p.r, p.b)
    };
    assert_eq!(cover(), (255, 0));
    let change = || {
        i.set_old_art(i.get_art());
        i.set_has_old_art(true);
        i.set_art(plain(0, 0, 255));
        i.set_covers(i.get_covers() + 1);
    };
    change();
    let (red, blue) = cover();
    assert!(red > blue, "the old one still shows: {red} {blue}");
    at(125);
    let (less, more) = cover();
    assert!(less < red && more > blue, "half way: {less} {more}");
    at(260);
    assert_eq!(cover(), (0, 255), "the new one alone");

    // Reduced motion cuts.
    rig.window.global::<Theme>().set_calm(true);
    i.set_art(plain(255, 0, 0));
    change();
    assert_eq!(cover(), (0, 255));
}

#[test]
fn reused_buffer_repaints_only_the_changed_shape_and_keeps_the_strip_clear() {
    std::thread::spawn(|| {
        let screen = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
        slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();
        let window = IslandWindow::new().unwrap();
        window.global::<Theme>().set_calm(true);
        window.show().unwrap();
        let (pw, ph) = (
            super::layered::MAX_BOX.0 as u32,
            super::layered::MAX_BOX.1 as u32,
        );
        screen
            .window()
            .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.0 });
        screen.set_size(PhysicalSize::new(pw, ph));

        let set_shape = |s: Shape, view: i32| {
            let i = window.global::<Island>();
            i.set_view(view);
            place_moon(&i, view);
            i.set_box_width(s.width);
            i.set_box_height(s.height);
            i.set_shoulder(s.shoulder);
            i.set_radius(s.radius);
        };
        let mut buf = vec![Px::default(); (pw * ph) as usize];
        let draw = |buf: &mut [Px], stride: u32| {
            slint::platform::update_timers_and_animations();
            let mut size = PhysicalSize::default();
            screen.draw_if_needed(|r| {
                let region = r.render(buf, stride as usize);
                size = region.bounding_box_size();
            });
            size
        };

        set_shape(NOTCH, 0);
        screen.request_redraw();
        let first = draw(&mut buf, pw);
        assert!(first.width > 0 && first.height > 0);
        for (x, y) in [(393, 2), (510, 2), (452, 4)] {
            assert_eq!(
                buf[(y * pw + x) as usize].a,
                255,
                "notch interior opaque at ({x}, {y})"
            );
        }
        for (x, y) in [(392, 2), (511, 2), (452, 5)] {
            let a = buf[(y * pw + x) as usize].a;
            assert!((128..255).contains(&a), "notch edge at ({x}, {y}): {a}");
        }
        assert_eq!(buf[(4 * pw + 391) as usize].a, 0);
        assert_eq!(buf[(4 * pw + 512) as usize].a, 0);
        assert_eq!(buf[(6 * pw + 452) as usize].a, 0);
        for x in 332..386 {
            for y in 0..10 {
                assert_eq!(buf[(y * pw + x) as usize].a, 0, "strip clear at ({x}, {y})");
            }
        }
        for x in 392..512 {
            for y in 7..10 {
                assert_eq!(
                    buf[(y * pw + x) as usize].a,
                    0,
                    "below notch clear at ({x}, {y})"
                );
            }
        }

        screen.request_redraw();
        let idle = draw(&mut buf, pw);
        assert_eq!((idle.width, idle.height), (0, 0));

        set_shape(NOTCH_LEAN, 0);
        let lean = draw(&mut buf, pw);
        assert!(
            lean.width > 0 && lean.width < 200 && lean.height > 0 && lean.height < 20,
            "{lean:?}"
        );

        fill(&window.global::<Island>(), true);
        set_shape(COMPACT, 1);
        let compact = draw(&mut buf, pw);
        assert!(compact.width >= 400 && compact.height >= 42, "{compact:?}");
        assert_eq!(buf[(15 * pw + 253) as usize].a, 255);
        assert_eq!(buf[(15 * pw + 650) as usize].a, 255);
        assert!(buf[(15 * pw + 252) as usize].r > 0x0E);
        assert!(buf[(15 * pw + 651) as usize].r > 0x0E);
        assert!(buf[(15 * pw + 251) as usize].a < 128);
        assert!(buf[(15 * pw + 652) as usize].a < 128);

        set_shape(PANEL, 3);
        let opened = draw(&mut buf, pw);
        assert!(opened.width >= 840 && opened.height >= 136, "{opened:?}");

        set_shape(NOTCH, 0);
        let closed = draw(&mut buf, pw);
        assert!(closed.width >= 840, "{closed:?}");
        for y in 10..ph {
            for x in 0..pw {
                assert_eq!(
                    buf[(y * pw + x) as usize].a,
                    0,
                    "stale panel pixel at ({x}, {y})"
                );
            }
        }

        let (sw, sh) = super::layered::bitmap_size(1.5);
        screen
            .window()
            .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.5 });
        screen.set_size(PhysicalSize::new(sw, sh));
        let mut scaled = vec![Px::default(); (sw * sh) as usize];
        set_shape(COMPACT, 1);
        screen.request_redraw();
        let _ = draw(&mut scaled, sw);
        assert_eq!(scaled[(22 * sw + 380) as usize].a, 255);
        assert_eq!(scaled[(22 * sw + 975) as usize].a, 255);
        assert_eq!(scaled[(22 * sw + 376) as usize].r, 0);
        assert_eq!(scaled[(22 * sw + 979) as usize].r, 0);
        assert!(scaled[(22 * sw + 376) as usize].a < 128);
        assert!(scaled[(22 * sw + 979) as usize].a < 128);
        assert!(scaled[368].r > 0);
        assert!(scaled[987].r > 0);
        assert_eq!(scaled[345].a, 0);
        assert_eq!(scaled[1010].a, 0);
    })
    .join()
    .unwrap();
}

#[test]
fn island_shots() {
    let Some(out) = std::env::var_os("ISLAND_SHOTS").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&out).unwrap();
    let rig = Rig::new(out);

    for (name, shape, view) in [
        ("notch-idle", NOTCH, 0),
        ("notch-lean", NOTCH_LEAN, 0),
        ("music-notch", MUSIC, 4),
        ("music-notch-lean", MUSIC_LEAN, 4),
        ("peek-pill", PEEK, 2),
        ("music-bar", COMPACT, 1),
    ] {
        rig.shape(shape, view);
        let (w, h) = outline(shape);
        rig.both(name, w, h);
    }
    rig.shape(MUSIC, 4);
    let (w, h) = outline(MUSIC);
    rig.island().set_level(0.8);
    rig.island().set_tick(5.0);
    rig.both("music-notch-loud", w, h);
    rig.island().set_level(-1.0);
    rig.island().set_playing(false);
    rig.both("music-notch-paused", w, h);
    rig.island().set_playing(true);

    // What the closed island tells: the clock with a song, the quota known and not, the focus timer.
    let (w, h) = outline(INFO);
    for (name, media, kind, text, percent, tone) in [
        ("info-clock", true, 1, "21:47", -1, -1),
        ("info-quota", false, 2, "", 77, 0),
        ("info-quota-low", true, 2, "", 4, 2),
        ("info-quota-unknown", false, 2, "", -1, -1),
        ("info-focus", false, 3, "24:10", -1, -1),
        ("info-break", true, 4, "04:59", -1, -1),
    ] {
        rig.shape(INFO, 10);
        let i = rig.island();
        i.set_media(media);
        i.set_info_kind(kind);
        i.set_info_text(text.into());
        i.set_info_percent(percent);
        i.set_info_tone(tone);
        rig.both(name, w, h);
    }
    rig.island().set_media(true);
    rig.shape(PANEL, 3);
    let (w, h) = outline(PANEL);
    rig.island().set_pinned(true);
    rig.both("panel-pinned", w, h);
    rig.island().set_pinned(false);

    // Nyx's voice pill while the island is closed, and the same moments in the panel.
    let (vw, vh) = outline(VOICE);
    let (pw, ph) = outline(PANEL);
    for (name, state, line) in [
        ("listening", NyxState::Listening, "Dinliyorum…"),
        ("thinking", NyxState::Thinking, "Düşünüyorum…"),
        ("happy", NyxState::Happy, "Işıklar açıldı."),
        ("talking", NyxState::Happy, "Işıklar açıldı."),
        (
            "error",
            NyxState::Error,
            "Kübra kapalı; Ayarlar > Sistem'den aç.",
        ),
        (
            "long",
            NyxState::Error,
            "Bağlı ışık yok, komut gönderilmedi. Önce ışığını bağla.",
        ),
        ("very-long", NyxState::Happy, FORECAST),
    ] {
        let i = rig.island();
        i.set_nyx(state);
        i.set_listening(state == NyxState::Listening);
        i.set_mic_level(if state == NyxState::Listening {
            0.7
        } else {
            -1.0
        });
        i.set_line(line.into());
        i.set_typed(if state == NyxState::Thinking {
            line.trim_end_matches('…').into()
        } else {
            line.into()
        });
        i.set_tick(40.0);
        i.set_talking(name == "talking");
        i.set_voice(if name == "talking" { 0.8 } else { 0.0 });
        rig.pill(&format!("voice-pill-{name}"));
        rig.shape(PANEL, 3);
        rig.both(&format!("voice-panel-{name}"), pw, ph);
    }
    // Listening in a quiet room: the bars lie almost flat.
    let i = rig.island();
    i.set_nyx(NyxState::Listening);
    i.set_listening(true);
    i.set_line("Dinliyorum…".into());
    i.set_typed("Dinliyorum…".into());
    i.set_mic_level(0.05);
    rig.shape(VOICE, 5);
    rig.both("voice-pill-listening-quiet", vw, vh);
    rig.shape(PANEL, 3);
    rig.both("voice-panel-listening-quiet", pw, ph);
    i.set_mic_level(-1.0);
    i.set_nyx(NyxState::Idle);
    i.set_listening(false);
    i.set_line("".into());

    // Kübra's approval sheet: waiting with İptal on the keyboard, held halfway on Onayla, a long
    // text, and the countdown before a shutdown.
    let (sw, sh) = outline(SHEET);
    rig.shape(SHEET, 7);
    let i = rig.island();
    i.set_ask_text("«Raporlar\\eski-yedek.zip» kalıcı olarak silinecek.".into());
    i.set_ask_left(58);
    rig.both("kubra-sheet", sw, sh);
    // On its way in: the parts come one after the other.
    rig.island().set_entered(0.12);
    rig.both("kubra-sheet-coming", sw, sh);
    rig.island().set_entered(1.0);
    i.set_ask_held(0.55);
    i.set_ask_focus(1);
    i.set_ask_left(41);
    rig.both("kubra-sheet-held", sw, sh);
    i.set_ask_held(0.0);
    i.set_ask_focus(0);
    i.set_ask_text(
        "«Lutheus Manage\\Araçlar\\çok uzun adlı bir yedekleme ve eşitleme programı.exe» programı çalıştırılacak.".into(),
    );
    rig.both("kubra-sheet-long", sw, sh);
    i.set_ask_countdown(true);
    i.set_ask_left(7);
    i.set_ask_text("Bilgisayar 10 saniyelik geri sayımdan sonra kapanacak. Durdurmak için İptal, Esc ya da \"iptal\".".into());
    rig.both("kubra-countdown", sw, sh);
    i.set_ask_countdown(false);

    // The screen agent: its step and progress in the voice pill with the stop hint, and its
    // approval on the same sheet.
    i.set_ask_title("EKRAN · ONAY".into());
    i.set_ask_text("\"Adsız - Not Defteri\" penceresine tıklayıp yazsın mı? Bu pencere için bir daha sorulmaz.".into());
    i.set_ask_left(52);
    rig.both("screen-sheet", sw, sh);

    // A coding agent's: a command longer than the sheet, before and after its end was shown,
    // folded, and a question that takes several answers.
    let (tw, th) = outline(SHEET_TALL);
    rig.shape(SHEET_TALL, 7);
    let i = rig.island();
    i.set_ask_tall(true);
    i.set_ask_folds(true);
    i.set_ask_scrolls(true);
    i.set_ask_unread(true);
    i.set_ask_no("Reddet".into());
    i.set_ask_title("AJAN · ONAY · 1–7/12 · +2 sırada".into());
    let lines: Vec<String> = (1..=6)
        .map(|n| format!("cargo test -p sandık-{n} ⏎"))
        .collect();
    i.set_ask_text(format!("nyx · Bash\n{}", lines.join("\n")).into());
    rig.both("agent-sheet-long", tw, th);
    i.set_ask_unread(false);
    i.set_ask_title("AJAN · ONAY · 6–12/12 · +2 sırada".into());
    rig.both("agent-sheet-read", tw, th);
    i.set_ask_scrolls(false);
    i.set_ask_send(true);
    i.set_ask_no("Terminalde".into());
    i.set_ask_title("AJAN · SORU · nyx".into());
    i.set_ask_text("Hangi testler çalışsın?".into());
    let options = [
        "[x] Birim",
        "[ ] Bütünleşik",
        "[x] Arayüz — ekran görüntüleri",
        "[ ] Hepsi",
    ];
    let options: Vec<SharedString> = options.iter().map(|&o| o.into()).collect();
    i.set_ask_options(ModelRc::new(VecModel::from(options)));
    rig.both("agent-question-multi", tw, th);
    i.set_ask_options(ModelRc::default());
    i.set_ask_send(false);
    i.set_ask_folded(true);
    let (fw, fh) = outline(ACTIVITY);
    rig.shape(ACTIVITY, 7);
    rig.both("agent-sheet-folded", fw, fh);
    let i = rig.island();
    i.set_ask_folded(false);
    i.set_ask_folds(false);
    i.set_ask_tall(false);
    i.set_ask_no("İptal".into());
    i.set_ask_title("KÜBRA · ONAY".into());
    for (name, line, share) in [
        ("loading", "Model yükleniyor…", 0.0),
        ("step", "2/15 · aç: Not Defteri", 2.0 / 15.0),
        ("late", "9/15 · yaz \"Merhaba, bu bir deneme metni\"", 0.6),
    ] {
        i.set_nyx(NyxState::Thinking);
        i.set_line(line.into());
        i.set_task(share);
        i.set_tick(40.0);
        rig.shape(VOICE, 5);
        rig.both(&format!("screen-pill-{name}"), vw, vh);
    }
    i.set_task(-1.0);
    i.set_nyx(NyxState::Idle);
    i.set_line("".into());

    rig.shape(COMPACT, 1);
    let (w, h) = outline(COMPACT);
    rig.island().set_playing(false);
    rig.both("music-bar-paused", w, h);
    rig.island().set_playing(true);

    rig.shape(PANEL, 3);
    let (w, h) = outline(PANEL);
    rig.both("panel", w, h);
    // On its way in: the parts come one after the other.
    rig.island().set_entered(0.12);
    rig.both("panel-coming", w, h);
    rig.island().set_entered(1.0);
    rig.island().set_playing(false);
    rig.both("panel-paused", w, h);
    rig.island().set_playing(true);
    fill(&rig.island(), false);
    rig.island().set_has_art(false);
    rig.both("panel-no-media", w, h);
    fill(&rig.island(), true);
    rig.shape(PANEL_TALL, 3);
    rig.island().set_details(true);
    rig.island().set_band(1);
    let (tw, th) = outline(PANEL_TALL);
    rig.both("panel-details", tw, th);
    // The mixer in the same band: a few apps, one muted, then none.
    rig.island().set_mixer(true);
    rig.island().set_band(2);
    let apps: Vec<(bool, SharedString, i32)> = [
        (false, "Spotify", 72),
        (false, "Chrome", 40),
        (true, "Discord", 55),
        (false, "Sistem sesleri", 100),
        (false, "Çok uzun adlı bir oyun penceresi", 18),
    ]
    .into_iter()
    .map(|(m, n, p)| (m, n.into(), p))
    .collect();
    rig.island().set_apps(ModelRc::new(VecModel::from(apps)));
    rig.both("panel-mixer", tw, th);
    // The same with the programs' own icons, read from Windows' files; the system sounds have none.
    let icons: Vec<SlintImage> = [
        r"C:\Windows\explorer.exe",
        r"C:\Windows\System32\notepad.exe",
        r"C:\Windows\System32\mspaint.exe",
        "",
        r"C:\Windows\System32\cmd.exe",
    ]
    .into_iter()
    .map(|path| {
        super::mixer::extract_icon(path)
            .ok()
            .flatten()
            .as_deref()
            .map(super::icon_image)
            .unwrap_or_default()
    })
    .collect();
    assert!(icons[0].size().width > 0, "explorer.exe has an icon");
    rig.island()
        .set_app_icons(ModelRc::new(VecModel::from(icons)));
    rig.both("panel-mixer-icons", tw, th);
    rig.island()
        .set_app_icons(ModelRc::new(VecModel::from(Vec::new())));
    rig.island()
        .set_apps(ModelRc::new(VecModel::from(Vec::new())));
    rig.both("panel-mixer-empty", tw, th);
    rig.island().set_mixer(false);

    let base_now = 1_700_000_000_u64;
    rig.island().set_agents_shown(true);
    rig.island().set_band(6);
    extras::show_agents(&rig.island(), &[], Quota::default(), base_now);
    rig.both("panel-agents-empty", tw, th);

    let active_sessions = vec![
        Session {
            id: "1".into(),
            cwd: r"C:\Projects\handy-docs".into(),
            state: "boşta",
            ..Session::default()
        },
        Session {
            id: "2".into(),
            cwd: r"C:\Projects\nyx-bridge".into(),
            state: "çalışıyor",
            ..Session::default()
        },
        Session {
            id: "3".into(),
            cwd: r"C:\Projects\nyx".into(),
            state: "onay bekliyor",
            ..Session::default()
        },
        Session {
            id: "4".into(),
            cwd: r"C:\Projects\cok-uzun-adli-bir-ajan-projesi-worktree".into(),
            state: "çalışıyor",
            ..Session::default()
        },
    ];
    let active_quota = Quota {
        five_hour: Some(Window {
            used: 23.0,
            resets_at: base_now + 2 * 3600 + 14 * 60,
        }),
        seven_day: Some(Window {
            used: 64.0,
            resets_at: base_now + 3 * 86_400 + 4 * 3600,
        }),
    };
    extras::show_agents(&rig.island(), &active_sessions, active_quota, base_now);
    rig.both("panel-agents", tw, th);

    let mut overflow_sessions = active_sessions.clone();
    overflow_sessions.push(Session {
        id: "5".into(),
        cwd: r"C:\Projects\lantern-core".into(),
        state: "onay bekliyor",
        ..Session::default()
    });
    overflow_sessions.push(Session {
        id: "6".into(),
        cwd: r"C:\Projects\mate-sprites".into(),
        state: "boşta",
        ..Session::default()
    });
    let critical_quota = Quota {
        five_hour: Some(Window {
            used: 91.0,
            resets_at: base_now + 42 * 60,
        }),
        seven_day: Some(Window {
            used: 58.0,
            resets_at: base_now + 86_400 + 6 * 3600,
        }),
    };
    extras::show_agents(&rig.island(), &overflow_sessions, critical_quota, base_now);
    rig.both("panel-agents-critical", tw, th);
    rig.island().set_countdown(0.6);
    rig.both("panel-agents-countdown", tw, th);
    rig.island().set_countdown(0.0);

    rig.island().set_agents_shown(false);
    rig.island().set_details(false);
    rig.island().set_band(0);
    rig.shape(PANEL, 3);
    rig.both("panel-agents-pill", w, h);
    extras::show_agents(&rig.island(), &[], Quota::default(), base_now);

    // The volume and the brightness for a moment after they change.
    rig.shape(HUD, 6);
    let (hw, hh) = outline(HUD);
    for (name, kind, level, muted) in [
        ("hud-volume", 0, 64, false),
        ("hud-volume-muted", 0, 64, true),
        ("hud-brightness", 1, 40, false),
        ("hud-agent-done", 3, 0, false),
        ("hud-agent-failed", 4, 0, false),
    ] {
        let i = rig.island();
        i.set_hud_name("Codex · uzun-adli-bir-proje".into());
        i.set_hud_kind(kind);
        i.set_hud_level(level);
        i.set_hud_muted(muted);
        rig.both(name, hw, hh);
    }
    rig.shape(PANEL, 3);

    // The mascot alone at 8x: panel x 356..484, y 0..116.
    let mascot = |name: &str| {
        // The light behind it fades from one colour to the next.
        rig.render(w, h, 1.0);
        std::thread::sleep(Duration::from_millis(320));
        slint::platform::update_timers_and_animations();
        rig.both(&format!("panel-mascot-{name}"), w, h);
        let (pw, _, px) = rig.render(w, h, 8.0);
        let s = 8u32;
        let (x0, y0, cw, ch) = (
            ((w - PANEL.width) / 2.0 + 356.0) as u32 * s,
            0,
            128 * s,
            116 * s,
        );
        let crop: Vec<Px> = (0..ch)
            .flat_map(|y| (0..cw).map(move |x| (x, y)))
            .map(|(x, y)| px[((y0 + y) * pw + x0 + x) as usize])
            .collect();
        for (tag, bg) in [("dark", DARK), ("light", LIGHT)] {
            rig.write(
                &format!("mascot-{name}"),
                &[(cw, ch, crop.clone())],
                8.0,
                bg,
                tag,
            );
        }
    };
    let states = [
        ("idle", NyxState::Idle, false, false, false, 0.0),
        ("idle-blink", NyxState::Idle, true, false, false, 0.0),
        ("listening", NyxState::Listening, false, true, false, 0.0),
        ("thinking", NyxState::Thinking, false, false, false, 0.0),
        ("speaking", NyxState::Speaking, false, false, false, 0.8),
        ("sleeping", NyxState::Idle, false, false, true, 0.0),
        ("happy", NyxState::Happy, false, false, false, 0.0),
        ("error", NyxState::Error, false, false, false, 0.0),
    ];
    for (name, state, blink, listening, drowsy, voice) in states {
        let i = rig.island();
        i.set_nyx(state);
        i.set_blink(blink);
        i.set_listening(listening);
        i.set_drowsy(drowsy);
        i.set_voice(voice);
        i.set_tick(40.0);
        mascot(name);
    }
    let i = rig.island();
    i.set_nyx(NyxState::Idle);
    i.set_blink(false);
    i.set_listening(false);
    i.set_drowsy(false);
    i.set_voice(0.0);

    for (name, agents, dizzy, gaze) in [
        ("agent-waits", 2, false, (0.0, 0.0)),
        ("agent-works", 1, false, (0.0, 0.0)),
        ("dizzy", 0, true, (0.0, 0.0)),
        ("looks-left", 0, false, (-1.0, 0.4)),
        ("looks-right", 0, false, (1.0, 1.0)),
    ] {
        i.set_agents_kind(agents);
        i.set_dizzy(dizzy);
        i.set_gaze_x(gaze.0);
        i.set_gaze_y(gaze.1);
        mascot(name);
    }
    i.set_gaze_x(0.0);
    i.set_gaze_y(0.0);
    i.set_jump_at(40.0);
    for (name, tick) in [("squeezed", 41.3), ("stretched", 43.4)] {
        i.set_tick(tick);
        mascot(name);
    }
    i.set_jump_at(-100.0);

    // The pointer comes onto Nyx: a blink, then it looks up; a click makes it jump.
    let centre = LogicalPosition::new((w - PANEL.width) / 2.0 + 420.0, 50.0);
    i.set_tick(100.0);
    rig.screen
        .window()
        .dispatch_event(WindowEvent::PointerMoved { position: centre });
    mascot("hover-blink");
    i.set_tick(104.0);
    mascot("hover-look");
    rig.screen
        .window()
        .dispatch_event(WindowEvent::PointerPressed {
            position: centre,
            button: slint::platform::PointerEventButton::Left,
        });
    rig.screen
        .window()
        .dispatch_event(WindowEvent::PointerReleased {
            position: centre,
            button: slint::platform::PointerEventButton::Left,
        });
    i.set_tick(107.0);
    mascot("surprised");
    rig.screen
        .window()
        .dispatch_event(WindowEvent::PointerExited);
    i.set_tick(200.0);

    // The girl skin in the panel, at the tier each scale picks.
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let (tier, k) = girl::tier(GIRL_SLOT, scale);
        for (name, nyx, listening, drowsy) in [
            ("idle", NyxState::Idle, false, false),
            ("listening", NyxState::Idle, true, false),
            ("thinking", NyxState::Thinking, false, false),
            ("speaking", NyxState::Speaking, false, false),
            ("happy", NyxState::Happy, false, false),
            ("error", NyxState::Error, false, false),
            ("sleeping", NyxState::Idle, false, true),
        ] {
            i.set_nyx(nyx);
            i.set_listening(listening);
            i.set_drowsy(drowsy);
            i.set_line("".into());
            let state = girl::clip(girl::mood(nyx, listening, drowsy));
            let (sprite, sheet) = Sprite::new(tier, state, Instant::now()).unwrap();
            i.set_girl_scale(k as i32);
            super::wear(&i, &sprite, Some(sheet));
            place_moon(&i, 3);
            let file = format!("girl-panel-{name}-{}", tier.size());
            rig.save(&file, w, h, scale, DARK, "dark");
            rig.save(&file, w, h, scale, LIGHT, "light");
        }
    }
    i.set_girl(false);
    place_moon(&i, 3);
    i.set_nyx(NyxState::Idle);
    i.set_listening(false);
    i.set_drowsy(false);

    // Springs stepped at 60 Hz as the island does, the content fading as it would.
    let times = |from: Shape, to: Shape, open: bool, out: bool| {
        let mut m = Motion::at(from);
        m.aim(to, open);
        let t0 = Instant::now();
        let mut reveal = Some(if out {
            Reveal::Out {
                start: t0,
                next: 0,
                from: 1.0,
            }
        } else {
            Reveal::Wait
        });
        let mut content = if out { 1.0 } else { 0.0 };
        let mut all = vec![(m.shape(), content)];
        let mut ms = vec![0u32];
        let mut t = 0;
        while m.advance(Duration::from_micros(16_667)) || reveal.is_some() {
            t += 1;
            if let Some(r) = reveal {
                let wide = super::ready(m.shape().width, to.width);
                let (next, c, _) = r.advance(t0 + Duration::from_micros(16_667 * t), wide);
                reveal = next;
                content = c;
            }
            all.push((m.shape(), content));
            ms.push((t * 1000 / 60) as u32);
        }
        (all, ms)
    };
    for (name, from, to, view, open, out) in [
        ("open-panel", NOTCH, PANEL, 3, true, false),
        ("music-bar-appears", NOTCH, COMPACT, 1, true, false),
        ("close-panel", PANEL, NOTCH, 3, false, true),
    ] {
        let (all, ms) = times(from, to, open, out);
        let picks: Vec<usize> = (0..10).map(|k| k * (all.len() - 1) / 9).collect();
        println!(
            "{name}: frames {} of {}, ms {:?}",
            picks.len(),
            all.len(),
            picks.iter().map(|&p| ms[p]).collect::<Vec<_>>()
        );
        let frames: Vec<_> = picks.iter().map(|&p| (all[p].0, view, all[p].1)).collect();
        rig.strip(&format!("{name}-strip"), &frames);
    }

    // The desktop mate's window: her moments with their bubbles, and her fall.
    let desk = MateWindow::new().unwrap();
    desk.show().unwrap();
    let (dw, dh) = mate::SIZE;
    desk.set_calm(true);
    desk.set_ceiling(mate::PILL);
    let heard = "Işıkları mavi yap";
    let long = "Salondaki ışıkları yavaşça mora çevirip parlaklığı yüzde kırka indir ve müziği biraz aç lütfen hemen şimdi";
    for scale in [1.0f32, 1.25, 1.5] {
        let moments: [(&str, MateState, &str, &str, f32); 8] = [
            ("listening", MateState::Listening, "", "Dinliyorum…", 0.0),
            ("thinking", MateState::Thinking, heard, "Düşünüyorum…", 0.0),
            (
                "happy",
                MateState::Playful,
                heard,
                "Işıklar maviye döndü.",
                0.0,
            ),
            (
                "error",
                MateState::Surprised,
                "nabıyon",
                "Anlamadım: «nabıyon»",
                0.0,
            ),
            ("long", MateState::Talking, heard, long, 0.0),
            ("very-long", MateState::Talking, long, FORECAST, 0.0),
            (
                "falling",
                MateState::Surprised,
                "",
                "",
                mate::lift(Move::Fall, mate::FALL / 3, dh).0,
            ),
            (
                "bounce",
                MateState::Surprised,
                "",
                "",
                mate::lift(Move::Fall, mate::FALL * 17 / 20, dh).0,
            ),
        ];
        for (name, state, said, reply, lift) in moments {
            let (sprite, sheet) = Sprite::new(Tier::S64, state, Instant::now()).unwrap();
            mate::fit(&desk, &sprite, scale);
            desk.set_sheet(sheet);
            desk.set_overlay(state.overlay().into());
            desk.set_anchors(sprite.manifest().clip(state).anchors().into());
            let columns = mate::columns(scale);
            desk.set_user_text(mate::wrap(&mate::cut(said, mate::MAX_SAID), columns).into());
            let reply = match state {
                MateState::Thinking => reply.trim_end_matches('…'),
                _ => reply,
            };
            desk.set_reply_text(mate::wrap(&mate::cut(reply, mate::MAX_REPLY), columns).into());
            desk.set_thinking(state == MateState::Thinking);
            desk.set_drop(-lift);
            rig.save(&format!("desk-mate-{name}"), dw, dh, scale, DARK, "dark");
            rig.save(&format!("desk-mate-{name}"), dw, dh, scale, LIGHT, "light");
        }
    }

    // An answer grows from one line to four and goes, with the animations on.
    desk.set_calm(false);
    desk.set_user_text("".into());
    desk.set_reply_text("Işıklar".into());
    rig.render(dw, dh, 1.0);
    std::thread::sleep(Duration::from_millis(200));
    let mut frames = Vec::new();
    // An animation starts at the last tick.
    slint::platform::update_timers_and_animations();
    for text in ["Işıklar\nmaviye\ndöndü ve\nkısıldı", ""] {
        desk.set_reply_text(text.into());
        for _ in 0..5 {
            slint::platform::update_timers_and_animations();
            frames.push(rig.render(dw, dh, 1.0));
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    let top =
        |(w, _, px): &(u32, u32, Vec<Px>)| px.iter().position(|p| p.a > 0).unwrap() as u32 / w;
    let tops: Vec<u32> = frames.iter().map(top).collect();
    assert!(
        tops[0] > tops[4] && tops[..5].is_sorted_by(|a, b| a >= b),
        "{tops:?}"
    );
    assert!(tops[9] > tops[5] && tops[5..].is_sorted(), "{tops:?}");
    assert!(
        tops[1..4]
            .iter()
            .any(|t| (tops[4] + 1..tops[0]).contains(t)),
        "{tops:?}"
    );
    println!("bubble tops {tops:?}");
}

#[test]
fn agents_band_renders_quota_tiers_sessions_and_calm_pulse() {
    let rig = Rig::new(PathBuf::new());
    rig.window.global::<Theme>().set_calm(true);
    let (tw, th) = outline(PANEL_TALL);
    let base_now = 1_700_000_000_u64;

    let slice = |px: &[Px], stride: u32, area: [usize; 4]| -> Vec<[u8; 4]> {
        let [x, y, w, h] = area;
        let x0 = x + ((tw - PANEL_TALL.width) / 2.0) as usize;
        (y..y + h)
            .flat_map(|row| &px[row * stride as usize + x0..][..w])
            .map(|p| [p.r, p.g, p.b, p.a])
            .collect()
    };

    rig.shape(PANEL_TALL, 3);
    let i = rig.island();
    i.set_details(true);
    i.set_agents_shown(true);
    i.set_band(6);
    extras::show_agents(&i, &[], Quota::default(), base_now);
    let (pw, _, empty_px) = rig.render(tw, th, 1.0);
    let empty_left = slice(&empty_px, pw, [20, 132, 292, 68]);
    let empty_right = slice(&empty_px, pw, [340, 132, 480, 68]);
    let empty_pill = slice(&empty_px, pw, [664, 108, 122, 18]);

    let sessions = vec![
        Session {
            id: "1".into(),
            cwd: r"C:\Projects\idle-one".into(),
            state: "boşta",
            ..Session::default()
        },
        Session {
            id: "2".into(),
            cwd: r"C:\Projects\work-one".into(),
            state: "çalışıyor",
            ..Session::default()
        },
        Session {
            id: "3".into(),
            cwd: r"C:\Projects\wait-one".into(),
            state: "onay bekliyor",
            ..Session::default()
        },
        Session {
            id: "4".into(),
            cwd: r"C:\Projects\work-two".into(),
            state: "çalışıyor",
            ..Session::default()
        },
        Session {
            id: "5".into(),
            cwd: r"C:\Projects\idle-two".into(),
            state: "boşta",
            ..Session::default()
        },
    ];
    let quota = Quota {
        five_hour: Some(Window {
            used: 28.0,
            resets_at: base_now + 3900,
        }),
        seven_day: Some(Window {
            used: 85.0,
            resets_at: base_now + 180_000,
        }),
    };
    extras::show_agents(&i, &sessions, quota, base_now);
    i.set_tick(0.0);
    let (_, _, active_t0) = rig.render(tw, th, 1.0);
    assert_ne!(empty_left, slice(&active_t0, pw, [20, 132, 292, 68]));
    assert_ne!(empty_right, slice(&active_t0, pw, [340, 132, 480, 68]));
    assert_ne!(empty_pill, slice(&active_t0, pw, [664, 108, 122, 18]));

    let has_green = slice(&active_t0, pw, [20, 132, 292, 30])
        .iter()
        .any(|&[r, g, b, _]| g > 180 && g.saturating_sub(r) > 80 && b > 100);
    let has_red = slice(&active_t0, pw, [20, 164, 292, 34])
        .iter()
        .any(|&[r, g, _, _]| r > 200 && r.saturating_sub(g) > 80);
    assert!(has_green && has_red);

    i.set_tick(6.0);
    let (_, _, calm_t6) = rig.render(tw, th, 1.0);
    assert_eq!(
        slice(&active_t0, pw, [340, 136, 24, 28]),
        slice(&calm_t6, pw, [340, 136, 24, 28])
    );

    rig.window.global::<Theme>().set_calm(false);
    i.set_tick(0.0);
    let (_, _, live_t0) = rig.render(tw, th, 1.0);
    i.set_tick(18.0);
    let (_, _, live_t18) = rig.render(tw, th, 1.0);
    assert_ne!(
        slice(&live_t0, pw, [340, 136, 24, 28]),
        slice(&live_t18, pw, [340, 136, 24, 28])
    );

    // Between two of the old whole steps the picture moves too, and the countdown ends unseen.
    i.set_tick(3.0);
    let (_, _, live_whole) = rig.render(tw, th, 1.0);
    i.set_tick(3.5);
    let (_, _, live_half) = rig.render(tw, th, 1.0);
    assert_ne!(live_whole, live_half);
    i.set_countdown(1.0);
    let (_, _, counting) = rig.render(tw, th, 1.0);
    let line = [340, PANEL_TALL.height as usize - 4, 160, 2];
    assert!(
        slice(&counting, pw, line)
            .iter()
            .all(|p| p[0] > 80 && p[3] == 255)
    );
    i.set_countdown(0.0);
    assert_eq!(live_half, rig.render(tw, th, 1.0).2);
}

#[test]
fn the_agents_band_draws_why_there_is_no_quota_and_the_line_under_the_bars() {
    let out = std::env::var_os("ISLAND_SHOTS").map(PathBuf::from);
    let rig = Rig::new(out.clone().unwrap_or_default());
    let (tw, th) = outline(PANEL_TALL);
    rig.shape(PANEL_TALL, 3);
    let i = rig.island();
    i.set_details(true);
    i.set_agents_shown(true);
    i.set_band(6);
    let now = 1_700_000_000_u64;
    let look = |name: &str| {
        if out.is_some() {
            rig.both(name, tw, th);
        }
        rig.render(tw, th, 1.0).2
    };
    extras::show_agents(&i, &[], Quota::default(), now);
    let waiting = look("panel-agents-waiting");
    i.set_quota_state(
        "Claude Code Nyx'e bağlı değil. Bağlarsan kalan kota çalışırken kendiliğinden gelir."
            .into(),
    );
    i.set_quota_line("Agy bilgi vermiyor".into());
    let told = look("panel-agents-told");
    assert_ne!(waiting, told);
    i.set_can_connect(true);
    assert_ne!(told, look("panel-agents-offline"));

    let quota = Quota {
        five_hour: Some(Window {
            used: 23.0,
            resets_at: now + 2 * 3600 + 14 * 60,
        }),
        seven_day: Some(Window {
            used: 0.0,
            resets_at: now + 6 * 86_400 + 23 * 3600,
        }),
    };
    let session = Session {
        id: "1".into(),
        cwd: r"C:\Projects\nyx".into(),
        state: "boşta",
        ..Session::default()
    };
    extras::show_agents(&i, &[session], quota, now);
    let bars = look("panel-agents-bars");
    i.set_quota_line("Claude 3 dk önce · Agy: %80 kaldı (5 saat, gemini)".into());
    assert_ne!(bars, look("panel-agents-line"));
}

#[test]
fn the_crescent_looks_reacts_and_rests_still_for_reduced_motion() {
    let rig = Rig::new(PathBuf::new());
    let (w, h) = outline(PANEL);
    rig.shape(PANEL, 3);
    let i = rig.island();
    let shot = |tick: f32| {
        i.set_tick(tick);
        rig.render(w, h, 1.0).2
    };
    let at_rest = shot(20.0);
    type Change = fn(&Island<'_>, bool);
    let changes: [(&str, Change); 4] = [
        ("look", |i, on| i.set_gaze_x(if on { 1.0 } else { 0.0 })),
        ("dizzy", |i, on| i.set_dizzy(on)),
        ("waiting agent", |i, on| {
            i.set_agents_kind(if on { 2 } else { 0 })
        }),
        ("squeeze", |i, on| {
            i.set_jump_at(if on { 19.0 } else { -100.0 })
        }),
    ];
    for calm in [false, true] {
        rig.window.global::<Theme>().set_calm(calm);
        let before = shot(20.0);
        for (name, change) in changes {
            change(&i, true);
            let changed = shot(20.0);
            // Reduced motion shows every state, but squeezes nothing and moves nothing.
            assert_eq!(changed == before, calm && name == "squeeze", "{name}");
            if calm {
                assert_eq!(changed, shot(27.3), "{name} rests");
            }
            change(&i, false);
            assert_eq!(shot(20.0), before, "{name} leaves nothing behind");
        }
    }
    rig.window.global::<Theme>().set_calm(false);
    assert_eq!(shot(20.0), at_rest);
}

#[test]
fn the_last_of_seven_lines_shows_whatever_is_written_above_it() {
    let rig = Rig::new(PathBuf::new());
    rig.shape(SHEET_TALL, 7);
    let i = rig.island();
    i.set_ask_tall(true);
    let (w, h) = outline(SHEET_TALL);
    let shot = |line: &str, last: &str| {
        i.set_ask_text(format!("{}{last}", format!("{line}\n").repeat(6)).into());
        rig.render(w, h, 1.0).2
    };
    for line in [
        "ls ⏎",
        "漢字かな",
        "한국어",
        "🙂🙂",
        "ไทยที่ผู้",
        "हिन्दी",
        "عربي",
    ] {
        assert!(shot(line, "rm -rf son") != shot(line, ""), "{line}");
    }
}

#[test]
fn the_greeting_wakes_lights_the_edge_and_leaves_it_dark() {
    let out = std::env::var_os("ISLAND_SHOTS")
        .filter(|out| !out.is_empty())
        .map(PathBuf::from);
    let rig = Rig::new(out.clone().unwrap_or_default());
    let (w, h) = outline(GREETING);
    rig.shape(GREETING, 9);
    let i = rig.island();
    let shot = |t: f32| {
        i.set_hello(t);
        if out.is_some() {
            rig.save(&format!("greeting-{t}"), w, h, 2.0, DARK, "dark");
        }
        rig.render(w, h, 1.0).2
    };
    // Beside the box, half way down, where only the light reaches.
    let beside = |px: &[Px]| {
        let row = (h / 2.0) as usize * w.ceil() as usize;
        px[row + ((w - GREETING.width) / 2.0) as usize - 4].b
    };
    let shots: Vec<_> = [0.0, 0.7, 1.2, 1.8, 2.5].into_iter().map(shot).collect();
    assert!(shots.windows(2).all(|two| two[0] != two[1]), "it moves");
    assert!(beside(&shots[2]) > beside(&shots[0]) + 20, "lit");
    assert_eq!(
        beside(&shots[4]),
        beside(&shots[0]),
        "dark before it closes"
    );
}
