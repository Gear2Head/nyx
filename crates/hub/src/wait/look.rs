//! What a wait looks at: the programs that run, the names in the Downloads folder and those in the
//! Start menu. Nothing is opened or read, and every list has an end.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use lantern_game::running::{self, Program};
use windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{
            FOLDERID_CommonPrograms, FOLDERID_Downloads, FOLDERID_Programs, KF_FLAG_DEFAULT,
            SHGetKnownFolderPath,
        },
    },
    core::GUID,
};

/// The most names read in one folder.
const MAX_FILES: usize = 5000;
/// The most names read in the Start menu, and how deep its folders go.
const MAX_MENU: usize = 2000;
const MAX_DEPTH: usize = 4;
/// A download no browser wrote to for this long was given up or paused.
const FRESH: Duration = Duration::from_secs(10 * 60);
/// What the browsers call a file while they download it.
const PARTIAL: &[&str] = &["crdownload", "part", "opdownload", "tmp"];

/// What is to be looked at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub programs: bool,
    pub files: bool,
    /// Whether the Start menu's names are needed too.
    pub menu: bool,
}

/// What was asked for; `None` for what could not be read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub programs: Option<Vec<Program>>,
    pub files: Option<Vec<File>>,
    pub menu: Vec<String>,
}

/// A name in the Downloads folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub name: String,
    /// Firefox holds the name of what it downloads with an empty file.
    pub empty: bool,
    /// Written to lately; known of a [`partial`] one alone.
    pub fresh: bool,
}

/// Whether `name` is a file a browser still downloads.
pub fn partial(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, end)| PARTIAL.contains(&end.to_ascii_lowercase().as_str()))
}

/// Looks now; not for the main thread, as a disk may have to wake first.
#[cfg_attr(test, allow(dead_code, reason = "the tests bring their own"))]
pub fn look(ask: &Ask) -> Look {
    let files = || files(&folder(&FOLDERID_Downloads)?);
    let mut menu = Vec::new();
    if ask.menu {
        for programs in [&FOLDERID_Programs, &FOLDERID_CommonPrograms] {
            if let Ok(dir) = folder(programs) {
                shortcuts(&dir, 0, &mut menu);
            }
        }
    }
    Look {
        programs: (ask.programs).then(running::programs).and_then(Result::ok),
        files: ask.files.then(files).and_then(Result::ok),
        menu,
    }
}

fn folder(id: &GUID) -> io::Result<PathBuf> {
    // SAFETY: the returned string is copied, then freed once.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        text.map(PathBuf::from).map_err(io::Error::other)
    }
}

fn files(dir: &Path) -> io::Result<Vec<File>> {
    let now = SystemTime::now();
    let entries = fs::read_dir(dir)?.flatten().take(MAX_FILES);
    let files = entries.filter_map(|entry| {
        let about = entry.metadata().ok().filter(fs::Metadata::is_file)?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // The folder's own list is late for a file that is still written to.
        let written = || fs::metadata(entry.path()).and_then(|m| m.modified());
        let fresh = partial(&name)
            // One written to since `now` is of this moment too.
            && written().is_ok_and(|at| now.duration_since(at).unwrap_or_default() < FRESH);
        Some(File {
            empty: about.len() == 0,
            fresh,
            name,
        })
    });
    Ok(files.collect())
}

/// The names of the shortcuts under `dir`.
fn shortcuts(dir: &Path, depth: usize, found: &mut Vec<String>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if found.len() >= MAX_MENU {
            return;
        }
        let path = entry.path();
        // Links and junctions are not followed, so the walk stays in the Start menu.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && depth < MAX_DEPTH {
            shortcuts(&path, depth + 1, found);
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            && let Some(name) = path.file_stem()
        {
            found.push(name.to_string_lossy().into_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of the test's own, gone at the end.
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("nyx-wait-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self, name: &str, text: &str) {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_download_under_way_is_told_from_a_file_and_from_one_given_up() {
        let dir = Dir::new("files");
        dir.file("film.mkv.crdownload", "x");
        dir.file("old.zip.part", "x");
        dir.file("oyun.zip", "");
        dir.file("notlar.txt", "x");
        dir.file(r"klasör\içinde.part", "x");
        let old = fs::File::options()
            .write(true)
            .open(dir.0.join("old.zip.part"))
            .unwrap();
        old.set_modified(SystemTime::now() - FRESH * 2).unwrap();
        drop(old);
        let mut found = files(&dir.0).unwrap();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        let found: Vec<_> = found
            .iter()
            .map(|f| (f.name.as_str(), partial(&f.name), f.empty, f.fresh))
            .collect();
        assert_eq!(
            found,
            [
                ("film.mkv.crdownload", true, false, true),
                ("notlar.txt", false, false, false),
                ("old.zip.part", true, false, false),
                ("oyun.zip", false, true, false),
            ]
        );
        assert!(files(&dir.0.join("yok")).is_err());
    }

    #[test]
    fn the_start_menu_gives_the_names_of_its_shortcuts() {
        let dir = Dir::new("menu");
        dir.file("Blender 4.2.lnk", "");
        dir.file(r"Oyunlar\Elden Ring.LNK", "");
        dir.file("beni oku.txt", "");
        let mut found = Vec::new();
        shortcuts(&dir.0, 0, &mut found);
        found.sort();
        assert_eq!(found, ["Blender 4.2", "Elden Ring"]);
        assert!(folder(&FOLDERID_Downloads).is_ok());
    }
}
