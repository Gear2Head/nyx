#![windows_subsystem = "windows"]

mod shell;
mod tray;
mod win;

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use nyx_light::app::App;
use tray::{Handlers, Tray};

#[derive(Debug, Default, PartialEq)]
struct Options {
    /// Start without a window, for the start with Windows.
    tray: bool,
    settings: Option<PathBuf>,
}

fn options(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<Options, String> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--tray") => options.tray = true,
            Some("--settings") => {
                let path = args.next().ok_or("--settings için bir dosya yolu yaz.")?;
                options.settings = Some(path.into());
            }
            _ => {
                return Err(format!("Bilinmeyen seçenek: {}", arg.to_string_lossy()));
            }
        }
    }
    Ok(options)
}

/// `%APPDATA%\GearTech\<name>`
fn app_folder(name: &str) -> io::Result<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "APPDATA is not set"))?;
    Ok(PathBuf::from(base).join("GearTech").join(name))
}

/// Copies Lantern's settings and room photo once, before Nyx has settings of its own. Lantern's
/// files are only read.
fn import_lantern(nyx: &Path, lantern: &Path) -> io::Result<()> {
    let settings = nyx.join("settings.json");
    if settings.try_exists()? {
        return Ok(());
    }
    fs::create_dir_all(nyx)?;
    let photo = lantern.join("room.png");
    if photo.is_file() {
        fs::copy(&photo, nyx.join("room.png"))?;
    }
    let old = lantern.join("settings.json");
    if old.is_file() {
        // The settings file comes last, so a copy that breaks off is tried again next time.
        let part = nyx.join("settings.json.import");
        fs::copy(&old, &part)?;
        fs::rename(&part, &settings)?;
    }
    Ok(())
}

fn settings_path(options: &Options) -> Result<PathBuf, String> {
    if let Some(path) = &options.settings {
        return Ok(path.clone());
    }
    let imported = app_folder("Nyx").and_then(|nyx| {
        import_lantern(&nyx, &app_folder("Lantern")?)?;
        Ok(nyx.join("settings.json"))
    });
    imported.map_err(|e| {
        format!("Lantern ayarları aktarılamadı: {e}\n\nDiskte yer olduğunu kontrol et.")
    })
}

fn run(options: &Options) -> Result<(), String> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()
        .map_err(|e| format!("Pencere sistemi başlatılamadı: {e}"))?;
    let settings = settings_path(options)?;
    let tray = Tray::new(&Handlers {
        checks: shell::tray_checks,
        run: shell::tray_command,
    })
    .map_err(|e| format!("Bildirim alanı simgesi eklenemedi: {e}"))?;
    shell::start_light(settings)?;
    if !options.tray {
        shell::open(None);
    }
    let looped = slint::run_event_loop_until_quit();
    drop(tray);
    shell::close();
    let saved = App::stop();
    looped.map_err(|e| format!("Uygulama beklenmedik şekilde durdu: {e}"))?;
    saved.map_err(|e| format!("Son ayarlar kaydedilemedi: {e}\n\nDiskte yer olduğunu kontrol et."))
}

fn main() {
    if !win::claim_single_instance() {
        tray::show_running_instance();
        return;
    }
    let result = options(std::env::args_os().skip(1)).and_then(|o| run(&o));
    if let Err(e) = result {
        nyx_light::win::error_box(&e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let parse = |args: &[&str]| options(args.iter().map(Into::into));
        assert_eq!(parse(&[]), Ok(Options::default()));
        let both = parse(&["--tray", "--settings", "C:\\x.json"]).unwrap();
        assert!(both.tray && both.settings == Some("C:\\x.json".into()));
        assert!(parse(&["--settings"]).is_err());
        assert!(parse(&["--nope"]).is_err());
    }

    #[test]
    fn lantern_settings_are_copied_once_and_left_alone() {
        let root = std::env::temp_dir().join(format!("nyx-import-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (nyx, lantern) = (root.join("Nyx"), root.join("Lantern"));

        // Nothing to import: no error, no files.
        import_lantern(&nyx, &lantern).unwrap();
        assert!(!nyx.join("settings.json").exists());

        fs::create_dir_all(&lantern).unwrap();
        fs::write(lantern.join("settings.json"), "{\"a\":1}").unwrap();
        fs::write(lantern.join("room.png"), "photo").unwrap();
        import_lantern(&nyx, &lantern).unwrap();
        assert_eq!(
            fs::read_to_string(nyx.join("settings.json")).unwrap(),
            "{\"a\":1}"
        );
        assert_eq!(fs::read_to_string(nyx.join("room.png")).unwrap(), "photo");
        assert!(!nyx.join("settings.json.import").exists());
        assert_eq!(
            fs::read_to_string(lantern.join("settings.json")).unwrap(),
            "{\"a\":1}"
        );
        assert!(lantern.join("room.png").exists());

        // Nyx has its own settings now; later Lantern changes stay out.
        fs::write(lantern.join("settings.json"), "{\"a\":2}").unwrap();
        import_lantern(&nyx, &lantern).unwrap();
        assert_eq!(
            fs::read_to_string(nyx.join("settings.json")).unwrap(),
            "{\"a\":1}"
        );
        fs::remove_dir_all(&root).unwrap();
    }
}
