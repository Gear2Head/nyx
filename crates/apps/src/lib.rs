//! The programs and games installed on this computer, found by the name the user says. They come
//! from the Start menu and from what Steam and Epic keep on the disk, all of it only read; what is
//! started is always an entry found here, never a path or an argument that was said.

mod epic;
pub mod gate;
mod order;
mod rank;
mod steam;

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use windows::Win32::{
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
    UI::Shell::FOLDERID_ProgramData,
};

pub use order::{Order, order};
pub use rank::{Index, pick};

/// The most programs kept, and the longest name of one, in characters.
const MAX_APPS: usize = 1500;
const MAX_NAME: usize = 100;

/// An installed program or game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    name: String,
    start: Start,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Start {
    /// A shortcut of the Start menu.
    Shortcut(PathBuf),
    /// One of the few programs in System32 that need no shortcut.
    System(&'static str),
    Steam(u32),
    /// The checked name Epic's launcher knows a game by; see [`epic::id`].
    Epic(String),
}

impl App {
    /// Its name goes to the screen and her voice, so only what is read stays in it.
    fn new(name: &str, start: Start) -> Self {
        let shown = |c: &char| {
            !c.is_control()
                && !matches!(c, '™' | '®' | '©' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        };
        let name: String = name.chars().filter(shown).collect();
        Self {
            name: name.split_whitespace().collect::<Vec<_>>().join(" "),
            start,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn game(&self) -> bool {
        matches!(self.start, Start::Steam(_) | Start::Epic(_))
    }

    /// What the shell opens to start it, or why it may not be. A shortcut is read again, as it may
    /// have changed since it was found. Reads the disk, so never on the main thread.
    pub fn target(&self) -> Result<String, String> {
        match &self.start {
            Start::Shortcut(path) => {
                let _com = Com::join();
                let (target, arguments) = gate::link_target(path)
                    .map_err(|_| format!("{} kısayolunu okuyamadım.", self.name))?;
                if gate::target_allowed(&target, &arguments) {
                    Ok(path.to_string_lossy().into_owned())
                } else {
                    Err(format!(
                        "{} açamam, kısayolu izin verilen bir programa gitmiyor.",
                        self.name
                    ))
                }
            }
            Start::System(exe) => Ok(gate::system_dir()?.join(exe).to_string_lossy().into_owned()),
            Start::Steam(id) => Ok(format!("steam://rungameid/{id}")),
            Start::Epic(id) => Ok(format!(
                "com.epicgames.launcher://apps/{id}?action=launch&silent=true"
            )),
        }
    }

    /// A program for the tests of the crates that use this one.
    pub fn sample(name: &str, steam: u32) -> Self {
        Self::new(name, Start::Steam(steam))
    }
}

/// COM on this thread while the guard lives; a thread that has it in another mode keeps that.
struct Com(bool);

impl Com {
    fn join() -> Self {
        // SAFETY: the guard's drop pairs a successful call.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: pairs the successful call in `join`; every COM object is gone by now.
            unsafe { CoUninitialize() };
        }
    }
}

/// What every Windows has without a shortcut that says its name, and the rules do not open.
const SYSTEM: &[(&str, &str)] = &[
    ("Paint", "mspaint.exe"),
    ("Ekran Alıntısı Aracı", "SnippingTool.exe"),
    ("Snipping Tool", "SnippingTool.exe"),
];

/// Looks for everything installed now. Reads the disk, so never on the main thread.
pub fn installed() -> Index {
    let mut apps = Vec::new();
    if let Some(steam) = lantern_game::cs2::steam_root() {
        apps.extend(steam::games(&steam));
    }
    if let Ok(data) = gate::known_folder(&FOLDERID_ProgramData) {
        apps.extend(epic::games(
            &data.join(r"Epic\EpicGamesLauncher\Data\Manifests"),
        ));
    }
    apps.extend(gate::start_menu().into_iter().filter_map(shortcut));
    apps.extend(SYSTEM.iter().filter_map(|(name, exe)| {
        let there = gate::system_dir().is_ok_and(|dir| dir.join(exe).is_file());
        there.then(|| App::new(name, Start::System(exe)))
    }));
    Index::new(apps)
}

/// Words of a shortcut that is no program but something beside one.
const BESIDE: &[&str] = &[
    "readme",
    "help",
    "yardim",
    "manual",
    "manuals",
    "documentation",
    "docs",
    "guide",
    "tutorial",
    "website",
    "homepage",
    "faq",
    "license",
    "licence",
    "lisans",
    "changelog",
    "kaldirma",
    "kaldirin",
    "remove",
    "repair",
    "onar",
];
/// The same in several words.
const BESIDES: &[&str] = &[
    "read me",
    "beni oku",
    "web site",
    "web sitesi",
    "home page",
    "release notes",
    "what s new",
    "on the web",
    "report a bug",
    "safe mode",
    "guvenli mod",
];

/// The program behind the shortcut at `path`, by its name alone; `None` for an uninstaller, a help
/// page, a shell or a system tool.
fn shortcut(path: PathBuf) -> Option<App> {
    let name = path.file_stem()?.to_str()?.trim().to_owned();
    let plain = gate::plain(&name);
    let beside = plain.split(' ').any(|word| BESIDE.contains(&word))
        || BESIDES
            .iter()
            .any(|words| format!(" {plain} ").contains(&format!(" {words} ")));
    if beside || gate::denied(&plain) || gate::denied(&gate::plain(&path.to_string_lossy())) {
        return None;
    }
    Some(App::new(&name, Start::Shortcut(path)))
}

/// The text of the file at `path`; `None` when it cannot be read or is larger than `max` bytes.
fn read(path: &Path, max: u64) -> Option<String> {
    let mut bytes = Vec::new();
    let file = File::open(path).ok()?;
    file.take(max + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= max).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// The files of `dir` whose names end in `end`, at most `max` of its entries looked at.
fn files(dir: &Path, end: &str, max: usize) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten();
    entries
        .flatten()
        .take(max)
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.to_ascii_lowercase().ends_with(end)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_programs_of_the_start_menu_are_kept() {
        let kept = |path: &str| shortcut(PathBuf::from(path)).map(|app| app.name);
        for (path, name) in [
            (r"C:\Start\Programs\Blender\Blender 4.2.lnk", "Blender 4.2"),
            (r"C:\Start\Programs\Notepad++.lnk", "Notepad++"),
            (r"C:\Start\Programs\Riot Games\VALORANT.lnk", "VALORANT"),
        ] {
            assert_eq!(kept(path).as_deref(), Some(name));
        }
        for path in [
            r"C:\Start\Programs\Blender\Uninstall Blender.lnk",
            r"C:\Start\Programs\Steam\Steam'i Kaldır.lnk",
            r"C:\Start\Programs\Tool\Read Me.lnk",
            r"C:\Start\Programs\Tool\README.lnk",
            r"C:\Start\Programs\Tool\Tool Help.lnk",
            r"C:\Start\Programs\Tool\Tool Web Sitesi.lnk",
            r"C:\Start\Programs\Tool\Tool Website.lnk",
            r"C:\Start\Programs\Tool\Release Notes.lnk",
            r"C:\Start\Programs\VLC media player - reset (Safe mode).lnk",
            r"C:\Start\Programs\Windows PowerShell\Windows PowerShell.lnk",
            r"C:\Start\Programs\Git\Git Bash.lnk",
            r"C:\Start\Programs\Administrative Tools\Event Viewer.lnk",
        ] {
            assert_eq!(kept(path), None, "{path}");
        }
    }

    #[test]
    fn a_shortcut_is_started_only_while_it_leads_to_a_plain_program() {
        use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        use windows::core::{HSTRING, Interface};
        let dir = std::env::temp_dir().join(format!("nyx-lnk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Music.lnk");
        let link = |exe: &str| {
            let _com = Com::join();
            let target = gate::system_dir().unwrap().join(exe);
            // SAFETY: COM on this test's own thread, with strings that live across the calls.
            unsafe {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                link.SetPath(&HSTRING::from(target.as_os_str())).unwrap();
                link.cast::<IPersistFile>()
                    .unwrap()
                    .Save(&HSTRING::from(path.as_os_str()), true)
                    .unwrap();
            }
        };
        link("notepad.exe");
        let app = shortcut(path.clone()).unwrap();
        let good = app.target();
        link("cmd.exe");
        let changed = app.target();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(good, Ok(path.to_string_lossy().into_owned()));
        assert!(changed.unwrap_err().contains("izin verilen"));
        assert!(app.target().unwrap_err().contains("okuyamadım"), "gone");
    }
}
