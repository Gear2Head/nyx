//! Nyx, the hub around the light. Its tests run against the fake light: `cargo test-hub`, an
//! alias of `cargo test -p nyx --features fake-light` in `.cargo/config.toml`.

#![windows_subsystem = "windows"]

mod agenda;
mod agents;
mod apps;
mod bar;
mod bluetooth;
mod breaks;
mod calc;
mod chat;
mod check;
mod cloud;
mod command;
mod commands_log;
mod crash;
mod diagnose;
mod dictation;
mod document;
mod duck;
mod english;
mod exam;
mod extract;
mod extras;
mod find;
mod focus;
mod gate;
mod guess;
mod hold;
mod home;
mod identity;
mod interface;
mod island;
mod journal;
mod kubra;
mod language;
mod ledger;
mod loud;
mod lychnos;
mod marks;
mod mcp;
mod meeting;
mod memory;
mod nvidia;
mod paths;
mod picture;
mod plan;
mod platform;
mod privacy;
mod rain;
mod resume;
mod ring;
mod rollback;
mod saves;
mod screen;
mod screenshot;
mod screentime;
mod seek;
mod selected;
mod send;
mod sessions;
mod settings;
mod shell;
mod site;
mod sitewatch;
mod speech;
mod spotify;
mod system;
mod talk;
mod timer;
mod tray;
mod twins;
mod update;
mod usage;
mod voice;
mod wait;
mod watch;
mod weather;
mod welcome;
mod when;
mod wifi;
mod win;

use std::path::PathBuf;

use nyx_light::app::App;
use settings::{HubPrefs, Source};
use tray::{Handlers, Tray};

/// A measuring build never meets the strip, so it need not wait for Lantern.
const LANTERN: fn() -> bool = if cfg!(feature = "fake-light") {
    || false
} else {
    win::lantern_running
};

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

fn source(options: &Options) -> Result<Source, String> {
    if let Some(file) = &options.settings {
        return Ok(Source::File(file.clone()));
    }
    let folders = settings::app_folder("Nyx").and_then(|nyx| {
        let lantern = settings::app_folder("Lantern")?;
        Ok(Source::Nyx { nyx, lantern })
    });
    folders.map_err(|e| format!("Ayar klasörü bulunamadı: {e}"))
}

fn run(options: &Options) -> Result<(), String> {
    platform::NyxPlatform::install().map_err(|e| format!("Pencere sistemi başlatılamadı: {e}"))?;
    let source = source(options)?;
    let tray = Tray::new(&Handlers {
        checks: shell::tray_checks,
        run: shell::tray_command,
    })
    .map_err(|e| format!("Bildirim alanı simgesi eklenemedi: {e}"))?;
    let prefs = HubPrefs::path(&source);
    // Before the light makes its own file there.
    let used = source.file().exists();
    shell::start_light(source, LANTERN)?;
    settings::first_start(&prefs, used, win::display_language());
    // Before whatever shows, says or reads words.
    language::start(&prefs);
    dictation::start_words(&prefs);
    island::start(prefs.clone());
    usage::start(&prefs);
    speech::start(prefs.clone());
    duck::start(&prefs);
    spotify::start(prefs.clone());
    nyx_clip::start(
        prefs.with_file_name("clip.json"),
        shell::clip_changed,
        watch::key_copied,
    );
    kubra::start(&prefs);
    watch::start(prefs.clone());
    agenda::start(&prefs);
    agents::start();
    mcp::start(&prefs);
    meeting::start(&prefs);
    chat::start(&prefs);
    lychnos::start(&prefs);
    // Before the voice, which it listens through.
    identity::start();
    voice::start(prefs.clone());
    apps::look();
    // Last, as it may have something to tell.
    saves::start(&prefs);
    screentime::start(prefs.with_file_name("screentime.json"));
    rain::start(prefs.clone());
    update::start(&prefs);
    breaks::start(HubPrefs::load(&prefs).breaks);
    sitewatch::start(HubPrefs::load(&prefs).watch_sites);
    timer::restore(commands_log::now());
    check::run();
    if !options.tray {
        shell::open(None);
    }
    let looped = slint::run_event_loop_until_quit();
    drop(tray);
    shell::close();
    kubra::stop();
    watch::stop();
    screen::end();
    marks::stop();
    bar::close();
    find::close();
    ring::close(false);
    meeting::stop();
    voice::stop();
    identity::stop();
    duck::stop();
    twins::forget();
    saves::stop();
    rain::stop();
    breaks::stop();
    focus::stop();
    sitewatch::stop();
    screentime::stop();
    memory::stop();
    agenda::stop();
    agents::stop();
    update::stop();
    speech::end();
    nyx_clip::stop();
    usage::stop();
    island::stop();
    let saved = App::stop();
    looped.map_err(|e| format!("Uygulama beklenmedik şekilde durdu: {e}"))?;
    saved.map_err(|e| format!("Son ayarlar kaydedilemedi: {e}\n\nDiskte yer olduğunu kontrol et."))
}

fn main() {
    // A child that only reads one document is no second Nyx.
    extract::child(std::env::args_os().skip(1));
    // Nor is an agent's hook.
    agents::child(std::env::args_os().skip(1));
    // Nor is the way back from an update, which works while Nyx herself does not.
    rollback::child(std::env::args_os().skip(1));
    crash::watch();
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
}
