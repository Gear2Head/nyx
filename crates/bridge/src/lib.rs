//! Coding agents next to Nyx: their hooks reach the hub over an authenticated loopback
//! connection, so a permission request or a question can be answered on the island.
//!
//! Silence is the only failure mode: whatever goes wrong, the hook prints nothing and the
//! agent asks in its own terminal. Nothing here ever allows by itself.

pub mod agent;
pub mod cards;
pub mod hook;
pub mod limits;
pub mod pages;
pub mod queue;
pub mod remote;
pub mod repo;
pub mod sessions;
pub mod setup;
pub mod wire;

#[cfg(windows)]
pub mod window;
