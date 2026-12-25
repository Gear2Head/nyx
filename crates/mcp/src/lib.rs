//! The user's own tools (calendar, mail, smart home, notes) for Nyx's planner, through MCP
//! servers the user sets up. None is set up by default, so none runs by default.
//!
//! [`check`] reads the user's list; [`Server::new`] takes one entry of it and the secrets it
//! needs; [`Server::tools`] starts the program and gives its tools as [`nyx_agent::Tool`]s.
//! Everything here blocks, dropping a [`Server`] included, so it belongs off the UI thread.
//!
//! All a server says is untrusted: names, descriptions, schemas, results and error lines are
//! capped and cleaned, and nothing it claims about itself makes a tool read-only. Only the user
//! does that, for the exact definition they saw ([`Listed::hash`]). Every call is put to
//! [`Round`]'s `approve` first, inside [`nyx_agent::Tool::run`], so no caller can go around it.

mod config;
mod direct;
mod link;
mod schema;
mod server;
mod text;

pub use config::{Entry, MAX_SERVERS, Secrets, Slot, check};
pub use direct::ask;
pub use link::{Limits, environment};
pub use server::{Ask, Listed, MAX_TOOLS, Round, Server, Use};
