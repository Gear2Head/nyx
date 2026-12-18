//! Light control core: protocol, Bluetooth link, engine, schedules and settings.

pub mod action;
pub mod ble;
pub mod color;
pub mod effects;
pub mod engine;
mod link;
mod output;
pub mod protocol;
pub mod schedule;
pub mod store;
pub mod strip;
mod wait;
mod winrt;

pub use wait::recv_until;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// The guarded values stay consistent even if a holder panicked, so poisoning is ignored.
pub(crate) fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
