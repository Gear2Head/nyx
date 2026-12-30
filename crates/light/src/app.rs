//! Owns everything that keeps running while the window is closed, and the state the window edits.

use std::{
    cell::{Cell, RefCell},
    io::Read,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use lantern_audio::{AudioConfig, AudioReactor, Levels};
use lantern_core::{
    action::{GradientStyle, LightAction, Scene},
    ble::Address,
    color::{Rgb, rgb},
    engine::{DeviceStatus, Engine, EngineError, Handle, LinkState, OverlaySource, Snapshot},
    protocol::{Frame, MicEq},
    schedule::Schedule,
    store::{self, Store},
    strip::StripProfile,
};
use lantern_game::{
    BarCalibration, BarDirection, BarProblem, GameInfo, HealthRegion, Image, KNOWN_GAMES,
    NumberReading, Profile, Reaction, Region, RegionKind, calibrate_bar,
    config::MAX_PROFILES,
    cs2, read_number,
    valorant::{self, Look},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use slint::{ComponentHandle, Timer, TimerMode};

use crate::{
    game::{Game, GamePrefs, install_cs2},
    room::{self, Mirror},
    scenefile, text,
    tune::Tuning,
    ui::{AppWindow, Hub, Room, Shell},
    view::{self, Models},
    win,
};

pub const MUSIC_PAGE: i32 = 1;
pub const GAME_PAGE: i32 = 2;
pub const DEVICE_PAGE: i32 = 4;
/// The light among the pages of the hub.
pub const HUB_LIGHT_PAGE: i32 = 1;
pub const ROOM_PAGE: i32 = 5;

/// Pin numbers in the order of the choices on the device page.
const WIRE_ORDERS: [[u8; 3]; 6] = [
    [1, 2, 3],
    [1, 3, 2],
    [2, 1, 3],
    [2, 3, 1],
    [3, 1, 2],
    [3, 2, 1],
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioPrefs {
    pub on: bool,
    /// Puts the colour of the base look in front of the palette.
    pub use_light_color: bool,
    pub config: AudioConfig,
}

impl Default for AudioPrefs {
    fn default() -> Self {
        Self {
            on: false,
            use_light_color: true,
            config: AudioConfig::default(),
        }
    }
}

impl AudioPrefs {
    fn effective(&self, look: Option<&LightAction>) -> AudioConfig {
        let mut config = self.config.clone();
        if let Some(look) = look.filter(|_| self.use_light_color) {
            let scene = Scene {
                id: String::new(),
                name: String::new(),
                actions: vec![look.clone()],
            };
            let mut palette: Vec<[u8; 3]> = scene.palette().into_iter().map(Into::into).collect();
            palette.append(&mut config.palette);
            config.palette = palette;
        }
        config
    }
}

/// A schedule that is being written or changed.
pub struct PlanDraft {
    pub schedule: Schedule,
    pub is_new: bool,
    /// 0 on, 1 off, 2 scene
    pub action: i32,
    pub scene: Option<usize>,
    pub time: String,
    pub error: String,
}

impl PlanDraft {
    pub fn can_store(&self) -> bool {
        self.action != 2 && self.schedule.weekday_mask != 0
    }
}

pub struct Calibration {
    pub game: Option<GameInfo>,
    pub image: Option<Image>,
    pub region: Option<Region>,
    pub number: bool,
    pub direction: usize,
    pub max: String,
    pub grabbing: bool,
    pub reading: String,
    pub error: String,
    pub result: Option<RegionKind>,
    /// Where a learned bar lies inside `region`; saved in its place.
    pub bar: Option<Region>,
    /// Text recognition runs on a thread, so an answer may belong to an older question.
    question: u32,
}

pub const DIRECTIONS: [BarDirection; 4] = [
    BarDirection::LeftToRight,
    BarDirection::RightToLeft,
    BarDirection::BottomToTop,
    BarDirection::TopToBottom,
];

/// What the window edits before it becomes a command or a setting.
pub struct Draft {
    pub notice: String,
    pub hue: (f64, f64),
    pub kelvin: u16,
    pub style: usize,
    pub period: u16,
    pub palette: Vec<Rgb>,
    pub speed: u8,
    pub mic: Option<bool>,
    pub mic_level: u8,
    pub mic_mode: Option<usize>,
    pub plan: Option<PlanDraft>,
    pub calibration: Option<Calibration>,
    pub cs2_note: String,
    pub wire_test: Option<usize>,
    pub tuning: Option<Tuning>,
    pub power_on_start: bool,
    pub tapped: bool,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            notice: String::new(),
            hue: (0.0, 0.0),
            kelvin: 4000,
            style: 0,
            period: 16,
            palette: default_palette(GradientStyle::Loop),
            speed: 50,
            mic: None,
            mic_level: 50,
            mic_mode: None,
            plan: None,
            calibration: None,
            cs2_note: String::new(),
            wire_test: None,
            tuning: None,
            power_on_start: true,
            tapped: false,
        }
    }
}

pub fn default_palette(style: GradientStyle) -> Vec<Rgb> {
    match style {
        GradientStyle::Loop => vec![rgb(255, 0, 128), rgb(255, 213, 0), rgb(0, 225, 255)],
        GradientStyle::Breathe => vec![rgb(255, 157, 92), rgb(201, 106, 61)],
        GradientStyle::Candle => vec![rgb(255, 122, 31), rgb(255, 179, 71)],
        GradientStyle::Fire => vec![rgb(255, 45, 10), rgb(255, 140, 25), rgb(255, 210, 40)],
        GradientStyle::Ocean => vec![rgb(10, 50, 190), rgb(0, 200, 220), rgb(120, 240, 255)],
        GradientStyle::Storm => vec![rgb(25, 20, 50), rgb(50, 40, 100)],
        GradientStyle::Zen => vec![rgb(255, 160, 40), rgb(30, 220, 180), rgb(40, 140, 255)],
        GradientStyle::Rainbow => vec![rgb(255, 0, 0), rgb(0, 255, 0), rgb(0, 0, 255)],
        GradientStyle::Pulse => vec![rgb(255, 0, 80), rgb(120, 0, 255)],
        GradientStyle::Strobe => vec![rgb(255, 255, 255)],
        GradientStyle::Aurora => vec![rgb(40, 255, 140), rgb(0, 190, 200), rgb(140, 60, 255)],
        GradientStyle::Plasma => vec![rgb(255, 0, 160), rgb(80, 0, 255), rgb(0, 200, 255)],
        GradientStyle::Twinkle => vec![rgb(255, 170, 80), rgb(255, 240, 200)],
    }
}

pub struct Ui {
    pub window: AppWindow,
    pub models: Models,
}

pub struct App {
    engine: RefCell<Option<Engine>>,
    pub light: Handle,
    pub game: RefCell<Option<Game>>,
    pub game_prefs: RefCell<GamePrefs>,
    audio: RefCell<Option<(AudioReactor, AudioConfig)>>,
    pub audio_prefs: RefCell<AudioPrefs>,
    pub draft: RefCell<Draft>,
    ui: RefCell<Option<Ui>>,
    /// Whether the hub shows the light pages of `ui` now.
    shown: Cell<bool>,
    /// Whether the hub's look shows parts of every light page at once.
    whole: Cell<bool>,
    timer: Timer,
    interval: Cell<Option<Duration>>,
    look: RefCell<Option<LightAction>>,
    /// The user's photo of the desk, next to the settings file.
    photo: PathBuf,
    mirror: RefCell<Option<Mirror>>,
    /// Found while reading the settings file at the start.
    pub problems: Vec<String>,
    /// What the start had to say besides the settings file, such as a file it could not copy.
    pub notes: Vec<String>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
    static REFRESHED: Cell<Option<fn()>> = const { Cell::new(None) };
}

/// Calls `f` on the main thread after every refresh, such as when a game starts or ends.
pub fn on_refresh(f: fn()) {
    REFRESHED.set(Some(f));
}

/// Runs `f` with the app, on the main thread and only while there is one.
pub fn with<R>(f: impl FnOnce(&App) -> R) -> Option<R> {
    let app = APP.with_borrow(Clone::clone);
    app.map(|app| f(&app))
}

/// Asks the main thread to look at the new state. Many calls become one refresh.
pub fn notify() {
    static PENDING: AtomicBool = AtomicBool::new(false);
    if PENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let posted = slint::invoke_from_event_loop(|| {
        PENDING.store(false, Ordering::Release);
        with(App::refresh);
    });
    if posted.is_err() {
        PENDING.store(false, Ordering::Release);
    }
}

pub fn usable(snap: &Snapshot) -> bool {
    snap.light.power != Some(false) && snap.devices.iter().any(|d| d.state == LinkState::Ready)
}

fn prefs<T: DeserializeOwned + Default>(
    value: Value,
    label: &str,
    problems: &mut Vec<String>,
) -> T {
    if value.is_null() {
        return T::default();
    }
    serde_json::from_value(value).unwrap_or_else(|e| {
        problems.push(text::store_problem(&format!("{label}: {e}")));
        T::default()
    })
}

fn start_engine(store: Store) -> std::io::Result<Engine> {
    #[cfg(any(test, feature = "fake-light"))]
    return crate::fake::start(store, notify);
    #[cfg(not(any(test, feature = "fake-light")))]
    Engine::start(store, notify)
}

/// How often the window is refreshed: often while something moves, once a second for what has
/// no event of its own (a minimized window coming back, the mirror, the game watcher), else
/// never.
fn pace(lively: bool, watching: bool, minimized: bool, smooth: bool) -> Option<Duration> {
    if lively && !minimized {
        Some(Duration::from_millis(if smooth { 50 } else { 1000 }))
    } else {
        (lively || watching).then_some(Duration::from_secs(1))
    }
}

impl App {
    /// Starts the background parts with the settings file at `settings`; the room photo lies
    /// next to it. `legacy` lets a missing file be filled from the old Flutter app. `notes` are
    /// shown with the problems of the settings file.
    pub fn start(settings: &Path, legacy: bool, notes: Vec<String>) -> Result<(), String> {
        #[cfg(any(test, feature = "fake-light"))]
        crate::fake::refuse_real(settings)?;
        let unreadable = |e: std::io::Error| {
            format!(
                "Ayar dosyası okunamadı: {e}\n\nDosyayı kullanan başka program varsa kapat ve yeniden dene."
            )
        };
        let photo = settings.with_file_name("room.png");
        let legacy = legacy.then(store::legacy_path).and_then(Result::ok);
        let opened = Store::open(settings.to_path_buf(), legacy.as_deref());
        let (store, problems) = opened.map_err(unreadable)?;
        let mut problems: Vec<String> = problems.iter().map(|p| text::store_problem(p)).collect();
        let known = problems.len();
        let saved = store.get();
        let game_prefs: GamePrefs = prefs(saved.game, "game", &mut problems);
        let audio_prefs = prefs(saved.audio, "audio", &mut problems);
        if problems.len() > known {
            store.backup().map_err(unreadable)?;
        }
        let engine = start_engine(store).map_err(|e| {
            format!("Işık denetimi başlatılamadı: {e}\n\nBilgisayarı yeniden başlat.")
        })?;
        let light = (*engine).clone();
        let game = Game::start(&game_prefs, light.clone(), notify).map_err(|e| {
            format!("Oyun izleme başlatılamadı: {e}\n\nBilgisayarı yeniden başlat.")
        })?;
        let app = Rc::new(App {
            engine: RefCell::new(Some(engine)),
            light,
            game: RefCell::new(Some(game)),
            game_prefs: RefCell::new(game_prefs),
            audio: RefCell::default(),
            audio_prefs: RefCell::new(audio_prefs),
            draft: RefCell::default(),
            ui: RefCell::default(),
            shown: Cell::new(false),
            whole: Cell::new(false),
            timer: Timer::default(),
            interval: Cell::new(None),
            look: RefCell::default(),
            photo,
            mirror: RefCell::default(),
            problems,
            notes,
        });
        APP.set(Some(app.clone()));
        app.refresh();
        Ok(())
    }

    /// Stops the reactions first, so the engine leaves the light at the base look.
    pub fn stop() -> Result<(), String> {
        let Some(app) = APP.take() else { return Ok(()) };
        app.timer.stop();
        drop(app.mirror.take());
        drop(app.ui.take());
        drop(app.audio.take());
        drop(app.game.take());
        app.end_tuning();
        match app.engine.take() {
            Some(engine) => engine.shutdown(),
            None => Ok(()),
        }
    }

    // --- Window -------------------------------------------------------------------------

    /// Shows the light pages in `window`. The window stays the hub's.
    pub fn attach(&self, window: &AppWindow) {
        if self.ui.borrow().is_some() {
            return;
        }
        let models = Models::attach(window);
        view::bind(window);
        self.draft.borrow_mut().power_on_start = self.light.settings().power_on_start;
        let window = window.clone_strong();
        self.ui.replace(Some(Ui { window, models }));
        self.load_photo();
        self.refresh();
    }

    /// Whether the light pages are in sight; hidden ones run no timer and no screen copy.
    pub fn show(&self, shown: bool) {
        if self.shown.replace(shown) != shown {
            if !shown {
                self.end_checks();
            }
            self.refresh();
        }
    }

    /// Fills every light page at once while they are shown, for the looks that mix them.
    pub fn show_whole(&self, whole: bool) {
        if self.whole.replace(whole) != whole {
            self.refresh();
        }
    }

    pub fn whole(&self) -> bool {
        self.whole.get()
    }

    /// Frees the light pages. The engine, the music and the games go on.
    pub fn detach(&self) {
        self.shown.set(false);
        let Some(ui) = self.ui.take() else { return };
        drop(ui);
        self.sync_mirror();
        self.end_checks();
        {
            let mut draft = self.draft.borrow_mut();
            draft.plan = None;
            draft.calibration = None;
            draft.notice.clear();
        }
        self.refresh();
    }

    /// Ends the wire test and the strip questions, whose colours nothing out of sight explains.
    fn end_checks(&self) {
        if self.draft.borrow_mut().wire_test.take().is_some() {
            self.with_game(|g| g.hold(None));
        }
        self.end_tuning();
    }

    /// The light page in sight, if any.
    pub fn page(&self) -> Option<i32> {
        let ui = self.ui.borrow();
        let ui = ui.as_ref().filter(|_| self.shown.get());
        ui.map(|ui| ui.window.global::<Shell>().get_page())
    }

    // --- Keeping everything in line -----------------------------------------------------

    pub fn refresh(&self) {
        let snap = self.light.snapshot();
        let usable = usable(&snap);
        self.check_tuning(&snap);
        // Nothing else may colour the light while the user looks at the test.
        let usable = usable && self.draft.borrow().tuning.is_none();
        if *self.look.borrow() != snap.light.look {
            self.look.replace(snap.light.look.clone());
            self.with_game(Game::base_changed);
        }
        if let Some(game) = &mut *self.game.borrow_mut() {
            let music = self.audio_prefs.borrow().on;
            game.sync(&self.game_prefs.borrow(), usable, music);
        }
        self.sync_audio(&snap, usable);
        if let Some(ui) = self.ui.borrow().as_ref().filter(|_| self.shown.get()) {
            view::fill(self, ui, &snap);
        }
        self.sync_mirror();
        self.schedule(&snap);
        if let Some(refreshed) = REFRESHED.get() {
            refreshed();
        }
    }

    pub fn with_ui(&self, f: impl FnOnce(&Ui)) {
        if let Some(ui) = &*self.ui.borrow() {
            f(ui);
        }
    }

    /// `None` only while the app is quitting.
    pub fn with_game<R>(&self, f: impl FnOnce(&Game) -> R) -> Option<R> {
        self.game.borrow().as_ref().map(f)
    }

    fn current_game(&self) -> Option<GameInfo> {
        self.with_game(|g| g.live().game).flatten()
    }

    /// Listens only while a light or the music page shows the result.
    fn sync_audio(&self, snap: &Snapshot, usable: bool) {
        let prefs = self.audio_prefs.borrow();
        let wanted = prefs.on && (usable || self.page() == Some(MUSIC_PAGE));
        let mut audio = self.audio.borrow_mut();
        if !wanted {
            audio.take();
            return;
        }
        let config = prefs.effective(snap.light.look.as_ref());
        if let Some((reactor, current)) = &mut *audio {
            if *current != config {
                reactor.update(config.clone());
                *current = config;
            }
            return;
        }
        let light = self.light.clone();
        let spawned = AudioReactor::spawn(config.clone(), move |color| {
            // Fails only once the engine has stopped, and then there is no light to set.
            let _ = light.set_overlay(OverlaySource::Audio, color);
        });
        match spawned {
            Ok(reactor) => *audio = Some((reactor, config)),
            Err(e) => {
                self.draft.borrow_mut().notice =
                    format!("Ses dinleme başlatılamadı ({e}). Müzik ritmini kapatıp yeniden aç.");
            }
        }
    }

    pub fn levels(&self) -> Levels {
        let audio = self.audio.borrow();
        audio.as_ref().map(|(a, _)| a.levels()).unwrap_or_default()
    }

    /// Runs a timer only while something on the visible page moves by itself.
    fn schedule(&self, snap: &Snapshot) {
        let interval = self.page().and_then(|page| {
            let animated = usable(snap)
                && (snap.overlay.is_some()
                    || matches!(
                        snap.light.look,
                        Some(LightAction::Gradient { .. } | LightAction::Fade { .. })
                    ));
            let music = (page == MUSIC_PAGE || self.whole.get()) && self.audio.borrow().is_some();
            // The strip still glides to a new colour or brightness, and the preview follows it.
            let lively = animated || music || self.light.moving();
            // The watcher has no event for a capture that fails or recovers.
            let watching = page == GAME_PAGE && self.game_prefs.borrow().watch.enabled;
            pace(
                lively,
                watching || page == ROOM_PAGE,
                self.minimized(),
                win::animations_enabled(),
            )
        });
        if self.interval.replace(interval) == interval {
            return;
        }
        match interval {
            Some(interval) => self.timer.start(TimerMode::Repeated, interval, || {
                with(App::tick);
            }),
            None => self.timer.stop(),
        }
    }

    fn minimized(&self) -> bool {
        let ui = self.ui.borrow();
        ui.as_ref()
            .is_some_and(|ui| ui.window.window().is_minimized())
    }

    fn tick(&self) {
        self.sync_mirror();
        let snap = self.light.snapshot();
        // Slows down once a glide has settled or the window is minimized.
        self.schedule(&snap);
        if let Some(ui) = &*self.ui.borrow() {
            if ui.window.window().is_minimized() {
                return;
            }
            view::fill_strip(self, ui, &snap);
            let page = ui.window.global::<Shell>().get_page();
            if page == MUSIC_PAGE || self.whole.get() && self.audio.borrow().is_some() {
                view::fill_levels(self, ui, &snap);
            }
            if page == GAME_PAGE {
                view::fill_game_state(self, ui, &snap);
            }
        }
    }

    /// Reads the photo of the desk on a thread; the drawn desk shows until it is there.
    fn load_photo(&self) {
        let path = self.photo.clone();
        let started = std::thread::Builder::new()
            .name("room-photo".into())
            .spawn(move || {
                let photo = room::load(&path);
                // Fails only while the app quits.
                let _ = slint::invoke_from_event_loop(move || {
                    with(|app| {
                        app.with_ui(|ui| view::show_photo(ui, photo));
                        app.sync_mirror();
                    });
                });
            });
        if let Err(e) = started {
            let reason = format!("Oda fotoğrafı okunamadı ({e}).");
            self.with_ui(|ui| view::show_photo(ui, Err(reason)));
        }
    }

    /// Copies the screen into the room's monitor only while the room page is in sight.
    fn sync_mirror(&self) {
        let wanted = self.page() == Some(ROOM_PAGE)
            && self.ui.borrow().as_ref().is_some_and(|ui| {
                ui.window.global::<Room>().get_has_photo() && !ui.window.window().is_minimized()
            });
        // Tests never read the real screen; they show a picture of their own.
        if wanted == self.mirror.borrow().is_some() || (wanted && cfg!(test)) {
            return;
        }
        if !wanted {
            drop(self.mirror.take());
            self.with_ui(|ui| view::show_screen(ui, room::Screen::Dark(String::new())));
            return;
        }
        let started = Mirror::start(|frame| {
            // Fails only while the app quits.
            let _ = slint::invoke_from_event_loop(move || {
                with(|app| {
                    // A frame that was on its way when the mirror stopped is dropped.
                    if app.mirror.borrow().is_some() {
                        app.with_ui(|ui| view::show_screen(ui, frame));
                    }
                });
            });
        });
        match started {
            Ok(mirror) => drop(self.mirror.replace(Some(mirror))),
            Err(e) => self.with_ui(|ui| {
                let reason = format!("Ekran kopyası başlatılamadı ({e}).");
                view::show_screen(ui, room::Screen::Dark(reason));
            }),
        }
    }

    // --- Results ------------------------------------------------------------------------

    pub fn say(&self, notice: impl Into<String>) {
        self.draft.borrow_mut().notice = notice.into();
        self.refresh();
    }

    /// Shows a failure, or clears the last one after something worked.
    pub fn report(&self, result: Result<(), EngineError>) {
        self.say(result.map_or_else(|e| text::engine_error(&e), |()| String::new()));
    }

    pub fn apply(&self, actions: Vec<LightAction>) {
        let snap = self.light.snapshot();
        let reachable = snap.devices.iter().any(|d| {
            matches!(
                d.state,
                LinkState::Ready | LinkState::Connecting | LinkState::Reconnecting
            )
        });
        if reachable {
            self.report(self.light.apply_all(actions));
        } else {
            self.say("Bağlı ışık yok, komut gönderilmedi. Önce ışığını bağla.");
        }
    }

    /// Returns whether the command was accepted.
    pub fn send(&self, frame: Frame) -> bool {
        if !usable(&self.light.snapshot()) {
            self.say("Komut gönderilmedi. Işık bağlı ve açık olmalı.");
            return false;
        }
        let result = self.light.send_frame(frame);
        let sent = result.is_ok();
        self.report(result);
        sent
    }

    // --- Shell --------------------------------------------------------------------------

    pub fn connect_any(&self) {
        let devices = &self.light.snapshot().devices;
        if devices.is_empty() {
            if let Some(ui) = &*self.ui.borrow() {
                ui.window.global::<Shell>().set_page(DEVICE_PAGE);
                if self.whole.get() {
                    // The light pages are not in sight there until the hub opens them.
                    let hub = ui.window.global::<Hub>();
                    hub.set_page(HUB_LIGHT_PAGE);
                    hub.invoke_page_changed();
                }
            }
            self.report(self.light.start_scan());
            return;
        }
        let connected = devices
            .iter()
            .try_for_each(|d| self.light.connect(d.address));
        self.report(connected);
    }

    pub fn toggle_power(&self) {
        let on = self.light.snapshot().light.power != Some(true);
        self.apply(vec![LightAction::Power { on }]);
    }

    // --- Light --------------------------------------------------------------------------

    pub fn set_color(&self, color: Rgb) {
        self.apply(vec![LightAction::Color { color }]);
    }

    pub fn current_color(&self) -> Rgb {
        self.light.base_color().unwrap_or_default().into()
    }

    pub fn set_hex(&self, code: &str) {
        match Rgb::parse_hex(code) {
            Some(color) => self.set_color(color),
            None => self.say("Renk kodu geçersiz. #FF8800 gibi altı haneli bir kod yaz."),
        }
    }

    pub fn set_channel(&self, channel: i32, value: &str) {
        let mut color: [u8; 3] = self.current_color().into();
        match (value.trim().parse(), color.get_mut(channel as usize)) {
            (Ok(value), Some(slot)) => {
                *slot = value;
                self.set_color(color.into());
            }
            _ => self.say("0 ile 255 arasında bir sayı yaz."),
        }
    }

    pub fn save_scene(&self, name: &str) {
        let light = self.light.snapshot().light.clone();
        let Some(look) = light.look else {
            self.say("Kaydedilecek ışık yok. Önce bir renk veya animasyon seç.");
            return;
        };
        let mut actions = vec![look];
        actions.extend(
            light
                .brightness
                .map(|percent| LightAction::Brightness { percent }),
        );
        let scene = Scene {
            id: new_id(),
            name: name.trim().into(),
            actions,
        };
        self.report(self.light.update_settings(|s| s.scenes.push(scene)));
    }

    pub fn export_scenes(&self) {
        let scenes = self.light.settings().scenes;
        if scenes.is_empty() {
            self.say("Dışa aktarılacak sahne yok. Önce bir sahne kaydet.");
            return;
        }
        self.pick_off_thread(true, move |path| {
            let notice = match std::fs::write(&path, scenefile::export(&scenes)) {
                Ok(()) => format!("{} sahne dışa aktarıldı.", scenes.len()),
                Err(e) => format!("Dosya yazılamadı ({e}). Başka bir klasör seçip yeniden dene."),
            };
            Box::new(move |app| app.say(notice))
        });
    }

    pub fn import_scenes(&self) {
        self.pick_off_thread(false, |path| match read_scene_file(&path) {
            Ok((scenes, skipped)) => Box::new(move |app| {
                // The merge needs the live list, so it runs here on the UI thread.
                let (mut merged, total) = (scenefile::Merged::default(), scenes.len());
                let saved = app
                    .light
                    .update_settings(|s| merged = scenefile::merge(&mut s.scenes, scenes));
                let skipped = skipped + total - merged.added;
                let mut notice =
                    format!("{} sahne içe aktarıldı, {skipped} atlandı.", merged.added);
                if merged.flashing > 0 {
                    notice += &format!(" {} tanesi çakar içeriyor.", merged.flashing);
                }
                if merged.full {
                    notice += " Sahne sınırı (256) doldu.";
                }
                app.say(match saved {
                    Ok(()) => notice,
                    Err(e) => text::engine_error(&e),
                });
            }),
            Err(message) => Box::new(move |app| app.say(message)),
        });
    }

    /// Runs the file dialog and `work` off the UI thread; `work` picks what the UI thread does next.
    fn pick_off_thread(
        &self,
        save: bool,
        work: impl FnOnce(PathBuf) -> Box<dyn FnOnce(&App) + Send> + Send + 'static,
    ) {
        // A second click while a dialog is open does nothing.
        if SCENE_DIALOG.swap(true, Ordering::AcqRel) {
            return;
        }
        let owner = self
            .ui
            .borrow()
            .as_ref()
            .and_then(|ui| view::hwnd(&ui.window))
            .unwrap_or(0);
        let spawned = std::thread::Builder::new()
            .name("lantern-scenes".into())
            .spawn(move || {
                let _free = DialogDone;
                let (title, name) = if save {
                    ("Sahneleri dışa aktar", "lantern-sahneler.json")
                } else {
                    ("Sahneleri içe aktar", "")
                };
                let next = match win::pick_json(owner, save, title, name) {
                    Ok(Some(path)) => work(path),
                    Ok(None) => return,
                    Err(e) => {
                        let notice = format!("Dosya penceresi açılamadı ({e}). Yeniden dene.");
                        Box::new(move |app: &App| app.say(notice))
                    }
                };
                // Fails only when the app is quitting.
                let _ = slint::invoke_from_event_loop(move || {
                    with(|app| next(app));
                });
            });
        if let Err(e) = spawned {
            SCENE_DIALOG.store(false, Ordering::Release);
            self.say(format!("Dosya penceresi açılamadı ({e}). Yeniden dene."));
        }
    }

    pub fn set_style(&self, index: usize) {
        let Some(&(style, _)) = text::STYLES.get(index) else {
            return;
        };
        {
            let draft = &mut *self.draft.borrow_mut();
            // A palette the user changed is kept.
            if draft.palette == default_palette(text::STYLES[draft.style].0) {
                draft.palette = default_palette(style);
            }
            draft.style = index;
        }
        self.refresh();
    }

    pub fn start_animation(&self) {
        let action = {
            let draft = self.draft.borrow();
            LightAction::Gradient {
                colors: draft.palette.clone(),
                period_seconds: draft.period,
                style: text::STYLES[draft.style].0,
            }
        };
        self.apply(vec![action]);
    }

    /// `edit` changes the palette; `None` means the typed colour was not valid.
    pub fn edit_palette(&self, edit: impl FnOnce(&mut Vec<Rgb>) -> Option<()>) {
        let done = edit(&mut self.draft.borrow_mut().palette);
        self.palette_result(done);
    }

    fn palette_result(&self, done: Option<()>) {
        self.say(match done {
            Some(()) => "",
            None => "Renk kodu geçersiz. #FF8800 gibi altı haneli bir kod yaz.",
        });
    }

    // --- Music --------------------------------------------------------------------------

    pub fn change_audio(&self, change: impl FnOnce(&mut AudioPrefs)) {
        let prefs = {
            let mut prefs = self.audio_prefs.borrow_mut();
            change(&mut prefs);
            json!(*prefs)
        };
        self.report(self.light.update_settings(|s| s.audio = prefs));
    }

    pub fn edit_audio_palette(&self, edit: impl FnOnce(&mut Vec<Rgb>) -> Option<()>) {
        let mut palette: Vec<Rgb> = {
            let prefs = self.audio_prefs.borrow();
            prefs.config.palette.iter().map(|&c| c.into()).collect()
        };
        let done = edit(&mut palette);
        match done {
            Some(()) => self.change_audio(|p| {
                p.config.palette = palette.into_iter().map(Into::into).collect();
            }),
            None => self.palette_result(None),
        }
    }

    pub fn tap(&self) {
        if let Some((audio, _)) = &*self.audio.borrow()
            && audio.tap_tempo().is_some()
        {
            self.draft.borrow_mut().tapped = true;
        }
        self.refresh();
    }

    pub fn clear_taps(&self) {
        if let Some((audio, _)) = &*self.audio.borrow() {
            audio.clear_tempo();
        }
        self.draft.borrow_mut().tapped = false;
        self.refresh();
    }

    pub fn set_mic_mode(&self, index: usize) {
        let modes = [MicEq::Classic, MicEq::Soft, MicEq::Dynamic, MicEq::Disco];
        if let Some(&mode) = modes.get(index) {
            self.draft.borrow_mut().mic_mode = Some(index);
            self.send(Frame::mic_eq(mode));
        }
    }

    // --- Games --------------------------------------------------------------------------

    pub fn change_game(&self, change: impl FnOnce(&mut GamePrefs)) {
        let prefs = {
            let mut prefs = self.game_prefs.borrow_mut();
            change(&mut prefs);
            json!(*prefs)
        };
        self.report(self.light.update_settings(|s| s.game = prefs));
    }

    pub fn change_reaction(
        &self,
        index: i32,
        change: impl FnOnce(&mut lantern_game::ReactionConfig),
    ) {
        if let Some((reaction, ..)) = text::REACTIONS.get(index as usize) {
            self.change_game(|p| change(p.reaction_mut(*reaction)));
        }
    }

    pub fn try_reaction(&self, index: i32) {
        if let Some(&(reaction, ..)) = text::REACTIONS.get(index as usize) {
            self.with_game(|g| g.test(reaction));
        }
    }

    pub fn exclude_game(&self) {
        let game = self.current_game();
        let Some(game) = game else { return };
        if self.game_prefs.borrow().watch.excluded.len() >= MAX_PROFILES {
            self.say("Liste dolu. Önce oyun sayılmayanlardan birini yeniden izlet.");
            return;
        }
        self.change_game(|p| {
            if !p.watch.excluded.contains(&game.exe) {
                p.watch.excluded.push(game.exe);
            }
        });
        self.with_game(Game::forget_game);
        self.refresh();
    }

    pub fn connect_cs2(&self) {
        self.install_cs2_in(cs2::locate_cfg_dir());
    }

    fn install_cs2_in(&self, dir: Option<std::path::PathBuf>) {
        if !cs2::valid_token(&self.game_prefs.borrow().watch.cs2.token) {
            match cs2::new_token() {
                Ok(token) => self.change_game(|p| p.watch.cs2.token = token),
                Err(e) => {
                    self.say(format!("CS2 anahtarı oluşturulamadı ({e}). Yeniden dene."));
                    return;
                }
            }
        }
        let config = self.game_prefs.borrow().watch.cs2.clone();
        let note = match install_cs2(dir, &config) {
            Ok(path) => {
                self.change_game(|p| p.watch.cs2.enabled = true);
                format!("{} yazıldı. CS2 açıksa kapatıp yeniden aç.", path.display())
            }
            Err(note) => note,
        };
        self.draft.borrow_mut().cs2_note = note;
        self.refresh();
    }

    pub fn start_calibration(&self) {
        let game = self.current_game();
        let suggested = game.as_ref().and_then(|g| {
            let known = KNOWN_GAMES.iter().find(|k| k.exes.contains(&&*g.exe))?;
            known.suggested
        });
        self.draft.borrow_mut().calibration = Some(Calibration {
            game,
            image: None,
            region: None,
            number: suggested == Some(lantern_game::games::SuggestedRegion::Number),
            direction: 0,
            max: "100".into(),
            grabbing: false,
            reading: String::new(),
            error: String::new(),
            result: None,
            bar: None,
            question: 0,
        });
        self.refresh();
    }

    fn calibrate(&self, change: impl FnOnce(&mut Calibration)) {
        if let Some(c) = &mut self.draft.borrow_mut().calibration {
            change(c);
        }
        self.refresh();
    }

    pub fn grab(&self) {
        // One capture at a time; another click meanwhile starts no thread.
        let draft = self.draft.borrow();
        if draft.calibration.as_ref().is_some_and(|c| c.grabbing) {
            return;
        }
        drop(draft);
        let Some(grabber) = self.with_game(Game::grabber) else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("lantern-grab".into())
            .spawn(move || {
                let result = grabber();
                // Fails only when the app is quitting.
                let _ = slint::invoke_from_event_loop(move || {
                    with(|app| app.grabbed(result));
                });
            });
        self.calibrate(|c| match spawned {
            Ok(_) => c.grabbing = true,
            Err(e) => c.error = format!("Görüntü alınamadı ({e}). Yeniden dene."),
        });
    }

    fn grabbed(&self, result: Result<Image, lantern_game::GrabError>) {
        let game = self.current_game();
        self.calibrate(|c| {
            c.grabbing = false;
            match result {
                Ok(image) if image.is_black() => {
                    c.error = "Görüntü siyah geldi. Oyunu kenarlıksız pencerede çalıştırıp yeniden dene.".into();
                }
                Ok(image) => {
                    c.error.clear();
                    c.reading = "Göstergeyi işaretlemek için görüntünün üzerinde sürükle.".into();
                    c.image = Some(image);
                    c.game = game;
                    c.region = None;
                    c.result = None;
                }
                Err(lantern_game::GrabError::NoPicture) => {
                    c.error = "Henüz oyun görüntüsü yok. Işık bağlıyken oyunu öne getir, birkaç saniye sonra buraya dön.".into();
                }
                Err(e) => c.error = format!("Görüntü alınamadı ({e}). Yeniden dene."),
            }
        });
        view::fill_frame(self);
    }

    pub fn change_calibration(&self, change: impl FnOnce(&mut Calibration)) {
        self.calibrate(change);
        self.measure();
    }

    /// Reads the marked region in the grabbed picture, the way the watcher will.
    fn measure(&self) {
        let mut number = None;
        self.calibrate(|c| {
            c.question += 1;
            (c.result, c.bar) = (None, None);
            let (Some(image), Some(region)) = (&c.image, c.region) else {
                return;
            };
            if !c.number {
                let crop = image.crop(region);
                let direction = DIRECTIONS[c.direction.min(DIRECTIONS.len() - 1)];
                let changing = c
                    .game
                    .as_ref()
                    .and_then(|g| KNOWN_GAMES.iter().find(|k| k.exes.contains(&&*g.exe)))
                    .is_some_and(|k| k.changing_bar);
                let read = calibrate_bar(&crop, direction, changing);
                c.reading = match read {
                    Ok(cal @ BarCalibration { track: Some(_), .. }) => {
                        let colors = [cal.fill];
                        let now = lantern_game::vision::read_bar(
                            &crop.crop(cal.bar),
                            direction,
                            &colors,
                            cal.full,
                            cal.track,
                        );
                        format!(
                            "Bar ve boş kısmı tanındı, şu an yaklaşık %{:.0} dolu. Renk değişse de okunur.",
                            now.unwrap_or(0.0) * 100.0
                        )
                    }
                    Ok(cal) if cal.full < 0.9 => format!(
                        "Bar tanındı, işaretin %{:.0} kadarı dolu. Canın tam değilse doluyken yeni görüntü al.",
                        cal.full * 100.0
                    ),
                    Ok(_) => "Bar tanındı. Bu doluluk %100 can sayılacak.".into(),
                    Err(BarProblem::Overflow) => {
                        "Seçim barın dışına taşıyor, yalnızca barı seç.".into()
                    }
                    Err(BarProblem::Unreadable) => {
                        "Bar ve boş kısmı bulundu ama okunamadı; barı kenarıyla birlikte yeniden seç."
                            .into()
                    }
                    Err(BarProblem::NoBar) => {
                        "Burada tek renkli bir bar yok. Yalnızca barın içini işaretle.".into()
                    }
                };
                if let Ok(cal) = read {
                    // The user's mark stays as drawn; the bar found inside it is what is saved.
                    c.bar = Some(cal.bar.within(region));
                    c.result = Some(RegionKind::Bar {
                        direction,
                        colors: vec![cal.fill],
                        full: cal.full,
                        track: cal.track,
                    });
                }
                return;
            }
            if !region.fits_number() {
                c.reading =
                    "Alan bir sayı için fazla geniş. Yalnızca can sayısının çevresini işaretle.".into();
                return;
            }
            match c.max.trim().parse::<f32>() {
                Ok(max) if (1.0..=1_000_000.0).contains(&max) => {
                    c.reading = "Okunuyor".into();
                    number = Some((image.crop(region), max, c.question));
                }
                _ => c.reading = "Azami can için 1 veya daha büyük bir sayı yaz.".into(),
            }
        });
        let Some((crop, max, question)) = number else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("lantern-read".into())
            .spawn(move || {
                let read = read_number(&crop, Region::FULL, max).map_err(|e| e.message());
                // Fails only when the app is quitting.
                let _ = slint::invoke_from_event_loop(move || {
                    with(|app| app.number_read(question, max, read));
                });
            });
        if let Err(e) = spawned {
            self.calibrate(|c| c.reading = format!("Sayı okunamadı ({e}). Yeniden işaretle."));
        }
    }

    fn number_read(&self, question: u32, max: f32, read: Result<NumberReading, String>) {
        self.calibrate(|c| {
            if c.question != question {
                return;
            }
            c.reading = match read {
                Ok(NumberReading::Value(points)) => {
                    c.result = Some(RegionKind::Number { max });
                    format!("Okunan can: {points:.0} / {max:.0}. Oyundakiyle aynıysa kaydet.")
                }
                Ok(NumberReading::Several) => {
                    "Birden çok sayı var. Yalnızca can sayısını işaretle; kalkan ve cephane dışarıda kalsın."
                        .into()
                }
                Ok(NumberReading::Nothing) => format!(
                    "Burada 0 ile {max:.0} arasında bir sayı okunamadı. Sayının çevresinde biraz boşluk bırak."
                ),
                Err(e) => format!(
                    "Windows yazı tanıma çalışmadı ({e}). Windows dil ayarlarından yazı tanımayı yükle."
                ),
            };
        });
    }

    pub fn save_calibration(&self) {
        let saved = self.draft.borrow_mut().calibration.take();
        let Some(Calibration {
            game: Some(game),
            region: Some(rect),
            result: Some(kind),
            bar,
            ..
        }) = saved
        else {
            self.refresh();
            return;
        };
        let full = {
            let profiles = &self.game_prefs.borrow().watch.profiles;
            profiles.len() >= MAX_PROFILES && !profiles.iter().any(|p| p.exe == game.exe)
        };
        if full {
            self.say("Oyun listesi dolu. Önce başka bir oyunun işaretini sil.");
            return;
        }
        self.change_game(|p| {
            p.watch.profiles.retain(|p| p.exe != game.exe);
            p.watch.profiles.push(Profile {
                exe: game.exe,
                name: game.name,
                health: Some(HealthRegion {
                    rect: bar.unwrap_or(rect),
                    kind,
                }),
            });
        });
    }

    pub fn forget_calibration(&self) {
        let game = self.current_game();
        if let Some(game) = game {
            self.change_game(|p| p.watch.profiles.retain(|p| p.exe != game.exe));
        }
    }

    // --- Schedules ----------------------------------------------------------------------

    pub fn edit_plan(&self, id: Option<&str>) {
        let settings = self.light.settings();
        let found = id.and_then(|id| settings.schedules.iter().find(|s| s.id == id));
        let draft = match found {
            Some(s) => {
                let action = match s.actions[..] {
                    [LightAction::Power { on }] => i32::from(!on),
                    _ => 2,
                };
                let same = |scene: &Scene| scene.name == s.name && scene.actions == s.actions;
                PlanDraft {
                    is_new: false,
                    action,
                    scene: settings.scenes.iter().position(same),
                    time: format!("{:02}:{:02}", s.hour, s.minute),
                    error: String::new(),
                    schedule: s.clone(),
                }
            }
            None => PlanDraft {
                is_new: true,
                action: 1,
                scene: None,
                time: "23:00".into(),
                error: String::new(),
                schedule: Schedule {
                    id: new_id(),
                    name: String::new(),
                    hour: 23,
                    minute: 0,
                    weekday_mask: 0x7F,
                    actions: Vec::new(),
                    enabled: true,
                    on_controller: false,
                },
            },
        };
        self.draft.borrow_mut().plan = Some(draft);
        self.refresh();
    }

    pub fn change_plan(&self, change: impl FnOnce(&mut PlanDraft)) {
        if let Some(plan) = &mut self.draft.borrow_mut().plan {
            change(plan);
            plan.error.clear();
        }
        self.refresh();
    }

    pub fn save_plan(&self, time: &str) {
        let Some(mut plan) = self.draft.borrow_mut().plan.take() else {
            return;
        };
        let scenes = self.light.settings().scenes;
        plan.time = time.into();
        match finish_plan(&plan, &scenes) {
            Ok(schedule) => self.report(self.light.save_schedule(schedule)),
            Err(error) => {
                plan.error = error.into();
                self.draft.borrow_mut().plan = Some(plan);
                self.refresh();
            }
        }
    }

    pub fn set_plan_on(&self, id: &str, on: bool) {
        let settings = self.light.settings();
        if let Some(s) = settings.schedules.into_iter().find(|s| s.id == id) {
            self.report(self.light.save_schedule(Schedule { enabled: on, ..s }));
        }
    }

    // --- Device -------------------------------------------------------------------------

    pub fn test_wire(&self, index: Option<usize>) {
        let colors = [[255, 0, 0], [0, 255, 0], [0, 0, 255]];
        self.draft.borrow_mut().wire_test = index;
        self.with_game(|g| g.hold(index.and_then(|i| colors.get(i).copied())));
        self.refresh();
    }

    pub fn start_tuning(&self, address: Address) {
        if self.draft.borrow().wire_test.is_some() {
            self.test_wire(None);
        }
        self.draft.borrow_mut().tuning = Some(Tuning::new(address));
        self.show_tuning();
    }

    pub fn change_tuning(&self, change: impl FnOnce(&mut Tuning)) {
        if let Some(tuning) = &mut self.draft.borrow_mut().tuning {
            change(tuning);
        }
        self.show_tuning();
    }

    fn show_tuning(&self) {
        let shown = self.draft.borrow().tuning.as_ref().map(Tuning::shown);
        if let Some((color, brightness)) = shown {
            self.report(self.light.measure(Some(color), brightness));
        }
    }

    pub fn answer_tuning(&self, yes: bool) {
        let finished = {
            let tuning = &mut self.draft.borrow_mut().tuning;
            let Some(t) = tuning else { return };
            t.answer(yes).map(|profile| (t.address, profile))
        };
        let Some((address, profile)) = finished else {
            self.show_tuning();
            return;
        };
        let saved = self.light.set_strip(address, profile);
        self.end_tuning();
        self.report(saved);
    }

    /// Gives the light back to what it did before the questions.
    pub fn end_tuning(&self) {
        if self.draft.borrow_mut().tuning.take().is_some() {
            // Fails only once the engine has stopped, and then there is no light to set.
            let _ = self.light.measure(None, 100);
        }
    }

    /// The answers mean nothing while the light is away or off.
    fn check_tuning(&self, snap: &Snapshot) {
        let lost = self.draft.borrow().tuning.as_ref().is_some_and(|t| {
            let ready = |d: &DeviceStatus| d.address == t.address && d.state == LinkState::Ready;
            !usable(snap) || !snap.devices.iter().any(ready)
        });
        if lost {
            self.end_tuning();
            self.draft.borrow_mut().notice =
                "Şerit ayarı yarıda kaldı, ışık kapandı veya bağlantı koptu. Yeniden başlat."
                    .into();
        }
    }

    pub fn reset_strip(&self, address: Address) {
        self.report(self.light.set_strip(address, StripProfile::default()));
    }

    pub fn set_wire_order(&self, index: usize) {
        let frame = WIRE_ORDERS.get(index).and_then(|p| Frame::pin_order(*p));
        if let Some(frame) = frame
            && self.send(frame)
        {
            let saved = self
                .light
                .update_settings(|s| s.ui = json!({ "wireOrder": index }));
            self.report(saved);
        }
    }

    pub fn set_power_on_start(&self, on: bool) {
        let saved = self.light.update_settings(|s| s.power_on_start = on);
        self.draft.borrow_mut().power_on_start = self.light.settings().power_on_start;
        self.report(saved);
    }
}

/// The schedule the editor describes, or what is missing.
fn finish_plan(plan: &PlanDraft, scenes: &[Scene]) -> Result<Schedule, &'static str> {
    let (hour, minute) = text::parse_time(&plan.time).ok_or("Saati 22:30 gibi yaz.")?;
    let mut s = plan.schedule.clone();
    (s.hour, s.minute) = (hour, minute);
    s.on_controller &= plan.can_store();
    s.enabled = true;
    match (plan.action, plan.scene.and_then(|i| scenes.get(i))) {
        (2, Some(scene)) => {
            s.name = scene.name.clone();
            s.actions = scene.actions.clone();
        }
        // An edited schedule may hold a scene that was deleted or changed since.
        (2, None) if matches!(s.actions[..], [] | [LightAction::Power { .. }]) => {
            return Err("Uygulanacak sahneyi seç.");
        }
        (2, None) => {}
        (action, _) => {
            s.actions = vec![LightAction::Power { on: action == 0 }];
            s.name = text::schedule_action(&s);
        }
    }
    Ok(s)
}

/// Set while a scene file dialog is open.
static SCENE_DIALOG: AtomicBool = AtomicBool::new(false);

struct DialogDone;

impl Drop for DialogDone {
    fn drop(&mut self) {
        SCENE_DIALOG.store(false, Ordering::Release);
    }
}

/// Reads a scene file, never more than the size cap.
fn read_scene_file(path: &Path) -> Result<(Vec<Scene>, usize), String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| {
            f.take(scenefile::MAX_FILE_BYTES + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|e| format!("Dosya açılamadı ({e}). Dosyayı seçip yeniden dene."))?;
    scenefile::parse(&bytes).map_err(str::to_owned)
}

pub fn new_id() -> String {
    // Nanoseconds are unique enough for things a person adds by hand.
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    format!("id{}", now.unwrap_or_default().as_nanos())
}

/// Which reaction colours the light now.
pub fn reaction(app: &App) -> Option<Reaction> {
    app.with_game(|g| g.live().reaction).flatten()
}

/// Whether Valorant is played with a light of its own instead of the screen colour.
pub fn own_look(app: &App) -> bool {
    app.game_prefs.borrow().react.valorant.look != Look::Screen
        && app
            .with_game(Game::live)
            .is_some_and(|live| live.playing && live.game.is_some_and(|g| g.exe == valorant::EXE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timer_slows_down_once_the_strip_settles_or_the_window_hides() {
        let fast = Some(Duration::from_millis(50));
        let slow = Some(Duration::from_secs(1));
        assert_eq!(pace(true, false, false, true), fast);
        assert_eq!(pace(true, false, false, false), slow);
        // Settled: no timer at all, unless something without events needs one.
        assert_eq!(pace(false, false, false, true), None);
        assert_eq!(pace(false, true, false, true), slow);
        // Minimized: only a slow look for the window coming back.
        assert_eq!(pace(true, false, true, true), slow);
        assert_eq!(pace(false, false, true, true), None);
    }

    fn plan(action: i32, time: &str) -> PlanDraft {
        PlanDraft {
            schedule: Schedule {
                id: "a".into(),
                name: String::new(),
                hour: 0,
                minute: 0,
                weekday_mask: 1,
                actions: Vec::new(),
                enabled: true,
                on_controller: true,
            },
            is_new: true,
            action,
            scene: None,
            time: time.into(),
            error: String::new(),
        }
    }

    #[test]
    fn the_schedule_editor_gives_valid_schedules() {
        let scene = Scene {
            id: "s".into(),
            name: "Odak".into(),
            actions: vec![LightAction::White { kelvin: 5000 }],
        };
        let off = finish_plan(&plan(1, "22:30"), &[]).unwrap();
        off.validate().unwrap();
        assert_eq!((off.hour, off.minute, off.on_controller), (22, 30, true));
        assert_eq!(off.name, "Işığı kapat");
        assert!(finish_plan(&plan(1, "25:00"), &[]).is_err());
        assert!(finish_plan(&plan(2, "7"), std::slice::from_ref(&scene)).is_err());
        let mut chosen = plan(2, "7");
        chosen.scene = Some(0);
        let schedule = finish_plan(&chosen, &[scene]).unwrap();
        schedule.validate().unwrap();
        assert_eq!(schedule.name, "Odak");
        assert!(
            !schedule.on_controller,
            "a scene cannot run on the controller"
        );
        // The scene was deleted since: the stored actions stay.
        chosen.scene = None;
        chosen.schedule = schedule.clone();
        assert_eq!(finish_plan(&chosen, &[]).unwrap().actions, schedule.actions);
    }

    #[test]
    fn the_light_colour_leads_the_music_palette() {
        let mut prefs = AudioPrefs::default();
        let look = LightAction::Color {
            color: rgb(1, 2, 3),
        };
        let own = prefs.config.palette.clone();
        assert_eq!(prefs.effective(Some(&look)).palette[0], [1, 2, 3]);
        assert_eq!(prefs.effective(None).palette, own);
        prefs.use_light_color = false;
        assert_eq!(prefs.effective(Some(&look)).palette, own);
    }

    /// Runs the whole app without a window on the fake light.
    #[test]
    fn failures_neither_lose_nor_fake_settings() {
        let dir = crate::fake::TempDir::new("failures");
        let file = dir.0.join("settings.json");
        let original = r#"{"game":{"watch":5},"scenes":[]}"#;
        std::fs::write(&file, original).unwrap();
        App::start(&file, false, Vec::new()).unwrap();
        let backup = std::fs::read_to_string(dir.0.join("settings.json.bak"));
        assert_eq!(backup.unwrap(), original);

        let app = APP.with_borrow(Clone::clone).unwrap();
        let wait_for = |ready: &dyn Fn(&Snapshot) -> bool| {
            for _ in 0..1000 {
                if ready(&app.light.snapshot()) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("timed out");
        };
        wait_for(&|s| s.devices.iter().any(|d| d.state == LinkState::Ready));
        app.apply(vec![LightAction::Power { on: false }]);
        wait_for(&|s| s.light.power == Some(false));
        app.set_wire_order(2);
        assert!(!app.draft.borrow().notice.is_empty());
        assert!(app.light.settings().ui["wireOrder"].is_null());

        app.change_game(|p| p.watch.cs2.token = "short".into());
        app.install_cs2_in(Some(dir.0.clone()));
        assert!(dir.0.join(cs2::CFG_FILE_NAME).exists());
        drop(app);
        App::stop().unwrap();
    }

    #[test]
    fn leaving_the_light_page_ends_the_wire_test_and_the_strip_questions() {
        let dir = crate::fake::TempDir::new("leaving");
        App::start(&dir.0.join("settings.json"), false, Vec::new()).unwrap();
        let app = APP.with_borrow(Clone::clone).unwrap();
        let ready = || {
            let snap = app.light.snapshot();
            let ready = snap.devices.iter().find(|d| d.state == LinkState::Ready);
            ready.map(|d| d.address)
        };
        let address = (0..1000)
            .find_map(|_| {
                std::thread::sleep(Duration::from_millis(5));
                ready()
            })
            .expect("a ready strip");
        app.show(true);
        app.test_wire(Some(0));
        app.show(true);
        assert_eq!(app.draft.borrow().wire_test, Some(0), "still in sight");
        app.show(false);
        assert_eq!(app.draft.borrow().wire_test, None);

        app.show(true);
        app.start_tuning(address);
        app.refresh();
        assert!(app.draft.borrow().tuning.is_some(), "still in sight");
        app.show(false);
        assert!(app.draft.borrow().tuning.is_none());
        assert_eq!(app.draft.borrow().notice, "", "the user left on purpose");
        drop(app);
        App::stop().unwrap();
    }

    #[test]
    fn broken_preferences_are_reported_and_replaced() {
        let mut problems = Vec::new();
        let loaded: AudioPrefs = prefs(json!({"on": "yes"}), "audio", &mut problems);
        assert_eq!(loaded, AudioPrefs::default());
        assert_eq!(problems.len(), 1);
        let loaded: AudioPrefs = prefs(json!({"on": true}), "audio", &mut problems);
        assert!(loaded.on && loaded.use_light_color && problems.len() == 1);
        for style in text::STYLES {
            assert!((1..=8).contains(&default_palette(style.0).len()));
        }
    }
}
