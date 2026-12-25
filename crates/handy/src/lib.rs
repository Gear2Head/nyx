//! The small everyday commands: Wi-Fi networks, paired Bluetooth devices, screen time, the rain
//! warning and screenshots. Only text and numbers here; the hub does what they ask.
//!
//! A sentence is taken only as a whole, as written: none of these is ever guessed from a part of
//! one, and no model is asked.

pub mod names;
pub mod rain;
pub mod usage;

mod parse;

pub use parse::{Command, Device, Period, parse};
