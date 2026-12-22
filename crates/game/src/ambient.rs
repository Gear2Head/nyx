//! Chooses the light colour that stands for a whole picture. It only picks a target; the reactor
//! moves the light there.

use std::sync::LazyLock;

use crate::vision::Image;

/// Colour circle in steps of 5 degrees.
const BINS: usize = 72;
const STEP: f32 = 360.0 / BINS as f32;
/// Hues up to this far from the chosen one belong to the same colour.
const REACH: f32 = 50.0;
/// Another hue must be this much stronger before the light leaves the current one.
const SWITCH: f32 = 1.3;
/// Share of colour in the light below which a picture is neutral, and from which it is not.
const NEUTRAL: (f32, f32) = (0.05, 0.3);
/// Saturation from which a colour is made stronger, and from which fully. Paler ones stay pale.
const COLOURFUL: (f32, f32) = (0.35, 0.6);
/// The same for the desktop, where videos and photos mix their colour with much white and grey,
/// and the viewer still calls the picture by its colour.
const NEUTRAL_DESKTOP: (f32, f32) = (0.04, 0.15);
const COLOURFUL_DESKTOP: (f32, f32) = (0.3, 0.55);
/// Keeps a nearly black picture from looking colourful through noise.
const DARK_VALUE: f32 = 0.02;
/// Channels up to this level are black bars or compression noise.
const BLACK: u8 = 12;
/// The light is full from this mean level on.
const FULL_AT: f32 = 0.6;
/// Warm white of about 3000 K, which the desktop rests in while the screen is dark and grey. Pale enough
/// that a strip dimmed far raises all its channels instead of showing red alone.
const WARM: [f32; 3] = [1.0, 0.7, 0.5];
/// Level of the light below which the desktop gives the warm rest, and from which none of it.
const DIM: (f32, f32) = (0.15, 0.3);
/// Share of colour and mean level from which a dark picture rests in its own colour, and from
/// which fully. Below the first are greys, below the second black with noise.
const REST_COLOUR: (f32, f32) = (0.2, 0.45);
const REST_VALUE: (f32, f32) = (0.05, 0.15);
/// Stronger colours rest paler, so that a strip dimmed far raises all its channels.
const REST_SATURATION: f32 = 0.7;
/// The brightest share of a picture, which may be hands, a weapon or a lamp in a dark room.
const LIT_PART: f32 = 0.25;

static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let v = i as f32 / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
});

fn encode(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// Hue in degrees and saturation, for channels of any common scale.
fn hue_and_saturation([r, g, b]: [f32; 3]) -> (f32, f32) {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let chroma = max - min;
    if chroma <= 0.0 {
        return (0.0, 0.0);
    }
    let sector = if max == r {
        ((g - b) / chroma).rem_euclid(6.0)
    } else if max == g {
        (b - r) / chroma + 2.0
    } else {
        (r - g) / chroma + 4.0
    };
    (sector * 60.0, chroma / max)
}

/// Signed way from one hue to another, -180 to 180 degrees.
fn turn(from: f32, to: f32) -> f32 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}

fn ramp((from, to): (f32, f32), value: f32) -> f32 {
    ((value - from) / (to - from)).clamp(0.0, 1.0)
}

/// Between the strongest channel and luminance, so saturated pictures are not taken for dark.
fn glow(linear: [f32; 3]) -> f32 {
    let max = linear[0].max(linear[1]).max(linear[2]);
    0.5 * (max + 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2])
}

fn level_bin(glow: f32) -> usize {
    (encode(glow) * 255.0) as usize
}

/// Weight and light of the pixels at each level.
struct Levels([(f32, f32); 256]);

impl Levels {
    /// Mean light of the picture, how much its brightest part counts (1 unless the rest is dark)
    /// and the level where that part begins.
    fn weigh(&self) -> (f32, f32, usize) {
        let add = |a: (f32, f32), b: &(f32, f32)| (a.0 + b.0, a.1 + b.1);
        let (weights, light) = self.0.iter().fold((0.0, 0.0), add);
        if light <= 0.0 {
            return (0.0, 1.0, 255);
        }
        let dim = weights * (1.0 - LIT_PART);
        let (mut left, mut rest, mut edge) = (dim, 0.0, 255);
        for (i, &(weight, light)) in self.0.iter().enumerate() {
            if weight >= left {
                (rest, edge) = (rest + light * left / weight, i);
                break;
            }
            (left, rest) = (left - weight, rest + light);
        }
        let mean = light / weights;
        let part = (2.0 * rest / dim / mean).min(1.0);
        (mean * part, part, edge)
    }
}

#[derive(Clone, Copy, Default)]
struct Bin {
    votes: f32,
    linear: [f32; 3],
}

/// How much of the picture has about this hue, and the hue moved to the middle of that part.
fn gather(bins: &[Bin; BINS], hue: f32) -> (f32, f32, [f32; 3]) {
    let (mut votes, mut shift, mut linear) = (0.0, 0.0, [0.0; 3]);
    for (i, bin) in bins.iter().enumerate() {
        let way = turn(hue, i as f32 * STEP);
        if bin.votes == 0.0 || way.abs() >= REACH {
            continue;
        }
        let near = (way / REACH * std::f32::consts::FRAC_PI_2).cos().powi(2);
        votes += near * bin.votes;
        shift += near * bin.votes * way;
        (0..3).for_each(|c| linear[c] += near * bin.linear[c]);
    }
    if votes <= 0.0 {
        return (0.0, hue, linear);
    }
    let hue = (hue + shift / votes).rem_euclid(360.0);
    (votes, hue, linear.map(|l| l / votes))
}

/// Rows or columns at one end that are entirely black, at most 3 of 10.
fn bar(size: u32, is_black: impl Fn(u32) -> bool) -> u32 {
    (0..size * 3 / 10).take_while(|&i| is_black(i)).count() as u32
}

/// Remembers the chosen hue, so two that are equally strong do not take turns.
#[derive(Debug, Default)]
pub struct AmbientPicker {
    hue: Option<f32>,
    /// Dark pictures give a dim warm light instead of a dark one, and colour counts sooner.
    rest: bool,
}

impl AmbientPicker {
    /// For the desktop, where a dark screen is someone reading or watching, not a dark game
    /// scene. Near black grey reaches a strip as its strongest channel alone, mostly blue.
    pub(crate) fn desktop() -> Self {
        Self {
            rest: true,
            ..Self::default()
        }
    }

    /// The strongest hue wins instead of the grey mean of all. Brightness follows the picture
    /// separately, so a dark scene dims the light and does not turn it brown. Strips turn values
    /// into light evenly while screens darken low ones, so the level is squared.
    pub fn pick(&mut self, img: &Image) -> [u8; 3] {
        let (w, h) = (img.width, img.height);
        let dark = |x, y| img.pixel(x, y).iter().all(|&c| c <= BLACK);
        let top = bar(h, |y| (0..w).all(|x| dark(x, y)));
        let bottom = h - bar(h, |y| (0..w).all(|x| dark(x, h - 1 - y)));
        let left = bar(w, |x| (top..bottom).all(|y| dark(x, y)));
        let right = w - bar(w, |x| (top..bottom).all(|y| dark(w - 1 - x, y)));

        let weight = |x: u32, y: u32| {
            let u = (x - left) as f32 / (right - left) as f32;
            let v = (y - top) as f32 / (bottom - top) as f32;
            // Games keep their static display at the bottom and the crosshair in the middle.
            let hud = v > 0.86 || (u - 0.5).abs() < 0.03 && (v - 0.5).abs() < 0.05;
            if hud { 0.25 } else { 1.0 }
        };
        let linear_at = |x, y| img.pixel(x, y).map(|c| LINEAR[usize::from(c)]);
        let mut levels = Levels([(0.0, 0.0); 256]);
        for y in top..bottom {
            for x in left..right {
                let (glow, weight) = (glow(linear_at(x, y)), weight(x, y));
                let bin = &mut levels.0[level_bin(glow)];
                *bin = (bin.0 + weight, bin.1 + weight * glow);
            }
        }
        let (light, lit_part, lit_from) = levels.weigh();

        let mut bins = [Bin::default(); BINS];
        let (mut weights, mut value) = (0.0, 0.0);
        for y in top..bottom {
            for x in left..right {
                let linear = linear_at(x, y);
                let lit = level_bin(glow(linear)) >= lit_from;
                let weight = weight(x, y) * if lit { lit_part } else { 1.0 };
                weights += weight;
                let p = img.pixel(x, y);
                let p = p.map(|c| f32::from(c) / 255.0);
                let max = p[0].max(p[1]).max(p[2]);
                value += weight * max;
                let (hue, saturation) = hue_and_saturation(p);
                if max * 255.0 <= f32::from(BLACK) || saturation == 0.0 {
                    continue;
                }
                let votes = weight * max * saturation;
                // Shared between two steps, so a slow change of hue moves the result evenly.
                let place = hue / STEP;
                let part = place.fract();
                for (i, share) in [(place as usize, 1.0 - part), (place as usize + 1, part)] {
                    let bin = &mut bins[i % BINS];
                    bin.votes += votes * share;
                    (0..3).for_each(|c| bin.linear[c] += votes * share * linear[c]);
                }
            }
        }
        if weights == 0.0 {
            return [0; 3];
        }

        let settle = |hue| gather(&bins, gather(&bins, gather(&bins, hue).1).1);
        let strongest = (0..BINS)
            .map(|i| i as f32 * STEP)
            .max_by(|a, b| gather(&bins, *a).0.total_cmp(&gather(&bins, *b).0))
            .map(settle)
            .unwrap_or_default();
        let (votes, hue, linear) = match self.hue.map(settle) {
            Some(current) if current.0 * SWITCH >= strongest.0 => current,
            _ => strongest,
        };
        let colour = votes / (value + DARK_VALUE * weights);
        let gate = ramp(if self.rest { NEUTRAL_DESKTOP } else { NEUTRAL }, colour);
        self.hue = (gate > 0.0).then_some(hue);

        let (hue, saturation) = hue_and_saturation(linear.map(encode));
        // Light strips show strong colours paler than a screen.
        let lift = if self.rest {
            0.6 * ramp(COLOURFUL_DESKTOP, saturation) * (1.0 - saturation)
        } else {
            0.5 * ramp(COLOURFUL, saturation) * saturation * (1.0 - saturation)
        };
        let saturation = gate * (saturation + lift);
        let level = (encode(light) / FULL_AT).min(1.0).powi(2);
        // Continuous in the level, so a picture near the edge does not make the light flicker.
        let rest = if self.rest {
            1.0 - ramp(DIM, level)
        } else {
            0.0
        };
        let coloured = ramp(REST_COLOUR, colour) * ramp(REST_VALUE, value / weights);
        let channel = |n: f32, warm: f32| {
            let k = (n + hue / 60.0).rem_euclid(6.0);
            let off = k.min(4.0 - k).clamp(0.0, 1.0);
            let own = level * (1.0 - saturation * off);
            let dim = 1.0 - saturation.min(REST_SATURATION) * off;
            let at_rest = (warm + coloured * (dim - warm)) * DIM.0;
            (255.0 * (own + rest * (at_rest - own))).round() as u8
        };
        [
            channel(5.0, WARM[0]),
            channel(3.0, WARM[1]),
            channel(1.0, WARM[2]),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WALL: [u8; 3] = [178, 110, 62];
    const SKY: [u8; 3] = [120, 165, 215];

    /// A picture of the watcher's size with a little noise, as video and games have.
    fn scene(f: impl Fn(u32, u32) -> [u8; 3]) -> Image {
        let mut seed = 1u32;
        let rgba = (0..160 * 90)
            .flat_map(|i| {
                let [r, g, b] = f(i % 160, i / 160).map(|c| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    c.saturating_add_signed((seed >> 16) as i8 % 4)
                });
                [r, g, b, 255]
            })
            .collect();
        Image {
            width: 160,
            height: 90,
            rgba,
        }
    }

    fn pick(img: &Image) -> [u8; 3] {
        AmbientPicker::default().pick(img)
    }

    fn look(color: [u8; 3]) -> (f32, f32, u8) {
        let (hue, saturation) = hue_and_saturation(color.map(f32::from));
        (hue, saturation, color[0].max(color[1]).max(color[2]))
    }

    fn assert_neutral(color: [u8; 3]) {
        let (max, min) = (color.iter().max().unwrap(), color.iter().min().unwrap());
        assert!(max - min <= max / 20, "{color:?}");
    }

    /// What the light becomes for a picture on disk, through the picker and the reactor. Run with
    /// `LANTERN_FRAME=<dir>/<name>_<width>x<height>.rgba cargo test -p lantern-game frame_on_disk
    /// -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a picture on disk"]
    fn frame_on_disk() {
        let path = std::env::var("LANTERN_FRAME").expect("LANTERN_FRAME");
        let size = path
            .rsplit('_')
            .next()
            .and_then(|s| s.split('.').next())
            .unwrap();
        let (w, h) = size.split_once('x').unwrap();
        let img = Image {
            width: w.parse().unwrap(),
            height: h.parse().unwrap(),
            rgba: std::fs::read(&path).unwrap(),
        };
        let picked = AmbientPicker::desktop().pick(&img);
        println!(
            "picked {picked:?} {:?} shown {:?}",
            look(picked),
            shown(picked)
        );
    }

    /// The colour the reactor settles on for a screen colour, as the strip is sent it.
    fn shown(color: [u8; 3]) -> Option<[u8; 3]> {
        use crate::{GameEvent, Reactor, ReactorConfig};
        use std::time::{Duration, Instant};
        let mut config = ReactorConfig::default();
        config.ambient.enabled = true;
        let mut reactor = Reactor::new(config);
        let start = Instant::now();
        reactor.event(&GameEvent::Ambient(color), start);
        let ticks = (1..200).map(|i| start + Duration::from_millis(50 * i));
        ticks
            .map(|now| reactor.tick([255, 180, 90], now))
            .last()
            .flatten()
    }

    /// Sunflowers under a blue sky, a grey wall and a person in white, as in a video.
    fn sunflowers(x: u32, y: u32) -> [u8; 3] {
        match (x, y) {
            (_, 0..8) | (_, 82..) => [0; 3],
            (0..30, _) => [150, 150, 152],
            (30..55, 20..) => [225, 222, 215],
            (30..55, _) => [205, 160, 130],
            (_, 8..30) => [80, 170, 235],
            _ if (x + y) % 9 < 3 => [120, 80, 30],
            _ => [245, 190, 25],
        }
    }

    /// Black with the faint blue noise of a dark video, a dark desktop and pure black.
    fn dark_frames() -> [Image; 3] {
        [
            scene(|x, y| {
                if (x * 7 + y * 3) % 11 == 0 {
                    [6, 9, 22]
                } else {
                    [3, 4, 9]
                }
            }),
            scene(|x, _| if x < 40 { [32, 33, 38] } else { [24, 25, 29] }),
            scene(|_, _| [0; 3]),
        ]
    }

    fn desk(img: &Image) -> [u8; 3] {
        AmbientPicker::desktop().pick(img)
    }

    #[test]
    fn sunflowers_light_yellow_and_plain_scenes_their_own_colour() {
        let (hue, saturation, level) = look(desk(&scene(sunflowers)));
        assert!((35.0..60.0).contains(&hue), "{hue}");
        assert!(saturation > 0.8 && level > 200, "{saturation} {level}");
        for (color, want) in [
            ([200, 30, 30], 0.0),
            ([40, 170, 50], 125.0),
            ([30, 60, 210], 230.0),
        ] {
            let (hue, saturation, _) = look(desk(&scene(|_, _| color)));
            assert!(
                turn(hue, want).abs() < 10.0 && saturation > 0.8,
                "{color:?} {hue}"
            );
        }
        let skin = |x: u32, _| {
            if x < 120 {
                [224, 172, 140]
            } else {
                [70, 60, 55]
            }
        };
        let (hue, saturation, _) = look(desk(&scene(skin)));
        assert!(
            (15.0..35.0).contains(&hue) && saturation > 0.4,
            "{hue} {saturation}"
        );
    }

    #[test]
    fn a_dark_screen_rests_in_dim_warm_light_and_a_dark_game_in_none() {
        let rest = WARM.map(|w| (255.0 * w * DIM.0).round() as u8);
        for img in dark_frames() {
            assert_eq!(desk(&img), rest);
            assert!(pick(&img).iter().all(|&c| c <= 12), "{:?}", pick(&img));
        }
        let ui = scene(|x, _| if x < 50 { [40; 3] } else { [205; 3] });
        assert_neutral(desk(&ui));
        // From black to a lit grey, the light changes without a jump.
        let mut before = desk(&scene(|_, _| [0; 3]));
        for level in 1..=120 {
            let now = desk(&scene(|_, _| [level; 3]));
            assert!(
                (0..3).all(|i| now[i].abs_diff(before[i]) <= 6),
                "{before:?} {now:?}"
            );
            before = now;
        }
    }

    #[test]
    fn a_dark_picture_of_a_clear_colour_rests_in_that_colour() {
        for (color, want) in [([24, 34, 62], 224.0), ([55, 15, 15], 0.0)] {
            let light = desk(&scene(|_, _| color));
            let (hue, _, level) = look(light);
            assert!(turn(hue, want).abs() < 12.0, "{color:?} {light:?}");
            assert!((30..=45).contains(&level), "dim: {light:?}");
            // A strip dimmed far must still show more than one channel.
            assert!(light.iter().all(|&c| c >= 9), "{light:?}");
        }
        // From black to the dark colour, and on to a lit one, the light changes without a jump.
        for full in [[24, 34, 62], [55, 15, 15]] {
            let mut before = desk(&scene(|_, _| [0; 3]));
            for step in 1..=200u32 {
                let color = full.map(|c: u32| (c * step / 60).min(255) as u8);
                let now = desk(&scene(|_, _| color));
                assert!(
                    (0..3).all(|i| now[i].abs_diff(before[i]) <= 8),
                    "{color:?} {before:?} {now:?}"
                );
                before = now;
            }
        }
    }

    #[test]
    fn a_warm_wall_with_sky_is_bright_orange() {
        let (hue, saturation, level) = look(pick(&scene(|x, _| if x < 110 { WALL } else { SKY })));
        assert!((15.0..35.0).contains(&hue), "{hue}");
        assert!(saturation > 0.7 && level > 180, "{saturation} {level}");
        let (hue, ..) = look(pick(&scene(|x, _| if x < 30 { WALL } else { SKY })));
        assert!((200.0..225.0).contains(&hue), "{hue}");
    }

    #[test]
    fn small_lit_parts_do_not_light_a_dark_room_but_a_fire_does() {
        let room = |fire: u32| {
            move |x: u32, _| {
                if x < fire {
                    [255, 150, 40]
                } else {
                    [16, 14, 14]
                }
            }
        };
        let levels = [0, 10, 30, 60, 90].map(|fire| look(pick(&scene(room(fire)))).2);
        assert!(levels[2] < 12, "{levels:?}");
        assert!(levels.is_sorted() && levels[4] > 100, "{levels:?}");
        let (hue, saturation, _) = look(pick(&scene(room(60))));
        assert!(
            (20.0..40.0).contains(&hue) && saturation > 0.6,
            "{hue} {saturation}"
        );
    }

    /// Two scenes of a shooter: hands, a weapon and a display in front of a black wall and of
    /// a pale sky.
    #[test]
    fn a_black_wall_behind_hands_is_black_and_a_pale_sky_stays_pale() {
        let hands = |back: [u8; 3]| {
            move |x: u32, y: u32| match (x, y) {
                (20..60, 62..) => [120, 60, 45],
                (76..150, 64..) => [52, 50, 54],
                (34..70, 3..6) => [40, 120, 95],
                _ => back,
            }
        };
        let dark = pick(&scene(hands([4, 3, 2])));
        assert!(dark.iter().all(|&c| c <= 4), "{dark:?}");
        let sky = pick(&scene(|x, y| {
            let sky = if y < 25 {
                [222, 220, 214]
            } else {
                [172, 192, 236]
            };
            hands(sky)(x, y)
        }));
        let (hue, saturation, level) = look(sky);
        assert!(level > 220 && saturation < 0.25, "{sky:?}");
        assert!((200.0..240.0).contains(&hue), "{hue}");
    }

    #[test]
    fn neutral_pictures_stay_neutral() {
        let snow = pick(&scene(
            |_, y| if y < 40 { [226, 231, 238] } else { [240; 3] },
        ));
        assert_neutral(snow);
        assert!(snow[0] > 240, "{snow:?}");
        for level in [0, 4, 9, 60, 128, 250] {
            assert_neutral(pick(&scene(|_, _| [level; 3])));
        }
        let black = pick(&scene(|_, _| [0; 3]));
        assert_eq!(black, [0; 3]);
        // Half the level on the screen is far less than half the light.
        let [dim, half] = [20, 64].map(|level| pick(&scene(|_, _| [level; 3]))[0]);
        assert!(dim <= 6 && (38..=55).contains(&half), "{dim} {half}");
        assert_eq!(pick(&Image::default()), [0; 3]);
    }

    #[test]
    fn letterbox_bars_do_not_dim_or_grey_a_night_scene() {
        let night = |_, _| [24, 34, 62];
        let boxed = scene(|x, y| {
            if (12..78).contains(&y) {
                night(x, y)
            } else {
                [0; 3]
            }
        });
        let (full, boxed) = (pick(&scene(night)), pick(&boxed));
        assert!(
            (0..3).all(|i| full[i].abs_diff(boxed[i]) <= 3),
            "{full:?} {boxed:?}"
        );
        let (hue, saturation, level) = look(boxed);
        assert!(
            (215.0..235.0).contains(&hue) && saturation > 0.6,
            "{hue} {saturation}"
        );
        assert!((20..50).contains(&level), "{level}");
    }

    #[test]
    fn a_red_edge_colours_a_grey_scene_but_not_a_green_one() {
        let hurt = |middle: [u8; 3]| {
            move |x: u32, y: u32| {
                let edge = !(10..150).contains(&x) || !(6..84).contains(&y);
                if edge { [170, 25, 25] } else { middle }
            }
        };
        let (hue, saturation, _) = look(pick(&scene(hurt([90; 3]))));
        assert!(!(15.0..345.0).contains(&hue) && saturation > 0.5);
        let (hue, ..) = look(pick(&scene(hurt([70, 140, 60]))));
        assert!((90.0..135.0).contains(&hue), "{hue}");
    }

    #[test]
    fn equal_hues_do_not_take_turns_and_a_cut_is_followed_at_once() {
        let mut picker = AmbientPicker::default();
        let mut share = |wall: u32| {
            look(picker.pick(&scene(|x, _| if x < wall { WALL } else { SKY }))).0 > 180.0
        };
        assert!(!share(100));
        // The sky weighs a little less than the wall, so the middle is near 75.
        assert!((0..10).all(|i| !share(70 + i % 2 * 10)));
        assert!(share(20));
        assert!((0..10).all(|i| share(70 + i % 2 * 10)));
    }

    #[test]
    fn a_slow_pan_changes_the_colour_in_small_steps() {
        let mut picker = AmbientPicker::default();
        let mut frame = |pan: u32| {
            picker.pick(&scene(|x, y| {
                let x = x + pan;
                let c = [150 + x % 40, 90 + (x / 3 + y) % 30, 50 + y / 4];
                c.map(|c| c as u8)
            }))
        };
        let mut before = frame(0);
        for pan in 1..60 {
            let now = frame(pan);
            assert!(
                (0..3).all(|i| now[i].abs_diff(before[i]) <= 6),
                "{before:?} {now:?}"
            );
            before = now;
        }
    }

    #[test]
    fn intensity_scales_the_colour_and_low_health_covers_it() {
        use crate::{GameEvent, Reactor, ReactorConfig};
        use std::time::{Duration, Instant};
        let blue = [0, 40, 255];
        let settle = |intensity: f32, health: Option<f32>| {
            let mut config = ReactorConfig::default();
            config.ambient.enabled = true;
            config.ambient.intensity = intensity;
            let mut reactor = Reactor::new(config);
            let start = Instant::now();
            reactor.event(&GameEvent::Ambient(blue), start);
            reactor.event(&GameEvent::Health(health), start);
            let ticks = (1..200).map(|i| start + Duration::from_millis(50 * i));
            ticks.map(|now| reactor.tick([255, 180, 90], now)).last()
        };
        assert_eq!(settle(1.0, None), Some(Some(blue)));
        let half = settle(0.5, None).flatten().unwrap();
        // Halfway in perceived lightness: 255 * 0.5^2.2.
        assert!((50..60).contains(&half[0]), "{half:?}");
        let hurt = settle(1.0, Some(0.05)).flatten().unwrap();
        assert!(hurt[0] > 2 * hurt[2], "{hurt:?}");
    }

    /// OKLab lightness, chroma and hue in degrees, where equal steps look equal.
    fn oklch(c: [u8; 3]) -> (f32, f32, f32) {
        let [r, g, b] = c.map(|v| LINEAR[usize::from(v)]);
        let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_99 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        let lightness = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
        let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
        let b = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
        (lightness, a.hypot(b), b.atan2(a).to_degrees())
    }

    #[test]
    fn the_light_keeps_the_hue_and_strength_of_the_colour_it_stands_for() {
        let face = |x: u32, y: u32| {
            let (dx, dy) = (x as f32 - 80.0, y as f32 - 42.0);
            if (dx / 38.0).powi(2) + (dy / 42.0).powi(2) < 1.0 {
                [224, 172, 140]
            } else {
                [70, 60, 55]
            }
        };
        let neon = |x: u32, y: u32| {
            if (x + 2 * y).is_multiple_of(5) || x.is_multiple_of(9) {
                [180, 40, 255]
            } else {
                [25, 10, 35]
            }
        };
        let red_in_dark = |x: u32, y: u32| {
            if (40..120).contains(&x) && (20..70).contains(&y) {
                [230, 20, 20]
            } else {
                [10, 10, 12]
            }
        };
        type Frame = fn(u32, u32) -> [u8; 3];
        let cases: [(Frame, [u8; 3]); 9] = [
            (sunflowers, [245, 190, 25]),
            (
                |_, y| {
                    if y < 45 {
                        [80, 170, 235]
                    } else {
                        [60, 150, 40]
                    }
                },
                [80, 170, 235],
            ),
            (face, [224, 172, 140]),
            (neon, [180, 40, 255]),
            (red_in_dark, [230, 20, 20]),
            (|_, _| [150, 170, 240], [150, 170, 240]),
            (|_, _| [60, 80, 160], [60, 80, 160]),
            (|_, _| [60, 170, 160], [60, 170, 160]),
            (|_, _| [240, 140, 60], [240, 140, 60]),
        ];
        for (frame, want) in cases {
            let (wl, wc, wh) = oklch(want);
            let img = scene(frame);
            for (mode, light) in [("desk", desk(&img)), ("game", pick(&img))] {
                let (l, c, h) = oklch(light);
                assert!(turn(wh, h).abs() < 10.0, "{mode} {want:?}: {light:?}");
                assert!(
                    c / l > 0.8 * wc / wl,
                    "{mode} {want:?} washed out: {light:?}"
                );
            }
        }
    }
}
