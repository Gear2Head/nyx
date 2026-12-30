//! The history on disk, only while the user keeps it there: one file that Windows encrypts for this
//! user on this computer.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

use crate::{key::holds_key, rich::Copy};

/// Encrypts and opens the file for this user, as the hub does with its own secrets.
#[derive(Clone, Copy)]
pub struct Seal {
    pub close: fn(&[u8]) -> Result<Vec<u8>, String>,
    pub open: fn(&[u8]) -> Result<Vec<u8>, String>,
}

/// More than a full history takes; a bigger file is none of Nyx's.
const MAX_FILE: u64 = 64 << 20;

/// The copies kept at `path`, newest first; none when there is no file.
pub fn read(path: &Path, seal: Seal) -> Result<Vec<Copy>, String> {
    let sealed = match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
        Ok(file) if file.len() > MAX_FILE => return Err("dosya çok büyük".into()),
        Ok(_) => fs::read(path).map_err(|e| e.to_string())?,
    };
    let plain = (seal.open)(&sealed)?;
    let copies: Vec<Copy> = serde_json::from_slice(&plain).map_err(|_| "dosya bozuk")?;
    Ok(copies.into_iter().filter_map(allowed).collect())
}

/// Replaces the file with `copies`, whole or not at all.
pub fn write(path: &Path, seal: Seal, copies: Vec<Copy>) -> Result<(), String> {
    let copies: Vec<Copy> = copies.into_iter().filter_map(allowed).collect();
    let plain = serde_json::to_vec(&copies).map_err(|e| e.to_string())?;
    let sealed = (seal.close)(&plain)?;
    let part = path.with_extension("part");
    let put = || {
        let mut file = File::create(&part)?;
        file.write_all(&sealed)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&part, path)
    };
    put().map_err(|e: io::Error| e.to_string())
}

/// Deletes the file, and what a broken-off save left.
pub fn delete(path: &Path) -> io::Result<()> {
    for file in [path.with_extension("part"), path.to_owned()] {
        match fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// What of a copy may be on the disk. Nothing with a key gets here, but this is the last door, and
/// an older file may hold one that is only known now.
fn allowed(mut copy: Copy) -> Option<Copy> {
    if holds_key(&copy.text) {
        return None;
    }
    strip(&mut copy);
    Some(copy)
}

/// Takes the formatting away when it holds a key that its text does not show, as a link may.
pub fn strip(copy: &mut Copy) {
    copy.html.take_if(|html| holds_key(&html.text));
    copy.rtf.take_if(|rtf| holds_key(rtf));
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::rich::Html;

    /// Turns every bit, so nothing stands there as it was.
    pub const FLIP: Seal = Seal {
        close: |plain| Ok(plain.iter().map(|b| !b).collect()),
        open: |sealed| Ok(sealed.iter().map(|b| !b).collect()),
    };

    pub fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nyx-clip-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_history_comes_back_and_goes_for_good() {
        let dir = folder("disk");
        let path = dir.join("clip-history.bin");
        assert_eq!(read(&path, FLIP), Ok(Vec::new()));
        let mut copy = Copy::from("ğüş");
        copy.rtf = Some("{\\rtf1 a}".into());
        copy.at = 5;
        let copies = vec![copy, Copy::from("b")];
        write(&path, FLIP, copies.clone()).unwrap();
        assert_eq!(read(&path, FLIP), Ok(copies.clone()));
        let sealed = fs::read(&path).unwrap();
        assert!(!sealed.windows(4).any(|w| w == "ğü".as_bytes()));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no part is left");
        fs::write(&path, b"bozuk").unwrap();
        assert!(read(&path, FLIP).is_err());
        fs::write(path.with_extension("part"), b"x").unwrap();
        delete(&path).unwrap();
        delete(&path).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        // Where Windows cannot encrypt it, nothing is written.
        let shut = Seal {
            close: |_| Err("kapalı".into()),
            ..FLIP
        };
        assert!(write(&path, shut, copies).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_last_door_lets_no_key_through() {
        let key = format!("ghp_{}", "a1B2".repeat(9));
        assert_eq!(allowed(Copy::from(key.as_str())), None);
        let mut copy = Copy::from("bağlantı");
        copy.rtf = Some(format!("{{\\rtf1 {key}}}"));
        let raw = format!("StartFragment:0038\r\nEndFragment:0100\r\n<a href=\"?k={key}\">bağ</a>");
        let raw = raw.replace("0100", &format!("{:04}", raw.len()));
        copy.html = Html::read(raw.as_bytes());
        assert!(copy.html.is_some());
        assert_eq!(allowed(copy), Some(Copy::from("bağlantı")));
    }
}
