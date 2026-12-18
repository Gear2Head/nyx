//! Samples one area of one monitor and recovers from capture errors.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::HMONITOR;

use crate::capture::Capture;
use crate::vision::{Image, Region};
use crate::watcher::CaptureState;

const BACKOFF_MIN: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(10);
/// Black is normal during loading screens, so it is reported only when it lasts.
const BLACK_FOR: Duration = Duration::from_secs(5);
const THUMB_SIDE: u32 = 160;

pub(crate) struct Screen {
    monitor: Option<HMONITOR>,
    pub(crate) capture: Option<Capture>,
    /// Small copy of the newest picture.
    pub(crate) thumb: Option<Image>,
    retry_at: Option<Instant>,
    backoff: Duration,
    black_since: Option<Instant>,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            monitor: None,
            capture: None,
            thumb: None,
            retry_at: None,
            backoff: BACKOFF_MIN,
            black_since: None,
        }
    }
}

impl Screen {
    /// Nothing usable to look at right now.
    pub(crate) fn is_dark(&self) -> bool {
        self.black_since.is_some() || self.capture.is_none()
    }

    /// Several attempts in a row failed, so this is not a mere mode change.
    pub(crate) fn keeps_failing(&self) -> bool {
        self.backoff > Duration::from_secs(1)
    }

    /// Takes one sample and tells whether the picture is new. `None` while waiting to retry
    /// after an error.
    pub(crate) fn sample(
        &mut self,
        monitor: HMONITOR,
        area: Option<RECT>,
        now: Instant,
    ) -> Option<(bool, CaptureState)> {
        if self.monitor != Some(monitor) {
            // Neither the picture nor the waiting time of another monitor counts here.
            *self = Self {
                monitor: Some(monitor),
                ..Self::default()
            };
        }
        if self.capture.is_none() && self.retry_at.is_some_and(|t| now < t) {
            return None;
        }
        match self.try_sample(monitor, area) {
            Ok(fresh) => {
                // Also when unchanged, so a guest can tell a still screen from no watcher.
                if let Some(thumb) = &self.thumb {
                    crate::capture::offer_picture(monitor, thumb);
                }
                if fresh {
                    self.backoff = BACKOFF_MIN;
                    let black = self.thumb.as_ref().is_some_and(Image::is_black);
                    self.black_since = black.then(|| self.black_since.unwrap_or(now));
                }
                let long = self.black_since.is_some_and(|t| now - t >= BLACK_FOR);
                Some((
                    fresh,
                    if long {
                        CaptureState::Black
                    } else {
                        CaptureState::Running
                    },
                ))
            }
            Err(e) => {
                // Lost access, a mode change and a removed device all need new objects.
                self.capture = None;
                self.thumb = None;
                self.retry_at = Some(now + self.backoff);
                self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
                Some((false, CaptureState::Failed(e.message())))
            }
        }
    }

    fn try_sample(&mut self, monitor: HMONITOR, area: Option<RECT>) -> windows::core::Result<bool> {
        let capture = match &mut self.capture {
            Some(c) => c,
            none => none.insert(Capture::open(monitor)?),
        };
        let Some(area) = area else {
            return Ok(false);
        };
        let fresh = capture.acquire(area)?;
        if fresh {
            self.thumb = Some(capture.read(Region::FULL, THUMB_SIDE)?);
        }
        Ok(fresh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failing_monitor_does_not_delay_the_next_one() {
        // Handles that no output has, so nothing is captured.
        let [gone, next] = [1usize, 2].map(|i| HMONITOR(i as _));
        let mut screen = Screen::default();
        let mut now = Instant::now();
        for _ in 0..5 {
            let sample = screen.sample(gone, None, now);
            assert!(matches!(sample, Some((false, CaptureState::Failed(_)))));
            assert!(screen.sample(gone, None, now).is_none(), "waits");
            now += BACKOFF_MAX;
        }
        assert!(screen.keeps_failing());
        assert!(screen.sample(next, None, now).is_some());
        assert!(!screen.keeps_failing());
    }
}
