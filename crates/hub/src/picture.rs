//! The text in the newest screenshot, in the picture or picture file on the clipboard, or in a
//! picture file dropped on the island, read by Windows itself. The picture is only looked at: nothing of it is kept, and it goes to no model.

use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    time::SystemTime,
};

use image::{ImageReader, Limits};
use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_Pictures, FOLDERID_Screenshots, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
};

/// The largest file that is opened; a screenshot of three 4K monitors is about half of it.
const MAX_BYTES: u64 = 64 << 20;
/// The most pixels, as for a monitor in `crates/clip/src/ocr.rs`, and the longest side.
const MAX_PIXELS: u64 = 8192 * 8192;
const MAX_SIDE: u32 = 16_384;
/// The most files of a folder that are looked at.
const MAX_FILES: usize = 50_000;

const NO_SHOT: &str = "Ekran Görüntüleri klasöründe bir resim bulamadım.";
const NO_PICTURE: &str = "Panoda bir resim yok.";
const NO_TEXT: &str = "Resimde okunacak bir yazı bulamadım.";
const TOO_BIG: &str = "Resim çok büyük, okuyamadım.";
const UNREADABLE: &str = "Resmi açamadım.";

/// The text in the newest screenshot. Reads the disk, so never on the main thread.
pub(crate) fn newest() -> Result<String, String> {
    of_file(&latest(&folders()).ok_or(NO_SHOT)?)
}

/// The text in the picture on the clipboard, or in the picture file copied there.
pub(crate) fn copied() -> Result<String, String> {
    if let Some(read) = nyx_clip::copied_picture_text() {
        return text(read?);
    }
    let file = nyx_clip::copied_file().filter(|path| picture(path));
    of_file(&file.ok_or(NO_PICTURE)?)
}

/// The text in the picture file at `path`, which passes [`picture`]. Reads the disk, so never on
/// the main thread.
pub(crate) fn of_file(path: &Path) -> Result<String, String> {
    let (rgba, width, height) = open(path)?;
    text(nyx_clip::picture_text(&rgba, width, height)?)
}

fn text(text: String) -> Result<String, String> {
    if text.trim().is_empty() {
        Err(NO_TEXT.into())
    } else {
        Ok(text)
    }
}

/// Where Windows puts screenshots: the folder it names, wherever the user or OneDrive moved it, and
/// the usual one beside it.
fn folders() -> Vec<PathBuf> {
    let known = |id| {
        // SAFETY: Windows allocated the path; it is freed once, after it was copied.
        unsafe {
            let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let text = path.to_string();
            CoTaskMemFree(Some(path.0.cast()));
            text.ok().map(PathBuf::from)
        }
    };
    let usual = known(&FOLDERID_Pictures).map(|pictures| pictures.join("Screenshots"));
    let mut folders: Vec<PathBuf> = known(&FOLDERID_Screenshots)
        .into_iter()
        .chain(usual)
        .collect();
    folders.dedup();
    folders
}

/// The picture in `folders` that was written last. A link is none, as it may lead anywhere.
fn latest(folders: &[PathBuf]) -> Option<PathBuf> {
    let shots = |folder: &PathBuf| {
        let entries = fs::read_dir(folder).ok()?;
        Some(entries.flatten().take(MAX_FILES).filter_map(|entry| {
            let path = entry.path();
            let meta = entry.metadata().ok()?;
            let shot = meta.is_file() && meta.len() > 0 && picture(&path);
            shot.then(|| (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), path))
        }))
    };
    folders
        .iter()
        .filter_map(shots)
        .flatten()
        .max()
        .map(|(_, path)| path)
}

/// Whether `path` is named as a picture that can be read.
pub(crate) fn picture(path: &Path) -> bool {
    let kind = path.extension().and_then(|kind| kind.to_str());
    kind.is_some_and(|kind| {
        ["png", "jpg", "jpeg"]
            .iter()
            .any(|known| kind.eq_ignore_ascii_case(known))
    })
}

/// The pixels of the picture at `path`, four bytes each, and its size.
fn open(path: &Path) -> Result<(Vec<u8>, u32, u32), String> {
    let meta = fs::metadata(path).map_err(|_| UNREADABLE)?;
    if !meta.is_file() {
        return Err(UNREADABLE.into());
    }
    if meta.len() > MAX_BYTES {
        return Err(TOO_BIG.into());
    }
    let bytes = fs::read(path).map_err(|_| UNREADABLE)?;
    let reader = |bytes| ImageReader::new(Cursor::new(bytes)).with_guessed_format();
    // The size stands at the start, so a small file that would unpack to gigabytes is not decoded.
    let size = reader(&bytes[..]).map_err(|_| UNREADABLE)?;
    let (width, height) = size.into_dimensions().map_err(|_| UNREADABLE)?;
    if width.max(height) > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(TOO_BIG.into());
    }
    let mut reader = reader(&bytes[..]).map_err(|_| UNREADABLE)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    reader.limits(limits);
    let rgba = reader.decode().map_err(|_| UNREADABLE)?.into_rgba8();
    let (width, height) = rgba.dimensions();
    Ok((rgba.into_raw(), width, height))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// A folder of its own, gone at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = format!("nyx-picture-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(folder);
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        /// A file `age` seconds old.
        fn file(&self, name: &str, bytes: &[u8], age: u64) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, bytes).unwrap();
            let at = SystemTime::now() - Duration::from_secs(age);
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(at).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_newest_picture_of_all_folders_is_taken() {
        let (one, two) = (Folder::new("one"), Folder::new("two"));
        let folders = [one.0.clone(), two.0.clone(), one.0.join("yok")];
        assert_eq!(latest(&folders), None);
        let old = one.file("Ekran görüntüsü 9.png", b"x", 500);
        assert_eq!(latest(&folders), Some(old));
        // Neither the name nor the order in the folder counts, and only pictures do.
        let newest = two.file("Ekran görüntüsü 1.PNG", b"x", 50);
        two.file("Ekran görüntüsü 2.png", b"x", 100);
        one.file("notlar.txt", b"x", 1);
        one.file("video.mp4", b"x", 1);
        one.file("boş.png", b"", 1);
        fs::create_dir(one.0.join("klasör.png")).unwrap();
        assert_eq!(latest(&folders), Some(newest));
        let jpeg = one.file("a.jpeg", b"x", 10);
        assert_eq!(latest(&folders), Some(jpeg));
    }

    #[test]
    fn a_picture_is_opened_within_its_bounds() {
        let folder = Folder::new("open");
        let png = |width, height| {
            let mut bytes = Vec::new();
            image::RgbImage::from_pixel(width, height, image::Rgb([1, 2, 3]))
                .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
                .unwrap();
            bytes
        };
        // The content decides, so a renamed one opens too.
        let path = folder.file("a.jpg", &png(20, 10), 1);
        let (rgba, width, height) = open(&path).unwrap();
        assert_eq!((width, height, rgba.len()), (20, 10, 800));
        assert_eq!(rgba[..4], [1, 2, 3, 255]);
        let wide = folder.file("b.png", &png(MAX_SIDE + 1, 1), 1);
        assert_eq!(open(&wide), Err(TOO_BIG.into()));
        // It says it is 60000 × 60000: refused by that alone.
        let mut bomb = png(20, 10);
        bomb[16..24].copy_from_slice(&[0, 0, 0xEA, 0x60, 0, 0, 0xEA, 0x60]);
        assert!(open(&folder.file("c.png", &bomb, 1)).is_err());
        let broken = folder.file("d.png", b"no picture", 1);
        assert_eq!(open(&broken), Err(UNREADABLE.into()));
    }

    #[test]
    fn a_picture_without_words_says_so() {
        assert_eq!(text(" \n".into()), Err(NO_TEXT.into()));
        assert_eq!(text("a".into()), Ok("a".into()));
    }
}
