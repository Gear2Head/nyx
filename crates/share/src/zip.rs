//! Zipping files and folders. Links are never followed.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};

use ::zip::write::SimpleFileOptions;
use ::zip::{CompressionMethod, ZipWriter};

use crate::fsutil::TempFile;

#[derive(Clone, Copy)]
struct Caps {
    entries: usize,
    bytes: u64,
    depth: usize,
}

const CAPS: Caps = Caps {
    entries: 10_000,
    bytes: 2 * 1024 * 1024 * 1024,
    depth: 64,
};

struct Entry {
    source: PathBuf,
    name: String,
    is_dir: bool,
}

const FAILED: &str = "Arşiv oluşturulamadı.";
const TOO_BIG: &str = "Seçilenler arşivlemek için çok büyük.";

/// Writes a new archive into `dest_dir`: named after the single input, else "arsiv".
pub fn zip_paths(paths: &[PathBuf], dest_dir: &Path) -> Result<PathBuf, String> {
    zip_capped(paths, dest_dir, CAPS)
}

fn zip_capped(paths: &[PathBuf], dest_dir: &Path, caps: Caps) -> Result<PathBuf, String> {
    // Listed before the archive exists, so it cannot end up inside itself.
    let entries = collect(paths, caps)?;
    let stem = match paths {
        [only] if only.is_dir() => only.file_name(),
        [only] => only.file_stem(),
        _ => None,
    }
    .map_or("arsiv".into(), |s| s.to_string_lossy());

    let (temp, file) = TempFile::create(dest_dir).map_err(|_| FAILED)?;
    write(file, &entries, caps.bytes)?;
    Ok(temp.publish(dest_dir, &stem, "zip").map_err(|_| FAILED)?)
}

/// Writes a new archive of `files`, each a name and its text, into `dest_dir`.
pub fn zip_texts(files: &[(&str, String)], dest_dir: &Path, stem: &str) -> Result<PathBuf, String> {
    let (temp, file) = TempFile::create(dest_dir).map_err(|_| FAILED)?;
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut zip = ZipWriter::new(file);
    for (name, text) in files {
        zip.start_file(*name, options).map_err(|_| FAILED)?;
        zip.write_all(text.as_bytes()).map_err(|_| FAILED)?;
    }
    let file = zip.finish().map_err(|_| FAILED)?;
    file.sync_all().map_err(|_| FAILED)?;
    drop(file);
    Ok(temp.publish(dest_dir, stem, "zip").map_err(|_| FAILED)?)
}

fn collect(paths: &[PathBuf], caps: Caps) -> Result<Vec<Entry>, String> {
    if paths.is_empty() {
        return Err("Arşivlenecek dosya yok.".into());
    }
    let mut entries = Vec::new();
    let mut top_names = HashSet::new();
    let mut total = 0u64;
    for path in paths {
        let name = path
            .file_name()
            .ok_or("Bu konum arşivlenemez.")?
            .to_string_lossy()
            .into_owned();
        if !crate::shelf::is_file_or_dir(path) {
            return Err(format!("Dosya bulunamadı ya da bir bağlantı: {name}"));
        }
        // Two inputs with the same name from different folders.
        let mut unique = name.clone();
        let mut n = 1;
        while !top_names.insert(unique.to_lowercase()) {
            n += 1;
            unique = match name.rsplit_once('.') {
                Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
                _ => format!("{name} ({n})"),
            };
        }

        let mut stack = vec![(path.clone(), unique, 0)];
        while let Some((source, name, depth)) = stack.pop() {
            let meta = fs::symlink_metadata(&source).map_err(|_| FAILED)?;
            if !meta.is_file() && !meta.is_dir() {
                continue; // links, junctions, devices
            }
            if entries.len() >= caps.entries || depth > caps.depth {
                return Err("Seçilenlerde çok fazla ya da çok iç içe dosya var.".into());
            }
            if meta.is_dir() {
                for child in fs::read_dir(&source).map_err(|_| FAILED)? {
                    let child = child.map_err(|_| FAILED)?;
                    let child_name = format!("{name}/{}", child.file_name().to_string_lossy());
                    if stack.len() + entries.len() >= caps.entries {
                        return Err("Seçilenlerde çok fazla dosya var.".into());
                    }
                    stack.push((child.path(), child_name, depth + 1));
                }
            } else {
                total = total.saturating_add(meta.len());
                if total > caps.bytes {
                    return Err(TOO_BIG.into());
                }
            }
            entries.push(Entry {
                source,
                name,
                is_dir: meta.is_dir(),
            });
        }
    }
    Ok(entries)
}

fn write(file: File, entries: &[Entry], max_bytes: u64) -> Result<(), String> {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut zip = ZipWriter::new(file);
    let mut left = max_bytes;
    for entry in entries {
        if entry.is_dir {
            zip.add_directory(entry.name.as_str(), options)
                .map_err(|_| FAILED)?;
            continue;
        }
        zip.start_file(entry.name.as_str(), options)
            .map_err(|_| FAILED)?;
        // It may have been swapped for a link or grown since it was listed.
        if !fs::symlink_metadata(&entry.source).is_ok_and(|m| m.is_file()) {
            return Err(FAILED.into());
        }
        let source = File::open(&entry.source).map_err(|_| FAILED)?;
        let copied = io::copy(&mut source.take(left + 1), &mut zip).map_err(|_| FAILED)?;
        left = left.checked_sub(copied).ok_or(TOO_BIG)?;
    }
    zip.finish()
        .map_err(|_| FAILED)?
        .sync_all()
        .map_err(|_| FAILED)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    fn names(archive: &Path) -> Vec<String> {
        let zip = ::zip::ZipArchive::new(File::open(archive).unwrap()).unwrap();
        let mut names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        names.sort();
        names
    }

    #[test]
    fn zips_files_and_folders_under_unique_names() {
        let dir = TestDir::new();
        dir.file("src/sub/a.txt", b"hello");
        let other = dir.file("other/a.txt", b"x");
        let top = dir.file("a.txt", b"y");
        let src = dir.path().join("src");

        let first = zip_paths(std::slice::from_ref(&src), dir.path()).unwrap();
        assert_eq!(first, dir.path().join("src.zip"));
        assert_eq!(names(&first), ["src/", "src/sub/", "src/sub/a.txt"]);
        let second = zip_paths(&[src], dir.path()).unwrap();
        assert_eq!(second, dir.path().join("src (2).zip"));

        let both = zip_paths(&[top, other], dir.path()).unwrap();
        assert_eq!(both, dir.path().join("arsiv.zip"));
        assert_eq!(names(&both), ["a (2).txt", "a.txt"]);
    }

    #[test]
    fn zips_texts_without_replacing_an_older_archive() {
        let dir = TestDir::new();
        let files = [("a.txt", "ş".to_owned()), ("b.txt", String::new())];
        for name in ["tani.zip", "tani (2).zip"] {
            let archive = zip_texts(&files, dir.path(), "tani").unwrap();
            assert_eq!(archive, dir.path().join(name));
            assert_eq!(names(&archive), ["a.txt", "b.txt"]);
        }
    }

    #[test]
    fn enforces_caps_and_leaves_no_partial_archive() {
        let dir = TestDir::new();
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let big = dir.file("in/big", &[0; 100]);
        let folder = [dir.path().join("in")];

        assert!(zip_capped(&folder, &out, Caps { bytes: 99, ..CAPS }).is_err());
        assert!(zip_capped(&folder, &out, Caps { entries: 1, ..CAPS }).is_err());
        assert!(zip_capped(&folder, &out, Caps { depth: 0, ..CAPS }).is_err());
        assert!(zip_paths(&[], &out).is_err());
        assert!(zip_paths(&[dir.path().join("missing")], &out).is_err());

        // A failure while writing (the file grew past the cap) removes the temporary file.
        let entries = collect(std::slice::from_ref(&big), CAPS).unwrap();
        let (temp, file) = TempFile::create(&out).unwrap();
        assert!(write(file, &entries, 10).is_err());
        drop(temp);
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_links() {
        let dir = TestDir::new();
        let secret = dir.file("secret", b"s");
        dir.file("in/ok", b"o");
        let link = dir.path().join("in/link");
        std::os::unix::fs::symlink(&secret, &link).unwrap();

        let archive = zip_paths(&[dir.path().join("in")], dir.path()).unwrap();
        assert_eq!(names(&archive), ["in/", "in/ok"]);
        assert!(zip_paths(&[link], dir.path()).is_err());
    }
}
