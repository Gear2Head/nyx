use std::cell::Cell;

use lantern_flash::{MAX_TRANSITIONS, THRESHOLDS, distance, perceived, signals};

use super::*;
use crate::{
    action::GradientStyle, ble::WriteSupport, protocol::effect_by_id, schedule::tests::sched,
    store::tests::TempDir,
};

const LAMP: Address = Address(0xBE58_E300_4F84);
const OTHER: Address = Address(2);
const NO_RESPONSE: WriteSupport = WriteSupport {
    with_response: false,
    without_response: true,
};

thread_local! {
    static WALL: Cell<LocalTime> = Cell::new(LocalTime::new(2026, 10, 30, 21, 59, 0));
}

#[derive(Clone, Debug, PartialEq)]
enum Call {
    Scan(bool),
    Connect(Address, Option<AddressType>, u64),
    Disconnect(Address),
    Write(Address, [u8; 9], bool),
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Vec<Call>>>);

impl Transport for Fake {
    fn start_scan(&mut self) {
        lock(&self.0).push(Call::Scan(true));
    }
    fn stop_scan(&mut self) {
        lock(&self.0).push(Call::Scan(false));
    }
    fn connect(&mut self, address: Address, address_type: Option<AddressType>, attempt: u64) {
        lock(&self.0).push(Call::Connect(address, address_type, attempt));
    }
    fn disconnect(&mut self, address: Address) {
        lock(&self.0).push(Call::Disconnect(address));
    }
    fn write(&mut self, a: Address, bytes: &[u8; 9], response: bool) -> Result<(), BleError> {
        lock(&self.0).push(Call::Write(a, *bytes, response));
        Ok(())
    }
}

/// Drives the core with a virtual clock. Every write is confirmed at once.
struct Rig {
    core: Core<Fake>,
    calls: Fake,
    now: Instant,
    _dir: TempDir,
}

impl Rig {
    fn new() -> Self {
        Self::with(|_| {})
    }

    fn with(setup: impl FnOnce(&mut Settings)) -> Self {
        let dir = TempDir::new();
        let (store, _) = Store::open(dir.file(), None).unwrap();
        // Existing tests expect a quiet start; the power-on tests switch it back on.
        store.update(|s| s.power_on_start = false).unwrap();
        store.update(setup).unwrap();
        let now = Instant::now();
        let shared = Arc::new(Shared {
            base: Mutex::new(Base {
                light: store.get().light,
                since: now,
                fade_from: (DEFAULT_COLOR, 100),
                rest: 100,
            }),
            store,
            overlays: Mutex::default(),
            measure_level: AtomicU8::new(100),
            shown: Mutex::default(),
            moving: AtomicBool::new(false),
            snapshot: Mutex::default(),
            pending: AtomicUsize::new(0),
        });
        let calls = Fake::default();
        Rig {
            core: Core::new(calls.clone(), shared, || WALL.get()),
            calls,
            now,
            _dir: dir,
        }
    }

    /// A rig with one connected controller whose connection frames are already consumed.
    fn connected() -> Self {
        let mut rig = Self::new();
        rig.see(LAMP, "ELK-BLEDOM");
        rig.core.connect(LAMP);
        rig.answer(LAMP, Some(NO_RESPONSE));
        rig.run(1000);
        rig.take();
        rig
    }

    fn event(&mut self, event: BleEvent) {
        self.core.handle(Message::Ble(event), self.now);
    }

    fn see(&mut self, address: Address, name: &str) {
        self.event(BleEvent::Seen {
            address,
            address_type: Some(AddressType::Public),
            name: name.into(),
            rssi: -60,
        });
    }

    fn attempt(&self, address: Address) -> u64 {
        self.core.links[&address].attempt
    }

    fn answer(&mut self, address: Address, write: Option<WriteSupport>) {
        let attempt = self.attempt(address);
        self.event(BleEvent::Connected {
            address,
            attempt,
            write,
            identity: Some("P16cMini-R8129".into()),
        });
    }

    fn lose(&mut self, address: Address) {
        let attempt = self.attempt(address);
        self.event(BleEvent::Lost {
            address,
            attempt,
            error: BleError::Other("lost".into()),
        });
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms / 10 {
            self.core.poll(self.now);
            let links = self.core.links.iter();
            let open: Vec<_> = links.map(|(a, l)| (*a, l.attempt)).collect();
            for (address, attempt) in open {
                let error = None;
                self.event(BleEvent::Written {
                    address,
                    attempt,
                    error,
                });
            }
            self.now += Duration::from_millis(10);
        }
    }

    fn apply(&mut self, action: LightAction) {
        self.core.handle(Message::Apply(vec![action]), self.now);
    }

    fn overlay(&mut self, source: OverlaySource, color: Option<Rgb>) {
        lock(&self.core.shared.overlays)[source as usize] = color;
        self.core.handle(Message::Wake, self.now);
    }

    fn take(&mut self) -> Vec<Call> {
        std::mem::take(&mut lock(&self.calls.0))
    }

    fn frames(&mut self) -> Vec<[u8; 9]> {
        let calls = self.take().into_iter();
        calls
            .filter_map(|c| match c {
                Call::Write(_, bytes, _) => Some(bytes),
                _ => None,
            })
            .collect()
    }

    fn snapshot(&mut self) -> Arc<Snapshot> {
        self.core.dirty = true;
        self.core.publish();
        lock(&self.core.shared.snapshot).clone()
    }

    fn state(&mut self, address: Address) -> LinkState {
        let snapshot = self.snapshot();
        let mut devices = snapshot.devices.iter();
        devices.find(|d| d.address == address).unwrap().state
    }
}

fn bytes(frames: &[Frame]) -> Vec<[u8; 9]> {
    frames.iter().map(|f| *f.bytes()).collect()
}

fn color(r: u8, g: u8, b: u8) -> LightAction {
    LightAction::Color {
        color: rgb(r, g, b),
    }
}

fn gradient() -> LightAction {
    LightAction::Gradient {
        colors: vec![rgb(255, 0, 0), rgb(0, 0, 255)],
        period_seconds: 10,
        style: GradientStyle::Loop,
    }
}

/// The colours of all colour commands.
fn colors(frames: &[[u8; 9]]) -> Vec<[u8; 3]> {
    let colors = frames.iter().filter(|f| f[2] == 0x05);
    colors.map(|f| [f[4], f[5], f[6]]).collect()
}

/// The largest perceived step between two colour commands that follow each other.
fn largest_step(colors: &[[u8; 3]]) -> f32 {
    let step = |w: &[[u8; 3]]| distance(perceived(w[0]), perceived(w[1]));
    colors.windows(2).map(step).fold(0.0, f32::max)
}

const RED: Rgb = rgb(255, 0, 0);
const GREEN: Rgb = rgb(0, 255, 0);

#[test]
fn a_verified_device_becomes_ready_is_remembered_and_gets_the_clock() {
    let mut rig = Rig::new();
    rig.see(LAMP, "ELK-BLEDOM      ");
    rig.core.connect(LAMP);
    assert_eq!(rig.state(LAMP), LinkState::Connecting);
    assert!(rig.core.shared.store.get().devices.is_empty());
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.run(200);
    let snapshot = rig.snapshot();
    assert_eq!(snapshot.devices[0].state, LinkState::Ready);
    let firmware = snapshot.devices[0].firmware.as_deref();
    assert_eq!(firmware, Some("P16cMini-R8129"));
    assert_eq!(rig.core.shared.store.get().devices[0].name, "ELK-BLEDOM");
    assert_eq!(rig.frames(), bytes(&[Frame::clock(WALL.get())]));
}

/// Connects `LAMP` on a rig and returns the frames of its first ready.
fn first_ready(rig: &mut Rig) -> Vec<[u8; 9]> {
    rig.see(LAMP, "ELK-BLEDOM");
    rig.core.connect(LAMP);
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.run(300);
    rig.frames()
}

fn power_on_rig(on: bool) -> Rig {
    Rig::with(|s| {
        s.power_on_start = on;
        s.light.power = Some(false);
    })
}

#[test]
fn the_first_ready_switches_the_light_on_without_a_look() {
    let mut rig = power_on_rig(true);
    let expected = [Frame::clock(WALL.get()), Frame::power(true)];
    assert_eq!(first_ready(&mut rig), bytes(&expected));
    assert_eq!(lock(&rig.core.shared.base).light.power, Some(true));
    assert_eq!(rig.snapshot().light.power, Some(true));
}

#[test]
fn no_power_on_when_the_setting_is_off() {
    let mut rig = power_on_rig(false);
    assert_eq!(first_ready(&mut rig), bytes(&[Frame::clock(WALL.get())]));
    assert_eq!(lock(&rig.core.shared.base).light.power, Some(false));
}

/// Loses the link and returns the frames of the next ready.
fn reconnect(rig: &mut Rig) -> Vec<[u8; 9]> {
    rig.lose(LAMP);
    rig.run(1100);
    rig.take();
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.run(400);
    rig.frames()
}

/// A rig that switches on at the start, with a dim red light stored.
fn stored_look_rig() -> Rig {
    Rig::with(|s| {
        s.power_on_start = true;
        s.light.brightness = Some(10);
        s.light.look = Some(color(255, 47, 0));
    })
}

fn stored_look() -> Vec<[u8; 9]> {
    bytes(&[
        Frame::clock(WALL.get()),
        Frame::power(true),
        Frame::brightness(10),
        Frame::color(rgb(255, 47, 0)),
    ])
}

#[test]
fn the_first_ready_sends_the_whole_stored_look() {
    // A strip that lost its supply comes back dark or in its own default.
    assert_eq!(first_ready(&mut stored_look_rig()), stored_look());
}

#[test]
fn a_reconnect_replays_the_look_the_start_switched_on() {
    let mut rig = stored_look_rig();
    first_ready(&mut rig);
    assert_eq!(reconnect(&mut rig), stored_look());

    let mut rig = power_on_rig(true);
    first_ready(&mut rig);
    let expected = [Frame::clock(WALL.get()), Frame::power(true)];
    assert_eq!(reconnect(&mut rig), bytes(&expected));
}

#[test]
fn a_light_turned_off_stays_off_on_a_reconnect() {
    let mut rig = stored_look_rig();
    first_ready(&mut rig);
    rig.apply(LightAction::Power { on: false });
    rig.run(1000);
    let frames = reconnect(&mut rig);
    assert!(!frames.contains(Frame::power(true).bytes()), "{frames:?}");
}

#[test]
fn an_overlay_at_the_first_ready_still_gets_power_on() {
    for stored in [None, Some(false)] {
        let mut rig = Rig::with(|s| {
            s.power_on_start = true;
            s.light.power = stored;
        });
        rig.overlay(OverlaySource::Game, Some(GREEN));
        let frames = first_ready(&mut rig);
        assert!(frames.contains(Frame::power(true).bytes()), "{stored:?}");
        assert!(!frames.contains(Frame::power(false).bytes()), "{stored:?}");
    }
}

#[test]
fn a_power_off_before_ready_wins() {
    let mut rig = power_on_rig(true);
    rig.see(LAMP, "ELK-BLEDOM");
    rig.core.connect(LAMP);
    rig.apply(LightAction::Power { on: false });
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.run(300);
    let frames = rig.frames();
    assert!(!frames.contains(Frame::power(true).bytes()));
    assert_eq!(lock(&rig.core.shared.base).light.power, Some(false));
}

#[test]
fn a_device_without_a_writable_characteristic_is_released() {
    let read_only = WriteSupport {
        with_response: false,
        without_response: false,
    };
    for write in [None, Some(read_only)] {
        let mut rig = Rig::new();
        rig.see(LAMP, "ELK-BLEDOM");
        rig.core.connect(LAMP);
        rig.answer(LAMP, write);
        assert_eq!(rig.state(LAMP), LinkState::Unsupported);
        assert_eq!(rig.take().last(), Some(&Call::Disconnect(LAMP)));
        rig.run(20_000);
        assert!(rig.take().is_empty());
    }
}

#[test]
fn write_with_response_is_used_only_when_nothing_else_is_offered() {
    for (without_response, expected) in [(true, false), (false, true)] {
        let mut rig = Rig::new();
        rig.see(LAMP, "ELK-BLEDOM");
        rig.core.connect(LAMP);
        let support = WriteSupport {
            with_response: true,
            without_response,
        };
        rig.answer(LAMP, Some(support));
        rig.run(100);
        let last = rig.take().pop();
        assert!(matches!(last, Some(Call::Write(_, _, mode)) if mode == expected));
    }
}

#[test]
fn a_lost_link_reconnects_with_backoff_and_replays_the_look() {
    let mut rig = Rig::connected();
    rig.apply(color(90, 80, 70));
    rig.apply(LightAction::Brightness { percent: 40 });
    rig.run(300);
    rig.take();
    rig.lose(LAMP);
    assert_eq!(rig.state(LAMP), LinkState::Reconnecting);
    rig.run(900);
    assert_eq!(rig.take(), [Call::Disconnect(LAMP)]);
    rig.run(200);
    assert!(matches!(rig.take()[..], [Call::Connect(LAMP, ..)]));
    rig.lose(LAMP);
    rig.run(1900);
    assert_eq!(rig.take(), [Call::Disconnect(LAMP)]);
    rig.run(200);
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.run(400);
    let expected = [
        Frame::clock(WALL.get()),
        Frame::power(true),
        Frame::brightness(40),
        Frame::color(rgb(90, 80, 70)),
    ];
    assert_eq!(rig.frames(), bytes(&expected));
}

#[test]
fn a_look_chosen_while_reconnecting_is_sent_later() {
    let mut rig = Rig::connected();
    rig.lose(LAMP);
    rig.apply(color(40, 50, 60));
    let outcome = rig.snapshot().last_apply;
    assert_eq!(outcome, Some(ApplyOutcome::Remembered));
    rig.run(1100);
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.run(300);
    assert_eq!(
        rig.frames().last(),
        Some(Frame::color(rgb(40, 50, 60)).bytes())
    );
}

#[test]
fn events_of_an_abandoned_attempt_are_ignored() {
    let mut rig = Rig::new();
    rig.see(LAMP, "ELK-BLEDOM");
    rig.core.connect(LAMP);
    rig.core.handle(Message::Disconnect(LAMP), rig.now);
    rig.answer(LAMP, Some(NO_RESPONSE));
    assert_eq!(rig.state(LAMP), LinkState::Idle);
    rig.core.connect(LAMP);
    rig.event(BleEvent::Lost {
        address: LAMP,
        attempt: 1,
        error: BleError::Other("old".into()),
    });
    assert_eq!(rig.state(LAMP), LinkState::Connecting);
}

#[test]
fn user_disconnect_does_not_reconnect_and_forget_removes() {
    let mut rig = Rig::connected();
    rig.core.handle(Message::Disconnect(LAMP), rig.now);
    rig.lose(LAMP);
    rig.take();
    rig.run(20_000);
    assert!(rig.take().is_empty());
    rig.core.handle(Message::Forget(LAMP), rig.now);
    assert!(rig.snapshot().devices.is_empty());
    assert!(rig.core.shared.store.get().devices.is_empty());
}

#[test]
fn radio_coming_back_retries_at_once() {
    let mut rig = Rig::connected();
    rig.event(BleEvent::Radio(Radio::Off));
    rig.lose(LAMP);
    rig.run(10);
    rig.take();
    rig.event(BleEvent::Radio(Radio::Ready));
    rig.run(10);
    assert!(matches!(rig.take()[..], [Call::Connect(LAMP, ..)]));
}

fn saved_lamp(address: Address, address_type: Option<AddressType>) -> KnownDevice {
    KnownDevice {
        address,
        name: "ELK-BLEDOM".into(),
        alias: None,
        auto_connect: true,
        strip: StripProfile::default(),
        address_type,
    }
}

#[test]
fn a_saved_light_of_unknown_type_is_scanned_for_and_dialled_when_seen() {
    let mut rig = Rig::with(|s| s.devices.push(saved_lamp(LAMP, None)));
    rig.core.connect_known(rig.now);
    assert_eq!(rig.take(), [Call::Scan(true)]);
    assert_eq!(rig.state(LAMP), LinkState::Connecting);
    rig.event(BleEvent::ScanStarted);
    rig.see(OTHER, "ELK-BLEDOM");
    let snapshot = rig.snapshot();
    assert!(!snapshot.scanning && snapshot.found.is_empty());
    rig.see(LAMP, "ELK-BLEDOM");
    assert!(rig.snapshot().found.is_empty());
    let public = Some(AddressType::Public);
    let attempt = rig.attempt(LAMP);
    let dialled = [Call::Scan(false), Call::Connect(LAMP, public, attempt)];
    assert_eq!(rig.take(), dialled);
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.run(100);
    assert_eq!(rig.state(LAMP), LinkState::Ready);
    assert_eq!(rig.core.shared.store.get().devices[0].address_type, public);

    let random = Some(AddressType::Random);
    let mut rig = Rig::with(|s| s.devices.push(saved_lamp(LAMP, random)));
    rig.core.connect_known(rig.now);
    let dialled = [Call::Scan(false), Call::Connect(LAMP, random, 1)];
    assert_eq!(rig.take(), dialled);
}

#[test]
fn the_scan_goes_on_while_another_saved_light_is_still_looked_for() {
    let mut rig = Rig::with(|s| {
        s.devices.push(saved_lamp(LAMP, None));
        s.devices.push(saved_lamp(OTHER, None));
    });
    rig.core.connect_known(rig.now);
    assert_eq!(rig.take(), [Call::Scan(true)]);
    rig.event(BleEvent::ScanStarted);
    let public = Some(AddressType::Public);
    rig.see(OTHER, "ELK-BLEDOM");
    let other = rig.attempt(OTHER);
    assert_eq!(rig.take(), [Call::Connect(OTHER, public, other)]);
    rig.see(LAMP, "ELK-BLEDOM");
    let lamp = rig.attempt(LAMP);
    let dialled = [Call::Scan(false), Call::Connect(LAMP, public, lamp)];
    assert_eq!(rig.take(), dialled);
}

#[test]
fn a_saved_light_of_known_type_dials_at_once_while_the_other_is_scanned_for() {
    let random = Some(AddressType::Random);
    let (unknown, known) = (LAMP, OTHER);
    // Saved lights start in list order, so both orders are tried.
    for unknown_first in [true, false] {
        let mut rig = Rig::with(|s| {
            let (a, b) = (saved_lamp(unknown, None), saved_lamp(known, random));
            s.devices
                .extend(if unknown_first { [a, b] } else { [b, a] });
        });
        rig.core.connect_known(rig.now);
        let dial = Call::Connect(known, random, rig.attempt(known));
        let expected = if unknown_first {
            // The scan for the other light is not stopped by this dial.
            vec![Call::Scan(true), dial]
        } else {
            vec![Call::Scan(false), dial, Call::Scan(true)]
        };
        assert_eq!(rig.take(), expected);
        assert!(rig.core.links[&unknown].hunting);
        assert_eq!(rig.core.scan_for, Some(ScanFor::Saved));
        rig.event(BleEvent::ScanStarted);
        rig.answer(known, Some(NO_RESPONSE));
        rig.run(100);
        rig.take();
        rig.see(unknown, "ELK-BLEDOM");
        let attempt = rig.attempt(unknown);
        let public = Some(AddressType::Public);
        let dialled = [Call::Scan(false), Call::Connect(unknown, public, attempt)];
        assert_eq!(rig.take(), dialled);
    }
}

#[test]
fn any_failure_of_a_light_of_unknown_type_scans_for_it() {
    let mut rig = Rig::with(|s| s.devices.push(saved_lamp(LAMP, None)));
    rig.core.connect(LAMP);
    let attempt = rig.attempt(LAMP);
    assert_eq!(
        rig.take(),
        [Call::Scan(false), Call::Connect(LAMP, None, attempt)]
    );
    rig.event(BleEvent::Lost {
        address: LAMP,
        attempt,
        error: BleError::Other("timed out".into()),
    });
    assert_eq!(rig.take(), [Call::Disconnect(LAMP), Call::Scan(true)]);
}

#[test]
fn a_seen_light_without_a_type_that_keeps_failing_is_dialled_with_backoff() {
    let mut rig = Rig::with(|s| s.devices.push(saved_lamp(LAMP, None)));
    rig.core.connect_known(rig.now);
    rig.event(BleEvent::ScanStarted);
    // Windows does not tell the type of every address.
    rig.event(BleEvent::Seen {
        address: LAMP,
        address_type: None,
        name: "ELK-BLEDOM".into(),
        rssi: -60,
    });
    rig.take();
    rig.lose(LAMP);
    assert_eq!(rig.take(), [Call::Disconnect(LAMP)]);
    rig.run(1100);
    assert!(matches!(rig.take()[..], [Call::Connect(LAMP, None, _)]));
    // One Windows cannot find by its address needs the scan again.
    let attempt = rig.attempt(LAMP);
    rig.event(BleEvent::Lost {
        address: LAMP,
        attempt,
        error: BleError::Unreachable,
    });
    assert_eq!(rig.take(), [Call::Disconnect(LAMP), Call::Scan(true)]);
}

#[test]
fn a_light_windows_cannot_find_is_scanned_for_once_then_dialled_with_backoff() {
    let mut rig = Rig::connected();
    let attempt = rig.attempt(LAMP);
    let error = BleError::Unreachable;
    rig.event(BleEvent::Lost {
        address: LAMP,
        attempt,
        error,
    });
    assert_eq!(rig.take(), [Call::Disconnect(LAMP), Call::Scan(true)]);
    rig.event(BleEvent::ScanStarted);
    // The usual backoff would have dialled after a second.
    rig.run(5000);
    assert!(rig.take().is_empty());
    rig.run(7100);
    assert_eq!(rig.take(), [Call::Scan(false)]);
    // Not seen within the scan window: dialled once the wait is over.
    rig.run(2000);
    assert!(matches!(rig.take()[..], [Call::Connect(LAMP, ..)]));

    let attempt = rig.attempt(LAMP);
    let error = BleError::Unreachable;
    rig.event(BleEvent::Lost {
        address: LAMP,
        attempt,
        error,
    });
    assert_eq!(rig.take(), [Call::Disconnect(LAMP)]);
    rig.run(2100);
    assert!(matches!(rig.take()[..], [Call::Connect(LAMP, ..)]));
}

#[test]
fn a_light_that_first_failed_otherwise_is_still_scanned_for_when_unreachable() {
    // At the start of the PC the Bluetooth stack may not be up yet.
    let random = Some(AddressType::Random);
    let mut rig = Rig::with(|s| s.devices.push(saved_lamp(LAMP, random)));
    rig.core.connect_known(rig.now);
    rig.lose(LAMP);
    rig.run(1100);
    rig.take();
    let attempt = rig.attempt(LAMP);
    rig.event(BleEvent::Lost {
        address: LAMP,
        attempt,
        error: BleError::Unreachable,
    });
    assert_eq!(rig.take(), [Call::Disconnect(LAMP), Call::Scan(true)]);
}

#[test]
fn an_adapter_missing_at_the_start_is_tried_again_soon() {
    let mut rig = Rig::connected();
    let attempt = rig.attempt(LAMP);
    rig.event(BleEvent::Lost {
        address: LAMP,
        attempt,
        error: BleError::Radio(Radio::NoAdapter),
    });
    rig.run(1100);
    assert!(matches!(rig.take()[..], [_, Call::Connect(LAMP, ..)]));
}

#[test]
fn a_missing_adapter_is_rechecked_slowly_and_at_once_when_the_radio_is_back() {
    for radio in [Radio::NoAdapter, Radio::AccessDenied] {
        let mut rig = Rig::connected();
        // The quick tries of a missing adapter are over.
        if radio == Radio::NoAdapter {
            for _ in 0..5 {
                rig.lose(LAMP);
                rig.run(15_100);
            }
            rig.take();
        }
        let attempt = rig.attempt(LAMP);
        rig.event(BleEvent::Radio(radio));
        rig.event(BleEvent::Lost {
            address: LAMP,
            attempt,
            error: BleError::Radio(radio),
        });
        rig.run(59_000);
        assert_eq!(rig.take(), [Call::Disconnect(LAMP)], "{radio:?}");
        assert_eq!(rig.state(LAMP), LinkState::Reconnecting);
        if radio == Radio::NoAdapter {
            rig.run(1100);
        } else {
            rig.event(BleEvent::Radio(Radio::Ready));
            rig.run(10);
        }
        let calls = rig.take();
        assert!(matches!(calls[..], [Call::Connect(LAMP, ..)]), "{radio:?}");
    }
}

#[test]
fn a_radio_turned_off_is_not_dialled_until_it_is_back() {
    let mut rig = Rig::connected();
    let attempt = rig.attempt(LAMP);
    rig.event(BleEvent::Radio(Radio::Off));
    rig.event(BleEvent::Lost {
        address: LAMP,
        attempt,
        error: BleError::Radio(Radio::Off),
    });
    rig.run(59_000);
    assert_eq!(rig.take(), [Call::Disconnect(LAMP)]);
    rig.event(BleEvent::Radio(Radio::Ready));
    rig.run(10);
    assert!(matches!(rig.take()[..], [Call::Connect(LAMP, ..)]));
    // An "off" error while the radio itself says it is on keeps the usual backoff.
    let mut rig = Rig::connected();
    let attempt = rig.attempt(LAMP);
    rig.event(BleEvent::Lost {
        address: LAMP,
        attempt,
        error: BleError::Radio(Radio::Off),
    });
    rig.run(20_000);
    assert!(
        rig.take()
            .iter()
            .any(|c| matches!(c, Call::Connect(LAMP, ..)))
    );
}

#[test]
fn scanning_classifies_hides_unrelated_devices_and_ends() {
    let mut rig = Rig::new();
    rig.core.handle(Message::Scan(true), rig.now);
    assert!(!rig.snapshot().scanning);
    rig.event(BleEvent::ScanStarted);
    rig.see(LAMP, "ELK-BLEDOM");
    rig.see(OTHER, "ELK-*X");
    rig.see(Address(3), "LEDBLE-1");
    rig.see(Address(4), "Galaxy Buds");
    rig.see(Address(5), "");
    let snapshot = rig.snapshot();
    assert!(snapshot.scanning);
    let support: Vec<_> = snapshot.found.iter().map(|f| f.support).collect();
    let expected = [
        NameMatch::Supported,
        NameMatch::Encrypted,
        NameMatch::Unknown,
    ];
    assert_eq!(support, expected);
    rig.core.connect(OTHER);
    assert_eq!(rig.state(OTHER), LinkState::Unsupported);
    rig.run(12_100);
    assert!(!rig.snapshot().scanning);
    assert_eq!(rig.take(), [Call::Scan(true), Call::Scan(false)]);
}

#[test]
fn scan_failures_stay_distinct() {
    for radio in [Radio::Off, Radio::NoAdapter, Radio::AccessDenied] {
        let mut rig = Rig::new();
        let error = Some(BleError::Radio(radio));
        rig.event(BleEvent::ScanStopped(error));
        let snapshot = rig.snapshot();
        assert_eq!(snapshot.radio, radio);
        assert!(!snapshot.scanning && snapshot.scan_error.is_some());
    }
}

#[test]
fn commands_fan_out_to_every_controller() {
    let mut rig = Rig::connected();
    rig.see(OTHER, "ELK-BLEDOM");
    rig.core.connect(OTHER);
    rig.answer(OTHER, Some(NO_RESPONSE));
    rig.run(100);
    rig.take();
    rig.apply(LightAction::Power { on: true });
    rig.run(50);
    assert_eq!(rig.frames(), bytes(&[Frame::power(true); 2]));
}

#[test]
fn without_a_controller_nothing_changes_and_the_result_says_so() {
    let mut rig = Rig::new();
    rig.apply(color(1, 1, 1));
    rig.run(100);
    let snapshot = rig.snapshot();
    assert_eq!(snapshot.last_apply, Some(ApplyOutcome::NoDevice));
    assert_eq!(snapshot.light, LightState::default());
    assert!(rig.take().is_empty());
}

#[test]
fn effect_sends_power_and_speed_first() {
    let mut rig = Rig::connected();
    let effect = effect_by_id("jump_3").unwrap();
    rig.apply(LightAction::Effect { effect, speed: 70 });
    rig.run(300);
    let expected = [Frame::power(true), Frame::speed(70), Frame::effect(effect)];
    assert_eq!(rig.frames(), bytes(&expected));
    assert_eq!(lock(&rig.core.shared.base).color(rig.now), None);
}

#[test]
fn a_gradient_streams_at_twenty_hertz_until_replaced() {
    let mut rig = Rig::connected();
    rig.apply(gradient());
    rig.run(1000);
    rig.take();
    rig.run(1000);
    let sent = rig.frames();
    assert!((18..=21).contains(&sent.len()), "{}", sent.len());
    assert!(sent.iter().all(|f| f[7] == 0x20));
    rig.apply(color(9, 9, 9));
    rig.run(1500);
    assert_eq!(
        rig.frames().last(),
        Some(Frame::color(rgb(9, 9, 9)).bytes())
    );
    rig.run(3000);
    assert!(rig.take().is_empty());
    let wake = rig.core.next_wake(rig.now);
    let flush = rig.core.shared.store.flush_at();
    assert_eq!(wake, flush, "nothing but saving may wake an idle engine");
}

#[test]
fn a_fade_reaches_its_target_and_stores_it() {
    let mut rig = Rig::connected();
    rig.apply(LightAction::Brightness { percent: 0 });
    rig.apply(LightAction::Fade {
        color: rgb(255, 200, 100),
        brightness: 80,
        seconds: 4,
    });
    rig.run(2000);
    let halfway = rig.snapshot().light.brightness.unwrap();
    assert!((35..=45).contains(&halfway), "{halfway}");
    rig.run(2500);
    let light = rig.snapshot().light.clone();
    assert_eq!(light.look, Some(color(255, 200, 100)));
    assert_eq!(light.brightness, Some(80));
    assert_eq!(rig.core.shared.store.get().light, light);
    let sent = rig.frames();
    assert!(sent.contains(Frame::brightness(80).bytes()));
    let target = *Frame::color(rgb(255, 200, 100)).bytes();
    assert!(sent.contains(&target));
}

#[test]
fn an_overlay_covers_the_base_and_restores_it_exactly() {
    let effect = effect_by_id("breathe_blue").unwrap();
    let looks = [
        (color(40, 50, 60), vec![Frame::color(rgb(40, 50, 60))]),
        (
            LightAction::Effect { effect, speed: 30 },
            vec![Frame::speed(30), Frame::effect(effect)],
        ),
    ];
    for (look, restored) in looks {
        let mut rig = Rig::connected();
        rig.apply(LightAction::Brightness { percent: 60 });
        rig.apply(color(50, 50, 50));
        rig.run(500);
        rig.take();
        rig.overlay(OverlaySource::Game, Some(RED));
        rig.run(100);
        // Remembered, not sent.
        rig.apply(look);
        rig.run(900);
        let sent = rig.frames();
        assert!(
            sent.iter().all(|f| f[2] == 0x05 && f[7] == 0x20),
            "{sent:?}"
        );
        assert_eq!(sent.last(), Some(Frame::color_stream(RED).bytes()));
        assert!(largest_step(&colors(&sent)) < 0.2);
        assert_eq!(rig.snapshot().overlay, Some(OverlaySource::Game));

        rig.apply(LightAction::Brightness { percent: 25 });
        rig.run(900);
        let sent = rig.frames();
        let level = sent.iter().rfind(|f| f[2] == 0x01);
        assert_eq!(level, Some(Frame::brightness(25).bytes()));

        rig.overlay(OverlaySource::Game, None);
        rig.run(2500);
        let sent = rig.frames();
        let last: Vec<_> = sent.iter().filter(|f| f[2] != 0x01).copied().collect();
        assert_eq!(last[last.len() - restored.len()..], bytes(&restored));
        assert!(rig.core.next_wake(rig.now).is_none_or(|at| at > rig.now));
    }
}

#[test]
fn brightness_changed_below_an_overlay_is_applied_at_once() {
    for source in [OverlaySource::Game, OverlaySource::Audio] {
        let mut rig = Rig::connected();
        rig.apply(color(50, 50, 50));
        rig.apply(LightAction::Brightness { percent: 60 });
        rig.run(500);
        rig.overlay(source, Some(RED));
        rig.run(500);
        rig.take();
        rig.apply(LightAction::Brightness { percent: 25 });
        // The overlay keeps moving while the level does.
        for i in 0..20 {
            rig.overlay(source, Some(rgb(255, i * 4, 0)));
            rig.run(50);
        }
        let sent = rig.frames();
        let level = sent.iter().rfind(|f| f[2] == 0x01);
        assert_eq!(level, Some(Frame::brightness(25).bytes()), "{source:?}");
        assert!(colors(&sent).len() >= 10, "{sent:?}");
    }
}

#[test]
fn a_fade_below_an_overlay_does_not_move_its_brightness() {
    let mut rig = Rig::connected();
    rig.apply(color(50, 50, 50));
    rig.apply(LightAction::Brightness { percent: 80 });
    rig.run(500);
    rig.overlay(OverlaySource::Audio, Some(RED));
    rig.run(500);
    rig.take();
    rig.apply(LightAction::Fade {
        color: rgb(0, 0, 255),
        brightness: 20,
        seconds: 10,
    });
    rig.run(9000);
    let sent = rig.frames();
    assert!(sent.iter().all(|f| f[2] != 0x01), "{sent:?}");
}

#[test]
fn a_software_effect_pauses_under_an_overlay_and_resumes() {
    let mut rig = Rig::connected();
    rig.apply(gradient());
    rig.run(500);
    rig.overlay(OverlaySource::Audio, Some(GREEN));
    rig.run(1500);
    rig.take();
    rig.run(3000);
    let steady = rig.frames();
    assert!(steady.len() <= 3, "a steady overlay is only refreshed");
    assert!(
        steady
            .iter()
            .all(|f| f == Frame::color_stream(GREEN).bytes())
    );
    rig.overlay(OverlaySource::Audio, None);
    rig.run(1000);
    let last = rig.frames().pop().unwrap();
    assert_eq!(last[7], 0x20);
    assert_ne!(&last, Frame::color_stream(GREEN).bytes());
}

#[test]
fn game_wins_over_audio() {
    let mut rig = Rig::connected();
    rig.overlay(OverlaySource::Game, Some(RED));
    rig.overlay(OverlaySource::Audio, Some(GREEN));
    rig.run(100);
    assert_eq!(rig.frames(), bytes(&[Frame::color_stream(RED)]));
    rig.overlay(OverlaySource::Game, None);
    rig.run(1000);
    let sent = colors(&rig.frames());
    assert_eq!(sent.last(), Some(&GREEN.into()));
    assert!(largest_step(&sent) < 0.25);
}

#[test]
fn power_off_wins_over_overlays() {
    let mut rig = Rig::connected();
    rig.apply(color(40, 50, 60));
    rig.overlay(OverlaySource::Game, Some(RED));
    rig.run(300);
    rig.take();
    rig.apply(LightAction::Power { on: false });
    rig.run(100);
    rig.overlay(OverlaySource::Game, Some(GREEN));
    rig.run(700);
    let sent = rig.frames();
    let dark = bytes(&[Frame::color_stream(rgb(0, 0, 0)), Frame::power(false)]);
    assert_eq!(sent[sent.len() - 2..], dark, "fades down, then goes off");
    assert!(largest_step(&colors(&sent)) < 0.2);
    rig.run(3000);
    rig.overlay(OverlaySource::Game, None);
    rig.run(100);
    assert!(rig.frames().is_empty());
    rig.apply(LightAction::Power { on: true });
    rig.run(1500);
    let sent = rig.frames();
    assert_eq!(sent.first(), Some(Frame::power(true).bytes()));
    assert_eq!(sent.last(), Some(Frame::color(rgb(40, 50, 60)).bytes()));
}

#[test]
fn an_overlay_without_a_known_base_ends_in_the_default_colour() {
    let mut rig = Rig::connected();
    rig.overlay(OverlaySource::Game, Some(RED));
    rig.run(100);
    rig.take();
    rig.overlay(OverlaySource::Game, None);
    rig.run(1500);
    let last = rig.frames().pop();
    assert_eq!(last, Some(*Frame::color(DEFAULT_COLOR).bytes()));
}

#[test]
fn schedules_run_once_and_one_shots_disable_themselves() {
    let start = WALL.get();
    let mut rig = Rig::with(|s| s.schedules.push(sched(22, 0)));
    rig.see(LAMP, "ELK-BLEDOM");
    rig.core.connect(LAMP);
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.run(100);
    assert!(rig.snapshot().last_schedule.is_none());
    WALL.set(LocalTime::new(2026, 10, 30, 22, 0, 5));
    rig.run(100);
    let run = rig.snapshot().last_schedule.clone().unwrap();
    assert_eq!(run.outcome, Some(ApplyOutcome::Sent));
    assert_eq!(rig.frames().last(), Some(Frame::power(false).bytes()));
    assert!(!rig.core.shared.store.get().schedules[0].enabled);
    assert!(rig.core.scheduler.wait(WALL.get()).is_none());
    WALL.set(start);
}

#[test]
fn a_missed_one_shot_is_reported_and_disabled() {
    let start = WALL.get();
    WALL.set(LocalTime::new(2026, 10, 30, 21, 0, 0));
    let mut rig = Rig::with(|s| s.schedules.push(sched(22, 0)));
    rig.run(100);
    WALL.set(LocalTime::new(2026, 10, 30, 23, 30, 0));
    rig.run(100);
    let run = rig.snapshot().last_schedule.clone().unwrap();
    assert_eq!(run.outcome, None);
    assert!(!rig.core.shared.store.get().schedules[0].enabled);
    WALL.set(start);
}

#[test]
fn the_threaded_engine_connects_applies_saves_and_stops() {
    let dir = TempDir::new();
    let (store, _) = Store::open(dir.file(), None).unwrap();
    let known = KnownDevice {
        address: LAMP,
        name: "ELK-BLEDOM".into(),
        alias: None,
        auto_connect: true,
        strip: StripProfile::default(),
        address_type: Some(AddressType::Public),
    };
    store.update(|s| s.devices.push(known)).unwrap();
    let (changed, changes) = channel();
    let calls = Fake::default();
    let fake = calls.clone();
    let sink: Arc<Mutex<Option<Sink>>> = Arc::default();
    let slot = sink.clone();
    let make = move |s: Sink| {
        *lock(&slot) = Some(s);
        fake
    };
    let engine = Engine::start_with(store, make, move || {
        let _ = changed.send(());
    })
    .unwrap();
    let sink = lock(&sink).take().unwrap();
    sink(BleEvent::Connected {
        address: LAMP,
        attempt: 1,
        write: Some(NO_RESPONSE),
        identity: None,
    });
    while engine.snapshot().devices[0].state != LinkState::Ready {
        changes.recv_timeout(Duration::from_secs(60)).unwrap();
    }
    engine.apply(color(4, 5, 6)).unwrap();
    while engine.snapshot().last_apply.is_none() {
        changes.recv_timeout(Duration::from_secs(60)).unwrap();
    }
    assert_eq!(engine.base_color(), Some([4, 5, 6]));
    engine.rename(LAMP, " Masa ").unwrap();
    assert!(engine.rename(OTHER, "x").is_err());
    assert!(
        engine
            .apply(LightAction::Brightness { percent: 101 })
            .is_err()
    );
    engine.save_schedule(sched(22, 1)).unwrap();
    let handle = (*engine).clone();
    engine.shutdown().unwrap();
    assert_eq!(handle.start_scan(), Err(EngineError::Stopped));

    let (store, problems) = Store::open(dir.file(), None).unwrap();
    let saved = store.get();
    assert!(problems.is_empty());
    assert_eq!(saved.devices[0].alias.as_deref(), Some("Masa"));
    assert_eq!(saved.light.look, Some(color(4, 5, 6)));
    assert_eq!(saved.schedules.len(), 1);
}

/// Connects and confirms every write at once, like a healthy controller.
struct Echo(Sink, Arc<Mutex<Vec<[u8; 9]>>>);

impl Transport for Echo {
    fn start_scan(&mut self) {}
    fn stop_scan(&mut self) {}
    fn disconnect(&mut self, _: Address) {}
    fn connect(&mut self, address: Address, _: Option<AddressType>, attempt: u64) {
        (self.0)(BleEvent::Connected {
            address,
            attempt,
            write: Some(NO_RESPONSE),
            identity: None,
        });
    }
    fn write(&mut self, address: Address, bytes: &[u8; 9], _: bool) -> Result<(), BleError> {
        lock(&self.1).push(*bytes);
        (self.0)(BleEvent::Written {
            address,
            attempt: 1,
            error: None,
        });
        Ok(())
    }
}

#[test]
fn an_overlay_without_a_look_below_settles_on_the_default_colour() {
    let dir = TempDir::new();
    let (store, _) = Store::open(dir.file(), None).unwrap();
    store
        .update(|s| {
            s.devices.push(KnownDevice {
                address: LAMP,
                name: "ELK-BLEDOM".into(),
                alias: None,
                auto_connect: true,
                strip: StripProfile::default(),
                address_type: Some(AddressType::Public),
            });
        })
        .unwrap();
    let written = Arc::new(Mutex::new(Vec::new()));
    let log = written.clone();
    let engine = Engine::start_with(store, move |sink| Echo(sink, log), || {}).unwrap();
    while engine.snapshot().devices[0].state != LinkState::Ready {
        std::thread::sleep(Duration::from_millis(5));
    }
    let settles_on = |want: [u8; 3]| {
        let until = Instant::now() + Duration::from_secs(60);
        while engine.moving() || engine.shown().map(|(c, _)| c) != Some(want) {
            assert!(
                Instant::now() < until,
                "{:?} {}",
                engine.shown(),
                engine.moving()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    engine
        .set_overlay(OverlaySource::Game, Some([200, 0, 0]))
        .unwrap();
    settles_on([200, 0, 0]);
    engine.set_overlay(OverlaySource::Game, None).unwrap();
    // No look is known, so the app cannot tell this colour; it must still hear the glide end.
    assert_eq!(engine.base_color(), None);
    settles_on(DEFAULT_COLOR.into());
    engine.shutdown().unwrap();
}

#[test]
fn stopping_right_after_an_overlay_leaves_the_base_look_on_the_strip() {
    let dir = TempDir::new();
    let (store, _) = Store::open(dir.file(), None).unwrap();
    store
        .update(|s| {
            s.devices.push(KnownDevice {
                address: LAMP,
                name: "ELK-BLEDOM".into(),
                alias: None,
                auto_connect: true,
                strip: StripProfile::default(),
                address_type: Some(AddressType::Public),
            });
        })
        .unwrap();
    let written = Arc::new(Mutex::new(Vec::new()));
    let log = written.clone();
    let engine = Engine::start_with(store, move |sink| Echo(sink, log), || {}).unwrap();
    let wait_for = |frame: Frame| {
        let until = Instant::now() + Duration::from_secs(60);
        while lock(&written).last() != Some(frame.bytes()) {
            assert!(Instant::now() < until, "{:?}", lock(&written));
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    while engine.snapshot().devices[0].state != LinkState::Ready {
        std::thread::sleep(Duration::from_millis(5));
    }
    engine.apply(color(4, 5, 6)).unwrap();
    wait_for(Frame::color(rgb(4, 5, 6)));
    let shown = |want: [u8; 3]| {
        let until = Instant::now() + Duration::from_secs(60);
        while engine.shown().map(|(c, _)| c) != Some(want) {
            assert!(Instant::now() < until, "{:?}", engine.shown());
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    shown([4, 5, 6]);
    engine
        .set_overlay(OverlaySource::Game, Some([200, 0, 0]))
        .unwrap();
    assert_eq!(engine.overlay_color(OverlaySource::Game), Some([200, 0, 0]));
    wait_for(Frame::color_stream(rgb(200, 0, 0)));
    // The preview follows the overlay, not the look below it.
    shown([200, 0, 0]);
    engine.set_overlay(OverlaySource::Game, None).unwrap();
    shown([4, 5, 6]);
    engine.shutdown().unwrap();
    let frames = lock(&written);
    assert_eq!(frames.last(), Some(Frame::color(rgb(4, 5, 6)).bytes()));
}

/// Most opposing luminance swings in any second of the streamed colours. One flash is two of them.
fn worst_swings(rig: &mut Rig, seconds: u64, mut each_tick: impl FnMut(&mut Rig, u64)) -> usize {
    let (mut low, mut high, mut rising, mut times) = (1.0f32, 0.0f32, None, vec![]);
    for tick in 0..seconds * 20 {
        each_tick(rig, tick);
        rig.run(50);
        for f in rig.frames().iter().filter(|f| f[2] == 0x05) {
            let v = signals([f[4], f[5], f[6]])[0];
            (low, high) = (low.min(v), high.max(v));
            if rising != Some(true) && v - low >= THRESHOLDS[0] {
                (rising, high) = (Some(true), v);
                times.push(tick);
            } else if rising != Some(false) && high - v >= THRESHOLDS[0] {
                (rising, low) = (Some(false), v);
                times.push(tick);
            }
        }
    }
    let within = |t: u64| times.iter().filter(|u| (t..t + 20).contains(*u)).count();
    times.iter().map(|t| within(*t)).max().unwrap_or(0)
}

fn lamp(brightness: Option<u8>, strip: StripProfile) -> Rig {
    let mut rig = Rig::with(|s| {
        s.light.brightness = brightness;
        s.devices.push(KnownDevice {
            address: LAMP,
            name: "ELK-BLEDOM".into(),
            alias: None,
            auto_connect: true,
            strip,
            address_type: None,
        });
    });
    rig.core.connect(LAMP);
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.run(500);
    rig.take();
    rig
}

#[test]
fn the_first_overlay_of_a_run_brings_the_stored_brightness() {
    let mut rig = lamp(Some(26), StripProfile::default());
    rig.overlay(OverlaySource::Game, Some(rgb(46, 23, 17)));
    rig.run(1000);
    let sent = rig.frames();
    assert!(sent.contains(Frame::brightness(26).bytes()), "{sent:?}");
    let last = sent.iter().rfind(|f| f[2] == 0x05);
    let dim = Frame::color_stream(rgb(46, 23, 17));
    assert_eq!(
        last,
        Some(dim.bytes()),
        "levels above black are not changed"
    );
}

#[test]
fn a_dark_scene_ends_in_black_that_is_delivered_and_repeated() {
    let mut rig = lamp(Some(26), StripProfile::default());
    rig.overlay(OverlaySource::Game, Some(rgb(156, 191, 255)));
    rig.run(1000);
    rig.take();
    rig.overlay(OverlaySource::Game, Some(rgb(3, 2, 1)));
    rig.run(1000);
    let black = *Frame::color_stream(rgb(0, 0, 0)).bytes();
    assert_eq!(rig.frames().last(), Some(&black));
    rig.run(3000);
    let repeats = rig.frames();
    assert!((2..=4).contains(&repeats.len()), "{}", repeats.len());
    assert!(repeats.iter().all(|f| *f == black));
}

#[test]
fn darkness_by_power_survives_a_lost_link_and_is_undone_at_the_end() {
    let strip = StripProfile {
        dark_by_power: true,
        ..StripProfile::default()
    };
    let mut rig = lamp(None, strip);
    rig.apply(color(200, 100, 0));
    rig.run(1000);
    rig.overlay(OverlaySource::Game, Some(rgb(0, 0, 0)));
    rig.run(1500);
    assert!(!rig.frames().contains(Frame::power(false).bytes()));
    rig.run(1500);
    let off = bytes(&[Frame::power(false)]);
    assert_eq!(rig.frames().last(), Some(&off[0]));
    assert_eq!(rig.snapshot().light.power, Some(true), "the user's own");
    rig.run(5000);
    assert!(rig.frames().is_empty());

    rig.lose(LAMP);
    rig.run(1100);
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.run(3000);
    assert_eq!(rig.frames().last(), Some(&off[0]));
    // Quitting ends the overlay, and then the base look is back.
    rig.overlay(OverlaySource::Game, None);
    rig.run(2000);
    let sent = rig.frames();
    assert_eq!(sent[0], *Frame::power(true).bytes());
    let base = Frame::color(rgb(200, 100, 0));
    assert_eq!(sent.last(), Some(base.bytes()));

    // The next run cannot know whether the last one ended in the dark.
    let mut rig = lamp(None, strip);
    rig.overlay(OverlaySource::Game, Some(GREEN));
    rig.run(500);
    assert_eq!(rig.frames()[0], *Frame::power(true).bytes());
}

#[test]
fn measuring_bypasses_the_profile_and_gives_everything_back() {
    let strip = StripProfile {
        gain: [255, 128, 128],
        scale_brightness: true,
        ..StripProfile::default()
    };
    let mut rig = lamp(None, strip);
    rig.apply(LightAction::Brightness { percent: 50 });
    rig.apply(color(200, 200, 200));
    rig.run(1000);
    let own = *Frame::color(rgb(100, 50, 50)).bytes();
    assert_eq!(rig.frames().last(), Some(&own));

    rig.overlay(OverlaySource::Game, Some(GREEN));
    let measure = |rig: &mut Rig, color, level| {
        let shared = &rig.core.shared;
        shared.measure_level.store(level, Ordering::Relaxed);
        rig.overlay(OverlaySource::Measure, color);
        rig.run(1500);
        let sent = rig.frames();
        let last = |command| sent.iter().rfind(|f| f[2] == command).copied();
        (last(0x05), last(0x01))
    };
    let shown = |r, g, b, level| {
        let color = Frame::color_stream(rgb(r, g, b));
        (
            Some(*color.bytes()),
            Some(*Frame::brightness(level).bytes()),
        )
    };
    assert_eq!(
        measure(&mut rig, Some(rgb(2, 0, 0)), 100).0,
        shown(2, 0, 0, 100).0
    );
    let white = rgb(200, 200, 200);
    assert_eq!(measure(&mut rig, Some(white), 20), shown(200, 200, 200, 20));
    // Back to the game, dimmed by the profile and not by the controller.
    assert_eq!(measure(&mut rig, None, 100), shown(0, 64, 0, 100));
    rig.overlay(OverlaySource::Game, None);
    rig.run(2000);
    assert_eq!(rig.frames().last(), Some(&own));

    // Without a brightness of its own the light is not left at the one of the test.
    let mut rig = lamp(None, StripProfile::default());
    measure(&mut rig, Some(white), 20);
    assert_eq!(measure(&mut rig, None, 20).1, shown(0, 0, 0, 100).1);
}

#[test]
fn no_stream_flashes_more_than_three_times_a_second() {
    let mut rig = Rig::connected();
    let strobe = |rig: &mut Rig, tick: u64| {
        // Just small enough to be followed at full speed.
        let level = if tick % 6 < 3 { 255 } else { 45 };
        rig.overlay(OverlaySource::Audio, Some(rgb(level, level, level)));
    };
    let worst = worst_swings(&mut rig, 10, strobe);
    assert!((4..=MAX_TRANSITIONS).contains(&worst), "music: {worst}");

    // A colour that had to wait is shown without another event.
    strobe(&mut rig, 0);
    rig.run(2500);
    let last = colors(&rig.frames()).last().copied();
    assert_eq!(last, Some([255; 3]));
    rig.overlay(OverlaySource::Audio, None);
}

/// Red on the wire over time, in ms, with a game that reports `health` over a blue light.
fn heartbeat(softness: f32, health: f32) -> Vec<(u64, u8)> {
    use lantern_game::{GameEvent, Reactor, ReactorConfig};
    let mut rig = lamp(Some(26), StripProfile::default());
    rig.apply(color(0, 0, 255));
    rig.run(1000);
    rig.take();
    let mut reactor = Reactor::new(ReactorConfig {
        softness,
        ..ReactorConfig::default()
    });
    reactor.event(&GameEvent::Health(Some(health)), rig.now);
    let mut seen = Vec::new();
    for t in 0..1500 {
        if reactor.next_wake().is_some_and(|at| rig.now >= at) {
            let shown = reactor.tick([0, 0, 255], rig.now);
            rig.overlay(OverlaySource::Game, shown.map(Rgb::from));
        }
        rig.run(10);
        let sent = colors(&rig.frames());
        seen.extend(sent.into_iter().map(|c| (t * 10, c[0])));
    }
    seen
}

#[test]
fn a_heartbeat_reaches_the_strip_as_a_double_beat() {
    for softness in [0.0, 0.5, 1.0] {
        // Near death the heart beats slower and weaker.
        for (health, period, strong) in [(0.17, 1300, 110), (0.09, 1590, 90), (0.01, 1870, 60)] {
            let all = heartbeat(softness, health);
            // The change from the light before takes the first seconds.
            let seen: Vec<_> = all.iter().filter(|s| s.0 >= 4000).copied().collect();
            let mut peaks: Vec<(u64, u8)> = Vec::new();
            for w in seen.windows(3) {
                if w[1].1 > 15 && w[0].1 < w[1].1 && w[1].1 >= w[2].1 {
                    peaks.push(w[1]);
                }
            }
            let first = peaks.windows(2).position(|p| p[1].0 - p[0].0 > 400);
            let cycles: Vec<_> = peaks[first.unwrap() + 1..]
                .as_chunks::<2>()
                .0
                .iter()
                .collect();
            assert!(cycles.len() >= 3, "{peaks:?}");
            for pair in &cycles {
                let [lub, dub] = [pair[0], pair[1]];
                assert!((200..=300).contains(&(dub.0 - lub.0)), "{pair:?}");
                assert!(
                    lub.1 > strong && dub.1 < lub.1 && dub.1 > lub.1 / 3,
                    "{pair:?}"
                );
                let between = seen.iter().filter(|s| (lub.0..dub.0).contains(&s.0));
                let dip = between.map(|s| s.1).min().unwrap();
                assert!(dip < dub.1 / 2, "{dip} {pair:?}");
            }
            for next in cycles.windows(2) {
                let gap = next[1][0].0 - next[0][0].0;
                assert!(gap.abs_diff(period) <= 100, "{gap}");
            }
            assert!(seen.iter().any(|s| s.1 == 0), "the rest is dark");
            // One flash is a rise and a fall of 10 % of the range.
            let rises = seen.windows(2).filter(|w| w[0].1 < 25 && w[1].1 >= 25);
            let rises: Vec<u64> = rises.map(|w| w[1].0).collect();
            assert!(
                rises
                    .iter()
                    .all(|t| { rises.iter().filter(|u| (*t..t + 1000).contains(*u)).count() <= 3 })
            );
        }
    }
}

#[test]
fn a_fast_software_effect_stays_below_the_flash_limit() {
    let mut rig = Rig::connected();
    rig.apply(LightAction::Gradient {
        colors: vec![rgb(255, 255, 255); 8],
        period_seconds: 2,
        style: GradientStyle::Breathe,
    });
    let worst = worst_swings(&mut rig, 10, |_, _| {});
    assert!((4..=MAX_TRANSITIONS).contains(&worst), "{worst}");
}

#[test]
fn a_stored_animation_runs_again_after_an_overlay() {
    let mut rig = Rig::with(|s| s.light.look = Some(gradient()));
    rig.see(LAMP, "ELK-BLEDOM");
    rig.core.connect(LAMP);
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.run(1000);
    rig.overlay(OverlaySource::Game, Some(GREEN));
    rig.run(1000);
    rig.overlay(OverlaySource::Game, None);
    rig.run(500);
    rig.take();
    rig.run(1000);
    assert!(rig.frames().len() > 10, "the strip froze on one colour");
}

/// Runs and returns the colours and when the last of them came, in ms.
fn watch(rig: &mut Rig, ms: u64) -> (Vec<[u8; 3]>, u64) {
    let (mut seen, mut last) = (Vec::new(), 0);
    for t in 0..ms / 10 {
        rig.run(10);
        let new = colors(&rig.frames());
        if !new.is_empty() {
            last = t * 10;
        }
        seen.extend(new);
    }
    (seen, last)
}

#[test]
fn a_new_colour_is_soft_and_quick() {
    let mut rig = Rig::connected();
    rig.apply(color(0, 0, 255));
    rig.run(1000);
    rig.take();
    rig.apply(color(255, 160, 0));
    let (seen, settled) = watch(&mut rig, 1000);
    // The first step is from black to the lowest level that shows.
    assert!(largest_step(&seen) < 0.32, "{}", largest_step(&seen));
    assert!((300..=700).contains(&settled), "{settled}");
    assert_eq!(seen.last(), Some(&[255, 160, 0]));
    // Nearly 60 % of the way after three frames.
    assert!(perceived(seen[2])[0] > 0.55, "{seen:?}");
}

#[test]
fn a_dragged_colour_follows_the_pointer_150_ms_behind() {
    let mut rig = Rig::connected();
    rig.apply(color(0, 0, 0));
    rig.run(1000);
    let at = |ms: u64| light_of(ms as f32 / 2000.0);
    for ms in (0..1500).step_by(20) {
        rig.apply(color(at(ms), 0, 0));
        rig.run(20);
    }
    let shown = perceived(*colors(&rig.frames()).last().unwrap())[0];
    let behind = 1.5 - shown * 2.0;
    assert!((0.1..=0.25).contains(&behind), "{behind}");
}

fn light_of(level: f32) -> u8 {
    lantern_flash::light([level; 3])[0]
}

#[test]
fn sources_take_over_softly_but_do_not_slow_each_other_down() {
    let mut rig = Rig::connected();
    rig.apply(color(0, 0, 255));
    rig.run(1000);
    rig.take();
    // Music starts far from the base, so the change is slow.
    rig.overlay(OverlaySource::Audio, Some(RED));
    let (seen, settled) = watch(&mut rig, 1500);
    // The largest step is the old channel leaving its lowest level, under the risen new colour.
    assert!(largest_step(&seen) < 0.24, "{}", largest_step(&seen));
    assert!((500..=1100).contains(&settled), "{settled}");
    // A reaction starts at the colour below it, so nothing is added to its own rise.
    rig.overlay(OverlaySource::Game, Some(RED));
    rig.run(50);
    rig.take();
    for level in 0..=4u8 {
        rig.overlay(OverlaySource::Game, Some(rgb(255, level * 60, level * 60)));
        rig.run(50);
    }
    rig.run(50);
    let last = *colors(&rig.frames()).last().unwrap();
    assert!(last[1] > 200, "{last:?}");
    // The end of both goes back as softly.
    rig.run(1000);
    rig.take();
    rig.overlay(OverlaySource::Game, None);
    rig.overlay(OverlaySource::Audio, None);
    let (seen, settled) = watch(&mut rig, 2000);
    assert!(largest_step(&seen) < 0.16, "{}", largest_step(&seen));
    assert!((500..=1200).contains(&settled), "{settled}");
    assert_eq!(seen.last(), Some(&[0, 0, 255]));
}

#[test]
fn hardware_effects_fade_by_brightness() {
    let mut rig = Rig::connected();
    let [wave, jump] = ["breathe_blue", "jump_3"].map(|id| effect_by_id(id).unwrap());
    rig.apply(LightAction::Brightness { percent: 80 });
    rig.apply(color(0, 0, 255));
    rig.run(1000);
    rig.take();
    let looks = [
        LightAction::Effect {
            effect: wave,
            speed: 40,
        },
        LightAction::Effect {
            effect: jump,
            speed: 60,
        },
        color(255, 0, 0),
    ];
    for look in looks {
        rig.apply(look.clone());
        rig.run(2500);
        let sent = rig.frames();
        let switch = match look {
            LightAction::Effect { effect, .. } => Frame::effect(effect),
            _ => Frame::color(rgb(255, 0, 0)),
        };
        let switch = sent.iter().position(|f| f == switch.bytes()).unwrap();
        let dark = |f: &[u8; 9]| f[2] == 0x01 && f[3] == 0;
        assert!(sent[..switch].iter().any(dark), "{sent:?}");
        let last = sent.iter().rfind(|f| f[2] == 0x01);
        assert_eq!(last, Some(Frame::brightness(80).bytes()));
    }
    // A new speed neither fades nor restarts the brightness.
    let effect = LightAction::Effect {
        effect: wave,
        speed: 40,
    };
    rig.apply(effect);
    rig.run(2500);
    rig.take();
    rig.apply(LightAction::Effect {
        effect: wave,
        speed: 41,
    });
    rig.run(1000);
    let sent = rig.frames();
    assert_eq!(sent[..2], bytes(&[Frame::speed(41), Frame::effect(wave)]));
    assert!(sent[2..].iter().all(|f| f == Frame::brightness(80).bytes()));
}

#[test]
fn a_light_that_its_own_timer_switches_on_is_not_left_dark() {
    let mut rig = Rig::with(|s| {
        s.schedules.push(Schedule {
            actions: vec![LightAction::Power { on: true }],
            weekday_mask: 0x7F,
            on_controller: true,
            ..sched(7, 0)
        });
    });
    rig.see(LAMP, "ELK-BLEDOM");
    rig.core.connect(LAMP);
    rig.answer(LAMP, Some(NO_RESPONSE));
    rig.apply(color(200, 100, 0));
    rig.run(1000);
    rig.take();
    rig.apply(LightAction::Power { on: false });
    rig.run(1000);
    assert_eq!(rig.frames(), bytes(&[Frame::power(false)]));
}

fn fading(before: u8, target: u8) -> Rig {
    let mut rig = Rig::connected();
    rig.apply(LightAction::Brightness { percent: before });
    rig.apply(LightAction::Fade {
        color: rgb(255, 200, 100),
        brightness: target,
        seconds: 4,
    });
    rig.run(1000);
    let level = rig.snapshot().light.brightness.unwrap();
    assert_ne!(level, before.max(target), "the fade is under way");
    rig
}

fn saved(rig: &mut Rig) -> Option<u8> {
    let shown = rig.snapshot().light.brightness;
    assert_eq!(rig.core.shared.store.get().light.brightness, shown);
    shown
}

#[test]
fn an_interrupted_fade_never_leaves_the_light_dark() {
    let interrupts = [
        color(9, 9, 9),
        LightAction::White { kelvin: 4000 },
        gradient(),
        LightAction::Effect {
            effect: effect_by_id("breathe_blue").unwrap(),
            speed: 30,
        },
        LightAction::Power { on: false },
    ];
    for (before, target) in [(0, 80), (90, 20)] {
        for action in &interrupts {
            let mut rig = fading(before, target);
            rig.apply(action.clone());
            let kept = before.max(target);
            assert_eq!(saved(&mut rig), Some(kept), "{action:?}");
            rig.run(2500);
            let sent = rig.frames();
            let level = sent.iter().rfind(|f| f[2] == 0x01);
            let off = *action == (LightAction::Power { on: false });
            assert!(
                off || level.is_none_or(|f| f == Frame::brightness(kept).bytes()),
                "{action:?} {before} {target} {level:?}"
            );
            if off {
                rig.apply(LightAction::Power { on: true });
                assert_eq!(saved(&mut rig), Some(kept));
            }
        }
    }
}

#[test]
fn a_schedule_without_brightness_interrupts_a_fade_softly() {
    let mut rig = fading(0, 80);
    let schedule = Schedule {
        actions: vec![color(9, 9, 9)],
        ..sched(7, 0)
    };
    rig.core.run_schedule(schedule, false, rig.now);
    assert_eq!(saved(&mut rig), Some(80));
}

#[test]
fn an_explicit_brightness_wins_over_a_running_fade() {
    let mut rig = fading(0, 80);
    rig.apply(LightAction::Brightness { percent: 30 });
    rig.apply(color(9, 9, 9));
    assert_eq!(saved(&mut rig), Some(30));
}

#[test]
fn a_fade_that_replaces_a_fade_keeps_the_higher_level() {
    let mut rig = fading(90, 20);
    rig.apply(LightAction::Fade {
        color: rgb(40, 50, 60),
        brightness: 10,
        seconds: 4,
    });
    rig.run(500);
    rig.apply(color(9, 9, 9));
    assert_eq!(saved(&mut rig), Some(90));
}
