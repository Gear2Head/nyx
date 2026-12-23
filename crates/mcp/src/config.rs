//! The user's list of servers, as kept in the settings. A broken entry turns off only itself and
//! stays in the list as it was written, so saving the settings loses nothing.

use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    path::{Component, Path, Prefix},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::text::{clean, line};

/// The most servers one user can have.
pub const MAX_SERVERS: usize = 16;
const MAX_ID: usize = 24;
const MAX_ARGS: usize = 64;
/// Windows takes 32,767 characters for a whole command line; quoting needs the rest.
const MAX_COMMAND: usize = 24_000;
const MAX_ENV: usize = 32;
const MAX_VALUE: usize = 8_192;
/// The most tools the user can list as read-only or denied.
const MAX_LISTED: usize = 256;
/// A shorter value, such as "1" or "on", is a switch, not a secret, and would blot out words.
const MIN_SECRET: usize = 4;

/// First words of Nyx's own commands; a server under one could pass its tool off as Nyx's.
const RESERVED: &[&str] = &[
    "app",
    "assistant",
    "bluetooth",
    "file",
    "folder",
    "google",
    "kubra",
    "light",
    "media",
    "mode",
    "nyx",
    "screen",
    "site",
    "spotify",
    "timer",
    "volume",
    "wifi",
    "youtube",
];

/// Programs that run a line of text as commands; the program itself is named instead.
const SHELLS: &[&str] = &["cmd", "powershell", "pwsh", "bash", "wsl"];

/// One server the user set up. Everything is off or empty until the user says otherwise.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Entry {
    /// Short name, the first part of its tools' names.
    pub id: String,
    /// The program's full path; never looked up and never a shell line.
    pub program: String,
    pub args: Vec<String>,
    /// Names of the environment variables it needs. Their values are secrets, kept elsewhere
    /// and handed over as [`Secrets`].
    pub env: Vec<String>,
    /// Tools that run without asking, each with the [`hash`](crate::Listed::hash) of what the
    /// user saw. One without a hash, or with another, still asks.
    pub read_only: BTreeMap<String, String>,
    /// Tools that never run, whatever else is said about them.
    pub denied: Vec<String>,
    pub on: bool,
}

/// Arguments can hold a key the user put there, so only their number shows.
impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("Entry")
            .field("id", &self.id)
            .field("program", &self.program)
            .field("args", &self.args.len())
            .field("env", &self.env)
            .field("read_only", &self.read_only)
            .field("denied", &self.denied)
            .field("on", &self.on)
            .finish()
    }
}

/// One place in the user's list.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Slot {
    Entry(Entry),
    /// Not readable as an entry; kept as it is.
    Broken(Value),
}

impl fmt::Debug for Slot {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Entry(entry) => entry.fmt(f),
            Self::Broken(_) => f.write_str("Broken(…)"),
        }
    }
}

/// Each entry in the list's order, or why it cannot be used, for the user.
pub fn check(slots: &[Slot]) -> Vec<Result<&Entry, String>> {
    let mut seen = HashSet::new();
    slots
        .iter()
        .enumerate()
        .map(|(place, slot)| {
            let Slot::Entry(entry) = slot else {
                return Err("Kayıt okunamadı: yanlış ya da bilinmeyen bir alan var.".to_owned());
            };
            if place >= MAX_SERVERS {
                return Err(format!("En fazla {MAX_SERVERS} sunucu eklenebilir."));
            }
            entry.check()?;
            if !seen.insert(entry.id.as_str()) {
                return Err(format!("“{}” adını başka bir sunucu kullanıyor.", entry.id));
            }
            Ok(entry)
        })
        .collect()
}

impl Entry {
    /// Whether every field is usable; the file itself is looked for only at the start.
    pub(crate) fn check(&self) -> Result<(), String> {
        let id_ok = (1..=MAX_ID).contains(&self.id.len())
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if !id_ok {
            return Err(format!(
                "Sunucu adı 1-{MAX_ID} karakter olmalı; yalnızca a-z, 0-9, - ve _."
            ));
        }
        if RESERVED.contains(&self.id.as_str()) {
            return Err(format!(
                "“{}” Nyx'in kendi komutlarının adı; başka bir ad seç.",
                self.id
            ));
        }
        program(&self.program)?;
        let length = self.program.len() + self.args.iter().map(|a| a.len() + 3).sum::<usize>();
        if self.args.len() > MAX_ARGS || length > MAX_COMMAND {
            return Err("Argümanlar çok fazla ya da çok uzun.".to_owned());
        }
        if self.args.iter().any(|a| a.chars().any(char::is_control)) {
            return Err("Argümanlarda satır sonu ya da denetim karakteri olamaz.".to_owned());
        }
        let name_ok = |name: &String| {
            name.len() <= 64
                && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        };
        if self.env.len() > MAX_ENV || !self.env.iter().all(name_ok) {
            return Err(format!(
                "Ortam değişkenleri en fazla {MAX_ENV} geçerli ad olmalı."
            ));
        }
        if self.read_only.len() > MAX_LISTED || self.denied.len() > MAX_LISTED {
            return Err(format!("Araç listeleri en fazla {MAX_LISTED} ad alır."));
        }
        Ok(())
    }
}

/// Whether `program` names one `.exe` on a local drive, run directly.
fn program(program: &str) -> Result<(), String> {
    let path = Path::new(program);
    let local = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
    );
    if !path.is_absolute() || !local || program.chars().any(char::is_control) {
        return Err("Program, bu bilgisayardaki dosyanın tam yolu olmalı (C:\\… gibi).".to_owned());
    }
    let is = |text: Option<&std::ffi::OsStr>, names: &[&str]| {
        text.and_then(|t| t.to_str())
            .is_some_and(|t| names.iter().any(|n| t.eq_ignore_ascii_case(n)))
    };
    if !is(path.extension(), &["exe"]) || is(path.file_stem(), SHELLS) {
        return Err(
            "Yalnızca .exe çalışır; .cmd, .bat ve komut satırı çalışmaz. npx yerine program \
             olarak node.exe'nin tam yolunu, ilk argüman olarak sunucunun .js dosyasını yaz; \
             Python için python.exe ve .py dosyasını."
                .to_owned(),
        );
    }
    Ok(())
}

/// The values of a server's environment variables, by name. Never shown: Debug prints the
/// names, and [`hide`](Secrets::hide) takes the values out of whatever the server writes.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secrets(BTreeMap<String, String>);

impl FromIterator<(String, String)> for Secrets {
    fn from_iter<T: IntoIterator<Item = (String, String)>>(pairs: T) -> Self {
        Self(pairs.into_iter().collect())
    }
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl Secrets {
    /// The first variable of `entry` without a value.
    pub fn missing<'a>(&self, entry: &'a Entry) -> Option<&'a str> {
        let names = entry.env.iter().map(String::as_str);
        names
            .into_iter()
            .find(|name| self.0.get(*name).is_none_or(String::is_empty))
    }

    /// The values `entry` asks for and no others, or which one is missing.
    pub(crate) fn wanted(mut self, entry: &Entry) -> Result<Self, String> {
        self.0.retain(|name, _| entry.env.contains(name));
        if let Some(name) = self.missing(entry) {
            return Err(format!("{name} değişkeninin değeri girilmemiş."));
        }
        for (name, value) in &self.0 {
            if value.len() > MAX_VALUE || value.chars().any(char::is_control) {
                return Err(format!("{name} değişkeninin değeri geçersiz."));
            }
        }
        Ok(self)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.0.iter()
    }

    /// `text` as [`clean`] makes it, without secrets: one that only the cleaning puts together is
    /// taken out too, and none is cut into a piece that is not known again.
    pub(crate) fn scrub(&self, text: &str, max: usize) -> String {
        clean(&self.hide(&line(&self.hide(text))), max)
    }

    /// `text` with every secret value taken out, also as JSON writes it or a cleaning leaves it.
    pub(crate) fn hide(&self, text: &str) -> String {
        let mut values: Vec<String> = self
            .0
            .values()
            .flat_map(|v| {
                let json = Value::from(v.as_str()).to_string();
                [v.clone(), line(v), json[1..json.len() - 1].to_owned()]
            })
            .filter(|v| v.len() >= MIN_SECRET)
            .collect();
        // The longest first, or one that begins with another would leave its end behind.
        values.sort_by_key(|v| std::cmp::Reverse(v.len()));
        values
            .into_iter()
            .fold(text.to_owned(), |text, value| text.replace(&value, "•••"))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn entry(id: &str) -> Entry {
        Entry {
            id: id.into(),
            program: r"C:\araclar\node.exe".into(),
            args: vec![r"C:\araclar\takvim.js".into()],
            on: true,
            ..Entry::default()
        }
    }

    #[test]
    fn a_broken_entry_turns_off_only_itself_and_is_kept() {
        let text = json!([
            {"id": "takvim", "program": r"C:\a\node.exe", "on": true},
            {"id": "posta", "program": 7},
            "notlar",
            {"id": "ev", "program": r"C:\a\ev.exe", "shell": "del"},
            {"id": "takvim", "program": r"C:\a\b.exe"},
            {"id": "notlar", "program": r"C:\a\b.exe"},
        ]);
        let slots: Vec<Slot> = serde_json::from_value(text.clone()).unwrap();
        let checked = check(&slots);
        let ok: Vec<bool> = checked.iter().map(Result::is_ok).collect();
        assert_eq!(ok, [true, false, false, false, false, true]);
        assert!(checked[4].as_ref().unwrap_err().contains("takvim"));
        // Off unless the user turned it on.
        assert!(!checked[5].as_ref().unwrap().on);
        let saved = serde_json::to_value(&slots).unwrap();
        for place in 1..4 {
            assert_eq!(saved[place], text[place]);
        }
    }

    #[test]
    fn only_a_local_exe_run_directly_is_taken() {
        for good in [r"C:\Program Files\nodejs\node.exe", r"d:\x\UVX.EXE"] {
            assert_eq!(program(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "node.exe",
            r"\araclar\node.exe",
            r"C:node.exe",
            r"\\sunucu\pay\node.exe",
            r"\\?\C:\node.exe",
            r"C:\nodejs\npx.cmd",
            r"C:\nodejs\npx.BAT",
            r"C:\nodejs\npx",
            r"C:\nodejs\npx.cmd.",
            r"C:\Windows\System32\cmd.exe",
            r"C:\Windows\System32\CMD.EXE",
            r"C:\pwsh\pwsh.exe",
            "C:\\a\nb.exe",
        ] {
            assert!(program(bad).is_err(), "{bad}");
        }
        assert!(
            program(r"C:\nodejs\npx.cmd")
                .unwrap_err()
                .contains("node.exe")
        );
    }

    #[test]
    fn fields_out_of_bounds_are_refused() {
        assert_eq!(entry("takvim-2_a").check(), Ok(()));
        for id in [
            "",
            "Takvim",
            "tak vim",
            "a.b",
            "ışık",
            "light",
            "kubra",
            &"a".repeat(25),
        ] {
            assert!(entry(id).check().is_err(), "{id}");
        }
        let broken: [fn(&mut Entry); 7] = [
            |e| e.args = vec![String::new(); MAX_ARGS + 1],
            |e| e.args = vec!["a".repeat(MAX_COMMAND)],
            |e| e.args = vec!["a\0b".into()],
            |e| e.env = vec!["A B".into()],
            |e| e.env = vec!["1A".into()],
            |e| e.env = vec!["A".into(); MAX_ENV + 1],
            |e| e.denied = vec!["a".into(); MAX_LISTED + 1],
        ];
        for (place, spoil) in broken.iter().enumerate() {
            let mut entry = entry("takvim");
            spoil(&mut entry);
            assert!(entry.check().is_err(), "{place}");
        }
        let many: Vec<Slot> = (0..=MAX_SERVERS)
            .map(|n| Slot::Entry(entry(&format!("s{n}"))))
            .collect();
        let checked = check(&many);
        assert!(checked[MAX_SERVERS - 1].is_ok() && checked[MAX_SERVERS].is_err());
    }

    #[test]
    fn secrets_never_show() {
        let secrets: Secrets = [
            ("TOKEN", "gizli-1"),
            ("LONG", "gizli-1-uzun"),
            ("DEBUG", "1"),
            ("OTHER", "kalmaz"),
        ]
        .map(|(n, v)| (n.to_owned(), v.to_owned()))
        .into_iter()
        .collect();
        let mut entry = entry("takvim");
        entry.args.push("--key=argüman-sırrı".into());
        entry.env = vec!["TOKEN".into(), "LONG".into(), "DEBUG".into()];
        let secrets = secrets.wanted(&entry).unwrap();
        assert!(secrets.iter().all(|(name, _)| name != "OTHER"));
        assert_eq!(secrets.hide("a gizli-1-uzun b gizli-1 1"), "a ••• b ••• 1");
        let slot = Slot::Broken(json!({"args": ["argüman-sırrı"]}));
        let shown = format!("{secrets:?} {entry:?} {slot:?}");
        assert!(shown.contains("TOKEN") && !shown.contains("gizli") && !shown.contains("sırrı"));
        entry.env.push("YOK".into());
        let missing = secrets.clone().wanted(&entry).unwrap_err();
        assert!(missing.contains("YOK") && !missing.contains("gizli"));
        entry.env = vec!["TOKEN".into()];
        let broken: Secrets = [("TOKEN".to_owned(), "gizli\nsatır".to_owned())]
            .into_iter()
            .collect();
        assert!(!broken.wanted(&entry).unwrap_err().contains("gizli"));
    }
}
