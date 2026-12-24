//! Files and folders by spoken name: an index of the folders the user chose, a matcher for
//! references such as "src içindeki dashboard css", and the checks before one is opened or a new
//! one is made. Only [`read`] and [`twins()`] look at what a file holds. A name that fits several entries is
//! answered with all of them, never with a guess. Every path that leaves this crate went through
//! [`nyx_kubra::root`]: it is real, on a local drive and inside a chosen folder.

mod heard;
mod index;
mod recent;
mod resolve;
mod target;
mod text;
mod twins;

use std::path::{Path, PathBuf};

pub use heard::{repair, spoken_kind};
pub use index::Finder;
pub use resolve::{Found, New, Want, pick, subject};
pub use target::{Opened, create, open};
pub use text::{MAX_BYTES, Text, read, reads};
pub use twins::{Limits, MIN_SIZE, Report, Twins, named_root, twins};

/// The most folders the user may choose.
pub const MAX_ROOTS: usize = 8;

/// An indexed entry: its chosen folder and the path below it, empty for the folder itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub root: PathBuf,
    pub rel: String,
}

impl Hit {
    /// The path from the chosen folder's own name on, as the user sees it.
    pub fn label(&self) -> String {
        let root = self
            .root
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        if self.rel.is_empty() {
            root
        } else {
            format!("{root}\\{}", self.rel)
        }
    }
}

/// `text` as a folder to index: a real folder on a local drive, by its plain path; no drive's
/// root, system folder, network path or whole profile.
pub fn check_root(text: &str) -> Result<PathBuf, String> {
    nyx_kubra::root::real_root(Path::new(text.trim()))
        .and_then(|real| nyx_kubra::root::plain(&real))
}

/// The chosen folder `root` by its plain path, refused once a link took its place and leads
/// somewhere the user did not choose.
pub(crate) fn unmoved(root: &Path) -> Result<PathBuf, String> {
    use nyx_kubra::root::inside;
    let real = check_root(&root.to_string_lossy())?;
    if inside(&real, root) && inside(root, &real) {
        Ok(real)
    } else {
        Err("Bu klasörün yerinde artık bir bağlantı var; Ayarlar'dan yeniden ekle.".into())
    }
}

/// A fresh folder for a test under the build folder, removed at its end: the temp folder is
/// inside AppData, which is never a root.
#[cfg(test)]
pub(crate) struct Temp(pub PathBuf);

#[cfg(test)]
impl Temp {
    pub fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(r"..\..\target\paths-tests")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// A chosen folder `name` in here holding `files`; a name ending in `/` is a folder.
    pub fn root(&self, name: &str, files: &[&str]) -> PathBuf {
        let root = self.0.join(name);
        std::fs::create_dir_all(&root).unwrap();
        for file in files {
            let path = root.join(file);
            if file.ends_with('/') {
                std::fs::create_dir_all(path).unwrap();
            } else {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "x").unwrap();
            }
        }
        check_root(&root.to_string_lossy()).unwrap()
    }
}

#[cfg(test)]
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
pub(crate) fn junction(link: &Path, target: &Path) {
    let done = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_local_folder_can_be_chosen() {
        let temp = Temp::new("check-root");
        let root = temp.root("Notlar", &[]);
        assert!(root.is_absolute() && !root.to_string_lossy().starts_with(r"\\?\"));
        let system = std::env::var("SystemRoot").unwrap();
        for bad in [
            "",
            "Notlar",
            r"C:\",
            r"\\server\share",
            r"\\?\C:\Users",
            r"\\.\C:\Users",
            system.as_str(),
        ] {
            assert!(check_root(bad).is_err(), "{bad:?}");
        }
    }
}
