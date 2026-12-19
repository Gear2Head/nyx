//! Plays a software effect on a light that exists only in memory and prints how even the frames
//! are and what they cost, then the same at rest.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use lantern_core::{
    action::{GradientStyle, LightAction},
    ble::{Address, AddressType, BleError, BleEvent, Sink, Transport, WriteSupport},
    color::rgb,
    engine::{DeviceStatus, Engine, LinkState},
    store::{KnownDevice, Store},
};
use windows::Win32::{
    Foundation::FILETIME,
    System::Threading::{GetCurrentProcess, GetProcessTimes},
};

const LAMP: Address = Address(1);

struct Fake(Sink, Arc<Mutex<Vec<Instant>>>);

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
    fn write(&mut self, address: Address, _: &[u8; 9], _: bool) -> Result<(), BleError> {
        self.1.lock().unwrap().push(Instant::now());
        (self.0)(BleEvent::Written {
            address,
            attempt: 1,
            error: None,
        });
        Ok(())
    }
}

fn cpu_ms() -> windows::core::Result<f64> {
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )?;
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Ok((ticks(kernel) + ticks(user)) as f64 / 10_000.0)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = std::env::temp_dir().join(format!("lantern-pacing-{}.json", std::process::id()));
    let (store, _) = Store::open(file.clone(), None)?;
    let writes = Arc::new(Mutex::new(Vec::new()));
    let log = writes.clone();
    let engine = Engine::start_with(store, move |sink| Fake(sink, log), || {})?;
    engine.update_settings(|s| {
        s.devices.push(KnownDevice {
            address: LAMP,
            name: "ELK-BLEDOM".into(),
            alias: None,
            auto_connect: true,
            strip: Default::default(),
            address_type: None,
        });
    })?;
    engine.connect(LAMP)?;
    let ready = |d: &DeviceStatus| d.state == LinkState::Ready;
    while !engine.snapshot().devices.iter().any(ready) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let looks = [
        LightAction::Gradient {
            colors: vec![rgb(255, 0, 0), rgb(0, 0, 255)],
            period_seconds: 4,
            style: GradientStyle::Loop,
        },
        LightAction::Color {
            color: rgb(255, 120, 0),
        },
    ];
    for (name, look) in ["animating", "at rest"].into_iter().zip(looks) {
        engine.apply(look)?;
        std::thread::sleep(Duration::from_secs(3));
        writes.lock().unwrap().clear();
        let before = cpu_ms()?;
        std::thread::sleep(Duration::from_secs(20));
        let cpu = (cpu_ms()? - before) / 200.0;
        let at = writes.lock().unwrap().clone();
        let mut gaps: Vec<f64> = at
            .windows(2)
            .map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0)
            .collect();
        gaps.sort_by(f64::total_cmp);
        print!("{name}: {} frames, cpu {cpu:.3}% of a core", at.len());
        if let [first, .., last] = gaps[..] {
            let part = |k: f64| gaps[(gaps.len() as f64 * k) as usize];
            print!(
                ", gaps in ms: min {first:.1}, 5% {:.1}, median {:.1}, 95% {:.1}, max {last:.1}",
                part(0.05),
                part(0.5),
                part(0.95)
            );
        }
        println!();
    }
    engine.shutdown()?;
    std::fs::remove_file(file)?;
    Ok(())
}
