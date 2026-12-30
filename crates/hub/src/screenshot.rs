//! "Ekran görüntüsü al": the monitor under the pointer, saved as a PNG in the Pictures folder.
//! Nothing is sent anywhere. Runs on a command thread.

use std::{fs, path::PathBuf};

use image::ExtendedColorType;
use windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    },
    core::GUID,
};

use crate::{gate, island::clock};

/// A folder of the user's, wherever it was moved to.
pub fn known(id: &GUID) -> Result<PathBuf, String> {
    // SAFETY: on success the string is Windows' own, read and freed once.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map_err(|e| e.message())?;
        let out = path.to_string().map_err(|e| e.to_string());
        CoTaskMemFree(Some(path.0 as _));
        Ok(PathBuf::from(out?))
    }
}

pub fn file_name(now: clock::Now, kind: &str) -> String {
    format!(
        "Nyx {}-{:02}-{:02} {:02}.{:02}.{:02}.{:03}.{kind}",
        now.year, now.month, now.day, now.hour, now.minute, now.second, now.millis
    )
}

pub fn take() -> Result<String, String> {
    gate::pass("capture")?;
    let failed = |why: String| format!("Ekran görüntüsü kaydedilemedi: {why}");
    let shot = nyx_clip::capture()?;
    let folder = known(&FOLDERID_Pictures).map_err(failed)?.join("Nyx");
    fs::create_dir_all(&folder).map_err(|e| failed(e.to_string()))?;
    image::save_buffer(
        folder.join(file_name(clock::now(), "png")),
        shot.pixels.as_bytes(),
        shot.width(),
        shot.height(),
        ExtendedColorType::Rgba8,
    )
    .map_err(|e| failed(e.to_string()))?;
    Ok("Ekran görüntüsünü Resimler klasöründeki Nyx klasörüne kaydettim.".to_owned())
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
        assert_eq!(file_name(now, "png"), "Nyx 2026-03-04 05.06.07.008.png");
    }
}
