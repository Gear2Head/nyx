mod controller;
mod state;

pub use controller::{Animator, Frame, LEVEL_LEN, MIN_LEVEL_STEP};
pub use state::{Clip, MANIFEST_JSON, Manifest, ManifestError, MateState, SHEET_PNG};

pub mod ui {
    slint::include_modules!();
}
