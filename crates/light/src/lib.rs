//! The light: its engine, its reactions and its pages in the hub window.

pub mod app;
#[cfg(any(test, feature = "fake-light"))]
mod fake;
mod game;
mod room;
mod scenefile;
#[cfg(test)]
mod shots;
mod text;
mod tune;
mod view;
pub mod win;

pub mod ui {
    slint::include_modules!();
}

pub use view::bring_to_front;
