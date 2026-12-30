//! The blurred screen behind the open island. A thread reads that part of the screen at a quarter of
//! its size, at most 30 times a second, blurs and darkens it; the window lays it under what it
//! draws. Nothing is read while the island is closed, covered or a full-screen window is in front
//! on any monitor, and nothing is kept.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use lantern_game::{
    capture::{self, Capture},
    foreground,
    vision::{Image, Region},
};
use windows::Win32::{Foundation::RECT, Graphics::Gdi::HMONITOR};

use super::{IslandState, Live, choices, front, layered::Bgra, view, with_live};

/// At most 30 pictures a second.
const TICK: Duration = Duration::from_millis(34);
/// After a failure, such as a locked screen, the next try waits this long.
const RETRY: Duration = Duration::from_millis(500);
/// How often a full-screen window on another monitor is looked for.
const LOOK: Duration = Duration::from_secs(1);
/// The picture is this many times smaller than the screen.
const SMALLER: u32 = 4;
/// Of one box blur of three, in DIP; together they reach three times as far.
const BLUR: f32 = 20.0;
/// How much of the screen comes through the dark surface, of 255: over a white window the quiet text
/// still has a contrast of 4.5.
const THROUGH: u32 = 44;
/// It comes and goes in this many pictures.
const STEPS: u32 = 6;

/// What shines through, small, blurred and darkened, in the order of a Windows bitmap.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    width: usize,
    height: usize,
    light: Vec<[u8; 3]>,
}

impl Picture {
    /// Blurs `image`. Its light is whole; [`Picture::dimmed`] makes it a background.
    fn blurred(image: &Image, radius: usize) -> Self {
        let (width, height) = (image.width as usize, image.height as usize);
        let mut light: Vec<[u8; 3]> = image
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| [p[2], p[1], p[0]])
            .collect();
        let mut line = Vec::with_capacity(width.max(height));
        for _ in 0..3 {
            for y in 0..height {
                box_blur(&mut light, y * width, 1, width, radius, &mut line);
            }
            for x in 0..width {
                box_blur(&mut light, x, width, height, radius, &mut line);
            }
        }
        Self {
            width,
            height,
            light,
        }
    }

    /// As much of it as comes through at `step` of [`STEPS`].
    fn dimmed(&self, step: u32) -> Self {
        let dim = |c: u8| (u32::from(c) * THROUGH * step / (255 * STEPS)) as u8;
        Self {
            light: self.light.iter().map(|p| p.map(dim)).collect(),
            ..*self
        }
    }

    /// Copies `area` (left, top, right, bottom) of a bitmap of `size` to `to`, with the picture,
    /// stretched over the whole bitmap, under it. Only the surface lets it through: the shadow
    /// around it stays as it is.
    pub fn under(
        &self,
        from: &[Bgra],
        to: &mut [Bgra],
        size: (usize, usize),
        area: (usize, usize, usize, usize),
    ) {
        let (left, top, right, bottom) = area;
        let across: Vec<_> = (left..right)
            .map(|x| between(x, size.0, self.width))
            .collect();
        let mut row = vec![[0u32; 3]; self.width];
        for y in top..bottom {
            let (above, below, part) = between(y, size.1, self.height);
            for (x, out) in row.iter_mut().enumerate() {
                let (a, b) = (
                    self.light[above * self.width + x],
                    self.light[below * self.width + x],
                );
                *out = std::array::from_fn(|c| {
                    u32::from(a[c]) * (256 - part) + u32::from(b[c]) * part
                });
            }
            let line = y * size.0 + left..y * size.0 + right;
            for ((new, old), &(a, b, part)) in
                to[line.clone()].iter_mut().zip(&from[line]).zip(&across)
            {
                let alpha = u32::from(old.a);
                let share = (alpha * 2).saturating_sub(255);
                let lit = |c: usize, own: u8| {
                    let light = (row[a][c] * (256 - part) + row[b][c] * part) >> 16;
                    let room = alpha - u32::from(own).min(alpha);
                    own + (light * share * room / (255 * 255)) as u8
                };
                *new = Bgra {
                    b: lit(0, old.b),
                    g: lit(1, old.g),
                    r: lit(2, old.r),
                    a: old.a,
                };
            }
        }
    }
}

/// The two of `small` places that `at` of `large` lies between, and how far on, of 256.
fn between(at: usize, large: usize, small: usize) -> (usize, usize, u32) {
    let place = ((at * 2 + 1) * small * 128 / large).saturating_sub(128);
    let first = (place / 256).min(small - 1);
    (first, (first + 1).min(small - 1), (place % 256) as u32)
}

/// Averages every place of a line with `radius` neighbours on both sides; the ends go on.
fn box_blur(
    light: &mut [[u8; 3]],
    start: usize,
    step: usize,
    len: usize,
    radius: usize,
    line: &mut Vec<[u8; 3]>,
) {
    line.clear();
    line.extend((0..len).map(|i| light[start + i * step]));
    let at = |i: isize| line[i.clamp(0, len as isize - 1) as usize];
    let reach = radius as isize;
    let count = 2 * radius as u32 + 1;
    let mut sum = [0u32; 3];
    for i in -reach..=reach {
        let p = at(i);
        for c in 0..3 {
            sum[c] += u32::from(p[c]);
        }
    }
    for i in 0..len as isize {
        light[start + i as usize * step] = sum.map(|s| ((s + count / 2) / count) as u8);
        let (new, old) = (at(i + reach + 1), at(i - reach));
        for c in 0..3 {
            sum[c] = sum[c] + u32::from(new[c]) - u32::from(old[c]);
        }
    }
}

/// The part of the screen behind the bitmap.
#[derive(Clone, Copy)]
struct Behind {
    /// The monitor's handle, which is only handed back to Windows.
    monitor: isize,
    area: RECT,
    radius: usize,
    calm: bool,
}

/// The thread that reads; it sleeps while nothing is wanted and ends when this is dropped.
pub struct Glass {
    wanted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Glass {
    fn start(behind: Behind) -> Option<Self> {
        let (wanted, stop) = (Arc::new(AtomicBool::new(false)), Arc::default());
        let (on, end) = (Arc::clone(&wanted), Arc::clone(&stop));
        let thread = thread::Builder::new()
            .name("island-glass".into())
            .spawn(move || run(&behind, &on, &end))
            .ok()?;
        Some(Self {
            wanted,
            stop,
            thread: Some(thread),
        })
    }

    fn want(&self, on: bool) {
        if self.wanted.swap(on, Ordering::AcqRel) != on
            && let Some(thread) = &self.thread
        {
            thread.thread().unpark();
        }
    }
}

impl Drop for Glass {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

/// The step after `step`, on the way in while there is something to show, else on the way out.
fn next(step: u32, shown: bool, calm: bool) -> u32 {
    match (shown, calm) {
        (true, true) => STEPS,
        (false, true) => 0,
        (true, false) => (step + 1).min(STEPS),
        (false, false) => step.saturating_sub(1),
    }
}

fn run(behind: &Behind, wanted: &AtomicBool, stop: &AtomicBool) {
    let monitor = HMONITOR(behind.monitor as _);
    let mut own: Option<Capture> = None;
    let mut last: Option<Image> = None;
    let mut picture: Option<Picture> = None;
    let mut step = 0;
    let mut playing = false;
    let mut looked: Option<Instant> = None;
    while !stop.load(Ordering::Acquire) {
        let on = wanted.load(Ordering::Acquire);
        let mut fresh = false;
        let mut read = false;
        if on {
            if looked.is_none_or(|at| at.elapsed() >= LOOK) {
                looked = Some(Instant::now());
                playing = foreground::current().is_some_and(|w| w.covers_monitor);
            }
            if !playing && !capture::last_yields(monitor) {
                match grab(&mut own, monitor, behind.area) {
                    Ok(new) => {
                        read = true;
                        if new.is_some() && new != last {
                            picture = new.as_ref().map(|i| Picture::blurred(i, behind.radius));
                            last = new;
                            fresh = true;
                        }
                    }
                    Err(_) => own = None,
                }
            } else {
                own = None;
            }
        } else {
            own = None;
            looked = None;
        }
        let before = step;
        step = next(step, read && picture.is_some(), behind.calm);
        if step != before || (fresh && step > 0) {
            let shown = (step > 0)
                .then(|| picture.as_ref().map(|p| p.dimmed(step)))
                .flatten();
            let _ = slint::invoke_from_event_loop(move || {
                with_live(|live| {
                    // The choice may have been taken back while this one was on its way.
                    if shown.is_none() || live.glass.borrow().is_some() {
                        live.layered.glass(shown);
                    }
                });
            });
        }
        if step == 0 && !read {
            // The next one starts from what is there then.
            (last, picture) = (None, None);
        }
        match (on, step) {
            (false, 0) => thread::park(),
            (true, 0) if !read => thread::park_timeout(RETRY),
            _ => thread::sleep(TICK),
        }
    }
}

/// The screen there, or `None` when nothing changed since the last time.
fn grab(
    own: &mut Option<Capture>,
    monitor: HMONITOR,
    area: RECT,
) -> windows::core::Result<Option<Image>> {
    let capture = match own {
        Some(capture) => capture,
        none => none.insert(Capture::open_last(monitor)?),
    };
    if !capture.acquire(area)? {
        return Ok(None);
    }
    let side = (area.right - area.left).max(area.bottom - area.top) as u32 / SMALLER;
    capture.read(Region::FULL, side).map(Some)
}

/// The views it shows behind. The closed island is a black notch that rests for hours, and an
/// approval sheet stays plain, so it reads the same over any window.
fn shows(view: IslandState) -> bool {
    matches!(
        view,
        IslandState::Panel
            | IslandState::Compact
            | IslandState::Peek
            | IslandState::Live
            | IslandState::Hud
            | IslandState::Activity
            | IslandState::Greeting
    )
}

/// Has the glass follow what the island shows now and what the user chose.
pub(super) fn follow(live: &Live) {
    let mut glass = live.glass.borrow_mut();
    if !choices::glass() || !live.layered.keeps_out() {
        if glass.take().is_some() {
            live.layered.glass(None);
        }
        return;
    }
    let on = !front::covered() && shows(view(live));
    if on && glass.is_none() {
        let (x, y) = live.layered.origin();
        let (width, height) = live.layered.pixels();
        *glass = Glass::start(Behind {
            monitor: choices::monitor().0 as isize,
            area: RECT {
                left: x,
                top: y,
                right: x + width as i32,
                bottom: y + height as i32,
            },
            radius: (BLUR * live.layered.scale() / SMALLER as f32).round() as usize,
            calm: live.calm,
        });
    }
    if let Some(glass) = glass.as_ref() {
        glass.want(on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Image {
        let rgba = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let [r, g, b] = pixel(x, y);
                [r, g, b, 255]
            })
            .collect();
        Image {
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn a_blur_keeps_a_plain_screen_and_softens_an_edge() {
        let plain = Picture::blurred(&image(20, 6, |_, _| [200, 100, 50]), 5);
        assert!(plain.light.iter().all(|p| *p == [50, 100, 200]));
        let edge = Picture::blurred(
            &image(40, 6, |x, _| if x < 20 { [0; 3] } else { [255; 3] }),
            3,
        );
        let row: Vec<u8> = edge.light[..40].iter().map(|p| p[0]).collect();
        assert!(row.is_sorted(), "{row:?}");
        assert_eq!((row[0], row[39]), (0, 255));
        assert!((100..156).contains(&row[20]), "{row:?}");
        // Smaller than the blur is no trouble.
        assert_eq!(
            Picture::blurred(&image(1, 1, |_, _| [9; 3]), 5).light,
            [[9; 3]]
        );
    }

    #[test]
    fn only_the_dark_surface_lets_it_through() {
        let white = Picture::blurred(&image(3, 2, |_, _| [255; 3]), 1).dimmed(STEPS);
        assert!(white.light.iter().all(|p| *p == [THROUGH as u8; 3]));
        let grey = |c, a| Bgra {
            b: c,
            g: c,
            r: c,
            a,
        };
        // Text, the surface, the shadow, nothing.
        let from = [grey(255, 255), grey(0, 255), grey(0, 70), grey(0, 0)];
        let mut to = [Bgra::default(); 4];
        white.under(&from, &mut to, (4, 1), (0, 0, 4, 1));
        assert_eq!(to[0], from[0]);
        assert_eq!(to[1], grey(THROUGH as u8, 255));
        assert_eq!(to[2..], from[2..]);
        for a in 0..=255 {
            let from = [grey(a / 2, a)];
            let mut to = from;
            white.under(&from, &mut to, (1, 1), (0, 0, 1, 1));
            assert!(to[0].r <= a, "no colour is above its alpha");
        }
    }

    #[test]
    fn only_the_asked_part_is_written() {
        let picture = Picture::blurred(&image(4, 4, |x, _| [x as u8 * 60; 3]), 0).dimmed(STEPS);
        let from = [Bgra {
            a: 255,
            ..Bgra::default()
        }; 64];
        let mut to = [Bgra::default(); 64];
        picture.under(&from, &mut to, (8, 8), (2, 1, 7, 3));
        for (i, p) in to.iter().enumerate() {
            let inside = (2..7).contains(&(i % 8)) && (1..3).contains(&(i / 8));
            assert_eq!(p.a == 255, inside, "{i}");
        }
        let row: Vec<u8> = to[10..15].iter().map(|p| p.r).collect();
        assert!(row.is_sorted() && row[0] < row[4], "{row:?}");
    }

    #[test]
    fn it_comes_and_goes_in_steps_and_cuts_for_reduced_motion() {
        let mut step = 0;
        for _ in 0..STEPS {
            step = next(step, true, false);
        }
        assert_eq!((step, next(step, true, false)), (STEPS, STEPS));
        assert_eq!(next(step, false, false), STEPS - 1);
        assert_eq!(next(0, false, false), 0);
        assert_eq!((next(0, true, true), next(STEPS, false, true)), (STEPS, 0));
    }

    #[test]
    fn a_closed_island_and_a_sheet_stay_plain() {
        for view in [
            IslandState::Notch,
            IslandState::Music,
            IslandState::Info,
            IslandState::Sheet,
        ] {
            assert!(!shows(view), "{view:?}");
        }
        assert!(shows(IslandState::Panel) && shows(IslandState::Live));
    }
}
