//! The way back from an update. Before the installer starts, the programs that run now are copied
//! to `%LOCALAPPDATA%\GearTech\Nyx\previous`. The installer then adds an entry to the Start menu
//! that starts the copy with [`CHILD`] and the folder Nyx is installed in, so it works even when
//! the new version does not start. It asks, puts the copy back and opens it. The settings stay as
//! they are.

use std::{
    ffi::OsString,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use crate::{check, command, gate, interface::pick, language, settings, win};

/// The argument that makes this program the way back; `installer/nyx.iss` has it too.
const CHILD: &str = "--restore";
/// Nyx herself last: while she cannot be replaced, nothing of her has changed hands for good and
/// it can be tried again.
const FILES: [&str; 2] = ["nyxfall.exe", NYX];
const NYX: &str = "nyx.exe";

/// Copies the programs that run now; the installer may start only after that.
pub fn keep() -> Result<(), String> {
    gate::pass("backup")?;
    let failed =
        |e: io::Error| format!("Şimdiki sürümün yedeği alınamadı, kurulumu başlatmadım: {e}");
    let exe = std::env::current_exe().map_err(failed)?;
    let from = exe.parent().ok_or("klasör yok")?;
    let local = nyx_voice::local_app_data().map_err(|e| e.to_string())?;
    copy_away(from, &local.join(r"GearTech\Nyx\previous")).map_err(failed)
}

/// Puts the programs of `from` in place of what `to` held, once all of them are copied.
fn copy_away(from: &Path, to: &Path) -> io::Result<()> {
    // The copy itself runs; there is nothing newer to keep.
    if from == to {
        return Ok(());
    }
    let fresh = to.with_extension("new");
    if fresh.exists() {
        fs::remove_dir_all(&fresh)?;
    }
    fs::create_dir_all(&fresh)?;
    for name in FILES {
        copy(from, name, &fresh.join(name))?;
    }
    if to.exists() {
        fs::remove_dir_all(to)?;
    }
    fs::rename(fresh, to)
}

/// Copies `name` out of `from` onto the disk itself. Only Nyx has to be there.
fn copy(from: &Path, name: &str, to: &Path) -> io::Result<bool> {
    let source = from.join(name);
    if name != NYX && !source.exists() {
        return Ok(false);
    }
    fs::copy(source, to)?;
    File::options().write(true).open(to)?.sync_all()?;
    Ok(true)
}

/// Goes back and ends, when that is what this program was started for.
pub fn child(mut args: impl Iterator<Item = OsString>) {
    if args.next().is_none_or(|arg| arg != CHILD) {
        return;
    }
    if let Ok(folder) = settings::app_folder("Nyx") {
        language::start(&folder.join("hub.json"));
    }
    if let Err(why) = go_back(&PathBuf::from(args.next().unwrap_or_default())) {
        nyx_light::win::error_box(&why);
    }
    std::process::exit(0);
}

fn go_back(to: &Path) -> Result<(), String> {
    gate::pass("restore")?;
    if !to.is_absolute() || !to.is_dir() {
        return Err(pick("Nyx'in klasörü bulunamadı.", "Nyx's folder was not found.").into());
    }
    if win::nyx_running() {
        return Err(pick(
            "Nyx hâlâ açık. Bildirim alanındaki menüden “Çık” de; yanıt vermiyorsa Görev Yöneticisi'nden nyx.exe'yi kapat ve yeniden dene.",
            "Nyx is still open. Choose “Quit” in the menu of the notification area, or end nyx.exe in the Task Manager if it does not respond, and try again.",
        )
        .into());
    }
    let question = pick(
        "Nyx şu sürüme döndürülsün mü? Ayarların ve hafızan olduğu gibi kalır.",
        "Go back to this version of Nyx? Your settings and memory stay as they are.",
    );
    if !nyx_light::win::ask_box(&format!("{question}\n\nNyx {}", check::VERSION)) {
        return Ok(());
    }
    let failed = pick(
        "Önceki sürüme dönülemedi, yeniden dene",
        "Could not go back, try again",
    );
    let exe = std::env::current_exe().map_err(|e| format!("{failed}: {e}"))?;
    let from = exe.parent().ok_or(failed)?;
    put_back(from, to).map_err(|e| format!("{failed}: {e}"))?;
    command::open_file(&to.join(NYX))
}

/// Replaces the programs in `to` with those of `from`, once all of them are there.
fn put_back(from: &Path, to: &Path) -> io::Result<()> {
    let fresh = |name: &str| to.join(format!("{name}.previous"));
    let put = || {
        let mut ready = Vec::new();
        for name in FILES {
            if copy(from, name, &fresh(name))? {
                ready.push(name);
            }
        }
        ready
            .iter()
            .try_for_each(|name| fs::rename(fresh(name), to.join(name)))
    };
    let done = put();
    if done.is_err() {
        for name in FILES {
            let _ = fs::remove_file(fresh(name));
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let name = format!("nyx-rollback-{name}-{}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("app")).unwrap();
            Self(dir)
        }

        fn write(&self, path: &str, text: &str) {
            fs::write(self.0.join(path), text).unwrap();
        }

        /// The names in `folder` with what they hold.
        fn all(&self, folder: &str) -> Vec<(String, String)> {
            let mut all: Vec<_> = fs::read_dir(self.0.join(folder))
                .unwrap()
                .map(|entry| {
                    let path = entry.unwrap().path();
                    let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                    (name, fs::read_to_string(path).unwrap())
                })
                .collect();
            all.sort();
            all
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn pairs(all: &[(&str, &str)]) -> Vec<(String, String)> {
        let own = |(a, b): &(&str, &str)| ((*a).to_owned(), (*b).to_owned());
        all.iter().map(own).collect()
    }

    #[test]
    fn an_update_can_be_taken_back() {
        let dir = Dir::new("both");
        let (app, kept) = (dir.0.join("app"), dir.0.join("previous"));
        dir.write("app/nyx.exe", "1");
        dir.write("app/nyxfall.exe", "1f");
        dir.write("app/licence.txt", "x");
        copy_away(&app, &kept).unwrap();
        let first = pairs(&[("nyx.exe", "1"), ("nyxfall.exe", "1f")]);
        assert_eq!(dir.all("previous"), first, "only the programs are kept");
        // The installer.
        dir.write("app/nyx.exe", "2");
        dir.write("app/nyxfall.exe", "2f");
        put_back(&kept, &app).unwrap();
        let back = [
            ("licence.txt", "x"),
            ("nyx.exe", "1"),
            ("nyxfall.exe", "1f"),
        ];
        assert_eq!(dir.all("app"), pairs(&back));
        assert_eq!(dir.all("previous"), first, "it can be used again");
        // The next update keeps the newer one instead.
        dir.write("app/nyx.exe", "3");
        fs::remove_file(app.join("nyxfall.exe")).unwrap();
        copy_away(&app, &kept).unwrap();
        assert_eq!(dir.all("previous"), pairs(&[("nyx.exe", "3")]));
        copy_away(&kept, &kept).unwrap();
        assert_eq!(dir.all("previous"), pairs(&[("nyx.exe", "3")]));
    }

    #[test]
    fn a_failure_leaves_what_was_there() {
        let dir = Dir::new("failed");
        let (app, kept) = (dir.0.join("app"), dir.0.join("previous"));
        fs::create_dir_all(&kept).unwrap();
        dir.write("previous/nyx.exe", "1");
        assert!(copy_away(&app, &kept).is_err(), "there is no Nyx to keep");
        assert_eq!(dir.all("previous"), pairs(&[("nyx.exe", "1")]));
        dir.write("app/nyx.exe", "2");
        fs::remove_file(kept.join(NYX)).unwrap();
        dir.write("previous/nyxfall.exe", "1f");
        assert!(put_back(&kept, &app).is_err(), "the copy is not whole");
        assert_eq!(dir.all("app"), pairs(&[("nyx.exe", "2")]));
    }

    #[test]
    fn a_test_replaces_nothing() {
        gate::held();
        assert!(keep().is_err() && go_back(Path::new("C:\\")).is_err());
        assert_eq!(gate::held(), ["backup", "restore"]);
        child(["--tray".into()].into_iter());
    }
}
