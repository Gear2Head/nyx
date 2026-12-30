//! The song's words on the desktop: the line that is sung and the next one, low on the primary
//! monitor over everything, without a background. Clicks go through to what lies under them.

use std::{rc::Rc, time::Duration};

use lantern_game::foreground;
use nyx_light::ui::{LyricWord, WordsWindow};
use slint::{Color, ComponentHandle, ModelRc, Timer, VecModel};
use windows::Win32::Foundation::RECT;

use super::{
    dpi,
    layered::{self, Event, Layered},
    mate,
};
use crate::platform;

/// The window in DIP, and how far it stays from the lower edge of the work area.
const SIZE: (f32, f32) = (960.0, 84.0);
const RISE: f32 = 28.0;

pub(super) struct Words {
    window: WordsWindow,
    layered: Rc<Layered>,
}

impl Words {
    pub fn new() -> Result<Self, String> {
        let monitor = foreground::primary_monitor();
        let work = mate::work_area(monitor).ok_or("ekran bulunamadı")?;
        let scale = dpi(monitor) as f32 / 96.0;
        let layered = Layered::glass(scale, place(work, scale), SIZE, on_event)?;
        let window =
            platform::island(layered.clone(), WordsWindow::new).map_err(|e| e.to_string())?;
        window.show().map_err(|e| e.to_string())?;
        layered.show_below(0);
        Ok(Self { window, layered })
    }

    pub fn show(&self, row: Vec<LyricWord>, next: &str, accent: Color) {
        self.window.set_size(text_size(&row));
        self.window.set_words(ModelRc::new(VecModel::from(row)));
        self.window.set_next(next.into());
        self.window.set_accent(accent);
    }

    /// Follows [`layered::unseen`].
    pub fn follow_unseen(&self) {
        self.layered.follow_unseen();
    }
}

impl Drop for Words {
    fn drop(&mut self) {
        // Nothing is left to hide if this fails, because the window goes next.
        let _ = self.window.hide();
    }
}

/// The top-left corner in physical pixels: in the middle, low in the work area.
fn place(work: RECT, scale: f32) -> (i32, i32) {
    let (w, h) = layered::pixels(scale, SIZE);
    (
        work.left + (work.right - work.left - w as i32) / 2,
        work.bottom - h as i32 - (RISE * scale) as i32,
    )
}

/// The letters' size in DIP with which the line fits the window, as long as it can still be read.
fn text_size(row: &[LyricWord]) -> f32 {
    let letters: usize = row.iter().map(|word| word.text.chars().count() + 1).sum();
    // A letter of the bold font is somewhat wider than half its size.
    (SIZE.0 / (letters.max(1) as f32 * 0.6)).clamp(13.0, 26.0)
}

/// A changed monitor has the window made anew. Not from inside its own message.
fn on_event(event: Event) -> bool {
    if matches!(event, Event::Display) {
        Timer::single_shot(Duration::ZERO, || {
            super::with_live(super::lyrics::replace_words);
        });
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_lies_low_in_the_middle_of_the_work_area() {
        let work = RECT {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1032,
        };
        assert_eq!(place(work, 1.0), (1920 + 480, 1032 - 84 - 28));
    }

    #[test]
    fn a_long_line_is_written_smaller() {
        let row = |words: usize| {
            let word = LyricWord {
                text: "kelime".into(),
                sung: false,
            };
            text_size(&vec![word; words])
        };
        assert_eq!(row(0), 26.0);
        assert_eq!(row(4), 26.0);
        assert!(row(12) < 26.0 && row(12) > 13.0);
        assert_eq!(row(60), 13.0);
    }
}
