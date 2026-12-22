//! Whether the screen moved: a small signature of a screenshot, the wait after an input until the
//! picture is still, and the same step chosen again and again for nothing. Pure logic, so every
//! rule is tested without a screen.

use std::time::Duration;

use image::RgbImage;

use crate::action::Step;

const COLS: u32 = 32;
const ROWS: u32 = 18;
const CELLS: usize = (COLS * ROWS) as usize;
/// A blinking caret changes at most this many cells, each by at most this much brightness.
const CARET_CELLS: usize = 3;
const CARET_LEVEL: u8 = 4;

/// The wait after an input: at least and at most this long.
const STILL_FROM: Duration = Duration::from_millis(150);
const STILL_LIMIT: Duration = Duration::from_millis(1500);
/// A started app may take this long to show anything, and this long in all.
const APP_SHOWS: Duration = Duration::from_millis(2500);
const APP_LIMIT: Duration = Duration::from_millis(4000);

/// A step chosen this often in a row without any effect ends the run.
const STUCK: u32 = 3;
/// Points this close are the same target.
const SAME_POINT: i32 = 6;

/// The mean brightness of each cell of a coarse grid over the screen.
#[derive(Clone)]
pub struct Signature([u8; CELLS]);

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
        Self(std::array::from_fn(|i| {
            (sums[i] / (counts[i].max(1) * 1000)) as u8
        }))
    }

    /// Whether both show the same screen, but for what a blinking caret changes.
    // shortcut: a single typed letter is as small as a caret, so it reads as no change; keep the
    // caret's own place out of the comparison if that misleads the model.
    pub fn same(&self, other: &Self) -> bool {
        let mut slight = 0;
        self.0.iter().zip(&other.0).all(|(a, b)| {
            let by = a.abs_diff(*b);
            slight += usize::from(by > 0);
            by <= CARET_LEVEL && slight <= CARET_CELLS
        })
    }
}

/// The wait after one input, fed with a sample of the screen every now and then.
pub struct Settling {
    /// For a started app: the screen before it, which must change first.
    before: Option<Signature>,
    last: Option<Signature>,
    limit: Duration,
}

impl Settling {
    pub fn after_input() -> Self {
        Self {
            before: None,
            last: None,
            limit: STILL_LIMIT,
        }
    }

    pub fn after_open(before: Signature) -> Self {
        Self {
            before: Some(before),
            last: None,
            limit: APP_LIMIT,
        }
    }

    /// Takes the sample `now`, made `at` after the input; true once the wait is over.
    pub fn over(&mut self, at: Duration, now: &Signature) -> bool {
        let still = self.last.as_ref().is_some_and(|last| last.same(now));
        self.last = Some(now.clone());
        if at >= self.limit {
            return true;
        }
        match &self.before {
            Some(before) if before.same(now) => at >= APP_SHOWS,
            // It showed something; from here on only stillness counts.
            Some(_) => {
                self.before = None;
                false
            }
            None => still && at >= STILL_FROM,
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
            // Also held against the screen before the first one: three letters deleted one by one
            // are each as small as a caret, but not together.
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
    fn a_blinking_caret_is_no_change_but_a_control_is() {
        let empty = screen(&[]);
        assert!(empty.same(&screen(&[])));
        assert!(empty.same(&screen(&[(500, 300, 2, 24)])), "a caret");
        assert!(
            empty.same(&screen(&[(500, 290, 2, 24)])),
            "a caret over the edge of two cells"
        );
        assert!(!empty.same(&screen(&[(500, 300, 16, 16)])), "a ticked box");
        assert!(!empty.same(&screen(&[(400, 200, 300, 400)])), "a menu");
        let carets: Vec<_> = (0..5).map(|i| (100 + 200 * i, 300, 2, 24)).collect();
        assert!(!empty.same(&screen(&carets)), "small changes all over");
        // Sizes that do not divide evenly, and one smaller than the grid.
        for (w, h) in [(1366, 768), (5, 3), (0, 0)] {
            let shot = RgbImage::new(w, h);
            assert!(Signature::of(&shot).same(&Signature::of(&shot)));
        }
    }

    #[test]
    fn an_input_is_over_once_the_screen_is_still() {
        let (a, b) = (screen(&[]), screen(&[(0, 0, 600, 600)]));
        let mut wait = Settling::after_input();
        assert!(!wait.over(MS(50), &a), "nothing to compare with");
        assert!(!wait.over(MS(100), &a), "still, but too early");
        assert!(wait.over(MS(200), &a));
        let mut wait = Settling::after_input();
        for (at, now) in [(100, &a), (200, &b), (300, &a), (400, &b)] {
            assert!(!wait.over(MS(at), now), "moving at {at}");
        }
        assert!(wait.over(MS(500), &b));
        let mut wait = Settling::after_input();
        assert!(!wait.over(MS(1400), &a));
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
    fn small_changes_that_add_up_are_not_stuck() {
        // Three letters deleted one by one, each no bigger than a caret.
        let letters = |n: u32| {
            screen(
                &(0..n)
                    .map(|i| (490 + 12 * i, 300, 3, 16))
                    .collect::<Vec<_>>(),
            )
        };
        let key = Step::Key(crate::action::combo_of("backspace").unwrap());
        let mut streak = Streak::default();
        for left in [4, 3, 2, 1] {
            assert!(letters(left).same(&letters(left - 1)), "{left}");
            assert!(!streak.stuck(&key, &letters(left), &letters(left - 1)));
        }
    }
}
