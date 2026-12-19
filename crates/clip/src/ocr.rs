//! Text read off the screen. The picture lives only in memory and is dropped after the reading.

use windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Security::Cryptography::CryptographicBuffer,
    Win32::{
        Foundation::POINT,
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
            CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits,
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, ReleaseDC,
            SRCCOPY, SelectObject,
        },
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize},
        UI::WindowsAndMessaging::GetCursorPos,
    },
    core::HSTRING,
};

/// A monitor's picture, BGRA, top row first.
pub struct Shot {
    /// The monitor's top-left corner on the desktop, in pixels.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// A part of a [`Shot`], in its pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Takes the monitor under the pointer.
pub fn capture() -> Result<Shot, String> {
    // SAFETY: every GDI object made here is released before returning; the bitmap is read into
    // a buffer of exactly its size.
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
        if w <= 0 || h <= 0 {
            return Err("Ekran boyutu okunamadı.".into());
        }
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(memory, bitmap.into());
        let copied = BitBlt(
            memory,
            0,
            0,
            w,
            h,
            Some(screen),
            r.left,
            r.top,
            SRCCOPY | CAPTUREBLT,
        );
        SelectObject(memory, old);
        let mut bgra = vec![0u8; w as usize * h as usize * 4];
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
        let lines = if copied.is_ok() {
            GetDIBits(
                memory,
                bitmap,
                0,
                h as u32,
                Some(bgra.as_mut_ptr().cast()),
                &mut header,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        if lines != h {
            return Err("Ekran görüntüsü alınamadı.".into());
        }
        // GDI leaves alpha at zero.
        bgra.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|p| p[3] = 255);
        Ok(Shot {
            x: r.left,
            y: r.top,
            width: w as u32,
            height: h as u32,
            bgra,
        })
    }
}

/// The `area` of `shot` as gray pixels, every `step`th pixel so neither side passes `max`.
/// None for an area too small to hold text or outside the shot.
pub fn cut(shot: &Shot, area: Area, max: u32) -> Option<(Vec<u8>, u32, u32)> {
    let right = area.x.checked_add(area.width)?;
    let bottom = area.y.checked_add(area.height)?;
    if area.width < 8 || area.height < 8 || right > shot.width || bottom > shot.height {
        return None;
    }
    let step = area.width.max(area.height).div_ceil(max.max(1)).max(1);
    let (w, h) = (area.width / step, area.height / step);
    let mut gray = Vec::with_capacity(w as usize * h as usize);
    for row in 0..h {
        for col in 0..w {
            let (x, y) = (area.x + col * step, area.y + row * step);
            let i = (y as usize * shot.width as usize + x as usize) * 4;
            let [b, g, r] = [shot.bgra[i], shot.bgra[i + 1], shot.bgra[i + 2]].map(u32::from);
            gray.push(((r * 77 + g * 150 + b * 29) >> 8) as u8);
        }
    }
    Some((gray, w, h))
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

/// Reads the text of a gray picture. Blocks, so it runs off the main thread.
pub fn read(gray: &[u8], width: u32, height: u32) -> Result<String, String> {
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
    let text: Vec<String> = lines
        .into_iter()
        .filter_map(|line| line.Text().ok())
        .map(|t| t.to_string_lossy())
        .collect();
    Ok(text.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(width: u32, height: u32) -> Shot {
        let mut bgra = Vec::new();
        for y in 0..height {
            for x in 0..width {
                bgra.extend([x as u8, y as u8, 0, 255]);
            }
        }
        Shot {
            x: 0,
            y: 0,
            width,
            height,
            bgra,
        }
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
