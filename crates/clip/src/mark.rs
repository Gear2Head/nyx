//! What is drawn on a picture: arrows, boxes and mosaics. Each goes into the pixels themselves, so a
//! copy or a saved file holds nothing of what a mosaic took away.

use slint::{Rgba8Pixel, SharedPixelBuffer};

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

const INK: Rgba8Pixel = Rgba8Pixel {
    r: 0xE5,
    g: 0x48,
    b: 0x4D,
    a: 255,
};
/// The smallest side of a mosaic's block; smaller ones let large letters be guessed.
const MIN_BLOCK: u32 = 16;
/// Shades each colour of a block is told in. A finer average of a line of text can be matched
/// against rendered guesses of it.
const SHADES: u32 = 8;
/// The most marks on one picture.
const MAX_MARKS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Arrow,
    Frame,
    Mosaic,
}

/// Something drawn from one point to another, in the picture's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub kind: Kind,
    pub from: (f32, f32),
    pub to: (f32, f32),
}

/// A picture with what was drawn on it, which can be taken back.
pub struct Picture {
    bare: Pixels,
    marks: Vec<Mark>,
    /// How thick the lines are, in pixels.
    pen: f32,
}

impl Picture {
    pub fn new(bare: Pixels, pen: f32) -> Self {
        Self {
            bare,
            marks: Vec::new(),
            pen: pen.max(1.0),
        }
    }

    /// Adds `mark`; `false` for one too small to be meant, or one too many.
    pub fn add(&mut self, mark: Mark) -> bool {
        let long = (mark.from.0 - mark.to.0)
            .abs()
            .max((mark.from.1 - mark.to.1).abs());
        let meant = long.is_finite() && long >= 4.0 && self.marks.len() < MAX_MARKS;
        if meant {
            self.marks.push(mark);
        }
        meant
    }

    pub fn undo(&mut self) -> bool {
        self.marks.pop().is_some()
    }

    pub fn marked(&self) -> bool {
        !self.marks.is_empty()
    }

    /// The picture as it is shown, copied and saved.
    pub fn flat(&self) -> Pixels {
        let mut pixels = self.bare.clone();
        for mark in &self.marks {
            match mark.kind {
                Kind::Arrow => arrow(&mut pixels, mark.from, mark.to, self.pen),
                Kind::Frame => frame(&mut pixels, mark.from, mark.to, self.pen),
                Kind::Mosaic => mosaic(&mut pixels, mark.from, mark.to),
            }
        }
        pixels
    }
}

/// The pixels from `from` to `to` that lie in a side of `len`, whichever comes first.
fn span(from: f32, to: f32, len: u32) -> std::ops::Range<u32> {
    let edge = |v: f32| v.clamp(0.0, len as f32);
    edge(from.min(to)).floor() as u32..edge(from.max(to)).ceil() as u32
}

/// Puts the average of each block over all of it. The average itself is rounded, so a block says no
/// more than one of a few colours.
fn mosaic(pixels: &mut Pixels, from: (f32, f32), to: (f32, f32)) {
    let width = pixels.width();
    let columns = span(from.0, to.0, width);
    let rows = span(from.1, to.1, pixels.height());
    let block = (columns.len().min(rows.len()) as u32 / 6).max(MIN_BLOCK);
    let all = pixels.make_mut_slice();
    for top in rows.clone().step_by(block as usize) {
        for left in columns.clone().step_by(block as usize) {
            let right = (left + block).min(columns.end);
            let bottom = (top + block).min(rows.end);
            let line = |y: u32| (y * width + left) as usize..(y * width + right) as usize;
            let mut sum = [0u32; 3];
            for pixel in (top..bottom).flat_map(|y| &all[line(y)]) {
                sum[0] += u32::from(pixel.r);
                sum[1] += u32::from(pixel.g);
                sum[2] += u32::from(pixel.b);
            }
            let count = (right - left) * (bottom - top);
            let step = 255 / (SHADES - 1);
            let [r, g, b] = sum.map(|s| (((s / count + step / 2) / step) * step).min(255) as u8);
            for y in top..bottom {
                all[line(y)].fill(Rgba8Pixel::new(r, g, b, 255));
            }
        }
    }
}

fn frame(pixels: &mut Pixels, from: (f32, f32), to: (f32, f32), pen: f32) {
    let corners = [from, (to.0, from.1), to, (from.0, to.1)];
    for (i, corner) in corners.iter().enumerate() {
        line(pixels, *corner, corners[(i + 1) % 4], pen);
    }
}

fn arrow(pixels: &mut Pixels, from: (f32, f32), to: (f32, f32), pen: f32) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let length = dx.hypot(dy).max(1.0);
    let head = (pen * 6.0).min(length / 2.0);
    line(pixels, from, to, pen);
    for turn in [2.6f32, -2.6] {
        let (sin, cos) = turn.sin_cos();
        let (x, y) = (dx / length, dy / length);
        let side = (x * cos - y * sin, x * sin + y * cos);
        let end = (to.0 + side.0 * head, to.1 + side.1 * head);
        line(pixels, to, end, pen);
    }
}

/// A line with round ends and soft edges.
fn line(pixels: &mut Pixels, from: (f32, f32), to: (f32, f32), pen: f32) {
    let (width, reach) = (pixels.width(), pen / 2.0 + 1.0);
    let columns = span(
        from.0.min(to.0) - reach,
        from.0.max(to.0) + reach,
        pixels.width(),
    );
    let rows = span(
        from.1.min(to.1) - reach,
        from.1.max(to.1) + reach,
        pixels.height(),
    );
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let square = (dx * dx + dy * dy).max(f32::EPSILON);
    let all = pixels.make_mut_slice();
    for y in rows {
        for x in columns.clone() {
            let (px, py) = (x as f32 + 0.5 - from.0, y as f32 + 0.5 - from.1);
            let along = ((px * dx + py * dy) / square).clamp(0.0, 1.0);
            let away = (px - dx * along).hypot(py - dy * along);
            let ink = (pen / 2.0 + 0.5 - away).clamp(0.0, 1.0);
            if ink > 0.0 {
                let pixel = &mut all[(y * width + x) as usize];
                let mix = |old: u8, new: u8| {
                    (f32::from(old) + (f32::from(new) - f32::from(old)) * ink).round() as u8
                };
                *pixel = Rgba8Pixel::new(
                    mix(pixel.r, INK.r),
                    mix(pixel.g, INK.g),
                    mix(pixel.b, INK.b),
                    255,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Black and white stripes, one pixel each, as thin text is.
    fn stripes(width: u32, height: u32) -> Pixels {
        let mut pixels = Pixels::new(width, height);
        for (i, p) in pixels.make_mut_slice().iter_mut().enumerate() {
            let shade = if (i as u32 % width).is_multiple_of(2) {
                0
            } else {
                255
            };
            *p = Rgba8Pixel::new(shade, shade, shade, 255);
        }
        pixels
    }

    fn mark(kind: Kind, from: (f32, f32), to: (f32, f32)) -> Mark {
        Mark { kind, from, to }
    }

    #[test]
    fn a_mosaic_leaves_nothing_of_what_was_under_it() {
        let mut picture = Picture::new(stripes(100, 80), 3.0);
        // From the lower right to the upper left, as a hand may draw it.
        assert!(picture.add(mark(Kind::Mosaic, (70.0, 60.0), (20.0, 10.0))));
        let flat = picture.flat();
        let at = |x: u32, y: u32| flat.as_slice()[(y * 100 + x) as usize];
        for y in 10..60 {
            for x in 20..70 {
                let block = at(20 + (x - 20) / 16 * 16, 10 + (y - 10) / 16 * 16);
                assert_eq!(at(x, y), block, "{x} {y}");
            }
        }
        assert_eq!((at(19, 10).r, at(70, 59).r), (255, 0), "beside it");
        // Two pictures that differ by a letter's worth come out the same.
        let mut other = stripes(100, 80);
        for y in 20..24 {
            other.make_mut_slice()[y * 100 + 30] = INK;
        }
        let mut other = Picture::new(other, 3.0);
        other.add(mark(Kind::Mosaic, (20.0, 10.0), (70.0, 60.0)));
        assert_eq!(other.flat().as_bytes(), flat.as_bytes());
    }

    #[test]
    fn a_mark_can_be_taken_back_and_stays_inside() {
        let bare = stripes(60, 40);
        let mut picture = Picture::new(bare.clone(), 3.0);
        for kind in [Kind::Arrow, Kind::Frame, Kind::Mosaic] {
            assert!(picture.add(mark(kind, (-50.0, 5.0), (500.0, 90.0))));
            assert_ne!(picture.flat().as_bytes(), bare.as_bytes(), "{kind:?}");
            assert!(picture.undo());
            assert_eq!(picture.flat().as_bytes(), bare.as_bytes(), "{kind:?}");
        }
        assert!(!picture.undo() && !picture.marked());
        assert!(
            !picture.add(mark(Kind::Frame, (5.0, 5.0), (6.0, 7.0))),
            "a click"
        );
        assert!(!picture.add(mark(Kind::Frame, (5.0, 5.0), (f32::NAN, f32::NAN))));
        // Wholly beside the picture there is nothing to draw on.
        assert!(picture.add(mark(Kind::Mosaic, (200.0, 5.0), (300.0, 20.0))));
        assert_eq!(picture.flat().as_bytes(), bare.as_bytes());
    }

    #[test]
    fn an_arrow_has_its_head_at_the_end() {
        let mut picture = Picture::new(Pixels::new(100, 60), 3.0);
        picture.add(mark(Kind::Arrow, (10.0, 30.0), (90.0, 30.0)));
        let flat = picture.flat();
        let inked = |x: u32| {
            (0..60)
                .filter(|y| flat.as_slice()[(y * 100 + x) as usize].r > 100)
                .count()
        };
        assert!(inked(50) <= 4, "a thin shaft");
        assert!(inked(78) > inked(50), "a head");
        assert!(inked(20) <= 4, "none at the start");
    }
}
