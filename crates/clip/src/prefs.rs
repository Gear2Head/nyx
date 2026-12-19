//! The clipboard choices kept on disk. The history itself never is.

use std::{fs, io, path::Path};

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
    /// Choosing an entry also presses Ctrl+V in the window that was in front.
    pub paste: bool,
    /// Programs whose copies are not kept, by file name.
    pub exclude: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            on: false,
            paste: true,
            exclude: DEFAULT_EXCLUDE.map(String::from).to_vec(),
        }
    }
}

impl Prefs {
    /// A missing or broken file gives the defaults. A list edited by hand is cleaned like typed.
    pub fn load(path: &Path) -> Self {
        let mut prefs: Self = fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        prefs.exclude = parse_list(&prefs.exclude.join(","));
        prefs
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
        assert_eq!(Prefs::load(&path), Prefs::default());
        assert!(!Prefs::default().on, "off until turned on");
        let mine = Prefs {
            on: true,
            paste: false,
            exclude: vec!["a.exe".into()],
        };
        mine.save(&path).unwrap();
        assert_eq!(Prefs::load(&path), mine);
        fs::write(&path, "{\"on\":true,\"exclude\":[\"a\",\"A\",\"\"]}").unwrap();
        let loaded = Prefs::load(&path);
        assert!(loaded.on && loaded.paste);
        assert_eq!(loaded.exclude, vec!["a"]);
        fs::write(&path, "{broken").unwrap();
        assert_eq!(Prefs::load(&path), Prefs::default());
        let _ = fs::remove_dir_all(&dir);
    }
}
