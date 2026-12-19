//! Prints what a light shows through the real engine for a made-up song and for a hit in a game:
//! the perceived level of the red channel in percent, one number per frame. The first line for the
//! hit is how it was before the fades (80 ms attack, mixed in PWM values).

#[path = "../../audio/tests/synth/mod.rs"]
mod synth;

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use lantern_audio::{AudioAnalyzer, AudioConfig, ReactiveMapper};
use lantern_core::{
    action::LightAction,
    ble::{Address, AddressType, BleError, BleEvent, Sink, Transport, WriteSupport},
    engine::{DeviceStatus, Engine, LinkState, OverlaySource},
    store::{KnownDevice, Store},
};
use lantern_game::{GameEvent, Reactor, ReactorConfig};

const LAMP: Address = Address(1);
const BLOCK: usize = 1024;

/// Keeps the red channel of every colour command.
struct Fake(Sink, Arc<Mutex<Vec<u8>>>);

impl Transport for Fake {
    fn start_scan(&mut self) {}
    fn stop_scan(&mut self) {}
    fn disconnect(&mut self, _: Address) {}
    fn connect(&mut self, address: Address, _: Option<AddressType>, attempt: u64) {
        (self.0)(BleEvent::Connected {
            address,
            attempt,
            write: Some(WriteSupport {
                with_response: false,
                without_response: true,
            }),
            identity: None,
        });
    }
    fn write(&mut self, address: Address, bytes: &[u8; 9], _: bool) -> Result<(), BleError> {
        if bytes[2] == 0x05 {
            self.1.lock().unwrap().push(bytes[4]);
        }
        (self.0)(BleEvent::Written {
            address,
            attempt: 1,
            error: None,
        });
        Ok(())
    }
}

fn old_hit() -> Vec<u8> {
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let level = |t: f32| match t {
        t if t < 0.08 => ease(t / 0.08),
        t if t < 0.14 => 1.0,
        t if t < 0.49 => 1.0 - ease((t - 0.14) / 0.35),
        _ => 0.0,
    };
    let frame = |i: i32| (20.0 + 235.0 * 0.9 * level(i as f32 * 0.05)).round() as u8;
    (0..28).map(frame).collect()
}

fn print(name: &str, frames: &[u8]) {
    let seen = |c: u8| (f32::from(c) / 255.0).powf(1.0 / 2.2) * 100.0;
    let step = |w: &[u8]| (seen(w[1]) - seen(w[0])).abs();
    let largest = frames.windows(2).map(step).fold(0.0, f32::max);
    let shown: Vec<String> = frames.iter().map(|c| format!("{:.0}", seen(*c))).collect();
    println!("{name} (largest step {largest:.0}): {}", shown.join(" "));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::env::temp_dir().join(format!("lantern-curves-{}.json", std::process::id()));
    let (store, _) = Store::open(file.clone(), None)?;
    let reds = Arc::new(Mutex::new(Vec::new()));
    let log = reds.clone();
    let light = Engine::start_with(store, move |sink| Fake(sink, log), || {})?;
    light.update_settings(|s| {
        s.devices.push(KnownDevice {
            address: LAMP,
            name: "ELK-BLEDOM".into(),
            alias: None,
            auto_connect: true,
            strip: Default::default(),
            address_type: None,
        });
    })?;
    light.connect(LAMP)?;
    let ready = |d: &DeviceStatus| d.state == LinkState::Ready;
    while !light.snapshot().devices.iter().any(ready) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let base = [20, 60, 200];
    light.apply(LightAction::Color { color: base.into() })?;
    std::thread::sleep(Duration::from_secs(1));
    let take = || std::mem::take(&mut *reds.lock().unwrap());

    let mut analyzer = AudioAnalyzer::new();
    let mut mapper = ReactiveMapper::new(AudioConfig {
        palette: vec![[255, 0, 0]],
        ..AudioConfig::default()
    });
    let dt = BLOCK as f32 / synth::RATE;
    // The verse, the build-up and the drop.
    let samples = synth::song();
    let start = Instant::now();
    for (i, block) in samples.as_chunks::<BLOCK>().0.iter().enumerate() {
        let end = (i + 1) as f32 * dt;
        if end > 32.0 {
            break;
        }
        let next = start + Duration::from_secs_f32(end);
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        let frame = analyzer.process(block, synth::RATE, f64::from(end));
        light.set_overlay(OverlaySource::Audio, Some(mapper.map(&frame, dt)))?;
    }
    let shown = take();
    print("song", &shown);

    light.set_overlay(OverlaySource::Audio, None)?;
    std::thread::sleep(Duration::from_secs(2));
    take();
    let mut reactor = Reactor::new(ReactorConfig::default());
    reactor.event(&GameEvent::Health(Some(1.0)), Instant::now());
    reactor.event(&GameEvent::Health(Some(0.6)), Instant::now());
    while let Some(at) = reactor.next_wake() {
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
        light.set_overlay(OverlaySource::Game, reactor.tick(base, Instant::now()))?;
    }
    std::thread::sleep(Duration::from_millis(500));
    print("hit before", &old_hit());
    print("hit now   ", &take());
    light.shutdown()?;
    std::fs::remove_file(file)?;
    Ok(())
}
