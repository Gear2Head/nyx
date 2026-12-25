//! A small in-memory shelf of files and folders.

use std::fs;
use std::path::{Path, PathBuf};

pub const CAPACITY: usize = 20;

#[derive(Debug, Default)]
pub struct Shelf {
    items: Vec<PathBuf>,
}

/// True for a regular file or a folder. Links are not followed, so they are refused.
pub(crate) fn is_file_or_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() || m.is_dir())
}

fn same(a: &Path, b: &Path) -> bool {
    a == b || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

impl Shelf {
    pub fn new() -> Self {
        Self::default()
    }

    /// `Ok(true)` if added, `Ok(false)` if it was already on the shelf.
    pub fn add(&mut self, path: &Path) -> Result<bool, String> {
        if !is_file_or_dir(path) {
            return Err("Yalnızca var olan dosya veya klasörler rafa eklenebilir.".into());
        }
        let path = std::path::absolute(path).map_err(|_| "Dosya yolu geçersiz.".to_string())?;
        if self.items.iter().any(|item| same(item, &path)) {
            return Ok(false);
        }
        if self.items.len() >= CAPACITY {
            return Err(format!("Raf dolu (en fazla {CAPACITY} öğe)."));
        }
        self.items.push(path);
        Ok(true)
    }

    /// Takes an item off the shelf; the file itself is left alone.
    pub fn remove(&mut self, path: &Path) -> bool {
        let before = self.items.len();
        self.items.retain(|item| !same(item, path));
        self.items.len() != before
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn list(&self) -> &[PathBuf] {
        &self.items
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    #[test]
    fn adds_dedupes_removes_and_clears() {
        let dir = TestDir::new();
        let file = dir.file("a.txt", b"a");
        let mut shelf = Shelf::new();
        assert_eq!(shelf.add(&file), Ok(true));
        assert_eq!(shelf.add(&dir.path().join(".").join("a.txt")), Ok(false));
        assert_eq!(shelf.add(dir.path()), Ok(true));
        assert!(shelf.add(&dir.path().join("missing")).is_err());
        assert!(shelf.remove(&file));
        assert!(!shelf.remove(&file));
        assert!(file.exists());
        assert_eq!(shelf.list().len(), 1);
        shelf.clear();
        assert!(shelf.list().is_empty());
    }

    #[test]
    fn caps_the_item_count() {
        let dir = TestDir::new();
        let mut shelf = Shelf::new();
        for i in 0..CAPACITY {
            shelf.add(&dir.file(&format!("{i}"), b"")).unwrap();
        }
        assert!(shelf.add(&dir.file("extra", b"")).is_err());
        assert_eq!(shelf.add(&dir.path().join("0")), Ok(false));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links() {
        let dir = TestDir::new();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.file("a", b""), &link).unwrap();
        assert!(Shelf::new().add(&link).is_err());
    }
}
