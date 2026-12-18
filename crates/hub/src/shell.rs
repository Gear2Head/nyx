//! The hub window and the start of the light. The window exists only while it is open.

use std::{cell::RefCell, path::PathBuf, time::Duration};

use nyx_light::{
    app::{self, App},
    ui::{AppWindow, Hub},
};
use slint::{CloseRequestResponse, ComponentHandle, Timer};

use crate::{
    tray::{Checks, Command},
    win,
};

pub const LIGHT_PAGE: i32 = 1;

/// How often Nyx looks whether Lantern has given the light back.
const LANTERN_CHECK: Duration = Duration::from_secs(3);

thread_local! {
    static WINDOW: RefCell<Option<AppWindow>> = const { RefCell::new(None) };
}

fn window() -> Option<AppWindow> {
    WINDOW.with_borrow(|w| w.as_ref().map(ComponentHandle::clone_strong))
}

/// Starts the light now, or once Lantern has quit, because the strip takes one connection.
pub fn start_light(settings: PathBuf) -> Result<(), String> {
    if cfg!(feature = "fake-light") || !win::lantern_running() {
        return App::start(&settings);
    }
    wait_for_lantern(settings);
    Ok(())
}

fn wait_for_lantern(settings: PathBuf) {
    Timer::single_shot(LANTERN_CHECK, move || {
        if win::lantern_running() {
            return wait_for_lantern(settings);
        }
        match App::start(&settings) {
            Ok(()) => {
                if let Some(window) = window() {
                    window.global::<Hub>().set_light_busy(false);
                    show_page(&window);
                }
            }
            Err(e) => {
                nyx_light::win::error_box(&e);
                // Fails only when the loop has already ended.
                let _ = slint::quit_event_loop();
            }
        }
    });
}

/// Opens the window, or brings it to the front, on `page` when given.
pub fn open(page: Option<i32>) {
    if let Some(window) = window() {
        if let Some(page) = page {
            window.global::<Hub>().set_page(page);
            show_page(&window);
        }
        nyx_light::bring_to_front(&window);
        return;
    }
    let shown = AppWindow::new().and_then(|window| {
        bind(&window);
        if let Some(page) = page {
            window.global::<Hub>().set_page(page);
        }
        WINDOW.set(Some(window.clone_strong()));
        show_page(&window);
        window.show()?;
        nyx_light::bring_to_front(&window);
        Ok(())
    });
    if let Err(e) = shown {
        close();
        nyx_light::win::error_box(&format!(
            "Pencere açılamadı: {e}\n\nIşık arka planda çalışmayı sürdürüyor. Uygulamadan çıkıp yeniden aç."
        ));
    }
}

/// Frees the whole window. The light goes on.
pub fn close() {
    let Some(window) = WINDOW.take() else { return };
    // Nothing is left to hide if this fails, because the window is dropped next.
    let _ = window.hide();
    app::with(App::detach);
    drop(window);
    nyx_light::win::trim_memory();
}

fn bind(window: &AppWindow) {
    window.window().on_close_requested(|| {
        // The window cannot be destroyed from inside its own event.
        Timer::single_shot(Duration::ZERO, close);
        CloseRequestResponse::HideWindow
    });
    let hub = window.global::<Hub>();
    hub.set_light_busy(app::with(|_| ()).is_none());
    hub.set_autostart(win::autostart());
    let weak = window.as_weak();
    hub.on_page_changed(move || {
        if let Some(window) = weak.upgrade() {
            show_page(&window);
        }
    });
    let weak = window.as_weak();
    hub.on_set_autostart(move |on| {
        let result = win::set_autostart(on);
        let Some(window) = weak.upgrade() else { return };
        let hub = window.global::<Hub>();
        hub.set_autostart(win::autostart());
        hub.set_autostart_note(match result {
            Ok(()) => "".into(),
            Err(e) => format!(
                "Windows ile başlatma ayarı değiştirilemedi ({e}). Görev Yöneticisi, Başlangıç bölümünden dene."
            )
            .into(),
        });
    });
}

/// The light pages live only while the Işık page is in sight.
fn show_page(window: &AppWindow) {
    if window.global::<Hub>().get_page() == LIGHT_PAGE {
        app::with(|app| app.attach(window));
    } else {
        app::with(App::detach);
    }
}

pub fn tray_checks() -> Checks {
    app::with(|app| Checks {
        light: app.light.snapshot().light.power == Some(true),
        game: app.game_prefs.borrow().watch.enabled,
        music: app.audio_prefs.borrow().on,
    })
    .unwrap_or_default()
}

pub fn tray_command(command: Command) {
    match command {
        Command::Quit => {
            // Fails only when the loop has already ended.
            let _ = slint::quit_event_loop();
        }
        Command::EndSession => {
            // Windows gives no time for a message about a failed save.
            let _ = App::stop();
            let _ = slint::quit_event_loop();
        }
        Command::Open => open(None),
        Command::Light => {
            let unseen = app::with(|app| {
                app.toggle_power();
                app.page().is_none() && !app.draft.borrow().notice.is_empty()
            });
            // There is no other place for a message while the light pages are closed.
            if unseen == Some(true) {
                open(Some(LIGHT_PAGE));
            }
        }
        Command::Game => {
            app::with(|app| app.change_game(|p| p.watch.enabled = !p.watch.enabled));
        }
        Command::Music => {
            app::with(|app| app.change_audio(|p| p.on = !p.on));
        }
    }
}
