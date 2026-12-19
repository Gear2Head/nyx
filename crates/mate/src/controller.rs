use std::time::{Duration, Instant};

use crate::state::{Manifest, MateState};

pub const LEVEL_LEN: usize = 8;
pub const MIN_LEVEL_STEP: Duration = Duration::from_nanos(1_000_000_000 / 30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub state: MateState,
    pub index: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Default)]
struct Levels {
    samples: [f32; LEVEL_LEN],
    next: usize,
    len: usize,
}

impl Levels {
    fn mean(&self) -> Option<f32> {
        (self.len > 0).then(|| self.samples[..self.len].iter().sum::<f32>() / self.len as f32)
    }
}

pub struct Animator {
    manifest: Manifest,
    state: MateState,
    then: MateState,
    index: u32,
    due: Instant,
    paused: Option<Duration>,
    levels: Option<Box<Levels>>,
}

impl Animator {
    pub fn new(manifest: Manifest, state: MateState, now: Instant) -> Animator {
        let mut a = Animator {
            manifest,
            state,
            then: MateState::Idle,
            index: 0,
            due: now,
            paused: None,
            levels: None,
        };
        a.enter(state, MateState::Idle, now);
        a
    }

    pub fn state(&self) -> MateState {
        self.state
    }

    pub fn frame(&self) -> Frame {
        let c = self.manifest.clip(self.state);
        Frame {
            state: self.state,
            index: self.index,
            x: self.index * self.manifest.frame_w,
            y: c.row * self.manifest.frame_h,
            w: self.manifest.frame_w,
            h: self.manifest.frame_h,
        }
    }

    pub fn set_state(&mut self, state: MateState, now: Instant) -> Option<Frame> {
        let looping = self.manifest.clip(self.state).looping;
        if state == self.state && looping {
            return None;
        }
        if !looping && self.manifest.clip(state).looping {
            self.then = state;
            return None;
        }
        self.jump_to(state, now)
    }

    pub fn jump_to(&mut self, state: MateState, now: Instant) -> Option<Frame> {
        let back = if self.manifest.clip(self.state).looping {
            self.state
        } else {
            self.then
        };
        self.play_once(state, back, now)
    }

    pub fn play_once(&mut self, state: MateState, then: MateState, now: Instant) -> Option<Frame> {
        let then = if self.manifest.clip(then).looping {
            then
        } else {
            MateState::Idle
        };
        self.enter(state, then, now);
        Some(self.frame())
    }

    pub fn tick(&mut self, now: Instant) -> Option<Frame> {
        if self.paused.is_some() || now < self.due {
            return None;
        }
        let before = self.frame();
        while now >= self.due {
            let c = self.manifest.clip(self.state);
            if let Some(v) = self.levels.as_ref().and_then(|l| l.mean()) {
                let elapsed = self.step();
                self.index = ((v * c.frames as f32) as u32).min(c.frames - 1);
                self.due += skip(elapsed, now - self.due) + self.step();
            } else if self.index + 1 < c.frames {
                self.index += 1;
                self.due += self.step();
            } else if c.looping {
                self.index = 0;
                self.due += skip(self.cycle(), now - self.due) + self.step();
            } else {
                self.enter(self.then, self.then, self.due);
            }
        }
        let after = self.frame();
        (after != before).then_some(after)
    }

    pub fn next_due(&self) -> Option<Instant> {
        self.paused.is_none().then_some(self.due)
    }

    pub fn pause(&mut self, now: Instant) {
        if self.paused.is_none() {
            self.paused = Some(self.due.saturating_duration_since(now));
        }
    }

    pub fn resume(&mut self, now: Instant) {
        if let Some(left) = self.paused.take() {
            self.due = now + left;
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    pub fn push_level(&mut self, level: f32) -> bool {
        let Some(l) = self.levels.as_mut() else {
            return false;
        };
        l.samples[l.next] = if level.is_nan() {
            0.0
        } else {
            level.clamp(0.0, 1.0)
        };
        l.next = (l.next + 1) % LEVEL_LEN;
        l.len = (l.len + 1).min(LEVEL_LEN);
        true
    }

    pub fn has_level_buffer(&self) -> bool {
        self.levels.is_some()
    }

    fn enter(&mut self, state: MateState, then: MateState, now: Instant) {
        self.state = state;
        self.then = then;
        self.index = 0;
        if state.takes_level() {
            **self.levels.get_or_insert_default() = Levels::default();
        } else {
            self.levels = None;
        }
        self.due = now + self.step();
        if self.paused.is_some() {
            self.paused = Some(self.step());
        }
    }

    fn step(&self) -> Duration {
        self.step_at(self.index)
    }

    fn cycle(&self) -> Duration {
        (0..self.manifest.clip(self.state).frames)
            .map(|i| self.step_at(i))
            .sum()
    }

    fn step_at(&self, index: u32) -> Duration {
        let ms =
            Duration::from_millis(u64::from(self.manifest.clip(self.state).ms[index as usize]));
        if self.state.takes_level() {
            ms.max(MIN_LEVEL_STEP)
        } else {
            ms
        }
    }
}

fn skip(period: Duration, gap: Duration) -> Duration {
    let (p, g) = (period.as_nanos(), gap.as_nanos());
    let n = g - g % p;
    Duration::new((n / 1_000_000_000) as u64, (n % 1_000_000_000) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(ms: u32) -> Manifest {
        let mut m = Manifest::bundled().unwrap();
        for c in m.states.values_mut() {
            c.ms.iter_mut().for_each(|v| *v = ms);
        }
        m
    }

    #[test]
    fn loop_wraps_to_the_first_frame() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Idle, t0);
        let frames = a.manifest.clip(MateState::Idle).frames;
        let mut now = t0;
        for i in 1..frames {
            now += Duration::from_millis(100);
            assert_eq!(a.tick(now).unwrap().index, i);
        }
        now += Duration::from_millis(100);
        let f = a.tick(now).unwrap();
        assert_eq!((f.index, f.x, f.state), (0, 0, MateState::Idle));
        assert_eq!(a.next_due(), Some(now + Duration::from_millis(100)));
    }

    #[test]
    fn one_shot_returns_to_the_given_state() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Idle, t0);
        a.play_once(MateState::Surprised, MateState::Listening, t0);
        let mut now = t0;
        for _ in 0..a.manifest.clip(MateState::Surprised).frames {
            now += Duration::from_millis(100);
            a.tick(now);
        }
        assert_eq!(a.state(), MateState::Listening);
        assert_eq!(a.frame().index, 0);
    }

    #[test]
    fn one_shot_from_set_state_goes_back() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Thinking, t0);
        a.set_state(MateState::Surprised, t0);
        let mut now = t0;
        for _ in 0..2 {
            now += Duration::from_millis(100);
            a.tick(now);
        }
        assert_eq!(a.state(), MateState::Thinking);
    }

    #[test]
    fn pause_stops_the_clock_and_resume_keeps_the_rest() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Idle, t0);
        a.pause(t0 + Duration::from_millis(40));
        assert_eq!(a.next_due(), None);
        assert_eq!(a.tick(t0 + Duration::from_secs(5)), None);
        let back = t0 + Duration::from_secs(10);
        a.resume(back);
        assert_eq!(a.next_due(), Some(back + Duration::from_millis(60)));
    }

    #[test]
    fn level_buffer_lives_only_in_listening_and_talking() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Idle, t0);
        assert!(!a.has_level_buffer());
        assert!(!a.push_level(0.5));
        a.set_state(MateState::Listening, t0);
        assert!(a.has_level_buffer());
        assert!(a.push_level(0.5));
        a.set_state(MateState::Talking, t0);
        assert!(a.has_level_buffer());
        a.set_state(MateState::Thinking, t0);
        assert!(!a.has_level_buffer());
        assert!(!a.push_level(0.5));
    }

    #[test]
    fn level_picks_the_frame() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Talking, t0);
        let last = a.manifest.clip(MateState::Talking).frames - 1;
        for _ in 0..LEVEL_LEN {
            a.push_level(f32::INFINITY);
        }
        assert_eq!(a.tick(t0 + Duration::from_millis(100)).unwrap().index, last);
        for _ in 0..LEVEL_LEN {
            a.push_level(f32::NAN);
        }
        assert_eq!(a.tick(t0 + Duration::from_millis(200)).unwrap().index, 0);
    }

    #[test]
    fn late_ticks_keep_the_schedule_without_drift() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Idle, t0);
        assert_eq!(a.tick(t0 + Duration::from_millis(130)).unwrap().index, 1);
        assert_eq!(a.next_due(), Some(t0 + Duration::from_millis(200)));
    }

    #[test]
    fn long_gap_lands_on_the_right_frame_once() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Walking, t0);
        let now = t0 + Duration::from_millis(100 * 4 * 1000 + 250);
        assert_eq!(a.tick(now).unwrap().index, 2);
        assert_eq!(a.next_due(), Some(t0 + Duration::from_millis(400_300)));
        assert_eq!(a.tick(now), None);
    }

    #[test]
    fn long_gap_finishes_the_one_shot() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Idle, t0);
        a.play_once(MateState::Surprised, MateState::Thinking, t0);
        let f = a.tick(t0 + Duration::from_secs(3600)).unwrap();
        assert_eq!(f.state, MateState::Thinking);
        assert!(a.next_due().unwrap() > t0 + Duration::from_secs(3600));
    }

    #[test]
    fn looping_request_during_a_one_shot_waits_for_it() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Idle, t0);
        a.set_state(MateState::Surprised, t0);
        assert_eq!(a.set_state(MateState::Listening, t0), None);
        assert_eq!(a.state(), MateState::Surprised);
        a.tick(t0 + Duration::from_millis(200));
        assert_eq!(a.state(), MateState::Listening);
    }

    #[test]
    fn jump_to_interrupts_a_one_shot() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Idle, t0);
        a.set_state(MateState::Surprised, t0);
        assert_eq!(
            a.jump_to(MateState::Listening, t0).unwrap().state,
            MateState::Listening
        );
    }

    #[test]
    fn same_state_is_a_no_op_but_a_one_shot_restarts() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Idle, t0);
        a.tick(t0 + Duration::from_millis(100));
        assert_eq!(a.set_state(MateState::Idle, t0), None);
        assert_eq!(a.frame().index, 1);
        a.set_state(MateState::Surprised, t0);
        a.tick(t0 + Duration::from_millis(100));
        let f = a.set_state(MateState::Surprised, t0 + Duration::from_millis(150));
        assert_eq!(f.unwrap().index, 0);
    }

    #[test]
    fn pause_after_the_due_time_fires_on_resume() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Idle, t0);
        a.pause(t0 + Duration::from_millis(500));
        let back = t0 + Duration::from_secs(9);
        a.resume(back);
        assert_eq!(a.next_due(), Some(back));
        assert_eq!(a.tick(back).unwrap().index, 1);
    }

    #[test]
    fn set_state_while_paused_stays_paused() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Idle, t0);
        a.pause(t0);
        a.set_state(MateState::Thinking, t0);
        assert_eq!(a.next_due(), None);
        let back = t0 + Duration::from_secs(1);
        a.resume(back);
        assert_eq!(a.next_due(), Some(back + Duration::from_millis(100)));
    }

    #[test]
    fn levels_reset_between_listening_and_talking() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(100), MateState::Listening, t0);
        for _ in 0..LEVEL_LEN {
            a.push_level(1.0);
        }
        a.set_state(MateState::Talking, t0);
        assert_eq!(a.tick(t0 + Duration::from_millis(100)).unwrap().index, 1);
    }

    #[test]
    fn level_skip_uses_the_frame_that_elapsed() {
        let t0 = Instant::now();
        let mut m = manifest(100);
        m.states.get_mut(&MateState::Talking).unwrap().ms[0] = 40;
        let mut a = Animator::new(m, MateState::Talking, t0);
        for _ in 0..LEVEL_LEN {
            a.push_level(1.0);
        }
        assert_eq!(a.tick(t0 + Duration::from_millis(130)).unwrap().index, 2);
        assert_eq!(a.next_due(), Some(t0 + Duration::from_millis(220)));
    }

    #[test]
    fn skip_keeps_gaps_past_u64_nanoseconds() {
        let gap = Duration::from_secs(u64::MAX / 2);
        assert_eq!(skip(Duration::from_secs(1), gap), gap);
    }

    #[test]
    fn listening_and_talking_stay_under_thirty_fps() {
        let t0 = Instant::now();
        let mut a = Animator::new(manifest(5), MateState::Listening, t0);
        assert_eq!(a.next_due(), Some(t0 + MIN_LEVEL_STEP));
        assert_eq!(a.tick(t0 + Duration::from_millis(5)), None);
        a.set_state(MateState::Idle, t0);
        assert_eq!(a.next_due(), Some(t0 + Duration::from_millis(5)));
    }
}
