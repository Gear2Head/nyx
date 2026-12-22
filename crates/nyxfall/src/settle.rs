//! Whether the screen moved: a small signature of a screenshot, the wait after an input until the
//! picture is still, and the same step chosen again and again for nothing. Pure logic, so every
//! rule is tested without a screen.

use std::hash::{DefaultHasher, Hasher};
use std::time::Duration;

use image::RgbImage;

use crate::action::Step;

const COLS: u32 = 32;
const ROWS: u32 = 18;
const CELLS: usize = (COLS * ROWS) as usize;
/// A blinking caret changes at most this many cells, each by at most this much brightness.
const CARET_CELLS: usize = 3;
const CARET_LEVEL: u8 = 4;

/// What an input does may take this long to begin, and this long in all.
const INPUT_SHOWS: Duration = Duration::from_millis(700);
const INPUT_LIMIT: Duration = Duration::from_millis(1500);
/// The same for a started app.
const APP_SHOWS: Duration = Duration::from_millis(2500);
const APP_LIMIT: Duration = Duration::from_millis(4000);

/// A step chosen this often in a row without any effect ends the run.
const STUCK: u32 = 3;
/// Points this close are the same target.
const SAME_POINT: i32 = 6;

/// A screenshot, small enough to keep.
#[derive(Clone)]
pub struct Signature {
    /// The mean brightness of each cell of a coarse grid over the screen.
    grid: [u8; CELLS],
    /// A hash of every pixel.
    pixels: u64,
}

impl Signature {
    pub fn of(shot: &RgbImage) -> Self {
        let (w, h) = shot.dimensions();
        let cols: Vec<usize> = (0..w).map(|x| (x * COLS / w) as usize).collect();
        let mut sums = [0u64; CELLS];
        let mut counts = [0u64; CELLS];
        for (y, row) in shot.enumerate_rows() {
            let first = (y * ROWS / h * COLS) as usize;
            for (col, (_, _, pixel)) in cols.iter().zip(row) {
                let [r, g, b] = pixel.0.map(u64::from);
                sums[first + col] += 299 * r + 587 * g + 114 * b;
                counts[first + col] += 1;
            }
        }
        let mut hasher = DefaultHasher::new();
        hasher.write(shot.as_raw());
        Self {
            grid: std::array::from_fn(|i| (sums[i] / (counts[i].max(1) * 1000)) as u8),
            pixels: hasher.finish(),
        }
    }

    /// Whether both show exactly the same screen: what the model is told, as one typed letter is
    /// an effect. A blinking caret or a clock then counts as one too, which misleads nobody.
    pub fn same(&self, other: &Self) -> bool {
        self.pixels == other.pixels
    }

    /// Whether both look the same but for what a blinking caret changes. Only for the wait, which a
    /// caret must neither cut short nor keep up.
    fn still(&self, other: &Self) -> bool {
        let mut slight = 0;
        self.grid.iter().zip(&other.grid).all(|(a, b)| {
            let by = a.abs_diff(*b);
            slight += usize::from(by > 0);
            by <= CARET_LEVEL && slight <= CARET_CELLS
        })
    }
}

/// The wait after one input, fed with a sample of the screen every now and then.
pub struct Settling {
    /// The screen before it, which must change first.
    before: Signature,
    last: Option<Signature>,
    /// How long that may take, and how long all of it.
    shows: Duration,
    limit: Duration,
}

impl Settling {
    pub fn after_input(before: Signature) -> Self {
        Self {
            before,
            last: None,
            shows: INPUT_SHOWS,
            limit: INPUT_LIMIT,
        }
    }

    pub fn after_open(before: Signature) -> Self {
        Self {
            before,
            last: None,
            shows: APP_SHOWS,
            limit: APP_LIMIT,
        }
    }

    /// Takes the sample `now`, made `at` after the input; true once the wait is over.
    pub fn over(&mut self, at: Duration, now: &Signature) -> bool {
        let still = self.last.as_ref().is_some_and(|last| last.still(now));
        self.last = Some(now.clone());
        at >= self.limit
            || if self.before.still(now) {
                at >= self.shows
            } else {
                still
            }
    }
}

/// The last step, the screen before the first of its repeats, and how many of them in a row
/// changed nothing.
#[derive(Default)]
pub struct Streak(Option<(Step, Signature, u32)>);

impl Streak {
    /// Counts `step`, decided on the screen `before` and leaving `after`; true once the same step
    /// changed nothing for the third time in a row.
    pub fn stuck(&mut self, step: &Step, before: &Signature, after: &Signature) -> bool {
        let unchanged = before.same(after);
        let (first, count) = match self.0.take() {
            // Also held against the screen before the first one: an effect that came only after the
            // wait is one too.
            Some((last, first, count)) if unchanged && alike(&last, step) && first.same(after) => {
                (first, count + 1)
            }
            _ => (before.clone(), u32::from(unchanged)),
        };
        self.0 = Some((step.clone(), first, count));
        count >= STUCK
    }
}

/// Whether two steps do the same: the same kind at nearly the same point, or the same text, keys
/// or app.
fn alike(a: &Step, b: &Step) -> bool {
    let near = |a: (i32, i32), b: (i32, i32)| {
        (a.0 - b.0).abs() <= SAME_POINT && (a.1 - b.1).abs() <= SAME_POINT
    };
    match (a, b) {
        (Step::Click { x, y }, Step::Click { x: u, y: v })
        | (Step::Scroll { x, y, .. }, Step::Scroll { x: u, y: v, .. })
        | (Step::Point { x, y, .. }, Step::Point { x: u, y: v, .. }) => near((*x, *y), (*u, *v)),
        (Step::Type(a), Step::Type(b)) | (Step::Open(a), Step::Open(b)) => a == b,
        (Step::Key(a), Step::Key(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use image::Rgb;

    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    /// One typed letter is as small as a caret.
    const LETTER: (u32, u32, u32, u32) = (490, 300, 3, 16);

    /// A white 1920x1080 screen with `dark` rectangles (x, y, w, h) on it.
    fn screen(dark: &[(u32, u32, u32, u32)]) -> Signature {
        let mut shot = RgbImage::from_pixel(1920, 1080, Rgb([255; 3]));
        for (x, y, w, h) in dark {
            for (x, y) in (*x..x + w).flat_map(|x| (*y..y + h).map(move |y| (x, y))) {
                shot.put_pixel(x, y, Rgb([0; 3]));
            }
        }
        Signature::of(&shot)
    }

    #[test]
    fn one_letter_is_a_change_though_the_screen_counts_as_still() {
        let empty = screen(&[]);
        assert!(empty.same(&screen(&[])));
        let mut shot = RgbImage::from_pixel(1920, 1080, Rgb([255; 3]));
        shot.put_pixel(1919, 1079, Rgb([255, 255, 254]));
        for small in [screen(&[LETTER]), Signature::of(&shot)] {
            assert!(!empty.same(&small));
            assert!(empty.still(&small));
        }
    }

    #[test]
    fn a_blinking_caret_is_still_but_a_control_is_not() {
        let empty = screen(&[]);
        assert!(empty.still(&screen(&[])));
        assert!(empty.still(&screen(&[(500, 300, 2, 24)])), "a caret");
        assert!(
            empty.still(&screen(&[(500, 290, 2, 24)])),
            "a caret over the edge of two cells"
        );
        assert!(!empty.still(&screen(&[(500, 300, 16, 16)])), "a ticked box");
        assert!(!empty.still(&screen(&[(400, 200, 300, 400)])), "a menu");
        let carets: Vec<_> = (0..5).map(|i| (100 + 200 * i, 300, 2, 24)).collect();
        assert!(!empty.still(&screen(&carets)), "small changes all over");
        // Sizes that do not divide evenly, and one smaller than the grid.
        for (w, h) in [(1366, 768), (5, 3), (0, 0)] {
            let shot = RgbImage::new(w, h);
            assert!(Signature::of(&shot).same(&Signature::of(&shot)));
            assert!(Signature::of(&shot).still(&Signature::of(&shot)));
        }
    }

    #[test]
    fn an_input_is_over_once_the_screen_changed_and_is_still() {
        let (a, b) = (screen(&[]), screen(&[(0, 0, 600, 600)]));
        let (caret, letter) = (screen(&[(900, 300, 2, 24)]), screen(&[LETTER]));
        // (what is seen every 100 ms, when the wait is over, whether something changed)
        for (seen, over, changed) in [
            (vec![&b, &b], 200, true),
            // It starts late: the wait goes on until then.
            (vec![&a, &a, &b, &b], 400, true),
            (vec![&a; 7], 700, false),
            // A caret does not cut the wait short, and a letter is told as a change.
            (vec![&a, &caret, &caret, &a, &a, &a, &a], 700, false),
            (vec![&letter; 7], 700, true),
            // A button that only flashed: what it does may still come.
            (vec![&b, &a, &a, &b, &b], 500, true),
        ] {
            let mut wait = Settling::after_input(a.clone());
            let mut at = 0;
            let last = seen.into_iter().find(|now| {
                at += 100;
                wait.over(MS(at), now)
            });
            assert_eq!(at, over);
            assert_eq!(!a.same(last.unwrap()), changed, "over at {over}");
        }
        let c = screen(&[(900, 0, 600, 600)]);
        let mut wait = Settling::after_input(a);
        for (i, now) in [&b, &c].into_iter().cycle().take(14).enumerate() {
            assert!(!wait.over(MS(100 * (i as u64 + 1)), now), "moving");
        }
        assert!(wait.over(MS(1500), &b), "a video never stands still");
    }

    #[test]
    fn a_started_app_is_waited_for_until_it_shows_and_stands_still() {
        let (before, splash, window) = (
            screen(&[]),
            screen(&[(600, 300, 300, 300)]),
            screen(&[(100, 100, 900, 800)]),
        );
        let mut wait = Settling::after_open(before.clone());
        for at in [100, 200, 1000, 2400] {
            assert!(!wait.over(MS(at), &before), "nothing yet at {at}");
        }
        assert!(!wait.over(MS(2450), &splash));
        assert!(!wait.over(MS(2550), &window));
        assert!(wait.over(MS(2650), &window));
        let mut wait = Settling::after_open(before.clone());
        assert!(wait.over(MS(2500), &before), "it never showed anything");
        // A splash that is gone again is not the app yet.
        let mut wait = Settling::after_open(before.clone());
        for (at, now) in [(300, &splash), (400, &before), (500, &before)] {
            assert!(!wait.over(MS(at), now), "at {at}");
        }
        let mut wait = Settling::after_open(before);
        assert!(!wait.over(MS(3900), &splash));
        assert!(wait.over(MS(4000), &window), "never still");
    }

    #[test]
    fn the_same_step_three_times_for_nothing_is_stuck() {
        let (a, b) = (screen(&[]), screen(&[(0, 0, 600, 600)]));
        let click = |x, y| Step::Click { x, y };
        let mut streak = Streak::default();
        assert!(!streak.stuck(&click(100, 100), &a, &a));
        assert!(!streak.stuck(&click(104, 97), &a, &a));
        assert!(streak.stuck(&click(100, 100), &a, &a));
        // A change, another point or another step in between starts over.
        for other in [
            (click(100, 100), &b),
            (click(107, 100), &a),
            (Step::Type("a".into()), &a),
        ] {
            let mut streak = Streak::default();
            assert!(!streak.stuck(&click(100, 100), &a, &a));
            assert!(!streak.stuck(&other.0, &a, other.1));
            assert!(!streak.stuck(&click(100, 100), &a, &a));
            assert!(!streak.stuck(&click(100, 100), &a, &a));
        }
        let mut streak = Streak::default();
        let key = Step::Key(crate::action::combo_of("tab").unwrap());
        assert!(!streak.stuck(&key, &a, &a));
        assert!(!streak.stuck(&key, &a, &a));
        assert!(streak.stuck(&key, &a, &a));
    }

    #[test]
    fn letters_and_late_effects_are_not_stuck() {
        let key = Step::Key(crate::action::combo_of("backspace").unwrap());
        let (letter, empty) = (screen(&[LETTER]), screen(&[]));
        let mut streak = Streak::default();
        for _ in 0..4 {
            assert!(!streak.stuck(&key, &letter, &empty), "a letter goes");
        }
        // Each effect came only after its wait, so the next step starts from another screen.
        let mut streak = Streak::default();
        for before in [&letter, &letter, &empty, &empty] {
            assert!(!streak.stuck(&key, before, before));
        }
        assert!(streak.stuck(&key, &empty, &empty));
    }
}
