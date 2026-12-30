//! The clipboard choices kept on disk; for the history itself see [`crate::disk`].

use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};

/// Password managers and the Windows password prompt.
pub const DEFAULT_EXCLUDE: [&str; 5] = [
    "KeePass.exe",
    "KeePassXC.exe",
    "1Password.exe",
    "Bitwarden.exe",
    "CredentialUIBroker.exe",
];
const MAX_EXCLUDE: usize = 64;
/// Longest Windows path.
const MAX_NAME: usize = 260;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Off until the user turns it on.
    pub on: bool,
    /// The history is on the disk too and survives a restart. Off until the user turns it on.
    pub keep: bool,
    /// Choosing an entry also presses Ctrl+V in the window that was in front.
    pub paste: bool,
    /// Programs whose copies are not kept, by file name.
    pub exclude: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            on: false,
            keep: false,
            paste: true,
            exclude: DEFAULT_EXCLUDE.map(String::from).to_vec(),
        }
    }
}

/// What [`Prefs::load`] found.
#[derive(Debug, PartialEq)]
pub struct Loaded {
    pub prefs: Prefs,
    /// Saving may replace the file; false while a file that could not be read is still there.
    pub writable: bool,
    /// Why the defaults are used, for the user.
    pub note: Option<String>,
}

impl Prefs {
    /// A missing file gives the defaults. A broken one is moved aside to `<name>.bad` first, so
    /// the user's list is never overwritten unseen. A list edited by hand is cleaned like typed.
    pub fn load(path: &Path) -> Loaded {
        let fallback = |writable, note: String| Loaded {
            prefs: Self::default(),
            writable,
            note: Some(note),
        };
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Loaded {
                    prefs: Self::default(),
                    writable: true,
                    note: None,
                };
            }
            Err(e) => {
                return fallback(
                    false,
                    format!("Pano ayarları okunamadı ({e}); değişiklikler bu oturumda kalır."),
                );
            }
        };
        match serde_json::from_slice::<Self>(&bytes) {
            Ok(mut prefs) => {
                prefs.exclude = parse_list(&prefs.exclude.join(","));
                Loaded {
                    prefs,
                    writable: true,
                    note: None,
                }
            }
            Err(_) => {
                let bad = path.with_extension("json.bad");
                match fs::rename(path, &bad) {
                    Ok(()) => fallback(
                        true,
                        format!(
                            "Pano ayar dosyası bozuktu; {} olarak saklandı, varsayılanlar kullanılıyor.",
                            bad.display()
                        ),
                    ),
                    Err(e) => fallback(
                        false,
                        format!(
                            "Pano ayar dosyası bozuk ve kenara alınamadı ({e}); değişiklikler bu oturumda kalır."
                        ),
                    ),
                }
            }
        }
    }

    /// Writes a whole new file first and has it on the disk, so neither a broken-off save nor a
    /// power cut costs the old one.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let part = path.with_extension("json.part");
        let mut file = File::create(&part)?;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&part, path)
    }
}

/// Program names separated by commas, semicolons or lines; without empties and repeats.
pub fn parse_list(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in text.split([',', ';', '\n', '\r']).map(str::trim) {
        if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control)
        {
            continue;
        }
        if out.iter().any(|o| same(o, name)) {
            continue;
        }
        if out.len() == MAX_EXCLUDE {
            break;
        }
        out.push(name.to_owned());
    }
    out
}

/// Whether the program at `exe` (a path or a file name) is on `list`. ".exe" may be left out.
pub fn excluded(exe: &str, list: &[String]) -> bool {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    list.iter().any(|entry| same(entry, name))
}

/// Whether a copy from `exe` must be skipped. A program that cannot be named might be one on the
/// list, so it is skipped too while the list is not empty.
pub fn blocked(exe: Option<&str>, list: &[String]) -> bool {
    match exe {
        Some(exe) => excluded(exe, list),
        None => !list.is_empty(),
    }
}

fn same(a: &str, b: &str) -> bool {
    let stem = |s: &str| {
        let lower = s.trim().to_lowercase();
        match lower.strip_suffix(".exe") {
            Some(stem) => stem.to_owned(),
            None => lower,
        }
    };
    stem(a) == stem(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_managers_are_left_out_by_default() {
        let list = Prefs::default().exclude;
        assert!(excluded(r"C:\Program Files\KeePass\KeePass.exe", &list));
        assert!(excluded("keepassxc.EXE", &list));
        assert!(excluded(
            r"C:\Windows\System32\CredentialUIBroker.exe",
            &list
        ));
        assert!(!excluded(r"C:\Windows\notepad.exe", &list));
        assert!(!excluded("", &list));
        assert!(!excluded("KeePass.exe.bak", &list));
    }

    #[test]
    fn unknown_programs_are_skipped_while_anything_is_excluded() {
        let list = Prefs::default().exclude;
        assert!(blocked(None, &list));
        assert!(!blocked(None, &[]));
        assert!(blocked(Some("Bitwarden.exe"), &list));
        assert!(!blocked(Some("notepad.exe"), &list));
        assert!(!blocked(Some("Bitwarden.exe"), &[]));
    }

    #[test]
    fn a_name_without_exe_matches() {
        let list = parse_list("Signal");
        assert!(excluded(r"C:\x\signal.exe", &list));
        assert!(excluded("Signal", &list));
        assert!(!excluded("Signal2.exe", &list));
    }

    #[test]
    fn typed_lists_are_cleaned() {
        assert_eq!(
            parse_list(" a.exe, ;b\r\nA.EXE,a, c "),
            vec!["a.exe", "b", "c"]
        );
        assert!(parse_list("").is_empty());
        assert!(parse_list(&"x".repeat(MAX_NAME + 1)).is_empty());
        assert!(parse_list("a\u{0}b").is_empty());
        let many: Vec<String> = (0..100).map(|i| format!("p{i}")).collect();
        assert_eq!(parse_list(&many.join(",")).len(), MAX_EXCLUDE);
    }

    #[test]
    fn prefs_survive_a_save_and_fall_back_when_broken() {
        let dir = std::env::temp_dir().join(format!("nyx-clip-prefs-{}", std::process::id()));
        let path = dir.join("clip.json");
        let _ = fs::remove_dir_all(&dir);
        let fresh = Prefs::load(&path);
        assert_eq!(
            (fresh.prefs, fresh.writable, fresh.note),
            (Prefs::default(), true, None)
        );
        assert!(
            !Prefs::default().on && !Prefs::default().keep,
            "off until turned on"
        );
        let mine = Prefs {
            on: true,
            keep: true,
            paste: false,
            exclude: vec!["a.exe".into()],
        };
        mine.save(&path).unwrap();
        assert_eq!(Prefs::load(&path).prefs, mine);
        fs::write(&path, "{\"on\":true,\"exclude\":[\"a\",\"A\",\"\"]}").unwrap();
        let loaded = Prefs::load(&path).prefs;
        assert!(loaded.on && loaded.paste && !loaded.keep);
        assert_eq!(loaded.exclude, vec!["a"]);

        // A broken file is kept aside, never overwritten unseen.
        fs::write(&path, "{broken").unwrap();
        let broken = Prefs::load(&path);
        assert_eq!(broken.prefs, Prefs::default());
        assert!(broken.writable && broken.note.is_some());
        assert!(!path.exists());
        assert_eq!(
            fs::read_to_string(dir.join("clip.json.bad")).unwrap(),
            "{broken"
        );

        // A file that cannot even be moved stops the saves.
        fs::write(&path, "{broken").unwrap();
        let locked = {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&path)
                .unwrap()
        };
        let stuck = Prefs::load(&path);
        assert!(!stuck.writable && stuck.note.is_some());
        drop(locked);
        assert_eq!(fs::read_to_string(&path).unwrap(), "{broken");
        let _ = fs::remove_dir_all(&dir);
    }
}
