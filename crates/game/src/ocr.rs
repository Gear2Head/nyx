//! Small wrapper around the text recogniser built into Windows.

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Security::Cryptography::CryptographicBuffer;
use windows::core::Result;

use crate::vision::{Image, NumberReading, Region, parse_health_number, parse_repeated};

/// Reads a health number once, to check a region while it is being calibrated. Blocks, so do not
/// call it from a user interface thread.
pub fn read_number(img: &Image, region: Region, max: f32) -> Result<NumberReading> {
    Ocr::new()?.read_number(&img.crop(region), max)
}

/// Glyphs are recognised reliably from about this crop height.
const TARGET_HEIGHT: u32 = 96;
const MAX_WIDTH: u32 = 2048;
/// Crop height at which separated digits are read; more costs time and gains nothing.
const DIGIT_HEIGHT: u32 = 64;
/// Digits cover less of a narrow crop than this; more is a bright background.
const MAX_INK: f32 = 0.4;
/// Share of the ink that another background may move without a change of the digits.
const SAME_INK: f32 = 0.1;
/// The recogniser skips most lone numbers, but reads a line of copies.
const COPIES: u32 = 4;

pub struct Ocr(OcrEngine);

impl Ocr {
    /// Fails when no Windows display language has a recogniser installed.
    pub fn new() -> Result<Self> {
        OcrEngine::TryCreateFromUserProfileLanguages().map(Self)
    }

    pub fn read(&self, img: &Image) -> Result<String> {
        self.read_gray(&enlarge(
            img,
            TARGET_HEIGHT.div_ceil(img.height.max(1)),
            luma,
        ))
    }

    /// Reads light digits on a moving scene, then falls back to the plain picture, which also
    /// covers dark digits and text around the number.
    pub fn read_number(&self, img: &Image, max: f32) -> Result<NumberReading> {
        let light = Digits::find(img);
        if let Some(digits) = &light {
            let reading = self.read_digits(digits, max)?;
            if reading != NumberReading::Nothing {
                return Ok(reading);
            }
        }
        let text = self.read(img)?;
        let digits = text.trim();
        let incomplete = light.is_some_and(|l| digits.len() < l.glyphs)
            && digits.chars().all(|c| c.is_ascii_digit());
        Ok(if incomplete {
            NumberReading::Nothing
        } else {
            parse_health_number(&text, max)
        })
    }

    /// Reads only a number that stands out clearly.
    pub fn read_digits(&self, digits: &Digits, max: f32) -> Result<NumberReading> {
        if digits.zero {
            return Ok(NumberReading::Value(0.0));
        }
        let text = self.read_gray(&digits.line)?;
        Ok(parse_repeated(&text, digits.glyphs, max))
    }

    fn read_gray(&self, img: &Gray) -> Result<String> {
        if img.data.is_empty() {
            return Ok(String::new());
        }
        let buffer = CryptographicBuffer::CreateFromByteArray(&img.data)?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &buffer,
            BitmapPixelFormat::Gray8,
            img.width as i32,
            img.height as i32,
        )?;
        let text = self
            .0
            .RecognizeAsync(&bitmap)
            .and_then(|reading| reading.join())
            .and_then(|read| read.Text());
        // Closed however the reading went.
        bitmap.Close()?;
        Ok(text?.to_string_lossy())
    }
}

/// The light digits of a picture, cut out of the scene.
pub struct Digits {
    /// Several copies of the number on a clean line.
    line: Gray,
    /// Digits in one copy.
    glyphs: usize,
    /// A lone zero. The recogniser takes it for a row of rings, but its shape is unmistakable.
    zero: bool,
}

impl Digits {
    pub fn find(img: &Image) -> Option<Self> {
        let factor = (DIGIT_HEIGHT + img.height / 2) / img.height.max(1);
        // Scenery is coloured, so the weakest channel separates it best from white or pink text.
        let gray = enlarge(img, factor, |p| f32::from(p[0].min(p[1]).min(p[2])));
        isolate(&gray)
    }

    /// Whether the shapes are the same, on whatever background they were found.
    pub fn same_as(&self, other: &Self) -> bool {
        let (a, b) = (&self.line, &other.line);
        if (a.width, a.height, self.glyphs) != (b.width, b.height, other.glyphs) {
            return false;
        }
        let ink = a.data.iter().filter(|&&v| v == 0).count();
        let moved = a.data.iter().zip(&b.data).filter(|(a, b)| a != b).count();
        moved as f32 <= SAME_INK * ink as f32
    }
}

#[derive(Default)]
struct Gray {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

fn luma(p: [u8; 3]) -> f32 {
    let [r, g, b] = p.map(f32::from);
    0.299 * r + 0.587 * g + 0.114 * b
}

/// Grey copy, enlarged smoothly by up to the given whole factor.
fn enlarge(img: &Image, factor: u32, level: impl Fn([u8; 3]) -> f32) -> Gray {
    if img.width == 0 || img.height == 0 {
        return Gray::default();
    }
    let factor = factor.min(MAX_WIDTH / img.width).clamp(1, 8);
    let (width, height) = (img.width * factor, img.height * factor);
    let gray = |x: u32, y: u32| level(img.pixel(x.min(img.width - 1), y.min(img.height - 1)));
    let mut data = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        let (y0, fy) = (y / factor, (y % factor) as f32 / factor as f32);
        for x in 0..width {
            let (x0, fx) = (x / factor, (x % factor) as f32 / factor as f32);
            let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
            let top = mix(gray(x0, y0), gray(x0 + 1, y0), fx);
            let bottom = mix(gray(x0, y0 + 1), gray(x0 + 1, y0 + 1), fx);
            data.push(mix(top, bottom, fy) as u8);
        }
    }
    Gray {
        width,
        height,
        data,
    }
}

/// Level that splits the pixels into two groups as different as possible (Otsu).
fn split_level(histogram: &[u32; 256]) -> usize {
    let total: f64 = histogram.iter().map(|&n| f64::from(n)).sum();
    let sum: f64 = (0..256).map(|i| i as f64 * f64::from(histogram[i])).sum();
    let (mut below, mut below_sum, mut best) = (0.0, 0.0, (0.0, 0));
    for (i, &n) in histogram.iter().enumerate() {
        below += f64::from(n);
        below_sum += i as f64 * f64::from(n);
        let above = total - below;
        if below > 0.0 && above > 0.0 {
            let distance = below_sum / below - (sum - below_sum) / above;
            let score = below * above * distance * distance;
            if score > best.0 {
                best = (score, i);
            }
        }
    }
    best.1
}

/// Pixels of one connected light shape and its bounds `left, top, right, bottom` (inclusive).
struct Shape {
    pixels: Vec<usize>,
    bounds: [u32; 4],
}

impl Shape {
    fn height(&self) -> u32 {
        self.bounds[3] - self.bounds[1] + 1
    }
}

fn shapes(img: &Gray, level: usize) -> Vec<Shape> {
    let (w, h) = (img.width as usize, img.height as usize);
    let mut open: Vec<bool> = img.data.iter().map(|&v| usize::from(v) > level).collect();
    let mut out = Vec::new();
    for start in 0..open.len() {
        if !std::mem::take(&mut open[start]) {
            continue;
        }
        let mut pixels = vec![start];
        let mut bounds = [u32::MAX, u32::MAX, 0, 0];
        let mut next = 0;
        while let Some(&i) = pixels.get(next) {
            next += 1;
            let (x, y) = (i % w, i / w);
            let (px, py) = (x as u32, y as u32);
            bounds = [
                bounds[0].min(px),
                bounds[1].min(py),
                bounds[2].max(px),
                bounds[3].max(py),
            ];
            let around = [
                (x > 0).then(|| i - 1),
                (x + 1 < w).then(|| i + 1),
                (y > 0).then(|| i - w),
                (y + 1 < h).then(|| i + w),
            ];
            for j in around.into_iter().flatten() {
                if std::mem::take(&mut open[j]) {
                    pixels.push(j);
                }
            }
        }
        out.push(Shape { pixels, bounds });
    }
    out
}

/// Whether a shape is a closed upright ring around an empty middle, which no other digit is.
fn is_ring(shape: &Shape, img_width: u32) -> bool {
    let [left, top, right, _] = shape.bounds;
    let (w, h) = ((right - left + 1) as usize, shape.height() as usize);
    if w * 10 < h * 4 || w * 10 > h * 9 {
        return false;
    }
    let mut ink = vec![false; w * h];
    for &i in &shape.pixels {
        let (x, y) = (i as u32 % img_width - left, i as u32 / img_width - top);
        ink[y as usize * w + x as usize] = true;
    }
    let row = |y: usize| &ink[y * w..(y + 1) * w];
    // Every other digit has a bar or a diagonal here, or is open at a side.
    (h / 4..h - h / 4).all(|y| {
        let row = row(y);
        !row[w * 2 / 5..w - w * 2 / 5].contains(&true)
            && row[..w / 3].contains(&true)
            && row[w - w / 3..].contains(&true)
    }) && [0, h - 1]
        .iter()
        .all(|&y| row(y)[w / 3..w - w / 3].contains(&true))
}

/// Cuts the light digits out of the scene and writes them several times on a clean line, or gives
/// `None` when it is not clearly one number.
fn isolate(img: &Gray) -> Option<Digits> {
    let mut histogram = [0u32; 256];
    img.data
        .iter()
        .for_each(|&v| histogram[usize::from(v)] += 1);
    let mut level = split_level(&histogram);
    loop {
        let light: u32 = histogram[level + 1..].iter().sum();
        if light == 0 {
            return None;
        }
        if light as f32 <= MAX_INK * img.data.len() as f32 {
            break;
        }
        histogram[..=level].fill(0);
        let higher = split_level(&histogram);
        if higher <= level {
            return None;
        }
        level = higher;
    }

    // Whatever runs out of the crop is scenery or a frame line.
    let (whole, cut): (Vec<_>, Vec<_>) = shapes(img, level).into_iter().partition(|s| {
        let [l, t, r, b] = s.bounds;
        l > 0 && t > 0 && r + 1 < img.width && b + 1 < img.height
    });
    let tallest = whole.iter().map(Shape::height).max()?;
    if tallest * 4 < img.height {
        return None;
    }
    let mut glyphs: Vec<_> = whole
        .into_iter()
        .filter(|s| s.height() * 3 >= tallest)
        .collect();
    glyphs.sort_by_key(|s| s.bounds[0]);
    let left = glyphs[0].bounds[0];
    let top = glyphs.iter().map(|s| s.bounds[1]).min()?;
    let right = glyphs.iter().map(|s| s.bounds[2]).max()?;
    let bottom = glyphs.iter().map(|s| s.bounds[3]).max()?;
    let uneven = glyphs.iter().any(|s| s.height() * 4 < tallest * 3);
    let apart = glyphs
        .windows(2)
        .any(|g| g[1].bounds[0] > g[0].bounds[2] + tallest / 2);
    // A digit that melted into a light background would silently change the number.
    let damaged = cut.iter().any(|s| {
        let [l, t, r, b] = s.bounds;
        let shared = (b.min(bottom) + 1).saturating_sub(t.max(top));
        shared * 5 >= tallest * 2 && l <= right + tallest / 2 && r + tallest / 2 >= left
    });
    if uneven || apart || damaged {
        return None;
    }

    // A single digit is read only as part of a longer word.
    let pair = if glyphs.len() == 1 { 2 } else { 1 };
    let (w, h) = (right - left + 1, bottom - top + 1);
    let (near, gap) = (w + (h * 3 / 20).max(1), h * 4 / 5);
    let step = near * (pair - 1) + w + gap;
    let (width, height) = (step * COPIES + gap, h + gap);
    if width > MAX_WIDTH {
        return None;
    }
    let mut data = vec![255; (width * height) as usize];
    for &i in glyphs.iter().flat_map(|g| &g.pixels) {
        let (x, y) = (i as u32 % img.width - left, i as u32 / img.width - top);
        for copy in 0..COPIES {
            for twin in 0..pair {
                let at = (y + gap / 2) * width + gap + copy * step + twin * near + x;
                data[at as usize] = 0;
            }
        }
    }
    let line = Gray {
        width,
        height,
        data,
    };
    Some(Digits {
        line,
        glyphs: glyphs.len(),
        zero: glyphs.len() == 1 && is_ring(&glyphs[0], img.width),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_crops_grow_and_large_ones_stay() {
        let img = |width, height| Image {
            width,
            height,
            rgba: vec![200; (width * height * 4) as usize],
        };
        let gray = enlarge(&img(40, 20), 5, luma);
        assert_eq!(
            (gray.width, gray.height, gray.data.len()),
            (200, 100, 20_000)
        );
        assert!(gray.data.iter().all(|&g| g.abs_diff(200) <= 1));
        let gray = enlarge(&img(600, 300), 1, luma);
        assert_eq!((gray.width, gray.height), (600, 300));
        assert_eq!(enlarge(&Image::default(), 1, luma).data.len(), 0);
        assert!(isolate(&gray).is_none());
        assert!(isolate(&Gray::default()).is_none());
    }

    /// Health numbers of real 1080p Valorant frames, cut at the built-in position.
    const REAL: [(&[u8], f32); 2] = [
        (include_bytes!("../tests/valorant_20_74x46.rgb"), 20.0),
        (include_bytes!("../tests/valorant_100_74x46.rgb"), 100.0),
    ];

    fn picture(width: u32, height: u32, rgb: &[u8]) -> Image {
        Image {
            width,
            height,
            rgba: rgb
                .chunks(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
        }
    }

    /// The real glyphs drawn in another colour on another background and scale. `digits` picks
    /// one or both of them, in order.
    fn repaint(
        text: [u8; 3],
        back: impl Fn(f32, f32) -> [u8; 3],
        scale: f32,
        digits: &[u32],
    ) -> Image {
        let source = picture(74, 46, REAL[0].0);
        // The green channel is 184 in the text and below 130 around it.
        let ink = |x: f32, y: f32| {
            let pixel = |x: f32, y: f32| {
                let p = source.pixel((x as u32).min(73), (y as u32).min(45));
                f32::from(p[1])
            };
            let (fx, fy) = (x.fract(), y.fract());
            let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
            let top = mix(pixel(x, y), pixel(x + 1.0, y), fx);
            let bottom = mix(pixel(x, y + 1.0), pixel(x + 1.0, y + 1.0), fx);
            ((mix(top, bottom, fy) - 130.0) / 50.0).clamp(0.0, 1.0)
        };
        let (width, height) = ((74.0 * scale) as u32, (46.0 * scale) as u32);
        let rgba = (0..width * height)
            .flat_map(|i| {
                let (x, y) = ((i % width) as f32 / scale, (i / width) as f32 / scale);
                let slot = (((x - 13.0) / 24.0).max(0.0) as usize).min(digits.len());
                // Each glyph of the frame fills a cell 24 pixels wide.
                let ink = digits.get(slot).map_or(0.0, |&digit| {
                    ink(x - slot as f32 * 24.0 + digit as f32 * 24.0, y)
                });
                let b = back(x, y);
                let c = |i: usize| (f32::from(b[i]) * (1.0 - ink) + f32::from(text[i]) * ink) as u8;
                [c(0), c(1), c(2), 255]
            })
            .collect();
        Image {
            width,
            height,
            rgba,
        }
    }

    fn engine() -> Option<Ocr> {
        use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
        // SAFETY: affects only this test thread.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let ocr = Ocr::new().ok();
        if ocr.is_none() {
            eprintln!("skipped: no text recogniser installed");
        }
        ocr
    }

    #[test]
    fn the_real_health_number_is_read_on_any_background_and_scale() {
        let Some(ocr) = engine() else { return };
        let read = |img: &Image| ocr.read_number(img, 100.0).unwrap();
        for (rgb, value) in REAL {
            assert_eq!(read(&picture(74, 46, rgb)), NumberReading::Value(value));
        }
        let brick = |x: f32, y: f32| {
            let dark = (x + y * 0.4) % 23.0 < 2.0;
            if dark { [70, 40, 30] } else { [190, 140, 95] }
        };
        let backs: [&dyn Fn(f32, f32) -> [u8; 3]; 4] = [
            &brick,
            &|_, y| [(20.0 + y) as u8; 3],
            &|x, _| [160, 60 + (x * 0.3) as u8, 55],
            &|_, y| [205, 205, (190.0 - y) as u8],
        ];
        for scale in [0.67, 1.0, 1.34, 2.0] {
            for (i, back) in backs.iter().enumerate() {
                // Nothing is drawn for a glyph far outside of the frame.
                for (digits, value) in [
                    (&[0, 1][..], 20.0),
                    (&[0], 2.0),
                    (&[0, 0], 22.0),
                    (&[9, 1], 0.0),
                ] {
                    let img = repaint([245; 3], back, scale, digits);
                    assert_eq!(
                        read(&img),
                        NumberReading::Value(value),
                        "background {i}, scale {scale}"
                    );
                }
                assert_eq!(
                    read(&repaint([245; 3], back, scale, &[])),
                    NumberReading::Nothing
                );
            }
        }
    }

    #[test]
    fn a_digit_lost_in_a_light_background_is_not_dropped_from_the_number() {
        let Some(ocr) = engine() else { return };
        let half = |x: f32, _: f32| if x > 36.0 { [245; 3] } else { [90, 80, 70] };
        let img = repaint([245; 3], half, 1.0, &[0, 1]);
        assert_eq!(
            ocr.read_number(&img, 100.0).unwrap(),
            NumberReading::Nothing
        );
    }

    /// Both team scores of real 1080p frames, own team above, on a bright wall, in the dark and
    /// in front of the sky.
    const SCORES: [&[u8]; 3] = [
        include_bytes!("../tests/valorant_score_bright_44x68.rgb"),
        include_bytes!("../tests/valorant_score_dark_44x68.rgb"),
        include_bytes!("../tests/valorant_score_sky_44x68.rgb"),
    ];

    #[test]
    fn the_real_scores_are_read_and_known_again_on_any_background() {
        let Some(ocr) = engine() else { return };
        let halves = SCORES.iter().flat_map(|s| s.chunks(s.len() / 2));
        let found: Vec<_> = halves
            .map(|half| Digits::find(&picture(44, 34, half)).unwrap())
            .collect();
        assert_eq!(found.len(), 6);
        for digits in &found {
            let read = ocr.read_digits(digits, 99.0).unwrap();
            assert_eq!(read, NumberReading::Value(0.0));
            assert!(digits.same_as(&found[0]));
        }
        let health = |digits: &[u32]| {
            Digits::find(&repaint([245; 3], |_, _| [60, 70, 80], 1.0, digits)).unwrap()
        };
        assert!(!health(&[0]).same_as(&health(&[9, 1])));
        assert!(!health(&[0]).zero && !health(&[0, 1]).zero && health(&[9, 1]).zero);
        // The pill without a number, and a picture without anything.
        let pill = Image {
            width: 44,
            height: 34,
            rgba: [66, 66, 66, 255].repeat(44 * 34),
        };
        assert!(Digits::find(&pill).is_none() && Digits::find(&Image::default()).is_none());
    }

    #[test]
    fn windows_reads_a_small_health_number() {
        let Some(ocr) = engine() else { return };
        const SEVEN: [u8; 7] = [
            0b11111, 0b00001, 0b00010, 0b00100, 0b00100, 0b01000, 0b01000,
        ];
        const FIVE: [u8; 7] = [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ];
        let lit = |x: u32, y: u32| {
            let (x, y) = (x as i32 / 3 - 4, y as i32 / 3 - 3);
            let (glyph, x) = if x < 6 { (SEVEN, x) } else { (FIVE, x - 7) };
            (0..5).contains(&x) && (0..7).contains(&y) && glyph[y as usize] >> (4 - x) & 1 == 1
        };
        let (width, height) = (60, 39);
        let rgba = (0..width * height)
            .flat_map(|i| {
                if lit(i % width, i / width) {
                    [240; 4]
                } else {
                    [30; 4]
                }
            })
            .collect();
        let img = Image {
            width,
            height,
            rgba,
        };
        assert_eq!(
            ocr.read_number(&img, 100.0).unwrap(),
            NumberReading::Value(75.0)
        );
    }
}
