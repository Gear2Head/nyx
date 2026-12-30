//! The light: its engine, its reactions and its pages in the hub window.

pub mod app;
#[cfg(any(test, feature = "fake-light"))]
mod fake;
mod game;
pub mod house;
mod room;
mod scenefile;
#[cfg(test)]
mod shots;
mod text;
#[cfg(test)]
mod translations;
mod tune;
mod view;
pub mod win;

pub mod ui {
    slint::include_modules!();
}

#[cfg(feature = "fake-light")]
pub use fake::refuse_real;
pub use text::{next_style, schedule_action, style_name};
pub use view::{Glance, bring_to_front, glance, sync};
