//! What a recording decides, apart from Windows: which frame is due, where a sound belongs and how
//! large the picture is.

use std::{collections::VecDeque, time::Duration};

/// Pictures a second.
pub const FPS: u32 = 30;
/// The most H.264 encoders take.
const MOST: (u32, u32) = (4096, 2304);

/// The size of the film of a monitor: whole where that is possible, and even on both sides.
pub fn fit(width: u32, height: u32) -> (u32, u32) {
    let share = f64::min(
        f64::from(MOST.0) / f64::from(width.max(1)),
        f64::from(MOST.1) / f64::from(height.max(1)),
    );
    let side = |side: u32| ((f64::from(side) * share.min(1.0)) as u32 & !1).max(2);
    (side(width), side(height))
}

/// Bits a second for a film of this size.
pub fn bitrate(width: u32, height: u32) -> u32 {
    (width * height / 10 * FPS).clamp(4_000_000, 40_000_000)
}

/// Gives each frame out once, and none for those that were missed.
#[derive(Default)]
pub struct Pace(Option<u64>);

impl Pace {
    /// The frame due after `elapsed`; `None` while the last one still shows.
    pub fn due(&mut self, elapsed: Duration) -> Option<u64> {
        let frame = (elapsed.as_micros() * u128::from(FPS) / 1_000_000) as u64;
        (self.0 < Some(frame)).then(|| {
            self.0 = Some(frame);
            frame
        })
    }

    /// How long until the next one.
    pub fn wait(&self, elapsed: Duration) -> Duration {
        let next = self.0.map_or(0, |frame| frame + 1);
        // One more, as the division rounds down.
        Duration::from_micros(next * 1_000_000 / u64::from(FPS) + 1).saturating_sub(elapsed)
    }
}

/// Puts the sounds of `N` sources over each other on one line of time, whose rest is silent.
pub struct Mixer<const N: usize> {
    /// The frame at the front of `sum`.
    base: i64,
    sum: VecDeque<[i32; 2]>,
    /// Where each source goes on.
    next: [i64; N],
}

impl<const N: usize> Mixer<N> {
    /// A packet this near to where its source goes on follows on it without a gap: the clock of a
    /// device is never quite that of the computer.
    const LOOSE: u64 = 2400;
    /// Nothing is that much ahead; a clock that says so is wrong.
    const AHEAD: i64 = 48_000 * 10;

    pub fn new() -> Self {
        Self {
            base: 0,
            sum: VecDeque::new(),
            next: [i64::MIN; N],
        }
    }

    /// Adds `frames` of `source` from frame `at` on, or after its last ones without one.
    pub fn place(&mut self, source: usize, at: Option<i64>, frames: &[[i16; 2]]) {
        let next = self.next[source];
        let at = match at {
            Some(at) if at.abs_diff(next) > Self::LOOSE => at,
            None if next < self.base => self.base,
            _ => next,
        };
        let end = at.saturating_add(frames.len() as i64);
        if end > self.base + Self::AHEAD {
            return;
        }
        self.next[source] = end;
        let len = usize::try_from(end - self.base).unwrap_or(0);
        if self.sum.len() < len {
            self.sum.resize(len, [0; 2]);
        }
        for (i, frame) in (at..end).zip(frames) {
            // What belongs before what was already given out is too late.
            if let Some(slot) = usize::try_from(i - self.base)
                .ok()
                .and_then(|i| self.sum.get_mut(i))
            {
                slot[0] += i32::from(frame[0]);
                slot[1] += i32::from(frame[1]);
            }
        }
    }

    /// Takes everything before frame `until`.
    pub fn take(&mut self, until: i64) -> Vec<i16> {
        let count = usize::try_from(until - self.base).unwrap_or(0);
        self.base += count as i64;
        let there = self.sum.len().min(count);
        let clip = |v: i32| v.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        let mut out: Vec<i16> = self.sum.drain(..there).flat_map(|f| f.map(clip)).collect();
        out.resize(count * 2, 0);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_is_as_large_as_its_monitor_where_it_can_be() {
        assert_eq!(fit(1920, 1080), (1920, 1080));
        assert_eq!(fit(3840, 2160), (3840, 2160));
        assert_eq!(fit(1366, 769), (1366, 768));
        assert_eq!(fit(5120, 1440), (4096, 1152));
        assert_eq!(fit(1440, 5120), (648, 2304));
        assert_eq!(fit(0, 0), (2, 2));
        assert_eq!(bitrate(1920, 1080), 6_220_800);
        assert_eq!(bitrate(2, 2), 4_000_000);
        assert_eq!(bitrate(4096, 2304), 28_311_540);
    }

    #[test]
    fn each_frame_is_due_once_and_a_late_one_is_left_out() {
        let ms = Duration::from_millis;
        let mut pace = Pace::default();
        assert_eq!(pace.wait(ms(0)), Duration::from_micros(1));
        assert_eq!(pace.due(ms(0)), Some(0));
        assert_eq!(pace.due(ms(33)), None);
        assert_eq!(pace.due(ms(34)), Some(1));
        assert_eq!(pace.due(ms(200)), Some(6));
        assert_eq!(pace.due(ms(200)), None);
        let wait = pace.wait(ms(200));
        assert!(pace.due(ms(200) + wait).is_some());
        assert_eq!(pace.wait(ms(900)), Duration::ZERO);
        // Waiting as told misses none.
        let (mut pace, mut now) = (Pace::default(), Duration::ZERO);
        for frame in 0..1000 {
            now += pace.wait(now);
            assert_eq!(pace.due(now), Some(frame));
        }
    }

    #[test]
    fn sounds_lie_where_they_were_heard() {
        let mut mixer = Mixer::<2>::new();
        mixer.place(0, Some(-2), &[[1, 1]; 4]);
        mixer.place(1, Some(1), &[[10, 20]; 2]);
        assert_eq!(mixer.take(4), [1, 1, 11, 21, 10, 20, 0, 0]);
        // Nothing played for a while.
        assert_eq!(mixer.take(6), [0; 4]);
        assert_eq!(mixer.take(5), [0; 0], "never back");
        mixer.place(0, Some(5000), &[[7, 7]; 1]);
        assert_eq!(mixer.take(5001)[(5000 - 6) * 2..], [7, 7]);
        // Too late to be heard.
        mixer.place(1, Some(100), &[[9, 9]; 5]);
        assert_eq!(mixer.take(5003), [0; 4]);
    }

    #[test]
    fn a_clock_a_little_off_makes_no_gap_and_a_wrong_one_no_harm() {
        let mut mixer = Mixer::<1>::new();
        mixer.place(0, Some(0), &[[1, 1]; 480]);
        mixer.place(0, Some(500), &[[2, 2]; 480]);
        mixer.place(0, None, &[[3, 3]; 40]);
        mixer.place(0, Some(i64::MAX), &[[4, 4]; 480]);
        let out = mixer.take(1100);
        assert_eq!((out[479 * 2], out[480 * 2]), (1, 2));
        assert_eq!((out[960 * 2], out[999 * 2], out[1000 * 2]), (3, 3, 0));
    }

    #[test]
    fn a_loud_sum_is_cut_and_does_not_turn_over() {
        let mut mixer = Mixer::<2>::new();
        mixer.place(0, None, &[[i16::MAX, i16::MIN]]);
        mixer.place(1, None, &[[i16::MAX, i16::MIN]]);
        assert_eq!(mixer.take(1), [i16::MAX, i16::MIN]);
    }
}
