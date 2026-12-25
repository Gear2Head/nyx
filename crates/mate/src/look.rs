use slint::{Rgba8Pixel, SharedPixelBuffer};

use crate::sheet::{Strip, Tier, lifts, strip};
use crate::state::{Manifest, ManifestError, MateState};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    Night,
    Rose,
    Forest,
    Ember,
    Spirit,
}

impl Look {
    pub const ALL: [Look; 5] = [
        Look::Night,
        Look::Rose,
        Look::Forest,
        Look::Ember,
        Look::Spirit,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Look::Night => "Gece",
            Look::Rose => "Gül",
            Look::Forest => "Orman",
            Look::Ember => "Kor",
            Look::Spirit => "Pamuk",
        }
    }

    pub fn level(self) -> u32 {
        match self {
            Look::Night => 1,
            Look::Rose => 2,
            Look::Spirit => 3,
            Look::Forest => 4,
            Look::Ember => 6,
        }
    }

    pub fn open(index: usize, level: u32) -> Look {
        Look::ALL
            .get(index)
            .copied()
            .filter(|l| l.level() <= level)
            .unwrap_or_default()
    }

    fn palette(self) -> Option<[[u8; 3]; 4]> {
        match self {
            Look::Night | Look::Spirit => None,
            Look::Rose => Some([
                [0x6a, 0x2c, 0x4a],
                [0xd0, 0x6a, 0x94],
                [0x97, 0x43, 0x6a],
                [0x52, 0x24, 0x3a],
            ]),
            Look::Forest => Some([
                [0x23, 0x4a, 0x38],
                [0x55, 0x9a, 0x72],
                [0x34, 0x6b, 0x50],
                [0x1c, 0x38, 0x2c],
            ]),
            Look::Ember => Some([
                [0x6b, 0x2a, 0x22],
                [0xd8, 0x6b, 0x3c],
                [0x9c, 0x40, 0x2c],
                [0x4e, 0x20, 0x1b],
            ]),
        }
    }
}

const BLUES: [[u8; 3]; 4] = [
    [0x2a, 0x35, 0x58],
    [0x5c, 0x6e, 0xa8],
    [0x3b, 0x4b, 0x7a],
    [0x22, 0x2a, 0x40],
];
const SKIN: Rgba8Pixel = Rgba8Pixel::new(0xf8, 0xd9, 0xc4, 0xff);
struct Eyes {
    left: [u32; 2],
    top: u32,
    size: u32,
    step: u32,
}

fn eyes(tier: Tier) -> Eyes {
    let (left, top, size, step) = match tier {
        Tier::S32 => ([10, 19], 14, 3, 1),
        Tier::S64 => ([24, 35], 25, 5, 1),
        Tier::S128 => ([49, 70], 51, 9, 2),
    };
    Eyes {
        left,
        top,
        size,
        step,
    }
}

pub fn dress(
    look: Look,
    tier: Tier,
    manifest: &Manifest,
    state: MateState,
    gaze: i32,
) -> Result<Strip, ManifestError> {
    let gaze = gaze.clamp(-1, 1);
    if look == Look::Spirit {
        return Ok(spirit(tier, manifest, state, gaze));
    }
    let mut made = strip(tier, manifest, state)?;
    if state == MateState::Idle && gaze != 0 {
        turn_eyes(&mut made.pixels, tier, gaze);
    }
    if let Some(palette) = look.palette() {
        for p in made.pixels.make_mut_slice() {
            if let Some(i) = BLUES.iter().position(|&c| c == [p.r, p.g, p.b]) {
                [p.r, p.g, p.b] = palette[i];
            }
        }
    }
    Ok(made)
}

fn turn_eyes(pixels: &mut SharedPixelBuffer<Rgba8Pixel>, tier: Tier, gaze: i32) {
    let (width, frame_w, eyes) = (pixels.width(), tier.size(), eyes(tier));
    let px = pixels.make_mut_slice();
    for frame in 0..width / frame_w {
        for eye in eyes.left {
            let x0 = frame * frame_w + eye;
            let at = |x: u32, y: u32| (y * width + x) as usize;
            let iris = px[at(x0 + eyes.size / 2, eyes.top + eyes.size - 1)];
            if [iris.r, iris.g, iris.b] != BLUES[1] {
                continue;
            }
            for y in eyes.top..eyes.top + eyes.size {
                let row: Vec<Rgba8Pixel> = (0..eyes.size).map(|x| px[at(x0 + x, y)]).collect();
                for x in 0..eyes.size {
                    px[at(x0 + x, y)] = SKIN;
                }
                for (x, &p) in row.iter().enumerate() {
                    let to = (x0 + x as u32).wrapping_add_signed(gaze * eyes.step as i32);
                    px[at(to, y)] = p;
                }
            }
        }
    }
}

const LINE: Rgba8Pixel = Rgba8Pixel::new(0x14, 0x18, 0x21, 0xff);
const FUR: Rgba8Pixel = Rgba8Pixel::new(0xe9, 0xe4, 0xfa, 0xff);
const SHADE: Rgba8Pixel = Rgba8Pixel::new(0xbf, 0xb4, 0xe4, 0xff);
const BLUSH: Rgba8Pixel = Rgba8Pixel::new(0xee, 0x9c, 0x9c, 0xff);
const GOLD: Rgba8Pixel = Rgba8Pixel::new(0xe6, 0xc1, 0x6c, 0xff);
const BAND: Rgba8Pixel = Rgba8Pixel::new(0x3b, 0x4b, 0x7a, 0xff);

struct Canvas([Option<Rgba8Pixel>; 32 * 32]);

impl Canvas {
    fn set(&mut self, x: i32, y: i32, c: Rgba8Pixel) {
        if (0..32).contains(&x) && (0..32).contains(&y) {
            self.0[(y * 32 + x) as usize] = Some(c);
        }
    }

    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: Rgba8Pixel) {
        for j in y..y + h {
            for i in x..x + w {
                self.set(i, j, c);
            }
        }
    }

    fn oval(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, c: Rgba8Pixel) {
        for y in 0..32 {
            for x in 0..32 {
                let dx = (x as f32 + 0.5 - cx) / rx;
                let dy = (y as f32 + 0.5 - cy) / ry;
                if dx * dx + dy * dy <= 1.0 {
                    self.set(x, y, c);
                }
            }
        }
    }
}

fn pose(state: MateState, frame: u32, gaze: i32) -> Canvas {
    let mut c = Canvas([None; 32 * 32]);
    let odd = (frame % 2) as i32;
    let lift = match state {
        MateState::Playful => [0, 4, 2][frame as usize % 3],
        MateState::Walking => odd,
        MateState::Surprised => 2 - odd * 2,
        MateState::Listening | MateState::Thinking => i32::from(frame == 1),
        _ => 0,
    };
    let squat = if state == MateState::Sleeping { 3 } else { 0 };
    let top = 6 - lift + squat;
    let (cy, ry) = (
        (top + 30 - lift) as f32 / 2.0,
        (30 - lift - top) as f32 / 2.0,
    );
    for (x, lean) in [(9, -1), (21, 1)] {
        c.fill(x, top - 1, 3, 4, LINE);
        c.set(x + 1 + lean, top - 2, LINE);
        c.set(x + 1, top, SHADE);
    }
    c.oval(16.0, cy, 11.0, ry, LINE);
    c.oval(16.0, cy, 10.0, ry - 1.0, SHADE);
    c.oval(15.5, cy - 1.0, 9.0, ry - 2.0, FUR);
    let stride = if state == MateState::Walking {
        [2, 0, -2, 0][frame as usize % 4]
    } else {
        0
    };
    c.fill(10 - stride, 30 - lift, 4, 2, LINE);
    c.fill(18 + stride, 30 - lift, 4, 2, LINE);
    let eye = top + 10;
    let closed = match state {
        MateState::Sleeping | MateState::Listening => true,
        MateState::Idle => frame == 2,
        _ => false,
    };
    for x in [11, 19] {
        if state == MateState::Playful {
            c.set(x, eye + 1, LINE);
            c.set(x + 1, eye, LINE);
            c.set(x + 2, eye + 1, LINE);
        } else if closed {
            c.fill(x, eye + 1, 3, 1, LINE);
        } else if state == MateState::Surprised {
            c.fill(x, eye - 1, 3, 4, LINE);
            c.set(x + 1, eye, FUR);
        } else {
            let dx = match state {
                MateState::Idle => gaze,
                MateState::Walking => 1,
                _ => 0,
            };
            let dy = if state == MateState::Thinking { -1 } else { 0 };
            c.fill(x + dx, eye + dy, 2, 3, LINE);
            c.set(x + dx, eye + dy, FUR);
        }
    }
    c.fill(9, eye + 4, 2, 1, BLUSH);
    c.fill(21, eye + 4, 2, 1, BLUSH);
    let open = match state {
        MateState::Talking => [2, 1, 0][frame as usize % 3],
        MateState::Surprised | MateState::Playful => 2,
        _ => 0,
    };
    c.fill(15, eye + 4, 2, 1 + open, LINE);
    if state == MateState::Listening {
        c.fill(8, top - 1, 16, 1, BAND);
        for x in [4, 25] {
            c.fill(x, eye - 3, 3, 6, LINE);
            c.fill(x + 1, eye - 2, 1, 4, GOLD);
        }
        c.fill(5, top + 1, 2, eye - top - 4, BAND);
        c.fill(25, top + 1, 2, eye - top - 4, BAND);
        c.fill(6, top, 3, 1, BAND);
        c.fill(23, top, 3, 1, BAND);
    }
    c
}

fn spirit(tier: Tier, manifest: &Manifest, state: MateState, gaze: i32) -> Strip {
    let frames = manifest.clip(state).frames();
    let (size, k) = (tier.size(), tier.size() / 32);
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(frames * size, size);
    let width = pixels.width();
    let out = pixels.make_mut_slice();
    for frame in 0..frames {
        let canvas = pose(state, frame, gaze);
        for y in 0..size {
            for x in 0..size {
                if let Some(c) = canvas.0[(y / k * 32 + x / k) as usize] {
                    out[(y * width + frame * size + x) as usize] = c;
                }
            }
        }
    }
    let dy = lifts(&pixels, size, frames);
    Strip { pixels, dy }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(look: Look, tier: Tier, state: MateState, gaze: i32) -> Vec<Rgba8Pixel> {
        let m = Manifest::bundled(tier).unwrap();
        dress(look, tier, &m, state, gaze)
            .unwrap()
            .pixels
            .as_slice()
            .to_vec()
    }

    #[test]
    fn every_look_draws_every_clip() {
        for tier in Tier::ALL {
            let m = Manifest::bundled(tier).unwrap();
            for look in Look::ALL {
                for state in MateState::ALL {
                    let s = dress(look, tier, &m, state, 0).unwrap();
                    assert_eq!(s.dy.len(), m.clip(state).frames() as usize);
                    assert!(s.pixels.width() >= m.clip(state).frames() * tier.size());
                    assert!(s.pixels.as_slice().iter().any(|p| p.a == 255));
                }
            }
        }
    }

    #[test]
    fn colours_change_and_the_shape_does_not() {
        let night = pixels(Look::Night, Tier::S64, MateState::Idle, 0);
        for look in [Look::Rose, Look::Forest, Look::Ember] {
            let other = pixels(look, Tier::S64, MateState::Idle, 0);
            assert_ne!(night, other);
            assert!(night.iter().zip(&other).all(|(a, b)| a.a == b.a));
        }
    }

    #[test]
    fn eyes_follow_on_every_tier_and_look() {
        for tier in Tier::ALL {
            for look in Look::ALL {
                let ahead = pixels(look, tier, MateState::Idle, 0);
                let left = pixels(look, tier, MateState::Idle, -1);
                let right = pixels(look, tier, MateState::Idle, 1);
                assert!(
                    ahead != left && ahead != right && left != right,
                    "{tier:?} {look:?}"
                );
            }
        }
        assert_eq!(
            pixels(Look::Night, Tier::S32, MateState::Sleeping, 1),
            pixels(Look::Night, Tier::S32, MateState::Sleeping, 0)
        );
    }

    #[test]
    fn locked_looks_fall_back_to_the_first() {
        assert_eq!(Look::open(1, 1), Look::Night);
        assert_eq!(Look::open(1, 2), Look::Rose);
        assert_eq!(Look::open(99, 99), Look::Night);
    }
}
