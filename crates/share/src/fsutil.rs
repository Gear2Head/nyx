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
