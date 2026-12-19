use std::{fmt, sync::Arc};

use serde::{Deserialize, Serialize};

/// Bluetooth address, written as `be:58:e3:00:4f:84`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Address(pub u64);

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [_, _, a, b, c, d, e, g] = self.0.to_be_bytes();
        write!(f, "{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{g:02x}")
    }
}

impl From<Address> for String {
    fn from(a: Address) -> Self {
        a.to_string()
    }
}

impl TryFrom<String> for Address {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let parts: Vec<&str> = text.split(':').collect();
        let digits = parts.concat();
        if parts.len() != 6
            || parts.iter().any(|p| p.len() != 2)
            || !digits.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("invalid Bluetooth address");
        }
        u64::from_str_radix(&digits, 16)
            .map(Address)
            .map_err(|_| "invalid Bluetooth address")
    }
}

/// Kind of an LE address. Windows reaches a device by address alone only after a scan saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AddressType {
    Public,
    Random,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Radio {
    /// Not asked yet: the radio is only touched for a scan or a connection.
    #[default]
    Unknown,
    Ready,
    Off,
    NoAdapter,
    AccessDenied,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BleError {
    Radio(Radio),
    /// Windows does not know the device or cannot reach it.
    Unreachable,
    Other(String),
}

impl fmt::Display for BleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            BleError::Radio(Radio::Off) => "Bluetooth is off",
            BleError::Radio(Radio::NoAdapter) => "no Bluetooth LE adapter",
            BleError::Radio(Radio::AccessDenied) => "Bluetooth access denied",
            BleError::Radio(_) => "Bluetooth is not available",
            BleError::Unreachable => "device unreachable",
            BleError::Other(text) => text,
        })
    }
}

/// Properties of the `FFF3` characteristic as discovered on the real device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteSupport {
    pub with_response: bool,
    pub without_response: bool,
}

/// Connection events carry the `attempt` number passed to [`Transport::connect`], so results of
/// an abandoned attempt can be told apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BleEvent {
    Radio(Radio),
    ScanStarted,
    ScanStopped(Option<BleError>),
    Seen {
        address: Address,
        /// `None` when Windows did not say.
        address_type: Option<AddressType>,
        name: String,
        rssi: i16,
    },
    /// Discovery finished. `write` is `None` when the service or characteristic is missing.
    Connected {
        address: Address,
        attempt: u64,
        write: Option<WriteSupport>,
        identity: Option<String>,
    },
    /// The attempt failed or an established link was lost.
    Lost {
        address: Address,
        attempt: u64,
        error: BleError,
    },
    Written {
        address: Address,
        attempt: u64,
        error: Option<BleError>,
    },
}

pub type Sink = Arc<dyn Fn(BleEvent) + Send + Sync>;

/// The radio as the engine sees it. No method may block: outcomes arrive through the [`Sink`]
/// the transport was built with.
pub trait Transport: Send + 'static {
    /// Ends with `ScanStarted` or `ScanStopped`.
    fn start_scan(&mut self);
    fn stop_scan(&mut self);
    /// Ends with `Connected` or `Lost`, at the latest after a timeout.
    /// `address_type` is `None` when it was never seen.
    fn connect(&mut self, address: Address, address_type: Option<AddressType>, attempt: u64);
    /// Also abandons a running attempt. Safe to call for an unknown address.
    fn disconnect(&mut self, address: Address);
    /// On `Ok`, ends with `Written` unless the link is dropped first.
    fn write(
        &mut self,
        address: Address,
        bytes: &[u8; 9],
        with_response: bool,
    ) -> Result<(), BleError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_text_round_trips_and_rejects_junk() {
        let a = Address::try_from("be:58:e3:00:4f:84".to_string()).unwrap();
        assert_eq!(a, Address(0xBE58_E300_4F84));
        assert_eq!(a.to_string(), "be:58:e3:00:4f:84");
        for bad in [
            "",
            "be:58",
            "be:58:e3:00:4f:8g",
            "+e:58:e3:00:4f:84",
            "b:e58:e3:00:4f:84",
        ] {
            assert!(Address::try_from(bad.to_string()).is_err(), "{bad}");
        }
    }
}
