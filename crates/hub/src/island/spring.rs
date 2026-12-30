//! The island's shape and what moves it: springs when it grows, stepped at a fixed 240 Hz so the
//! motion is the same at any frame rate, and a timed curve without a bounce when it shrinks. The
//! curve is ported from a work under the MIT license, see `LICENSES/island-MIT.txt`.

use std::time::Duration;

const STEP: f32 = 1.0 / 240.0;
/// A frame later than this is a stall, not motion to catch up on.
const MAX_FRAME: Duration = Duration::from_millis(100);
/// Closer than this, in DIP, and slower than [`REST_SPEED`] DIP per second, the spring is at
/// rest: the last jump is below a pixel, and the long tail costs no frames.
const REST: f32 = 0.5;
const REST_SPEED: f32 = 12.0;
/// How long the island takes to close.
const CLOSE: f32 = 0.34;
/// The speed it had when it began to close is gone after this long.
const CARRY_ON: f32 = 0.12;
/// Stiffness and damping of the opening: a response of 0.4 s at a damping of 0.75, about 3 % of
/// overshoot. The one place to tune how soft the island feels.
const OPEN: (f32, f32) = (247.0, 23.6);

/// The island's outline in DIP: a box hanging from the top edge, its bottom corner radius, and
/// the concave shoulders that join it to the edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub width: f32,
    pub height: f32,
    pub shoulder: f32,
    pub radius: f32,
}

pub const NOTCH: Shape = Shape {
    width: 120.0,
    height: 6.0,
    shoulder: 3.0,
    radius: 3.0,
};

/// The notch while a track is there: the album dot and the level bars.
pub const MUSIC: Shape = Shape {
    width: 100.0,
    height: 8.0,
    shoulder: 3.0,
    radius: 4.0,
};

/// The notches lean out like this while the pointer rests before the panel opens.
pub const NOTCH_LEAN: Shape = Shape {
    width: 132.0,
    height: 9.0,
    shoulder: 4.0,
    radius: 4.0,
};

pub const MUSIC_LEAN: Shape = Shape {
    width: 112.0,
    height: 10.0,
    shoulder: 4.0,
    radius: 5.0,
};

pub const COMPACT: Shape = Shape {
    width: 400.0,
    height: 42.0,
    shoulder: 9.0,
    radius: 21.0,
};

pub const PEEK: Shape = Shape {
    width: 340.0,
    height: 34.0,
    shoulder: 8.0,
    radius: 17.0,
};

/// Nyx's voice pill: the mascot small, what it hears or says, and the level while it listens.
pub const VOICE: Shape = Shape {
    width: 280.0,
    height: 34.0,
    shoulder: 8.0,
    radius: 17.0,
};

/// The volume or the brightness: an icon, the level as a bar and in figures.
pub const HUD: Shape = Shape {
    width: 220.0,
    height: 34.0,
    shoulder: 8.0,
    radius: 17.0,
};

/// A notification: its program and title over its text, and a button when it has a code.
pub const NOTICE: Shape = Shape {
    width: 420.0,
    height: 48.0,
    shoulder: 9.0,
    radius: 20.0,
};

/// A countdown, a copy or a download on the closed island.
pub const ACTIVITY: Shape = Shape {
    width: 240.0,
    height: 26.0,
    shoulder: 7.0,
    radius: 13.0,
};

/// The greeting: the mascot wakes beside its hello.
pub const GREETING: Shape = Shape {
    width: 320.0,
    height: 92.0,
    shoulder: 12.0,
    radius: 26.0,
};

pub const PANEL: Shape = Shape {
    width: 840.0,
    height: 136.0,
    shoulder: 12.0,
    radius: 24.0,
};

/// Kübra's approval sheet.
pub const SHEET: Shape = Shape {
    width: 420.0,
    height: 112.0,
    shoulder: 12.0,
    radius: 24.0,
};

/// The sheet with room for all that one of the user's own tools is sent.
pub const SHEET_TALL: Shape = Shape {
    height: 204.0,
    ..SHEET
};

/// The panel with the system details open under it.
pub const PANEL_TALL: Shape = Shape {
    height: 204.0,
    ..PANEL
};

impl Shape {
    /// Keeps the curves inside the box: shoulder ≤ h/2, radius ≤ min(h − shoulder, w/2).
    pub fn clamped(self) -> Self {
        let width = self.width.max(0.0);
        let height = self.height.max(0.0);
        let shoulder = self.shoulder.clamp(0.0, height / 2.0);
        let radius = self.radius.clamp(0.0, (height - shoulder).min(width / 2.0));
        Self {
            width,
            height,
            shoulder,
            radius,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub value: f32,
    velocity: f32,
    target: f32,
    stiffness: f32,
    damping: f32,
}

impl Spring {
    fn at(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
            stiffness: 0.0,
            damping: 0.0,
        }
    }

    fn aim(&mut self, target: f32, stiffness: f32, damping: f32) {
        self.target = target;
        self.stiffness = stiffness;
        self.damping = damping;
    }

    fn step(&mut self) {
        let force = -self.stiffness * (self.value - self.target) - self.damping * self.velocity;
        self.velocity += force * STEP;
        self.value += self.velocity * STEP;
    }

    fn settle(&mut self) -> bool {
        let still = (self.value - self.target).abs() < REST && self.velocity.abs() < REST_SPEED;
        if still {
            *self = Self::at(self.target);
        }
        still
    }
}

/// The way of a closing island: where it was, and for how many seconds it has been going.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Curve {
    from: [f32; 4],
    /// How fast each value moved then, a second.
    speed: [f32; 4],
    time: f32,
}

impl Curve {
    /// Where the value `i` is on its way to `to`, `gone` of the curve done: the curve, and what is
    /// left of the speed it began with. It never runs past `to`.
    fn at(&self, i: usize, to: f32, gone: f32) -> f32 {
        let from = self.from[i];
        let rest = (1.0 - self.time / CARRY_ON).max(0.0);
        let value = from + (to - from) * gone + self.speed[i] * self.time * rest * rest;
        if to < from {
            value.max(to)
        } else {
            value.min(to)
        }
    }
}

/// The closing curve, `cubic-bezier(0.45, 0, 0.2, 1)`: how far it is after the share `x` of its
/// time.
fn close_curve(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let at = |t: f32, a: f32, b: f32| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..16 {
        let t = (low + high) / 2.0;
        if at(t, 0.45, 0.2) < x {
            low = t;
        } else {
            high = t;
        }
    }
    at((low + high) / 2.0, 0.0, 1.0)
}

/// Opening, width and height spring; the corners follow critically damped at the same stiffness,
/// so they never overshoot into a shape that cannot be drawn. Closing, all follow one curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    springs: [Spring; 4],
    /// Runs instead of the springs while the island closes.
    curve: Option<Curve>,
    /// Time not yet stepped, below one step.
    carry: f32,
}

impl Motion {
    pub fn at(shape: Shape) -> Self {
        Self {
            springs: [shape.width, shape.height, shape.shoulder, shape.radius].map(Spring::at),
            curve: None,
            carry: 0.0,
        }
    }

    /// Opening springs with [`OPEN`]; closing takes [`CLOSE`] along [`close_curve`], and what was
    /// still growing turns without a jerk. Asked again for where it is closing to, it goes on as
    /// it was.
    pub fn aim(&mut self, shape: Shape, open: bool) {
        if open {
            self.aim_with(shape, OPEN.0, OPEN.1);
            return;
        }
        if self.curve.is_some() && self.target() == shape {
            return;
        }
        let to = [shape.width, shape.height, shape.shoulder, shape.radius];
        for (spring, to) in self.springs.iter_mut().zip(to) {
            spring.target = to;
        }
        self.carry = 0.0;
        self.curve = Some(Curve {
            from: self.springs.map(|s| s.value),
            speed: self.springs.map(|s| s.velocity),
            time: 0.0,
        });
    }

    /// The small lean before the panel opens: k=600, c=44, quick and without a bounce.
    pub fn lean(&mut self, shape: Shape) {
        self.aim_with(shape, 600.0, 44.0);
    }

    fn aim_with(&mut self, shape: Shape, k: f32, c: f32) {
        // The springs take the curve's speed over, so a reopened island turns without a jerk.
        self.curve = None;
        let critical = 2.0 * f32::sqrt(k);
        let [w, h, s, r] = &mut self.springs;
        w.aim(shape.width, k, c);
        h.aim(shape.height, k, c);
        s.aim(shape.shoulder, k, critical);
        r.aim(shape.radius, k, critical);
    }

    /// Where the springs are going.
    pub fn target(&self) -> Shape {
        let [w, h, s, r] = self.springs.map(|s| s.target);
        Shape {
            width: w,
            height: h,
            shoulder: s,
            radius: r,
        }
    }

    /// Jumps to where it was going, for reduced motion.
    pub fn snap(&mut self) {
        self.curve = None;
        for spring in &mut self.springs {
            *spring = Spring::at(spring.target);
        }
    }

    /// Moves on by `elapsed`; returns whether it is still moving.
    pub fn advance(&mut self, elapsed: Duration) -> bool {
        if self.curve.is_some() {
            return self.close(elapsed.min(MAX_FRAME).as_secs_f32());
        }
        advance(&mut self.springs, &mut self.carry, elapsed)
    }

    fn close(&mut self, elapsed: f32) -> bool {
        let Some(mut curve) = self.curve else {
            return false;
        };
        curve.time += elapsed;
        self.curve = Some(curve);
        let share = curve.time / CLOSE;
        let from = curve.from;
        if share >= 1.0
            || self
                .springs
                .iter()
                .zip(from)
                .all(|(s, from)| s.target == from)
        {
            self.snap();
            return false;
        }
        let gone = close_curve(share);
        for (i, spring) in self.springs.iter_mut().enumerate() {
            let value = curve.at(i, spring.target, gone);
            if elapsed > 0.0 {
                spring.velocity = (value - spring.value) / elapsed;
            }
            spring.value = value;
        }
        true
    }

    pub fn shape(&self) -> Shape {
        let [w, h, s, r] = self.springs.map(|s| s.value);
        Shape {
            width: w,
            height: h,
            shoulder: s,
            radius: r,
        }
        .clamped()
    }
}

/// Where Nyx's crescent is: its left edge from the island's middle, its top edge and its size in
/// DIP, and how much of it shows in percent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub shown: f32,
}

/// Small and unseen at the top edge, where it comes from and goes to.
pub const AWAY: Place = Place {
    x: -8.0,
    y: -4.0,
    size: 16.0,
    shown: 0.0,
};
pub const IN_VOICE: Place = Place {
    x: -128.0,
    y: 5.0,
    size: 24.0,
    shown: 100.0,
};
pub const IN_GREETING: Place = Place {
    x: -122.0,
    y: 17.0,
    size: 58.0,
    shown: 100.0,
};
pub const IN_PANEL: Place = Place {
    x: -32.0,
    y: 18.0,
    size: 64.0,
    shown: 100.0,
};

/// The one crescent all views share: it travels between their places with the box's own spring, so
/// it never goes out and comes back where another view shows it too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moon {
    springs: [Spring; 4],
    carry: f32,
}

impl Moon {
    pub fn at(place: Place) -> Self {
        Self {
            springs: [place.x, place.y, place.size, place.shown].map(Spring::at),
            carry: 0.0,
        }
    }

    /// Going away it follows without a bounce, as the box closes over it.
    pub fn aim(&mut self, place: Place) {
        let (k, c) = OPEN;
        let critical = 2.0 * f32::sqrt(k);
        let c = if place.shown > 0.0 { c } else { critical };
        let [x, y, size, shown] = &mut self.springs;
        x.aim(place.x, k, c);
        y.aim(place.y, k, c);
        size.aim(place.size, k, c);
        shown.aim(place.shown, k, critical);
    }

    /// Moves on by `elapsed`; returns whether it is still moving.
    pub fn advance(&mut self, elapsed: Duration) -> bool {
        advance(&mut self.springs, &mut self.carry, elapsed)
    }

    pub fn place(&self) -> Place {
        let [x, y, size, shown] = self.springs.map(|s| s.value);
        Place {
            x,
            y,
            size: size.max(1.0),
            shown: shown.clamp(0.0, 100.0),
        }
    }
}

/// Steps `springs` by `elapsed` and what `carry` left over; returns whether one still moves.
fn advance(springs: &mut [Spring; 4], carry: &mut f32, elapsed: Duration) -> bool {
    *carry += elapsed.min(MAX_FRAME).as_secs_f32();
    while *carry >= STEP {
        *carry -= STEP;
        springs.iter_mut().for_each(Spring::step);
    }
    let mut moving = false;
    for spring in springs {
        moving |= !spring.settle();
    }
    if !moving {
        *carry = 0.0;
    }
    moving
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(motion: &mut Motion, limit: Duration) -> (Duration, f32) {
        let frame = Duration::from_micros(16_667);
        let (mut time, mut peak) = (Duration::ZERO, 0.0f32);
        while motion.advance(frame) {
            time += frame;
            peak = peak.max(motion.shape().width);
            assert!(time < limit, "settles within {limit:?}");
        }
        (time, peak)
    }

    #[test]
    fn opening_overshoots_a_little_and_settles() {
        let mut motion = Motion::at(NOTCH);
        motion.aim(PANEL, true);
        let (time, peak) = run(&mut motion, Duration::from_secs(2));
        let overshoot = (peak - PANEL.width) / (PANEL.width - NOTCH.width);
        assert!((0.005..0.04).contains(&overshoot), "overshoot {overshoot}");
        assert!(time > Duration::from_millis(300), "took {time:?}");
        assert_eq!(motion.shape(), PANEL);
    }

    #[test]
    fn closing_never_goes_below_the_notch() {
        let mut motion = Motion::at(PANEL);
        motion.aim(NOTCH, false);
        let frame = Duration::from_millis(8);
        let mut time = Duration::ZERO;
        while motion.advance(frame) {
            time += frame;
            let shape = motion.shape();
            assert!(shape.width >= NOTCH.width - 0.01 && shape.height >= NOTCH.height - 0.01);
        }
        assert!(time < Duration::from_millis(900), "took {time:?}");
        assert_eq!(motion.shape(), NOTCH);
    }

    #[test]
    fn closing_takes_340_ms_along_its_curve_without_a_bounce() {
        for (x, y) in [
            (0.0, 0.0),
            (0.25, 0.1877),
            (0.5, 0.7623),
            (0.75, 0.9586),
            (1.0, 1.0),
        ] {
            let got = close_curve(x);
            assert!((got - y).abs() < 1e-3, "{x}: {got}");
        }
        let frame = Duration::from_millis(5);
        let mut motion = Motion::at(PANEL);
        motion.aim(NOTCH, false);
        let (mut time, mut last) = (frame, PANEL.width);
        while motion.advance(frame) {
            time += frame;
            // Asked again on its way, it does not begin anew.
            motion.aim(NOTCH, false);
            let width = motion.shape().width;
            assert!(
                width <= last && width >= NOTCH.width,
                "{width} after {last}"
            );
            last = width;
        }
        let late = time.abs_diff(Duration::from_millis(340));
        assert!(late <= frame, "took {time:?}");
        assert_eq!(motion.shape(), NOTCH);
        motion.aim(NOTCH, false);
        assert!(!motion.advance(frame), "nowhere to go costs no frames");
    }

    #[test]
    fn a_reopened_island_goes_on_with_its_speed() {
        let frame = Duration::from_millis(5);
        let mut motion = Motion::at(PANEL);
        motion.aim(NOTCH, false);
        let mut before = 0.0;
        for _ in 0..25 {
            let last = motion.shape().width;
            motion.advance(frame);
            before = motion.shape().width - last;
        }
        assert!(before < -10.0, "closing fast: {before}");
        let last = motion.shape().width;
        motion.aim(PANEL, true);
        motion.advance(frame);
        let after = motion.shape().width - last;
        assert!(after < before / 2.0, "{before} DIP a frame, then {after}");
        while motion.advance(frame) {}
        assert_eq!(motion.shape(), PANEL);
    }

    #[test]
    fn an_island_closed_while_it_grows_turns_without_a_jerk() {
        let frame = Duration::from_millis(5);
        let mut motion = Motion::at(NOTCH);
        motion.aim(PANEL, true);
        let mut before = 0.0;
        for _ in 0..12 {
            let last = motion.shape().width;
            motion.advance(frame);
            before = motion.shape().width - last;
        }
        assert!(before > 15.0, "growing fast: {before}");
        motion.aim(NOTCH, false);
        let (mut last, mut speed) = (motion.shape().width, before);
        let mut time = Duration::ZERO;
        while motion.advance(frame) {
            time += frame;
            let width = motion.shape().width;
            let now = width - last;
            assert!((now - speed).abs() < before * 0.45, "{speed} then {now}");
            assert!((NOTCH.width..PANEL.width).contains(&width), "{width}");
            (last, speed) = (width, now);
        }
        assert!(time <= Duration::from_millis(340), "took {time:?}");
        assert_eq!(motion.shape(), NOTCH);
    }

    #[test]
    fn the_crescent_travels_and_goes_away_without_a_jump() {
        let frame = Duration::from_millis(8);
        let mut moon = Moon::at(AWAY);
        assert!(!moon.advance(frame), "at rest it asks for no frames");
        moon.aim(IN_VOICE);
        while moon.advance(frame) {}
        assert_eq!(moon.place(), IN_VOICE);
        // From the pill into the panel it stays in sight all the way, in small steps.
        moon.aim(IN_PANEL);
        let mut last = moon.place();
        while moon.advance(frame) {
            let now = moon.place();
            assert_eq!(now.shown, 100.0);
            assert!((now.x - last.x).abs() < 12.0 && (now.size - last.size).abs() < 5.0);
            last = now;
        }
        assert_eq!(moon.place(), IN_PANEL);
        // Sent away in the middle of it, it only gets smaller and fainter.
        moon.aim(AWAY);
        let (mut time, mut last) = (Duration::ZERO, moon.place());
        while moon.advance(frame) {
            time += frame;
            let now = moon.place();
            assert!(now.size <= last.size && now.shown <= last.shown);
            assert!(now.size >= AWAY.size - 0.01, "{now:?}");
            last = now;
        }
        assert_eq!(moon.place(), AWAY);
        assert!(time < Duration::from_millis(900), "took {time:?}");
    }

    #[test]
    fn the_same_motion_at_any_frame_rate() {
        let mut slow = Motion::at(NOTCH);
        let mut fast = slow;
        slow.aim(PANEL, true);
        fast.aim(PANEL, true);
        for _ in 0..10 {
            slow.advance(Duration::from_millis(30));
            for _ in 0..5 {
                fast.advance(Duration::from_millis(6));
            }
        }
        assert!((slow.shape().width - fast.shape().width).abs() < 0.5);
        slow.aim(NOTCH, false);
        fast.aim(NOTCH, false);
        for _ in 0..6 {
            slow.advance(Duration::from_millis(30));
            for _ in 0..5 {
                fast.advance(Duration::from_millis(6));
            }
        }
        assert!((slow.shape().width - fast.shape().width).abs() < 0.5);
    }

    #[test]
    fn a_stall_does_not_jump_to_the_end() {
        let mut motion = Motion::at(NOTCH);
        motion.aim(PANEL, true);
        assert!(
            motion.advance(Duration::from_secs(5)),
            "only 100 ms were stepped"
        );
    }

    #[test]
    fn snapping_lands_on_the_target() {
        let mut motion = Motion::at(NOTCH);
        motion.aim(PANEL, true);
        motion.snap();
        assert!(!motion.advance(Duration::ZERO));
        assert_eq!(motion.shape(), PANEL);
    }

    #[test]
    fn the_lean_settles_without_a_bounce_and_targets_follow_the_aim() {
        let mut motion = Motion::at(NOTCH);
        motion.lean(NOTCH_LEAN);
        assert_eq!(motion.target(), NOTCH_LEAN);
        let (time, peak) = run(&mut motion, Duration::from_secs(1));
        assert!(peak <= NOTCH_LEAN.width + 0.5, "peak {peak}");
        assert!(time < Duration::from_millis(400), "took {time:?}");
        assert_eq!(motion.shape(), NOTCH_LEAN);
        motion.aim(PANEL, true);
        assert_eq!(motion.target(), PANEL);
    }

    #[test]
    fn curves_stay_inside_the_box() {
        let flat = Shape {
            width: 30.0,
            height: 10.0,
            shoulder: 12.0,
            radius: 20.0,
        }
        .clamped();
        assert_eq!(flat.shoulder, 5.0);
        assert_eq!(flat.radius, 5.0);
        let narrow = Shape {
            width: 8.0,
            height: 100.0,
            shoulder: 3.0,
            radius: 20.0,
        }
        .clamped();
        assert_eq!(narrow.radius, 4.0);
        let negative = Shape {
            width: -1.0,
            height: -1.0,
            shoulder: -1.0,
            radius: -1.0,
        }
        .clamped();
        assert_eq!(
            negative,
            Shape {
                width: 0.0,
                height: 0.0,
                shoulder: 0.0,
                radius: 0.0
            }
        );
        for shape in [
            NOTCH, MUSIC, NOTCH_LEAN, MUSIC_LEAN, COMPACT, PEEK, HUD, NOTICE, PANEL, PANEL_TALL,
        ] {
            assert_eq!(shape.clamped(), shape);
        }
    }
}
