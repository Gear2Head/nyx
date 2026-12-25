//! What Nyx says about the computer. On her own: a slow look at disk space, memory, graphics
//! temperature, battery and internet that warns once when one runs low or is lost, and a welcome
//! with the briefing on the first return of the morning. These wait while Nyx is busy, the computer
//! is locked, a game or a full-screen app is in front, or today's cap is used up. In the quiet hours
//! the warnings wait too, and the welcome is only a written line. Asked by voice: the briefing, the
//! whole status and each value.

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    time::{Duration, Instant},
};

use nyx_light::ui::NyxState;
use serde::{Deserialize, Serialize};
use slint::{Timer, TimerMode};

use crate::{
    agenda,
    command::{self, Outcome},
    island::{self, clock, system::Sampler},
    nvidia,
    settings::{self, HubPrefs},
    speech,
    system::{self, Battery},
    timer, voice, weather,
};

const EVERY: Duration = Duration::from_secs(30);
pub const MAX_PER_DAY: u8 = 10;
const GB: f64 = 1024.0 * 1024.0 * 1024.0;
/// Seconds without input after which the next one is a return.
const AWAY: u32 = 2 * 60 * 60;
/// Seconds that news or a welcome may wait for its moment; after that it is old and is dropped. The
/// other warnings tell what still is so, with the value of the look they are given at.
const HOLD: u32 = 10 * 60;
/// Nyx started at most this many seconds after the user signed in was started by it: the programs
/// that start with Windows come within minutes. Later it is only a restart.
const SIGN_IN: u32 = 10 * 60;
/// Seconds between two inputs that count apart. A knock on the desk is one, and so are the nudges
/// [`command`] sends within its three seconds to bring a window to the front.
const APART: u32 = 5;
/// Seconds between two looks with input that make a user at work. Looks are 30 s apart, so one
/// without input may lie between; a lone nudge has no second one.
const STEADY: u32 = 90;
/// How long the silent welcome stays; no voice calls the eye to it, so longer than it takes to read.
const SILENT: Duration = Duration::from_secs(10);
/// How often the moment for the warning of a copied key is looked for, and how many times.
const KEY_EVERY: Duration = Duration::from_millis(500);
const KEY_WAIT: u32 = 120;
const KEY_COPIED: &str = "Kopyaladığın metin bir anahtara benziyor. Pano geçmişine almadım; \
yapıştırdığın yere dikkat et.";
const ONLINE_AGAIN: &str = "İnternet geri geldi.";

/// The user's choices about warnings, kept in `hub.json`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Alerts {
    pub on: bool,
    pub quiet: bool,
    /// Quiet from this hour up to, not including, `to`; may run over midnight.
    pub from: u8,
    pub to: u8,
    pub per_day: u8,
    /// The briefing unasked on the first return of the morning.
    pub greet: bool,
}

impl Default for Alerts {
    fn default() -> Self {
        Self {
            on: true,
            quiet: true,
            from: 23,
            to: 8,
            per_day: 4,
            greet: true,
        }
    }
}

impl Alerts {
    pub(crate) fn hushed(&self, hour: u32) -> bool {
        let (from, to) = (u32::from(self.from), u32::from(self.to));
        self.quiet
            && if from <= to {
                (from..to).contains(&hour)
            } else {
                hour >= from || hour < to
            }
    }
}

/// A threshold with hysteresis: it trips at `trip` and is ready again only past `clear`. With
/// `trip` below `clear` it watches a value running low.
struct Alarm {
    trip: f64,
    clear: f64,
    tripped: bool,
    told: bool,
}

impl Alarm {
    const fn new(trip: f64, clear: f64) -> Self {
        Self {
            trip,
            clear,
            tripped: false,
            told: false,
        }
    }

    /// Takes one reading; true while a warning is owed. A missing reading changes nothing and
    /// owes nothing.
    fn step(&mut self, value: Option<f64>) -> bool {
        let Some(value) = value.filter(|v| v.is_finite()) else {
            return false;
        };
        let high = self.trip > self.clear;
        if (high && value >= self.trip) || (!high && value <= self.trip) {
            self.tripped = true;
        } else if (high && value <= self.clear) || (!high && value >= self.clear) {
            self.tripped = false;
            self.told = false;
        }
        self.tripped && !self.told
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Reading {
    /// Free bytes on the system drive.
    free: Option<u64>,
    /// Memory in use, in percent.
    ram: Option<f32>,
    /// Graphics temperature in °C.
    heat: Option<u32>,
    battery: Option<Battery>,
    /// Whether the internet can be reached.
    online: Option<bool>,
}

type Day = (i32, u32, u32);

fn day(now: clock::Now) -> Day {
    (now.year, now.month, now.day)
}

/// A day, how many warnings it had, and the day of the last welcome; kept in `hub.json`, so a
/// restart starts neither over. One kept before there was a welcome is dropped, which only starts
/// that day's cap over once.
pub type Count = (Day, u8, Option<Day>);

/// The internet as the user knows it: lost only after two readings in a row without it.
struct Net {
    missed: u8,
    /// When it was last lost or came back, as [`Watcher::at`].
    since: u32,
    /// The user was told it is lost, and not yet that it is back.
    told: bool,
}

impl Net {
    const fn new() -> Self {
        Self {
            missed: 0,
            since: 0,
            told: false,
        }
    }

    /// Takes the reading of the look at `at`; the line owed now, if any. An unknown one changes
    /// and owes nothing.
    fn step(&mut self, online: Option<bool>, at: u32) -> Option<&'static str> {
        let up = online?;
        if up != (self.missed == 0) {
            self.since = at;
        }
        self.missed = if up { 0 } else { self.missed.saturating_add(1) };
        let old = at.saturating_sub(self.since) > HOLD;
        if up && old {
            self.told = false;
        }
        match (self.missed, self.told) {
            (0, true) => Some(ONLINE_AGAIN),
            (2.., false) if !old => Some("İnternet bağlantısı koptu."),
            _ => None,
        }
    }
}

/// Whether the user, back after `away` seconds, is welcomed with the briefing.
fn welcome(away: u32, hour: u32, last: Option<Day>, today: Day, on: bool) -> bool {
    on && away >= AWAY && (5..11).contains(&hour) && last != Some(today)
}

/// Whether the session is taken as unlocked. An unknown one is: else the welcome and every warning
/// would silently never come on a computer that cannot tell, and at worst the lock screen hears a
/// briefing with nothing private in it.
fn open(locked: Option<bool>) -> bool {
    locked != Some(true)
}

/// The places of the two battery alarms.
const EMPTY: usize = 3;
const LOW: usize = 4;

/// What each of the alarms watches.
fn values(reading: Reading) -> [Option<f64>; 5] {
    // On mains it runs low as little as a full one.
    let battery = reading
        .battery
        .map(|b| if b.mains { 100.0 } else { b.percent.into() });
    [
        reading.free.map(|b| b as f64 / GB),
        reading.ram.map(f64::from),
        reading.heat.map(f64::from),
        battery,
        battery,
    ]
}

/// What a look brings.
#[derive(Debug, PartialEq)]
enum Line {
    /// The welcome with the briefing on these values.
    Welcome(Reading),
    /// The welcome in the quiet hours, to be read.
    Silent,
    Warning(String),
}

struct Watcher {
    /// When the look now is, in seconds since Nyx started, sleep included.
    at: u32,
    /// Free GB, used memory percent, °C and the battery's percent, nearly empty and low.
    alarms: [Alarm; 5],
    net: Net,
    /// The last look that saw an input.
    moved: Option<u32>,
    /// The last look that saw the user at work; `None` when there was none since they signed in.
    active: Option<u32>,
    /// The user came back and was not welcomed yet; until when that may still be done.
    back: Option<u32>,
    /// The last look that warned someone there of a nearly empty battery.
    empty: Option<u32>,
    count: Count,
}

impl Watcher {
    const fn new(count: Count) -> Self {
        Self {
            at: 0,
            alarms: [
                Alarm::new(10.0, 15.0),
                Alarm::new(92.0, 85.0),
                Alarm::new(85.0, 78.0),
                Alarm::new(8.0, 30.0),
                Alarm::new(20.0, 30.0),
            ],
            net: Net::new(),
            moved: None,
            active: Some(0),
            back: None,
            empty: None,
            count,
        }
    }

    /// Begins the look at `at`. After a sleep the internet is judged anew, as nothing from before
    /// it is news any more.
    fn look(&mut self, at: u32) {
        if at.saturating_sub(self.at) > HOLD {
            self.net = Net::new();
        }
        self.at = at;
    }

    /// Nyx starts `ago` seconds after the user signed in. Soon after, whoever is first at work was
    /// away long enough; the sign-in alone shows nobody there, as Windows may do it by itself.
    fn start(&mut self, ago: Option<u32>) {
        if ago.is_some_and(|ago| ago <= SIGN_IN) {
            self.active = None;
        }
    }

    /// Whether a line may be given now; a new day starts its count over.
    fn may(&mut self, prefs: Alerts, now: clock::Now, free: bool) -> bool {
        if self.count.0 != day(now) {
            self.count = (day(now), 0, self.count.2);
        }
        free && !prefs.hushed(now.hour) && self.count.1 < prefs.per_day.min(MAX_PER_DAY)
    }

    /// The last look with input, while the next one with input makes the user at work.
    fn lately(&self) -> Option<u32> {
        self.moved
            .filter(|look| self.at.saturating_sub(*look) <= STEADY)
    }

    /// Seconds the user was not at work before the look at `until`.
    fn away(&self, until: u32) -> u32 {
        self.active
            .map_or(AWAY, |active| until.saturating_sub(active))
    }

    fn fits(&self, away: u32, prefs: Alerts, now: clock::Now) -> bool {
        welcome(away, now.hour, self.count.2, day(now), prefs.greet)
    }

    /// Whether a welcome waits, or comes if the input just seen goes on. Its briefing tells what a
    /// warning would, so the warnings wait for it; only a nearly empty battery does not, as who
    /// touches the computer now and then may be expected for hours.
    fn expects(&self, prefs: Alerts, now: clock::Now) -> bool {
        let comes = |look| self.fits(self.away(look), prefs, now);
        self.back.is_some() || self.lately().is_some_and(comes)
    }

    /// Whether to welcome the user now; `moved` says this look saw an input. Only input that goes
    /// on ends an absence, as a single one may be Nyx's own, and only once the session is `open`:
    /// who touches the lock screen is not back before it is unlocked. The quiet hours do not hold
    /// it, as it is only written then, and it counts all the same: it is one more line unasked.
    /// Held while Nyx is not `free`, it is given only soon after an input, never to an empty room,
    /// and dropped after [`HOLD`] or with the morning's end; the day's welcome is then still to
    /// come.
    fn welcomes(
        &mut self,
        moved: bool,
        open: bool,
        prefs: Alerts,
        now: clock::Now,
        free: bool,
    ) -> bool {
        let at = self.at;
        let mut returned = false;
        if moved {
            let first = self.lately();
            self.moved = Some(at);
            if let Some(first) = first
                && open
            {
                returned = self.fits(self.away(first), prefs, now);
                self.active = Some(at);
            }
        }
        let waits = self
            .back
            .filter(|until| at <= *until && self.fits(AWAY, prefs, now));
        self.back = waits.or(returned.then_some(at + HOLD));
        let there = self.lately().is_some();
        let loud = Alerts {
            quiet: false,
            ..prefs
        };
        if self.back.is_none() || !there || !self.may(loud, now, free) {
            return false;
        }
        self.back = None;
        self.count.1 += 1;
        self.count.2 = Some(day(now));
        true
    }

    /// The line of this look, at most one.
    fn tell(
        &mut self,
        moved: bool,
        open: bool,
        reading: Reading,
        prefs: Alerts,
        now: clock::Now,
        free: bool,
    ) -> Option<Line> {
        if !self.welcomes(moved, open, prefs, now, free) {
            return self.step(reading, prefs, now, free).map(Line::Warning);
        }
        Some(if prefs.hushed(now.hour) {
            // The values are not told here, so their warnings stay owed.
            self.step(reading, prefs, now, false);
            Line::Silent
        } else {
            self.briefed(reading);
            let lately = |look| self.at.saturating_sub(look) <= STEADY;
            let warned = self.empty.is_some_and(lately);
            Line::Welcome(Reading {
                battery: reading.battery.filter(|_| !warned),
                ..reading
            })
        })
    }

    /// The welcome's briefing told what `reading` holds, so no warning repeats it.
    fn briefed(&mut self, reading: Reading) {
        for (alarm, value) in self.alarms.iter_mut().zip(values(reading)) {
            alarm.told |= alarm.step(value);
        }
        self.net.step(reading.online, self.at);
        self.net.told |= reading.online == Some(false);
    }

    /// The warning to give now, at most one. `free` is false while Nyx may not speak up.
    fn step(
        &mut self,
        reading: Reading,
        prefs: Alerts,
        now: clock::Now,
        free: bool,
    ) -> Option<String> {
        let waits = self.expects(prefs, now);
        let mut owed = None;
        // Every alarm takes every reading, so one that recovers while waiting is dropped.
        for (i, (alarm, value)) in self.alarms.iter_mut().zip(values(reading)).enumerate() {
            if alarm.step(value) && owed.is_none() && (i == EMPTY || !waits) {
                owed = value.map(|v| (i, v));
            }
        }
        let net = self.net.step(reading.online, self.at);
        let net = net.filter(|_| !waits);
        if (owed.is_none() && net.is_none()) || !self.may(prefs, now, free) {
            return None;
        }
        self.count.1 += 1;
        let Some((i, value)) = owed else {
            self.net.told = !self.net.told;
            return net.map(str::to_owned);
        };
        self.alarms[i].told = true;
        Some(match i {
            0 => format!("Diskte yer azalıyor, {value:.0} gigabayt kaldı."),
            1 => format!("Bellek doluyor, yüzde {value:.0} kullanımda."),
            2 => format!("Ekran kartı ısındı, {value:.0} derece."),
            EMPTY => {
                // Nearly empty says low too.
                self.alarms[LOW].told = true;
                self.empty = self.lately().map(|_| self.at);
                format!("Pil bitmek üzere, yüzde {value:.0}.")
            }
            _ => format!("Pil azalıyor, yüzde {value:.0} kaldı."),
        })
    }
}

struct State {
    prefs: PathBuf,
    sampler: Option<Sampler>,
    watcher: Watcher,
    /// Runs on through sleep.
    started: Instant,
    /// The user's last input as of the last look.
    input: Option<u32>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static TICK: Timer = Timer::default();
    /// Takes the silent welcome away.
    static CLEAR: Timer = Timer::default();
    /// Looks for the moment to warn of a copied key.
    static KEY: Timer = Timer::default();
}

/// Starts the slow look; the choices are read from `prefs` at each one.
pub fn start(prefs: PathBuf) {
    // A sampler that cannot start leaves disk and memory unwatched; the island says why.
    let sampler = Sampler::new().ok();
    let count = HubPrefs::load(&prefs).alerted.unwrap_or_default();
    // Reads the first temperature, so a briefing before the first look has it too.
    nvidia::temperature();
    let mut watcher = Watcher::new(count);
    watcher.start(system::signed_in());
    STATE.set(Some(State {
        prefs,
        sampler,
        watcher,
        started: Instant::now(),
        input: system::last_input(),
    }));
    TICK.with(|t| t.start(TimerMode::Repeated, EVERY, tick));
}

pub fn stop() {
    TICK.with(Timer::stop);
    CLEAR.with(Timer::stop);
    KEY.with(Timer::stop);
    STATE.set(None);
}

fn reading(sampler: Option<&mut Sampler>) -> Reading {
    let (ram, disk) = sampler.map_or((None, None), Sampler::room);
    Reading {
        free: disk.map(|(used, total)| total.saturating_sub(used)),
        ram: island::system::share(ram),
        heat: nvidia::temperature(),
        battery: system::battery(),
        online: system::online(),
    }
}

fn tick() {
    // With neither the island nor the voice, a warning would be lost unseen.
    let open = open(system::locked());
    let free = open
        && (island::enabled() || speech::enabled())
        && !voice::occupied()
        && !voice::game_playing()
        && !island::covered_now();
    // No warning about the machine, so neither its switch, the quiet hours nor the cap hold it.
    let broken = free && settings::take_broken();
    if broken {
        let line = "Ayar dosyası bozuk, varsayılanlar kullanılıyor; eskisi hub.json.bad olarak \
saklanır.";
        voice::why::aside(|| voice::show(NyxState::Error, line, true));
    }
    let free = free && !broken;
    let line = STATE.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        let prefs = HubPrefs::load(&state.prefs).alerts;
        // With the warnings off all is followed the same but not told, so turning them on brings no
        // old news.
        let now = clock::now();
        // In the quiet hours only the island is left to say anything.
        let free = free && prefs.on && (island::enabled() || !prefs.hushed(now.hour));
        state.watcher.look(state.started.elapsed().as_secs() as u32);
        let input = system::last_input();
        let moved = system::away(state.input, input) >= APART;
        state.input = input.or(state.input);
        let reading = reading(state.sampler.as_mut());
        let line = state.watcher.tell(moved, open, reading, prefs, now, free)?;
        Some((line, now, state.watcher.count))
    });
    let Some((line, now, count)) = line else {
        return;
    };
    // Unsaved, the count still holds until Nyx is restarted.
    let _ = island::write(|prefs| prefs.alerted = Some(count));
    match line {
        // Without the weather: nothing goes to the network unasked.
        Line::Welcome(reading) => {
            let line = briefing(now, timer::waiting(), reading);
            // Reminders are private, so only once the lock screen is surely gone.
            if !agenda::used() || system::locked() != Some(false) {
                return voice::why::aside(|| voice::show(NyxState::Happy, &line, true));
            }
            agenda::with_today(move |today| {
                // The user may have asked something meanwhile; it waits for that.
                let line = format!("{line} {today}").trim_end().to_owned();
                voice::timed_result(NyxState::Happy, line);
            });
        }
        Line::Silent => {
            show_silently(&invitation(now.hour, voice::enabled()));
        }
        Line::Warning(line) if line == ONLINE_AGAIN => {
            voice::why::aside(|| voice::show(NyxState::Happy, &line, true))
        }
        Line::Warning(line) => voice::why::aside(|| voice::show(NyxState::Error, &line, true)),
    }
}

/// Whether Nyx may ask something unasked now, under the same rules as a warning; if so it counts as
/// one of today's.
#[cfg_attr(test, expect(dead_code, reason = "the tests answer for it"))]
pub(crate) fn speaks_up() -> bool {
    let free = open(system::locked())
        && !voice::occupied()
        && !voice::game_playing()
        && !island::covered_now();
    let count = STATE.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        let prefs = HubPrefs::load(&state.prefs).alerts;
        let may = prefs.on && state.watcher.may(prefs, clock::now(), free);
        may.then(|| {
            state.watcher.count.1 += 1;
            state.watcher.count
        })
    });
    let Some(count) = count else { return false };
    // Unsaved, the count still holds until Nyx is restarted.
    let _ = island::write(|prefs| prefs.alerted = Some(count));
    true
}

/// Writes `line` on the island for a while. [`voice::show`] speaks every line it takes away again,
/// and one it leaves would keep Nyx occupied for good, so it does not go through there. Returns
/// how long it stays.
pub(crate) fn show_silently(line: &str) -> Duration {
    let stays = SILENT.max(island::reading(line));
    island::voice(NyxState::Happy, line);
    CLEAR.with(|clear| {
        clear.start(TimerMode::Repeated, stays, || {
            // Whatever Nyx does by now has its own line there and ends it itself.
            if !voice::occupied() {
                island::voice(NyxState::Idle, "");
                CLEAR.with(Timer::stop);
            }
        });
    });
    stays
}

/// A copy held a key: says so on the island, never aloud and never with any of it. While Nyx is
/// busy or the island covered it waits, at most [`KEY_WAIT`] looks; a later copy starts them over.
pub fn key_copied() {
    if !alerts().on {
        return;
    }
    let left = Cell::new(KEY_WAIT);
    KEY.with(|key| {
        key.start(TimerMode::Repeated, KEY_EVERY, move || {
            left.set(left.get() - 1);
            let free = !voice::occupied() && !island::covered_now();
            if free {
                show_silently(KEY_COPIED);
            }
            if free || left.get() == 0 {
                KEY.with(Timer::stop);
            }
        });
    });
}

/// The choices as they are kept.
pub fn alerts() -> Alerts {
    STATE.with_borrow(|state| {
        state
            .as_ref()
            .map(|s| HubPrefs::load(&s.prefs).alerts)
            .unwrap_or_default()
    })
}

/// Changes the choices and keeps them.
pub fn change(edit: impl FnOnce(&mut Alerts)) -> Result<(), String> {
    island::write(|prefs| edit(&mut prefs.alerts))
        .map_err(|e| format!("Uyarı ayarı kaydedilemedi ({e})."))
}

#[derive(Debug, PartialEq)]
pub(crate) enum Said {
    Alerts(bool),
    Greet(bool),
    Briefing,
    Status,
    Value(Value),
}

/// One thing the user can ask about the computer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Value {
    Disk,
    Memory,
    Heat,
    Battery,
    Internet,
}

/// `value` in words, or `None` while it is not known; [`command::sentence`] makes it a sentence.
fn known(value: Value, reading: Reading) -> Option<String> {
    Some(match value {
        Value::Disk => format!("diskte {:.0} gigabayt boş", reading.free? as f64 / GB),
        Value::Memory => format!("bellek yüzde {:.0} dolu", reading.ram?),
        Value::Heat => format!("ekran kartı {} derece", reading.heat?),
        Value::Battery => {
            let Battery { percent, mains } = reading.battery?;
            let plug = if mains { " ve prize takılı" } else { "" };
            format!("pil yüzde {percent}{plug}")
        }
        Value::Internet if reading.online? => "internet var".to_owned(),
        Value::Internet => "internet bağlantısı yok".to_owned(),
    })
}

/// As [`known`], saying so when it is not.
fn told(value: Value, reading: Reading) -> String {
    known(value, reading).unwrap_or_else(|| {
        let what = match value {
            Value::Disk => "diskteki boş yeri",
            Value::Memory => "belleği",
            Value::Heat => "ekran kartı sıcaklığını",
            Value::Battery => "pil durumunu",
            Value::Internet => "internet durumunu",
        };
        format!("{what} okuyamıyorum")
    })
}

/// Everything at once; a battery only when there is one.
fn status(cpu: Option<f32>, reading: Reading) -> String {
    let mut parts = vec![cpu.map_or_else(
        || "işlemci yükünü okuyamıyorum".to_owned(),
        |c| format!("işlemci yüzde {c:.0}"),
    )];
    parts.extend([Value::Memory, Value::Disk, Value::Heat].map(|v| told(v, reading)));
    parts.extend(known(Value::Battery, reading));
    parts.push(told(Value::Internet, reading));
    command::sentence(&parts.join(", "))
}

/// What `text` asks this module for, without doing it.
pub(crate) fn parse(text: &str) -> Option<Said> {
    let words: Vec<String> = text
        .split_whitespace()
        .take(8)
        .map(|w| nyx_intent::fold(w.trim_matches(|c: char| !c.is_alphanumeric())))
        .collect();
    match words.join(" ").as_str() {
        "uyarilari kapat" => Some(Said::Alerts(false)),
        "uyarilari ac" => Some(Said::Alerts(true)),
        "brifing" | "brifing ver" | "gunluk brifing" | "gunluk ozet" | "gunun ozeti" => {
            Some(Said::Briefing)
        }
        "karsilamayi kapat" => Some(Said::Greet(false)),
        "karsilamayi ac" => Some(Said::Greet(true)),
        "sistem durumu" | "bilgisayar durumu" | "durum raporu" | "sistem nasil"
        | "bilgisayar nasil" => Some(Said::Status),
        "diskte ne kadar yer var" | "ne kadar yer kaldi" | "disk durumu" => {
            Some(Said::Value(Value::Disk))
        }
        "bellek ne kadar dolu" | "ram ne kadar dolu" | "bellek durumu" => {
            Some(Said::Value(Value::Memory))
        }
        "ekran karti kac derece" | "ekran karti sicakligi" => Some(Said::Value(Value::Heat)),
        "pil kac" | "sarj kac" | "pil durumu" | "pil ne kadar kaldi" => {
            Some(Said::Value(Value::Battery))
        }
        "internet var mi" | "internet durumu" | "baglanti var mi" => {
            Some(Said::Value(Value::Internet))
        }
        _ => None,
    }
}

/// The values now, for an answer.
fn read_now() -> Reading {
    STATE.with_borrow_mut(|s| reading(s.as_mut().and_then(|s| s.sampler.as_mut())))
}

/// Answers the switches of the warnings and the welcome, the briefing and the questions about the
/// computer; `None` for anything else. The briefing waits for the weather and the whole status for
/// the processor load on a thread, which reports under `ticket`.
pub fn heard(text: &str, ticket: u64) -> Option<Outcome> {
    Some(match parse(text)? {
        Said::Alerts(on) => match change(|a| a.on = on) {
            Ok(()) => {
                crate::shell::voice_changed();
                Outcome::Done(if on {
                    "Uyarılar açık.".to_owned()
                } else {
                    "Uyarıları kapattım.".to_owned()
                })
            }
            Err(why) => Outcome::Failed(why),
        },
        Said::Greet(on) => match change(|a| a.greet = on) {
            Ok(()) if !on => Outcome::Done("Karşılamayı kapattım.".to_owned()),
            Ok(()) if alerts().on => Outcome::Done("Karşılama açık.".to_owned()),
            Ok(()) => Outcome::Done("Karşılama açık, ama uyarılar kapalıyken çalışmaz.".to_owned()),
            Err(why) => Outcome::Failed(why),
        },
        Said::Value(Value::Battery) if system::no_battery() => {
            Outcome::Done("Bu bilgisayarda pil yok.".to_owned())
        }
        Said::Value(value) => Outcome::Done(command::sentence(&told(value, read_now()))),
        Said::Status => {
            let reading = read_now();
            match command::later(ticket, move || Ok(status(system::cpu(), reading))) {
                // No thread for the processor load; the rest is known all the same.
                Outcome::Failed(_) => Outcome::Done(status(None, reading)),
                outcome => outcome,
            }
        }
        Said::Briefing => {
            let line = briefing(clock::now(), timer::waiting(), read_now());
            let city = !weather::city().is_empty();
            let agenda = agenda::used();
            if !city && !agenda {
                return Some(Outcome::Done(line));
            }
            let bare = line.clone();
            let started = command::later(ticket, move || {
                let mut parts = vec![line];
                if agenda {
                    parts.push(agenda::for_briefing());
                }
                if city {
                    parts.push(weather::for_briefing());
                }
                parts.retain(|part| !part.is_empty());
                Ok(parts.join(" "))
            });
            // No thread to wait on; the rest is known all the same.
            match started {
                Outcome::Failed(_) if city => Outcome::Done(format!("{bare} {}", weather::LATE)),
                Outcome::Failed(_) => Outcome::Done(format!("{bare} {}", agenda::UNREAD)),
                outcome => outcome,
            }
        }
    })
}

fn greeting(hour: u32) -> &'static str {
    match hour {
        5..11 => "Günaydın.",
        11..18 => "İyi günler.",
        18..23 => "İyi akşamlar.",
        _ => "İyi geceler.",
    }
}

/// The welcome in the quiet hours, to be read; while Nyx does not `listen` it asks for no words.
fn invitation(hour: u32, listen: bool) -> String {
    let words = if listen {
        " Brifing için «brifing ver» de."
    } else {
        ""
    };
    format!("{}{words}", greeting(hour))
}

fn briefing(now: clock::Now, timers: usize, reading: Reading) -> String {
    let (_, weekday) = clock::week(now.year, now.month, now.day);
    let mut parts = vec![format!(
        "{} Saat {}, {}.",
        greeting(now.hour),
        clock::hhmm(now),
        clock::date(now.month, now.day, weekday)
    )];
    parts.push(match timers {
        0 => "Bekleyen zamanlayıcı yok.".into(),
        n => format!("{n} zamanlayıcı bekliyor."),
    });
    let mut values = vec![Value::Disk, Value::Memory, Value::Heat];
    // A battery on mains and an internet that is there are no news.
    if reading.battery.is_some_and(|b| !b.mains) {
        values.push(Value::Battery);
    }
    if reading.online == Some(false) {
        values.push(Value::Internet);
    }
    let known = values.into_iter().filter_map(|v| known(v, reading));
    parts.extend(known.map(|words| command::sentence(&words)));
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: u32, hour: u32) -> clock::Now {
        clock::Now {
            year: 2026,
            month: 12,
            day,
            hour,
            minute: 5,
            second: 0,
            millis: 0,
        }
    }

    fn hot(c: u32) -> Reading {
        Reading {
            heat: Some(c),
            ..Reading::default()
        }
    }

    #[test]
    fn a_warning_is_given_once_until_the_value_recovers() {
        let mut w = Watcher::new(Count::default());
        let prefs = Alerts::default();
        assert_eq!(w.step(hot(84), prefs, at(1, 12), true), None);
        assert!(w.step(hot(85), prefs, at(1, 12), true).is_some());
        // Still hot, a little cooler, then hot again: no repeat.
        for c in [90, 80, 86] {
            assert_eq!(w.step(hot(c), prefs, at(1, 12), true), None, "{c}");
        }
        // A missing sensor neither warns nor re-arms.
        assert_eq!(w.step(Reading::default(), prefs, at(1, 12), true), None);
        assert_eq!(w.step(hot(78), prefs, at(1, 12), true), None);
        assert!(w.step(hot(85), prefs, at(1, 12), true).is_some());
    }

    #[test]
    fn low_disk_space_trips_downwards() {
        let mut alarm = Alarm::new(10.0, 15.0);
        assert!(!alarm.step(Some(11.0)));
        assert!(alarm.step(Some(10.0)));
        alarm.told = true;
        assert!(!alarm.step(Some(14.0)));
        assert!(!alarm.step(Some(9.0)), "not cleared yet");
        assert!(!alarm.step(Some(15.0)));
        assert!(alarm.step(Some(9.0)));
    }

    #[test]
    fn quiet_hours_and_a_busy_nyx_hold_the_warning() {
        let prefs = Alerts::default();
        for (hour, quiet) in [(22, false), (23, true), (0, true), (7, true), (8, false)] {
            assert_eq!(prefs.hushed(hour), quiet, "{hour}");
        }
        let day = Alerts {
            from: 9,
            to: 17,
            ..prefs
        };
        assert!(day.hushed(9) && !day.hushed(17));
        assert!(
            !Alerts {
                from: 5,
                to: 5,
                ..prefs
            }
            .hushed(5),
            "empty"
        );
        assert!(
            !Alerts {
                quiet: false,
                ..prefs
            }
            .hushed(0)
        );

        let mut w = Watcher::new(Count::default());
        assert_eq!(w.step(hot(90), prefs, at(1, 2), true), None, "night");
        assert_eq!(w.step(hot(90), prefs, at(1, 12), false), None, "busy");
        assert!(w.step(hot(90), prefs, at(1, 12), true).is_some(), "kept");
        // One that recovers while held is dropped.
        let mut w = Watcher::new(Count::default());
        assert_eq!(w.step(hot(90), prefs, at(1, 2), true), None);
        assert_eq!(w.step(hot(60), prefs, at(1, 12), true), None);
    }

    #[test]
    fn the_daily_cap_holds_until_the_next_day() {
        let prefs = Alerts {
            per_day: 1,
            ..Alerts::default()
        };
        let all = Reading {
            free: Some(1 << 30),
            ram: Some(99.0),
            ..Reading::default()
        };
        let mut w = Watcher::new(Count::default());
        assert!(
            w.step(all, prefs, at(1, 12), true)
                .unwrap()
                .contains("Disk")
        );
        assert_eq!(w.step(all, prefs, at(1, 13), true), None);
        let next = w.step(all, prefs, at(2, 12), true).unwrap();
        assert!(next.contains("Bellek"), "{next}");
        // A restart goes on with the day's count, as `hub.json` keeps it.
        let kept = HubPrefs {
            alerted: Some(w.count),
            ..Default::default()
        };
        let text = serde_json::to_string(&kept).unwrap();
        let back: HubPrefs = serde_json::from_str(&text).unwrap();
        let mut w = Watcher::new(back.alerted.unwrap());
        assert_eq!(w.step(all, prefs, at(2, 13), true), None);
        assert!(w.step(all, prefs, at(3, 12), true).is_some());
    }

    fn charged(percent: u8, mains: bool) -> Reading {
        Reading {
            battery: Some(Battery { percent, mains }),
            ..Reading::default()
        }
    }

    #[test]
    fn the_battery_warns_low_and_nearly_empty_but_never_on_mains() {
        let mut w = Watcher::new(Count::default());
        let prefs = Alerts {
            per_day: MAX_PER_DAY,
            ..Alerts::default()
        };
        let low = |n| Some(format!("Pil azalıyor, yüzde {n} kaldı."));
        let empty = |n| Some(format!("Pil bitmek üzere, yüzde {n}."));
        for (percent, mains, expected) in [
            (21, false, None),
            (20, false, low(20)),
            (19, false, None),
            // Charged a little, not enough to be ready again.
            (29, false, None),
            (20, false, None),
            (8, false, empty(8)),
            (7, false, None),
            (5, true, None),
            // The plug made both ready; nearly empty is said alone.
            (5, false, empty(5)),
            (5, false, None),
            (30, false, None),
            (18, false, low(18)),
        ] {
            let said = w.step(charged(percent, mains), prefs, at(1, 12), true);
            assert_eq!(said, expected, "{percent} {mains}");
            // A battery that cannot be read changes nothing.
            assert_eq!(w.step(Reading::default(), prefs, at(1, 12), true), None);
        }
    }

    #[test]
    fn a_lost_internet_is_told_after_two_looks_and_its_return_only_then() {
        let net = |online| Reading {
            online,
            ..Reading::default()
        };
        let lost = Some("İnternet bağlantısı koptu.");
        let mut w = Watcher::new(Count::default());
        for (i, (online, free, expected)) in [
            // One look without it is no loss, nor is its end news.
            (Some(false), true, None),
            (Some(true), true, None),
            (Some(false), true, None),
            (None, true, None),
            (Some(false), true, lost),
            (Some(false), true, None),
            (None, true, None),
            (Some(true), true, Some(ONLINE_AGAIN)),
            (Some(true), true, None),
            // Lost and back while Nyx was busy: never told, so no return either.
            (Some(false), false, None),
            (Some(false), false, None),
            (Some(true), true, None),
        ]
        .into_iter()
        .enumerate()
        {
            let said = w.step(net(online), Alerts::default(), at(1, 12), free);
            assert_eq!(said.as_deref(), expected, "look {i}");
        }
        assert_eq!(w.count.1, 2);
    }

    fn net(online: bool) -> Reading {
        Reading {
            online: Some(online),
            ..Reading::default()
        }
    }

    #[test]
    fn news_of_the_internet_never_waits_for_the_next_morning() {
        let prefs = Alerts::default();
        // Lost and told at 22; what the looks after it said, each by its second.
        let after = |looks: &[(u32, bool, clock::Now, bool)]| {
            let mut w = Watcher::new(Count::default());
            w.step(net(false), prefs, at(1, 22), true);
            assert!(w.step(net(false), prefs, at(1, 22), true).is_some());
            let mut said = Vec::new();
            for &(second, online, now, free) in looks {
                w.look(second);
                said.push(w.step(net(online), prefs, now, free));
            }
            said
        };
        let (busy, free) = (false, true);
        let quiet_night: Vec<_> = (1..=1080)
            .map(|look| (look * 30, true, at(1, 23), free))
            .chain([(32_430, true, at(2, 8), free)])
            .collect();
        assert!(after(&quiet_night).iter().all(Option::is_none));
        // Busy for a while: still news, then not any more.
        let back = |second| (second, true, at(1, 22), free);
        let held = (30, true, at(1, 22), busy);
        assert_eq!(
            after(&[held, back(30 + HOLD)])[1].as_deref(),
            Some(ONLINE_AGAIN)
        );
        assert_eq!(after(&[held, back(300), back(31 + HOLD)])[2], None);
        // The computer slept in between.
        assert_eq!(after(&[(36_000, true, at(2, 8), free)]), [None]);
    }

    #[test]
    fn a_loss_that_could_not_be_told_is_dropped_too() {
        let prefs = Alerts::default();
        let mut w = Watcher::new(Count::default());
        for second in (0..=HOLD + 30).step_by(30) {
            w.look(second);
            assert_eq!(w.step(net(false), prefs, at(1, 23), true), None, "quiet");
        }
        assert_eq!(w.step(net(false), prefs, at(2, 8), true), None, "old");
        assert_eq!(w.step(net(true), prefs, at(2, 8), true), None);
    }

    #[test]
    fn a_welcome_needs_a_long_absence_a_morning_and_no_other_that_day() {
        let (today, yesterday) = ((2026, 12, 22), (2026, 12, 21));
        for (away, hour, last, on, expected) in [
            (AWAY, 5, None, true, true),
            (AWAY, 10, Some(yesterday), true, true),
            (AWAY * 4, 8, None, true, true),
            // Twice a day, after a short break, outside the morning, switched off.
            (AWAY, 8, Some(today), true, false),
            (AWAY - 1, 8, None, true, false),
            (AWAY, 4, None, true, false),
            (AWAY, 11, None, true, false),
            (AWAY, 23, None, true, false),
            (AWAY, 8, None, false, false),
        ] {
            let said = welcome(away, hour, last, today, on);
            assert_eq!(said, expected, "{away} {hour} {last:?} {on}");
        }
    }

    /// The user is back at work: a look with input, and the next one, at `second`, too.
    fn returns(w: &mut Watcher, second: u32, prefs: Alerts, now: clock::Now, free: bool) -> bool {
        w.look(second - 30);
        assert!(!w.welcomes(true, true, prefs, now, free), "one input");
        w.look(second);
        w.welcomes(true, true, prefs, now, free)
    }

    #[test]
    fn a_welcome_waits_for_its_moment_and_counts_as_a_warning() {
        let prefs = Alerts {
            per_day: 1,
            ..Alerts::default()
        };
        let mut w = Watcher::new(Count::default());
        assert!(!returns(&mut w, 30_000, prefs, at(1, 8), false), "busy");
        w.look(30_150);
        assert!(
            !w.welcomes(false, true, prefs, at(1, 8), true),
            "nobody there"
        );
        w.look(30_180);
        assert!(w.welcomes(true, true, prefs, at(1, 8), true));
        assert_eq!(w.count, ((2026, 12, 1), 1, Some((2026, 12, 1))));
        assert_eq!(w.step(hot(90), prefs, at(1, 9), true), None, "cap");
        // Kept over a restart, and given again the next morning.
        let kept = HubPrefs {
            alerted: Some(w.count),
            ..Default::default()
        };
        let back: HubPrefs = serde_json::from_str(&serde_json::to_string(&kept).unwrap()).unwrap();
        let mut w = Watcher::new(back.alerted.unwrap());
        let prefs = Alerts::default();
        assert!(!returns(&mut w, 30_000, prefs, at(1, 10), true));
        assert!(returns(&mut w, 60_000, prefs, at(2, 9), true));
        // One still held when the morning ends is dropped.
        assert!(!returns(&mut w, 90_000, prefs, at(3, 10), false));
        w.look(90_030);
        assert!(!w.welcomes(true, true, prefs, at(3, 11), true));
        assert_eq!(w.back, None);
    }

    #[test]
    fn in_the_quiet_hours_the_welcome_is_given_too() {
        let prefs = Alerts::default();
        let mut w = Watcher::new(Count::default());
        assert!(returns(&mut w, 30_000, prefs, at(1, 7), true));
        assert_eq!(w.count, ((2026, 12, 1), 1, Some((2026, 12, 1))));
        // No second one at eight, nor at the next return.
        w.look(30_030);
        assert!(!w.welcomes(true, true, prefs, at(1, 8), true));
        assert!(!returns(&mut w, 40_000, prefs, at(1, 10), true));
        // A warning still waits for the quiet hours' end.
        assert_eq!(w.step(charged(15, false), prefs, at(1, 7), true), None);
        assert!(w.step(charged(15, false), prefs, at(1, 8), true).is_some());
    }

    #[test]
    fn a_welcome_held_too_long_is_dropped_and_the_day_keeps_its_own() {
        let prefs = Alerts::default();
        // A film or a game is in front for half an hour.
        let mut w = Watcher::new(Count::default());
        assert!(!returns(&mut w, 30_000, prefs, at(1, 8), false));
        for second in (30_030..31_800).step_by(30) {
            w.look(second);
            let said = w.welcomes(true, true, prefs, at(1, 8), false);
            assert!(!said, "{second}");
        }
        w.look(31_800);
        assert!(!w.welcomes(true, true, prefs, at(1, 8), true), "too late");
        assert_eq!((w.count.1, w.count.2), (0, None), "not used up");
        assert!(returns(&mut w, 40_000, prefs, at(1, 10), true));
        for (wait, expected) in [(HOLD, true), (HOLD + 1, false)] {
            let mut w = Watcher::new(Count::default());
            assert!(!returns(&mut w, 30_000, prefs, at(1, 8), false));
            w.look(30_000 + wait);
            assert_eq!(
                w.welcomes(true, true, prefs, at(1, 8), true),
                expected,
                "{wait}"
            );
        }
    }

    #[test]
    fn a_return_to_the_lock_screen_is_welcomed_once_it_is_unlocked() {
        assert_eq!(
            [Some(true), Some(false), None].map(open),
            [false, true, true]
        );
        let prefs = Alerts::default();
        // Someone touches the locked computer for a while; it is unlocked at `second`.
        for second in [30_060, 30_600, 33_000] {
            let mut w = Watcher::new(Count::default());
            for before in (30_000..second).step_by(30) {
                w.look(before);
                assert!(!w.welcomes(true, false, prefs, at(1, 9), false), "{before}");
            }
            assert_eq!(w.count.2, None, "not used up");
            // The input that unlocked it and the next are one user.
            w.look(second);
            assert!(w.welcomes(true, true, prefs, at(1, 9), true), "{second}");
        }
        // Touched and left alone: nobody is back.
        let mut w = Watcher::new(Count::default());
        for second in (30_000..32_000).step_by(30) {
            w.look(second);
            assert!(!w.welcomes(second < 30_100, false, prefs, at(1, 9), false));
        }
        assert_eq!((w.back, w.active), (None, Some(0)));
    }

    #[test]
    fn signing_in_is_a_return_but_a_restart_later_is_not() {
        let prefs = Alerts::default();
        let off = Alerts {
            greet: false,
            ..prefs
        };
        let given = ((2026, 12, 1), 1, Some((2026, 12, 1)));
        for (ago, count, prefs, hour, expected) in [
            (Some(0), Count::default(), prefs, 8, true),
            (Some(SIGN_IN), Count::default(), prefs, 10, true),
            // Restarted in the middle of the session, or nobody knows.
            (Some(SIGN_IN + 1), Count::default(), prefs, 8, false),
            (None, Count::default(), prefs, 8, false),
            // Every other gate holds: once a day, the switch, the morning.
            (Some(30), given, prefs, 8, false),
            (Some(30), Count::default(), off, 8, false),
            (Some(30), Count::default(), prefs, 11, false),
            (Some(30), Count::default(), prefs, 7, true),
        ] {
            let mut w = Watcher::new(count);
            w.start(ago);
            let said = returns(&mut w, 60, prefs, at(1, hour), true);
            assert_eq!(said, expected, "{ago:?} {hour}");
        }
    }

    #[test]
    fn a_sign_in_waits_for_someone_to_be_there() {
        let prefs = Alerts::default();
        // Signed in by itself, or by a user who went for a coffee: nobody touches anything.
        let mut w = Watcher::new(Count::default());
        w.start(Some(30));
        for second in (30..900).step_by(30) {
            w.look(second);
            let said = w.welcomes(false, true, prefs, at(1, 8), true);
            assert!(!said, "{second}");
        }
        assert!(returns(&mut w, 930, prefs, at(1, 8), true));
        // Not ready to speak when they come: held from then on, as any other.
        for (wait, expected) in [(HOLD, true), (HOLD + 1, false)] {
            let mut w = Watcher::new(Count::default());
            w.start(Some(30));
            assert!(!returns(&mut w, 900, prefs, at(1, 8), false));
            w.look(900 + wait);
            let said = w.welcomes(true, true, prefs, at(1, 8), true);
            assert_eq!(said, expected, "{wait}");
        }
        // Someone at work from the sign-in on is not away until they leave.
        let mut w = Watcher::new(Count::default());
        w.start(Some(30));
        assert!(!returns(&mut w, 60, prefs, at(1, 4), true), "night");
        assert!(!returns(&mut w, 3_660, prefs, at(1, 5), true));
    }

    #[test]
    fn no_warning_repeats_what_the_welcome_told() {
        let prefs = Alerts::default();
        let low = |percent| Reading {
            free: Some(5 << 30),
            online: Some(false),
            ..charged(percent, false)
        };
        let mut w = Watcher::new(Count::default());
        w.briefed(low(15));
        for look in 0..4 {
            assert_eq!(w.step(low(15), prefs, at(1, 8), true), None, "{look}");
        }
        // Worse than what was told is news, and so is the internet the user knows to be gone.
        let said = w.step(low(8), prefs, at(1, 8), true).unwrap();
        assert!(said.starts_with("Pil bitmek üzere"), "{said}");
        let back = Reading {
            online: Some(true),
            ..low(8)
        };
        let said = w.step(back, prefs, at(1, 8), true);
        assert_eq!(said.as_deref(), Some(ONLINE_AGAIN));
        // What was fine, or could not be read, was not told and still warns.
        let mut w = Watcher::new(Count::default());
        w.briefed(charged(25, false));
        let said = w.step(low(20), prefs, at(1, 8), true).unwrap();
        assert!(said.starts_with("Diskte yer"), "{said}");
        let said = w.step(low(20), prefs, at(1, 8), true).unwrap();
        assert!(said.starts_with("Pil azalıyor"), "{said}");
    }

    #[test]
    fn a_warning_waits_for_the_welcome_that_would_tell_it() {
        let prefs = Alerts::default();
        // The disk filled up in the night; each look by its second, input and whether Nyx is free.
        let full = Reading {
            free: Some(5 << 30),
            ..Reading::default()
        };
        let after = |prefs: Alerts, hour, looks: &[(u32, bool, bool)]| {
            let mut w = Watcher::new(Count::default());
            assert_eq!(w.tell(false, true, full, prefs, at(1, 3), true), None);
            let mut said = Vec::new();
            for &(second, moved, free) in looks {
                w.look(second);
                said.push(w.tell(moved, true, full, prefs, at(1, hour), free));
            }
            said
        };
        let warning = || {
            Some(Line::Warning(
                "Diskte yer azalıyor, 5 gigabayt kaldı.".into(),
            ))
        };
        let (come, stay) = ((30_000, true, true), (30_030, true, true));
        // Told once, in the briefing.
        assert_eq!(
            after(prefs, 8, &[come, stay, (30_060, true, true)]),
            [None, Some(Line::Welcome(full)), None]
        );
        // In the quiet hours nothing told it, so it still comes after them.
        assert_eq!(after(prefs, 7, &[come, stay])[1], Some(Line::Silent));
        // The welcome found no moment and was dropped.
        let late = 30_030 + HOLD;
        let looks = [
            come,
            (30_030, true, false),
            (30_150, false, true),
            (late, false, true),
            (late + 30, false, true),
        ];
        assert_eq!(after(prefs, 8, &looks), [None, None, None, None, warning()]);
        // A lone nudge brings no welcome.
        let looks = [come, (30_090, false, true), (30_120, false, true)];
        assert_eq!(after(prefs, 8, &looks), [None, None, warning()]);
        // Where no welcome can come, nothing waits for one.
        let off = Alerts {
            greet: false,
            ..prefs
        };
        assert_eq!(after(off, 8, &[come]), [warning()]);
        assert_eq!(after(prefs, 12, &[come]), [warning()]);
    }

    #[test]
    fn a_nearly_empty_battery_does_not_wait_for_the_welcome() {
        // An hour at the computer with a touch every two minutes, each one maybe a return.
        let hour = |percent, prefs: Alerts, hour, free| {
            let reading = Reading {
                free: Some(5 << 30),
                online: Some(false),
                ..charged(percent, false)
            };
            let mut w = Watcher::new(Count::default());
            let mut said = Vec::new();
            for second in (30_000..33_600).step_by(30) {
                w.look(second);
                let moved = second % 120 == 0;
                said.extend(w.tell(moved, true, reading, prefs, at(1, hour), free));
            }
            said
        };
        let prefs = Alerts::default();
        let empty = Line::Warning("Pil bitmek üzere, yüzde 5.".into());
        assert_eq!(hour(5, prefs, 8, true), [empty]);
        assert_eq!(hour(15, prefs, 8, true), [], "low, disk and internet wait");
        // Every other gate holds it as before.
        assert_eq!(hour(5, prefs, 8, false), [], "busy");
        assert_eq!(hour(5, prefs, 7, true), [], "quiet hours");
        let none = Alerts {
            per_day: 0,
            ..prefs
        };
        assert_eq!(hour(5, none, 8, true), [], "cap");
    }

    #[test]
    fn the_briefing_leaves_out_a_battery_the_user_was_just_warned_of() {
        let low = Reading {
            free: Some(50 << 30),
            ..charged(5, false)
        };
        let rest = Reading {
            battery: None,
            ..low
        };
        for (looks, told) in [
            // Warned at the first touch, welcomed at the next.
            (&[(30_000, true), (30_030, true)][..], rest),
            // Warned at a touch long before, or while nobody was there to hear it.
            (&[(30_000, true), (30_300, true), (30_330, true)], low),
            (&[(30_000, false), (30_030, true), (30_060, true)], low),
        ] {
            let mut w = Watcher::new(Count::default());
            let mut said = Vec::new();
            for &(second, moved) in looks {
                w.look(second);
                said.extend(w.tell(moved, true, low, Alerts::default(), at(1, 8), true));
            }
            let empty = Line::Warning("Pil bitmek üzere, yüzde 5.".into());
            assert_eq!(said, [empty, Line::Welcome(told)], "{looks:?}");
        }
    }

    #[test]
    fn only_input_that_goes_on_is_a_return() {
        let prefs = Alerts::default();
        // One nudge at 30 000, then nobody; another long after it.
        let mut w = Watcher::new(Count::default());
        for second in (30_000..32_000).step_by(30) {
            w.look(second);
            let moved = second == 30_000 || second == 31_500;
            assert!(!w.welcomes(moved, true, prefs, at(1, 9), true), "{second}");
        }
        // Neither ended the absence, so who comes now was away all along.
        assert!(returns(&mut w, 33_000, prefs, at(1, 9), true));
        // At work all morning, with a look in between that saw no input; a break of an hour.
        let mut w = Watcher::new(Count::default());
        for second in (0..4 * AWAY).step_by(30) {
            w.look(second);
            let moved = second % 90 != 0;
            assert!(!w.welcomes(moved, true, prefs, at(1, 9), true), "{second}");
        }
        assert!(!returns(&mut w, 4 * AWAY + 3_600, prefs, at(1, 9), true));
    }

    #[test]
    fn files_from_before_the_welcome_still_load() {
        let old = r#"{"alerts": {"on": false, "per_day": 7}, "alerted": [[2026, 12, 1], 3]}"#;
        let old: HubPrefs = serde_json::from_str(old).unwrap();
        assert!(!old.alerts.on && old.alerts.per_day == 7 && old.alerts.greet);
        assert_eq!(old.alerted, None);
    }

    #[test]
    fn odd_choices_and_clock_changes_never_flood() {
        // Hours and caps a hand-edited file may hold.
        let odd = Alerts {
            from: 99,
            to: 200,
            per_day: 255,
            ..Alerts::default()
        };
        let mut w = Watcher::new(Count::default());
        let mut said = 0;
        for minute in 0..200 {
            let heat = if minute % 2 == 0 { 90 } else { 60 };
            said += u8::from(w.step(hot(heat), odd, at(1, 12), true).is_some());
        }
        assert_eq!(said, MAX_PER_DAY);
        // Still hot when the clock goes back a day: told is told.
        let mut w = Watcher::new(Count::default());
        assert!(
            w.step(hot(90), Alerts::default(), at(2, 12), true)
                .is_some()
        );
        assert_eq!(w.step(hot(90), Alerts::default(), at(1, 12), true), None);
        let bad: HubPrefs =
            serde_json::from_str(r#"{"alerts": {"from": -1}, "alerted": "x", "memory": true}"#)
                .unwrap();
        assert!(bad.alerts == Alerts::default() && bad.alerted.is_none() && bad.memory);
    }

    #[test]
    fn only_the_whole_phrases_are_taken() {
        assert_eq!(parse("Uyarıları kapat."), Some(Said::Alerts(false)));
        assert_eq!(parse("uyarıları aç"), Some(Said::Alerts(true)));
        assert_eq!(parse("Günlük özet"), Some(Said::Briefing));
        assert_eq!(parse("brifing ver"), Some(Said::Briefing));
        assert_eq!(parse("Karşılamayı kapat."), Some(Said::Greet(false)));
        assert_eq!(parse("karşılamayı aç"), Some(Said::Greet(true)));
        assert_eq!(parse("karşılamayı açma"), None);
        assert_eq!(parse("annemin bilgisayar durumu"), None);
        assert_eq!(parse("internet var mıydı"), None);
        assert_eq!(parse("uyarıları kapatma"), None);
        assert_eq!(parse("yarınki brifing toplantısını hatırlat"), None);
        assert_eq!(parse(""), None);
    }

    /// Every question, as said and as heard with capitals and a question mark.
    const QUESTIONS: &[(&str, Said)] = &[
        ("sistem durumu", Said::Status),
        ("bilgisayar durumu", Said::Status),
        ("durum raporu", Said::Status),
        ("Sistem nasıl?", Said::Status),
        ("Bilgisayar nasıl?", Said::Status),
        ("Diskte ne kadar yer var?", Said::Value(Value::Disk)),
        ("ne kadar yer kaldı", Said::Value(Value::Disk)),
        ("disk durumu", Said::Value(Value::Disk)),
        ("bellek ne kadar dolu", Said::Value(Value::Memory)),
        ("RAM ne kadar dolu?", Said::Value(Value::Memory)),
        ("bellek durumu", Said::Value(Value::Memory)),
        ("Ekran kartı kaç derece?", Said::Value(Value::Heat)),
        ("ekran kartı sıcaklığı", Said::Value(Value::Heat)),
        ("pil kaç", Said::Value(Value::Battery)),
        ("Şarj kaç?", Said::Value(Value::Battery)),
        ("pil durumu", Said::Value(Value::Battery)),
        ("pil ne kadar kaldı", Said::Value(Value::Battery)),
        ("İnternet var mı?", Said::Value(Value::Internet)),
        ("internet durumu", Said::Value(Value::Internet)),
        ("bağlantı var mı", Said::Value(Value::Internet)),
    ];

    #[test]
    fn no_question_or_switch_takes_a_command_that_is_there() {
        let rules = nyx_intent::Intents::builtin();
        let aliases = crate::site::default_aliases();
        for (text, said) in QUESTIONS {
            assert_eq!(parse(text).as_ref(), Some(said), "{text}");
        }
        let switches = ["karşılamayı kapat", "karşılamayı aç"];
        for text in QUESTIONS.iter().map(|(text, _)| *text).chain(switches) {
            // These come before this module.
            assert!(crate::memory::parse(text).is_none(), "{text}");
            assert!(crate::screen::goal(text).is_none(), "{text}");
            assert!(!crate::kubra::named(text), "{text}");
            // And these after it.
            assert!(nyx_weather::ask(text).is_none(), "{text}");
            assert!(timer::split(text).is_none(), "{text}");
            assert_eq!(rules.match_text(text), None, "{text}");
            assert!(rules.match_sound(text).is_none(), "{text}");
            assert_eq!(rules.song(text), None, "{text}");
            assert_eq!(crate::site::heard(text, &aliases), None, "{text}");
        }
    }

    #[test]
    fn answers_give_the_numbers_or_say_they_are_not_known() {
        let full = Reading {
            free: Some(50 << 30),
            ram: Some(40.4),
            heat: Some(55),
            battery: Some(Battery {
                percent: 80,
                mains: true,
            }),
            online: Some(true),
        };
        assert_eq!(
            status(Some(12.3), full),
            "İşlemci yüzde 12, bellek yüzde 40 dolu, diskte 50 gigabayt boş, ekran kartı 55 \
derece, pil yüzde 80 ve prize takılı, internet var."
        );
        let none = Reading::default();
        let bare = status(None, none);
        assert!(bare.starts_with("İşlemci yükünü okuyamıyorum, "), "{bare}");
        assert!(!bare.contains("pil"), "{bare}");
        for (value, answer, missing) in [
            (Value::Disk, "Diskte 50", "Diskteki boş yeri"),
            (Value::Memory, "Bellek yüzde 40 dolu.", "Belleği"),
            (Value::Heat, "Ekran kartı 55", "Ekran kartı sıcaklığını"),
            (Value::Battery, "Pil yüzde 80 ve", "Pil durumunu"),
            (Value::Internet, "İnternet var.", "İnternet durumunu"),
        ] {
            let said = command::sentence(&told(value, full));
            assert!(said.starts_with(answer), "{said}");
            let said = command::sentence(&told(value, none));
            assert_eq!(said, format!("{missing} okuyamıyorum."));
        }
    }

    #[test]
    fn the_whole_status_answers_off_the_main_thread() {
        match heard("sistem durumu", 1) {
            Some(Outcome::Running) => {}
            // Other tests may hold every place for a command's thread.
            Some(Outcome::Done(line)) => assert!(line.starts_with("İşlemci"), "{line}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_briefing_waits_for_the_weather_only_with_a_city() {
        let Some(Outcome::Done(line)) = heard("günlük özet", 1) else {
            panic!("no city, no wait");
        };
        assert!(line.contains(". Saat "), "{line}");
        weather::set_city("Brifingşehir".into());
        match heard("günlük özet", 1) {
            Some(Outcome::Running) => {}
            // Other tests may hold every place for a command's thread.
            Some(Outcome::Done(line)) => assert!(line.ends_with(weather::LATE), "{line}"),
            other => panic!("{other:?}"),
        }
        // Without the network the reason stands in its place.
        assert_eq!(weather::for_briefing(), "ağ yok");
        weather::set_city(String::new());
    }

    #[test]
    fn the_briefing_says_only_what_it_knows() {
        let bare = briefing(at(22, 9), 0, Reading::default());
        assert!(bare.starts_with("Günaydın. Saat 09:05"), "{bare}");
        assert!(bare.ends_with("Bekleyen zamanlayıcı yok."), "{bare}");
        let full = Reading {
            free: Some(50 << 30),
            ram: Some(40.0),
            heat: Some(55),
            ..charged(35, false)
        };
        let full = Reading {
            online: Some(false),
            ..full
        };
        let line = briefing(at(22, 9), 2, full);
        for part in [
            "2 zamanlayıcı",
            "50 gigabayt",
            "Bellek yüzde 40",
            "55 derece.",
            "Pil yüzde 35.",
            "İnternet bağlantısı yok.",
        ] {
            assert!(line.contains(part), "{line}");
        }
        let fine = Reading {
            online: Some(true),
            ..charged(35, true)
        };
        let line = briefing(at(22, 9), 0, fine);
        assert!(
            !line.contains("Pil") && !line.contains("İnternet"),
            "{line}"
        );
    }

    #[test]
    fn the_silent_welcome_names_the_words_that_open_the_briefing() {
        assert_eq!(invitation(7, false), "Günaydın.", "nobody hears them");
        let line = invitation(7, true);
        assert!(line.starts_with("Günaydın. "), "{line}");
        let (_, words) = line.split_once('«').unwrap();
        let (words, _) = words.split_once('»').unwrap();
        assert_eq!(parse(words), Some(Said::Briefing), "{words}");
    }

    #[test]
    fn the_greeting_follows_the_hour() {
        for (hours, expected) in [
            (0..5, "İyi geceler."),
            (5..11, "Günaydın."),
            (11..18, "İyi günler."),
            (18..23, "İyi akşamlar."),
            (23..24, "İyi geceler."),
        ] {
            for hour in hours {
                assert_eq!(greeting(hour), expected, "{hour}");
            }
        }
    }
}
