//! Copies the state into the window and passes what the user does to the app.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use lantern_audio::{MOODS, Reaction as MusicReaction, Source};
use lantern_core::{
    action::{GradientStyle, LightAction},
    ble::Address,
    color::{Hsv, Rgb, rgb},
    engine::{LinkState, OverlaySource, Snapshot},
    protocol::{Frame, HARDWARE_EFFECTS, HardwareEffect, NameMatch},
    strip::StripProfile,
};
use lantern_game::{
    CaptureState, KNOWN_GAMES, Region,
    valorant::{self, AGENTS, Look},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{
    Color, ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString,
    VecModel,
};

use crate::{
    app::{
        App, GAME_PAGE, MUSIC_PAGE, ROOM_PAGE, Ui, default_palette, own_look, reaction, usable,
        with,
    },
    room, text,
    ui::{
        AppWindow, Device, DeviceRow, FoundRow, Game, Light, Music, Plan, PlanRow, ReactionRow,
        Room, SceneRow, Shell, StripState, Theme,
    },
    win,
};

const MUSIC_REACTIONS: [MusicReaction; 7] = [
    MusicReaction::Live,
    MusicReaction::BassBrightness,
    MusicReaction::BassPulse,
    MusicReaction::HighColor,
    MusicReaction::BeatStep,
    MusicReaction::EnergyHue,
    MusicReaction::Spectrum,
];
/// In the order of the choice on the Game page.
const LOOKS: [Look; 3] = [Look::Screen, Look::Agent, Look::Combat];
/// How many colours the strip is remembered by, and how often a moving one adds the next.
const TRAIL: usize = 48;
const TRAIL_STEP: Duration = Duration::from_millis(90);
/// The longest palette the engine and the music accept.
const PALETTE_MAX: usize = 8;

type Rows<T> = Rc<VecModel<T>>;

/// The lists of the window. They are changed row by row, so nothing that stayed the same is
/// built or drawn again.
pub struct Models {
    strip: Rows<Color>,
    trail: Rows<Color>,
    trailed: Cell<Option<Instant>>,
    scenes: Rows<SceneRow>,
    palette: Rows<Color>,
    palette_codes: Rows<SharedString>,
    music_palette: Rows<Color>,
    music_codes: Rows<SharedString>,
    reactions: Rows<ReactionRow>,
    excluded: Rows<SharedString>,
    agent_colors: Rows<Color>,
    plans: Rows<PlanRow>,
    plan_days: Rows<bool>,
    plan_scenes: Rows<SharedString>,
    found: Rows<FoundRow>,
    known: Rows<DeviceRow>,
    /// What the screen reader text of the desk picture was made from.
    said: Cell<Option<Said>>,
}

type Said = (StripState, Option<[u8; 3]>, bool);

impl Models {
    pub fn attach(window: &AppWindow) -> Self {
        fn rows<T: Clone + 'static>(set: impl FnOnce(ModelRc<T>)) -> Rows<T> {
            let model = Rc::new(VecModel::default());
            set(model.clone().into());
            model
        }
        let (shell, light) = (window.global::<Shell>(), window.global::<Light>());
        let (music, game) = (window.global::<Music>(), window.global::<Game>());
        let (plan, device) = (window.global::<Plan>(), window.global::<Device>());
        Models {
            strip: rows(|m| shell.set_strip_colors(m)),
            trail: rows(|m| shell.set_trail(m)),
            trailed: Cell::new(None),
            scenes: rows(|m| light.set_scenes(m)),
            palette: rows(|m| light.set_palette(m)),
            palette_codes: rows(|m| light.set_palette_codes(m)),
            music_palette: rows(|m| music.set_palette(m)),
            music_codes: rows(|m| music.set_palette_codes(m)),
            reactions: rows(|m| game.set_reactions(m)),
            excluded: rows(|m| game.set_excluded(m)),
            agent_colors: rows(|m| game.set_agent_colors(m)),
            plans: rows(|m| plan.set_rows(m)),
            plan_days: rows(|m| plan.set_days(m)),
            plan_scenes: rows(|m| plan.set_scenes(m)),
            found: rows(|m| device.set_found(m)),
            known: rows(|m| device.set_known(m)),
            said: Cell::new(None),
        }
    }
}

/// Makes `model` show `rows`, touching only what is not the same.
pub fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    sync_by(model, rows, T::eq);
}

fn sync_by<T: Clone + 'static>(model: &VecModel<T>, rows: Vec<T>, same: impl Fn(&T, &T) -> bool) {
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
    for (i, row) in rows.into_iter().enumerate() {
        match model.row_data(i) {
            Some(old) if same(&old, &row) => {}
            Some(_) => model.set_row_data(i, row),
            None => model.push(row),
        }
    }
}

fn color(c: Rgb) -> Color {
    Color::from_rgb_u8(c.r, c.g, c.b)
}

fn sync_palette(
    colors: &VecModel<Color>,
    codes: &VecModel<SharedString>,
    palette: impl Iterator<Item = Rgb>,
) {
    let palette: Vec<Rgb> = palette.collect();
    sync(colors, palette.iter().map(|c| color(*c)).collect());
    sync(codes, palette.iter().map(|c| c.hex().into()).collect());
}

/// The native window handle, when the window has one.
pub fn hwnd(window: &AppWindow) -> Option<isize> {
    let handle = window.window().window_handle();
    match handle.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

pub fn bring_to_front(window: &AppWindow) {
    // Without a handle the window is visible anyway, only maybe not in front.
    if let Some(hwnd) = hwnd(window) {
        win::bring_to_front(windows::Win32::Foundation::HWND(hwnd as *mut _));
    }
}

// --- Strip ------------------------------------------------------------------------------

/// The colours a firmware effect runs through; only the controller knows which one is on.
fn effect_colors(effect: &HardwareEffect) -> Vec<Rgb> {
    const NAMES: [(&str, Rgb); 7] = [
        ("red", rgb(255, 0, 0)),
        ("green", rgb(0, 255, 0)),
        ("blue", rgb(0, 0, 255)),
        ("yellow", rgb(255, 255, 0)),
        ("cyan", rgb(0, 255, 255)),
        ("purple", rgb(255, 0, 255)),
        ("white", rgb(255, 255, 255)),
    ];
    let all = |n: usize| NAMES[..n].iter().map(|(_, c)| *c).collect();
    match effect.id {
        "jump_3" | "crossfade_3" => all(3),
        "jump_7" | "crossfade_7" | "strobe_7" => all(7),
        id => NAMES
            .iter()
            .filter(|(name, _)| id.contains(name))
            .map(|(_, c)| *c)
            .collect(),
    }
}

/// What the light does right now, as colours along the strip. `level` is the brightness the
/// strip has now, when the engine knows it better than the stored one.
fn strip(
    snap: &Snapshot,
    shown: Option<[u8; 3]>,
    base: Option<[u8; 3]>,
    level: Option<u8>,
) -> (StripState, Vec<Color>) {
    let any = |wanted: &[LinkState]| snap.devices.iter().any(|d| wanted.contains(&d.state));
    if !any(&[LinkState::Ready]) {
        let trying = any(&[LinkState::Connecting, LinkState::Reconnecting]);
        let state = if trying {
            StripState::Connecting
        } else {
            StripState::Broken
        };
        return (state, Vec::new());
    }
    if snap.light.power == Some(false) {
        return (StripState::Off, Vec::new());
    }
    let colors = match (shown.or(base), &snap.light.look) {
        (Some(c), _) => vec![c.into()],
        (None, Some(LightAction::Effect { effect, .. })) => effect_colors(effect),
        _ => return (StripState::Unknown, Vec::new()),
    };
    let level = level.or(snap.light.brightness).unwrap_or(100);
    let colors = colors.iter().map(|c: &Rgb| {
        let [r, g, b] = room::glow([c.r, c.g, c.b], level);
        Color::from_rgb_u8(r, g, b)
    });
    (StripState::Lit, colors.collect())
}

/// The first try of a link; a retry after a loss can wait for minutes and does not count.
fn first_try(state: LinkState) -> bool {
    state == LinkState::Connecting
}

/// What the desk picture shows, for a screen reader. A colour that keeps changing is not read out.
fn preview(state: StripState, shown: Option<[u8; 3]>, moving: bool) -> String {
    let what = match (state, shown) {
        (StripState::Lit, _) if moving => "değişen renk, açık".into(),
        (StripState::Lit, Some(c)) => format!("{}, açık", Rgb::from(c).hex()),
        (StripState::Lit, None) => "kumanda efekti, açık".into(),
        (StripState::Off, _) => "kapalı".into(),
        (StripState::Unknown, _) => "renk bilinmiyor".into(),
        (StripState::Connecting, _) => "bağlanıyor".into(),
        (StripState::Broken, _) => "bağlı değil".into(),
    };
    format!("Işık önizlemesi: {what}")
}

/// The colour the overlay on top asks for, when there is one.
fn overlaid(app: &App) -> Option<[u8; 3]> {
    app.light
        .overlay_color(OverlaySource::Measure)
        .or_else(|| app.light.overlay_color(OverlaySource::Game))
        .or_else(|| app.light.overlay_color(OverlaySource::Audio))
}

pub fn fill_strip(app: &App, ui: &Ui, snap: &Snapshot) {
    let shell = ui.window.global::<Shell>();
    // What the strip shows this moment, overlays and fades included; what is asked for while no
    // strip is connected.
    let live = app.light.shown();
    let shown = overlaid(app);
    let base = app.light.base_color();
    let (state, colors) = strip(
        snap,
        live.map(|(c, _)| c).or(shown),
        base,
        live.and_then(|(_, level)| level),
    );
    let moving = snap.overlay.is_some()
        || matches!(
            snap.light.look,
            Some(LightAction::Gradient { .. } | LightAction::Fade { .. })
        );
    if app.whole() {
        fill_trail(&ui.models, &colors, moving && win::animations_enabled());
    }
    sync(&ui.models.strip, colors);
    shell.set_strip(state);
    shell.set_linking(
        state == StripState::Connecting && snap.devices.iter().any(|d| first_try(d.state)),
    );
    let said = (state, if moving { None } else { shown.or(base) }, moving);
    if ui.models.said.replace(Some(said)) != Some(said) {
        shell.set_preview(preview(said.0, said.1, said.2).into());
    }
    let testing = app.draft.borrow().wire_test.is_some();
    shell.set_status(text::status(snap, reaction(app), own_look(app), testing).into());
}

/// The colours of the last seconds, for the looks that draw the strip as a row of cells. One that
/// stands still, or with movement turned off in Windows, is the same all along.
fn fill_trail(models: &Models, now: &[Color], moving: bool) {
    let Some(&first) = now.first() else {
        models.trailed.set(None);
        return models.trail.set_vec(Vec::new());
    };
    let (trail, last) = (&models.trail, models.trailed.get());
    if !moving {
        models.trailed.set(None);
        // A firmware effect's colours stand in blocks, as nobody knows which one is on.
        let all = (0..TRAIL).map(|i| now[i * now.len() / TRAIL]);
        return sync(trail, all.collect());
    }
    if last.is_some_and(|at| at.elapsed() < TRAIL_STEP) {
        return;
    }
    models.trailed.set(Some(Instant::now()));
    let older: Vec<Color> = trail.iter().take(TRAIL - 1).collect();
    let mut next: Vec<Color> = std::iter::once(first).chain(older).collect();
    next.resize(TRAIL, first);
    sync(trail, next);
}

/// The light at a glance, for the island.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Glance {
    /// What the strip shows now, at its brightness; `None` while it is off or unknown.
    pub color: Option<[u8; 3]>,
    pub on: bool,
    /// What the light does, such as "renk #FF8800" or "müzik ritmi".
    pub mode: String,
    /// The last failure of a command, empty after one worked.
    pub notice: String,
}

pub fn glance(app: &App) -> Glance {
    let snap = app.light.snapshot();
    let live = app.light.shown();
    let shown = live.map(|(c, _)| c).or_else(|| overlaid(app));
    let base = app.light.base_color();
    let (state, colors) = strip(&snap, shown, base, live.and_then(|(_, level)| level));
    // A firmware effect gets made-up colours on the strip picture; the island shows none.
    let lit = state == StripState::Lit && shown.or(base).is_some();
    let mode = match state {
        StripState::Lit | StripState::Off | StripState::Unknown => {
            let testing = app.draft.borrow().wire_test.is_some();
            text::doing(&snap, reaction(app), own_look(app), testing)
        }
        StripState::Connecting => "bağlanıyor".into(),
        StripState::Broken => "bağlı değil".into(),
    };
    Glance {
        color: colors
            .first()
            .filter(|_| lit)
            .map(|c| [c.red(), c.green(), c.blue()]),
        on: snap.light.power == Some(true),
        mode,
        notice: app.draft.borrow().notice.clone(),
    }
}

/// The photo, or why the drawn desk stands in.
pub fn show_photo(ui: &Ui, photo: Result<room::Photo, String>) {
    let shown = ui.window.global::<Room>();
    let photo = match photo {
        Ok(photo) => photo,
        Err(reason) => {
            shown.set_photo_note(reason.into());
            return;
        }
    };
    let [l, t, r, b] = room::MONITOR_SCREEN;
    shown.set_screen_x(l);
    shown.set_screen_y(t);
    shown.set_screen_w(r - l);
    shown.set_screen_h(b - t);
    shown.set_aspect(photo.night.width() as f32 / photo.night.height().max(1) as f32);
    shown.set_night(Image::from_rgba8(photo.night));
    shown.set_light(Image::from_rgba8(photo.light));
    shown.set_photo_note("".into());
    shown.set_has_photo(true);
}

pub fn show_screen(ui: &Ui, screen: room::Screen) {
    let shown = ui.window.global::<Room>();
    match screen {
        room::Screen::Frame(frame) => {
            shown.set_screen(Image::from_rgba8(frame));
            shown.set_screen_note("".into());
            shown.set_has_screen(true);
        }
        room::Screen::Dark(reason) => {
            shown.set_has_screen(false);
            shown.set_screen(Image::default());
            shown.set_screen_note(reason.into());
        }
    }
}

// --- Pages ------------------------------------------------------------------------------

pub fn fill(app: &App, ui: &Ui, snap: &Snapshot) {
    fill_strip(app, ui, snap);
    let calm = !win::animations_enabled();
    ui.window.global::<Theme>().set_calm(calm);
    let shell = ui.window.global::<Shell>();
    shell.set_connect_text(match shell.get_strip() {
        StripState::Connecting => "Bağlanıyor".into(),
        _ if snap.devices.is_empty() && snap.scanning => "Aranıyor".into(),
        _ if snap.devices.is_empty() => "Işık ara".into(),
        _ => "Işığı bağla".into(),
    });
    let notice = match &snap.store_error {
        Some(e) => format!(
            "Ayarlar kaydedilemedi ({e}). Diskte yer olduğunu kontrol et, 10 saniyede bir yeniden denenir."
        ),
        None => app.draft.borrow().notice.clone(),
    };
    shell.set_notice(notice.into());
    shell.set_power_known(snap.light.power.is_some());
    shell.set_power_on(snap.light.power == Some(true));
    shell.set_brightness_known(snap.light.brightness.is_some());
    shell.set_brightness(snap.light.brightness.unwrap_or(100).into());
    // The other looks show parts of every page at once.
    let (page, whole) = (shell.get_page(), app.whole());
    if whole || page == 0 {
        fill_light(app, ui, snap);
    }
    if whole || page == MUSIC_PAGE {
        fill_music(app, ui, snap);
    }
    if whole || page == GAME_PAGE {
        fill_game(app, ui, snap);
    }
    if whole || page == 3 {
        fill_plan(app, ui, snap);
    }
    if whole || !(0..=3).contains(&page) && page != ROOM_PAGE {
        fill_device(app, ui, snap);
    }
}

fn fill_light(app: &App, ui: &Ui, snap: &Snapshot) {
    let light = ui.window.global::<Light>();
    let draft = app.draft.borrow();
    let look = snap.light.look.as_ref();
    let solid = match look {
        Some(LightAction::Color { .. } | LightAction::White { .. }) => {
            app.light.base_color().map(Rgb::from)
        }
        _ => None,
    };
    light.set_has_color(solid.is_some());
    if let Some(c) = solid {
        let exact = c.to_hsv();
        // White has no hue and rounding moves it, so the marker stays where it was put.
        let (h, s) = draft.hue;
        let same = Hsv { h, s, v: 1.0 }.to_rgb() == c;
        let (h, s) = if same { (h, s) } else { (exact.h, exact.s) };
        light.set_hue(h as f32);
        light.set_saturation(s as f32);
    }
    let part = |f: fn(Rgb) -> String| solid.map(f).unwrap_or_default().into();
    light.set_hex(part(Rgb::hex));
    light.set_red(part(|c| c.r.to_string()));
    light.set_green(part(|c| c.g.to_string()));
    light.set_blue(part(|c| c.b.to_string()));
    light.set_kelvin(match look {
        Some(LightAction::White { kelvin }) => f32::from(*kelvin),
        _ => f32::from(draft.kelvin),
    });

    let rows = app.light.settings().scenes.into_iter().map(|scene| {
        let active = look.is_some_and(|l| scene.actions.contains(l))
            && scene.actions.iter().all(|a| match a {
                LightAction::Brightness { percent } => snap.light.brightness == Some(*percent),
                LightAction::Power { on } => snap.light.power == Some(*on),
                action => look == Some(action),
            });
        let colors: Vec<Color> = scene.palette().into_iter().take(4).map(color).collect();
        SceneRow {
            active,
            colors: Rc::new(VecModel::from(colors)).into(),
            id: scene.id.into(),
            name: scene.name.into(),
        }
    });
    sync_by(&ui.models.scenes, rows.collect(), |a, b| {
        (&a.id, &a.name, a.active) == (&b.id, &b.name, b.active)
            && a.colors.iter().eq(b.colors.iter())
    });

    let running = match look {
        Some(LightAction::Effect { effect, .. }) => {
            HARDWARE_EFFECTS.iter().position(|e| e == *effect)
        }
        _ => None,
    };
    light.set_effect(running.map_or(-1, |i| i as i32));
    light.set_effect_speed(match look {
        Some(LightAction::Effect { speed, .. }) => f32::from(*speed),
        _ => f32::from(draft.speed),
    });
    let style = text::STYLES[draft.style].0;
    light.set_style(draft.style as i32);
    light.set_style_running(
        matches!(look, Some(LightAction::Gradient { style: s, .. }) if *s == style),
    );
    light.set_uses_period(matches!(
        style,
        GradientStyle::Loop
            | GradientStyle::Breathe
            | GradientStyle::Ocean
            | GradientStyle::Rainbow
            | GradientStyle::Pulse
            | GradientStyle::Aurora
            | GradientStyle::Plasma
    ));
    light.set_uses_palette(!matches!(
        style,
        GradientStyle::Zen | GradientStyle::Rainbow
    ));
    light.set_period(draft.period.into());
    let palette = draft.palette.iter().copied();
    sync_palette(&ui.models.palette, &ui.models.palette_codes, palette);
}

pub fn fill_levels(app: &App, ui: &Ui, snap: &Snapshot) {
    let music = ui.window.global::<Music>();
    let on = app.audio_prefs.borrow().on;
    let levels = app.levels();
    // Whole percents, so a level that only trembles is not drawn again.
    let whole = |v: f32| (v.clamp(0.0, 1.0) * 100.0).round() / 100.0;
    music.set_bass(whole(levels.bass));
    music.set_mid(whole(levels.mid));
    music.set_high(whole(levels.high));
    let running = levels.status == lantern_audio::Status::Running;
    music.set_volume(if running && levels.db > -90.0 {
        format!("{:.0} dB", levels.db).into()
    } else {
        "sessiz".into()
    });
    music.set_bpm(match levels.bpm {
        Some(bpm) => format!("{bpm:.0} vuruş/dk").into(),
        None => "bulunmadı".into(),
    });
    music.set_state(text::audio(on, usable(snap), levels).into());
}

fn fill_music(app: &App, ui: &Ui, snap: &Snapshot) {
    let music = ui.window.global::<Music>();
    let prefs = app.audio_prefs.borrow();
    let draft = app.draft.borrow();
    let config = &prefs.config;
    music.set_on(prefs.on);
    music.set_source(i32::from(config.source == Source::Microphone));
    let reaction = MUSIC_REACTIONS.iter().position(|r| *r == config.reaction);
    music.set_reaction(reaction.map_or(-1, |i| i as i32));
    music.set_sensitivity((config.sensitivity * 100.0).round());
    music.set_smoothing((config.smoothing * 100.0).round());
    music.set_use_light_color(prefs.use_light_color);
    let mood = MOODS.iter().position(|(_, p)| *p == config.palette);
    music.set_mood(mood.map_or(-1, |i| i as i32));
    let palette = config.palette.iter().map(|&c| c.into());
    sync_palette(&ui.models.music_palette, &ui.models.music_codes, palette);
    music.set_tapped(draft.tapped);
    music.set_mic(draft.mic.map_or(-1, i32::from));
    music.set_mic_sensitivity(draft.mic_level.into());
    music.set_mic_mode(draft.mic_mode.map_or(-1, |i| i as i32));
    fill_levels(app, ui, snap);
}

pub fn fill_game_state(app: &App, ui: &Ui, snap: &Snapshot) {
    let game = ui.window.global::<Game>();
    let prefs = app.game_prefs.borrow();
    app.with_game(|g| {
        let (live, status) = (g.live(), g.status());
        let on = prefs.watch.enabled;
        // A covered game is still watched, although its reactions are paused.
        let watched = live.playing || status.capture == CaptureState::Covered;
        let state = text::game_state(on, usable(snap), watched, status.desktop.as_ref());
        game.set_state(state.into());
        let name = live.game.as_ref().map(|g| g.name.as_str());
        game.set_game(name.unwrap_or_default().into());
        game.set_health(text::health(&status, live.playing, live.health).into());
        game.set_problem(text::game_problems(&status, &prefs.watch).into());
        let profile = |exe: &str| prefs.watch.profiles.iter().any(|p| p.exe == exe);
        let last = live.game.as_ref().is_some_and(|g| g.exe == valorant::EXE);
        game.set_valorant(last || profile(valorant::EXE));
        game.set_has_profile(live.game.is_some_and(|g| {
            let profiles = &prefs.watch.profiles;
            profiles
                .iter()
                .any(|p| p.exe == g.exe && p.health.is_some())
        }));
    });
}

fn fill_game(app: &App, ui: &Ui, snap: &Snapshot) {
    let game = ui.window.global::<Game>();
    fill_game_state(app, ui, snap);
    let prefs = app.game_prefs.borrow();
    let draft = app.draft.borrow();
    game.set_on(prefs.watch.enabled);
    game.set_ambient_always(prefs.watch.ambient_always);
    game.set_can_react(usable(snap));
    let rows = text::REACTIONS.map(|(reaction, name, detail)| {
        let config = prefs.react.get(reaction);
        let own = Rgb::from(config.color);
        let hsv = own.to_hsv();
        ReactionRow {
            name: name.into(),
            detail: detail.into(),
            on: config.enabled,
            colored: reaction != lantern_game::Reaction::Ambient,
            color: color(own),
            code: own.hex().into(),
            hue: hsv.h as f32,
            saturation: hsv.s as f32,
            intensity: (config.intensity * 100.0).round(),
        }
    });
    sync(&ui.models.reactions, rows.into());
    game.set_threshold((prefs.react.low_health_below * 100.0).round());
    game.set_softness((prefs.react.softness * 100.0).round());
    let look = prefs.react.valorant.look;
    let place = LOOKS.iter().position(|l| *l == look);
    game.set_look(place.map_or(-1, |i| i as i32));
    game.set_look_note(text::valorant(look, prefs.react.ambient.enabled).into());
    let agent = valorant::agent_index(&prefs.react.valorant.agent);
    game.set_agent(agent as i32);
    let colors = AGENTS[agent].colors.map(|c| color(c.into()));
    sync(&ui.models.agent_colors, colors.into());
    let excluded = prefs.watch.excluded.iter().map(Into::into).collect();
    sync(&ui.models.excluded, excluded);

    game.set_cs2_on(prefs.watch.cs2.enabled);
    game.set_cs2_state(match (&*draft.cs2_note, prefs.watch.cs2.enabled) {
        ("", true) => {
            "Bağlantı kurulu. CS2 açıkken can, bomba ve raunt bilgisi oyunun kendisinden gelir."
                .into()
        }
        ("", false) => "Bağlantı kurulu değil.".into(),
        (note, _) => note.into(),
    });

    game.set_calibrating(draft.calibration.is_some());
    let Some(c) = &draft.calibration else {
        game.set_frame(Image::default());
        game.set_has_frame(false);
        return;
    };
    let hint = c.game.as_ref().and_then(|g| {
        let known = KNOWN_GAMES.iter().find(|k| k.exes.contains(&&*g.exe))?;
        Some(format!("{}: {}", known.name, known.hint))
    });
    let steps = "Oyunda canın doluyken Alt+Tab ile buraya dön ve görüntü al.";
    game.set_hint(match (hint, &c.game) {
        (Some(hint), _) => format!("{steps}\n{hint}").into(),
        (None, Some(g)) => format!("{steps}\nGörüntü {} için kullanılacak.", g.name).into(),
        (None, None) => steps.into(),
    });
    game.set_grabbing(c.grabbing);
    game.set_calibration_error(c.error.as_str().into());
    game.set_kind(c.number.into());
    game.set_direction(c.direction as i32);
    game.set_max_health(c.max.as_str().into());
    game.set_reading(c.reading.as_str().into());
    game.set_can_save(c.result.is_some() && c.game.is_some());
}

/// Set apart from [`fill`], because the picture is large and changes only when one is taken.
pub fn fill_frame(app: &App) {
    app.with_ui(|ui| {
        let game = ui.window.global::<Game>();
        let draft = app.draft.borrow();
        let image = draft.calibration.as_ref().and_then(|c| c.image.as_ref());
        game.set_has_frame(image.is_some());
        if let Some(image) = image {
            let pixels = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                &image.rgba,
                image.width,
                image.height,
            );
            game.set_frame(Image::from_rgba8(pixels));
        }
    });
}

fn fill_plan(app: &App, ui: &Ui, snap: &Snapshot) {
    let plan = ui.window.global::<Plan>();
    let settings = app.light.settings();
    let rows = settings.schedules.iter().map(|s| PlanRow {
        id: s.id.as_str().into(),
        time: format!("{:02}:{:02}", s.hour, s.minute).into(),
        days: text::days(s.weekday_mask).into(),
        action: text::schedule_action(s).into(),
        place: if s.on_controller { "Kumandada" } else { "" }.into(),
        on: s.enabled,
    });
    let mut rows: Vec<PlanRow> = rows.collect();
    rows.sort_by(|a, b| a.time.cmp(&b.time));
    sync(&ui.models.plans, rows);
    plan.set_last_run(
        match &snap.last_schedule {
            Some(run) => match run.outcome {
                Some(lantern_core::engine::ApplyOutcome::Sent) => {
                    format!("Son çalışan: {}.", run.name)
                }
                Some(_) => format!("{} zamanı geldi ama ışık bağlı değildi.", run.name),
                None => format!(
                    "{} atlandı, o saatte bilgisayar kapalı veya uykudaydı.",
                    run.name
                ),
            },
            None => String::new(),
        }
        .into(),
    );
    let draft = app.draft.borrow();
    plan.set_editing(draft.plan.is_some());
    let Some(p) = &draft.plan else { return };
    plan.set_is_new(p.is_new);
    plan.set_time(p.time.as_str().into());
    let days = (0..7).map(|i| p.schedule.weekday_mask >> i & 1 == 1);
    sync(&ui.models.plan_days, days.collect());
    plan.set_action(p.action);
    let names = settings.scenes.iter().map(|s| s.name.as_str().into());
    sync(&ui.models.plan_scenes, names.collect());
    plan.set_scene(p.scene.map_or(-1, |i| i as i32));
    plan.set_can_store(p.can_store());
    plan.set_on_controller(p.schedule.on_controller && p.can_store());
    plan.set_error(p.error.as_str().into());
}

fn fill_device(app: &App, ui: &Ui, snap: &Snapshot) {
    let device = ui.window.global::<Device>();
    let radio = match &snap.scan_error {
        Some(e) => text::link_error(e),
        None if !snap.scanning && snap.found.is_empty() => text::radio(snap.radio).into(),
        None => format!("{} ışık bulundu.", snap.found.len()),
    };
    device.set_radio(radio.into());
    device.set_scanning(snap.scanning);
    let known = |a: &Address| snap.devices.iter().any(|d| d.address == *a);
    let found = snap.found.iter().filter(|f| !known(&f.address));
    let found = found.map(|f| FoundRow {
        address: f.address.to_string().into(),
        name: f.name.as_str().into(),
        signal: match f.rssi {
            -60.. => "Sinyal güçlü",
            -80..-60 => "Sinyal orta",
            _ => "Sinyal zayıf, ışığı yaklaştır",
        }
        .into(),
        supported: f.support == NameMatch::Supported,
    });
    sync(&ui.models.found, found.collect());
    let settings = app.light.settings();
    let tuned = |address: Address| {
        let mut devices = settings.devices.iter();
        devices.any(|d| d.address == address && d.strip != StripProfile::default())
    };
    let rows = snap.devices.iter().map(|d| DeviceRow {
        address: d.address.to_string().into(),
        name: d.name.as_str().into(),
        alias: d.alias.as_deref().unwrap_or_default().into(),
        state: text::device_state(d).into(),
        wanted: matches!(
            d.state,
            LinkState::Ready | LinkState::Connecting | LinkState::Reconnecting
        ),
        shown_name: text::device_name(d).into(),
        ready: d.state == LinkState::Ready,
        tuned: tuned(d.address),
        connecting: first_try(d.state),
    });
    sync(&ui.models.known, rows.collect());

    let draft = app.draft.borrow();
    let order = settings.ui["wireOrder"].as_i64();
    device.set_wire_order(order.and_then(|i| i32::try_from(i).ok()).unwrap_or(-1));
    device.set_wire_test(draft.wire_test.map_or(-1, |i| i as i32));
    device.set_can_test(usable(snap) && draft.tuning.is_none());
    device.set_tune_step(draft.tuning.as_ref().map_or(-1, |t| t.at as i32));
    if let Some(t) = &draft.tuning {
        device.set_tune_level(t.level.into());
        device.set_tune_dim(t.dim);
        let [red, green, blue] = t.profile.gain.map(|g| (f32::from(g) / 2.55).round());
        device.set_tune_red(red);
        device.set_tune_green(green);
        device.set_tune_blue(blue);
    }
    device.set_power_on_start(draft.power_on_start);
    device.set_diagnostics(diagnostics(app, snap).into());
}

/// For a bug report: no addresses, file paths, window titles or the CS2 key.
fn diagnostics(app: &App, snap: &Snapshot) -> String {
    let mut out = format!(
        "Nyx {}\nBluetooth: {:?}",
        env!("CARGO_PKG_VERSION"),
        snap.radio
    );
    for d in &snap.devices {
        out += &format!("\nIşık: {} {:?}", d.name, d.state);
        for detail in [&d.firmware, &d.error].into_iter().flatten() {
            out += &format!(", {detail}");
        }
    }
    let power = match snap.light.power {
        Some(true) => "açık",
        Some(false) => "kapalı",
        None => "bilinmiyor",
    };
    let look = text::look(snap.light.look.as_ref());
    out += &format!("\nGüç: {power}, {look}");
    out += &if app.audio_prefs.borrow().on {
        format!("\nMüzik: açık, {:?}", app.levels().status)
    } else {
        "\nMüzik: kapalı".into()
    };
    app.with_game(|g| {
        let status = g.status();
        out += &format!(
            "\nOyun: {}, ekran {:?}, oyun dışı ekran {:?}, can {:?} {:?}, CS2 {}",
            if app.game_prefs.borrow().watch.enabled {
                "açık"
            } else {
                "kapalı"
            },
            status.capture,
            status.desktop,
            status.health_source,
            status.health_points,
            if status.cs2_listening {
                "dinleniyor"
            } else {
                "dinlenmiyor"
            },
        );
        let errors = [&status.cs2_error, &status.ocr_error, &status.region_error];
        for e in errors.into_iter().flatten() {
            out += &format!(", {e}");
        }
    });
    out
}

// --- What the user does -----------------------------------------------------------------

/// A list index from the window; negative means none.
fn index(i: i32) -> Option<usize> {
    usize::try_from(i).ok()
}

fn set_at(palette: &mut [Rgb], i: i32, code: &str) -> Option<()> {
    *palette.get_mut(index(i)?)? = Rgb::parse_hex(code)?;
    Some(())
}

fn remove_at(palette: &mut Vec<Rgb>, i: i32) -> Option<()> {
    let i = index(i).filter(|i| *i < palette.len() && palette.len() > 1)?;
    palette.remove(i);
    Some(())
}

fn add_last(palette: &mut Vec<Rgb>) -> Option<()> {
    if palette.len() < PALETTE_MAX {
        palette.push(palette.last().copied().unwrap_or(rgb(255, 255, 255)));
    }
    Some(())
}

fn with_address(text: &str, f: impl FnOnce(&App, Address)) {
    if let Ok(address) = Address::try_from(text.to_string()) {
        with(|app| f(app, address));
    }
}

pub fn bind(window: &AppWindow) {
    let light = window.global::<Light>();
    let styles = text::STYLES.iter().map(|&(style, _)| {
        let colors: Vec<Color> = default_palette(style).into_iter().map(color).collect();
        ModelRc::from(colors.as_slice())
    });
    let styles: Vec<ModelRc<Color>> = styles.collect();
    light.set_style_colors(ModelRc::from(styles.as_slice()));
    bind_shell(window);
    bind_light(window);
    bind_music(window);
    bind_game(window);
    bind_plan(window);
    bind_device(window);
}

/// Connects a callback to a closure that gets the app first.
macro_rules! on {
    ($global:ident.$name:ident, |$app:ident $(, $arg:ident)*| $body:expr) => {
        $global.$name(move |$($arg),*| {
            with(|$app: &App| $body);
        })
    };
}

fn bind_shell(window: &AppWindow) {
    let shell = window.global::<Shell>();
    on!(shell.on_connect, |app| app.connect_any());
    on!(shell.on_set_power, |app, on| app
        .apply(vec![LightAction::Power { on }]));
    on!(shell.on_set_brightness, |app, v| {
        let percent = v as u8;
        app.apply(vec![LightAction::Brightness { percent }]);
    });
    on!(shell.on_dismiss_notice, |app| app.say(""));
    on!(shell.on_page_changed, |app| {
        // Nothing on the other pages explains or ends the tests.
        app.end_tuning();
        if app.draft.borrow().wire_test.is_some() {
            app.test_wire(None);
        } else {
            app.refresh();
        }
    });
}

fn bind_light(window: &AppWindow) {
    let light = window.global::<Light>();
    let names = HARDWARE_EFFECTS.iter().map(|e| e.name.into());
    light.set_effects(Rc::new(VecModel::from_iter(names)).into());
    on!(light.on_pick, |app, h, s| {
        let (h, s) = (f64::from(h), f64::from(s));
        app.draft.borrow_mut().hue = (h, s);
        app.set_color(Hsv { h, s, v: 1.0 }.to_rgb());
    });
    on!(light.on_set_hex, |app, code| app.set_hex(&code));
    on!(light.on_set_channel, |app, i, v| app.set_channel(i, &v));
    on!(light.on_set_kelvin, |app, v| {
        let kelvin = v as u16;
        app.draft.borrow_mut().kelvin = kelvin;
        app.apply(vec![LightAction::White { kelvin }]);
    });
    on!(light.on_apply_scene, |app, id| {
        let scenes = app.light.settings().scenes;
        if let Some(scene) = scenes.into_iter().find(|s| s.id == *id) {
            app.apply(scene.actions);
        }
    });
    on!(light.on_save_scene, |app, name| app.save_scene(&name));
    on!(light.on_rename_scene, |app, id, name| {
        app.report(app.light.update_settings(|s| {
            if let Some(scene) = s.scenes.iter_mut().find(|s| s.id == *id) {
                scene.name = name.trim().into();
            }
        }));
    });
    on!(light.on_delete_scene, |app, id| {
        app.report(
            app.light
                .update_settings(|s| s.scenes.retain(|s| s.id != *id)),
        );
    });
    on!(light.on_export_scenes, |app| app.export_scenes());
    on!(light.on_import_scenes, |app| app.import_scenes());
    on!(light.on_start_effect, |app, i| {
        let Some(effect) = index(i).and_then(|i| HARDWARE_EFFECTS.get(i)) else {
            return;
        };
        let speed = app.draft.borrow().speed;
        app.apply(vec![LightAction::Effect { effect, speed }]);
    });
    on!(light.on_set_speed, |app, v| {
        let speed = v as u8;
        app.draft.borrow_mut().speed = speed;
        match app.light.snapshot().light.look {
            Some(LightAction::Effect { effect, .. }) => {
                app.apply(vec![LightAction::Effect { effect, speed }]);
            }
            _ => app.refresh(),
        }
    });
    on!(light.on_set_style, |app, i| {
        if let Some(i) = index(i) {
            app.set_style(i);
        }
    });
    on!(light.on_set_period, |app, v| {
        app.draft.borrow_mut().period = v as u16;
        app.refresh();
    });
    on!(light.on_palette_set, |app, i, code| app
        .edit_palette(|p| set_at(p, i, &code)));
    on!(light.on_palette_remove, |app, i| app
        .edit_palette(|p| remove_at(p, i)));
    on!(light.on_palette_add, |app| app.edit_palette(add_last));
    on!(light.on_start_animation, |app| app.start_animation());
}

fn bind_music(window: &AppWindow) {
    let music = window.global::<Music>();
    let moods: Vec<SharedString> = MOODS.iter().map(|(name, _)| (*name).into()).collect();
    music.set_moods(ModelRc::from(moods.as_slice()));
    on!(music.on_set_on, |app, on| app.change_audio(|p| p.on = on));
    on!(music.on_set_source, |app, i| app.change_audio(|p| {
        p.config.source = if i == 1 {
            Source::Microphone
        } else {
            Source::System
        };
    }));
    on!(music.on_set_reaction, |app, i| {
        if let Some(reaction) = index(i).and_then(|i| MUSIC_REACTIONS.get(i)) {
            app.change_audio(|p| p.config.reaction = *reaction);
        }
    });
    on!(music.on_set_sensitivity, |app, v| app
        .change_audio(|p| p.config.sensitivity = v / 100.0));
    on!(music.on_set_smoothing, |app, v| app
        .change_audio(|p| p.config.smoothing = v / 100.0));
    on!(music.on_set_use_light_color, |app, on| app
        .change_audio(|p| p.use_light_color = on));
    on!(music.on_set_mood, |app, i| {
        if let Some((_, palette)) = index(i).and_then(|i| MOODS.get(i)) {
            app.change_audio(|p| {
                p.config.palette = palette.to_vec();
                // A chosen mood is shown as it is.
                p.use_light_color = false;
            });
        }
    });
    on!(music.on_palette_set, |app, i, code| app
        .edit_audio_palette(|p| set_at(p, i, &code)));
    on!(music.on_palette_remove, |app, i| app
        .edit_audio_palette(|p| remove_at(p, i)));
    on!(music.on_palette_add, |app| app.edit_audio_palette(add_last));
    on!(music.on_tap, |app| app.tap());
    on!(music.on_clear_taps, |app| app.clear_taps());
    on!(music.on_set_mic, |app, on| {
        app.draft.borrow_mut().mic = Some(on);
        app.send(Frame::mic_enabled(on));
    });
    on!(music.on_set_mic_sensitivity, |app, v| {
        let level = v as u8;
        app.draft.borrow_mut().mic_level = level;
        app.send(Frame::mic_sensitivity(level));
    });
    on!(music.on_set_mic_mode, |app, i| {
        if let Some(i) = index(i) {
            app.set_mic_mode(i);
        }
    });
}

fn bind_game(window: &AppWindow) {
    let game = window.global::<Game>();
    let agents: Vec<SharedString> = AGENTS.iter().map(|a| a.name.into()).collect();
    game.set_agents(Rc::new(VecModel::from(agents)).into());
    on!(game.on_set_look, |app, i| {
        if let Some(look) = LOOKS.get(i as usize) {
            app.change_game(|p| p.react.valorant.look = *look);
        }
    });
    on!(game.on_set_agent, |app, i| {
        if let Some(agent) = AGENTS.get(i as usize) {
            app.change_game(|p| p.react.valorant.agent = agent.name.into());
        }
    });
    on!(game.on_set_on, |app, on| app
        .change_game(|p| p.watch.enabled = on));
    on!(game.on_exclude, |app| app.exclude_game());
    on!(game.on_include, |app, exe| app
        .change_game(|p| p.watch.excluded.retain(|e| *e != *exe)));
    on!(game.on_set_reaction_on, |app, i, on| app
        .change_reaction(i, |r| r.enabled = on));
    on!(game.on_set_reaction_code, |app, i, code| {
        match Rgb::parse_hex(&code) {
            Some(c) => app.change_reaction(i, |r| r.color = c.into()),
            None => app.say("Renk kodu geçersiz. #FF8800 gibi altı haneli bir kod yaz."),
        }
    });
    on!(game.on_set_reaction_hue, |app, i, h, s| {
        // Dark reaction colours such as the low-health red keep their depth.
        app.change_reaction(i, |r| {
            let v = Rgb::from(r.color).to_hsv().v.max(0.1);
            r.color = Hsv {
                h: h.into(),
                s: s.into(),
                v,
            }
            .to_rgb()
            .into();
        });
    });
    on!(game.on_set_reaction_intensity, |app, i, v| app
        .change_reaction(i, |r| r.intensity = v / 100.0));
    on!(game.on_try_reaction, |app, i| app.try_reaction(i));
    on!(game.on_set_threshold, |app, v| app
        .change_game(|p| p.react.low_health_below = v / 100.0));
    on!(game.on_set_softness, |app, v| app
        .change_game(|p| p.react.softness = v / 100.0));
    on!(game.on_set_ambient_always, |app, on| app
        .change_game(|p| p.watch.ambient_always = on));
    on!(game.on_start_calibration, |app| app.start_calibration());
    on!(game.on_stop_calibration, |app| {
        app.draft.borrow_mut().calibration = None;
        app.refresh();
    });
    on!(game.on_grab, |app| app.grab());
    on!(game.on_region, |app, x, y, w, h| app.change_calibration(
        |c| {
            // Rounding in the window may put an edge just outside.
            let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
            let region = Region {
                x,
                y,
                w: w.min(1.0 - x),
                h: h.min(1.0 - y),
            };
            c.region = Some(region).filter(Region::is_valid);
        }
    ));
    on!(game.on_set_kind, |app, i| app
        .change_calibration(|c| c.number = i == 1));
    on!(game.on_set_direction, |app, i| {
        if let Some(i) = index(i) {
            app.change_calibration(|c| c.direction = i);
        }
    });
    on!(game.on_set_max_health, |app, v| app
        .change_calibration(|c| c.max = v.into()));
    on!(game.on_save_calibration, |app| app.save_calibration());
    on!(game.on_forget_calibration, |app| app.forget_calibration());
    on!(game.on_connect_cs2, |app| app.connect_cs2());
    on!(game.on_disconnect_cs2, |app| {
        app.draft.borrow_mut().cs2_note.clear();
        app.change_game(|p| p.watch.cs2.enabled = false);
    });
}

fn bind_plan(window: &AppWindow) {
    let plan = window.global::<Plan>();
    on!(plan.on_set_on, |app, id, on| app.set_plan_on(&id, on));
    on!(plan.on_add, |app| app.edit_plan(None));
    on!(plan.on_edit, |app, id| app.edit_plan(Some(&id)));
    on!(plan.on_remove, |app, id| app
        .report(app.light.remove_schedule(&id)));
    on!(plan.on_set_day, |app, i, on| app.change_plan(|p| {
        let bit = 1u8.checked_shl(i as u32).unwrap_or(0) & 0x7F;
        if on {
            p.schedule.weekday_mask |= bit;
        } else {
            p.schedule.weekday_mask &= !bit;
        }
    }));
    on!(plan.on_set_action, |app, i| app
        .change_plan(|p| p.action = i));
    on!(plan.on_set_scene, |app, i| app
        .change_plan(|p| p.scene = index(i)));
    on!(plan.on_set_on_controller, |app, on| app
        .change_plan(|p| p.schedule.on_controller = on));
    on!(plan.on_save, |app, time| app.save_plan(&time));
    on!(plan.on_cancel, |app| {
        app.draft.borrow_mut().plan = None;
        app.refresh();
    });
}

/// The problems of the settings file with where its original lies, then the other start notes.
fn problem_lines(problems: &[String], notes: &[String]) -> Vec<SharedString> {
    let mut lines: Vec<SharedString> = problems.iter().map(Into::into).collect();
    if !lines.is_empty() {
        lines.push(
            "Özgün dosya aynı klasörde settings.json.bak adıyla duruyor. Eksikleri buradan yeniden ekleyebilirsin."
                .into(),
        );
    }
    lines.extend(notes.iter().map(Into::into));
    lines
}

fn bind_device(window: &AppWindow) {
    let device = window.global::<Device>();
    device.set_version(env!("CARGO_PKG_VERSION").into());
    with(|app| {
        device
            .set_problems(Rc::new(VecModel::from(problem_lines(&app.problems, &app.notes))).into());
    });
    on!(device.on_scan, |app| app.report(app.light.start_scan()));
    device.on_connect(|a| with_address(&a, |app, a| app.report(app.light.connect(a))));
    device.on_disconnect(|a| with_address(&a, |app, a| app.report(app.light.disconnect(a))));
    device.on_rename(|a, name| {
        with_address(&a, |app, a| app.report(app.light.rename(a, &name)));
    });
    device.on_forget(|a| with_address(&a, |app, a| app.report(app.light.forget(a))));
    on!(device.on_set_wire_order, |app, i| {
        if let Some(i) = index(i) {
            app.set_wire_order(i);
        }
    });
    device.on_tune(|a| with_address(&a, App::start_tuning));
    device.on_tune_reset(|a| with_address(&a, App::reset_strip));
    on!(device.on_tune_answer, |app, yes| app.answer_tuning(yes));
    on!(device.on_tune_cancel, |app| {
        app.end_tuning();
        app.refresh();
    });
    on!(device.on_set_tune_level, |app, v| app
        .change_tuning(|t| t.set_level(v)));
    on!(device.on_set_tune_dim, |app, i| app
        .change_tuning(|t| t.dim = i == 1));
    on!(device.on_set_tune_gain, |app, i, v| {
        if let Some(i) = index(i) {
            app.change_tuning(|t| t.set_gain(i, v));
        }
    });
    on!(device.on_test_wire, |app, i| app.test_wire(index(i)));
    on!(device.on_set_power_on_start, |app, on| app
        .set_power_on_start(on));
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use lantern_core::{engine::DeviceStatus, protocol::effect_by_id, store::LightState};

    #[test]
    fn only_settings_problems_point_at_the_backup() {
        let note = vec!["Lantern'in oda fotoğrafı kopyalanamadı.".to_string()];
        let lines = problem_lines(&[], &note);
        assert_eq!(lines, [SharedString::from(note[0].as_str())]);
        let lines = problem_lines(&["bozuk".into()], &note);
        assert_eq!(lines.len(), 3);
        assert!(lines[1].contains("settings.json.bak"));
        assert_eq!(lines[2], note[0].as_str());
        assert!(problem_lines(&[], &[]).is_empty());
    }

    #[test]
    fn the_strip_shows_what_the_light_does() {
        let mut snap = Snapshot::default();
        assert_eq!(strip(&snap, None, None, None).0, StripState::Broken);
        snap.devices = vec![DeviceStatus {
            address: Address(1),
            name: "ELK-BLEDOM".into(),
            alias: None,
            auto_connect: true,
            state: LinkState::Connecting,
            error: None,
            firmware: None,
        }];
        assert_eq!(strip(&snap, None, None, None).0, StripState::Connecting);
        snap.devices[0].state = LinkState::Ready;
        assert_eq!(strip(&snap, None, None, None).0, StripState::Unknown);
        let effect = effect_by_id("cross_red_blue").unwrap();
        snap.light = LightState {
            power: Some(true),
            brightness: Some(100),
            look: Some(LightAction::Effect { effect, speed: 5 }),
        };
        let (state, colors) = strip(&snap, None, None, None);
        assert_eq!((state, colors.len()), (StripState::Lit, 2));
        // An overlay covers the whole strip.
        let (_, colors) = strip(&snap, Some([90, 80, 70]), Some([1, 1, 1]), None);
        let [r, g, b] = room::glow([90, 80, 70], 100);
        assert_eq!(colors, [Color::from_rgb_u8(r, g, b)]);
        // The brightness the strip has now wins over the stored one.
        let (_, dim) = strip(&snap, Some([90, 80, 70]), None, Some(20));
        assert!(dim[0].red() < colors[0].red());
        snap.light.power = Some(false);
        assert_eq!(strip(&snap, None, None, None).0, StripState::Off);
        assert!(
            HARDWARE_EFFECTS
                .iter()
                .all(|e| !effect_colors(e).is_empty())
        );
    }

    #[test]
    fn the_preview_names_the_colour_and_the_state() {
        let said = |state, shown| preview(state, shown, false);
        assert_eq!(
            said(StripState::Lit, Some([255, 120, 20])),
            "Işık önizlemesi: #FF7814, açık"
        );
        assert_eq!(
            said(StripState::Lit, None),
            "Işık önizlemesi: kumanda efekti, açık"
        );
        assert_eq!(
            said(StripState::Off, Some([1, 2, 3])),
            "Işık önizlemesi: kapalı"
        );
        assert_eq!(
            said(StripState::Connecting, None),
            "Işık önizlemesi: bağlanıyor"
        );
        assert_eq!(
            said(StripState::Broken, None),
            "Işık önizlemesi: bağlı değil"
        );
        assert_eq!(
            said(StripState::Unknown, None),
            "Işık önizlemesi: renk bilinmiyor"
        );
        assert_eq!(
            preview(StripState::Lit, Some([1, 2, 3]), true),
            "Işık önizlemesi: değişen renk, açık"
        );
    }

    #[test]
    fn only_a_first_try_counts_as_connecting() {
        assert!(first_try(LinkState::Connecting));
        for state in [
            LinkState::Reconnecting,
            LinkState::Ready,
            LinkState::Idle,
            LinkState::Unsupported,
        ] {
            assert!(!first_try(state), "{state:?}");
        }
    }

    #[test]
    fn lists_change_in_place() {
        let model = VecModel::from(vec![1, 2, 3]);
        for rows in [vec![1, 5], vec![1, 5, 6, 7], vec![]] {
            sync(&model, rows.clone());
            assert_eq!(model.iter().collect::<Vec<_>>(), rows);
        }
    }

    #[test]
    fn palettes_keep_one_to_eight_colours() {
        let mut palette = vec![rgb(1, 1, 1)];
        assert!(remove_at(&mut palette, 0).is_none());
        for _ in 0..20 {
            add_last(&mut palette);
        }
        assert_eq!(palette.len(), PALETTE_MAX);
        assert!(set_at(&mut palette, 2, "#zz").is_none());
        assert!(set_at(&mut palette, -1, "#fff").is_none());
        assert!(set_at(&mut palette, 2, "#fff").is_some());
        assert_eq!(palette[2], rgb(255, 255, 255));
    }
}
