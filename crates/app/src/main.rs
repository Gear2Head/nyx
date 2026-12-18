#![windows_subsystem = "windows"]

mod app;
#[cfg(any(test, feature = "fake-light"))]
mod fake;
mod game;
mod room;
mod scenefile;
#[cfg(test)]
mod shots;
mod text;
mod tray;
mod tune;
mod view;
mod win;

mod ui {
    slint::include_modules!();
}

use std::path::PathBuf;

use app::App;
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

fn run(options: &Options) -> Result<(), String> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .select()
        .map_err(|e| format!("Pencere sistemi başlatılamadı: {e}"))?;
    let tray = Tray::new(&Handlers {
        checks: app::tray_checks,
        run: app::tray_command,
    })
    .map_err(|e| format!("Bildirim alanı simgesi eklenemedi: {e}"))?;
    App::start(options.settings.as_deref())?;
    if !options.tray {
        app::with(App::open_window);
    }
    let looped = slint::run_event_loop_until_quit();
    drop(tray);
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
        win::error_box(&e);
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
}
