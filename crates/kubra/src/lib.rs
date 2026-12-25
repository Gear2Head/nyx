//! Kübra, Nyx's PC management mode. A sentence said after the wake word "Kübra" maps to one of a
//! small fixed set of [`Action`]s, never to a free command: power, the lock screen, the temp
//! folder, a few programs to stop, and files and listings inside one root folder the user chose.
//! Destructive ones need the spoken security code, every one needs the user's hand on the
//! island's approval sheet, and every step goes to the audit log. This crate holds the rules and
//! the checks; the hub shows the sheet and supplies the real [`run::System`].

pub mod approval;
pub mod audit;
pub mod code;
pub mod model;
pub mod root;
pub mod rules;
pub mod run;
pub mod store;

use std::path::{Path, PathBuf};

/// The programs Kübra may stop, by process name, with the words that name them.
pub const STOPPABLE: &[(&str, &[&str])] = &[
    ("chrome", &["chrome", "krom"]),
    ("msedge", &["edge"]),
    ("firefox", &["firefox"]),
    ("discord", &["discord", "diskord"]),
    ("spotify", &["spotify"]),
    ("steam", &["steam"]),
    ("code", &["vscode", "code"]),
    ("obs64", &["obs"]),
    ("notepad", &["notepad"]),
    ("telegram", &["telegram"]),
    ("whatsapp", &["whatsapp"]),
];

/// Files that open in their own app; anything that could run code is left out.
const OPENABLE: &[&str] = &[
    "txt", "md", "pdf", "png", "jpg", "jpeg", "gif", "webp", "mp3", "mp4", "wav", "docx", "xlsx",
    "pptx", "csv", "json", "log",
];

/// Everything Kübra can do. Names inside the root are kept as said until [`plan`] finds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Shutdown,
    Restart,
    Sleep,
    Lock,
    /// The programs using the most memory.
    Processes,
    TempSize,
    /// Deletes temp files older than a day.
    TempClean,
    /// A folder inside the root; empty for the root itself.
    List(String),
    /// A folder, or a document of [`OPENABLE`], inside the root.
    Open(String),
    /// An `.exe` inside the root.
    Start(String),
    /// A file inside the root, for good.
    Delete(String),
    /// One of [`STOPPABLE`]'s process names.
    Stop(&'static str),
}

impl Action {
    /// The action's fixed name, as the model and the audit log use it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Shutdown => "shutdown",
            Self::Restart => "restart",
            Self::Sleep => "sleep",
            Self::Lock => "lock",
            Self::Processes => "processes",
            Self::TempSize => "temp.size",
            Self::TempClean => "temp.clean",
            Self::List(_) => "root.list",
            Self::Open(_) => "root.open",
            Self::Start(_) => "root.start",
            Self::Delete(_) => "root.delete",
            Self::Stop(_) => "process.stop",
        }
    }

    /// Destroys something or runs a program: the spoken code is asked first.
    pub fn sensitive(&self) -> bool {
        matches!(
            self,
            Self::Shutdown
                | Self::Restart
                | Self::TempClean
                | Self::Start(_)
                | Self::Delete(_)
                | Self::Stop(_)
        )
    }

    /// Runs only after a cancellable countdown of [`approval::COUNTDOWN`].
    pub fn countdown(&self) -> bool {
        matches!(self, Self::Shutdown | Self::Restart)
    }
}

/// An approved-to-be action with its real path inside the root, and what the sheet says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub action: Action,
    /// The canonical path, for actions inside the root.
    pub path: Option<PathBuf>,
    /// What will run, in plain Turkish.
    pub text: String,
}

/// Finds what `action` names inside `root` and says what will run; refuses, with the reason, an
/// action that needs a root when none is set, or a name that is missing, ambiguous, outside the
/// root or of a kind the action does not take.
pub fn plan(action: Action, root: Option<&Path>) -> Result<Plan, String> {
    let inside = |said: &str, kind: root::Kind| -> Result<(PathBuf, String), String> {
        let root = root.ok_or("Kök klasör ayarlanmadı; Ayarlar > Sistem'den seç.")?;
        let path = root::find(root, said, kind)?;
        let shown = root::shown(root, &path);
        Ok((path, shown))
    };
    let (path, text) = match &action {
        Action::Shutdown => (
            None,
            "Bilgisayar 10 saniyelik geri sayımdan sonra kapanacak.".into(),
        ),
        Action::Restart => (
            None,
            "Bilgisayar 10 saniyelik geri sayımdan sonra yeniden başlayacak.".into(),
        ),
        Action::Sleep => (None, "Bilgisayar uyku moduna geçecek.".into()),
        Action::Lock => (None, "Ekran kilitlenecek.".into()),
        Action::Processes => (
            None,
            "En çok bellek kullanan programlar gösterilecek.".into(),
        ),
        Action::TempSize => (None, "Geçici dosyaların boyutu hesaplanacak.".into()),
        Action::TempClean => (None, "Bir günden eski geçici dosyalar silinecek.".into()),
        Action::List(said) => {
            let (path, shown) = inside(said, root::Kind::Folder)?;
            (
                Some(path),
                format!("«{shown}» klasörünün içi listelenecek."),
            )
        }
        Action::Open(said) => {
            let (path, shown) = inside(said, root::Kind::Openable(OPENABLE))?;
            (Some(path), format!("«{shown}» açılacak."))
        }
        Action::Start(said) => {
            let (path, shown) = inside(said, root::Kind::File(&["exe"]))?;
            (Some(path), format!("«{shown}» programı çalıştırılacak."))
        }
        Action::Delete(said) => {
            let (path, shown) = inside(said, root::Kind::File(&[]))?;
            (Some(path), format!("«{shown}» kalıcı olarak silinecek."))
        }
        Action::Stop(name) => (None, format!("«{name}» programı kapatılacak.")),
    };
    Ok(Plan { action, path, text })
}

/// The process name a spoken word stands for, if Kübra may stop it.
pub fn stoppable(word: &str) -> Option<&'static str> {
    // "notepad++" is another program.
    if word.contains('+') {
        return None;
    }
    let key = nyx_intent::fold(word).replace(' ', "");
    let named = |name: &&'static str| key.strip_prefix(*name).is_some_and(ending);
    STOPPABLE
        .iter()
        .find(|(name, words)| *name == key || words.iter().any(named))
        .map(|(name, _)| *name)
}

/// Whether `rest` is what Turkish puts after a name ("discord-u", "obs-yi"), not more of another one
/// ("obs-idian").
pub(crate) fn ending(rest: &str) -> bool {
    [
        "", "a", "e", "i", "u", "ya", "ye", "yi", "yu", "in", "un", "nin", "nun", "ini", "unu",
        "da", "de", "ta", "te", "dan", "den", "tan", "ten", "teki", "taki", "deki", "daki", "la",
        "le", "yla", "yle",
    ]
    .contains(&rest)
}

/// A fresh folder for a test, under the build folder: the temp folder is inside AppData, which
/// is never a root.
#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(r"..\..\target\kubra-tests")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_destructive_actions_ask_for_the_code() {
        assert!(Action::Shutdown.sensitive() && Action::Shutdown.countdown());
        assert!(Action::Delete("a".into()).sensitive());
        assert!(Action::Stop("chrome").sensitive());
        assert!(!Action::Lock.sensitive() && !Action::Lock.countdown());
        assert!(!Action::List(String::new()).sensitive());
    }

    #[test]
    fn root_actions_refuse_without_a_root() {
        assert!(plan(Action::Open("rapor".into()), None).is_err());
        let plain = plan(Action::Lock, None).unwrap();
        assert_eq!(plain.path, None);
        assert!(plain.text.contains("kilit"));
    }

    #[test]
    fn stoppable_names_come_only_from_the_list() {
        assert_eq!(stoppable("chromeu"), Some("chrome"));
        assert_eq!(stoppable("Discord'u"), Some("discord"));
        assert_eq!(stoppable("explorer"), None);
        assert_eq!(stoppable("svchost"), None);
    }
}
