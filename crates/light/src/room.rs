//! The room picture: the user's own photo of the desk, darkened, with the strip's light laid
//! over the places where the strip is fitted, and a live copy of the screen in the monitor.

use std::{
    io::Cursor,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use image::{ImageReader, Limits};
use lantern_game::{
    Image, Region,
    capture::{self, Capture},
    foreground,
};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use windows::{Win32::Graphics::Gdi::HMONITOR, core::Error};

/// The photo is shrunk until no side is longer; the window never shows it larger.
const PHOTO_SIDE: u32 = 1280;
/// A larger file is not a photo of a desk.
const PHOTO_BYTES: u64 = 40 << 20;
/// Longest side that is decoded at all, so a small file cannot claim gigabytes.
const PHOTO_MAX_SIDE: u32 = 8000;
/// A photo more than this many times wider than tall, or the other way, is no room.
const PHOTO_MAX_RATIO: u32 = 8;
/// How much of the daylight in the photo is left at night, per channel; a little blue stays.
const NIGHT: [f32; 3] = [0.13, 0.14, 0.18];
/// How much colour the night keeps. Eyes see little colour in the dark, and the photo's own
/// LED glow must not tint the room.
const NIGHT_COLOR: f32 = 0.35;

/// Where a strip sits and how far its light reaches, as fractions of the photo's width and
/// height. The strip runs from `from` to `to`; its light fades smoothly to nothing at `reach`
/// from it: to the left, up, to the right and down. `seen` is how clearly the strip itself
/// shows as a thin bright line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub reach: [f32; 4],
    pub seen: f32,
}

/// A rectangle as fractions of the photo's width and height: left, top, right, bottom.
pub type Rect = [f32; 4];

// shortcut: zones are where the user marked the strip on their own photo; a zone editor can
// come later.
/// Along the back edge of the desk top, behind the monitor, onto the wall above it.
pub const DESK_BACK: Zone = Zone {
    from: [0.241, 0.633],
    to: [0.510, 0.633],
    reach: [0.14, 0.40, 0.14, 0.06],
    seen: 0.5,
};
/// The same edge behind the laptop, a little lower.
pub const LAPTOP_BACK: Zone = Zone {
    from: [0.517, 0.642],
    to: [0.632, 0.642],
    reach: [0.10, 0.38, 0.10, 0.06],
    seen: 0.5,
};
/// Down the right edge of the desk top, onto the side of the bookcase.
pub const DESK_CORNER: Zone = Zone {
    from: [0.662, 0.647],
    to: [0.733, 0.712],
    reach: [0.03, 0.06, 0.07, 0.10],
    seen: 0.8,
};
/// Under the front lip of the desk, down into the room for the legs.
pub const DESK_FRONT: Zone = Zone {
    from: [0.288, 0.724],
    to: [0.721, 0.724],
    reach: [0.08, 0.015, 0.08, 0.24],
    seen: 0.9,
};
/// The two short pieces down the inner sides of the desk.
pub const DESK_LEFT_DROP: Zone = Zone {
    from: [0.337, 0.728],
    to: [0.337, 0.789],
    reach: [0.06, 0.02, 0.06, 0.10],
    seen: 0.8,
};
pub const DESK_RIGHT_DROP: Zone = Zone {
    from: [0.574, 0.728],
    to: [0.574, 0.789],
    reach: [0.06, 0.02, 0.06, 0.10],
    seen: 0.8,
};
/// Up the left side of the bookcase, onto the wall beside it.
pub const SHELF_LEFT: Zone = Zone {
    from: [0.638, 0.229],
    to: [0.638, 0.444],
    reach: [0.16, 0.12, 0.03, 0.12],
    seen: 0.8,
};
/// Along the top of the bookcase, onto the wall above it.
pub const SHELF_TOP: Zone = Zone {
    from: [0.672, 0.205],
    to: [0.854, 0.205],
    reach: [0.10, 0.20, 0.10, 0.04],
    seen: 0.8,
};
/// Down the right side of the bookcase to the floor, onto the wall and into the shelves.
pub const SHELF_RIGHT: Zone = Zone {
    from: [0.859, 0.211],
    to: [0.859, 1.0],
    reach: [0.08, 0.10, 0.15, 0.05],
    seen: 0.8,
};
pub const ZONES: [Zone; 9] = [
    DESK_BACK,
    LAPTOP_BACK,
    DESK_CORNER,
    DESK_FRONT,
    DESK_LEFT_DROP,
    DESK_RIGHT_DROP,
    SHELF_LEFT,
    SHELF_TOP,
    SHELF_RIGHT,
];
/// Screens give their own light and take none from the strip.
pub const MONITOR_SCREEN: Rect = [0.295, 0.420, 0.514, 0.587];
pub const LAPTOP_SCREEN: Rect = [0.53, 0.45, 0.665, 0.585];

/// The darkened photo, and a matte that says how much strip light each pixel catches.
#[derive(Debug)]
pub struct Photo {
    pub night: SharedPixelBuffer<Rgba8Pixel>,
    pub light: SharedPixelBuffer<Rgba8Pixel>,
}

/// The colour the strip's light has on a wall, for a colour sent at `brightness` percent. At
/// full brightness it is the colour as sent. Eyes see light on a curve, so a dim strip still
/// clearly lights a dark room instead of looking nearly black.
pub fn glow(color: [u8; 3], brightness: u8) -> [u8; 3] {
    let k = (f32::from(brightness.min(100)) / 100.0).powf(1.0 / 2.2);
    color.map(|v| (f32::from(v) * k).round() as u8)
}

/// Reads and prepares the photo, or says why the drawn desk stands in.
pub fn load(path: &Path) -> Result<Photo, String> {
    let missing = "Kendi masanın fotoğrafı için room.png dosyasını ayar dosyasının yanına koy.";
    let size = std::fs::metadata(path)
        .map_err(|_| missing.to_string())?
        .len();
    if size > PHOTO_BYTES {
        return Err("room.png çok büyük; en çok 40 MB olabilir.".into());
    }
    let unreadable = |e: &dyn std::fmt::Display| format!("room.png okunamadı: {e}");
    let bytes = std::fs::read(path).map_err(|e| unreadable(&e))?;
    // The content decides the format, so a renamed JPEG works too.
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| unreadable(&e))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(PHOTO_MAX_SIDE);
    limits.max_image_height = Some(PHOTO_MAX_SIDE);
    reader.limits(limits);
    // Decoding uses up the reader, so the file's bytes are gone before the shrinking.
    let decoded = reader.decode().map_err(|e| unreadable(&e))?;
    let (w, h) = (decoded.width(), decoded.height());
    if w.min(h) * PHOTO_MAX_RATIO < w.max(h) {
        return Err("room.png çok dar ya da çok uzun; bir masa fotoğrafı seç.".into());
    }
    let small = if w.max(h) > PHOTO_SIDE {
        decoded.thumbnail(PHOTO_SIDE, PHOTO_SIDE)
    } else {
        decoded
    };
    let rgba = small.into_rgba8();
    let (w, h) = rgba.dimensions();
    Ok(prepare(&SharedPixelBuffer::clone_from_slice(
        rgba.as_raw(),
        w,
        h,
    )))
}

fn prepare(photo: &SharedPixelBuffer<Rgba8Pixel>) -> Photo {
    let (w, h) = (photo.width(), photo.height());
    let mut night = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let mut light = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let source = photo.as_slice();
    let (dark, lit) = (night.make_mut_slice(), light.make_mut_slice());
    for (i, p) in source.iter().enumerate() {
        let (x, y) = (
            (i as u32 % w) as f32 / w as f32,
            (i as u32 / w) as f32 / h as f32,
        );
        let [r, g, b] = [p.r, p.g, p.b].map(|v| f32::from(v) / 255.0);
        let surface = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let night = |v: f32, k: f32| {
            ((surface + (v - surface) * NIGHT_COLOR) * k * 255.0).clamp(0.0, 255.0) as u8
        };
        dark[i] = Rgba8Pixel::new(
            night(r, NIGHT[0]),
            night(g, NIGHT[1]),
            night(b, NIGHT[2]),
            255,
        );
        // Light shows the surface it falls on: a white wall glows, a black cable does not. The
        // strip itself glows whatever is behind it.
        let (wash, line) = catch(x, y);
        let alpha = (wash * (0.3 + 0.9 * surface)).max(line).min(1.0);
        lit[i] = Rgba8Pixel::new(255, 255, 255, (alpha * 255.0).round() as u8);
    }
    Photo { night, light }
}

/// How much strip light the point `(x, y)` of the photo catches, and how much of the strip
/// itself shows there, both `0.0..=1.0`. Light from several strips adds up.
pub fn catch(x: f32, y: f32) -> (f32, f32) {
    if [MONITOR_SCREEN, LAPTOP_SCREEN]
        .iter()
        .any(|[l, t, r, b]| (*l..=*r).contains(&x) && (*t..=*b).contains(&y))
    {
        return (0.0, 0.0);
    }
    ZONES.iter().fold((0.0, 0.0), |(wash, line), zone| {
        let (w, l) = zone.light(x, y);
        (1.0 - (1.0 - wash) * (1.0 - w), line.max(l))
    })
}

/// How thick the strip itself looks, as a fraction of the photo's width.
const LINE: f32 = 0.0025;

impl Zone {
    /// The wash: brightest at the strip with a little bloom close to it, falling off smoothly to
    /// exactly zero at `reach`. And the strip itself, a thin line.
    fn light(&self, x: f32, y: f32) -> (f32, f32) {
        let ([ax, ay], [bx, by]) = (self.from, self.to);
        let (sx, sy) = (bx - ax, by - ay);
        let along = (sx * (x - ax) + sy * (y - ay)) / (sx * sx + sy * sy).max(f32::EPSILON);
        let t = along.clamp(0.0, 1.0);
        let (ox, oy) = (x - (ax + t * sx), y - (ay + t * sy));
        let [left, up, right, down] = self.reach;
        let dx = ox / if ox < 0.0 { left } else { right };
        let dy = oy / if oy < 0.0 { up } else { down };
        let d = (dx * dx + dy * dy).sqrt();
        let fade = (1.0 - d * d).max(0.0);
        let wash = fade * fade * (0.5 + 0.5 * (-d / 0.15).exp());
        let off = (ox * ox + oy * oy).sqrt() / LINE;
        (wash, self.seen * (-off * off).exp())
    }
}

/// One frame per this while the screen can be read.
const FRAME_EVERY: Duration = Duration::from_millis(200);
const RETRY_MAX: Duration = Duration::from_secs(10);
/// The copy in the monitor is never wider or taller than this.
const MIRROR_SIDE: u32 = 320;

/// The wait before the next try after `failures` failed tries in a row.
fn wait(failures: u32) -> Duration {
    match failures {
        0 => FRAME_EVERY,
        n => (Duration::from_secs(1) * 2u32.saturating_pow(n - 1).min(64)).min(RETRY_MAX),
    }
}

/// What the monitor in the photo shows.
pub enum Screen {
    Frame(SharedPixelBuffer<Rgba8Pixel>),
    /// Dark, and why.
    Dark(String),
}

/// Where the mirror takes its pictures from.
#[derive(Debug, PartialEq)]
enum Source {
    /// The game watcher captures, and only one capture per screen is allowed: use its pictures.
    Watcher,
    Own,
}

/// The watcher always keeps the screen; the mirror never takes it from it.
fn source(watcher_busy: bool) -> Source {
    if watcher_busy {
        Source::Watcher
    } else {
        Source::Own
    }
}

/// A small live copy of the primary screen. Frames stay in memory; nothing is stored.
pub struct Mirror {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Mirror {
    pub fn start(show: impl Fn(Screen) + Send + 'static) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = thread::Builder::new()
            .name("room-mirror".into())
            .spawn(move || run(&flag, &show))?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Mirror {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

fn frame(image: &Image) -> Screen {
    Screen::Frame(SharedPixelBuffer::clone_from_slice(
        &image.rgba,
        image.width,
        image.height,
    ))
}

/// The watcher has given no picture for this long: it does not look at the screen now.
const SHARED_STALE: Duration = Duration::from_secs(2);

fn waited_too_long(last: Instant, now: Instant) -> bool {
    now.saturating_duration_since(last) >= SHARED_STALE
}

fn run(stop: &AtomicBool, show: &dyn Fn(Screen)) {
    let mut own: Option<(HMONITOR, Capture)> = None;
    let mut failures = 0;
    let mut said = String::new();
    let (mut last_shared, mut was_shared) = (Instant::now(), false);
    while !stop.load(Ordering::Acquire) {
        let monitor = foreground::primary_monitor();
        let from = source(capture::watcher_busy(monitor));
        let shared = from == Source::Watcher;
        capture::share_pictures(shared.then_some(monitor));
        let now = Instant::now();
        if shared && !was_shared {
            last_shared = now;
        }
        was_shared = shared;
        let result = match from {
            Source::Watcher => {
                // Gives the screen back at once; the watcher waits for it.
                own = None;
                match capture::shared_picture() {
                    Some(picture) => {
                        last_shared = now;
                        Ok(Some(picture))
                    }
                    None if waited_too_long(last_shared, now) => Err(
                        "Oyun izlenirken ekran önizlemesi bekleniyor, monitör karanlık kalır."
                            .to_string(),
                    ),
                    None => Ok(None),
                }
            }
            Source::Own => own_frame(&mut own, monitor).map_err(|e| {
                format!(
                    "Ekran okunamıyor, monitör karanlık kalır ({}).",
                    e.message()
                )
            }),
        };
        match result {
            Ok(picture) => {
                failures = 0;
                said.clear();
                if let Some(picture) = picture
                    && !stop.load(Ordering::Acquire)
                {
                    show(frame(&picture));
                }
            }
            // The watcher started in between; its pictures come next time.
            Err(_) if !shared && capture::watcher_busy(monitor) => own = None,
            // Secure desktop, a game in exclusive full screen, a mode change, or a watcher
            // that looks elsewhere.
            Err(reason) => {
                if !shared {
                    own = None;
                    failures += 1;
                }
                if reason != said {
                    show(Screen::Dark(reason.clone()));
                    said = reason;
                }
            }
        }
        thread::park_timeout(wait(failures));
    }
    capture::share_pictures(None);
}

fn own_frame(
    own: &mut Option<(HMONITOR, Capture)>,
    monitor: HMONITOR,
) -> windows::core::Result<Option<Image>> {
    let area = foreground::monitor_rect(monitor).ok_or_else(Error::empty)?;
    if own.as_ref().is_some_and(|(m, _)| *m != monitor) {
        // Only one guest at a time: the old one goes before the new one opens.
        *own = None;
    }
    let c = match own {
        Some((_, c)) => c,
        none => &mut none.insert((monitor, Capture::open_guest(monitor)?)).1,
    };
    if !c.acquire(area)? {
        return Ok(None);
    }
    c.read(Region::FULL, MIRROR_SIDE).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn middle(zone: Zone) -> (f32, f32) {
        let ([ax, ay], [bx, by]) = (zone.from, zone.to);
        ((ax + bx) / 2.0, (ay + by) / 2.0)
    }

    #[test]
    fn the_light_falls_where_the_strip_is_and_fades_out_smoothly() {
        for zone in ZONES {
            // On the strip: full light, and the strip itself shows.
            let (x, y) = middle(zone);
            let (wash, line) = catch(x, y);
            assert!(wash > 0.95 && line >= 0.5, "{zone:?}");
            // Just past the reach on every side: nothing from this zone.
            let [l, u, r, d] = zone.reach;
            let (fx, fy) = (zone.from[0].min(zone.to[0]), zone.from[1].min(zone.to[1]));
            let (tx, ty) = (zone.from[0].max(zone.to[0]), zone.from[1].max(zone.to[1]));
            for (px, py) in [
                (fx - l - 0.001, y),
                (tx + r + 0.001, y),
                (x, fy - u - 0.001),
                (x, ty + d + 0.001),
            ] {
                assert_eq!(zone.light(px, py).0, 0.0, "{zone:?} at {px} {py}");
            }
            // No visible edge: tiny steps across and along the zone never change the light much.
            for i in 0..4000 {
                let k = i as f32 / 4000.0;
                for (a, b) in [((k, y), (k + 0.0001, y)), ((x, k), (x, k + 0.0001))] {
                    let (wa, la) = zone.light(a.0, a.1);
                    let (wb, lb) = zone.light(b.0, b.1);
                    assert!(
                        (wa - wb).abs() < 0.05 && (la - lb).abs() < 0.05,
                        "{zone:?} at {a:?}"
                    );
                }
            }
        }
        // The wall above the monitor is washed, the screens and the far corners stay dark.
        assert!(catch(0.27, 0.55).0 > 0.2);
        assert_eq!(catch(0.40, 0.50), (0.0, 0.0));
        assert_eq!(catch(0.6, 0.5), (0.0, 0.0));
        assert_eq!(catch(0.02, 0.05), (0.0, 0.0));
        assert_eq!(catch(0.1, 0.9).0, 0.0);
    }

    #[test]
    fn a_dim_strip_still_lights_the_room_and_brighter_is_never_darker() {
        // At full brightness every colour is shown exactly as sent.
        for c in [[255, 120, 20], [90, 80, 70], [0, 0, 0], [3, 200, 9]] {
            assert_eq!(glow(c, 100), c);
        }
        // 24 percent still lights a dark room clearly, 1 percent is not black.
        assert!(glow([255, 255, 255], 24)[0] > 120);
        assert!(glow([255, 0, 0], 1)[0] > 0);
        let mut last = 0;
        for b in 0..=100 {
            let [r, ..] = glow([200, 100, 50], b);
            assert!(r >= last, "{b}");
            last = r;
        }
        // The hue stays: red stays twice the green.
        let [r, g, _] = glow([200, 100, 50], 30);
        assert!((f32::from(r) / f32::from(g) - 2.0).abs() < 0.05);
    }

    #[test]
    fn a_photo_is_darkened_and_matted() {
        let mut photo = SharedPixelBuffer::<Rgba8Pixel>::new(400, 300);
        photo
            .make_mut_slice()
            .fill(Rgba8Pixel::new(200, 200, 200, 255));
        let photo = prepare(&photo);
        assert!(photo.night.as_slice()[0].r < 40);
        let alpha = photo.light.as_slice().iter().map(|p| p.a);
        assert!(alpha.max().unwrap() > 100);
    }

    #[test]
    fn a_large_photo_is_shrunk_and_a_sliver_refused() {
        let dir = crate::fake::TempDir::new("room-size");
        let save = |w, h| {
            let path = dir.0.join(format!("{w}x{h}.png"));
            image::RgbImage::from_pixel(w, h, image::Rgb([90, 90, 90]))
                .save_with_format(&path, image::ImageFormat::Png)
                .unwrap();
            load(&path)
        };
        let photo = save(2600, 1300).unwrap();
        assert_eq!((photo.night.width(), photo.night.height()), (1280, 640));
        assert!(save(2, 3000).unwrap_err().contains("dar"));
    }

    #[test]
    fn a_missing_broken_or_renamed_photo_says_what_is_wrong() {
        let dir = crate::fake::TempDir::new("room");
        assert!(load(&dir.0.join("room.png")).unwrap_err().contains("koy"));
        std::fs::write(dir.0.join("bad.png"), b"not a picture").unwrap();
        assert!(
            load(&dir.0.join("bad.png"))
                .unwrap_err()
                .contains("okunamadı")
        );
        // A JPEG called .png is read by its content.
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(64, 48, image::Rgb([200, 190, 180]))
            .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        std::fs::write(dir.0.join("room.png"), jpeg).unwrap();
        let photo = load(&dir.0.join("room.png")).unwrap();
        assert_eq!((photo.night.width(), photo.night.height()), (64, 48));
    }

    #[test]
    fn failures_slow_the_mirror_down_to_a_limit() {
        assert_eq!(wait(0), FRAME_EVERY);
        assert_eq!(wait(1), Duration::from_secs(1));
        assert_eq!(wait(3), Duration::from_secs(4));
        assert_eq!(wait(50), RETRY_MAX);
    }

    #[test]
    fn the_watcher_keeps_the_screen_and_a_silent_watcher_is_told() {
        assert_eq!(source(true), Source::Watcher);
        assert_eq!(source(false), Source::Own);
        let start = Instant::now();
        assert!(!waited_too_long(start, start + Duration::from_millis(1900)));
        assert!(waited_too_long(start, start + SHARED_STALE));
    }

    #[test]
    fn the_mirror_stops_at_once_and_frames_are_small() {
        let (tx, shown) = std::sync::mpsc::channel();
        let mirror = Mirror::start(move |s| {
            let _ = tx.send(match s {
                Screen::Frame(f) => Some((f.width(), f.height())),
                Screen::Dark(_) => None,
            });
        })
        .unwrap();
        // Its first frame, or the reason it is dark, means the capture is set up and the thread
        // waits between frames. Setting up under load can take long; stopping must not.
        let first = shown
            .recv_timeout(Duration::from_secs(30))
            .expect("first picture");
        let start = Instant::now();
        drop(mirror);
        assert!(start.elapsed() < Duration::from_secs(2));
        // Whether this machine lets the screen be read or not, no frame is too large.
        for (w, h) in std::iter::once(first).chain(shown.try_iter()).flatten() {
            assert!(w <= MIRROR_SIDE && h <= MIRROR_SIDE);
        }
    }
}
