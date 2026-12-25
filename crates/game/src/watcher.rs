//! The background thread that ties detection, capture and telemetry together.

use std::cell::Cell;
use std::fmt;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};

use crate::ambient::AmbientPicker;
use crate::config::MAX_PROFILES;
use crate::cs2::{Cs2Server, Cs2State, HEARTBEAT, Payload};
use crate::desktop::{self, Desktop, DisplayWatch};
use crate::foreground::{self, Window};
use crate::games;
use crate::hud::{Eyes, Hud};
use crate::minecraft::{self, LogTail};
use crate::ocr::{Digits, Ocr};
use crate::process::Process;
use crate::screen::Screen;
use crate::valorant;
use crate::vision::{self, HealthTracker, NumberReading, SettleDetector, VignetteGate};
use crate::{Cs2Config, GameConfig, GameEvent, HealthRegion, Image, Reaction, Region, RegionKind};

const FOREGROUND_EVERY: Duration = Duration::from_secs(1);
/// How long a taken port for CS2 is left alone before the next try.
const CS2_AGAIN: Duration = Duration::from_secs(10);
/// Keeps a picture for the calibration screen when nothing else needs the capture.
const KEEP_PICTURE_EVERY: Duration = Duration::from_secs(5);
/// Two agreeing reads confirm a change, three a suspicious one, so both stay below a second.
const NUMBER_EVERY: Duration = Duration::from_millis(300);
const COVERED_EVERY: Duration = Duration::from_millis(250);
/// How long the light keeps its state while another window covers the game.
const COVERED_HOLD: Duration = Duration::from_secs(3);
/// Windows fades a closed window out, so it is still in the picture for a moment.
const CLEAR_FOR: Duration = Duration::from_millis(300);
const LOG_EVERY: Duration = Duration::from_secs(1);
const LOG_RETRY: Duration = Duration::from_secs(10);
const TOAST_EVERY: Duration = Duration::from_secs(1);
const TOAST_COOLDOWN: Duration = Duration::from_secs(8);
const GRAB_TIMEOUT: Duration = Duration::from_secs(3);

/// Full size on a 1080p screen, as a number at half of that is hardly readable.
const GRAB_SIDE: u32 = 1920;
/// Where a toast is expected to cover everything, and the larger area handed to the OCR.
const TOAST_PROBE: Region = Region {
    x: 0.85,
    y: 0.9,
    w: 0.15,
    h: 0.1,
};
const TOAST_TEXT: Region = Region {
    x: 0.7,
    y: 0.72,
    w: 0.3,
    h: 0.28,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameInfo {
    /// Lower-case executable file name.
    pub exe: String,
    pub name: String,
    pub process: Process,
    /// In the table of known games, not only full screen or marked by the user.
    pub known: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CaptureState {
    /// No game, or nothing needs the screen.
    #[default]
    Idle,
    Running,
    /// Another window is on top of the game, so the screen is not read.
    Covered,
    /// The game picture arrives black, as protected windows do.
    Black,
    /// Capture failed with this message and is tried again later.
    Failed(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HealthSource {
    #[default]
    None,
    Telemetry,
    /// The place the user marked.
    Region,
    /// The built-in place of a known game.
    Preset,
    Vignette,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameStatus {
    pub game: Option<GameInfo>,
    pub capture: CaptureState,
    /// The capture behind the ambient light outside games, `None` while that is not in use.
    pub desktop: Option<CaptureState>,
    pub health_source: HealthSource,
    /// Last confirmed health in points, when it is read as a number.
    pub health_points: Option<u32>,
    /// The player is dead and watches a team mate, whose health does not count.
    pub spectating: bool,
    pub cs2_listening: bool,
    pub cs2_error: Option<String>,
    pub ocr_error: Option<String>,
    pub minecraft_error: Option<String>,
    /// The profile's region or its settings are unusable, so the next source is used.
    pub region_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrabError {
    /// No game has been seen since the watcher started.
    NoPicture,
    Capture(String),
    /// The watcher did not answer.
    Stopped,
}

impl fmt::Display for GrabError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GrabError::NoPicture => f.write_str("no game picture is available yet"),
            GrabError::Capture(e) => write!(f, "capture failed: {e}"),
            GrabError::Stopped => f.write_str("the game watcher is not running"),
        }
    }
}

impl std::error::Error for GrabError {}

enum Command {
    Config(Box<GameConfig>),
    Grab(SyncSender<Result<Image, GrabError>>),
    Test(Reaction),
    Cs2(Payload),
    Stop,
}

/// Watches for games on one background thread. Dropping it stops and joins the thread.
pub struct GameWatcher {
    commands: SyncSender<Command>,
    status: Arc<Mutex<GameStatus>>,
    thread: Option<JoinHandle<()>>,
}

impl GameWatcher {
    /// `sink` runs on the watcher thread and must return quickly. It must not drop the watcher.
    /// Events that arrive together are one change: a light step between them would show a state
    /// that never was.
    pub fn spawn(
        config: GameConfig,
        sink: impl Fn(Vec<GameEvent>) + Send + 'static,
    ) -> std::io::Result<Self> {
        let (commands, inbox) = mpsc::sync_channel(32);
        let status = Arc::new(Mutex::new(GameStatus::default()));
        let (shared, sender) = (status.clone(), commands.clone());
        let thread = std::thread::Builder::new()
            .name("lantern-game".into())
            .spawn(move || {
                // SAFETY: both calls affect only this thread and are undone or end with it.
                let com = unsafe {
                    // Physical pixels for window positions, and required for HDR duplication.
                    SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                    RoInitialize(RO_INIT_MULTITHREADED).is_ok()
                };
                Worker::new(Box::new(sink), shared, sender).run(config, &inbox);
                if com {
                    // SAFETY: balances the successful call above; all WinRT objects are gone.
                    unsafe { RoUninitialize() };
                }
            })?;
        Ok(Self {
            commands,
            status,
            thread: Some(thread),
        })
    }

    pub fn update(&self, config: GameConfig) {
        // Fails only when the thread is gone, which `grab_frame` reports.
        let _ = self.commands.send(Command::Config(Box::new(config)));
    }

    pub fn status(&self) -> GameStatus {
        lock(&self.status).clone()
    }

    /// Sends [`GameEvent::Test`] through the sink, for a preview in the settings.
    pub fn test(&self, reaction: Reaction) {
        let _ = self.commands.send(Command::Test(reaction));
    }

    /// Picture of the current game window, or of the last one just before it lost focus.
    /// Blocks for a moment, so do not call it from the sink.
    pub fn grab_frame(&self) -> Result<Image, GrabError> {
        let (reply, answer) = mpsc::sync_channel(1);
        self.commands
            .send(Command::Grab(reply))
            .map_err(|_| GrabError::Stopped)?;
        answer
            .recv_timeout(GRAB_TIMEOUT)
            .map_err(|_| GrabError::Stopped)?
    }
}

impl Drop for GameWatcher {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn lock(status: &Mutex<GameStatus>) -> MutexGuard<'_, GameStatus> {
    status.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct Output {
    sink: Box<dyn Fn(Vec<GameEvent>)>,
    status: Arc<Mutex<GameStatus>>,
    /// The ambient light also runs outside games.
    always: Cell<bool>,
    /// Last colour sent, while it is still in use.
    ambient: Cell<Option<[u8; 3]>>,
}

impl Output {
    pub(crate) fn new(sink: Box<dyn Fn(Vec<GameEvent>)>, status: Arc<Mutex<GameStatus>>) -> Self {
        Self {
            sink,
            status,
            always: Cell::new(false),
            ambient: Cell::new(None),
        }
    }

    fn emit(&self, event: GameEvent) {
        let handover = matches!(event, GameEvent::GameStarted(_) | GameEvent::GameStopped);
        let mut events = vec![event];
        if handover {
            // The event clears the colour. The next capture continues it without a gap.
            let kept = self.ambient.take().filter(|_| self.always.get());
            self.ambient.set(kept);
            events.extend(kept.map(GameEvent::Ambient));
        }
        (self.sink)(events);
    }

    pub(crate) fn ambient(&self, color: [u8; 3]) {
        let moved = |old: [u8; 3]| (0..3).any(|i| old[i].abs_diff(color[i]) > 1);
        if self.ambient.get().is_none_or(moved) {
            self.ambient.set(Some(color));
            (self.sink)(vec![GameEvent::Ambient(color)]);
        }
    }

    /// Gives the light back outside games.
    pub(crate) fn release_ambient(&self) {
        self.clear_ambient(|| vec![GameEvent::GameStopped]);
    }

    /// Only a game that starts or stops clears the colour, so `events` must begin with one.
    fn clear_ambient(&self, events: impl FnOnce() -> Vec<GameEvent>) {
        if self.ambient.take().is_some() {
            (self.sink)(events());
        }
    }

    pub(crate) fn status(&self, change: impl FnOnce(&mut GameStatus)) {
        change(&mut lock(&self.status));
    }
}

struct Worker {
    out: Output,
    commands: SyncSender<Command>,
    config: GameConfig,
    cs2: Option<(Cs2Config, Cs2Server)>,
    /// When to try again to open the port for CS2, while it is wanted but taken.
    cs2_again: Option<Instant>,
    session: Option<Session>,
    desktop: Option<Desktop>,
    last_picture: Option<Image>,
    _display: DisplayWatch,
    /// Look once for a game that is open behind other windows.
    search: bool,
}

impl Worker {
    fn new(
        sink: Box<dyn Fn(Vec<GameEvent>)>,
        status: Arc<Mutex<GameStatus>>,
        commands: SyncSender<Command>,
    ) -> Self {
        Self {
            out: Output::new(sink, status),
            commands,
            config: GameConfig::default(),
            cs2: None,
            cs2_again: None,
            session: None,
            desktop: None,
            last_picture: None,
            _display: DisplayWatch::start(),
            search: false,
        }
    }

    fn run(mut self, config: GameConfig, inbox: &Receiver<Command>) {
        self.configure(config);
        let mut check_at = Instant::now();
        loop {
            let ticks = [
                self.session.as_ref().map(|s| s.next_tick),
                self.desktop.as_ref().and_then(Desktop::due),
                self.config.enabled.then_some(check_at),
                self.cs2_again,
            ];
            let due = ticks.into_iter().flatten().min();
            let command = match due {
                Some(at) => inbox.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match command {
                Ok(Command::Config(config)) => {
                    self.configure(*config);
                    check_at = Instant::now();
                }
                Ok(Command::Grab(reply)) => {
                    // The caller may have given up waiting.
                    let _ = reply.try_send(self.grab());
                }
                Ok(Command::Test(reaction)) => self.out.emit(GameEvent::Test(reaction)),
                Ok(Command::Cs2(payload)) => {
                    if let Some(s) = self.session.as_mut().filter(|s| s.info.exe == "cs2.exe") {
                        s.telemetry(payload, &self.out);
                    }
                }
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if !self.config.enabled {
                continue;
            }
            self.retry_cs2(Instant::now());
            if Instant::now() >= check_at {
                check_at = Instant::now() + FOREGROUND_EVERY;
                self.check_windows();
                if let Some(d) = &mut self.desktop {
                    d.check(Instant::now(), &self.out);
                }
            }
            if let Some(s) = &mut self.session
                && Instant::now() >= s.next_tick
            {
                s.tick(&self.config, &self.out);
            }
            self.sync_desktop();
            let now = Instant::now();
            if let Some(d) = &mut self.desktop
                && d.due().is_some_and(|t| now >= t)
            {
                d.tick(self.config.capture_hz, now, &self.out);
            }
        }
        self.end_session();
    }

    fn configure(&mut self, mut config: GameConfig) {
        config.capture_hz = config.capture_hz.clamp(5, 20);
        config.profiles.truncate(MAX_PROFILES);
        config.excluded.truncate(MAX_PROFILES);
        let wanted = (config.enabled && config.cs2.enabled).then(|| config.cs2.clone());
        let changed = self.cs2.as_ref().map(|(running, _)| running) != wanted.as_ref();
        if changed || (wanted.is_none() && self.cs2_again.is_some()) {
            // The old server must free its port first.
            self.cs2 = None;
            self.start_cs2(wanted);
        }
        self.config = config;
        let always = self.config.enabled && self.config.ambient && self.config.ambient_always;
        self.out.always.set(always);
        if !always && self.desktop.is_some() {
            self.out.release_ambient();
        }
        self.sync_desktop();
        if !self.config.enabled {
            self.end_session();
        } else if let Some(session) = &mut self.session {
            session.configure(&self.config, &self.out);
        } else {
            self.search = true;
        }
    }

    /// Listens for CS2 as `wanted`, or not at all, and tells the status what came of it.
    fn start_cs2(&mut self, wanted: Option<Cs2Config>) {
        let mut error = None;
        self.cs2_again = None;
        if let Some(cs2) = wanted {
            let commands = self.commands.clone();
            // A payload dropped on a full queue is repeated by the next one. Blocking here
            // could deadlock with the join when the server stops.
            let started = Cs2Server::start(&cs2, move |payload| {
                let _ = commands.try_send(Command::Cs2(payload));
            });
            match started {
                Ok(server) => self.cs2 = Some((cs2, server)),
                Err(e) => {
                    error = Some(e.to_string());
                    self.cs2_again = Some(Instant::now() + CS2_AGAIN);
                }
            }
        }
        let listening = self.cs2.is_some();
        self.out
            .status(|s| (s.cs2_listening, s.cs2_error) = (listening, error));
    }

    /// Tries the port again once it is time: the user is told to close what holds it, and
    /// nothing says when that is done.
    fn retry_cs2(&mut self, now: Instant) {
        if self.cs2_again.is_some_and(|at| now >= at) {
            self.start_cs2(Some(self.config.cs2.clone()));
        }
    }

    /// The whole monitor is watched only while no game owns the light.
    fn sync_desktop(&mut self) {
        let wanted = self.out.always.get() && self.session.as_ref().is_none_or(|s| s.released);
        if wanted != self.desktop.is_some() {
            self.out
                .status(|s| s.desktop = wanted.then_some(CaptureState::Idle));
            self.desktop = wanted.then(|| {
                let now = Instant::now();
                let mut desktop = Desktop::new(now);
                // Nothing may be captured before it is known that somebody can see the screen.
                desktop.check(now, &self.out);
                desktop
            });
        }
    }

    /// Follows the game through focus changes. Only its own window ends the session, or another
    /// game in front.
    fn check_windows(&mut self) {
        let GameConfig {
            profiles, excluded, ..
        } = &self.config;
        let named = |w: Window| foreground::classify(&w, profiles, excluded).map(|info| (w, info));
        let mut front = foreground::current().and_then(named);
        if let Some(s) = &mut self.session {
            let own = foreground::describe(s.window.hwnd)
                .and_then(named)
                .filter(|(_, info)| info.exe == s.info.exe);
            // An unlisted program that fills another monitor may be no game at all.
            front = front.filter(|(w, _)| {
                own.is_none()
                    || w.hwnd != s.window.hwnd
                        && (s.covered.is_some()
                            || foreground::is_listed(w, profiles)
                            || !foreground::is_listed(&s.window, profiles))
            });
            if let (Some((window, _)), None) = (own, &front) {
                s.window = window;
                s.away = desktop::is_away();
                s.place(&self.config, &self.out);
                return;
            }
        }
        if front.is_none() && std::mem::take(&mut self.search) {
            front = foreground::find_running(profiles, excluded);
        }
        self.end_session();
        if let Some((window, info)) = front {
            self.search = false;
            self.out.status(|s| s.game = Some(info.clone()));
            self.out.emit(GameEvent::GameStarted(info.clone()));
            let mut session = Session::new(window, info);
            session.away = desktop::is_away();
            session.configure(&self.config, &self.out);
            self.session = Some(session);
        }
    }

    /// Releases every capture object.
    fn end_session(&mut self) {
        let Some(mut session) = self.session.take() else {
            return;
        };
        // A picture of an earlier game would be calibrated for the wrong one.
        self.last_picture = session.picture().and_then(Result::ok);
        self.out.status(|s| {
            *s = GameStatus {
                cs2_listening: s.cs2_listening,
                cs2_error: s.cs2_error.take(),
                desktop: s.desktop.take(),
                ..GameStatus::default()
            }
        });
        self.out.emit(GameEvent::GameStopped);
    }

    fn grab(&mut self) -> Result<Image, GrabError> {
        match self.session.as_mut().and_then(Session::picture) {
            Some(picture) => picture.map_err(|e| GrabError::Capture(e.message())),
            None => self.last_picture.clone().ok_or(GrabError::NoPicture),
        }
    }
}

/// Everything that belongs to one game window and is dropped with it.
struct Session {
    window: Window,
    info: GameInfo,
    region: Option<HealthRegion>,
    /// `region` is the built-in one.
    preset: bool,
    /// Since when another window is on top, and since when it is gone again.
    covered: Option<Instant>,
    clear: Option<Instant>,
    /// The lock screen or a dark display hides the game without covering its window.
    away: bool,
    /// The game was covered for so long that the light was given back.
    released: bool,
    /// The game has shown something other than black, so its picture is not protected.
    pictured: bool,
    next_tick: Instant,
    last_tick: Instant,

    screen: Screen,
    /// Picture from before the release, for the calibration screen.
    kept: Option<Image>,
    /// When to renew the picture that only the calibration screen needs.
    keep_at: Instant,
    /// Set when settings changed while the screen may stand still.
    reanalyse: bool,

    telemetry: Cs2State,
    telemetry_at: Option<Instant>,

    tracker: HealthTracker,
    bar: Option<f32>,
    /// Whether `bar` comes from a picture not yet fed to the tracker.
    bar_fresh: bool,
    number_crop: Option<Image>,
    /// Health in points, as read from `number_crop`.
    number: Option<f32>,
    number_at: Instant,

    /// Only in Valorant.
    hud: Option<Hud>,
    watch_at: Instant,

    gate: VignetteGate,
    redness: (f32, f32),
    cue: bool,

    settle: SettleDetector,
    toast_at: Instant,
    ocr: Option<Ocr>,
    ocr_failed: bool,

    log: Option<LogTail>,
    log_at: Instant,
    picker: AmbientPicker,
}

impl Session {
    fn new(window: Window, info: GameInfo) -> Self {
        let now = Instant::now();
        Self {
            window,
            info,
            region: None,
            preset: false,
            // The window the game replaced may still be fading out.
            covered: Some(now),
            clear: None,
            away: false,
            released: false,
            pictured: false,
            next_tick: now,
            last_tick: now,
            screen: Screen::default(),
            kept: None,
            keep_at: now,
            reanalyse: false,
            telemetry: Cs2State::default(),
            telemetry_at: None,
            tracker: HealthTracker::default(),
            bar: None,
            bar_fresh: false,
            number_crop: None,
            number: None,
            number_at: now,
            hud: None,
            watch_at: now,
            gate: VignetteGate::default(),
            redness: (0.0, 0.0),
            cue: false,
            settle: SettleDetector::default(),
            toast_at: now,
            ocr: None,
            ocr_failed: false,
            log: None,
            log_at: now,
            picker: AmbientPicker::default(),
        }
    }

    fn configure(&mut self, config: &GameConfig, out: &Output) {
        self.place(config, out);
        self.reanalyse = true;
        self.log = None;
        self.log_at = Instant::now();
        self.next_tick = Instant::now();
        out.status(|s| s.minecraft_error = None);
    }

    /// Chooses where health is read: the user's mark, else the built-in place, which depends on
    /// the window size.
    fn place(&mut self, config: &GameConfig, out: &Output) {
        let Some(area) = foreground::client_rect(self.window.hwnd) else {
            return;
        };
        let wanted = foreground::find_profile(&config.profiles, &self.info.exe)
            .and_then(|p| p.health.clone());
        let error = wanted.as_ref().and_then(region_problem);
        let own = wanted.filter(|_| error.is_none());
        self.preset = own.is_none();
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let size = (width, height);
        if self.info.exe == valorant::EXE && self.hud.as_ref().is_none_or(|h| h.size() != size) {
            let old = self.hud.replace(Hud::new(size));
            if let Some(event) = old.and_then(|mut h| h.stop()) {
                out.emit(event);
            }
        }
        let region = own.or_else(|| games::preset(&self.info.exe, width, height));
        if region != self.region {
            if self.tracker.stable().is_some() {
                out.emit(GameEvent::Health(None));
            }
            self.region = region;
            self.tracker = HealthTracker::default();
            (self.bar, self.number, self.number_crop) = (None, None, None);
            out.status(|s| s.health_points = None);
        }
        out.status(|s| s.region_error = error.map(str::to_owned));
    }

    /// Whether the game is what the screen shows. While it is not, the state is held briefly and
    /// then given back; the last picture stays for the calibration screen.
    fn is_visible(&mut self, now: Instant, out: &Output) -> bool {
        let region = self.region.as_ref().map(|r| r.rect);
        if self.away || !foreground::is_uncovered(self.window.hwnd, region) {
            self.clear = None;
            let since = *self.covered.get_or_insert(now);
            self.next_tick = now + COVERED_EVERY;
            out.status(|s| s.capture = CaptureState::Covered);
            if !self.released && now - since >= COVERED_HOLD {
                self.release(out);
            }
            return false;
        }
        if self.covered.is_some() {
            let clear = *self.clear.get_or_insert(now);
            if now - clear < CLEAR_FOR {
                self.next_tick = clear + CLEAR_FOR;
                return false;
            }
            (self.covered, self.clear) = (None, None);
            if std::mem::take(&mut self.released) {
                out.emit(GameEvent::GameStarted(self.info.clone()));
                // The capture of the desktop must close before the same monitor is opened.
                self.next_tick = now;
                return false;
            }
        }
        true
    }

    /// Closes the capture too, as the desktop may need the same monitor.
    fn release(&mut self, out: &Output) {
        let kept = self.picture().and_then(Result::ok);
        let fresh = Session::new(self.window.clone(), self.info.clone());
        let old = std::mem::replace(self, fresh);
        self.released = true;
        // Or a return at low health would learn the red edges as normal.
        self.gate = old.gate;
        self.gate.pause();
        (self.covered, self.away) = (old.covered, old.away);
        self.pictured = old.pictured;
        self.next_tick = old.next_tick;
        (self.region, self.preset) = (old.region, old.preset);
        self.hud = old.hud.map(|h| Hud::new(h.size()));
        (self.kept, self.ocr, self.ocr_failed) = (kept, old.ocr, old.ocr_failed);
        out.status(|s| (s.health_points, s.spectating) = (None, false));
        out.emit(GameEvent::GameStopped);
    }

    fn is_minecraft_java(&self) -> bool {
        matches!(self.info.exe.as_str(), "javaw.exe" | "java.exe")
    }

    fn telemetry(&mut self, payload: Payload, out: &Output) {
        if self.released {
            return;
        }
        if self.telemetry_at.is_none() && self.tracker.stable().is_some() {
            self.tracker = HealthTracker::default();
            out.status(|s| s.health_points = None);
            out.emit(GameEvent::Health(None));
        }
        self.telemetry_at = Some(Instant::now());
        self.telemetry
            .apply(payload)
            .into_iter()
            .for_each(|e| out.emit(e));
    }

    fn tick(&mut self, config: &GameConfig, out: &Output) {
        let now = Instant::now();
        if !self.is_visible(now, out) {
            return;
        }
        let dt = (now - self.last_tick).min(Duration::from_secs(1));
        self.last_tick = now;

        if self.telemetry_at.is_some_and(|t| now - t > HEARTBEAT * 3) {
            self.telemetry_at = None;
            self.telemetry = Cs2State::default();
            out.emit(GameEvent::Health(None));
        }
        let source = match (&self.region, self.telemetry_at) {
            (_, Some(_)) => HealthSource::Telemetry,
            (Some(_), None) if self.preset => HealthSource::Preset,
            (Some(_), None) => HealthSource::Region,
            (None, None) if config.vignette => HealthSource::Vignette,
            _ => HealthSource::None,
        };
        // Minecraft shows no toast in the probed corner; its log is exact.
        let toasts = config.achievements && !self.is_minecraft_java();
        if config.achievements && self.is_minecraft_java() && now >= self.log_at {
            self.poll_log(config, now, out);
        }

        let ambient = config.ambient || config.valorant_scene && self.info.exe == valorant::EXE;
        let hud = config.hud && self.hud.is_some();
        let needs_screen = ambient
            || toasts
            || hud
            || !matches!(source, HealthSource::Telemetry | HealthSource::None);
        self.next_tick = now
            + if needs_screen {
                Duration::from_secs(1) / u32::from(config.capture_hz)
            } else {
                LOG_EVERY
            };
        let (mut fresh, mut long_black) = (false, false);
        if !needs_screen && source == HealthSource::Telemetry {
            // With its small picture, which would be old when the screen is needed again.
            self.screen = Screen::default();
            out.status(|s| s.capture = CaptureState::Idle);
        } else if needs_screen || now >= self.keep_at {
            let area = foreground::client_rect(self.window.hwnd);
            if let Some((new, state)) = self.screen.sample(self.window.monitor, area, now) {
                fresh = new;
                let state = self.judge(fresh, state);
                long_black = state == CaptureState::Black;
                if fresh {
                    self.kept = None;
                }
                out.status(|s| s.capture = state);
            }
            if !needs_screen && self.screen.capture.is_some() {
                self.keep_at = now + KEEP_PICTURE_EVERY;
            }
        }
        out.status(|s| s.health_source = source);
        let black = self.screen.is_dark();
        if ambient {
            self.ambient_without_picture(long_black, out);
        }
        if (fresh || self.reanalyse) && !black {
            self.reanalyse = false;
            self.analyse(ambient, out);
        }
        match source {
            HealthSource::Region | HealthSource::Preset => {
                if black || !self.is_spectating(now, out) {
                    self.feed_region(black, now, out);
                }
            }
            HealthSource::Vignette if !black => {
                if let Some(on) = self.gate.feed(self.redness.0, self.redness.1, dt) {
                    self.set_cue(on, out);
                }
            }
            // Also without a usable picture: an old cue must not linger.
            _ => {
                self.gate.pause();
                self.set_cue(false, out);
            }
        }
        if hud && !black {
            self.read_hud(now, out);
        } else if let Some(event) = self.hud.as_mut().filter(|_| !hud).and_then(Hud::stop) {
            out.emit(event);
        }
        if toasts
            && !black
            && let Some(thumb) = &self.screen.thumb
            && self
                .settle
                .feed(thumb.crop(TOAST_PROBE), dt, now >= self.toast_at)
        {
            self.read_toast(now, out);
        }
    }

    /// Announces the game again with what is known about it.
    /// shortcut: a death glow ends and a bomb starts over, until an event clears only the colour.
    fn state(&self) -> Vec<GameEvent> {
        let health = match self.telemetry_at {
            Some(_) => self.telemetry.health(),
            None => self.tracker.stable(),
        };
        let mut events = vec![
            GameEvent::GameStarted(self.info.clone()),
            GameEvent::Health(health),
            GameEvent::LowHealthCue(self.cue),
        ];
        if self.telemetry.bomb_is_planted() {
            events.push(GameEvent::BombPlanted);
        }
        events
    }

    fn set_cue(&mut self, on: bool, out: &Output) {
        if self.cue != on {
            self.cue = on;
            out.emit(GameEvent::LowHealthCue(on));
        }
    }

    /// Lasting black means a protected picture only in a game that never showed anything else.
    fn judge(&mut self, fresh: bool, state: CaptureState) -> CaptureState {
        self.pictured |= fresh && self.screen.thumb.as_ref().is_some_and(|t| !t.is_black());
        if self.pictured && state == CaptureState::Black {
            CaptureState::Running
        } else {
            state
        }
    }

    /// A cut to black or a loading screen darkens the light. It is given back while the picture
    /// seems protected, like outside games, and when the capture fails.
    fn ambient_without_picture(&self, long_black: bool, out: &Output) {
        if long_black || self.screen.keeps_failing() {
            out.clear_ambient(|| self.state());
        } else if self.screen.thumb.as_ref().is_some_and(Image::is_black) {
            out.ambient([0; 3]);
        }
    }

    fn analyse(&mut self, ambient: bool, out: &Output) {
        let Some(thumb) = &self.screen.thumb else {
            return;
        };
        self.redness = vision::edge_and_center_redness(thumb);
        if ambient {
            out.ambient(self.picker.pick(thumb));
        }
        if let (Some(HealthRegion { rect, kind }), Some(capture)) =
            (&self.region, &mut self.screen.capture)
            && let RegionKind::Bar {
                direction,
                colors,
                full,
                track,
            } = kind
        {
            // A failed read counts as unknown; the next sample reports a lost device.
            self.bar = capture
                .read(*rect, 1024)
                .ok()
                .and_then(|crop| vision::read_bar(&crop, *direction, colors, *full, *track));
            self.bar_fresh = true;
        }
    }

    fn feed_region(&mut self, black: bool, now: Instant, out: &Output) {
        let Some(region) = &self.region else { return };
        let (rect, max, tracked) = match region.kind {
            RegionKind::Number { max } => (region.rect, Some(max), false),
            RegionKind::Bar { track, .. } => (region.rect, None, track.is_some()),
        };
        let before = self.tracker.stable();
        let changed = match max {
            _ if black => self.tracker.feed(None, now),
            // Each picture counts once, so a held reading cannot repeat itself into a death.
            None if tracked => {
                if !std::mem::take(&mut self.bar_fresh) {
                    return;
                }
                let sample = vision::believe_empty(self.bar, before);
                self.tracker.feed(sample, now)
            }
            None => self.tracker.feed(self.bar, now),
            Some(max) => {
                if now < self.number_at {
                    return;
                }
                self.number_at = now + NUMBER_EVERY;
                self.read_number(rect, max, out);
                self.tracker.feed_points(self.number, max, now)
            }
        };
        if let Some(health) = changed {
            let read = max.zip(health).map(|(max, h)| (h * max).round() as u32);
            out.status(|s| s.health_points = read);
            if health == Some(0.0) && before.is_some() {
                out.emit(GameEvent::Death);
            }
            out.emit(GameEvent::Health(health));
        }
    }

    fn read_number(&mut self, rect: Region, max: f32, out: &Output) {
        let Some(crop) = self
            .screen
            .capture
            .as_mut()
            .and_then(|c| c.read(rect, 512).ok())
        else {
            self.number = None;
            return;
        };
        let changed = self
            .number_crop
            .as_ref()
            .is_none_or(|old| vision::changed_fraction(old, &crop) > 0.01);
        if changed {
            let reading = self.recognise(out, |ocr| ocr.read_number(&crop, max));
            self.number = match reading {
                Some(NumberReading::Value(points)) => Some(points),
                _ => None,
            };
            self.number_crop = Some(crop);
        }
    }

    /// Whether the health on the screen is that of a watched team mate. It is never read then, and
    /// what was read before is forgotten, so that no change between the two players counts.
    fn is_spectating(&mut self, now: Instant, out: &Output) -> bool {
        let Some(mut hud) = self.hud.take() else {
            return false;
        };
        if now >= self.watch_at {
            self.watch_at = now + NUMBER_EVERY;
            let health = self.number.or(self.bar).is_some();
            let died = hud.watch(&mut SessionEyes(self, out), health);
            let watching = hud.is_watching();
            if died.is_some() || watching {
                (self.number, self.number_crop, self.bar) = (None, None, None);
                let known = self.tracker.stable().is_some();
                self.tracker = HealthTracker::default();
                out.status(|s| s.health_points = None);
                died.into_iter().for_each(|e| out.emit(e));
                if known {
                    out.emit(GameEvent::Health(None));
                }
            }
            out.status(|s| s.spectating = watching);
        }
        let watching = hud.is_watching();
        self.hud = Some(hud);
        watching
    }

    fn read_hud(&mut self, now: Instant, out: &Output) {
        let Some(mut hud) = self.hud.take() else {
            return;
        };
        let (health, stable) = (self.number.or(self.bar), self.tracker.stable());
        let events = hud.tick(&mut SessionEyes(self, out), health, stable, now);
        self.hud = Some(hud);
        events.into_iter().for_each(|e| out.emit(e));
    }

    fn read_toast(&mut self, now: Instant, out: &Output) {
        self.toast_at = now + TOAST_EVERY;
        let Some(crop) = self
            .screen
            .capture
            .as_mut()
            .and_then(|c| c.read(TOAST_TEXT, 1024).ok())
        else {
            return;
        };
        if self
            .recognise(out, |ocr| ocr.read(&crop))
            .is_some_and(|t| vision::is_achievement_text(&t))
        {
            self.toast_at = now + TOAST_COOLDOWN;
            out.emit(GameEvent::Achievement);
        }
    }

    fn recognise<T>(
        &mut self,
        out: &Output,
        read: impl FnOnce(&Ocr) -> windows::core::Result<T>,
    ) -> Option<T> {
        if self.ocr_failed {
            return None;
        }
        let result = match &self.ocr {
            Some(ocr) => read(ocr),
            None => Ocr::new().and_then(|ocr| read(self.ocr.insert(ocr))),
        };
        result
            .inspect_err(|e| {
                self.ocr_failed = true;
                out.status(|s| s.ocr_error = Some(e.message()));
            })
            .ok()
    }

    fn poll_log(&mut self, config: &GameConfig, now: Instant, out: &Output) {
        let result = match &mut self.log {
            Some(log) => log.poll(),
            none => match config
                .minecraft_log
                .clone()
                .or_else(minecraft::default_log_path)
            {
                Some(path) => LogTail::open(&path).map(|log| {
                    *none = Some(log);
                    0
                }),
                None => Err(std::io::ErrorKind::NotFound.into()),
            },
        };
        self.log_at = now + if result.is_ok() { LOG_EVERY } else { LOG_RETRY };
        match result {
            Ok(count) => {
                // Several unlocks within a second are one glow.
                if count > 0 {
                    out.emit(GameEvent::Achievement);
                }
                out.status(|s| s.minecraft_error = None);
            }
            Err(e) => {
                self.log = None;
                out.status(|s| s.minecraft_error = Some(e.to_string()));
            }
        }
    }

    /// `None` when nothing was captured yet.
    fn picture(&mut self) -> Option<windows::core::Result<Image>> {
        match self.screen.capture.as_mut().filter(|c| c.has_picture()) {
            Some(capture) => Some(capture.read(Region::FULL, GRAB_SIDE)),
            None => self.kept.clone().map(Ok),
        }
    }
}

struct SessionEyes<'a>(&'a mut Session, &'a Output);

impl Eyes for SessionEyes<'_> {
    fn crop(&mut self, region: Region, max_side: u32) -> Option<Image> {
        let capture = self.0.screen.capture.as_mut()?;
        capture.read(region, max_side).ok()
    }

    fn number(&mut self, digits: &Digits, max: f32) -> Option<u32> {
        let reading = self.0.recognise(self.1, |ocr| ocr.read_digits(digits, max));
        match reading {
            Some(NumberReading::Value(points)) => Some(points as u32),
            _ => None,
        }
    }

    fn text(&mut self, img: &Image) -> Option<String> {
        self.0.recognise(self.1, |ocr| ocr.read(img))
    }
}

fn region_problem(region: &HealthRegion) -> Option<&'static str> {
    if !region.rect.is_valid() {
        return Some("the region is outside the window");
    }
    match &region.kind {
        RegionKind::Number { .. } if !region.rect.fits_number() => {
            Some("the region is too large for a number")
        }
        RegionKind::Bar { colors, .. } if colors.is_empty() || colors.len() > 8 => {
            Some("the bar needs one to eight colours")
        }
        RegionKind::Bar { full, .. } if !(0.05..=1.0).contains(full) => {
            Some("the full length of the bar is out of range")
        }
        RegionKind::Number { max } if !(1.0..=1_000_000.0).contains(max) => {
            Some("the maximum health is out of range")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_watcher_answers_and_stops() {
        let (tx, rx) = mpsc::channel();
        let config = GameConfig {
            enabled: false,
            ..GameConfig::default()
        };
        let watcher = GameWatcher::spawn(config.clone(), move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
        for reaction in Reaction::ALL {
            watcher.test(reaction);
            let event = rx.recv_timeout(Duration::from_secs(60)).unwrap();
            assert_eq!(event, [GameEvent::Test(reaction)]);
        }
        watcher.update(config);
        assert_eq!(watcher.grab_frame(), Err(GrabError::NoPicture));
        assert_eq!(watcher.status(), GameStatus::default());
        drop(watcher);
        assert!(rx.recv().is_err(), "the sink must be gone after the drop");
    }

    #[test]
    fn cs2_is_heard_once_its_port_is_free_again() {
        let holder = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut config = GameConfig {
            enabled: true,
            ..GameConfig::default()
        };
        config.cs2.enabled = true;
        config.cs2.port = holder.local_addr().unwrap().port();
        config.cs2.token = crate::cs2::new_token().unwrap();
        let mut worker = Worker::new(Box::new(|_| {}), Arc::default(), mpsc::sync_channel(1).0);
        worker.configure(config.clone());
        let status = |w: &Worker| {
            let status = lock(&w.out.status);
            (status.cs2_listening, status.cs2_error.is_some())
        };
        assert_eq!(status(&worker), (false, true));
        let now = Instant::now();
        worker.retry_cs2(now + CS2_AGAIN * 2);
        assert_eq!(status(&worker), (false, true), "still taken");
        drop(holder);
        worker.retry_cs2(now);
        assert_eq!(status(&worker), (false, true), "not asked all the time");
        worker.retry_cs2(now + CS2_AGAIN * 3);
        assert_eq!(status(&worker), (true, false));
        assert!(worker.cs2_again.is_none());
        // Switched off, a port that is taken again is left alone.
        config.cs2.enabled = false;
        worker.configure(config);
        assert_eq!(status(&worker), (false, false));
        assert!(worker.cs2_again.is_none());
    }

    #[test]
    fn bad_regions_are_reported() {
        let rect = Region {
            x: 0.1,
            y: 0.1,
            w: 0.2,
            h: 0.1,
        };
        let number = |rect, max| HealthRegion {
            rect,
            kind: RegionKind::Number { max },
        };
        assert!(region_problem(&number(rect, 100.0)).is_none());
        assert!(region_problem(&number(rect, 0.0)).is_some());
        // Saved by an earlier version: health, shield, ability keys and credits together.
        let saved = Region {
            x: 0.111,
            y: 0.582,
            w: 0.559,
            h: 0.418,
        };
        assert!(region_problem(&number(saved, 100.0)).is_some());
        assert!(region_problem(&number(Region { w: 2.0, ..rect }, 100.0)).is_some());
        let bar = |colors, full| HealthRegion {
            rect,
            kind: RegionKind::Bar {
                direction: Default::default(),
                colors,
                full,
                track: None,
            },
        };
        assert!(region_problem(&bar(vec![[1; 3]], 1.0)).is_none());
        assert!(region_problem(&bar(vec![], 1.0)).is_some());
        assert!(region_problem(&bar(vec![[1; 3]], 0.0)).is_some());
    }

    #[test]
    fn a_covered_game_holds_its_state_then_releases_it_and_returns() {
        use crate::foreground::tests::Popup;
        use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
        let popup = || Popup::new(-30_000, -20_000, 400, 300, WINDOW_EX_STYLE(0));
        let game = popup();
        let (tx, events) = mpsc::channel();
        let out = Output::new(Box::new(move |e| tx.send(e).unwrap()), Arc::default());
        let window = foreground::describe(game.0).unwrap();
        let info = GameInfo {
            exe: "game.exe".into(),
            name: "Game".into(),
            process: Process::default(),
            known: false,
        };
        let mut session = Session::new(window, info.clone());
        let start = Instant::now();
        let mut see = |ms| session.is_visible(start + Duration::from_millis(ms), &out);
        // The window before it fades out first.
        assert!(!see(0) && !see(200) && see(300));

        let browser = popup();
        assert!(!see(1000) && !see(3900));
        assert_eq!(lock(&out.status).capture, CaptureState::Covered);
        assert!(events.try_recv().is_err(), "a short cover changes nothing");
        assert!(!see(4000) && !see(60_000));
        assert_eq!(
            events.try_iter().collect::<Vec<_>>(),
            [[GameEvent::GameStopped]]
        );

        drop(browser);
        // The tick that announces the game does not capture yet.
        assert!(!see(61_000) && !see(61_300) && see(61_400));
        assert_eq!(
            events.try_iter().collect::<Vec<_>>(),
            [[GameEvent::GameStarted(info)]]
        );
    }

    #[test]
    fn a_release_keeps_what_was_learnt_about_the_red_edges() {
        let out = Output::new(Box::new(|_| {}), Arc::default());
        let info = GameInfo {
            exe: "game.exe".into(),
            name: "Game".into(),
            process: Process::default(),
            known: false,
        };
        let popup = crate::foreground::tests::Popup::new(
            -10_000,
            -20_000,
            400,
            300,
            windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(0),
        );
        let mut session = Session::new(foreground::describe(popup.0).unwrap(), info);
        let dt = Duration::from_millis(100);
        for _ in 0..50 {
            session.gate.feed(0.05, 0.0, dt);
        }
        session.release(&out);
        // Coming back hurt, the red edge must not be learnt as normal.
        let cues: Vec<_> = (0..10)
            .filter_map(|_| session.gate.feed(0.5, 0.0, dt))
            .collect();
        assert_eq!(cues, [true]);
    }

    #[test]
    fn the_always_on_colour_survives_a_game_starting_and_ending() {
        let (tx, events) = mpsc::channel();
        let out = Output::new(Box::new(move |e| tx.send(e).unwrap()), Arc::default());
        let seen = || events.try_iter().collect::<Vec<_>>();
        let color = GameEvent::Ambient([200, 90, 20]);
        out.ambient([200, 90, 20]);
        out.ambient([201, 89, 20]);
        assert_eq!(seen().len(), 1, "a change of one is noise");

        out.always.set(true);
        out.emit(GameEvent::GameStopped);
        assert_eq!(seen(), [[GameEvent::GameStopped, color.clone()]], "at once");

        // Only in games: the colour ends with the game.
        out.always.set(false);
        out.emit(GameEvent::GameStopped);
        out.release_ambient();
        assert_eq!(seen(), [[GameEvent::GameStopped]]);
        out.ambient([200, 90, 20]);
        assert_eq!(seen(), [[color]]);
    }

    /// A worker in a game that has `health`, with a green screen before it.
    fn playing(always: bool, health: f32) -> (Worker, Receiver<Vec<GameEvent>>) {
        let (tx, events) = mpsc::channel();
        let sink = Box::new(move |e| tx.send(e).unwrap());
        let mut worker = Worker::new(sink, Arc::default(), mpsc::sync_channel(1).0);
        worker.out.always.set(always);
        worker.out.ambient([0, 200, 40]);
        let info = GameInfo {
            exe: "game.exe".into(),
            name: "Game".into(),
            process: Process::default(),
            known: false,
        };
        worker.out.emit(GameEvent::GameStarted(info.clone()));
        let window = foreground::tests::window("game.exe", "", false);
        let mut session = Session::new(window, info);
        let now = Instant::now();
        session.tracker.feed(Some(health), now);
        session.tracker.feed(Some(health), now);
        session.cue = true;
        worker.session = Some(session);
        worker.out.ambient([0, 200, 40]);
        worker.out.emit(GameEvent::Health(Some(health)));
        worker.out.emit(GameEvent::LowHealthCue(true));
        (worker, events)
    }

    #[test]
    fn a_game_that_closes_at_low_health_leaves_the_base_look_or_the_screen_colour() {
        let mut config = crate::ReactorConfig::default();
        config.ambient.enabled = true;
        for (always, after) in [(false, None), (true, Some([0, 200, 40]))] {
            let (mut worker, events) = playing(always, 0.1);
            let mut reactor = crate::Reactor::new(config.clone());
            let mut now = Instant::now();
            let mut run = |reactor: &mut crate::Reactor| {
                let mut color = None;
                for _ in 0..200 {
                    now += Duration::from_millis(50);
                    color = reactor.tick([20, 60, 200], now);
                }
                color
            };
            let at = Instant::now();
            events
                .try_iter()
                .flatten()
                .for_each(|e| reactor.event(&e, at));
            run(&mut reactor);
            assert_eq!(reactor.leading(), Some(Reaction::Heartbeat));
            worker.end_session();
            events
                .try_iter()
                .flatten()
                .for_each(|e| reactor.event(&e, at));
            assert_eq!(run(&mut reactor), after);
        }
    }

    #[test]
    fn a_capture_that_keeps_failing_ends_the_colour_but_not_the_game() {
        let (mut worker, events) = playing(false, 0.1);
        events.try_iter().for_each(drop);
        let session = worker.session.as_ref().unwrap();
        worker.out.clear_ambient(|| session.state());
        worker.out.clear_ambient(|| session.state());
        assert_eq!(
            events.try_iter().collect::<Vec<_>>(),
            [[
                GameEvent::GameStarted(session.info.clone()),
                GameEvent::Health(Some(0.1)),
                GameEvent::LowHealthCue(true),
            ]]
        );
        worker.end_session();
    }

    #[test]
    fn lasting_black_gives_the_light_back_only_in_a_game_without_a_picture() {
        for pictured in [false, true] {
            let (mut worker, events) = playing(false, 1.0);
            let session = worker.session.as_mut().unwrap();
            let picture = |value| Image {
                width: 2,
                height: 1,
                rgba: [value, value, value, 255].repeat(2),
            };
            if pictured {
                session.screen.thumb = Some(picture(90));
                session.judge(true, CaptureState::Running);
                // Covering the game for a while does not make its picture a protected one.
                session.release(&worker.out);
            }
            session.screen.thumb = Some(picture(0));
            events.try_iter().for_each(drop);
            let mut step = |state| {
                let state = session.judge(true, state);
                session.ambient_without_picture(state == CaptureState::Black, &worker.out);
                (state, events.try_iter().flatten().collect::<Vec<_>>())
            };

            let (_, sent) = step(CaptureState::Running);
            assert!(
                matches!(sent[..], [GameEvent::Ambient([0, 0, 0])]),
                "{sent:?}"
            );
            let (state, sent) = step(CaptureState::Black);
            if pictured {
                assert_eq!(state, CaptureState::Running);
                assert!(sent.is_empty(), "{sent:?}");
            } else {
                assert_eq!(state, CaptureState::Black);
                assert!(matches!(sent[0], GameEvent::GameStarted(_)), "{sent:?}");
            }
            // Later black frames change nothing.
            assert!(step(CaptureState::Black).1.is_empty());
        }
    }
}
