#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ledge {
    pub left: f32,
    pub right: f32,
    pub y: f32,
}

impl Ledge {
    fn holds(&self, x: f32) -> bool {
        x >= self.left && x <= self.right
    }
}

pub fn ledges(work: Area, windows: &[Area], head: f32, least: f32) -> Vec<Ledge> {
    let mut all = vec![Ledge {
        left: work.left,
        right: work.right,
        y: work.bottom,
    }];
    for (i, w) in windows.iter().enumerate() {
        let y = w.top;
        if y < work.top + head || y > work.bottom - least / 2.0 {
            continue;
        }
        let mut parts = vec![(w.left.max(work.left), w.right.min(work.right))];
        for above in windows[..i].iter().filter(|a| a.top <= y && y < a.bottom) {
            parts = parts
                .into_iter()
                .flat_map(|(a, b)| [(a, b.min(above.left)), (a.max(above.right), b)])
                .filter(|(a, b)| b > a)
                .collect();
        }
        all.extend(
            parts
                .into_iter()
                .filter(|(a, b)| b - a >= least)
                .map(|(left, right)| Ledge { left, right, y }),
        );
    }
    all
}

const GRAVITY: f32 = 2600.0;
const WALK: f32 = 55.0;
const FASTEST: f32 = 4000.0;
const BOUNCE: f32 = 0.35;
const SOFT: f32 = 260.0;
const SNAP: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
}

impl Body {
    pub fn at(x: f32, y: f32) -> Body {
        Body {
            x,
            y,
            vx: 0.0,
            vy: 0.0,
        }
    }

    fn footing(&self, ledges: &[Ledge]) -> Option<Ledge> {
        ledges
            .iter()
            .copied()
            .find(|l| l.holds(self.x) && (l.y - self.y).abs() <= SNAP)
    }

    pub fn resting(&self, ledges: &[Ledge]) -> bool {
        self.vx == 0.0 && self.vy == 0.0 && self.footing(ledges).is_some()
    }

    pub fn step(&mut self, seconds: f32, scale: f32, bounds: Area, ledges: &[Ledge]) {
        if self.resting(ledges) {
            return;
        }
        let dt = seconds.clamp(0.0, 0.05);
        self.vy = (self.vy + GRAVITY * scale * dt).min(FASTEST * scale);
        let (before, mut after) = (self.y, self.y + self.vy * dt);
        self.x += self.vx * dt;
        if self.x < bounds.left || self.x > bounds.right {
            self.x = self.x.clamp(bounds.left, bounds.right);
            self.vx = -self.vx * BOUNCE;
        }
        if after < bounds.top {
            after = bounds.top;
            self.vy = 0.0;
        }
        let landed = (self.vy > 0.0)
            .then(|| {
                ledges
                    .iter()
                    .filter(|l| l.holds(self.x) && l.y >= before - SNAP && l.y <= after)
                    .map(|l| l.y)
                    .min_by(f32::total_cmp)
            })
            .flatten();
        match landed.or((after >= bounds.bottom).then_some(bounds.bottom)) {
            Some(y) => {
                self.y = y;
                if self.vy > SOFT * scale {
                    self.vy = -self.vy * BOUNCE;
                    self.vx *= BOUNCE;
                } else {
                    self.vx = 0.0;
                    self.vy = 0.0;
                }
            }
            None => self.y = after,
        }
    }

    pub fn walk(&mut self, way: i32, seconds: f32, scale: f32, ledges: &[Ledge]) -> bool {
        let Some(ledge) = self.footing(ledges) else {
            return true;
        };
        let next = self.x + way as f32 * WALK * scale * seconds.clamp(0.0, 0.05);
        if ledge.holds(next) {
            self.x = next;
            true
        } else {
            false
        }
    }
}

const RECENT_MS: u64 = 120;

#[derive(Default)]
pub struct Trail(Vec<(u64, f32, f32)>);

impl Trail {
    pub fn push(&mut self, now: u64, x: f32, y: f32) {
        self.0.retain(|&(t, ..)| now.saturating_sub(t) <= RECENT_MS);
        self.0.push((now, x, y));
    }

    pub fn velocity(&self, now: u64, scale: f32) -> (f32, f32) {
        let mut recent = self
            .0
            .iter()
            .filter(|&&(t, ..)| now.saturating_sub(t) <= RECENT_MS);
        let (Some(&(t0, x0, y0)), Some(&(t1, x1, y1))) = (recent.next(), recent.next_back()) else {
            return (0.0, 0.0);
        };
        let seconds = t1.saturating_sub(t0).max(16) as f32 / 1000.0;
        let cap = |v: f32| v.clamp(-FASTEST * scale, FASTEST * scale);
        (cap((x1 - x0) / seconds), cap((y1 - y0) / seconds))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Area = Area {
        left: 0.0,
        top: 0.0,
        right: 1000.0,
        bottom: 800.0,
    };

    fn area(left: f32, top: f32, right: f32, bottom: f32) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    fn fall(body: &mut Body, ledges: &[Ledge]) {
        for _ in 0..600 {
            body.step(0.016, 1.0, WORK, ledges);
        }
    }

    #[test]
    fn a_window_in_front_hides_part_of_an_edge() {
        let windows = [
            area(300.0, 100.0, 500.0, 600.0),
            area(100.0, 300.0, 900.0, 700.0),
            area(0.0, 0.0, 1000.0, 800.0),
        ];
        let found = ledges(WORK, &windows, 100.0, 80.0);
        let spans: Vec<_> = found.iter().map(|l| (l.left, l.right, l.y)).collect();
        assert_eq!(
            spans,
            [
                (0.0, 1000.0, 800.0),
                (300.0, 500.0, 100.0),
                (100.0, 300.0, 300.0),
                (500.0, 900.0, 300.0),
            ]
        );
    }

    #[test]
    fn a_thrown_body_bounces_and_comes_to_rest_on_an_edge() {
        let ledges = ledges(WORK, &[area(200.0, 400.0, 700.0, 600.0)], 100.0, 80.0);
        let mut body = Body {
            vx: 300.0,
            vy: -900.0,
            ..Body::at(250.0, 390.0)
        };
        fall(&mut body, &ledges);
        assert!(body.resting(&ledges), "{body:?}");
        assert!(body.y == 400.0 || body.y == 800.0);
        let mut flung = Body {
            vx: 90_000.0,
            vy: -90_000.0,
            ..Body::at(500.0, 800.0)
        };
        fall(&mut flung, &ledges);
        assert!(
            (0.0..=1000.0).contains(&flung.x) && flung.resting(&ledges),
            "{flung:?}"
        );
    }

    #[test]
    fn walking_stops_at_the_end_of_an_edge_and_a_gone_window_drops_her() {
        let with = ledges(WORK, &[area(200.0, 400.0, 300.0, 600.0)], 100.0, 80.0);
        let mut body = Body::at(299.0, 400.0);
        assert!(!body.walk(1, 0.05, 1.0, &with));
        assert!(body.walk(-1, 0.05, 1.0, &with) && body.x < 299.0);
        let without = ledges(WORK, &[], 100.0, 80.0);
        assert!(!body.resting(&without));
        fall(&mut body, &without);
        assert_eq!(body.y, 800.0);
    }

    #[test]
    fn the_throw_takes_the_last_moments_of_the_drag() {
        let mut trail = Trail::default();
        trail.push(0, 0.0, 0.0);
        trail.push(500, 100.0, 100.0);
        trail.push(550, 150.0, 80.0);
        assert_eq!(trail.velocity(550, 1.0), (1000.0, -400.0));
        assert_eq!(trail.velocity(5000, 1.0), (0.0, 0.0));
    }
}
