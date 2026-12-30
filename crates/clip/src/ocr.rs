//! Text read off the screen. The picture lives only in memory and is dropped after the reading.

use slint::{Rgba8Pixel, SharedPixelBuffer};
use windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::{OcrEngine, OcrLine},
    Security::Cryptography::CryptographicBuffer,
    Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT,
            CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject,
            GetDC, GetDIBits, GetMonitorInfoW, GetObjectW, HBITMAP, HDC, MONITOR_DEFAULTTONEAREST,
            MONITORINFO, MonitorFromPoint, ReleaseDC, SRCCOPY, SelectObject,
        },
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize},
        UI::WindowsAndMessaging::GetCursorPos,
    },
    core::HSTRING,
};

/// A monitor's picture, top row first. The overlay shows the same buffer, so it exists once.
pub struct Shot {
    /// The monitor's top-left corner on the desktop, in pixels.
    pub x: i32,
    pub y: i32,
    pub pixels: SharedPixelBuffer<Rgba8Pixel>,
}

impl Shot {
    pub fn width(&self) -> u32 {
        self.pixels.width()
    }

    pub fn height(&self) -> u32 {
        self.pixels.height()
    }

    /// The part of it that `rect`, in the desktop's pixels, covers.
    pub fn part(&self, rect: RECT) -> Option<Area> {
        let inside = |v: i32, from: i32, len: u32| {
            i64::from(v)
                .saturating_sub(i64::from(from))
                .clamp(0, i64::from(len)) as u32
        };
        let (left, right) = (
            inside(rect.left, self.x, self.width()),
            inside(rect.right, self.x, self.width()),
        );
        let (top, bottom) = (
            inside(rect.top, self.y, self.height()),
            inside(rect.bottom, self.y, self.height()),
        );
        (left < right && top < bottom).then(|| Area {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }
}

/// A part of a [`Shot`], in its pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// More than an 8K monitor holds; a bigger one is refused instead of taking gigabytes.
const MAX_PIXELS: u64 = 8192 * 8192;

/// Whether a monitor of `w` × `h` pixels may be captured.
fn fits(w: i32, h: i32) -> bool {
    w > 0 && h > 0 && u64::from(w.unsigned_abs()) * u64::from(h.unsigned_abs()) <= MAX_PIXELS
}

/// Releases the GDI objects of a capture, however far it got.
struct Gdi {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
}

impl Drop for Gdi {
    fn drop(&mut self) {
        // SAFETY: each object was made by `capture` and is released once; empty ones are skipped.
        unsafe {
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.memory.is_invalid() {
                let _ = DeleteDC(self.memory);
            }
            if !self.screen.is_invalid() {
                ReleaseDC(None, self.screen);
            }
        }
    }
}

/// Takes the monitor under the pointer.
pub fn capture() -> Result<Shot, String> {
    let failed = || "Ekran görüntüsü alınamadı.".to_owned();
    // SAFETY: every GDI object is checked and released by `Gdi`; the bitmap is read into a
    // buffer of exactly its size.
    unsafe {
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor).map_err(|e| e.to_string())?;
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return Err("Ekran bilgisi alınamadı.".into());
        }
        let r = info.rcMonitor;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if !fits(w, h) {
            return Err("Bu ekranın boyutu metin okumak için desteklenmiyor.".into());
        }
        let mut gdi = Gdi {
            screen: GetDC(None),
            memory: HDC::default(),
            bitmap: HBITMAP::default(),
        };
        if gdi.screen.is_invalid() {
            return Err(failed());
        }
        gdi.memory = CreateCompatibleDC(Some(gdi.screen));
        if gdi.memory.is_invalid() {
            return Err(failed());
        }
        gdi.bitmap = CreateCompatibleBitmap(gdi.screen, w, h);
        if gdi.bitmap.is_invalid() {
            return Err(failed());
        }
        let old = SelectObject(gdi.memory, gdi.bitmap.into());
        let copied = BitBlt(
            gdi.memory,
            0,
            0,
            w,
            h,
            Some(gdi.screen),
            r.left,
            r.top,
            SRCCOPY | CAPTUREBLT,
        );
        SelectObject(gdi.memory, old);
        copied.map_err(|_| failed())?;
        let pixels = pixels(gdi.memory, gdi.bitmap, w, h).ok_or_else(failed)?;
        Ok(Shot {
            x: r.left,
            y: r.top,
            pixels,
        })
    }
}

/// The picture behind `bitmap`, which stays its owner's; `None` when it is too big or not readable.
pub fn of_bitmap(bitmap: HBITMAP) -> Option<Shot> {
    let mut size = BITMAP::default();
    // SAFETY: the struct is a live local of the size given; the device context is released by `Gdi`,
    // which has no bitmap of its own here.
    unsafe {
        let got = GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut size).cast()),
        );
        if got == 0 || !fits(size.bmWidth, size.bmHeight) {
            return None;
        }
        let gdi = Gdi {
            screen: GetDC(None),
            memory: HDC::default(),
            bitmap: HBITMAP::default(),
        };
        let pixels = pixels(gdi.screen, bitmap, size.bmWidth, size.bmHeight)?;
        Some(Shot { x: 0, y: 0, pixels })
    }
}

/// The `w` × `h` pixels of `bitmap`, top row first.
///
/// # Safety
/// Both handles are live, and the size is the bitmap's own.
unsafe fn pixels(
    dc: HDC,
    bitmap: HBITMAP,
    w: i32,
    h: i32,
) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    // SAFETY: the bitmap is read into a buffer of exactly its size.
    unsafe {
        let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(w as u32, h as u32);
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // Negative: top row first.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            h as u32,
            Some(pixels.make_mut_bytes().as_mut_ptr().cast()),
            &mut header,
            DIB_RGB_COLORS,
        );
        if lines != h {
            return None;
        }
        // GDI gives BGR with alpha at zero.
        for p in pixels.make_mut_slice() {
            *p = Rgba8Pixel::new(p.b, p.g, p.r, 255);
        }
        Some(pixels)
    }
}

/// The text of a whole picture. Blocks as [`read`] does.
pub fn read_all(shot: &Shot) -> Result<String, String> {
    let all = Area {
        x: 0,
        y: 0,
        width: shot.width(),
        height: shot.height(),
    };
    let (gray, width, height) =
        cut(shot, all, max_side()).ok_or("Resim metin okumak için çok küçük.")?;
    read(&gray, width, height)
}

/// The `area` of `shot` as gray pixels, every `step`th pixel so neither side passes `max`.
/// None for an area too small to hold text or outside the shot.
pub fn cut(shot: &Shot, area: Area, max: u32) -> Option<(Vec<u8>, u32, u32)> {
    let right = area.x.checked_add(area.width)?;
    let bottom = area.y.checked_add(area.height)?;
    if area.width < 8 || area.height < 8 || right > shot.width() || bottom > shot.height() {
        return None;
    }
    let step = area.width.max(area.height).div_ceil(max.max(1)).max(1);
    let (w, h) = (area.width / step, area.height / step);
    let all = shot.pixels.as_slice();
    let mut gray = Vec::with_capacity(w as usize * h as usize);
    for row in 0..h {
        for col in 0..w {
            let (x, y) = (area.x + col * step, area.y + row * step);
            let p = all[y as usize * shot.width() as usize + x as usize];
            let [r, g, b] = [p.r, p.g, p.b].map(u32::from);
            gray.push(((r * 77 + g * 150 + b * 29) >> 8) as u8);
        }
    }
    Some((gray, w, h))
}

/// The `area` of `shot` as a picture of its own that still knows its place on the desktop; `None` for
/// one too small to be meant or outside the shot.
pub fn crop(shot: &Shot, area: Area) -> Option<Shot> {
    let right = area.x.checked_add(area.width)?;
    let bottom = area.y.checked_add(area.height)?;
    if area.width < 4 || area.height < 4 || right > shot.width() || bottom > shot.height() {
        return None;
    }
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(area.width, area.height);
    let rows = shot.pixels.as_slice().chunks(shot.width() as usize);
    let to = pixels.make_mut_slice().chunks_mut(area.width as usize);
    for (to, row) in to.zip(rows.skip(area.y as usize)) {
        to.copy_from_slice(&row[area.x as usize..right as usize]);
    }
    Some(Shot {
        x: shot.x + area.x as i32,
        y: shot.y + area.y as i32,
        pixels,
    })
}

/// Turkish when its recogniser is installed, else the user's languages, else English.
fn engine() -> windows::core::Result<OcrEngine> {
    for tag in ["tr-TR", "tr"] {
        let language = Language::CreateLanguage(&HSTRING::from(tag))?;
        if OcrEngine::IsLanguageSupported(&language)? {
            return OcrEngine::TryCreateFromLanguage(&language);
        }
    }
    OcrEngine::TryCreateFromUserProfileLanguages()
        .or_else(|_| OcrEngine::TryCreateFromLanguage(&Language::CreateLanguage(&"en-US".into())?))
}

pub fn max_side() -> u32 {
    OcrEngine::MaxImageDimension().unwrap_or(2600)
}

/// One word of a picture: its line's number, the text and its box as x, y, width and height.
pub type Word = (usize, String, [f32; 4]);

/// The words of a gray picture with their places, line by line. Blocks, as [`read`] does.
pub fn words(gray: &[u8], width: u32, height: u32) -> Result<Vec<Word>, String> {
    let mut words = Vec::new();
    for (number, line) in recognise(gray, width, height)?.into_iter().enumerate() {
        let Ok(parts) = line.Words() else { continue };
        for word in parts {
            if let (Ok(text), Ok(area)) = (word.Text(), word.BoundingRect()) {
                let area = [area.X, area.Y, area.Width, area.Height];
                words.push((number, text.to_string_lossy(), area));
            }
        }
    }
    Ok(words)
}

/// Reads the text of a gray picture. Blocks, so it runs off the main thread.
pub fn read(gray: &[u8], width: u32, height: u32) -> Result<String, String> {
    let text: Vec<String> = recognise(gray, width, height)?
        .into_iter()
        .filter_map(|line| line.Text().ok())
        .map(|t| t.to_string_lossy())
        .collect();
    Ok(text.join("\n"))
}

fn recognise(gray: &[u8], width: u32, height: u32) -> Result<Vec<OcrLine>, String> {
    // SAFETY: joins this thread to the multithreaded apartment; joining twice only fails.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let failed = |e: windows::core::Error| format!("Metin okunamadı: {}", e.message());
    let engine = engine().map_err(|_| {
        "Windows'ta metin tanıma dili yok. Ayarlar, Dil bölümünden Türkçe ya da İngilizce ekle."
            .to_owned()
    })?;
    let buffer = CryptographicBuffer::CreateFromByteArray(gray).map_err(failed)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Gray8,
        width as i32,
        height as i32,
    )
    .map_err(failed)?;
    let lines = engine
        .RecognizeAsync(&bitmap)
        .and_then(|op| op.join())
        .and_then(|result| result.Lines())
        .map_err(failed)?;
    let _ = bitmap.Close();
    Ok(lines.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(width: u32, height: u32) -> Shot {
        let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
        for (i, p) in pixels.make_mut_slice().iter_mut().enumerate() {
            let (x, y) = (i as u32 % width, i as u32 / width);
            *p = Rgba8Pixel::new(0, y as u8, x as u8, 255);
        }
        Shot { x: 0, y: 0, pixels }
    }

    #[test]
    fn huge_monitors_are_refused() {
        assert!(fits(7680, 4320));
        assert!(fits(8192, 8192));
        assert!(!fits(8193, 8192));
        assert!(!fits(0, 100));
        assert!(!fits(-5, 100));
        assert!(!fits(i32::MAX, i32::MAX));
    }

    #[test]
    fn cuts_the_area_in_gray() {
        let s = shot(40, 30);
        let area = Area {
            x: 10,
            y: 5,
            width: 20,
            height: 10,
        };
        let (gray, w, h) = cut(&s, area, 100).unwrap();
        assert_eq!((w, h, gray.len()), (20, 10, 200));
        // Blue 10, green 5 at the corner.
        assert_eq!(gray[0], ((10 * 29 + 5 * 150) >> 8) as u8);
    }

    #[test]
    fn a_part_keeps_its_pixels_and_its_place() {
        let mut s = shot(40, 30);
        (s.x, s.y) = (-1920, 10);
        let area = |x, y, width, height| Area {
            x,
            y,
            width,
            height,
        };
        let part = crop(&s, area(10, 5, 20, 8)).unwrap();
        assert_eq!((part.x, part.y), (-1910, 15));
        assert_eq!((part.width(), part.height()), (20, 8));
        assert_eq!(part.pixels.as_slice()[0], Rgba8Pixel::new(0, 5, 10, 255));
        assert_eq!(part.pixels.as_slice()[159], Rgba8Pixel::new(0, 12, 29, 255));
        for bad in [
            area(0, 0, 3, 20),
            area(30, 0, 11, 8),
            area(0, 25, 8, 6),
            area(u32::MAX, 0, 8, 8),
        ] {
            assert!(crop(&s, bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn a_control_is_kept_to_the_monitor_it_is_seen_on() {
        let mut s = shot(40, 30);
        s.x = -40;
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let part = s.part(rect(-60, 5, -10, 900)).unwrap();
        assert_eq!((part.x, part.y, part.width, part.height), (0, 5, 30, 25));
        assert_eq!(s.part(rect(0, 0, 40, 30)), None, "on the next monitor");
        assert_eq!(s.part(rect(-10, 9, -20, 3)), None);
    }

    #[test]
    fn large_areas_shrink_below_the_limit() {
        let s = shot(300, 100);
        let all = Area {
            x: 0,
            y: 0,
            width: 300,
            height: 100,
        };
        let (gray, w, h) = cut(&s, all, 100).unwrap();
        assert_eq!((w, h), (100, 33));
        assert_eq!(gray.len(), 3300);
    }

    #[test]
    fn windows_reads_a_blank_picture_as_no_text() {
        match read(&[255; 64 * 64], 64, 64) {
            Ok(text) => assert_eq!(text, ""),
            // A Windows without any recogniser.
            Err(e) => assert!(e.contains("dil"), "{e}"),
        }
    }

    #[test]
    fn bad_areas_are_refused() {
        let s = shot(40, 30);
        let at = |x, y, width, height| {
            cut(
                &s,
                Area {
                    x,
                    y,
                    width,
                    height,
                },
                100,
            )
        };
        assert!(at(0, 0, 4, 20).is_none(), "too thin");
        assert!(at(30, 0, 20, 20).is_none(), "past the right edge");
        assert!(at(0, 25, 20, 10).is_none(), "past the bottom");
        assert!(at(u32::MAX, 0, 20, 20).is_none(), "overflow");
        assert!(at(0, 0, 40, 30).is_some());
    }
}
