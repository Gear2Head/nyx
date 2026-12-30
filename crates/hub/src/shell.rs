//! The hub window and the start of the light. The window exists only while it is open.
//! Lantern started after Nyx is not noticed: Lantern cannot change, and the strip then refuses one.

use std::{cell::RefCell, collections::BTreeMap, time::Duration};

use lantern_core::engine::LinkState;
use nyx_lang::Language;
use nyx_light::{
    app::{self, App},
    ui::{
        AppWindow, Check, CheckRow, Exam, Hub, Identity, Kubra, LogRow, Requests, RoutineRow,
        SiteRow, ToolRow, VoiceRow, Welcome,
    },
};
use nyx_voice::Chord;
use slint::{CloseRequestResponse, Color, ComponentHandle, Model, ModelRc, Timer, VecModel};

use crate::{
    breaks, check, cloud, commands_log,
    dictation::{self, history},
    home, island, keys, language, ledger, mcp,
    settings::{self, Look, Skin, Source},
    site, speech, spotify,
    tray::{Checks, Command},
    voice, watch, weather, win,
};

pub const LIGHT_PAGE: i32 = 1;
const HUB_PAGE: i32 = 0;
pub const ASSISTANT_PAGE: i32 = 2;
pub const MEDIA_PAGE: i32 = 3;
pub const SYSTEM_PAGE: i32 = 4;
pub const CLIP_PAGE: i32 = 5;
pub const SETTINGS_PAGE: i32 = 6;
pub const USAGE_PAGE: i32 = 7;
pub const MEMORY_PAGE: i32 = 8;
pub const PRIVACY_PAGE: i32 = 9;
pub const LEDGER_PAGE: i32 = 10;

/// How often Nyx looks whether Lantern has given the light back.
const LANTERN_CHECK: Duration = Duration::from_secs(3);

thread_local! {
    static WINDOW: RefCell<Option<AppWindow>> = const { RefCell::new(None) };
}

pub(crate) fn window() -> Option<AppWindow> {
    WINDOW.with_borrow(|w| w.as_ref().map(ComponentHandle::clone_strong))
}

/// Starts the light now, or once `lantern_running` says no, because the strip takes one
/// connection. Lantern's settings are copied only then, after its last save.
pub fn start_light(source: Source, lantern_running: fn() -> bool) -> Result<(), String> {
    if lantern_running() {
        wait_for_lantern(source, lantern_running);
        return Ok(());
    }
    begin(&source)
}

fn begin(source: &Source) -> Result<(), String> {
    // Before anything is copied into the real folder.
    #[cfg(feature = "fake-light")]
    nyx_light::refuse_real(&source.file())?;
    let prepared = settings::prepare(source)?;
    App::start(&prepared.file, prepared.legacy, prepared.problems)?;
    if let Some(window) = window() {
        window.global::<Hub>().set_light_busy(false);
        app::with(|app| app.attach(&window));
        home::attach(&window);
        show_page(&window);
    }
    Ok(())
}

fn wait_for_lantern(source: Source, lantern_running: fn() -> bool) {
    Timer::single_shot(LANTERN_CHECK, move || {
        if lantern_running() {
            return wait_for_lantern(source, lantern_running);
        }
        if let Err(e) = begin(&source) {
            nyx_light::win::error_box(&e);
            // Fails only when the loop has already ended.
            let _ = slint::quit_event_loop();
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
        app::with(|app| app.attach(&window));
        home::attach(&window);
        show_page(&window);
        window.show()?;
        nyx_light::bring_to_front(&window);
        voice::welcome::window_opened();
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
    island::watch_apps(false);
    home::detach();
    // Nothing is left to hide if this fails, because the window is dropped next.
    let _ = window.hide();
    voice::welcome::closed();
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
    hub.set_island(island::enabled());
    hub.set_island_note(island::note().into());
    let weak = window.as_weak();
    hub.on_set_island(move |on| {
        let result = island::set_enabled(on);
        let Some(window) = weak.upgrade() else { return };
        let hub = window.global::<Hub>();
        hub.set_island(island::enabled());
        hub.set_island_note(result.err().unwrap_or_else(island::note).into());
        // A new island reads the apps only if told the Medya page shows them.
        show_page(&window);
    });
    hub.set_mascot(i32::from(island::girl()));
    let weak = window.as_weak();
    hub.on_set_mascot(move |index| {
        let skin = match index {
            0 => Skin::Crescent,
            1 => Skin::Girl,
            _ => return,
        };
        let result = island::set_skin(skin);
        let Some(window) = weak.upgrade() else { return };
        let hub = window.global::<Hub>();
        hub.set_mascot(i32::from(island::girl()));
        hub.set_island_note(result.err().unwrap_or_else(island::note).into());
    });
    let welcome = window.global::<Welcome>();
    welcome.on_start(voice::welcome::begin);
    welcome.on_answer(|text| voice::welcome::typed(&text));
    welcome.on_listen(voice::welcome::listen);
    welcome.on_skip(voice::welcome::skip);
    welcome.on_discard(voice::welcome::skip);
    welcome.on_confirm(voice::welcome::confirm);
    welcome.on_remove(voice::welcome::remove);
    hub.set_look(home::look() as i32);
    let weak = window.as_weak();
    hub.on_set_look(move |index| {
        let Some(&look) = usize::try_from(index).ok().and_then(|i| Look::ALL.get(i)) else {
            return;
        };
        let result = home::set_look(look);
        let Some(window) = weak.upgrade() else { return };
        window
            .global::<Hub>()
            .set_look_note(result.err().unwrap_or_default().into());
        show_page(&window);
    });
    hub.set_language(language::current().index() as i32);
    let weak = window.as_weak();
    hub.on_set_language(move |index| {
        let Some(&chosen) = usize::try_from(index)
            .ok()
            .and_then(|i| Language::ALL.get(i))
        else {
            return;
        };
        let result = language::set(chosen);
        let Some(window) = weak.upgrade() else { return };
        let hub = window.global::<Hub>();
        hub.set_language(chosen.index() as i32);
        hub.set_language_note(result.err().unwrap_or_default().into());
    });
    show_voice(&hub);
    let weak = window.as_weak();
    hub.on_set_voice(move |on| {
        voice::set_enabled(on);
        if let Some(window) = weak.upgrade() {
            show_voice(&window.global::<Hub>());
        }
    });
    hub.on_download_voice(voice::download);
    crate::kubra::bind(&window.global::<Kubra>());
    crate::identity::bind(&window.global::<Identity>());
    let page = window.global::<Check>();
    page.set_version(check::VERSION.into());
    page.on_again(check::run);
    page.on_act(check::act);
    show_check(window);
    hub.on_set_duck(crate::duck::set_on);
    crate::exam::bind(&window.global::<Exam>());
    ledger::bind(&window.global::<Requests>());
    hub.on_set_memory(voice::set_memory);
    hub.on_set_talk(voice::set_talk);
    hub.on_set_song(voice::song::set_on);
    hub.on_set_follow_up(voice::more::set_on);
    hub.on_set_echo(voice::set_echo);
    hub.on_clear_memory(voice::forget_memory);
    let weak = window.as_weak();
    let alerts = move |edit: &dyn Fn(&mut watch::Alerts)| {
        let result = watch::change(edit);
        let Some(window) = weak.upgrade() else { return };
        let hub = window.global::<Hub>();
        show_alerts(&hub);
        hub.set_alerts_note(result.err().unwrap_or_default().into());
    };
    let change = alerts.clone();
    hub.on_set_alerts(move |on| change(&|a| a.on = on));
    let change = alerts.clone();
    hub.on_set_quiet(move |on| change(&|a| a.quiet = on));
    hub.on_set_alert_limits(move |from, to, per_day| {
        // The sliders stay inside these; a bad value only rounds to an edge.
        alerts(&|a| {
            a.from = from.clamp(0, 23) as u8;
            a.to = to.clamp(0, 23) as u8;
            a.per_day = per_day.clamp(1, i32::from(watch::MAX_PER_DAY)) as u8;
        });
    });
    let weak = window.as_weak();
    hub.on_set_breaks(move |on, every| {
        let Some(&minutes) = usize::try_from(every)
            .ok()
            .and_then(|i| breaks::CHOICES.get(i))
        else {
            return;
        };
        let result = breaks::choose(breaks::Breaks { on, minutes });
        let Some(window) = weak.upgrade() else { return };
        let hub = window.global::<Hub>();
        show_breaks(&hub);
        hub.set_breaks_note(result.err().unwrap_or_default().into());
    });
    hub.on_set_command_log(voice::set_command_log);
    hub.on_clear_command_log(|| {
        voice::clear_command_log();
        command_logged();
    });
    hub.on_open_command_log(voice::open_command_log);
    hub.on_load_command_log(command_logged);
    hub.on_fix_command(|time, text, fixed| {
        let note = match time.parse() {
            Ok(time) => commands_log::fix(time, &text, &fixed).err(),
            Err(_) => Some("Bu kayıt düzeltilemedi."),
        };
        if let (Some(note), Some(window)) = (note, self::window()) {
            window.global::<Hub>().set_log_note(note.into());
        }
    });
    hub.on_toggle_light(|| {
        app::with(App::toggle_power);
    });
    let press = |f: fn(&nyx_light::ui::Island)| {
        move || {
            island::with_island(f);
        }
    };
    hub.on_media_previous(press(|i| i.invoke_previous()));
    hub.on_media_toggle(press(|i| i.invoke_play_pause()));
    hub.on_media_next(press(|i| i.invoke_next()));
    hub.on_media_shuffle(press(|i| i.invoke_shuffles()));
    hub.on_media_repeat(press(|i| i.invoke_repeats()));
    hub.on_seek(|share| {
        island::with_island(|i| i.invoke_seek(share));
        media_changed();
    });
    // The island shows the change at once; the page copies it from there.
    hub.on_set_volume(|percent| {
        island::with_island(|i| i.invoke_set_volume(percent));
        media_changed();
    });
    hub.on_set_app_volume(|row, percent| {
        island::with_island(|i| i.invoke_set_app_volume(row, percent));
        media_changed();
    });
    hub.on_mute_app(|row| {
        island::with_island(|i| i.invoke_mute_app(row));
        media_changed();
    });
    hub.on_spotify_playlists(spotify::load_playlists);
    hub.on_play_playlist(spotify::play_playlist);
    show_clip(&hub);
    hub.on_set_clip(nyx_clip::set_enabled);
    hub.on_set_clip_paused(nyx_clip::set_paused);
    hub.on_set_clip_paste(nyx_clip::set_paste);
    hub.on_set_clip_exclude(|text| nyx_clip::set_exclude(&text));
    hub.on_clear_clip(nyx_clip::clear);
    let weak = window.as_weak();
    let refresh = move || {
        if let Some(window) = weak.upgrade() {
            show_voice(&window.global::<Hub>());
        }
    };
    let again = refresh.clone();
    hub.on_set_speak(move |on| {
        speech::set_enabled(on);
        again();
    });
    let again = refresh.clone();
    hub.on_set_speak_voice(move |index| {
        speech::set_voice(index);
        again();
    });
    hub.on_set_speak_tune(move |speed, pitch| {
        speech::set_tune(speed, pitch);
        refresh();
    });
    hub.on_preview_speak(speech::preview);
    // Both report back through voice_changed, which shows the page again.
    hub.on_set_cloud(voice::set_cloud);
    hub.on_set_cloud_first(voice::set_cloud_first);
    hub.on_set_talk_stay(voice::set_talk_stay);
    hub.on_sign_in(|index| cloud::sign_in(cloud::Provider::from_index(index)));
    hub.set_city(weather::city().into());
    show_folders(&hub, "");
    let weak = window.as_weak();
    hub.on_add_folder(move |text| {
        let note = crate::paths::with_root(crate::paths::roots(), &text).and_then(keep_folders);
        if let Some(window) = weak.upgrade() {
            show_folders(
                &window.global::<Hub>(),
                note.as_ref().err().map_or("", String::as_str),
            );
        }
        note.is_ok()
    });
    let weak = window.as_weak();
    hub.on_remove_folder(move |path| {
        let mut folders = crate::paths::roots();
        folders.retain(|folder| folder.to_string_lossy() != path.as_str());
        let note = keep_folders(folders).err().unwrap_or_default();
        if let Some(window) = weak.upgrade() {
            show_folders(&window.global::<Hub>(), &note);
        }
    });
    crate::twins::bind(&hub);
    crate::saves::bind(&hub);
    show_routines(&hub, "");
    let weak = window.as_weak();
    hub.on_add_routine(move |phrase, commands| {
        let note = add_routine(&phrase, &commands);
        if let Some(window) = weak.upgrade() {
            show_routines(
                &window.global::<Hub>(),
                note.as_ref().err().map_or("", String::as_str),
            );
        }
        note.is_ok()
    });
    let weak = window.as_weak();
    hub.on_remove_routine(move |phrase| {
        let mut routines = voice::routines::all();
        routines.retain(|routine| routine.phrase != phrase.as_str());
        let note = keep_routines(routines).err().unwrap_or_default();
        if let Some(window) = weak.upgrade() {
            show_routines(&window.global::<Hub>(), &note);
        }
    });
    hub.on_decline_habit(|commands| {
        voice::habit::declined(&commands);
        habit_changed();
    });
    let weak = window.as_weak();
    hub.on_set_city(move |text| {
        let note = keep_city(&text).err().unwrap_or_default();
        if let Some(window) = weak.upgrade() {
            let hub = window.global::<Hub>();
            hub.set_city(weather::city().into());
            hub.set_city_note(note.into());
        }
    });
    // Reports back through voice_changed.
    hub.on_set_calendar(|text| crate::agenda::set_calendar(&text));
    show_sites(&hub, "");
    show_words(&hub, "");
    let weak = window.as_weak();
    hub.on_add_word(move |heard, wanted| {
        let added = dictation::add_word(&heard, &wanted);
        if let Some(window) = weak.upgrade() {
            let note = added.as_ref().err().map_or("", String::as_str);
            show_words(&window.global::<Hub>(), note);
        }
        added.is_ok()
    });
    let weak = window.as_weak();
    hub.on_remove_word(move |heard| {
        let note = dictation::remove_word(&heard).err().unwrap_or_default();
        if let Some(window) = weak.upgrade() {
            show_words(&window.global::<Hub>(), &note);
        }
    });
    show_keys(&hub, "");
    let weak = window.as_weak();
    hub.on_set_talk_key(move |text| {
        let set = keys::set_talk(&text);
        if let Some(window) = weak.upgrade() {
            show_keys(
                &window.global::<Hub>(),
                set.as_ref().err().map_or("", |why| why),
            );
        }
        set.is_ok()
    });
    let weak = window.as_weak();
    hub.on_set_dictation_key(move |index| {
        let note = keys::set_dictate(index).err().unwrap_or_default();
        if let Some(window) = weak.upgrade() {
            show_keys(&window.global::<Hub>(), &note);
        }
    });
    hub.set_dictation_log(history::on());
    let weak = window.as_weak();
    hub.on_set_dictation_log(move |on| {
        let kept = island::write(|prefs| prefs.dictation_log = on);
        if kept.is_ok() {
            history::set_on(on);
        }
        if let Some(window) = weak.upgrade() {
            let hub = window.global::<Hub>();
            hub.set_dictation_log(history::on());
            let note = kept.err().map(|e| format!("Seçim kaydedilemedi: {e}"));
            hub.set_dictations_note(note.unwrap_or_default().into());
        }
    });
    hub.on_clear_dictations(history::clear);
    hub.on_find_dictation(show_dictations);
    let weak = window.as_weak();
    hub.on_copy_dictation(move |text| {
        let note = nyx_clip::write_text(&text).err().unwrap_or_default();
        if let Some(window) = weak.upgrade() {
            window.global::<Hub>().set_dictations_note(note.into());
        }
    });
    // The talk look counts the tools before the Assistant page was ever opened.
    show_tools(&hub);
    let weak = window.as_weak();
    hub.on_add_site(move |name, link| {
        let mut sites = voice::sites();
        let note = site::add(&mut sites, &name, &link).and_then(|()| keep_sites(sites));
        if let Some(window) = weak.upgrade() {
            show_sites(
                &window.global::<Hub>(),
                note.as_ref().err().map_or("", String::as_str),
            );
        }
        note.is_ok()
    });
    let weak = window.as_weak();
    hub.on_set_watch_sites(move |on| {
        let note = crate::sitewatch::switch(on).err().unwrap_or_default();
        if let Some(window) = weak.upgrade() {
            show_sites(&window.global::<Hub>(), &note);
        }
    });
    let weak = window.as_weak();
    hub.on_remove_site(move |name| {
        let mut sites = voice::sites();
        if sites.remove(name.as_str()).is_none() {
            return;
        }
        let note = keep_sites(sites).err().unwrap_or_default();
        if let Some(window) = weak.upgrade() {
            show_sites(&window.global::<Hub>(), &note);
        }
    });
    hub.on_set_tool(|name, on| tools_changed(mcp::set_on(&name, on)));
    hub.on_set_tool_key(|name, key, value| tools_changed(mcp::set_key(&name, &key, &value)));
    hub.on_forget_tool_keys(|name| tools_changed(mcp::forget_keys(&name)));
    // These too report back through voice_changed.
    hub.on_set_spotify_id(|text| {
        spotify::set_client_id(&text);
    });
    hub.on_spotify_connect(|text| spotify::connect(&text));
    hub.on_spotify_disconnect(spotify::disconnect);
    crate::usage::bind(window);
    crate::seek::bind(window);
    crate::memory::page::bind(window);
    crate::privacy::bind(window);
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

/// Whether the window is on `page`.
pub(crate) fn on_page(window: &AppWindow, page: i32) -> bool {
    window.global::<Hub>().get_page() == page
}

/// Opens another page of the window that shows one already.
pub(crate) fn go(window: &AppWindow, page: i32) {
    let hub = window.global::<Hub>();
    hub.set_page(page);
    hub.invoke_page_changed();
}

/// Who may speak to Nyx changed; the Ayarlar page shows it.
pub fn identity_changed() {
    if let Some(window) = window() {
        crate::identity::fill_settings(&window.global::<Identity>());
    }
}

/// What plays, the volume or the mixer changed; the Hub and Medya pages show it.
pub fn media_changed() {
    if let Some(window) = window() {
        let hub = window.global::<Hub>();
        if whole() || matches!(hub.get_page(), HUB_PAGE | MEDIA_PAGE) {
            show_media(&hub);
        }
        home::changed();
    }
}

/// The light refreshed; the Hub page shows it.
pub fn light_changed() {
    if let Some(window) = window() {
        let hub = window.global::<Hub>();
        if whole() || hub.get_page() == HUB_PAGE {
            show_light(&hub);
        }
        home::changed();
    }
}

/// A command was logged or the log cleared; the Asistan page reads it again.
pub fn command_logged() {
    if let Some(window) = window()
        && window.global::<Hub>().get_page() == ASSISTANT_PAGE
    {
        commands_log::load();
    }
}

/// A correction was written, or why not; the Asistan page shows which.
pub fn command_fixed(note: Option<String>) {
    match (note, window()) {
        (None, window) => {
            // Saved: the editor closes and the rows are read again.
            if let Some(window) = window {
                window.global::<Hub>().set_log_edit("".into());
            }
            command_logged();
        }
        (Some(note), Some(window)) => window.global::<Hub>().set_log_note(note.into()),
        (Some(_), None) => {}
    }
}

/// The newest commands, read off the UI thread; newest first.
pub fn command_log_read(read: Result<Vec<commands_log::Entry>, String>) {
    let Some(window) = window() else { return };
    let hub = window.global::<Hub>();
    // A correction is being typed; the rows are read again once it is saved or dropped.
    if !hub.get_log_edit().is_empty() {
        return;
    }
    let now = commands_log::now();
    match read {
        Ok(entries) => {
            let rows: Vec<LogRow> = entries
                .into_iter()
                .map(|e| {
                    let mut detail = format!(
                        "{} · {}",
                        commands_log::age(now, e.time),
                        commands_log::tier_label(&e.tier)
                    );
                    if !e.actions.is_empty() {
                        detail.push_str(" · ");
                        // The action's name, not its Rust payload.
                        let names: Vec<&str> = e
                            .actions
                            .iter()
                            .map(|a| a.split(['(', ' ', '{']).next().unwrap_or(a))
                            .collect();
                        detail.push_str(&names.join(", "));
                    }
                    LogRow {
                        // Slint's int is 32 bits; Unix seconds go as text.
                        time: e.time.to_string().into(),
                        text: e.text.into(),
                        detail: detail.into(),
                        fixed: e.fixed.into(),
                    }
                })
                .collect();
            hub.set_log_rows(ModelRc::new(VecModel::from(rows)));
            hub.set_log_note("".into());
        }
        Err(e) => hub.set_log_note(format!("Komut kaydı okunamadı: {e}").into()),
    }
}

/// The history of dictation was read or changed; the Asistan page shows it, any other keeps nothing.
pub fn dictations_read(read: Result<Vec<history::Entry>, String>) {
    let Some(window) = window() else { return };
    let hub = window.global::<Hub>();
    if hub.get_page() != ASSISTANT_PAGE {
        return;
    }
    let note = match read {
        Ok(entries) => {
            history::read(entries);
            String::new()
        }
        Err(e) => format!("Dikte geçmişi okunamadı: {e}. Hepsini sil ile baştan başlayabilir."),
    };
    hub.set_dictations_note(note.into());
    show_dictations(hub.get_dictation_query());
}

fn show_dictations(query: slint::SharedString) {
    let Some(window) = window() else { return };
    let now = commands_log::now();
    let rows: Vec<SiteRow> = history::find(&query)
        .into_iter()
        .map(|entry| SiteRow {
            name: entry.text.into(),
            url: commands_log::age(now, entry.time).into(),
        })
        .collect();
    let hub = window.global::<Hub>();
    hub.set_dictations(ModelRc::new(VecModel::from(rows)));
}

/// The light at a glance, or that Lantern holds it.
fn show_light(hub: &Hub) {
    let glance = app::with(|app| {
        let snap = app.light.snapshot();
        let devices = &snap.devices;
        let any = |wanted: &[LinkState]| devices.iter().any(|d| wanted.contains(&d.state));
        let ready = any(&[LinkState::Ready]);
        let connecting = any(&[LinkState::Connecting, LinkState::Reconnecting]);
        (ready, connecting, nyx_light::glance(app))
    });
    let Some((ready, connecting, glance)) = glance else {
        hub.set_light_ready(false);
        hub.set_light_mode("Lantern uygulamasında açık".into());
        hub.set_light_lit(false);
        return;
    };
    hub.set_light_ready(ready);
    hub.set_light_connecting(connecting);
    hub.set_light_on(glance.on);
    hub.set_light_mode(glance.mode.into());
    hub.set_light_lit(glance.color.is_some());
    if let Some([r, g, b]) = glance.color {
        hub.set_light_color(Color::from_rgb_u8(r, g, b));
    }
}

/// Copies what the island knows about media; without the island nothing is known.
fn show_media(hub: &Hub) {
    let known = island::with_island(|i| {
        hub.set_media(i.get_media());
        hub.set_media_failed(i.get_media_failed());
        hub.set_title(i.get_title());
        hub.set_artist(i.get_artist());
        hub.set_art(i.get_art());
        hub.set_has_art(i.get_has_art());
        hub.set_playing(i.get_playing());
        hub.set_can_previous(i.get_can_previous());
        hub.set_can_toggle(i.get_can_toggle());
        hub.set_can_next(i.get_can_next());
        hub.set_shuffle(i.get_shuffle());
        hub.set_repeat(i.get_repeat());
        hub.set_volume(i.get_volume());
        hub.set_apps(i.get_apps());
        hub.set_accent(i.get_accent());
        hub.set_can_seek(i.get_can_seek());
    });
    if known.is_none() {
        hub.set_media(false);
        hub.set_media_failed(false);
        hub.set_volume(-1);
        hub.set_apps(ModelRc::default());
        hub.set_can_seek(false);
    }
    show_time(hub);
}

/// How far the track is; only the other looks show it.
pub fn show_time(hub: &Hub) {
    let (elapsed, total, progress) =
        island::track_time().unwrap_or_else(|| ("00:00".into(), "—".into(), 0.0));
    hub.set_elapsed(elapsed.into());
    hub.set_total(total.into());
    hub.set_progress(progress);
}

/// Whether the hub's look shows the light and what plays beside every page.
fn whole() -> bool {
    home::look() != Look::Classic
}

/// The voice engine's state changed; the settings page shows it if the window is open.
pub fn voice_changed() {
    if let Some(window) = window() {
        show_voice(&window.global::<Hub>());
        home::changed();
    }
}

/// The routines changed outside the settings page, which shows them if the window is open.
pub fn routines_changed() {
    if let Some(window) = window() {
        show_routines(&window.global::<Hub>(), "");
    }
}

/// Kübra's settings or log changed; the Sistem page shows them if the window is open.
pub fn kubra_changed() {
    if let Some(window) = window() {
        crate::kubra::fill(&window.global::<Kubra>());
    }
}

/// The exam moved on; the Sistem page shows it if the window is open.
pub fn exam_changed() {
    if let Some(window) = window() {
        crate::exam::fill(&window.global::<Exam>());
    }
}

/// The request ledger changed; its page shows it if the window is open.
pub fn ledger_changed() {
    if let Some(window) = window() {
        ledger::fill(&window.global::<Requests>());
    }
}

/// The self-check began or ended; the Sistem page shows it if the window is open.
pub fn check_changed() {
    if let Some(window) = window() {
        show_check(&window);
        home::changed();
    }
}

fn show_check(window: &AppWindow) {
    let page = window.global::<Check>();
    let shown = check::shown();
    page.set_busy(shown.busy);
    page.set_line(shown.line.into());
    page.set_report(shown.report.into());
    let rows: Vec<CheckRow> = shown
        .rows
        .iter()
        .map(|row| CheckRow {
            name: row.name.into(),
            state: row.state as i32,
            word: row.state.word().into(),
            line: row.line.clone().into(),
            action: row.fix.map_or("", check::Fix::label).into(),
        })
        .collect();
    // New rows would take the keyboard from the button in one.
    if !page.get_rows().iter().eq(rows.iter().cloned()) {
        page.set_rows(ModelRc::new(VecModel::from(rows)));
    }
    let worst = check::worst(&shown.rows);
    let place = |at: usize| worst.get(at).map_or(-1, |&at| at as i32);
    page.set_wrong(worst.len() as i32);
    page.set_first(place(0));
    page.set_second(place(1));
}

/// The search for copies began, ended or was forgotten; the Asistan page shows it.
pub fn twins_changed() {
    if let Some(window) = window() {
        crate::twins::fill(&window.global::<Hub>());
    }
}

/// A backup of saves ended or its settings changed; the Ayarlar page shows it.
pub fn saves_changed() {
    if let Some(window) = window() {
        crate::saves::fill(&window.global::<Hub>());
    }
}

/// The clipboard's state changed; the Pano page shows it if the window is open.
pub fn clip_changed() {
    if let Some(window) = window() {
        show_clip(&window.global::<Hub>());
        home::changed();
    }
}

fn show_clip(hub: &Hub) {
    let s = nyx_clip::status();
    hub.set_clip(s.on);
    hub.set_clip_paused(s.paused);
    hub.set_clip_paste(s.paste);
    hub.set_clip_exclude(s.exclude.into());
    let status = if s.on {
        format!(
            "{} kayıt. {} geçmişi açar, {} ekrandan metin okur.",
            s.count,
            nyx_clip::HISTORY_HOTKEY,
            nyx_clip::OCR_HOTKEY
        )
    } else {
        "Kapalı.".to_owned()
    };
    hub.set_clip_status(status.into());
    hub.set_clip_note(s.note.into());
}

fn show_alerts(hub: &Hub) {
    let alerts = watch::alerts();
    hub.set_alerts(alerts.on);
    hub.set_quiet(alerts.quiet);
    hub.set_quiet_from(alerts.from.into());
    hub.set_quiet_to(alerts.to.into());
    hub.set_alerts_per_day(alerts.per_day.into());
}

fn show_breaks(hub: &Hub) {
    let breaks = breaks::chosen();
    hub.set_breaks(breaks.on);
    hub.set_breaks_every(breaks.choice() as i32);
}

fn show_voice(hub: &Hub) {
    show_alerts(hub);
    show_breaks(hub);
    let (calendar, calendar_note) = crate::agenda::calendar();
    hub.set_calendar(calendar.into());
    hub.set_calendar_note(calendar_note.into());
    hub.set_voice(voice::enabled());
    hub.set_voice_hotkey(crate::keys::talk().to_string().into());
    hub.set_voice_status(voice::status().into());
    hub.set_voice_note(voice::save_error().into());
    hub.set_voice_downloading(voice::downloading());
    hub.set_voice_download_size(voice::download_size().into());
    hub.set_duck(crate::duck::on());
    hub.set_command_log(voice::command_log());
    hub.set_memory(voice::memory());
    hub.set_talk(voice::talk_on());
    hub.set_song(voice::song::on());
    hub.set_follow_up(voice::more::on());
    hub.set_echo(voice::echo());
    hub.set_echo_status(voice::echo_status().into());
    hub.set_talk_missing(!voice::talk_model());
    let (voices, chosen, speed, pitch) = speech::voices();
    let rows: Vec<VoiceRow> = voices
        .into_iter()
        .map(|(name, detail)| VoiceRow {
            name: name.into(),
            detail: detail.into(),
        })
        .collect();
    hub.set_speak(speech::enabled());
    hub.set_speak_voices(ModelRc::new(VecModel::from(rows)));
    hub.set_speak_voice(chosen);
    hub.set_speak_speed(speed.into());
    hub.set_speak_pitch(pitch.into());
    hub.set_speak_note(speech::note().into());
    let accounts = cloud::accounts();
    if accounts.contains(&cloud::Account::Unknown) {
        // The first look at the page checks the accounts; the check calls back here.
        cloud::refresh();
    }
    hub.set_cloud(voice::cloud_index());
    hub.set_cloud_first(voice::cloud_first());
    hub.set_talk_stay(crate::talk::stay_index());
    hub.set_agy_status(cloud::status(0).into());
    hub.set_claude_status(cloud::status(1).into());
    hub.set_spotify_id(spotify::client_id().into());
    hub.set_spotify_redirect(nyx_spotify::REDIRECT_URI.into());
    hub.set_spotify_status(spotify::status().into());
    hub.set_spotify_connected(nyx_spotify::connected());
    let (lists, busy, note) = spotify::playlists();
    let lists: Vec<slint::SharedString> = lists.into_iter().map(Into::into).collect();
    hub.set_playlists(ModelRc::new(VecModel::from(lists)));
    hub.set_playlists_busy(busy);
    hub.set_playlist_note(note.into());
    hub.set_recognizer(voice::recognizer().into());
    hub.set_local_model(voice::local_model());
    show_tools(hub);
}

/// Shows the user's own tools after a change of them, and why it was refused.
fn tools_changed(result: Result<(), String>) {
    if let Some(window) = window() {
        let hub = window.global::<Hub>();
        show_tools(&hub);
        if let Err(why) = result {
            hub.set_tools_note(why.into());
        }
    }
}

fn show_tools(hub: &Hub) {
    let (rows, error) = mcp::rows();
    let rows: Vec<ToolRow> = rows
        .into_iter()
        .map(|row| ToolRow {
            name: row.name.into(),
            detail: row.detail.into(),
            on: row.on,
            usable: row.usable,
            missing: row.missing.into(),
            has_keys: row.has_keys,
        })
        .collect();
    // New rows would take a key half typed with them.
    if !hub.get_tools().iter().eq(rows.iter().cloned()) {
        hub.set_tools(ModelRc::new(VecModel::from(rows)));
    }
    hub.set_tools_file(mcp::file().into());
    hub.set_tools_note(error.into());
}

fn show_keys(hub: &Hub, note: &str) {
    let chord = keys::dictate();
    let names = Chord::ALL.map(|chord| slint::SharedString::from(chord.to_string()));
    hub.set_voice_hotkey(keys::talk().to_string().into());
    hub.set_dictation_keys(ModelRc::new(VecModel::from(names.to_vec())));
    hub.set_dictation_key(chord as i32);
    hub.set_dictation_hotkey(chord.to_string().into());
    hub.set_keys_note(note.into());
}

fn show_words(hub: &Hub, note: &str) {
    let rows: Vec<SiteRow> = dictation::words()
        .into_iter()
        .map(|(heard, wanted)| SiteRow {
            name: heard.into(),
            url: wanted.into(),
        })
        .collect();
    hub.set_words(ModelRc::new(VecModel::from(rows)));
    hub.set_words_note(note.into());
}

fn show_sites(hub: &Hub, note: &str) {
    let rows: Vec<SiteRow> = voice::sites()
        .into_iter()
        .map(|(name, url)| SiteRow {
            name: name.into(),
            url: url.into(),
        })
        .collect();
    hub.set_sites(ModelRc::new(VecModel::from(rows)));
    hub.set_sites_note(note.into());
    hub.set_watch_sites(crate::sitewatch::on());
}

fn show_folders(hub: &Hub, note: &str) {
    let rows: Vec<slint::SharedString> = crate::paths::roots()
        .iter()
        .map(|folder| folder.to_string_lossy().as_ref().into())
        .collect();
    hub.set_folders(ModelRc::new(VecModel::from(rows)));
    hub.set_folders_note(note.into());
}

/// Keeps the folders of file commands for the next start, then uses them, as [`keep_sites`].
fn keep_folders(folders: Vec<std::path::PathBuf>) -> Result<(), String> {
    island::write(|prefs| prefs.folders = folders.clone())
        .map_err(|e| format!("Klasörler kaydedilemedi ({e}), değişiklik yapılmadı."))?;
    crate::paths::set_roots(folders);
    crate::twins::forget();
    Ok(())
}

fn show_routines(hub: &Hub, note: &str) {
    let rows: Vec<RoutineRow> = voice::routines::all()
        .into_iter()
        .map(|routine| RoutineRow {
            phrase: routine.phrase.into(),
            commands: routine.commands.into(),
        })
        .collect();
    hub.set_routines(ModelRc::new(VecModel::from(rows)));
    hub.set_routines_note(note.into());
    if hub.get_page() == ASSISTANT_PAGE {
        show_habit(hub);
    }
}

/// The routine Nyx offers, on its card.
fn show_habit(hub: &Hub) {
    let (commands, note) = voice::habit::found().map_or_else(Default::default, |found| {
        let note = format!("Son 30 günde {} kez birlikte söyledin.", found.times);
        (found.list(), note)
    });
    hub.set_habit_commands(commands.into());
    hub.set_habit_note(note.into());
}

/// What Nyx offers a routine for may have changed; the Asistan page shows it.
pub fn habit_changed() {
    if let Some(window) = window() {
        let hub = window.global::<Hub>();
        if hub.get_page() == ASSISTANT_PAGE {
            show_habit(&hub);
        }
    }
}

/// Adds a routine and keeps it, or says why not.
pub fn add_routine(phrase: &str, commands: &str) -> Result<(), String> {
    let mut routines = voice::routines::all();
    voice::routines::add(&mut routines, phrase, commands)?;
    keep_routines(routines)?;
    if let Some(window) = window() {
        show_routines(&window.global::<Hub>(), "");
    }
    Ok(())
}

/// Keeps the routines for the next start, then uses them, as [`keep_sites`].
pub fn keep_routines(routines: Vec<voice::routines::Routine>) -> Result<(), String> {
    island::write(|prefs| prefs.routines = routines.clone())
        .map_err(|e| format!("Rutinler kaydedilemedi ({e}), değişiklik yapılmadı."))?;
    voice::routines::set(routines);
    // Those taught by voice show at once too.
    if let Some(window) = window() {
        show_routines(&window.global::<Hub>(), "");
    }
    Ok(())
}

/// Keeps the city of the weather for the next start, then uses it, as [`keep_sites`].
fn keep_city(text: &str) -> Result<(), String> {
    let city = text.trim().to_owned();
    if !city.is_empty() && !nyx_weather::valid(&city) {
        return Err("Şehir adı geçersiz.".into());
    }
    island::write(|prefs| prefs.city = city.clone())
        .map_err(|e| format!("Şehir kaydedilemedi ({e}), değişiklik yapılmadı."))?;
    weather::set_city(city);
    Ok(())
}

/// Keeps `sites` for the next start, then spoken commands use them; one that is not kept
/// changes nothing and says why.
fn keep_sites(sites: BTreeMap<String, String>) -> Result<(), String> {
    island::write(|prefs| prefs.sites = sites.clone())
        .map_err(|e| format!("Siteler kaydedilemedi ({e}), değişiklik yapılmadı."))?;
    voice::set_sites(sites);
    Ok(())
}

/// The light pages stay attached with their drafts while the window lives; hidden, they rest.
fn show_page(window: &AppWindow) {
    let hub = window.global::<Hub>();
    let page = hub.get_page();
    app::with(|app| app.show(whole() || page == LIGHT_PAGE));
    island::watch_apps(whole() || page == MEDIA_PAGE);
    if whole() && page != HUB_PAGE {
        show_light(&hub);
        show_media(&hub);
    }
    if page != ASSISTANT_PAGE {
        // The dictated texts are in memory only while they can be seen.
        history::put_away();
        hub.set_dictations(ModelRc::default());
    }
    match page {
        HUB_PAGE => {
            show_light(&hub);
            show_media(&hub);
        }
        ASSISTANT_PAGE => {
            // The page was made anew, and an open correction with it is gone.
            hub.set_log_edit("".into());
            commands_log::load();
            history::load();
            voice::habit::look();
            show_tools(&hub);
        }
        MEDIA_PAGE => show_media(&hub),
        SYSTEM_PAGE => check::run(),
        USAGE_PAGE => {
            crate::usage::show(window, "");
            crate::agents::ask_quota(false);
        }
        MEMORY_PAGE => crate::memory::page::show(window),
        PRIVACY_PAGE => crate::privacy::show(window),
        LEDGER_PAGE => ledger::fill(&window.global::<Requests>()),
        _ => {}
    }
}

pub fn tray_checks() -> Checks {
    let light = app::with(|app| Checks {
        light: app.light.snapshot().light.power == Some(true),
        game: app.game_prefs.borrow().watch.enabled,
        music: app.audio_prefs.borrow().on,
        ..Checks::default()
    })
    .unwrap_or_default();
    Checks {
        sounds: island::chimes(),
        greet: island::can_greet(),
        meeting: crate::meeting::running().is_some(),
        ..light
    }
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
        Command::Agents => crate::agents::show(),
        Command::Meetings => crate::meeting::show(),
        Command::Update => crate::update::show(),
        Command::Greet => island::greet(),
        Command::Sounds => {
            if let Err(e) = island::set_chimes(!island::chimes()) {
                nyx_light::win::error_box(&e);
            }
        }
        Command::Light | Command::Game | Command::Music => {
            let unseen = app::with(|app| match command {
                Command::Light => {
                    app.toggle_power();
                    app.page().is_none() && !app.draft.borrow().notice.is_empty()
                }
                Command::Game => {
                    app.change_game(|p| p.watch.enabled = !p.watch.enabled);
                    false
                }
                _ => {
                    app.change_audio(|p| p.on = !p.on);
                    false
                }
            });
            // Without the light (Lantern holds it) or out of sight, only the Işık page can say why.
            if unseen != Some(false) {
                open(Some(LIGHT_PAGE));
            }
        }
    }
}

// Run with `cargo test-hub` (`cargo test -p nyx --features fake-light`), so no test can reach the
// real strip.
#[cfg(all(test, feature = "fake-light"))]
mod tests {
    use std::{
        rc::Rc,
        sync::atomic::{AtomicBool, Ordering},
    };

    use slint::{
        PlatformError,
        platform::{
            Platform, WindowAdapter,
            software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        },
    };

    use super::*;

    struct Offscreen(Rc<MinimalSoftwareWindow>);

    impl Platform for Offscreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }
    }

    static LANTERN: AtomicBool = AtomicBool::new(true);

    fn light_page() -> Option<i32> {
        app::with(App::page).flatten()
    }

    fn hub<R>(f: impl FnOnce(Hub) -> R) -> Option<R> {
        window().map(|w| f(w.global::<Hub>()))
    }

    fn notice() -> String {
        app::with(|app| app.draft.borrow().notice.clone()).unwrap()
    }

    #[test]
    fn the_fake_light_copies_nothing_into_the_real_folder() {
        let id = std::process::id();
        let appdata = std::env::var_os("APPDATA").expect("Windows sets APPDATA");
        let nyx = std::path::Path::new(&appdata)
            .join("GearTech")
            .join(format!("NyxFakeTest{id}"));
        let lantern = std::env::temp_dir().join(format!("nyx-fake-lantern-{id}"));
        std::fs::create_dir_all(&lantern).unwrap();
        std::fs::write(lantern.join("settings.json"), "{}").unwrap();
        let refused = begin(&Source::Nyx {
            nyx: nyx.clone(),
            lantern: lantern.clone(),
        });
        let _ = std::fs::remove_dir_all(&lantern);
        assert!(refused.unwrap_err().contains("--settings"));
        assert!(!nyx.exists(), "refused before the copy");
    }

    /// What is half typed in the welcome goes nowhere until Enter or "Gönder", and the pages behind
    /// it cannot be reached with Tab.
    #[test]
    fn the_welcome_takes_only_what_is_sent_to_it() {
        use slint::platform::{Key, WindowEvent};

        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();
        let window = AppWindow::new().unwrap();
        let welcome = window.global::<Welcome>();
        let sent = Rc::new(RefCell::new(Vec::new()));
        let answers = sent.clone();
        welcome.on_answer(move |text| {
            answers.borrow_mut().push(text.to_string());
            true
        });
        let pages = Rc::new(std::cell::Cell::new(0));
        let changed = pages.clone();
        window
            .global::<Hub>()
            .on_page_changed(move || changed.set(changed.get() + 1));
        welcome.set_open(true);
        window.show().unwrap();
        screen.set_size(slint::PhysicalSize::new(1240, 720));
        slint::platform::update_timers_and_animations();
        let press = |text: slint::SharedString| {
            let window = window.window();
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text });
        };
        window
            .window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        press("a".into());
        window
            .window()
            .dispatch_event(WindowEvent::WindowActiveChanged(false));
        assert!(sent.borrow().is_empty(), "another window came in front");
        window
            .window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        press(Key::Tab.into());
        assert!(sent.borrow().is_empty(), "the keyboard moved on");
        press(" ".into());
        assert_eq!(sent.take(), ["a"], "\"Gönder\" sends it");
        for _ in 0..12 {
            press(Key::Tab.into());
            press(" ".into());
        }
        assert_eq!(pages.get(), 0);
        window.hide().unwrap();
    }

    /// The welcome stands in place of every look, takes the keyboard there, and gives it back.
    #[test]
    fn the_welcome_opens_and_closes_in_every_look() {
        use slint::platform::WindowEvent;

        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();
        let window = AppWindow::new().unwrap();
        // A page that is still rising in would not be the same picture twice.
        window.global::<nyx_light::ui::Theme>().set_calm(true);
        window.show().unwrap();
        screen.set_size(slint::PhysicalSize::new(1240, 720));
        window
            .window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        let (hub, welcome) = (window.global::<Hub>(), window.global::<Welcome>());
        let sent = Rc::new(RefCell::new(Vec::new()));
        let answers = sent.clone();
        welcome.on_answer(move |text| {
            answers.borrow_mut().push(text.to_string());
            true
        });
        let switched = Rc::new(std::cell::Cell::new(0));
        let switches = switched.clone();
        hub.on_set_voice(move |_| switches.set(switches.get() + 1));
        let mut buffer = vec![slint::Rgb8Pixel::default(); 1240 * 720];
        let mut draw = || {
            slint::platform::update_timers_and_animations();
            window.window().request_redraw();
            screen.draw_if_needed(|renderer| {
                renderer.render(&mut buffer, 1240);
            });
            buffer.clone()
        };
        let press = |text: &str| {
            let text = slint::SharedString::from(text);
            let window = window.window();
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text });
        };
        let press_shifted = |text: &str| {
            let (window, shift) = (window.window(), slint::platform::Key::Shift);
            window.dispatch_event(WindowEvent::KeyPressed { text: shift.into() });
            press(text);
            window.dispatch_event(WindowEvent::KeyReleased { text: shift.into() });
        };
        let mut pages = Vec::new();
        for look in 0..Look::ALL.len() as i32 {
            hub.set_look(look);
            // The first frames of a page still settle.
            let mut before = draw();
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(20));
                let next = draw();
                if next == before {
                    break;
                }
                before = next;
            }
            welcome.set_open(true);
            let during = draw();
            assert!(during != before, "look {look} is still there");
            press_shifted("Q");
            press("\n");
            assert_eq!(sent.take(), ["Q"], "look {look}");
            assert_eq!(switched.get(), 0, "a key of look {look} was behind it");
            welcome.set_open(false);
            assert!(draw() == before, "look {look} is not back");
            // The desk is the one that works by keys.
            press_shifted("Q");
            assert!(sent.borrow().is_empty());
            assert_eq!(switched.take(), i32::from(look == Look::Desk as i32));
            pages.push(during);
        }
        // The same page over all of them, but for the typeface.
        assert!(pages[1..].windows(2).all(|two| two[0] == two[1]));
        window.hide().unwrap();
    }

    /// Runs on the fake light, with a Lantern that quits while the window is closed.
    #[test]
    fn the_window_comes_and_goes_while_the_light_stays() {
        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(screen))).unwrap();
        let dir = std::env::temp_dir().join(format!("nyx-shell-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let source = Source::File(dir.join("settings.json"));

        start_light(source, || LANTERN.load(Ordering::Relaxed)).unwrap();
        assert!(app::with(|_| ()).is_none(), "Lantern holds the light");
        open(None);
        assert_eq!(hub(|h| (h.get_page(), h.get_light_busy())), Some((0, true)));
        // A tray switch without the light shows why.
        tray_command(Command::Music);
        assert_eq!(hub(|h| h.get_page()), Some(LIGHT_PAGE));
        close();
        assert!(window().is_none());

        LANTERN.store(false, Ordering::Relaxed);
        std::thread::sleep(LANTERN_CHECK + Duration::from_millis(200));
        slint::platform::update_timers_and_animations();
        assert!(
            app::with(|_| ()).is_some(),
            "the light starts once Lantern is gone"
        );
        assert_eq!(light_page(), None);

        open(Some(LIGHT_PAGE));
        assert_eq!(hub(|h| h.get_light_busy()), Some(false));
        assert_eq!(light_page(), Some(0));
        app::with(|app| app.draft.borrow_mut().notice = "kalır".into());
        let go = |page| {
            hub(|h| {
                h.set_page(page);
                h.invoke_page_changed();
            })
        };
        go(0);
        assert_eq!(light_page(), None, "hidden pages rest");
        go(LIGHT_PAGE);
        assert_eq!(light_page(), Some(0));
        assert_eq!(notice(), "kalır", "switching pages keeps the drafts");

        close();
        assert_eq!(light_page(), None);
        assert_eq!(notice(), "", "closing frees the drafts");
        open(None);
        assert_eq!(
            hub(|h| (h.get_page(), h.get_light_busy())),
            Some((0, false))
        );
        go(LIGHT_PAGE);
        assert_eq!(light_page(), Some(0));
        close();
        App::stop().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_memory_page_searches_edits_pins_and_deletes_one_entry() {
        use crate::memory::{self, Command};
        use nyx_light::ui::{Memories, MemoryRow};

        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(screen))).unwrap();
        open(None);
        let window = window().unwrap();
        super::go(&window, MEMORY_PAGE);
        let page = window.global::<Memories>();
        let rows = || page.get_rows().iter().collect::<Vec<MemoryRow>>();
        let texts = || {
            let all = rows().into_iter().map(|row| row.text.to_string());
            all.collect::<Vec<_>>()
        };
        assert_eq!((page.get_state(), rows().len()), (1, 0), "read, and empty");
        memory::set_on(true);
        let remember = |text: &str| memory::run(Command::Remember(text.into()), |_| {});
        remember("kedim Pamuk");
        remember("favori rengim mavi");
        memory::episode(nyx_memory::Role::User, "balkonda hava nasıl");
        page.invoke_load();
        assert_eq!(rows().len(), 3, "told ones show at once");
        page.invoke_look("RENG".into());
        assert_eq!(texts(), ["favori rengim mavi"]);
        let row = rows().remove(0);
        // While one is written no answer takes the row away; a refusal leaves it open.
        page.set_edit(row.key.clone());
        page.invoke_look("".into());
        assert_eq!(texts(), ["favori rengim mavi"]);
        let key = format!("(ghp_{})", "a1B2".repeat(9));
        for secret in ["wifi şifresi kedi1234", key.as_str()] {
            page.set_note("".into());
            page.invoke_keep(row.key.clone(), row.text.clone(), secret.into());
            assert_eq!(page.get_edit(), row.key);
            assert!(page.get_note().contains("saklamam"), "{}", page.get_note());
        }
        page.invoke_keep(row.key.clone(), row.text, "favori rengim yeşil".into());
        assert_eq!(page.get_edit(), "");
        assert!(
            texts().contains(&"favori rengim yeşil".into()),
            "{:?} {}",
            texts(),
            page.get_note()
        );
        // The row of a text that changed meanwhile names nothing any more.
        page.invoke_remove(row.key, "favori rengim mavi".into());
        assert!(page.get_note().contains("değişmiş"));
        assert_eq!(rows().len(), 3);
        let talk = rows().into_iter().find(|row| row.talk).unwrap();
        page.invoke_pin(talk.key.clone(), talk.text.clone(), true);
        assert!(rows()[0].pinned && rows()[0].key == talk.key, "on top");
        // An answer under way when it goes is not kept, and another row being written stays open.
        crate::voice::tests::reset();
        memory::pause();
        page.invoke_remove(talk.key, talk.text);
        assert!(crate::voice::wiped(), "before the job runs");
        let other = rows().into_iter().find(|row| !row.talk).unwrap().key;
        page.set_edit(other.clone());
        memory::resume();
        assert_eq!(page.get_edit(), other);
        page.set_edit("".into());
        page.invoke_load();
        assert_eq!(rows().len(), 2);
        memory::pause();
        page.invoke_look("ked".into());
        page.invoke_look("yeşil".into());
        memory::resume();
        assert_eq!(texts(), ["favori rengim yeşil"], "of the last search");
        page.invoke_look("".into());
        memory::forget_all();
        assert_eq!((page.get_state(), rows().len()), (1, 0));
        memory::set_on(false);
        close();
    }

    /// Every look is filled by the app and drawn, and leaves nothing running behind.
    #[test]
    fn every_look_is_filled_and_drawn() {
        use nyx_light::ui::{Home, NyxState, Plan, Shell, StripState};

        let screen = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(screen.clone()))).unwrap();
        let dir = std::env::temp_dir().join(format!("nyx-looks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        start_light(Source::File(dir.join("settings.json")), || false).unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(20);
        while !app::with(|app| {
            let devices = &app.light.snapshot().devices;
            devices.iter().any(|d| d.state == LinkState::Ready)
        })
        .unwrap()
        {
            assert!(std::time::Instant::now() < end, "no fake light");
            std::thread::sleep(Duration::from_millis(5));
        }
        let picture = |name: &str, width: u32, height: u32| {
            screen.set_size(slint::PhysicalSize::new(width, height));
            let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(width, height);
            for _ in 0..4 {
                slint::platform::update_timers_and_animations();
                app::with(App::refresh);
                light_changed();
                screen.request_redraw();
                screen.draw_if_needed(|renderer| {
                    renderer.render(pixels.make_mut_slice(), width as usize);
                });
                std::thread::sleep(Duration::from_millis(160));
            }
            let first = pixels.as_slice()[0];
            assert!(pixels.as_slice().iter().any(|p| *p != first), "{name}");
            if let Some(folder) = std::env::var_os("LANTERN_SHOTS") {
                let mut file = format!("P6 {width} {height} 255\n").into_bytes();
                file.extend_from_slice(pixels.as_bytes());
                let path = std::path::Path::new(&folder).join(format!("{name}.ppm"));
                std::fs::write(path, file).unwrap();
            }
        };
        open(None);
        let window = window().unwrap();
        window.global::<Shell>().invoke_set_power(true);
        window.global::<Shell>().invoke_set_brightness(70.0);
        window
            .global::<nyx_light::ui::Light>()
            .invoke_set_hex("#0000FF".into());
        let (hub, home) = (window.global::<Hub>(), window.global::<Home>());
        crate::memory::set_on(true);
        for text in ["favori rengim mavi", "her zaman kısa yanıt ver"] {
            let told = crate::memory::Command::Remember(text.into());
            crate::memory::run(told, |done| assert!(done.is_ok()));
        }
        for (index, look) in Look::ALL.into_iter().enumerate() {
            hub.invoke_set_look(index as i32);
            assert_eq!((hub.get_look(), home::look()), (index as i32, look));
            let whole = look != Look::Classic;
            assert_eq!(app::with(App::whole), Some(whole));
            assert_eq!(light_page().is_some(), whole);
            island::said("ışığı mavi yap");
            island::voice(NyxState::Happy, "Işık mavi.");
            picture(&format!("{look:?}"), 1240, 720);
            // Dark, and with a light that moves.
            let theme = window.global::<nyx_light::ui::Theme>();
            theme.set_dark(true);
            let light = window.global::<nyx_light::ui::Light>();
            light.invoke_start_animation();
            picture(&format!("{look:?}-kucuk"), 981, 560);
            theme.set_dark(false);
            light.invoke_set_hex("#0000FF".into());
            for (page, name) in [(MEMORY_PAGE, "hafiza"), (PRIVACY_PAGE, "gizlilik")] {
                super::go(&window, page);
                picture(&format!("{look:?}-{name}"), 981, 560);
            }
            super::go(&window, HUB_PAGE);
            // The request ledger opens in each, empty, filled and with a file it cannot read.
            let requests = window.global::<Requests>();
            hub.set_page(LEDGER_PAGE);
            for (state, fill) in ledger::tests::STATES {
                let folder = fill();
                hub.invoke_page_changed();
                assert_eq!(requests.get_rows().row_count() > 0, state == "dolu");
                assert_eq!(!requests.get_note().is_empty(), state == "hata");
                picture(&format!("{look:?}-defter-{state}"), 1240, 900);
                std::fs::remove_dir_all(folder).unwrap();
            }
            hub.set_page(HUB_PAGE);
            hub.invoke_page_changed();
            if !whole {
                continue;
            }
            assert_eq!(window.global::<Shell>().get_strip(), StripState::Lit);
            assert_eq!(window.global::<Shell>().get_trail().row_count(), 48);
            assert!(!home.get_date().is_empty());
            let told = home.get_turns();
            let last = told.row_data(told.row_count() - 1).unwrap();
            assert_eq!((last.answer.as_str(), last.state), ("Işık mavi.", 0));
            island::voice(NyxState::Idle, "");
            // Its pages open over it.
            hub.set_page(SETTINGS_PAGE);
            hub.invoke_page_changed();
            picture(&format!("{look:?}-ayarlar"), 1240, 720);
            hub.set_page(HUB_PAGE);
            hub.invoke_page_changed();
        }

        // The words of Sohbet do what they say.
        assert_eq!(home::look(), Look::Talk);
        let word = |act: &str| {
            let says = home.get_says();
            let mut words = says
                .iter()
                .flat_map(|say| say.words.iter().collect::<Vec<_>>());
            words
                .find(|word| word.act == act)
                .map(|word| word.text.to_string())
        };
        // The light answers from its own thread.
        let becomes = |act: &str, text: &str| {
            let end = std::time::Instant::now() + Duration::from_secs(5);
            while word(act).as_deref() != Some(text) {
                assert!(std::time::Instant::now() < end, "{act}: {:?}", word(act));
                std::thread::sleep(Duration::from_millis(5));
                app::with(App::refresh);
                light_changed();
            }
        };
        home.invoke_set_topic(0);
        becomes("light:bright", "yüzde 70");
        home.invoke_turn("light:bright".into(), -20);
        becomes("light:bright", "yüzde 50");
        home.invoke_act("light:power".into());
        becomes("light:power", "kapalı");
        home.invoke_act("light:power".into());
        becomes("light:power", "yanıyor");
        home.invoke_pin("light".into());
        assert_eq!(home.get_pinned().row_count(), 1);
        home.invoke_pin("light".into());
        assert_eq!(home.get_pinned().row_count(), 0);
        for topic in 0..8 {
            home.invoke_set_topic(topic);
            assert!(home.get_says().row_count() > 0, "{topic}");
            picture(&format!("Talk-{topic}"), 1240, 720);
        }
        home.invoke_set_topic(4);
        home.invoke_act("plan-add".into());
        assert_eq!(hub.get_page(), LIGHT_PAGE);
        assert!(window.global::<Plan>().get_editing());

        drop(window);
        close();
        assert_eq!(light_page(), None);
        home::set_look(Look::Classic).unwrap();
        App::stop().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
