//! Image conversion: PNG becomes JPEG, every other supported format becomes PNG.

use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbImage};

use crate::fsutil::{TempFile, open_file};

const MAX_FILE_BYTES: u64 = 100 * 1024 * 1024;
const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 40_000_000;
const MAX_ALLOC: u64 = 384 * 1024 * 1024;
const JPEG_QUALITY: u8 = 90;

/// Judged by the extension only; `convert_image` checks the content.
pub fn is_supported_image(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["png", "jpg", "jpeg", "bmp", "gif", "webp"]
            .iter()
            .any(|known| e.eq_ignore_ascii_case(known))
    })
}

/// Converts `src` into a new file in `dest_dir` (normally the folder of `src`).
/// Only the first frame of an animation is kept.
pub fn convert_image(src: &Path, dest_dir: &Path) -> Result<PathBuf, String> {
    let (image, format) = load(src)?;
    let stem = src
        .file_stem()
        .map_or("resim".into(), |s| s.to_string_lossy());
    let ext = if format == ImageFormat::Png {
        "jpg"
    } else {
        "png"
    };
    let failed = || "Dönüştürülen resim kaydedilemedi.".to_string();

    let (temp, file) = TempFile::create(dest_dir).map_err(|_| failed())?;
    let mut out = BufWriter::new(file);
    if ext == "jpg" {
        let rgb = on_white(image);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
            .encode_image(&rgb)
            .map_err(|_| failed())?;
    } else {
        image
            .write_to(&mut out, ImageFormat::Png)
            .map_err(|_| failed())?;
    }
    out.flush().map_err(|_| failed())?;
    let file = out.into_inner().map_err(|_| failed())?;
    file.sync_all().map_err(|_| failed())?;
    drop(file);
    temp.publish(dest_dir, &stem, ext).map_err(|_| failed())
}

fn load(src: &Path) -> Result<(DynamicImage, ImageFormat), String> {
    let unreadable = || "Resim okunamadı ya da desteklenmiyor.".to_string();
    let too_big = || "Resim dönüştürmek için çok büyük.".to_string();

    let (file, meta) = open_file(src).map_err(|_| unreadable())?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(too_big());
    }
    let mut reader = ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .map_err(|_| unreadable())?;
    let format = reader.format().ok_or_else(unreadable)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);

    let mut decoder = reader.into_decoder().map_err(|_| unreadable())?;
    let (w, h) = decoder.dimensions();
    if w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(too_big());
    }
    if decoder.total_bytes() > MAX_ALLOC {
        return Err(too_big());
    }
    let orientation = decoder.orientation().ok();
    let mut image = DynamicImage::from_decoder(decoder).map_err(|_| unreadable())?;
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    Ok((image, format))
}

/// JPEG has no transparency; blend onto white so clear areas do not turn black.
fn on_white(image: DynamicImage) -> RgbImage {
    // Taken, not copied: a large picture is not held twice.
    if !image.color().has_alpha() {
        return image.into_rgb8();
    }
    let rgba = image.into_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let blend = |c: u8| ((u32::from(c) * u32::from(a) + 255 * u32::from(255 - a)) / 255) as u8;
        image::Rgb([blend(r), blend(g), blend(b)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    fn clear_png(dir: &TestDir) -> PathBuf {
        let path = dir.path().join("a.png");
        image::RgbaImage::new(4, 3).save(&path).unwrap();
        path
    }

    #[test]
    fn png_to_jpg_and_back_without_overwriting() {
        let dir = TestDir::new();
        let png = clear_png(&dir);

        let jpg = convert_image(&png, dir.path()).unwrap();
        assert_eq!(jpg, dir.path().join("a.jpg"));
        let pixels = image::open(&jpg).unwrap().to_rgb8();
        assert!(pixels.get_pixel(0, 0).0.iter().all(|&c| c > 250));

        let again = convert_image(&png, dir.path()).unwrap();
        assert_eq!(again, dir.path().join("a (2).jpg"));

        let back = convert_image(&jpg, dir.path()).unwrap();
        assert_eq!(back, dir.path().join("a (2).png"));
        assert_eq!(image::image_dimensions(&back).unwrap(), (4, 3));
    }

    #[test]
    fn format_comes_from_the_content() {
        let dir = TestDir::new();
        let data = std::fs::read(clear_png(&dir)).unwrap();
        let misnamed = dir.file("b.bmp", &data);
        let out = convert_image(&misnamed, dir.path()).unwrap();
        assert_eq!(out, dir.path().join("b.jpg"));
    }

    #[test]
    fn refuses_junk_and_huge_dimensions_and_leaves_nothing_behind() {
        let dir = TestDir::new();
        let junk = dir.file("j.png", b"not an image");
        assert!(convert_image(&junk, dir.path()).is_err());

        let huge = dir.path().join("wide.png");
        image::GrayImage::new(MAX_SIDE + 1, 1).save(&huge).unwrap();
        assert!(convert_image(&huge, dir.path()).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
