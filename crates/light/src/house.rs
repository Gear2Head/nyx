//! The room of the hub's Oda look: the wall, what stands before it, and between the two the light
//! of the strip along the bookcase and the desk, drawn from its real colours.

use slint::{Color, Image, Rgba8Pixel, SharedPixelBuffer};

const WALL: &str = include_str!("../assets/wall.svg");
const THINGS: &str = include_str!("../assets/room.svg");
/// A colour of the dark drawings and the one it has in the light theme.
const LIGHT: [(&str, &str); 10] = [
    ("#000000", "#ffffff"),
    ("#0d0d0d", "#e9e9e9"),
    ("#181818", "#ffffff"),
    ("#1f1f1f", "#f7f7f7"),
    ("#262626", "#e2e2e2"),
    ("#2a2a2a", "#d6d6d6"),
    ("#454545", "#a8a8a8"),
    ("#ededed", "#171717"),
    ("#101010", "#ededed"),
    ("#5a5a5a", "#ffffff"),
];
/// The most pixels a unit of the room gets; more would only cost memory.
const SHARPEST: f32 = 3.0;

/// The wall and what stands before it, at `scale` pixels a unit.
pub fn draw(scale: f32, dark: bool) -> Option<(Image, Image)> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let scale = scale.min(SHARPEST);
    Some((picture(WALL, scale, dark)?, picture(THINGS, scale, dark)?))
}

/// The drawing as pixels, so that it is not worked out again at every repaint.
fn picture(svg: &str, scale: f32, dark: bool) -> Option<Image> {
    let svg = sized(&if dark { svg.to_owned() } else { lit(svg) }, scale)?;
    let image = Image::load_from_svg_data(svg.as_bytes()).ok()?;
    image
        .to_rgba8_premultiplied()
        .map(Image::from_rgba8_premultiplied)
}

/// The drawing in the light theme's colours, each replaced once.
fn lit(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(at) = rest.find('#') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let color = rest.get(..7).unwrap_or(rest);
        let new = LIGHT.iter().find(|(dark, _)| *dark == color);
        out.push_str(new.map_or(color, |(_, light)| light));
        rest = &rest[color.len()..];
    }
    out + rest
}

/// The drawing with its width and height in the root element times `scale`.
fn sized(svg: &str, scale: f32) -> Option<String> {
    let mut out = svg.to_owned();
    for name in [" width=\"", " height=\""] {
        let from = out.find(name)? + name.len();
        let to = from + out[from..].find('"')?;
        let units: f32 = out[from..to].parse().ok()?;
        out.replace_range(from..to, &(units * scale).round().max(1.0).to_string());
    }
    Some(out)
}

/// The strip's way through the room: up the bookcase, over it and along the desk.
const WAY: [(f32, f32); 5] = [
    (1338.0, 806.0),
    (1338.0, 132.0),
    (1094.0, 132.0),
    (1094.0, 514.0),
    (404.0, 514.0),
];
/// Between two of its lights.
const GAP: f32 = 11.5;
/// So many lights shine as one.
const GROUP: usize = 6;
/// Where the lit part of the wall begins, and how many units each of its pixels spans.
const CORNER: (f32, f32) = (100.0, -170.0);
const CELL: f32 = 10.0;
const WIDE: usize = 155;
const HIGH: usize = 118;
/// The small picture is made this much larger, because it is shown without smoothing.
const LARGER: usize = 4;

/// What each part of the strip gives each part of the wall. That never changes, so it is worked
/// out once.
pub struct Wash {
    /// The share of the strip where the group begins and the cells it lights.
    pools: Vec<(f32, Vec<(u32, f32)>)>,
}

impl Default for Wash {
    fn default() -> Self {
        let mut lights = Vec::new();
        for leg in WAY.windows(2) {
            let ((x, y), (to_x, to_y)) = (leg[0], leg[1]);
            let long = (to_x - x).hypot(to_y - y);
            let count = (long / GAP) as usize;
            lights.extend((0..count).map(|i| {
                let part = i as f32 * GAP / long;
                (x + (to_x - x) * part, y + (to_y - y) * part)
            }));
        }
        let groups = (GROUP / 2..lights.len()).step_by(GROUP);
        let pools = groups.map(|at| {
            let (x, y) = lights[(at + GROUP / 2).min(lights.len() - 1)];
            let mut shine = vec![(x, y, 300.0, 1.0)];
            // The desk's strip also shines down behind it, onto the wall and the floor.
            if y == 514.0 && x > 420.0 && x < 1070.0 {
                shine.extend([(x, 665.0, 200.0, 0.7), (x, 850.0, 190.0, 0.2)]);
            }
            (at as f32 / lights.len() as f32, cells(&shine))
        });
        Self {
            pools: pools.collect(),
        }
    }
}

fn cells(shine: &[(f32, f32, f32, f32)]) -> Vec<(u32, f32)> {
    let mut out = Vec::new();
    for at in 0..WIDE * HIGH {
        let x = CORNER.0 + ((at % WIDE) as f32 + 0.5) * CELL;
        let y = CORNER.1 + ((at / WIDE) as f32 + 0.5) * CELL;
        let light: f32 = shine
            .iter()
            .map(|&(from_x, from_y, reach, part)| {
                let far = ((x - from_x).hypot(y - from_y) / reach).min(1.0).powi(2);
                part * (1.0 - far).powi(2) / (1.0 + 14.0 * far)
            })
            .sum();
        if light > 0.001 {
            out.push((at as u32, light));
        }
    }
    out
}

impl Wash {
    /// The strip's light on the wall for the colours along it, the newest first.
    pub fn paint(&self, trail: &[Color], dark: bool) -> Image {
        let (power, cap) = if dark { (0.42, 0.45) } else { (0.5, 0.62) };
        let mut sum = vec![[0.0_f32; 3]; WIDE * HIGH];
        for (share, cells) in &self.pools {
            let Some(color) = trail.get((share * trail.len() as f32) as usize) else {
                continue;
            };
            let part =
                [color.red(), color.green(), color.blue()].map(|c| f32::from(c) / 255.0 * power);
            for &(at, light) in cells {
                for (sum, part) in sum[at as usize].iter_mut().zip(part) {
                    *sum += part * light;
                }
            }
        }
        // Premultiplied, so that a dark cell does not grey its neighbours when enlarged.
        let small: Vec<[f32; 4]> = sum
            .iter()
            .map(|&[r, g, b]| {
                let most = r.max(g).max(b);
                if most < 0.002 {
                    return [0.0; 4];
                }
                let alpha = cap * (1.0 - (-most / cap).exp());
                [r / most, g / most, b / most, 1.0].map(|part| part * alpha * 255.0)
            })
            .collect();
        enlarged(&small)
    }
}

fn enlarged(small: &[[f32; 4]]) -> Image {
    let mut large =
        SharedPixelBuffer::<Rgba8Pixel>::new((WIDE * LARGER) as u32, (HIGH * LARGER) as u32);
    // Where a pixel of the large picture lies between two cells of the small one.
    let spot = |at: usize, most: usize| {
        let at = ((at as f32 + 0.5) / LARGER as f32 - 0.5).clamp(0.0, (most - 1) as f32);
        let first = at as usize;
        (first, (first + 1).min(most - 1), at.fract())
    };
    let across: Vec<_> = (0..WIDE * LARGER).map(|x| spot(x, WIDE)).collect();
    for (y, line) in large
        .make_mut_slice()
        .as_chunks_mut::<{ WIDE * LARGER }>()
        .0
        .iter_mut()
        .enumerate()
    {
        let (top, bottom, down) = spot(y, HIGH);
        let (top, bottom) = (&small[top * WIDE..], &small[bottom * WIDE..]);
        for (pixel, &(left, right, over)) in line.iter_mut().zip(&across) {
            let mut out = [0_u8; 4];
            for (i, out) in out.iter_mut().enumerate() {
                let above = top[left][i] + (top[right][i] - top[left][i]) * over;
                let below = bottom[left][i] + (bottom[right][i] - bottom[left][i]) * over;
                *out = (above + (below - above) * down).round() as u8;
            }
            *pixel = Rgba8Pixel::new(out[0], out[1], out[2], out[3]);
        }
    }
    Image::from_rgba8_premultiplied(large)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(image: &Image) -> SharedPixelBuffer<Rgba8Pixel> {
        image.to_rgba8_premultiplied().unwrap()
    }

    #[test]
    fn the_light_theme_swaps_each_colour_once() {
        assert_eq!(lit("a #000000 #ededed #123456 #fff"), {
            "a #ffffff #171717 #123456 #fff"
        });
        for svg in [WALL, THINGS] {
            assert_eq!(lit(svg).len(), svg.len());
            assert_ne!(lit(svg), svg);
        }
    }

    #[test]
    fn the_room_is_drawn_at_its_size() {
        for dark in [true, false] {
            let (wall, things) = draw(0.5, dark).unwrap();
            assert_eq!((wall.size().width, wall.size().height), (910, 525));
            assert_eq!((things.size().width, things.size().height), (535, 347));
            assert!(pixels(&things).as_slice().iter().any(|p| p.a > 0));
        }
        assert!(draw(0.0, true).is_none());
        assert!(draw(f32::NAN, true).is_none());
    }

    #[test]
    fn the_wall_has_the_colour_of_the_strip_beside_it() {
        let wash = Wash::default();
        let red = Color::from_rgb_u8(255, 0, 0);
        let blue = Color::from_rgb_u8(0, 0, 255);
        let trail: Vec<Color> = (0..48).map(|i| if i < 24 { red } else { blue }).collect();
        let picture = pixels(&wash.paint(&trail, true));
        let at = |x: f32, y: f32| {
            let part = LARGER as f32 / CELL;
            let (x, y) = ((x - CORNER.0) * part, (y - CORNER.1) * part);
            picture.as_slice()[y as usize * picture.width() as usize + x as usize]
        };
        // Beside the bookcase the newest colour, over the far end of the desk the oldest.
        let (near, far) = (at(1330.0, 700.0), at(450.0, 500.0));
        assert!(near.r > 60 && near.b == 0, "{near:?}");
        assert!(far.b > 60 && far.r == 0, "{far:?}");
        let dark = pixels(&wash.paint(&[], true));
        assert!(dark.as_slice().iter().all(|p| p.a == 0));
    }
}
