//! Where the light's settings live, and their one-time copy from Lantern.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub enum Source {
    /// Given with `--settings`; nothing is imported.
    File(PathBuf),
    /// `%APPDATA%\GearTech\Nyx`, filled once from Lantern's folder.
    Nyx { nyx: PathBuf, lantern: PathBuf },
}

/// What the light starts with.
pub struct Prepared {
    pub file: PathBuf,
    /// Neither Nyx nor Lantern had settings, so the old Flutter app's may be read.
    pub legacy: bool,
    /// Files that could not be copied; the light starts without them.
    pub problems: Vec<String>,
}

/// `%APPDATA%\GearTech\<name>`
pub fn app_folder(name: &str) -> io::Result<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "APPDATA is not set"))?;
    Ok(PathBuf::from(base).join("GearTech").join(name))
}

/// Only a Nyx folder that cannot be made is fatal.
pub fn prepare(source: &Source) -> Result<Prepared, String> {
    match source {
        Source::File(file) => Ok(Prepared {
            file: file.clone(),
            legacy: false,
            problems: Vec::new(),
        }),
        Source::Nyx { nyx, lantern } => import_lantern(nyx, lantern).map_err(|e| {
            format!("Nyx ayar klasörü oluşturulamadı: {e}\n\nDiskte yer olduğunu kontrol et.")
        }),
    }
}

/// Copies Lantern's settings and room photo once, before Nyx has settings of its own. Lantern's
/// files are only read.
fn import_lantern(nyx: &Path, lantern: &Path) -> io::Result<Prepared> {
    let file = nyx.join("settings.json");
    let mut prepared = Prepared {
        file: file.clone(),
        legacy: false,
        problems: Vec::new(),
    };
    if file.try_exists()? {
        return Ok(prepared);
    }
    fs::create_dir_all(nyx)?;
    let photo = lantern.join("room.png");
    if photo.is_file()
        && let Err(e) = fs::copy(&photo, nyx.join("room.png"))
    {
        prepared
            .problems
            .push(format!("Lantern'in oda fotoğrafı kopyalanamadı ({e})."));
    }
    let old = lantern.join("settings.json");
    if !old.is_file() {
        prepared.legacy = true;
        return Ok(prepared);
    }
    // The settings file comes last, so a copy that breaks off is tried again next time.
    let part = nyx.join("settings.json.import");
    if let Err(e) = fs::copy(&old, &part).and_then(|_| fs::rename(&part, &file)) {
        prepared.problems.push(format!(
            "Lantern'in ayarları kopyalanamadı ({e}). Işık, ayarları olmadan başladı."
        ));
    }
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("nyx-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn read(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn lantern_settings_are_copied_once_and_left_alone() {
        let dir = TempDir::new("import");
        let (nyx, lantern) = (dir.0.join("Nyx"), dir.0.join("Lantern"));
        fs::create_dir_all(&lantern).unwrap();
        fs::write(lantern.join("settings.json"), "{\"a\":1}").unwrap();
        fs::write(lantern.join("room.png"), "photo").unwrap();
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert!(prepared.problems.is_empty() && !prepared.legacy);
        assert_eq!(prepared.file, nyx.join("settings.json"));
        assert_eq!(read(nyx.join("settings.json")), "{\"a\":1}");
        assert_eq!(read(nyx.join("room.png")), "photo");
        assert!(!nyx.join("settings.json.import").exists());
        assert_eq!(read(lantern.join("settings.json")), "{\"a\":1}");
        assert_eq!(read(lantern.join("room.png")), "photo");

        // Nyx has its own settings now; later Lantern changes stay out.
        fs::write(lantern.join("settings.json"), "{\"a\":2}").unwrap();
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert!(prepared.problems.is_empty() && !prepared.legacy);
        assert_eq!(read(nyx.join("settings.json")), "{\"a\":1}");
    }

    #[test]
    fn without_any_settings_the_old_app_is_asked() {
        let dir = TempDir::new("import-none");
        let (nyx, lantern) = (dir.0.join("Nyx"), dir.0.join("Lantern"));
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert!(prepared.legacy && prepared.problems.is_empty());
        assert!(nyx.is_dir() && !nyx.join("settings.json").exists());

        // Only a photo: it is copied, and the old app is still asked.
        fs::create_dir_all(&lantern).unwrap();
        fs::write(lantern.join("room.png"), "photo").unwrap();
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert!(prepared.legacy && prepared.problems.is_empty());
        assert_eq!(read(nyx.join("room.png")), "photo");
    }

    #[test]
    fn a_broken_off_copy_is_replaced() {
        let dir = TempDir::new("import-stale");
        let (nyx, lantern) = (dir.0.join("Nyx"), dir.0.join("Lantern"));
        fs::create_dir_all(&nyx).unwrap();
        fs::create_dir_all(&lantern).unwrap();
        fs::write(nyx.join("settings.json.import"), "{\"half").unwrap();
        fs::write(lantern.join("settings.json"), "{\"a\":1}").unwrap();
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert!(prepared.problems.is_empty());
        assert_eq!(read(nyx.join("settings.json")), "{\"a\":1}");
        assert!(!nyx.join("settings.json.import").exists());
    }

    #[test]
    fn an_unreadable_lantern_file_is_reported_not_fatal() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = TempDir::new("import-locked");
        let (nyx, lantern) = (dir.0.join("Nyx"), dir.0.join("Lantern"));
        fs::create_dir_all(&lantern).unwrap();
        fs::write(lantern.join("settings.json"), "{\"a\":1}").unwrap();
        fs::write(lantern.join("room.png"), "photo").unwrap();
        let open_locked = |name: &str| {
            fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(lantern.join(name))
                .unwrap()
        };
        let locks = (open_locked("settings.json"), open_locked("room.png"));
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert_eq!(prepared.problems.len(), 2);
        assert!(!prepared.legacy);
        assert!(!nyx.join("settings.json").exists());
        drop(locks);
        // The next start tries again.
        let prepared = import_lantern(&nyx, &lantern).unwrap();
        assert!(prepared.problems.is_empty());
        assert_eq!(read(nyx.join("settings.json")), "{\"a\":1}");
    }

    #[test]
    fn a_nyx_folder_that_cannot_be_made_is_fatal() {
        let dir = TempDir::new("import-fatal");
        // A file where the folder should be.
        let nyx = dir.0.join("Nyx");
        fs::write(&nyx, "").unwrap();
        let source = Source::Nyx {
            nyx: nyx.join("inner"),
            lantern: dir.0.join("Lantern"),
        };
        assert!(prepare(&source).is_err());
    }
}
