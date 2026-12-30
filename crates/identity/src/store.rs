//! The profile and the recorded attempts, sealed before they reach the disk. A clip is pictures
//! only, sealed in pieces, so it is never a plain file and survives a PC switched off midway.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    code::CodeHash,
    session::{MAX_WAIT, Penalty},
};

pub const KEEP_MS: u64 = 7 * 24 * 60 * 60 * 1000;
pub const MAX_ATTEMPTS: usize = 20;
/// 30 s at 5 pictures a second.
pub const MAX_FRAMES: usize = 150;
const MAX_NAME: usize = 60;

/// Encrypts for this user; DPAPI on Windows.
pub trait Sealer {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, String>;
    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, String>;
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// Off until the owner turns it on.
    pub enabled: bool,
    pub guests: bool,
    pub code: Option<CodeHash>,
    pub voice: Option<Vec<f32>>,
    pub face: Option<Vec<f32>>,
}

impl Profile {
    /// On, and enough is enrolled to tell the owner apart and to let them back in.
    pub fn active(&self) -> bool {
        self.enabled && self.code.is_some() && self.voice.is_some()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    /// What the person typed as their name.
    pub name: String,
    /// The right code was typed during the recording.
    pub opened: bool,
}

/// A [`Penalty`] on the disk, its end in Unix milliseconds.
#[derive(Default, Serialize, Deserialize)]
struct Tries {
    wrong: u32,
    until: u64,
}

#[derive(Debug, PartialEq)]
pub struct Attempt {
    /// When it began, in Unix milliseconds.
    pub id: u64,
    pub meta: Meta,
}

pub struct Vault<S> {
    dir: PathBuf,
    sealer: S,
}

fn text(e: io::Error) -> String {
    e.to_string()
}

/// Never a half-written file in place of a whole one.
fn replace(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let part = path.with_extension("part");
    fs::write(&part, bytes).map_err(text)?;
    fs::rename(&part, path).map_err(text)
}

impl<S: Sealer> Vault<S> {
    pub fn new(dir: PathBuf, sealer: S) -> Self {
        Self { dir, sealer }
    }

    fn attempts(&self) -> PathBuf {
        self.dir.join("attempts")
    }

    fn attempt(&self, id: u64) -> PathBuf {
        self.attempts().join(id.to_string())
    }

    /// The default when none was saved; an error when one is there and cannot be read.
    pub fn profile(&self) -> Result<Profile, String> {
        let sealed = match fs::read(self.dir.join("profile.bin")) {
            Ok(sealed) => sealed,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Profile::default()),
            Err(e) => return Err(text(e)),
        };
        serde_json::from_slice(&self.sealer.open(&sealed)?).map_err(|e| e.to_string())
    }

    pub fn save_profile(&self, profile: &Profile) -> Result<(), String> {
        fs::create_dir_all(&self.dir).map_err(text)?;
        let plain = serde_json::to_vec(profile).map_err(|e| e.to_string())?;
        replace(&self.dir.join("profile.bin"), &self.sealer.seal(&plain)?)
    }

    /// What the wrong codes of an earlier run still bring at `now_ms`. A file that is there and
    /// cannot be read brings the longest wait, as breaking it must not give new tries.
    pub fn penalty(&self, now_ms: u64) -> Penalty {
        let read = || -> Option<Tries> {
            let sealed = match fs::read(self.dir.join("tries.bin")) {
                Ok(sealed) => sealed,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(Tries::default()),
                Err(_) => return None,
            };
            serde_json::from_slice(&self.sealer.open(&sealed).ok()?).ok()
        };
        read().map_or(
            Penalty {
                wrong: u32::MAX,
                left: MAX_WAIT,
            },
            |tries| Penalty {
                wrong: tries.wrong,
                left: tries.until.saturating_sub(now_ms).min(MAX_WAIT),
            },
        )
    }

    pub fn save_penalty(&self, penalty: Penalty, now_ms: u64) -> Result<(), String> {
        fs::create_dir_all(&self.dir).map_err(text)?;
        let tries = Tries {
            wrong: penalty.wrong,
            until: now_ms.saturating_add(penalty.left),
        };
        let plain = serde_json::to_vec(&tries).map_err(|e| e.to_string())?;
        replace(&self.dir.join("tries.bin"), &self.sealer.seal(&plain)?)
    }

    /// Makes the folder of a new attempt, dropping the oldest past [`MAX_ATTEMPTS`].
    pub fn begin(&self, now_ms: u64) -> Result<u64, String> {
        fs::create_dir_all(self.attempts()).map_err(text)?;
        let mut ids = self.ids();
        ids.sort_unstable();
        while ids.len() >= MAX_ATTEMPTS {
            self.delete(ids.remove(0))?;
        }
        let mut id = now_ms;
        while self.attempt(id).exists() {
            id += 1;
        }
        fs::create_dir(self.attempt(id)).map_err(text)?;
        self.set_meta(id, &Meta::default())?;
        Ok(id)
    }

    pub fn set_meta(&self, id: u64, meta: &Meta) -> Result<(), String> {
        let mut meta = meta.clone();
        meta.name = meta.name.chars().take(MAX_NAME).collect();
        let plain = serde_json::to_vec(&meta).map_err(|e| e.to_string())?;
        replace(
            &self.attempt(id).join("meta.bin"),
            &self.sealer.seal(&plain)?,
        )
    }

    pub fn meta(&self, id: u64) -> Meta {
        fs::read(self.attempt(id).join("meta.bin"))
            .ok()
            .and_then(|sealed| self.sealer.open(&sealed).ok())
            .and_then(|plain| serde_json::from_slice(&plain).ok())
            .unwrap_or_default()
    }

    /// Adds JPEG pictures to a clip. Fails once the attempt was deleted.
    pub fn append(&self, id: u64, frames: &[Vec<u8>]) -> Result<(), String> {
        let mut plain = Vec::new();
        for frame in frames {
            plain.extend((frame.len() as u32).to_le_bytes());
            plain.extend(frame);
        }
        let sealed = self.sealer.seal(&plain)?;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.attempt(id).join("clip.bin"))
            .map_err(text)?;
        let mut piece = (sealed.len() as u32).to_le_bytes().to_vec();
        piece.extend(sealed);
        file.write_all(&piece).map_err(text)
    }

    /// The pictures of a clip; a cut-off end is left out.
    pub fn frames(&self, id: u64) -> Vec<Vec<u8>> {
        fn piece<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
            let (length, after) = rest.split_first_chunk::<4>()?;
            let (piece, after) = after.split_at_checked(u32::from_le_bytes(*length) as usize)?;
            *rest = after;
            Some(piece)
        }
        let file = fs::read(self.attempt(id).join("clip.bin")).unwrap_or_default();
        let mut rest = file.as_slice();
        let mut frames = Vec::new();
        while let Some(sealed) = piece(&mut rest) {
            let Ok(plain) = self.sealer.open(sealed) else {
                break;
            };
            let mut inner = plain.as_slice();
            while let Some(frame) = piece(&mut inner) {
                if frames.len() == MAX_FRAMES {
                    return frames;
                }
                frames.push(frame.to_vec());
            }
        }
        frames
    }

    fn ids(&self) -> Vec<u64> {
        fs::read_dir(self.attempts())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .collect()
    }

    /// The newest first.
    pub fn list(&self) -> Vec<Attempt> {
        let mut ids = self.ids();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        ids.into_iter()
            .map(|id| Attempt {
                id,
                meta: self.meta(id),
            })
            .collect()
    }

    pub fn delete(&self, id: u64) -> Result<(), String> {
        match fs::remove_dir_all(self.attempt(id)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(text(e)),
            _ => Ok(()),
        }
    }

    /// Deletes what is older than [`KEEP_MS`].
    pub fn purge(&self, now_ms: u64) -> Result<(), String> {
        for id in self.ids() {
            if now_ms.saturating_sub(id) >= KEEP_MS {
                self.delete(id)?;
            }
        }
        Ok(())
    }

    /// Everything: the profile and every attempt. The attempts go first, so a failure never
    /// leaves them without the profile whose code guards them.
    pub fn wipe(&self) -> Result<(), String> {
        match fs::remove_dir_all(self.attempts()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(text(e)),
            _ => {}
        }
        match fs::remove_dir_all(&self.dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(text(e)),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands in for DPAPI: flips every bit.
    struct Flip;

    impl Sealer for Flip {
        fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, String> {
            Ok(plain.iter().map(|b| !b).collect())
        }
        fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, String> {
            self.seal(sealed)
        }
    }

    fn vault(name: &str) -> Vault<Flip> {
        let dir = std::env::temp_dir().join(format!("nyx-identity-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Vault::new(dir, Flip)
    }

    fn holds(path: &Path, word: &[u8]) -> bool {
        fs::read(path)
            .unwrap()
            .windows(word.len())
            .any(|w| w == word)
    }

    #[test]
    fn the_profile_is_off_until_saved_and_kept_sealed() {
        let v = vault("profile");
        assert_eq!(v.profile(), Ok(Profile::default()));
        assert!(!v.profile().unwrap().active());
        let profile = Profile {
            enabled: true,
            voice: Some(vec![0.5]),
            code: Some(CodeHash::new("1234").unwrap()),
            ..Profile::default()
        };
        assert!(profile.active());
        v.save_profile(&profile).unwrap();
        assert_eq!(v.profile(), Ok(profile));
        assert!(!holds(&v.dir.join("profile.bin"), b"enabled"));
        fs::write(v.dir.join("profile.bin"), b"broken").unwrap();
        assert!(v.profile().is_err());
        v.wipe().unwrap();
        assert!(!v.dir.exists());
    }

    #[test]
    fn wrong_codes_are_kept_and_a_broken_file_gives_no_new_tries() {
        let v = vault("tries");
        assert_eq!(v.penalty(0), Penalty::default());
        let kept = Penalty {
            wrong: 4,
            left: 60_000,
        };
        v.save_penalty(kept, 1_000_000).unwrap();
        assert_eq!(v.penalty(1_020_000).left, 40_000);
        assert_eq!(v.penalty(2_000_000), Penalty { wrong: 4, left: 0 });
        assert_eq!(v.penalty(0).left, MAX_WAIT, "a clock set back");
        fs::write(v.dir.join("tries.bin"), b"broken").unwrap();
        assert_eq!(v.penalty(2_000_000).left, MAX_WAIT);
        v.wipe().unwrap();
    }

    #[test]
    fn a_clip_is_sealed_in_pieces_and_a_cut_end_is_dropped() {
        let v = vault("clip");
        let id = v.begin(1000).unwrap();
        v.append(id, &[b"first-picture".to_vec(), b"second".to_vec()])
            .unwrap();
        v.append(id, &[b"third".to_vec()]).unwrap();
        v.set_meta(
            id,
            &Meta {
                name: "Ali".repeat(100),
                opened: false,
            },
        )
        .unwrap();
        assert_eq!(v.frames(id).len(), 3);
        assert_eq!(v.meta(id).name.chars().count(), MAX_NAME);
        let clip = v.attempt(id).join("clip.bin");
        assert!(!holds(&clip, b"first-picture"));
        assert!(!holds(&v.attempt(id).join("meta.bin"), b"Ali"));
        let bytes = fs::read(&clip).unwrap();
        fs::write(&clip, &bytes[..bytes.len() - 2]).unwrap();
        assert_eq!(v.frames(id).len(), 2);
        v.delete(id).unwrap();
        v.delete(id).unwrap();
        assert!(v.append(id, &[b"late".to_vec()]).is_err(), "stays deleted");
        assert!(v.list().is_empty());
        v.wipe().unwrap();
    }

    #[test]
    fn a_wipe_that_cannot_delete_the_attempts_keeps_the_profile() {
        let v = vault("wipe");
        v.save_profile(&Profile::default()).unwrap();
        // A file in the folder's place cannot be removed as one.
        fs::write(v.attempts(), b"stuck").unwrap();
        assert!(v.wipe().is_err());
        assert!(v.dir.join("profile.bin").exists());
        fs::remove_file(v.attempts()).unwrap();
        v.wipe().unwrap();
        assert!(!v.dir.exists());
    }

    #[test]
    fn kept_seven_days_and_twenty_at_most() {
        let v = vault("keep");
        let old = v.begin(5).unwrap();
        let young = v.begin(10_000).unwrap();
        v.purge(old + KEEP_MS - 1).unwrap();
        assert_eq!(v.list().len(), 2);
        v.purge(old + KEEP_MS).unwrap();
        assert_eq!(v.list().iter().map(|a| a.id).collect::<Vec<_>>(), [young]);
        for now in 0..MAX_ATTEMPTS as u64 + 3 {
            v.begin(20_000 + now).unwrap();
        }
        let list = v.list();
        assert_eq!(list.len(), MAX_ATTEMPTS);
        assert!(list[0].id > list[1].id, "newest first");
        assert!(!v.attempt(young).exists());
        // Two in the same millisecond are two.
        assert_ne!(v.begin(99_000).unwrap(), v.begin(99_000).unwrap());
        v.wipe().unwrap();
    }
}
