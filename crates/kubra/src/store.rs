//! Kübra's settings on disk, next to the hub's: on or off, the root folder, the code's hash and
//! the wrong-code guard. A missing or broken file reads as off with no code.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::code::{Guard, Hashed};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Off until the user sets a code and turns it on.
    pub on: bool,
    /// The folder root actions are confined to; none until the user chooses one.
    pub root: Option<PathBuf>,
    pub code: Option<Hashed>,
    pub guard: Guard,
    /// Why a file that is there gave only the defaults, for the user to be told.
    #[serde(skip)]
    pub lost: Option<Lost>,
}

/// Why the settings on disk could not be used. Neither costs the user what the file holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lost {
    /// It could not be read; [`Config::save`] refuses to put anything in its place.
    Unread(String),
    /// It does not parse; [`Config::save`] keeps it as `kubra.json.bad`.
    Broken,
}

impl Config {
    pub fn load(path: &Path) -> Self {
        let lost = |lost| Self {
            lost: Some(lost),
            ..Self::default()
        };
        let config: Self = match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| lost(Lost::Broken)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(e) => lost(Lost::Unread(e.to_string())),
        };
        Self {
            // On without a code is a file edited by hand; it stays off.
            on: config.on && config.code.is_some(),
            ..config
        }
    }

    /// Writes a whole new file first and has it on the disk, so neither a broken-off save nor a
    /// power cut costs the old one.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(Lost::Unread(why)) = &self.lost {
            return Err(io::Error::other(format!("kubra.json okunamadı: {why}")));
        }
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        if fs::read(path).is_ok_and(|old| serde_json::from_slice::<Self>(&old).is_err()) {
            fs::copy(path, path.with_extension("json.bad"))?;
        }
        let part = path.with_extension("json.part");
        let mut file = File::create(&part)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&part, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_or_hand_edited_file_stays_off() {
        let dir = std::env::temp_dir().join(format!("nyx-kubra-store-{}", std::process::id()));
        let path = dir.join("kubra.json");
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(Config::load(&path), Config::default());
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, b"{ broken").unwrap();
        assert!(!Config::load(&path).on);
        fs::write(&path, br#"{"on": true}"#).unwrap();
        assert!(!Config::load(&path).on, "on without a code");
        let config = Config {
            on: true,
            root: Some("C:\\x".into()),
            code: Some(Hashed {
                salt: "00".into(),
                hash: "11".into(),
                rounds: 1_000,
            }),
            guard: Guard::default(),
            lost: None,
        };
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path), config);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_never_wipes_a_code_that_could_not_be_read() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = std::env::temp_dir().join(format!("nyx-kubra-kept-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("kubra.json");
        let bad = dir.join("kubra.json.bad");
        // From before the root and the guard: it loads as it is.
        let old = r#"{"on": true, "code": {"salt": "00", "hash": "11", "rounds": 1000}}"#;
        fs::write(&path, old).unwrap();
        let config = Config::load(&path);
        assert!(config.on && config.code.is_some() && config.lost.is_none());
        config.save(&path).unwrap();
        assert!(!bad.exists());
        // Broken by hand: off without a code, and kept aside by the first save only.
        let broken = &old[..old.len() - 1];
        fs::write(&path, broken).unwrap();
        let mut config = Config::load(&path);
        assert!(!config.on && config.code.is_none());
        assert_eq!(config.lost, Some(Lost::Broken));
        for root in ["C:\\x", "C:\\y"] {
            config.root = Some(root.into());
            config.save(&path).unwrap();
            assert_eq!(fs::read_to_string(&bad).unwrap(), broken);
        }
        // Held by another program while it is read, free again when a choice is saved.
        fs::write(&path, old).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let blind = Config::load(&path);
        drop(held);
        assert!(!blind.on && matches!(blind.lost, Some(Lost::Unread(_))));
        assert!(blind.save(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), old);
        let _ = fs::remove_dir_all(&dir);
    }
}
