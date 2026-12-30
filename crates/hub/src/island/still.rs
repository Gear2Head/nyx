//! The small picture of a screenshot, for a moment on the closed island. A click pins the whole one on
//! the desktop.

use std::{path::PathBuf, time::Duration};

use nyx_clip::Shot;
use nyx_light::ui::Island;
use slint::{ComponentHandle, Image, SharedPixelBuffer};

use super::{Live, front, hover::Input, hover::IslandState, rest, rest::Rest};

/// The room the picture has, in DIP.
const ROOM: (f32, f32) = (88.0, 46.0);

/// The whole picture, and the file it was saved in already.
pub struct Still {
    shot: Shot,
    file: Option<PathBuf>,
}

/// Shows `shot`; `copied` is whether it went to the clipboard. Gives it back where it would not be
/// seen: without the island, with its panel open or behind a full-screen window.
pub fn show(shot: Shot, file: Option<PathBuf>, copied: bool) -> Result<(), Still> {
    let still = Still { shot, file };
    let Some(live) = super::live() else {
        return Err(still);
    };
    let quiet = live.hover.get().state() == IslandState::Panel || front::covered();
    let mut rest = live.rest.get();
    let Some(time) = rest.shot(quiet) else {
        return Err(still);
    };
    // A pointer that was about to open the panel has to come anew.
    super::step(&live, Input::Leave);
    let island = live.window.global::<Island>();
    let (picture, (width, height)) = small(&still.shot, live.layered.scale());
    island.set_shot(picture);
    island.set_shot_width(width);
    island.set_shot_height(height);
    island.set_shot_copied(copied);
    live.still.replace(Some(still));
    live.rest.set(rest);
    super::end_moment_later(&live, time);
    super::rest_changed(&live);
    Ok(())
}

/// Pins the picture that shows; the island is done with it.
pub fn pin(live: &Live) {
    let Some(still) = live.still.take() else {
        return;
    };
    let mut rest = live.rest.get();
    rest.shown();
    live.rest.set(rest);
    live.peek.stop();
    super::rest_changed(live);
    // The click that asked for it is still being handled.
    slint::Timer::single_shot(Duration::ZERO, move || still.pin());
}

impl Still {
    pub fn pin(self) {
        if let Err(e) = nyx_clip::pin(self.shot, self.file, crate::screenshot::save) {
            nyx_light::win::error_box(&e);
        }
    }
}

/// How much longer the picture stays when its time is up: while Nyx's voice hides it, and while
/// the pointer is on it.
pub fn longer(live: &Live, rest: Rest) -> Option<Duration> {
    if !rest.shot_waits() {
        return None;
    }
    match super::view(live) {
        IslandState::Shot => super::cursor_at_closed(live).map(|_| rest::SHOT_MORE),
        IslandState::Panel => None,
        _ => Some(rest::SHOT),
    }
}

/// `shot` made small for a screen of `scale`, and its size in DIP.
fn small(shot: &Shot, scale: f32) -> (Image, (f32, f32)) {
    let (width, height) = fit((shot.width(), shot.height()));
    let side = |dip: f32| ((dip * scale).round() as u32).max(1);
    let whole =
        image::RgbaImage::from_raw(shot.width(), shot.height(), shot.pixels.as_bytes().to_vec())
            .unwrap_or_default();
    let small = image::imageops::thumbnail(&whole, side(width), side(height));
    let pixels = SharedPixelBuffer::clone_from_slice(&small, small.width(), small.height());
    (Image::from_rgba8(pixels), (width, height))
}

/// The size in [`ROOM`] of a picture of this many pixels, never larger than it is.
fn fit((width, height): (u32, u32)) -> (f32, f32) {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let by = (ROOM.0 / width).min(ROOM.1 / height).min(1.0);
    ((width * by).max(2.0), (height * by).max(2.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_of_any_shape_fits_its_room() {
        assert_eq!(fit((40, 20)), (40.0, 20.0), "a small one is not blown up");
        for size in [(3840, 2160), (100, 4000), (5000, 3), (1, 1), (0, 0)] {
            let (w, h) = fit(size);
            assert!(
                (2.0..=ROOM.0).contains(&w) && (2.0..=ROOM.1).contains(&h),
                "{size:?}"
            );
        }
        let (w, h) = fit((1920, 1080));
        assert!((w / h - 16.0 / 9.0).abs() < 0.01);
    }
}
