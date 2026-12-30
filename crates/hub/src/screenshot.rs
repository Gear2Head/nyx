//! "Ekran görüntüsü al": the monitor under the pointer, on the clipboard and saved as a PNG in the
//! Pictures folder; Win+Alt+S takes only a framed part and leaves it on the clipboard. Either
//! shows on the island for a moment. Nothing is sent anywhere.

use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

use image::{ExtendedColorType, ImageFormat};
use nyx_clip::Shot;
use slint::{Rgba8Pixel, SharedPixelBuffer};
use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
};

use crate::{
    gate,
    island::{self, clock},
};

/// The user's Pictures folder, wherever it was moved to.
fn pictures() -> Result<PathBuf, String> {
    // SAFETY: on success the string is Windows' own, read and freed once.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None)
            .map_err(|e| e.message())?;
        let out = path.to_string().map_err(|e| e.to_string());
        CoTaskMemFree(Some(path.0 as _));
        Ok(PathBuf::from(out?))
    }
}

fn file_name(now: clock::Now) -> String {
    format!(
        "Nyx {}-{:02}-{:02} {:02}.{:02}.{:02}.{:03}.png",
        now.year, now.month, now.day, now.hour, now.minute, now.second, now.millis
    )
}

/// Runs on a command thread.
pub fn take() -> Result<String, String> {
    gate::pass("capture")?;
    let shot = nyx_clip::capture()?;
    let copied = nyx_clip::copy_picture(&shot).is_ok();
    let saved = save(&shot.pixels, None);
    let file = saved.as_ref().ok().cloned();
    // Fails only when the loop has ended. Where it would not be seen, the answer tells all.
    let _ = slint::invoke_from_event_loop(move || {
        let _ = island::show_shot(shot, file, copied);
    });
    saved?;
    Ok(if copied {
        "Ekran görüntüsünü panoya ve Resimler klasöründeki Nyx klasörüne koydum."
    } else {
        "Ekran görüntüsünü Resimler klasöründeki Nyx klasörüne kaydettim ama panoya koyamadım."
    }
    .to_owned())
}

/// Lets the user frame a part of the monitor under the pointer. Runs on the main thread.
pub fn region() {
    let begun = gate::pass("capture").and_then(|()| nyx_clip::frame(framed));
    if let Err(e) = begun {
        nyx_light::win::error_box(&e);
    }
}

fn framed(part: Shot) {
    let copied = nyx_clip::copy_picture(&part);
    // Where the island cannot show it, it is pinned at once, so the user sees it was taken.
    if let Err(still) = island::show_shot(part, None, copied.is_ok()) {
        still.pin();
        if let Err(e) = copied {
            nyx_light::win::error_box(&e);
        }
    }
}

/// Writes `pixels` over `file`, or as a new one in the Pictures folder, and answers where.
pub fn save(
    pixels: &SharedPixelBuffer<Rgba8Pixel>,
    file: Option<&Path>,
) -> Result<PathBuf, String> {
    let failed = |why: String| format!("Ekran görüntüsü kaydedilemedi: {why}");
    let path = match file {
        Some(file) => file.to_owned(),
        None => {
            let folder = pictures().map_err(failed)?.join("Nyx");
            fs::create_dir_all(&folder).map_err(|e| failed(e.to_string()))?;
            folder.join(file_name(clock::now()))
        }
    };
    let png = png(pixels).map_err(|e| failed(e.to_string()))?;
    // Beside it first, so a full disk costs no picture that is there already.
    let part = path.with_extension("part");
    let written = fs::write(&part, png).and_then(|()| fs::rename(&part, &path));
    written.map_err(|e| {
        let _ = fs::remove_file(&part);
        failed(e.to_string())
    })?;
    Ok(path)
}

fn png(pixels: &SharedPixelBuffer<Rgba8Pixel>) -> image::ImageResult<Vec<u8>> {
    let mut png = Cursor::new(Vec::new());
    image::write_buffer_with_format(
        &mut png,
        pixels.as_bytes(),
        pixels.width(),
        pixels.height(),
        ExtendedColorType::Rgba8,
        ImageFormat::Png,
    )?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_named_by_their_moment() {
        let now = clock::Now {
            year: 2026,
            month: 3,
            day: 4,
            hour: 5,
            minute: 6,
            second: 7,
            millis: 8,
        };
        assert_eq!(file_name(now), "Nyx 2026-03-04 05.06.07.008.png");
    }

    #[test]
    fn saving_again_leaves_only_the_newer_picture() {
        let folder = std::env::temp_dir().join(format!("nyx-shot-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.png");
        let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(3, 2);
        for shade in [10, 200] {
            pixels
                .make_mut_slice()
                .fill(Rgba8Pixel::new(shade, 0, 0, 255));
            assert_eq!(save(&pixels, Some(&file)), Ok(file.clone()));
            let back = image::load_from_memory(&fs::read(&file).unwrap()).unwrap();
            assert_eq!(back.to_rgba8().as_raw(), pixels.as_bytes());
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
