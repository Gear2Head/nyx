//! Which drop zones make sense for a set of dragged paths.

use std::path::{Path, PathBuf};

use crate::convert::is_supported_image;
use crate::shelf::is_file_or_dir;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Keep,
    Convert,
    Zip,
    CopyPath,
    Send,
}

/// Empty if there is nothing to act on or any path is not a regular file or folder.
pub fn zones_for(paths: &[PathBuf], send_enabled: bool) -> Vec<Zone> {
    if paths.is_empty() || !paths.iter().all(|p| is_file_or_dir(p)) {
        return Vec::new();
    }
    let all = |f: fn(&Path) -> bool| paths.iter().all(|p| f(p));
    let mut zones = vec![Zone::Keep];
    if all(|p| p.is_file() && is_supported_image(p)) {
        zones.push(Zone::Convert);
    }
    zones.extend([Zone::Zip, Zone::CopyPath]);
    if send_enabled && all(Path::is_file) {
        zones.push(Zone::Send);
    }
    zones
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use Zone::*;

    #[test]
    fn depends_on_the_paths_and_the_send_switch() {
        let dir = TestDir::new();
        let png = dir.file("a.PNG", b"");
        let txt = dir.file("b.txt", b"");
        let folder = dir.path().to_path_buf();

        assert_eq!(
            zones_for(std::slice::from_ref(&png), true),
            [Keep, Convert, Zip, CopyPath, Send]
        );
        assert_eq!(zones_for(&[png.clone(), txt], false), [Keep, Zip, CopyPath]);
        assert_eq!(zones_for(&[png, folder], true), [Keep, Zip, CopyPath]);
        assert!(zones_for(&[], true).is_empty());
        assert!(zones_for(&[dir.path().join("missing")], true).is_empty());
    }
}
