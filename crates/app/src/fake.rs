//! A controller without hardware, for tests and for measuring with `--features fake-light`.

use lantern_core::{
    ble::{Address, BleError, BleEvent, Sink, Transport, WriteSupport},
    engine::Engine,
    store::{KnownDevice, Store},
};

pub const LAMP: Address = Address(0xFACE_0000_0001);

/// Connects at once and confirms every write.
struct Fake {
    sink: Sink,
    attempt: u64,
}

impl Transport for Fake {
    fn start_scan(&mut self) {
        (self.sink)(BleEvent::ScanStarted);
    }
    fn stop_scan(&mut self) {}
    fn disconnect(&mut self, _: Address) {}
    fn connect(&mut self, address: Address, attempt: u64) {
        self.attempt = attempt;
        (self.sink)(BleEvent::Connected {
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
        (self.sink)(BleEvent::Written {
            address,
            attempt: self.attempt,
            error: None,
        });
        Ok(())
    }
}

/// Starts an engine whose only light is the fake one.
pub fn start(store: Store, on_change: impl Fn() + Send + 'static) -> std::io::Result<Engine> {
    let engine = Engine::start_with(store, |sink| Fake { sink, attempt: 0 }, on_change)?;
    if engine.settings().devices.is_empty() {
        let lamp = KnownDevice {
            address: LAMP,
            name: "ELK-BLEDOM".into(),
            alias: None,
            auto_connect: true,
            strip: Default::default(),
        };
        engine
            .update_settings(|s| s.devices.push(lamp))
            .and_then(|()| engine.connect(LAMP))
            .map_err(std::io::Error::other)?;
    }
    Ok(engine)
}

#[cfg(test)]
pub struct FakeLight;

#[cfg(test)]
impl FakeLight {
    /// An engine whose fake light is already connected.
    pub fn start(dir: &std::path::Path) -> Engine {
        use lantern_core::engine::LinkState;
        let (store, _) = Store::open(dir.join("settings.json"), None).unwrap();
        let engine = start(store, || {}).unwrap();
        while !engine
            .snapshot()
            .devices
            .iter()
            .any(|d| d.state == LinkState::Ready)
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        engine
    }
}

#[cfg(test)]
pub struct TempDir(pub std::path::PathBuf);

#[cfg(test)]
impl TempDir {
    pub fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("lantern-app-{}-{label}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

#[cfg(test)]
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
