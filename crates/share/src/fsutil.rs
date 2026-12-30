//! Writing new files without ever overwriting an existing one, and cleaning untrusted text.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

const MAX_COPIES: u32 = 1000;

/// A temporary file that is deleted on drop unless it gets published under its final name.
pub(crate) struct TempFile(PathBuf);

impl TempFile {
    pub fn create(dir: &Path) -> io::Result<(Self, File)> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!(".nyx-{}-{n}.part", std::process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok((Self(path), file)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    /// Moves the file to `stem.ext` in `dir`, or `stem (2).ext` and so on if taken.
    /// The name is reserved with `create_new`, so only our own placeholder is replaced.
    /// The file handle must already be closed.
    pub fn publish(self, dir: &Path, stem: &str, ext: &str) -> io::Result<PathBuf> {
        // A stem such as "CON" would name a device instead of a file.
        let stem = crate::localsend::sanitise_file_name(stem);
        for n in 1..=MAX_COPIES {
            let name = if n == 1 {
                format!("{stem}.{ext}")
            } else {
                format!("{stem} ({n}).{ext}")
            };
            let target = dir.join(name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
            {
                Ok(_) => {}
                // Windows reports a directory in the way as "permission denied".
                Err(e) if e.kind() == ErrorKind::AlreadyExists || target.is_dir() => continue,
                Err(e) => return Err(e),
            }
            if let Err(e) = fs::rename(&self.0, &target) {
                let _ = fs::remove_file(&target);
                return Err(e);
            }
            return Ok(target);
        }
        Err(io::Error::from(ErrorKind::AlreadyExists))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // After a successful publish there is nothing left under the temporary name.
        let _ = fs::remove_file(&self.0);
    }
}

/// Opens a plain file for reading, never what a link put in its place points to. It is the
/// open handle that is checked, so nothing can be swapped in between.
pub(crate) fn open_file(path: &Path) -> io::Result<(File, fs::Metadata)> {
    let not_a_file = || io::Error::from(ErrorKind::InvalidInput);
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT; shared to read and write, so it cannot be replaced.
        options.custom_flags(0x0020_0000).share_mode(0x1 | 0x2);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(not_a_file());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // A reparse point that is no link, such as a deduplicated file, has its bytes behind it:
        // open it the usual way while the first handle still holds its place.
        if meta.file_attributes() & 0x400 != 0 {
            return Ok((File::open(path)?, meta));
        }
    }
    Ok((file, meta))
}

/// Removes control characters and invisible or direction-changing characters that can
/// disguise text. Line breaks and tabs become spaces.
pub(crate) fn clean_text(text: &str) -> String {
    text.chars()
        .map(|c| {
            if matches!(c, '\t' | '\n' | '\r') {
                ' '
            } else {
                c
            }
        })
        .filter(|&c| {
            !c.is_control()
                && !matches!(c,
                    '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                    | '\u{2060}'..='\u{2069}' | '\u{feff}')
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    #[test]
    fn a_device_name_is_not_published() {
        let dir = TestDir::new();
        let (temp, file) = TempFile::create(dir.path()).unwrap();
        drop(file);
        let path = temp.publish(dir.path(), "CON", "png").unwrap();
        assert_eq!(path, dir.path().join("_CON.png"));
    }

    #[cfg(windows)]
    #[test]
    fn only_a_plain_file_is_opened_never_through_a_link() {
        let dir = TestDir::new();
        let file = dir.file("secret", b"s");
        assert!(open_file(&file).is_ok());
        assert!(open_file(dir.path()).is_err());
        let link = dir.path().join("link");
        // Making a link needs a right that not every account has.
        if std::os::windows::fs::symlink_file(&file, &link).is_ok() {
            assert!(open_file(&link).is_err());
        }
    }
}
