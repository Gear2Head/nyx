//! The engine: one worker thread that owns the links, the base look, the overlay and the schedules.
//!
//! The *base look* is what the user asked for (power, brightness, colour or effect). An *overlay*
//! is a temporary colour from a game or audio reaction. While an overlay is set only its colour is
//! streamed, at the base brightness, which the user can still change; other base changes are
//! remembered and sent when it ends.
//! The way from one look to the next is the business of [`crate::output`].

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub use crate::link::LinkState;
use crate::{
    action::{LightAction, check_actions, effect_swatch},
    ble::{Address, AddressType, BleError, BleEvent, Radio, Sink, Transport},
    color::{Rgb, kelvin_to_rgb, rgb},
    effects::{fade_at, gradient_at},
    link::Link,
    lock,
    output::{Look, Output, Source},
    protocol::{Frame, NameMatch, looks_like_light, match_name},
    schedule::{LocalTime, Schedule, Scheduler},
    store::{KnownDevice, LightState, Settings, Store},
    strip::StripProfile,
    wait::recv_until,
    winrt::WinRt,
};

const SCAN_WINDOW: Duration = Duration::from_secs(12);
/// How long a wanted link waits for a scan to see it: a scan window plus time to start one.
const HUNT_LIMIT: Duration = Duration::from_secs(14);
/// How often a link is redialled while there is no adapter, no access or the radio is off.
/// Nothing reports their return when no radio was ever found.
const RADIO_RECHECK: Duration = Duration::from_secs(60);
/// Tries that keep the usual backoff while no adapter is found, before [`RADIO_RECHECK`].
const QUICK_TRIES: usize = 5;
/// How long a stop waits for the last fade, so the strip is left at the base look.
const DRAIN: Duration = Duration::from_millis(1200);
const MAX_FOUND: usize = 64;
const MAX_PENDING: usize = 256;
/// Shown after an overlay when no base look is known yet.
const DEFAULT_COLOR: Rgb = rgb(255, 180, 90);

/// Who set an overlay. The latest variant that is set wins: game over audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlaySource {
    Audio,
    Game,
    /// Colours that are sent as they are, while the user measures a strip.
    Measure,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineError {
    Invalid(&'static str),
    /// Too many commands are waiting.
    Busy,
    Stopped,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            EngineError::Invalid(text) => text,
            EngineError::Busy => "the engine is busy",
            EngineError::Stopped => "the engine has stopped",
        })
    }
}

impl std::error::Error for EngineError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyOutcome {
    Sent,
    /// A wanted controller is reconnecting; the look is sent when it is back.
    Remembered,
    /// There is no controller. Nothing was changed or sent.
    NoDevice,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundDevice {
    pub address: Address,
    pub address_type: Option<AddressType>,
    pub name: String,
    pub rssi: i16,
    pub support: NameMatch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceStatus {
    pub address: Address,
    pub name: String,
    pub alias: Option<String>,
    pub auto_connect: bool,
    pub state: LinkState,
    pub error: Option<String>,
    pub firmware: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleRun {
    pub name: String,
    /// `None` when the run was skipped because the computer was asleep or off at that time.
    pub outcome: Option<ApplyOutcome>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub radio: Radio,
    pub scanning: bool,
    pub scan_error: Option<String>,
    /// Strongest signal first.
    pub found: Vec<FoundDevice>,
    pub devices: Vec<DeviceStatus>,
    /// Last values this app asked for, never a confirmed hardware state.
    pub light: LightState,
    pub overlay: Option<OverlaySource>,
    pub last_apply: Option<ApplyOutcome>,
    pub last_schedule: Option<ScheduleRun>,
    pub store_error: Option<String>,
}

/// The base look plus what is needed to compute an animation at any moment.
struct Base {
    light: LightState,
    since: Instant,
    fade_from: (Rgb, u8),
    /// Brightness an interrupted fade leaves behind, so it never leaves the light dark.
    rest: u8,
}

impl Base {
    fn seconds(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.since).as_secs_f64()
    }

    fn fade(&self, now: Instant) -> Option<(Rgb, u8, bool)> {
        let Some(LightAction::Fade {
            color,
            brightness,
            seconds,
        }) = self.light.look
        else {
            return None;
        };
        let k = self.seconds(now) / f64::from(seconds);
        let (c, b) = fade_at(self.fade_from, (color, brightness), k);
        Some((c, b, k >= 1.0))
    }

    /// `None` for a hardware effect and while no look is known.
    fn color(&self, now: Instant) -> Option<Rgb> {
        match self.light.look.as_ref()? {
            LightAction::Color { color } => Some(*color),
            LightAction::White { kelvin } => Some(kelvin_to_rgb(*kelvin)),
            LightAction::Gradient {
                colors,
                period_seconds,
                style,
            } => {
                let t = self.seconds(now);
                Some(gradient_at(colors, *period_seconds, *style, t))
            }
            LightAction::Fade { .. } => self.fade(now).map(|(c, ..)| c),
            _ => None,
        }
    }

    /// Ends a fade where it is now. A finished fade keeps its target, an interrupted one the
    /// higher of the level before it and its target.
    fn freeze_fade(&mut self, now: Instant) {
        if let Some((color, brightness, done)) = self.fade(now) {
            self.light.look = Some(LightAction::Color { color });
            self.light.brightness = Some(if done { brightness } else { self.rest });
        }
    }

    /// A fade is stored as its target, since its progress means nothing after a restart.
    fn stored(&self) -> LightState {
        let mut light = self.light.clone();
        if let Some(LightAction::Fade {
            color, brightness, ..
        }) = light.look
        {
            light.look = Some(LightAction::Color { color });
            light.brightness = Some(brightness);
        }
        light
    }
}

struct Shared {
    store: Store,
    base: Mutex<Base>,
    overlays: Mutex<[Option<Rgb>; 3]>,
    /// Brightness that goes with [`OverlaySource::Measure`].
    measure_level: AtomicU8,
    /// What the strip shows now, see [`Handle::shown`].
    shown: Mutex<Option<([u8; 3], Option<u8>)>>,
    /// The strip still fades or glides towards what it should show.
    moving: AtomicBool,
    snapshot: Mutex<Arc<Snapshot>>,
    pending: AtomicUsize,
}

enum Message {
    Apply(Vec<LightAction>),
    Send(Vec<Frame>),
    Scan(bool),
    Connect(Address),
    Disconnect(Address),
    Forget(Address),
    Ble(BleEvent),
    /// Settings or an overlay changed.
    Wake,
    Stop,
}

/// Cheap to clone and usable from any thread. No method waits for the radio; results show up in
/// [`Handle::snapshot`].
#[derive(Clone)]
pub struct Handle {
    queue: Sender<Message>,
    shared: Arc<Shared>,
}

impl Handle {
    fn post(&self, message: Message) -> Result<(), EngineError> {
        if self.shared.pending.load(Ordering::Relaxed) >= MAX_PENDING {
            return Err(EngineError::Busy);
        }
        self.force(message)
    }

    /// For messages that are rare and must not be dropped.
    fn force(&self, message: Message) -> Result<(), EngineError> {
        self.shared.pending.fetch_add(1, Ordering::Relaxed);
        self.queue.send(message).map_err(|_| EngineError::Stopped)
    }

    /// Applies one action to every connected controller. See [`Snapshot::last_apply`].
    pub fn apply(&self, action: LightAction) -> Result<(), EngineError> {
        self.apply_all(vec![action])
    }

    /// Applies the actions of a scene in order.
    pub fn apply_all(&self, actions: Vec<LightAction>) -> Result<(), EngineError> {
        check_actions(&actions).map_err(EngineError::Invalid)?;
        self.post(Message::Apply(actions))
    }

    /// Sends a raw command such as pin order or microphone settings to every connected
    /// controller. It does not become part of the base look.
    pub fn send_frame(&self, frame: Frame) -> Result<(), EngineError> {
        self.post(Message::Send(vec![frame]))
    }

    /// Sets or clears the overlay of one source. Ignored while the user has the light off.
    pub fn set_overlay(
        &self,
        source: OverlaySource,
        color: Option<[u8; 3]>,
    ) -> Result<(), EngineError> {
        let color = color.map(Rgb::from);
        let slot = &mut lock(&self.shared.overlays)[source as usize];
        if *slot == color {
            return Ok(());
        }
        *slot = color;
        self.wake()
    }

    /// Shows a colour and a brightness without any correction, above everything else, so that the
    /// user can measure a strip. `None` gives the light back.
    pub fn measure(&self, color: Option<[u8; 3]>, brightness: u8) -> Result<(), EngineError> {
        let level = &self.shared.measure_level;
        level.store(brightness.min(100), Ordering::Relaxed);
        self.set_overlay(OverlaySource::Measure, color)?;
        self.wake()
    }

    /// Saves what was measured on one strip and uses it at once.
    pub fn set_strip(&self, address: Address, strip: StripProfile) -> Result<(), EngineError> {
        self.change_device(address, |d| d.strip = strip)
    }

    /// The colour one source asks for now.
    pub fn overlay_color(&self, source: OverlaySource) -> Option<[u8; 3]> {
        lock(&self.shared.overlays)[source as usize].map(<[u8; 3]>::from)
    }

    /// The colour the strip shows at this moment, overlays, fades and gradients included, and
    /// its brightness when known. `None` while it is off, plays a hardware effect or is unknown.
    pub fn shown(&self) -> Option<([u8; 3], Option<u8>)> {
        *lock(&self.shared.shown)
    }

    /// Whether the strip still fades or glides towards what it should show, so that a preview
    /// has to keep following [`Handle::shown`].
    pub fn moving(&self) -> bool {
        self.shared.moving.load(Ordering::Relaxed)
    }

    /// The worker re-reads settings and overlays after every message, so a full queue is as good.
    fn wake(&self) -> Result<(), EngineError> {
        match self.post(Message::Wake) {
            Err(EngineError::Busy) => Ok(()),
            other => other,
        }
    }

    /// The colour the base look has right now. `None` for a hardware effect, whose colour only
    /// the controller knows, and while no look is known.
    pub fn base_color(&self) -> Option<[u8; 3]> {
        let color = lock(&self.shared.base).color(Instant::now());
        color.map(<[u8; 3]>::from)
    }

    /// Scans for 12 seconds. The radio is never scanned otherwise.
    pub fn start_scan(&self) -> Result<(), EngineError> {
        self.post(Message::Scan(true))
    }

    pub fn stop_scan(&self) -> Result<(), EngineError> {
        self.post(Message::Scan(false))
    }

    /// Connects a scanned or known device and keeps it connected. The device is remembered once
    /// its capabilities are verified.
    pub fn connect(&self, address: Address) -> Result<(), EngineError> {
        self.post(Message::Connect(address))
    }

    pub fn disconnect(&self, address: Address) -> Result<(), EngineError> {
        self.post(Message::Disconnect(address))
    }

    pub fn forget(&self, address: Address) -> Result<(), EngineError> {
        self.post(Message::Forget(address))
    }

    /// An empty alias restores the advertised name.
    pub fn rename(&self, address: Address, alias: &str) -> Result<(), EngineError> {
        let alias = alias.trim();
        self.change_device(address, |d| {
            d.alias = (!alias.is_empty()).then(|| alias.to_string());
        })
    }

    fn change_device(
        &self,
        address: Address,
        change: impl FnOnce(&mut KnownDevice),
    ) -> Result<(), EngineError> {
        let mut known = false;
        self.update_settings(|s| {
            if let Some(d) = s.devices.iter_mut().find(|d| d.address == address) {
                change(d);
                known = true;
            }
        })?;
        if known {
            Ok(())
        } else {
            Err(EngineError::Invalid("unknown device"))
        }
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        lock(&self.shared.snapshot).clone()
    }

    pub fn settings(&self) -> Settings {
        self.shared.store.get()
    }

    /// Changes settings; an invalid result is refused as a whole. They are saved about a second
    /// later. The base look is changed with [`Handle::apply`], not through `light`.
    /// `f` runs under a lock and must not call the engine.
    pub fn update_settings(&self, f: impl FnOnce(&mut Settings)) -> Result<(), EngineError> {
        self.shared.store.update(f).map_err(EngineError::Invalid)?;
        self.wake()
    }

    /// Adds or replaces a schedule. An enabled controller schedule is also written to the
    /// connected controllers.
    pub fn save_schedule(&self, schedule: Schedule) -> Result<(), EngineError> {
        schedule.validate().map_err(EngineError::Invalid)?;
        let timer = schedule
            .controller_power()
            .filter(|_| schedule.enabled && schedule.on_controller)
            .and_then(|on| Frame::timer(schedule.hour, schedule.minute, on, schedule.weekday_mask));
        self.update_settings(
            |s| match s.schedules.iter_mut().find(|x| x.id == schedule.id) {
                Some(old) => *old = schedule,
                None => s.schedules.push(schedule),
            },
        )?;
        match timer {
            Some(timer) => self.post(Message::Send(vec![Frame::clock(LocalTime::now()), timer])),
            None => Ok(()),
        }
    }

    pub fn remove_schedule(&self, id: &str) -> Result<(), EngineError> {
        self.update_settings(|s| s.schedules.retain(|x| x.id != id))
    }
}

/// Owns the worker thread. Dropping it disconnects, saves and joins, so do not drop it inside the
/// change callback.
pub struct Engine {
    handle: Handle,
    worker: Option<JoinHandle<Result<(), String>>>,
}

impl std::ops::Deref for Engine {
    type Target = Handle;

    fn deref(&self) -> &Handle {
        &self.handle
    }
}

impl Engine {
    /// Starts with Windows Bluetooth and connects the remembered devices. `on_change` runs on the
    /// worker thread after the snapshot changed and must return quickly.
    pub fn start(store: Store, on_change: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        Self::start_with(store, WinRt::new, on_change)
    }

    pub fn start_with<T: Transport>(
        store: Store,
        transport: impl FnOnce(Sink) -> T,
        on_change: impl Fn() + Send + 'static,
    ) -> std::io::Result<Self> {
        let (queue, messages) = channel();
        let light = store.read(|s| {
            let mut light = s.light.clone();
            // The light may have been switched by hand since, so "on" is not assumed.
            light.power = light.power.filter(|on| !on);
            light
        });
        let base = Base {
            light,
            since: Instant::now(),
            fade_from: (DEFAULT_COLOR, 100),
            rest: 100,
        };
        let shared = Arc::new(Shared {
            store,
            base: Mutex::new(base),
            overlays: Mutex::default(),
            measure_level: AtomicU8::new(100),
            shown: Mutex::default(),
            moving: AtomicBool::new(false),
            snapshot: Mutex::default(),
            pending: AtomicUsize::new(0),
        });
        let handle = Handle { queue, shared };
        let events = handle.clone();
        let transport = transport(Arc::new(move |event| {
            // Advertisements repeat, everything else happens once.
            let _ = match event {
                BleEvent::Seen { .. } => events.post(Message::Ble(event)),
                _ => events.force(Message::Ble(event)),
            };
        }));
        let mut core = Core::new(transport, handle.shared.clone(), LocalTime::now);
        core.connect_known(Instant::now());
        core.publish();
        let worker = std::thread::Builder::new()
            .name("lantern-engine".into())
            .spawn(move || core.run(&messages, &on_change))?;
        Ok(Engine {
            handle,
            worker: Some(worker),
        })
    }

    /// Like dropping, but reports whether the settings were saved.
    pub fn shutdown(mut self) -> Result<(), String> {
        self.stop()
    }

    fn stop(&mut self) -> Result<(), String> {
        let Some(worker) = self.worker.take() else {
            return Ok(());
        };
        let _ = self.handle.force(Message::Stop);
        worker
            .join()
            .unwrap_or_else(|_| Err("the engine thread panicked".into()))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Why the radio scans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScanFor {
    /// The user looks for lights; what is seen is listed.
    User,
    /// Only wanted links that Windows could not find are looked for; nothing is listed.
    Saved,
}

/// The worker's state. Time is passed in, so tests need neither threads nor sleeps.
struct Core<T> {
    transport: T,
    shared: Arc<Shared>,
    clock: fn() -> LocalTime,
    links: BTreeMap<Address, Link>,
    attempts: u64,
    radio: Radio,
    scanning: bool,
    /// `None` while no scan is asked for.
    scan_for: Option<ScanFor>,
    scan_until: Option<Instant>,
    scan_error: Option<String>,
    found: Vec<FoundDevice>,
    /// The source of the overlay being streamed now.
    shown: Option<OverlaySource>,
    output: Output,
    /// Something was applied or switched on at the start in this run, so a reconnecting
    /// controller gets the base look.
    applied: bool,
    /// Controllers that were ready at least once in this run.
    started: BTreeSet<Address>,
    /// An overlay was streamed in this run, so the colour on the strip may be ours.
    tinted: bool,
    /// A strip was measured in this run, so its brightness is ours.
    measured: bool,
    scheduler: Scheduler,
    revision: Option<u64>,
    last_apply: Option<ApplyOutcome>,
    last_schedule: Option<ScheduleRun>,
    dirty: bool,
}

impl<T: Transport> Core<T> {
    fn new(transport: T, shared: Arc<Shared>, clock: fn() -> LocalTime) -> Self {
        let mut core = Core {
            transport,
            shared,
            clock,
            links: BTreeMap::new(),
            attempts: 0,
            radio: Radio::Unknown,
            scanning: false,
            scan_for: None,
            scan_until: None,
            scan_error: None,
            found: Vec::new(),
            shown: None,
            output: Output::new(),
            applied: false,
            started: BTreeSet::new(),
            tinted: false,
            measured: false,
            scheduler: Scheduler::default(),
            revision: None,
            last_apply: None,
            last_schedule: None,
            dirty: true,
        };
        // Fades start from the look of the last run, which the strip most likely still shows.
        let now = Instant::now();
        let (look, brightness) = {
            let base = lock(&core.shared.base);
            (core.base_look(&base, now), base.light.brightness)
        };
        core.output.assume(look, brightness, now);
        core
    }

    fn run(mut self, messages: &Receiver<Message>, on_change: &dyn Fn()) -> Result<(), String> {
        let mut stop_at: Option<Instant> = None;
        loop {
            self.poll(Instant::now());
            if let Some(at) = stop_at
                && (Instant::now() >= at
                    || (self.output.resting && self.links.values().all(Link::idle)))
            {
                break;
            }
            if self.publish() {
                on_change();
            }
            let wake = self.next_wake(Instant::now()).into_iter().chain(stop_at);
            let mut next = match recv_until(messages, wake.min()) {
                Ok(message) => Some(message),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            let mut budget = MAX_PENDING;
            while let Some(message) = next {
                self.shared.pending.fetch_sub(1, Ordering::Relaxed);
                if matches!(message, Message::Stop) {
                    stop_at = Some(Instant::now() + DRAIN);
                    self.output.hurry = true;
                }
                self.handle(message, Instant::now());
                budget -= 1;
                next = (budget > 0).then(|| messages.try_recv().ok()).flatten();
            }
        }
        // Closes every connection and joins the transport's threads.
        drop(self.transport);
        self.shared.store.flush()
    }

    fn connect_known(&mut self, now: Instant) {
        let known = self.shared.store.read(|s| s.devices.clone());
        for device in known.into_iter().filter(|d| d.auto_connect) {
            if device.address_type.is_some() {
                self.connect(device.address);
            } else if self.want(device.address) {
                // Windows finds a device by address alone only after a scan has seen it.
                self.hunt(device.address, now);
            }
        }
    }

    fn handle(&mut self, message: Message, now: Instant) {
        self.dirty = true;
        match message {
            Message::Apply(actions) => self.last_apply = Some(self.apply(actions, now)),
            Message::Send(frames) => {
                self.last_apply = Some(self.reach());
                for frame in frames {
                    self.broadcast(frame, now);
                }
            }
            Message::Scan(true) => {
                self.found.clear();
                self.scan_error = None;
                self.scan_until = None;
                self.scan_for = Some(ScanFor::User);
                self.transport.start_scan();
            }
            Message::Scan(false) => self.stop_scan(),
            Message::Connect(address) => self.connect(address),
            Message::Disconnect(address) => {
                self.transport.disconnect(address);
                if let Some(link) = self.links.get_mut(&address) {
                    link.stop(LinkState::Idle, None);
                }
            }
            Message::Forget(address) => {
                self.transport.disconnect(address);
                self.links.remove(&address);
                self.update_store(|s| s.devices.retain(|d| d.address != address));
            }
            Message::Ble(event) => self.on_event(event, now),
            Message::Wake | Message::Stop => {}
        }
    }

    /// The engine only makes valid changes; a full device list is the one way this can fail.
    fn update_store(&mut self, f: impl FnOnce(&mut Settings)) -> bool {
        self.shared.store.update(f).is_ok()
    }

    fn stop_scan(&mut self) {
        self.transport.stop_scan();
        self.scanning = false;
        self.scan_for = None;
        self.scan_until = None;
    }

    fn connect(&mut self, address: Address) {
        if self.want(address) {
            self.stop_scan_for(address);
            self.dial(address);
        }
    }

    /// Dialling stops the scan, unless another wanted link still waits to be seen.
    fn stop_scan_for(&mut self, address: Address) {
        let mut others = self.links.iter().filter(|(a, _)| **a != address);
        if !others.any(|(_, l)| l.hunting) {
            self.stop_scan();
        }
    }

    /// Marks a link as wanted. Returns whether it should be dialled now.
    fn want(&mut self, address: Address) -> bool {
        let found = self.found.iter().find(|f| f.address == address);
        let saved = self.shared.store.read(|s| {
            let mut devices = s.devices.iter();
            let device = devices.find(|d| d.address == address);
            device.map(|d| (d.name.clone(), d.address_type))
        });
        let name = found.map(|f| f.name.clone());
        let Some(name) = name.or_else(|| saved.as_ref().map(|(n, _)| n.clone())) else {
            return false; // Neither scanned nor known, so there is nothing to show an error on.
        };
        let address_type = found
            .and_then(|f| f.address_type)
            .or(saved.and_then(|(_, t)| t));
        let link = self
            .links
            .entry(address)
            .or_insert_with(|| Link::new(name.clone()));
        link.address_type = address_type.or(link.address_type);
        if match_name(&name) != NameMatch::Supported {
            let error = Some("unsupported device name".into());
            link.stop(LinkState::Unsupported, error);
            return false;
        }
        // Ready, or an attempt is already running.
        if link.ready() || (link.wanted && link.attempt != 0) {
            return false;
        }
        link.want();
        true
    }

    fn dial(&mut self, address: Address) {
        self.attempts += 1;
        if let Some(link) = self.links.get_mut(&address) {
            link.dialling(self.attempts);
            let address_type = link.address_type;
            self.transport.connect(address, address_type, self.attempts);
        }
    }

    /// Scans for a wanted link that Windows could not find, so that it is dialled once seen.
    fn hunt(&mut self, address: Address, now: Instant) {
        let Some(link) = self.links.get_mut(&address) else {
            return;
        };
        link.hunt(now + HUNT_LIMIT);
        // A running scan of the user sees the device just as well.
        if self.scan_for.is_none() {
            self.scan_for = Some(ScanFor::Saved);
            self.scan_until = None;
            self.transport.start_scan();
        }
    }

    fn lose(&mut self, address: Address, reason: String, now: Instant) {
        self.transport.disconnect(address);
        if let Some(link) = self.links.get_mut(&address) {
            link.lost(reason, now);
        }
    }

    fn current(&mut self, address: Address, attempt: u64) -> Option<&mut Link> {
        let link = self.links.get_mut(&address)?;
        (link.wanted && link.attempt == attempt).then_some(link)
    }

    fn on_event(&mut self, event: BleEvent, now: Instant) {
        match event {
            BleEvent::Radio(radio) => {
                let unavailable = [Radio::Off, Radio::NoAdapter, Radio::AccessDenied];
                let back = radio == Radio::Ready && unavailable.contains(&self.radio);
                self.radio = radio;
                if back {
                    // Waiting for a retry, for a scan, or for the radio itself.
                    let waiting = |l: &&mut Link| l.wanted && !l.ready() && l.attempt == 0;
                    for link in self.links.values_mut().filter(waiting) {
                        link.retry_at = Some(now);
                    }
                }
            }
            BleEvent::ScanStarted => {
                self.scanning = true;
                self.scan_until = Some(now + SCAN_WINDOW);
            }
            BleEvent::ScanStopped(error) => {
                let background = self.scan_for == Some(ScanFor::Saved);
                self.scanning = false;
                self.scan_for = None;
                self.scan_until = None;
                if let Some(BleError::Radio(radio)) = error {
                    self.radio = radio;
                }
                if !background {
                    self.scan_error = error.map(|e| e.to_string());
                }
            }
            BleEvent::Seen {
                address,
                address_type,
                name,
                rssi,
            } => self.on_seen(address, address_type, &name, rssi),
            BleEvent::Connected {
                address,
                attempt,
                write,
                identity,
            } => {
                let profile = self.profile(address);
                let Some(link) = self.current(address, attempt) else {
                    return;
                };
                let write = write.filter(|w| w.with_response || w.without_response);
                let Some(write) = write else {
                    let error = Some("required write characteristic is missing".into());
                    link.stop(LinkState::Unsupported, error);
                    self.transport.disconnect(address);
                    return;
                };
                link.connected(!write.without_response, identity, profile);
                let name = link.name.clone();
                self.on_ready(address, name, now);
            }
            BleEvent::Lost {
                address,
                attempt,
                error,
            } => {
                let Some(link) = self.current(address, attempt) else {
                    return;
                };
                let unknown = link.address_type.is_none();
                // A light that stays unplugged is not scanned for again and again.
                let hunted = link.hunted;
                // The radio itself said it is off, so it also says when it is back.
                let radio_off = self.radio == Radio::Off;
                self.lose(address, error.to_string(), now);
                match error {
                    // Frequent retries cannot help; the radio coming back retries at once.
                    BleError::Radio(
                        radio @ (Radio::Off | Radio::NoAdapter | Radio::AccessDenied),
                    ) if radio != Radio::Off || radio_off => {
                        // Without an adapter nothing may report its return, and at the start of
                        // the PC it can be seconds late. So the first tries keep the backoff.
                        let soon = radio == Radio::NoAdapter;
                        if let Some(link) = self.links.get_mut(&address)
                            && !(soon && link.tries <= QUICK_TRIES)
                        {
                            link.retry_at = Some(now + RADIO_RECHECK);
                        }
                    }
                    BleError::Radio(_) => {}
                    BleError::Unreachable if unknown || !hunted => self.hunt(address, now),
                    BleError::Unreachable => {}
                    // Windows knew the device, so a new scan would see and dial it at once, over
                    // and over without the backoff.
                    BleError::Other(_) if unknown && !hunted => self.hunt(address, now),
                    BleError::Other(_) => {}
                }
            }
            BleEvent::Written {
                address,
                attempt,
                error,
            } => self.on_written(address, attempt, error, now),
        }
    }

    fn on_written(
        &mut self,
        address: Address,
        attempt: u64,
        error: Option<BleError>,
        now: Instant,
    ) {
        let Some(link) = self.current(address, attempt) else {
            return;
        };
        if !link.written(error) {
            let reason = link.error.clone().unwrap_or_default();
            self.lose(address, reason, now);
        }
    }

    fn on_seen(
        &mut self,
        address: Address,
        address_type: Option<AddressType>,
        name: &str,
        rssi: i16,
    ) {
        let background = self.scan_for == Some(ScanFor::Saved);
        if let Some(link) = self.links.get_mut(&address) {
            link.address_type = address_type.or(link.address_type);
            if link.hunting {
                self.stop_scan_for(address);
                self.dial(address);
            }
        }
        if background {
            return; // The user did not ask for a list.
        }
        if let Some(d) = self.found.iter_mut().find(|d| d.address == address) {
            // Signal strength jitters with every packet; small changes are not worth a redraw.
            if d.rssi.abs_diff(rssi) >= 6 {
                d.rssi = rssi;
            }
            return;
        }
        let name = name.trim_end();
        let support = match_name(name);
        if self.found.len() >= MAX_FOUND
            || (support == NameMatch::Unknown && !looks_like_light(name))
        {
            return;
        }
        self.found.push(FoundDevice {
            address,
            address_type,
            name: name.chars().take(64).collect(),
            rssi,
            support,
        });
    }

    fn on_ready(&mut self, address: Address, name: String, now: Instant) {
        let address_type = self.links.get(&address).and_then(|l| l.address_type);
        let remembered =
            self.update_store(
                |s| match s.devices.iter_mut().find(|d| d.address == address) {
                    Some(d) => d.address_type = address_type.or(d.address_type),
                    None => s.devices.push(KnownDevice {
                        address,
                        name,
                        alias: None,
                        auto_connect: true,
                        strip: StripProfile::default(),
                        address_type,
                    }),
                },
            );
        let mut frames = vec![Frame::clock((self.clock)())];
        let first = self.started.insert(address);
        let wake = first && !self.applied && self.shared.store.read(|s| s.power_on_start);
        if wake {
            // No state readback exists. Power-on is harmless for a light that is already on.
            // It counts as applied, so a strip that loses its supply gets the look again.
            self.applied = true;
            lock(&self.shared.base).light.power = Some(true);
            let light = lock(&self.shared.base).stored();
            self.update_store(|s| s.light = light);
        }
        // The whole look: a strip that lost its supply comes back dark or in its own default.
        if self.applied || self.tinted {
            frames.extend(self.base_frames(now));
        }
        // The only controller has just got the look as a whole.
        if self.links.values().filter(|l| l.ready()).count() == 1 {
            let (look, brightness) = self.look(now);
            self.output.assume(look, brightness, now);
        }
        if let Some(link) = self.links.get_mut(&address) {
            frames.into_iter().for_each(|f| link.show(f, now));
            if !remembered {
                link.error = Some("the device list is full".into());
            }
        }
    }

    fn any_ready(&self) -> bool {
        self.links.values().any(Link::ready)
    }

    fn reach(&self) -> ApplyOutcome {
        if self.any_ready() {
            ApplyOutcome::Sent
        } else if self.links.values().any(|l| l.wanted) {
            ApplyOutcome::Remembered
        } else {
            ApplyOutcome::NoDevice
        }
    }

    fn broadcast(&mut self, frame: Frame, now: Instant) {
        for link in self.links.values_mut().filter(|l| l.ready()) {
            link.show(frame, now);
        }
    }

    /// `None` while strips are measured.
    fn profile(&self, address: Address) -> Option<StripProfile> {
        if self.shown == Some(OverlaySource::Measure) {
            return None;
        }
        let store = &self.shared.store;
        let known = store.read(|s| {
            let mut devices = s.devices.iter();
            devices.find(|d| d.address == address).map(|d| d.strip)
        });
        Some(known.unwrap_or_default())
    }

    fn sync_profiles(&mut self, now: Instant) {
        let addresses: Vec<Address> = self.links.keys().copied().collect();
        for address in addresses {
            let profile = self.profile(address);
            if let Some(link) = self.links.get_mut(&address).filter(|l| l.ready()) {
                link.set_profile(profile, now);
            }
        }
    }

    fn overlay(&self) -> Option<(OverlaySource, Rgb)> {
        if lock(&self.shared.base).light.power == Some(false) {
            return None;
        }
        let slots = lock(&self.shared.overlays);
        use OverlaySource::{Audio, Game, Measure};
        [Measure, Game, Audio]
            .into_iter()
            .find_map(|source| Some((source, slots[source as usize]?)))
    }

    fn base_look(&self, base: &Base, now: Instant) -> Look {
        if base.light.power == Some(false) {
            return Look::Off;
        }
        match &base.light.look {
            Some(LightAction::Effect { effect, speed }) => Look::Effect(effect, *speed),
            look => match base.color(now) {
                Some(color) => Look::Color(
                    color,
                    match look {
                        Some(LightAction::Gradient { .. } | LightAction::Fade { .. }) => {
                            Source::Animation
                        }
                        _ => Source::Solid,
                    },
                ),
                None if self.tinted => Look::Color(DEFAULT_COLOR, Source::Solid),
                None => Look::Unknown,
            },
        }
    }

    /// What the strip should show now, with the base brightness.
    fn look(&self, now: Instant) -> (Look, Option<u8>) {
        let overlay = self.overlay();
        let base = lock(&self.shared.base);
        let look = match overlay {
            Some((source, color)) => Look::Color(color, Source::Overlay(source)),
            // After an overlay the strip shows our colour, so a look stored by an earlier run
            // goes on.
            None if base.light.power.is_some() || self.tinted => self.base_look(&base, now),
            None => Look::Unknown,
        };
        let brightness = match overlay {
            Some((OverlaySource::Measure, _)) => {
                Some(self.shared.measure_level.load(Ordering::Relaxed))
            }
            _ => base.light.brightness.or(self.measured.then_some(100)),
        };
        (look, brightness)
    }

    /// Everything needed to bring a controller to the base look. The colour part is left out
    /// while an overlay covers it.
    fn base_frames(&self, now: Instant) -> Vec<Frame> {
        let overlay = self.overlay().is_some();
        let (_, brightness) = self.look(now);
        let base = lock(&self.shared.base);
        let light = &base.light;
        if light.power == Some(false) {
            return vec![Frame::power(false)];
        }
        let mut frames = Vec::new();
        frames.extend(light.power.map(Frame::power));
        frames.extend(brightness.map(Frame::brightness));
        if overlay {
            return frames;
        }
        match &light.look {
            Some(LightAction::Effect { effect, speed }) => {
                frames.extend([Frame::speed(*speed), Frame::effect(effect)]);
            }
            Some(LightAction::Gradient { .. } | LightAction::Fade { .. }) => {
                frames.extend(base.color(now).map(Frame::color_stream));
            }
            Some(_) => frames.extend(base.color(now).map(Frame::color)),
            None if self.tinted => frames.push(Frame::color(DEFAULT_COLOR)),
            None => {}
        }
        frames
    }

    fn apply(&mut self, actions: Vec<LightAction>, now: Instant) -> ApplyOutcome {
        let outcome = self.reach();
        if outcome == ApplyOutcome::NoDevice {
            return outcome;
        }
        self.applied = true;
        for action in actions {
            self.apply_one(action, now);
        }
        let light = lock(&self.shared.base).stored();
        self.update_store(|s| s.light = light);
        outcome
    }

    fn apply_one(&mut self, action: LightAction, now: Instant) {
        let overlay = self.overlay().is_some();
        let shared = self.shared.clone();
        let mut base = lock(&shared.base);
        let was_on = base.light.power == Some(true);
        match action {
            LightAction::Power { on } => {
                self.output.resend();
                if !on {
                    base.freeze_fade(now);
                }
                if base.light.power != Some(on) {
                    self.output.soften(now);
                }
                base.light.power = Some(on);
                // The light goes off at the end of a fade. If it should be off already, the
                // command may have been lost.
                if on || self.output.is_off() {
                    self.broadcast(Frame::power(on), now);
                }
            }
            LightAction::Brightness { percent } => {
                base.freeze_fade(now);
                base.light.brightness = Some(percent);
            }
            look => {
                if !(was_on && overlay) {
                    self.output.resend();
                }
                if let LightAction::Fade {
                    brightness: target, ..
                } = look
                {
                    let color = match &base.light.look {
                        Some(LightAction::Effect { effect, .. }) => effect_swatch(effect),
                        _ => base.color(now).unwrap_or(DEFAULT_COLOR),
                    };
                    let running = base.fade(now).map(|(_, b, _)| b);
                    let level = running.or(base.light.brightness).unwrap_or(100);
                    base.fade_from = (color, level);
                    base.light.brightness = Some(level);
                    let before = if running.is_some() { base.rest } else { level };
                    base.rest = before.max(target);
                } else {
                    // The output stage eases from the level on show to the one left behind.
                    base.freeze_fade(now);
                }
                if !was_on {
                    self.broadcast(Frame::power(true), now);
                }
                match &look {
                    // Picked colours follow the pointer at once.
                    LightAction::Color { .. } | LightAction::White { .. } if was_on => {}
                    // A new speed needs no fade.
                    LightAction::Effect { effect, .. } if self.output.plays(effect) => {}
                    _ => self.output.soften(now),
                }
                base.light.look = Some(look);
                base.light.power = Some(true);
                base.since = now;
            }
        }
    }

    /// Does everything that is due at `now`.
    fn poll(&mut self, now: Instant) {
        let wall = (self.clock)();
        let revision = self.shared.store.revision();
        if self.revision != Some(revision) {
            self.revision = Some(revision);
            self.dirty = true;
            let store = &self.shared.store;
            store.read(|s| self.scheduler.sync(&s.schedules, wall));
            self.sync_profiles(now);
        }
        for (schedule, missed) in self.scheduler.take_due(wall) {
            self.run_schedule(schedule, missed, now);
        }
        if self.scan_until.is_some_and(|t| now >= t) {
            self.stop_scan();
            self.dirty = true;
        }
        self.poll_look(now);
        self.poll_links(now);
        if self.shared.store.flush_at().is_some_and(|t| now >= t) {
            // A failure is kept in the store and shown in the snapshot.
            let _ = self.shared.store.flush();
            self.dirty = true;
        }
    }

    fn run_schedule(&mut self, schedule: Schedule, missed: bool, now: Instant) {
        self.dirty = true;
        let outcome = (!missed).then(|| self.apply(schedule.actions, now));
        if schedule.weekday_mask == 0 {
            self.update_store(|s| {
                if let Some(s) = s.schedules.iter_mut().find(|s| s.id == schedule.id) {
                    s.enabled = false;
                }
            });
        }
        self.last_schedule = Some(ScheduleRun {
            name: schedule.name,
            outcome,
        });
    }

    fn poll_look(&mut self, now: Instant) {
        let overlay = self.overlay().map(|(source, _)| source);
        if overlay.is_some() && !self.tinted && !self.applied {
            // The strip may have lost the brightness of the last run.
            self.output.resend();
        }
        self.tinted |= overlay.is_some();
        self.dirty |= overlay != self.shown;
        let before = std::mem::replace(&mut self.shown, overlay);
        let measuring = overlay == Some(OverlaySource::Measure);
        self.measured |= measuring;
        if measuring != (before == Some(OverlaySource::Measure)) {
            self.sync_profiles(now);
        }

        let shared = self.shared.clone();
        let mut base = lock(&shared.base);
        if let Some((_, level, done)) = base.fade(now) {
            let on = base.light.power.unwrap_or(self.tinted);
            if done {
                base.freeze_fade(now);
                self.dirty = true;
            } else if overlay.is_none() && on && base.light.brightness != Some(level) {
                base.light.brightness = Some(level);
                self.dirty = true;
            }
        }
        drop(base);

        let (look, brightness) = self.look(now);
        if self.any_ready() {
            let cut_off = look == Look::Off && self.wakes_by_itself();
            for frame in self.output.poll(look, brightness, cut_off, now) {
                self.broadcast(frame, now);
            }
        } else {
            self.output.assume(look, brightness, now);
        }
        *lock(&self.shared.shown) = self.output.shown();
        self.shared
            .moving
            .store(!self.output.resting, Ordering::Relaxed);
    }

    /// Whether a timer on the controller switches the light on without this app. It would come
    /// back as dark as a fade left it.
    fn wakes_by_itself(&self) -> bool {
        self.shared.store.read(|s| {
            s.schedules
                .iter()
                .any(|s| s.enabled && s.on_controller && s.controller_power() == Some(true))
        })
    }

    fn poll_links(&mut self, now: Instant) {
        let addresses: Vec<Address> = self.links.keys().copied().collect();
        for address in addresses {
            let Some(link) = self.links.get_mut(&address) else {
                continue;
            };
            if link.retry_at.is_some_and(|t| now >= t) {
                self.dirty = true;
                self.dial(address);
            } else if link.write_stuck(now) {
                self.dirty = true;
                self.lose(address, "write timed out".into(), now);
            } else if let Some(frame) = link.take(now) {
                let (attempt, with_response) = (link.attempt, link.with_response);
                let sent = self.transport.write(address, frame.bytes(), with_response);
                if let Err(error) = sent {
                    self.dirty = true;
                    self.on_written(address, attempt, Some(error), now);
                }
            }
        }
    }

    fn next_wake(&self, now: Instant) -> Option<Instant> {
        let fade_end = {
            let base = lock(&self.shared.base);
            match base.light.look {
                Some(LightAction::Fade { seconds, .. }) => {
                    Some(base.since + Duration::from_secs(seconds.into()))
                }
                _ => None,
            }
        };
        [
            self.links.values().filter_map(Link::wake).min(),
            self.scheduler.wait((self.clock)()).map(|d| now + d),
            self.shared.store.flush_at(),
            self.scan_until,
            self.output.next,
            fade_end,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Updates the shared snapshot. Returns whether it changed.
    fn publish(&mut self) -> bool {
        if !std::mem::take(&mut self.dirty) {
            return false;
        }
        let known = self.shared.store.read(|s| s.devices.clone());
        let unsaved = self
            .links
            .iter()
            .filter(|(a, _)| !known.iter().any(|d| d.address == **a));
        let unsaved: Vec<KnownDevice> = unsaved
            .map(|(address, link)| KnownDevice {
                address: *address,
                name: link.name.clone(),
                alias: None,
                auto_connect: false,
                strip: StripProfile::default(),
                address_type: None,
            })
            .collect();
        let devices = known.into_iter().chain(unsaved).map(|d| {
            let link = self.links.get(&d.address);
            DeviceStatus {
                address: d.address,
                name: d.name,
                alias: d.alias,
                auto_connect: d.auto_connect,
                state: link.map(|l| l.state).unwrap_or_default(),
                error: link.and_then(|l| l.error.clone()),
                firmware: link.and_then(|l| l.firmware.clone()),
            }
        });
        let devices = devices.collect();
        let mut found = self.found.clone();
        found.sort_by_key(|d| std::cmp::Reverse(d.rssi));
        let next = Snapshot {
            radio: self.radio,
            scanning: self.scanning && self.scan_for != Some(ScanFor::Saved),
            scan_error: self.scan_error.clone(),
            found,
            devices,
            light: lock(&self.shared.base).light.clone(),
            overlay: self.shown,
            last_apply: self.last_apply,
            last_schedule: self.last_schedule.clone(),
            store_error: self.shared.store.error(),
        };
        let mut current = lock(&self.shared.snapshot);
        if **current == next {
            return false;
        }
        *current = Arc::new(next);
        true
    }
}

#[cfg(test)]
mod tests;
