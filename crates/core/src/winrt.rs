//! Bluetooth LE on WinRT. Multi-step work (scan start, connecting) runs on short-lived threads
//! that can be cancelled at any step and are joined on drop.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use windows::{
    Devices::{
        Bluetooth::{
            Advertisement::{
                BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
                BluetoothLEAdvertisementWatcherStoppedEventArgs, BluetoothLEScanningMode,
            },
            BluetoothAdapter, BluetoothAddressType, BluetoothCacheMode, BluetoothConnectionStatus,
            BluetoothError, BluetoothLEDevice,
            GenericAttributeProfile::{
                GattCharacteristic, GattCharacteristicProperties, GattCommunicationStatus,
                GattDeviceService, GattSession, GattWriteOption,
            },
        },
        Radios,
    },
    Foundation::TypedEventHandler,
    Storage::Streams::{DataReader, DataWriter},
    Win32::Foundation::{E_ACCESSDENIED, ERROR_DEVICE_NOT_AVAILABLE, ERROR_NOT_READY},
    core::{Error, GUID, HRESULT, IInspectable, Ref, RuntimeType},
};
use windows_future::IAsyncOperation;

use crate::{
    ble::{Address, AddressType, BleError, BleEvent, Radio, Sink, Transport, WriteSupport},
    lock,
    protocol::{SERVICE_UUID, WRITE_UUID},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RADIO_TIMEOUT: Duration = Duration::from_secs(5);

impl From<Error> for BleError {
    fn from(e: Error) -> Self {
        if e.code() == E_ACCESSDENIED {
            BleError::Radio(Radio::AccessDenied)
        } else if [ERROR_NOT_READY, ERROR_DEVICE_NOT_AVAILABLE]
            .iter()
            .any(|win32| e.code() == HRESULT::from_components(1, 7, win32.0))
        {
            BleError::Radio(Radio::Off)
        } else if e.code().is_ok() {
            // WinRT answered with a null object.
            BleError::Unreachable
        } else {
            BleError::Other(format!("{} ({:#010X})", e.message(), e.code().0))
        }
    }
}

fn check(status: GattCommunicationStatus) -> Result<(), BleError> {
    Err(match status {
        GattCommunicationStatus::Success => return Ok(()),
        GattCommunicationStatus::Unreachable => BleError::Unreachable,
        GattCommunicationStatus::AccessDenied => BleError::Other("device access denied".into()),
        _ => BleError::Other("device protocol error".into()),
    })
}

enum Signal {
    Done,
    Cancel,
}

/// A cancellable sequence of WinRT calls with a common deadline.
struct Steps {
    signal: Sender<Signal>,
    signals: Receiver<Signal>,
    until: Instant,
}

impl Steps {
    fn new(timeout: Duration) -> Self {
        let (signal, signals) = channel();
        let until = Instant::now() + timeout;
        Steps {
            signal,
            signals,
            until,
        }
    }

    fn wait<T>(&self, op: windows::core::Result<IAsyncOperation<T>>) -> Result<T, BleError>
    where
        T: RuntimeType + Send + 'static,
    {
        let op = op?;
        let result = Arc::new(Mutex::new(None));
        let (slot, done) = (result.clone(), self.signal.clone());
        op.when(move |r| {
            *lock(&slot) = Some(r);
            let _ = done.send(Signal::Done);
        })?;
        let left = self.until.saturating_duration_since(Instant::now());
        match self.signals.recv_timeout(left) {
            Ok(Signal::Done) => {
                let value = lock(&result).take();
                Ok(value.ok_or_else(|| BleError::Other("no result".into()))??)
            }
            Ok(Signal::Cancel) => {
                let _ = op.Cancel();
                Err(BleError::Other("cancelled".into()))
            }
            Err(_) => {
                let _ = op.Cancel();
                Err(BleError::Other("timed out".into()))
            }
        }
    }
}

/// Keeps the radio's state event registered.
struct RadioWatch {
    radio: Radios::Radio,
    token: i64,
}

impl Drop for RadioWatch {
    fn drop(&mut self) {
        let _ = self.radio.RemoveStateChanged(self.token);
    }
}

fn radio_state(radio: &Radios::Radio) -> windows::core::Result<Radio> {
    Ok(match radio.State()? {
        Radios::RadioState::On => Radio::Ready,
        Radios::RadioState::Off | Radios::RadioState::Disabled => Radio::Off,
        _ => Radio::Unknown,
    })
}

struct Scan {
    cancel: Sender<Signal>,
    watcher: Option<(BluetoothLEAdvertisementWatcher, i64, i64)>,
}

impl Drop for Scan {
    fn drop(&mut self) {
        let _ = self.cancel.send(Signal::Cancel);
        if let Some((watcher, received, stopped)) = &self.watcher {
            let _ = watcher.RemoveReceived(*received);
            let _ = watcher.RemoveStopped(*stopped);
            let _ = watcher.Stop();
        }
    }
}

/// An open connection. Windows keeps the link up while these objects are open.
struct Connection {
    device: BluetoothLEDevice,
    session: Option<GattSession>,
    service: Option<GattDeviceService>,
    characteristic: Option<GattCharacteristic>,
    token: Option<i64>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(token) = self.token {
            let _ = self.device.RemoveConnectionStatusChanged(token);
        }
        if let Some(service) = &self.service {
            let _ = service.Close();
        }
        if let Some(session) = &self.session {
            let _ = session.Close();
        }
        let _ = self.device.Close();
    }
}

struct Slot {
    attempt: u64,
    cancel: Sender<Signal>,
    connection: Option<Connection>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let _ = self.cancel.send(Signal::Cancel);
    }
}

#[derive(Default)]
struct Shared {
    radio: Mutex<Option<RadioWatch>>,
    /// The number tells a running scan apart from one that was stopped and started again.
    scan: Mutex<(u64, Option<Scan>)>,
    slots: Mutex<HashMap<Address, Slot>>,
}

pub(crate) struct WinRt {
    sink: Sink,
    shared: Arc<Shared>,
    jobs: Vec<JoinHandle<()>>,
}

impl WinRt {
    pub fn new(sink: Sink) -> Self {
        WinRt {
            sink,
            shared: Arc::default(),
            jobs: Vec::new(),
        }
    }

    fn spawn(
        &mut self,
        job: impl FnOnce(&Arc<Shared>, &Sink) + Send + 'static,
    ) -> Result<(), BleError> {
        self.jobs.retain(|j| !j.is_finished());
        let (shared, sink) = (self.shared.clone(), self.sink.clone());
        let thread = std::thread::Builder::new()
            .name("lantern-ble".into())
            .spawn(move || job(&shared, &sink))
            .map_err(|e| BleError::Other(e.to_string()))?;
        self.jobs.push(thread);
        Ok(())
    }
}

impl Drop for WinRt {
    fn drop(&mut self) {
        // Taken out first, so that the locks are not held while WinRT drops its handles.
        let scan = lock(&self.shared.scan).1.take();
        let slots = std::mem::take(&mut *lock(&self.shared.slots));
        drop((scan, slots));
        for job in self.jobs.drain(..) {
            let _ = job.join();
        }
        let radio = lock(&self.shared.radio).take();
        drop(radio);
    }
}

/// Reports the radio state and subscribes to its changes. An error means "do not go on".
fn check_radio(steps: &Steps, shared: &Shared, sink: &Sink) -> Result<(), BleError> {
    let state = match find_radio(steps, shared, sink) {
        Ok(state) => state,
        Err(BleError::Radio(state)) => state,
        Err(e) => return Err(e),
    };
    sink(BleEvent::Radio(state));
    match state {
        Radio::Off | Radio::NoAdapter | Radio::AccessDenied => Err(BleError::Radio(state)),
        Radio::Ready | Radio::Unknown => Ok(()),
    }
}

fn find_radio(steps: &Steps, shared: &Shared, sink: &Sink) -> Result<Radio, BleError> {
    let adapter = match steps.wait(BluetoothAdapter::GetDefaultAsync()) {
        Err(BleError::Unreachable) => return Ok(Radio::NoAdapter),
        other => other?,
    };
    if !adapter.IsLowEnergySupported()? {
        return Ok(Radio::NoAdapter);
    }
    let radio = steps.wait(adapter.GetRadioAsync())?;
    let state = radio_state(&radio)?;
    let sink = sink.clone();
    let handler = TypedEventHandler::new(move |radio: Ref<Radios::Radio>, _: Ref<IInspectable>| {
        sink(BleEvent::Radio(radio_state(radio.ok()?)?));
        Ok(())
    });
    let token = radio.StateChanged(&handler)?;
    // Replacing the old watch also covers an adapter that was unplugged and plugged in again.
    let old = lock(&shared.radio).replace(RadioWatch { radio, token });
    drop(old);
    Ok(state)
}

fn start_watcher(
    steps: &Steps,
    number: u64,
    shared: &Arc<Shared>,
    sink: &Sink,
) -> Result<(), BleError> {
    check_radio(steps, shared, sink)?;
    let watcher = BluetoothLEAdvertisementWatcher::new()?;
    // The name may only be in the scan response, which passive scanning does not request.
    watcher.SetScanningMode(BluetoothLEScanningMode::Active)?;
    let seen = sink.clone();
    let received = watcher.Received(&TypedEventHandler::new(
        move |_: Ref<BluetoothLEAdvertisementWatcher>,
              args: Ref<BluetoothLEAdvertisementReceivedEventArgs>| {
            let args = args.ok()?;
            let address_type = match args.BluetoothAddressType()? {
                BluetoothAddressType::Public => Some(AddressType::Public),
                BluetoothAddressType::Random => Some(AddressType::Random),
                _ => None,
            };
            seen(BleEvent::Seen {
                address: Address(args.BluetoothAddress()?),
                address_type,
                name: args.Advertisement()?.LocalName()?.to_string_lossy(),
                rssi: args.RawSignalStrengthInDBm()?,
            });
            Ok(())
        },
    ))?;
    let ended = sink.clone();
    // Weak, so that the watcher held in `shared` does not keep `shared` alive.
    let owner = Arc::downgrade(shared);
    let stopped = watcher.Stopped(&TypedEventHandler::new(
        move |_: Ref<BluetoothLEAdvertisementWatcher>,
              args: Ref<BluetoothLEAdvertisementWatcherStoppedEventArgs>| {
            // A replaced or stopped scan must not end the one that runs now.
            if !owner.upgrade().is_some_and(|s| is_current(&s, number)) {
                return Ok(());
            }
            let error = match args.ok()?.Error()? {
                BluetoothError::Success => None,
                BluetoothError::RadioNotAvailable => Some(BleError::Radio(Radio::Off)),
                BluetoothError::NotSupported => Some(BleError::Radio(Radio::NoAdapter)),
                BluetoothError::DisabledByUser
                | BluetoothError::DisabledByPolicy
                | BluetoothError::ConsentRequired => Some(BleError::Radio(Radio::AccessDenied)),
                other => Some(BleError::Other(format!("scan error {}", other.0))),
            };
            ended(BleEvent::ScanStopped(error));
            Ok(())
        },
    ))?;
    let kept = {
        let mut scan = lock(&shared.scan);
        let (current, slot) = &mut *scan;
        let slot = slot.as_mut().filter(|_| *current == number);
        let handlers = (watcher.clone(), received, stopped);
        slot.map(|slot| slot.watcher = Some(handlers)).is_some()
    };
    if !kept {
        return Ok(()); // Stopped meanwhile; the unstarted watcher is simply released.
    }
    // Sent before the start, so that an immediate stop is never reported ahead of it.
    sink(BleEvent::ScanStarted);
    watcher.Start()?;
    // A stop between storing and starting met an unstarted watcher.
    if !is_current(shared, number) {
        let _ = watcher.Stop();
    }
    Ok(())
}

fn is_current(shared: &Shared, number: u64) -> bool {
    let scan = lock(&shared.scan);
    scan.0 == number && scan.1.is_some()
}

struct Opened {
    connection: Connection,
    write: Option<WriteSupport>,
    identity: Option<String>,
}

fn open(
    steps: &Steps,
    address: Address,
    address_type: Option<AddressType>,
    attempt: u64,
    shared: &Shared,
    sink: &Sink,
) -> Result<Opened, BleError> {
    check_radio(steps, shared, sink)?;
    let device = steps.wait(match address_type {
        None => BluetoothLEDevice::FromBluetoothAddressAsync(address.0),
        Some(kind) => BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(
            address.0,
            match kind {
                AddressType::Public => BluetoothAddressType::Public,
                AddressType::Random => BluetoothAddressType::Random,
            },
        ),
    })?;
    // Built first, so that any failure below closes what is already open.
    let mut connection = Connection {
        device,
        session: None,
        service: None,
        characteristic: None,
        token: None,
    };
    let id = connection.device.BluetoothDeviceId()?;
    // Without it Windows may drop a link that is idle between commands.
    let session = connection
        .session
        .insert(steps.wait(GattSession::FromDeviceIdAsync(&id))?);
    session.SetMaintainConnection(true)?;
    let missing = |connection| {
        Ok(Opened {
            connection,
            write: None,
            identity: None,
        })
    };
    // The uncached query is what makes Windows connect.
    let services = steps.wait(connection.device.GetGattServicesForUuidWithCacheModeAsync(
        GUID::from_u128(SERVICE_UUID),
        BluetoothCacheMode::Uncached,
    ))?;
    check(services.Status()?)?;
    let services = services.Services()?;
    if services.Size()? == 0 {
        return missing(connection);
    }
    let service = connection.service.insert(services.GetAt(0)?);
    let found = steps.wait(service.GetCharacteristicsForUuidWithCacheModeAsync(
        GUID::from_u128(WRITE_UUID),
        BluetoothCacheMode::Uncached,
    ))?;
    check(found.Status()?)?;
    let found = found.Characteristics()?;
    if found.Size()? == 0 {
        return missing(connection);
    }
    let characteristic = found.GetAt(0)?;
    let properties = characteristic.CharacteristicProperties()?;
    // The identity is informative only, so a device that refuses the read still connects.
    let identity = if properties.contains(GattCharacteristicProperties::Read) {
        read_identity(steps, &characteristic).ok().flatten()
    } else {
        None
    };
    connection.characteristic = Some(characteristic);

    let lost = sink.clone();
    let handler = TypedEventHandler::new(
        move |device: Ref<BluetoothLEDevice>, _: Ref<IInspectable>| {
            if device.ok()?.ConnectionStatus()? == BluetoothConnectionStatus::Disconnected {
                lost(BleEvent::Lost {
                    address,
                    attempt,
                    error: BleError::Other("link lost".into()),
                });
            }
            Ok(())
        },
    );
    connection.token = Some(connection.device.ConnectionStatusChanged(&handler)?);
    // Covers a drop between discovery and the subscription.
    if connection.device.ConnectionStatus()? == BluetoothConnectionStatus::Disconnected {
        return Err(BleError::Other("link lost".into()));
    }
    Ok(Opened {
        connection,
        write: Some(WriteSupport {
            with_response: properties.contains(GattCharacteristicProperties::Write),
            without_response: properties
                .contains(GattCharacteristicProperties::WriteWithoutResponse),
        }),
        identity,
    })
}

fn read_identity(
    steps: &Steps,
    characteristic: &GattCharacteristic,
) -> Result<Option<String>, BleError> {
    let read =
        steps.wait(characteristic.ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached))?;
    check(read.Status()?)?;
    let buffer = read.Value()?;
    // An attribute value is at most 512 bytes.
    let mut bytes = vec![0; buffer.Length()?.min(512) as usize];
    DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes).trim().to_string();
    let printable = !text.is_empty() && text.bytes().all(|b| (0x20..0x7F).contains(&b));
    Ok(printable.then_some(text))
}

impl Transport for WinRt {
    fn start_scan(&mut self) {
        let steps = Steps::new(RADIO_TIMEOUT);
        let (number, old) = {
            let mut scan = lock(&self.shared.scan);
            scan.0 += 1;
            let old = scan.1.replace(Scan {
                cancel: steps.signal.clone(),
                watcher: None,
            });
            (scan.0, old)
        };
        // Taken out first, so that the lock is not held while WinRT removes the handlers.
        drop(old);
        let spawned = self.spawn(move |shared, sink| {
            if let Err(e) = start_watcher(&steps, number, shared, sink) {
                // A scan stopped on purpose has nothing to report.
                if is_current(shared, number) {
                    sink(BleEvent::ScanStopped(Some(e)));
                }
            }
        });
        if let Err(e) = spawned {
            (self.sink)(BleEvent::ScanStopped(Some(e)));
        }
    }

    fn stop_scan(&mut self) {
        // Taken out first, so that the lock is not held while WinRT removes the handlers.
        let scan = lock(&self.shared.scan).1.take();
        drop(scan);
    }

    fn connect(&mut self, address: Address, address_type: Option<AddressType>, attempt: u64) {
        self.disconnect(address);
        let steps = Steps::new(CONNECT_TIMEOUT);
        let slot = Slot {
            attempt,
            cancel: steps.signal.clone(),
            connection: None,
        };
        lock(&self.shared.slots).insert(address, slot);
        let spawned = self.spawn(move |shared, sink| {
            let event = match open(&steps, address, address_type, attempt, shared, sink) {
                Ok(opened) => {
                    let mut connection = Some(opened.connection);
                    let kept = {
                        let mut slots = lock(&shared.slots);
                        let slot = slots.get_mut(&address).filter(|s| s.attempt == attempt);
                        slot.map(|s| s.connection = connection.take()).is_some()
                    };
                    if !kept {
                        // Abandoned meanwhile; the connection closes here, outside the lock.
                        return;
                    }
                    BleEvent::Connected {
                        address,
                        attempt,
                        write: opened.write,
                        identity: opened.identity,
                    }
                }
                Err(error) => BleEvent::Lost {
                    address,
                    attempt,
                    error,
                },
            };
            sink(event);
        });
        if let Err(error) = spawned {
            (self.sink)(BleEvent::Lost {
                address,
                attempt,
                error,
            });
        }
    }

    fn disconnect(&mut self, address: Address) {
        let slot = lock(&self.shared.slots).remove(&address);
        drop(slot);
    }

    fn write(
        &mut self,
        address: Address,
        bytes: &[u8; 9],
        with_response: bool,
    ) -> Result<(), BleError> {
        let (characteristic, device, attempt) = lock(&self.shared.slots)
            .get(&address)
            .and_then(|s| {
                let connection = s.connection.as_ref()?;
                let characteristic = connection.characteristic.clone()?;
                Some((characteristic, connection.device.clone(), s.attempt))
            })
            .ok_or_else(|| BleError::Other("not connected".into()))?;
        // A write without response can report success on a link that is already gone.
        if device.ConnectionStatus()? == BluetoothConnectionStatus::Disconnected {
            let error = BleError::Other("link lost".into());
            (self.sink)(BleEvent::Lost {
                address,
                attempt,
                error: error.clone(),
            });
            return Err(error);
        }
        let writer = DataWriter::new()?;
        writer.WriteBytes(bytes)?;
        let option = if with_response {
            GattWriteOption::WriteWithResponse
        } else {
            GattWriteOption::WriteWithoutResponse
        };
        let sink = self.sink.clone();
        characteristic
            .WriteValueWithOptionAsync(&writer.DetachBuffer()?, option)?
            .when(move |result| {
                let result = result.map_err(BleError::from).and_then(check);
                sink(BleEvent::Written {
                    address,
                    attempt,
                    error: result.err(),
                });
            })?;
        Ok(())
    }
}
