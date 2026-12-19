//! Kübra's settings on disk, next to the hub's: on or off, the root folder, the code's hash and
//! the wrong-code guard. A missing or broken file reads as off with no code.

use std::{
    fs, io,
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
}

impl Config {
    pub fn load(path: &Path) -> Self {
        let config: Self = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            // On without a code is a file edited by hand; it stays off.
            on: config.on && config.code.is_some(),
            ..config
        }
    }

    /// Writes a whole new file first, so a broken-off save keeps the old one.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let part = path.with_extension("json.part");
        fs::write(&part, serde_json::to_vec_pretty(self)?)?;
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
        };
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path), config);
        let _ = fs::remove_dir_all(&dir);
    }
}
