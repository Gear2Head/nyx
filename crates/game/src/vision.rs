//! Pure picture analysis. Nothing here touches the OS, so it is tested with synthetic pixels.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config::BarDirection;

/// Rectangle in normalised window coordinates (`0.0..=1.0`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Region {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Region {
    pub const FULL: Region = Region {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    /// True when every side is finite and the rectangle is non-empty and inside the window.
    pub fn is_valid(&self) -> bool {
        let Region { x, y, w, h } = *self;
        [x, y, w, h].iter().all(|v| v.is_finite())
            && x >= 0.0
            && y >= 0.0
            && w > 0.0
            && h > 0.0
            && x + w <= 1.001
            && y + h <= 1.001
    }

    /// This rectangle, given inside `outer`, in the coordinates `outer` is given in.
    pub fn within(&self, outer: Region) -> Region {
        Region {
            x: outer.x + self.x * outer.w,
            y: outer.y + self.y * outer.h,
            w: self.w * outer.w,
            h: self.h * outer.h,
        }
    }

    /// Whether the rectangle is small enough to hold one number and little else.
    pub fn fits_number(&self) -> bool {
        self.w <= 0.25 && self.h <= 0.15
    }

    /// Pixel bounds `(left, top, right, bottom)`, at least one pixel in each direction.
    pub(crate) fn pixels(&self, width: u32, height: u32) -> (u32, u32, u32, u32) {
        let span = |start: f32, len: f32, size: u32| {
            let a = ((start * size as f32).round() as u32).min(size.saturating_sub(1));
            let b = (((start + len) * size as f32).round() as u32).clamp(a + 1, size.max(a + 1));
            (a, b)
        };
        let (l, r) = span(self.x, self.w, width);
        let (t, b) = span(self.y, self.h, height);
        (l, t, r, b)
    }
}

/// Tightly packed RGBA picture.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2]]
    }

    pub fn crop(&self, region: Region) -> Image {
        if self.width == 0 || self.height == 0 {
            return Image::default();
        }
        let (l, t, r, b) = region.pixels(self.width, self.height);
        let row = |y: u32| (y as usize * self.width as usize + l as usize) * 4;
        let len = (r - l) as usize * 4;
        Image {
            width: r - l,
            height: b - t,
            rgba: (t..b)
                .flat_map(|y| &self.rgba[row(y)..row(y) + len])
                .copied()
                .collect(),
        }
    }

    pub(crate) fn pixels(&self) -> impl Iterator<Item = [u8; 3]> {
        self.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[r, g, b, _]| [r, g, b])
    }

    /// Protected or not yet presented content arrives as pure black.
    pub fn is_black(&self) -> bool {
        self.pixels().all(|p| p.iter().all(|&c| c <= 2))
    }
}

// shortcut: assumes SDR white at 200 nits on an HDR desktop, read DISPLAYCONFIG_SDR_WHITE_LEVEL
// if calibrated colours drift after the user moves the Windows brightness slider.
const SDR_WHITE: f32 = 200.0 / 80.0;

/// One linear scRGB channel to an 8-bit sRGB value. NaN and negatives become 0.
pub fn scrgb_to_srgb8(linear: f32) -> u8 {
    let v = (linear / SDR_WHITE).clamp(0.0, 1.0);
    let encoded = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

/// IEEE 754 half to f32. Infinities and NaN become 0, as no real pixel carries them.
pub fn half_to_f32(half: u16) -> f32 {
    let sign = if half & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from(half >> 10 & 0x1f);
    let mantissa = f32::from(half & 0x3ff);
    match exponent {
        0 => sign * mantissa * 2f32.powi(-24),
        31 => 0.0,
        e => sign * (1.0 + mantissa / 1024.0) * 2f32.powi(e - 15),
    }
}

// --- Health bar -------------------------------------------------------------------------

const COLOR_TOLERANCE: i32 = 60;
/// Share of a bar slice that must match; below half so overlaid text does not cut the bar.
const SLICE_MATCH: f32 = 0.35;

fn matches(p: [u8; 3], colors: &[[u8; 3]]) -> bool {
    colors.iter().any(|c| {
        let d: i32 = (0..3)
            .map(|i| (i32::from(p[i]) - i32::from(c[i])).pow(2))
            .sum();
        d <= COLOR_TOLERANCE * COLOR_TOLERANCE
    })
}

fn saturation(p: [u8; 3]) -> u8 {
    p.iter().max().unwrap_or(&0) - p.iter().min().unwrap_or(&0)
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// How far a screen tint, such as a red low-health glow or a fade, may move the track colour.
const TINT_TOLERANCE: f32 = 90.0;

fn is_horizontal(direction: BarDirection) -> bool {
    matches!(
        direction,
        BarDirection::LeftToRight | BarDirection::RightToLeft
    )
}

/// Pixel `j` across slice `i`, with slices counted from the bar's empty-most origin.
fn bar_pixel(img: &Image, direction: BarDirection, i: u32, j: u32) -> [u8; 3] {
    use BarDirection::*;
    match direction {
        LeftToRight => img.pixel(i, j),
        RightToLeft => img.pixel(img.width - 1 - i, j),
        TopToBottom => img.pixel(j, i),
        BottomToTop => img.pixel(j, img.height - 1 - i),
    }
}

/// Slices along and pixels across the bar.
fn bar_size(img: &Image, direction: BarDirection) -> (u32, u32) {
    if is_horizontal(direction) {
        (img.width, img.height)
    } else {
        (img.height, img.width)
    }
}

/// Marks each slice along the bar, ordered from its empty-most origin to its full end.
fn filled_slices(
    img: &Image,
    direction: BarDirection,
    filled: impl Fn([u8; 3]) -> bool,
) -> Vec<bool> {
    let (len, cross) = bar_size(img, direction);
    (0..len)
        .map(|i| {
            let hits = (0..cross)
                .filter(|&j| filled(bar_pixel(img, direction, i, j)))
                .count();
            hits as f32 >= SLICE_MATCH * cross as f32
        })
        .collect()
}

/// First filled slice and the end of the filled run, or `None` when it does not look like a
/// bar, for example because the HUD is hidden.
fn filled_run(slices: &[bool]) -> Option<(usize, usize)> {
    let len = slices.len();
    // Segment separators and text are bridged up to this many slices.
    let max_gap = (len * 8 / 100).max(2);
    let first = slices.iter().position(|&s| s)?;
    if first > (len / 10).max(1) {
        return None;
    }
    let mut end = first;
    for (i, _) in slices.iter().enumerate().skip(first).filter(|(_, s)| **s) {
        if i - end > max_gap {
            break;
        }
        end = i;
    }
    let inside = slices[first..=end].iter().filter(|s| **s).count();
    let stray = slices[end + 1..].iter().filter(|s| **s).count();
    let run = end + 1 - first;
    if (inside as f32) < 0.6 * run as f32 || stray * 5 > len - end {
        return None;
    }
    Some((first, end + 1))
}

/// Median colour across each slice from `from` to `to`; the bar fills most of the crop across,
/// so a margin above and below or a rounded end does not move it.
fn slice_colors(img: &Image, direction: BarDirection, from: u32, to: u32) -> Vec<[f32; 3]> {
    let (_, cross) = bar_size(img, direction);
    let mut channel = vec![0u8; cross as usize];
    (from..to)
        .map(|i| {
            [0, 1, 2].map(|c| {
                for (j, v) in channel.iter_mut().enumerate() {
                    *v = bar_pixel(img, direction, i, j as u32)[c];
                }
                let mid = channel.len() / 2;
                f32::from(*channel.select_nth_unstable(mid).1)
            })
        })
        .collect()
}

/// Reads a bar whose fill changes colour. The colours of this picture decide, compared with each
/// other, so a tint over the whole screen moves fill and track alike.
fn read_tracked(
    img: &Image,
    direction: BarDirection,
    fill: [u8; 3],
    track: [u8; 3],
    to: u32,
) -> Option<f32> {
    let colors = slice_colors(img, direction, 0, to);
    let n = colors.len();
    let (fill, track) = (fill.map(f32::from), track.map(f32::from));
    let contrast = (distance(fill, track) / 3.0).max(COLOR_TOLERANCE as f32 / 2.0);
    // Running sums of colours and of their squares make every split cost one step.
    let mut sums = vec![([0.0f32; 3], 0.0f32); n + 1];
    for (i, c) in colors.iter().enumerate() {
        let (s, q) = sums[i];
        sums[i + 1] = (
            [s[0] + c[0], s[1] + c[1], s[2] + c[2]],
            q + c.iter().map(|v| v * v).sum::<f32>(),
        );
    }
    let sum = |a: usize, b: usize| {
        let (sa, qa) = sums[a];
        let (sb, qb) = sums[b];
        ([sb[0] - sa[0], sb[1] - sa[1], sb[2] - sa[2]], qb - qa)
    };
    let mean = |a: usize, b: usize| sum(a, b).0.map(|v| v / (b - a).max(1) as f32);
    // Sum of squared distances to the mean.
    let spread = |a: usize, b: usize| {
        let (s, q) = sum(a, b);
        q - s.iter().map(|v| v * v).sum::<f32>() / (b - a).max(1) as f32
    };
    // Mostly one colour; text and rounded ends may differ.
    let even = |a: usize, b: usize, m: [f32; 3]| {
        let near = colors[a..b]
            .iter()
            .filter(|&&c| distance(c, m) <= contrast)
            .count();
        near as f32 >= 0.8 * (b - a) as f32
    };
    let split = (1..n).min_by(|&a, &b| {
        let cost = |k| spread(0, k) + spread(k, n);
        cost(a).total_cmp(&cost(b))
    });
    if let Some(k) = split {
        let (f, t) = (mean(0, k), mean(k, n));
        // A grey run beside a dark one is scenery, not fill.
        if saturation(f.map(|v| v as u8)) >= 40
            && distance(f, t) >= contrast
            && distance(t, track) <= TINT_TOLERANCE
            && distance(f, track) > distance(t, track)
            && even(0, k, f)
            && even(k, n, t)
        {
            return Some(k as f32 / n as f32);
        }
    }
    // One colour from end to end: an empty track, a full bar, or something else.
    let all = mean(0, n);
    if !even(0, n, all) {
        return None;
    }
    let to_track = distance(all, track);
    if to_track <= COLOR_TOLERANCE as f32 / 2.0 {
        return Some(0.0);
    }
    let vivid = saturation(all.map(|v| v as u8)) >= 40;
    // A full bar in exactly the calibrated fill sits at the fill's own distance from the track.
    (vivid && to_track >= distance(fill, track) - COLOR_TOLERANCE as f32 / 2.0).then_some(1.0)
}

/// Reads a calibrated bar. `None` means the bar is not visible; it is never a guess.
///
/// With a `track` (the empty part's colour) any fill colour counts, for bars that turn from green
/// to yellow to red; `colors[0]` is then the fill seen at calibration.
pub fn read_bar(
    img: &Image,
    direction: BarDirection,
    colors: &[[u8; 3]],
    full: f32,
    track: Option<[u8; 3]>,
) -> Option<f32> {
    // A NaN `full` fails this range check too.
    if !(0.05..=1.0).contains(&full) {
        return None;
    }
    if let Some(track) = track {
        let (len, _) = bar_size(img, direction);
        let to = ((full * len as f32).round() as u32).min(len);
        if to < 4 {
            return None;
        }
        return read_tracked(img, direction, *colors.first()?, track, to);
    }
    let extent = filled_run(&filled_slices(img, direction, |p| matches(p, colors)))
        .map(|(_, end)| end as f32 / bar_size(img, direction).0 as f32)?;
    Some((extent / full).min(1.0))
}

/// The most common colours that cover a 25th of the picture or more each and clearly differ,
/// most common first. Empty for an empty picture.
fn main_colors(img: &Image) -> Vec<[u8; 3]> {
    let bin = |p: [u8; 3]| {
        p.iter()
            .fold(0usize, |acc, c| acc << 4 | usize::from(c >> 4))
    };
    let mut bins = vec![0u32; 4096];
    for p in img.pixels() {
        bins[bin(p)] += 1;
    }
    let mean = |b: usize| {
        let (mut sum, mut n) = ([0u32; 3], 0);
        for p in img.pixels().filter(|&p| bin(p) == b) {
            (0..3).for_each(|i| sum[i] += u32::from(p[i]));
            n += 1;
        }
        sum.map(|s| (s / n.max(1)) as u8)
    };
    let mut order: Vec<usize> = (0..bins.len()).filter(|&i| bins[i] > 0).collect();
    order.sort_unstable_by_key(|&i| std::cmp::Reverse(bins[i]));
    let total = img.pixels().count() as u32;
    let mut colors: Vec<[u8; 3]> = Vec::new();
    for b in order.into_iter().take(8) {
        let c = mean(b);
        if colors.is_empty() || bins[b] * 25 >= total && !matches(c, &colors) {
            colors.push(c);
        }
    }
    colors
}

/// Whether a colour covers most of every side of the crop, as the scene around a bar does.
/// A bar marked without a margin never does: its fill and track each miss one end.
fn on_border(img: &Image, color: [u8; 3]) -> bool {
    let (w, h) = (img.width, img.height);
    let side = |points: &mut dyn Iterator<Item = (u32, u32)>| {
        let (mut hits, mut n) = (0, 0);
        for (x, y) in points {
            n += 1;
            hits += usize::from(matches(img.pixel(x, y), &[color]));
        }
        hits * 2 >= n
    };
    side(&mut (0..w).map(|x| (x, 0)))
        && side(&mut (0..w).map(|x| (x, h - 1)))
        && side(&mut (0..h).map(|y| (0, y)))
        && side(&mut (0..h).map(|y| (w - 1, y)))
}

/// What calibration learned about a bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarCalibration {
    pub fill: [u8; 3],
    /// The part of the marked crop to read: all of it, or for a bar with a track the bar alone.
    pub bar: Region,
    /// Extent of the full bar inside `bar`.
    pub full: f32,
    /// Colour of the empty part, learned only for bars that change colour.
    pub track: Option<[u8; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarProblem {
    /// No single colour fills a bar here.
    NoBar,
    /// The mark reaches past the bar into the scene around it.
    Overflow,
    /// A bar and its track were found, but the picture does not read back as a bar.
    Unreadable,
}

/// The part of the crop from slice `from` to `to` along the bar and `across` across it.
fn bar_region(
    img: &Image,
    direction: BarDirection,
    (from, to): (u32, u32),
    across: (u32, u32),
) -> Region {
    use BarDirection::*;
    let (len, cross) = bar_size(img, direction);
    let (a, b) = match direction {
        RightToLeft | BottomToTop => (len - to, len - from),
        LeftToRight | TopToBottom => (from, to),
    };
    let along = (a as f32 / len as f32, (b - a) as f32 / len as f32);
    let across = (
        across.0 as f32 / cross as f32,
        (across.1 - across.0) as f32 / cross as f32,
    );
    let ((x, w), (y, h)) = if is_horizontal(direction) {
        (along, across)
    } else {
        (across, along)
    };
    Region { x, y, w, h }
}

/// The colour fill of a bar whose crop was taken while health is full; what is filled now
/// counts as all of it.
fn calibrate_one_colour(img: &Image, direction: BarDirection) -> Option<([u8; 3], f32)> {
    let mut bins = vec![0u32; 4096];
    let bin = |p: [u8; 3]| {
        p.iter()
            .fold(0usize, |acc, c| acc << 4 | usize::from(c >> 4))
    };
    for p in img.pixels() {
        bins[bin(p)] += 1;
    }
    let top = (0..bins.len())
        .max_by_key(|&i| bins[i])
        .filter(|&i| bins[i] > 0)?;
    let (mut sum, mut n) = ([0u32; 3], 0);
    for p in img.pixels().filter(|&p| bin(p) == top) {
        (0..3).for_each(|i| sum[i] += u32::from(p[i]));
        n += 1;
    }
    let color = sum.map(|s| (s / n) as u8);
    let slices = filled_slices(img, direction, |p| matches(p, &[color]));
    let full = filled_run(&slices)?.1 as f32 / slices.len() as f32;
    (full >= 0.5).then_some((color, full))
}

/// A bar that changes colour, from a crop taken after some damage: a vivid fill starts it and
/// the duller track runs on to its end. The scene around the bar is left out.
fn calibrate_changing(img: &Image, direction: BarDirection) -> Result<BarCalibration, BarProblem> {
    let colors = main_colors(img);
    let (len, cross) = bar_size(img, direction);
    let inner: Vec<[u8; 3]> = colors
        .iter()
        .copied()
        .filter(|&c| colors.len() == 1 || !on_border(img, c))
        .collect();
    let mut problem = if inner.len() < colors.len() {
        BarProblem::Overflow
    } else {
        BarProblem::NoBar
    };
    for (fill, track) in inner
        .iter()
        .flat_map(|&f| inner.iter().map(move |&t| (f, t)))
    {
        if saturation(fill) < 80 || saturation(fill) <= saturation(track) {
            continue;
        }
        let run = filled_run(&filled_slices(img, direction, |p| matches(p, &[fill])));
        let bar = filled_run(&filled_slices(img, direction, |p| {
            matches(p, &[fill, track])
        }));
        let (Some((first, end)), Some((bar_first, bar_end))) = (run, bar) else {
            continue;
        };
        if first.abs_diff(bar_first) > 1 || bar_end <= end || (bar_end - first) * 2 < len as usize {
            continue;
        }
        let (first, bar_end) = (first as u32, bar_end as u32);
        // Rows across that belong to the bar, so a margin above and below is cut off.
        let rows: Vec<u32> = (0..cross)
            .filter(|&j| {
                let hits = (first..bar_end)
                    .filter(|&i| matches(bar_pixel(img, direction, i, j), &[fill, track]))
                    .count();
                hits * 2 >= (bar_end - first) as usize
            })
            .collect();
        let (Some(&top), Some(&bottom)) = (rows.first(), rows.last()) else {
            continue;
        };
        let cal = BarCalibration {
            fill,
            bar: bar_region(img, direction, (first, bar_end), (top, bottom + 1)),
            full: 1.0,
            track: Some(track),
        };
        // It must read back from the picture it was learned from.
        let crop = img.crop(cal.bar);
        if read_bar(&crop, direction, &[fill], 1.0, cal.track).is_none() {
            problem = BarProblem::Unreadable;
            continue;
        }
        return Ok(cal);
    }
    // No track in sight: a full bar of one colour, the scene around it left out.
    for &fill in &inner {
        let slices = filled_slices(img, direction, |p| matches(p, &[fill]));
        if let Some((_, end)) = filled_run(&slices)
            && end * 2 >= len as usize
        {
            return Ok(BarCalibration {
                fill,
                bar: Region::FULL,
                full: end as f32 / len as f32,
                track: None,
            });
        }
    }
    Err(problem)
}

/// Learns a bar from a crop of it. `changing` is for games whose bar changes colour with
/// health: the empty track is learned too and the mark is cut to the bar. Otherwise the crop is
/// taken while health is full and one colour fills the bar.
pub fn calibrate_bar(
    img: &Image,
    direction: BarDirection,
    changing: bool,
) -> Result<BarCalibration, BarProblem> {
    if changing {
        return calibrate_changing(img, direction);
    }
    calibrate_one_colour(img, direction)
        .map(|(fill, full)| BarCalibration {
            fill,
            bar: Region::FULL,
            full,
            track: None,
        })
        .ok_or(BarProblem::NoBar)
}

/// A zero from a bar with a track is believed only right after low health: an empty-looking
/// bar after high health is a hidden bar over a dark scene, not a death.
pub fn believe_empty(sample: Option<f32>, stable: Option<f32>) -> Option<f32> {
    match sample {
        Some(0.0) if !stable.is_some_and(|s| s > 0.0 && s <= 0.3) => None,
        s => s,
    }
}

// --- Health number ----------------------------------------------------------------------

/// What a region holds when it is read as a health number.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NumberReading {
    /// No number, or one that cannot be health.
    Nothing,
    /// More than one number, for example the shield next to the health.
    Several,
    /// Health in points.
    Value(f32),
}

/// Undoes what text recognition commonly makes of digits.
fn digit(c: char) -> char {
    match c {
        'O' | 'o' => '0',
        'l' | 'I' => '1',
        c => c,
    }
}

fn plausible(digits: &str, max: f32) -> NumberReading {
    let digits: String = digits.chars().map(digit).collect();
    let value = (digits.len() <= 6)
        .then(|| digits.parse::<u32>().ok())
        .flatten()
        .map(|v| v as f32);
    match value {
        // A NaN `max` fails here too.
        Some(v) if max >= 1.0 && max.is_finite() && v <= max => NumberReading::Value(v),
        _ => NumberReading::Nothing,
    }
}

/// Finds the only number in recognised text. Accepts forms such as `87`, `87 / 100` and `HP 87`.
pub fn parse_health_number(text: &str, max: f32) -> NumberReading {
    let text = text.replace(" /", "/").replace("/ ", "/");
    let mut tokens = text
        .split(|c: char| c.is_whitespace() || c == '|')
        .filter(|t| t.chars().any(|c| c.is_ascii_digit()));
    match (tokens.next(), tokens.next()) {
        (None, _) => NumberReading::Nothing,
        (Some(_), Some(_)) => NumberReading::Several,
        (Some(token), None) => {
            let value = token.split('/').find(|t| !t.is_empty()).unwrap_or(token);
            plausible(value.trim_matches(|c: char| !c.is_alphanumeric()), max)
        }
    }
}

/// Reads a line that holds copies of one number with `glyphs` digits. Every copy must agree.
pub(crate) fn parse_repeated(text: &str, glyphs: usize, max: f32) -> NumberReading {
    let line: Vec<char> = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(digit)
        .collect();
    let whole = glyphs > 0 && line.len() >= 2 * glyphs && line.len().is_multiple_of(glyphs);
    if !whole || line.chunks(glyphs).any(|copy| copy != &line[..glyphs]) {
        return NumberReading::Nothing;
    }
    plausible(&line[..glyphs].iter().collect::<String>(), max)
}

/// Whether `new` is what remains of `old` when digits are overlooked, as 2 and 0 are of 20.
fn lost_digits(old: f32, new: f32) -> bool {
    let (old, new) = (format!("{old:.0}"), format!("{new:.0}"));
    let mut rest = old.chars();
    new.len() < old.len() && new.chars().all(|c| rest.any(|r| r == c))
}

/// Accepts a new reading only when it repeats, and "unknown" only after it lasted a while.
#[derive(Debug, Default)]
pub struct HealthTracker {
    stable: Option<f32>,
    candidate: Option<f32>,
    missing_since: Option<Instant>,
    /// A number that looks like the stable one with digits overlooked, seen once.
    doubt: Option<f32>,
}

impl HealthTracker {
    const SAME: f32 = 0.03;
    const CHANGE: f32 = 0.01;
    const MISSING_FOR: Duration = Duration::from_millis(2500);

    pub fn stable(&self) -> Option<f32> {
        self.stable
    }

    /// Like [`HealthTracker::feed`] for a number, but asks for a third agreeing read before a
    /// drop that an overlooked digit would explain, such as 20 to 2 or 0.
    pub fn feed_points(
        &mut self,
        points: Option<f32>,
        max: f32,
        now: Instant,
    ) -> Option<Option<f32>> {
        let doubt = points.filter(|&p| self.stable.is_some_and(|s| lost_digits(s * max, p)));
        let first = doubt.is_some() && doubt != self.doubt;
        self.doubt = doubt;
        if first {
            return None;
        }
        self.feed(points.map(|p| p / max), now)
    }

    /// Returns the new stable state when it changed.
    pub fn feed(&mut self, sample: Option<f32>, now: Instant) -> Option<Option<f32>> {
        let Some(value) = sample else {
            self.candidate = None;
            let since = *self.missing_since.get_or_insert(now);
            if self.stable.is_some() && now.duration_since(since) >= Self::MISSING_FOR {
                self.stable = None;
                return Some(None);
            }
            return None;
        };
        self.missing_since = None;
        let repeated = self
            .candidate
            // Zero means death, so a low value just before it does not count as the same.
            .is_some_and(|c| (c - value).abs() <= Self::SAME && (c == 0.0) == (value == 0.0));
        self.candidate = Some(value);
        let changed = self
            .stable
            .is_none_or(|s| (s - value).abs() >= Self::CHANGE || (s == 0.0) != (value == 0.0));
        if repeated && changed {
            self.stable = Some(value);
            return Some(self.stable);
        }
        None
    }
}

// --- Red vignette -----------------------------------------------------------------------

/// Mean redness (`R - max(G, B)`) of the screen edge and of the centre, each `0.0..=1.0`.
pub fn edge_and_center_redness(img: &Image) -> (f32, f32) {
    let (mut edge, mut edge_n, mut center, mut center_n) = (0u32, 0u32, 0u32, 0u32);
    let band = |v: u32, size: u32| v * 10 < size || (size - 1 - v) * 10 < size;
    let middle = |v: u32, size: u32| v * 10 >= size * 3 && v * 10 < size * 7;
    for y in 0..img.height {
        for x in 0..img.width {
            let (bx, by) = (band(x, img.width), band(y, img.height));
            let [r, g, b] = img.pixel(x, y);
            let red = u32::from(r.saturating_sub(g.max(b)));
            // Corners usually hold HUD elements, so only one band may match.
            if bx != by {
                edge += red;
                edge_n += 1;
            } else if middle(x, img.width) && middle(y, img.height) {
                center += red;
                center_n += 1;
            }
        }
    }
    let mean = |sum: u32, n: u32| sum as f32 / (n.max(1) * 255) as f32;
    (mean(edge, edge_n), mean(center, center_n))
}

/// Hysteresis gate that reports when the red edge appears and disappears.
#[derive(Debug, Default)]
pub struct VignetteGate {
    baseline: Option<f32>,
    active: bool,
    pending: Duration,
    watched: Duration,
}

impl VignetteGate {
    /// The first pictures may be dimmed, fading in or a menu, so they only teach the baseline.
    const WARM_UP: Duration = Duration::from_secs(3);
    const ENTER: f32 = 0.14;
    const EXIT: f32 = 0.07;
    const ENTER_AFTER: Duration = Duration::from_millis(300);
    const EXIT_AFTER: Duration = Duration::from_millis(600);

    /// Forgets that it was hurt, while what is normal for this game stays learnt.
    pub fn pause(&mut self) {
        (self.active, self.pending) = (false, Duration::ZERO);
    }

    pub fn feed(&mut self, edge: f32, center: f32, dt: Duration) -> Option<bool> {
        let baseline = self.baseline.get_or_insert(edge);
        if self.watched < Self::WARM_UP {
            self.watched += dt;
            *baseline += (edge - *baseline) * (dt.as_secs_f32() / 0.5).min(1.0);
            return None;
        }
        let mut score = edge - *baseline;
        // A red scene, menu or explosion tints the centre as well; a vignette does not.
        if center > 0.5 * edge {
            score = 0.0;
        }
        // Slower while active, so a long low-health phase is not learned as normal at once.
        let tau = if self.active { 90.0 } else { 15.0 };
        *baseline += (edge - *baseline) * (dt.as_secs_f32() / tau).min(1.0);

        let (flip, after) = if self.active {
            (score < Self::EXIT, Self::EXIT_AFTER)
        } else {
            (score > Self::ENTER, Self::ENTER_AFTER)
        };
        self.pending = if flip {
            self.pending + dt
        } else {
            Duration::ZERO
        };
        if self.pending < after {
            return None;
        }
        self.pending = Duration::ZERO;
        self.active = !self.active;
        Some(self.active)
    }
}

// --- Achievement toast ------------------------------------------------------------------

/// Share of pixels that differ clearly between two pictures of the same size.
pub fn changed_fraction(a: &Image, b: &Image) -> f32 {
    if (a.width, a.height) != (b.width, b.height) || a.rgba.is_empty() {
        return 1.0;
    }
    let changed = a
        .pixels()
        .zip(b.pixels())
        .filter(|(p, q)| (0..3).any(|i| p[i].abs_diff(q[i]) > 12))
        .count();
    changed as f32 / (a.width * a.height) as f32
}

/// Fires once when the corner changed and then stayed still, as a toast does.
#[derive(Debug, Default)]
pub struct SettleDetector {
    previous: Option<Image>,
    armed: bool,
    still: Duration,
}

impl SettleDetector {
    const STILL_FOR: Duration = Duration::from_millis(300);

    /// While `may_fire` is false, a corner that changed and settled is kept for later.
    pub fn feed(&mut self, corner: Image, dt: Duration, may_fire: bool) -> bool {
        let moved = self
            .previous
            .as_ref()
            .is_some_and(|p| changed_fraction(p, &corner) > 0.4);
        self.previous = Some(corner);
        if moved {
            self.armed = true;
            self.still = Duration::ZERO;
            return false;
        }
        self.still += dt;
        let fire = may_fire && self.armed && self.still >= Self::STILL_FOR;
        if fire {
            self.armed = false;
        }
        fire
    }
}

/// Lower case without Turkish diacritics.
pub(crate) fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            'ç' => Some('c'),
            'ğ' => Some('g'),
            'ı' => Some('i'),
            'ö' => Some('o'),
            'ş' => Some('s'),
            'ü' => Some('u'),
            // Lower-casing `İ` leaves a combining dot behind.
            '\u{307}' => None,
            c => Some(c),
        })
        .collect()
}

/// Matches unlock phrases in English and Turkish, ignoring case and Turkish diacritics.
pub fn is_achievement_text(text: &str) -> bool {
    let folded = fold(text);
    let has = |words: &[&str]| words.iter().any(|w| folded.contains(w));
    has(&["achievement", "trophy"]) && has(&["unlocked", "earned"])
        || has(&["basarim", "basari", "kupa"]) && has(&["kazanildi", "acildi", "kazandin", "actin"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use BarDirection::*;

    const FILL: [u8; 3] = [200, 30, 30];
    const EMPTY: [u8; 3] = [30, 30, 35];

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Image {
        let rgba = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let [r, g, b] = f(x, y);
                [r, g, b, 255]
            })
            .collect();
        Image {
            width: w,
            height: h,
            rgba,
        }
    }

    fn bar(filled: u32) -> Image {
        image(100, 8, |x, _| if x < filled { FILL } else { EMPTY })
    }

    #[test]
    fn bar_reads_full_partial_and_hidden() {
        let cal = calibrate_bar(&bar(100), LeftToRight, false).unwrap();
        let (color, full) = (cal.fill, cal.full);
        assert_eq!((cal.track, cal.bar), (None, Region::FULL));
        assert_eq!(color, FILL);
        assert_eq!(full, 1.0);
        for filled in [5, 25, 50, 99] {
            let v = read_bar(&bar(filled), LeftToRight, &[color], full, None).unwrap();
            assert!((v - filled as f32 / 100.0).abs() < 0.02, "{filled}: {v}");
        }
        assert_eq!(read_bar(&bar(0), LeftToRight, &[color], full, None), None);
        assert_eq!(
            read_bar(&bar(50), LeftToRight, &[color], f32::NAN, None),
            None
        );
        assert_eq!(
            read_bar(&Image::default(), LeftToRight, &[color], full, None),
            None
        );
    }

    #[test]
    fn bar_follows_every_direction() {
        let right = image(100, 8, |x, _| if x >= 70 { FILL } else { EMPTY });
        let up = image(8, 100, |_, y| if y >= 70 { FILL } else { EMPTY });
        let down = image(8, 100, |_, y| if y < 30 { FILL } else { EMPTY });
        for (img, dir) in [(right, RightToLeft), (up, BottomToTop), (down, TopToBottom)] {
            let v = read_bar(&img, dir, &[FILL], 1.0, None).unwrap();
            assert!((v - 0.3).abs() < 0.02, "{dir:?}: {v}");
        }
    }

    #[test]
    fn bar_bridges_segments_but_rejects_scattered_matches() {
        let segments = image(
            100,
            8,
            |x, _| if x < 60 && x % 10 < 8 { FILL } else { EMPTY },
        );
        let v = read_bar(&segments, LeftToRight, &[FILL], 1.0, None).unwrap();
        assert!((v - 0.58).abs() < 0.03, "{v}");

        let scattered = image(100, 8, |x, _| if x % 25 < 8 { FILL } else { EMPTY });
        assert_eq!(read_bar(&scattered, LeftToRight, &[FILL], 1.0, None), None);
        let detached = image(100, 8, |x, _| if x > 60 { FILL } else { EMPTY });
        assert_eq!(read_bar(&detached, LeftToRight, &[FILL], 1.0, None), None);
    }

    const TRACK: [u8; 3] = [125, 44, 46];
    const BACKDROP: [u8; 3] = [83, 1, 2];
    const GREEN: [u8; 3] = [27, 252, 107];
    const YELLOW: [u8; 3] = [250, 235, 0];
    const DIM_YELLOW: [u8; 3] = [191, 138, 18];
    const RED: [u8; 3] = [255, 28, 0];

    /// Roblox-like bar, 112 by 12 pixels with rounded ends, marked with a margin around it.
    fn roblox(health: f32, fill: [u8; 3], (mx, my): (u32, u32)) -> Image {
        image(112 + 2 * mx, 12 + 2 * my, |x, y| {
            let (x, y) = (x as i32 - mx as i32, y as i32 - my as i32);
            let inside = (0..112).contains(&x) && (0..12).contains(&y);
            let corner = !(3..=108).contains(&x) && !(2..=9).contains(&y);
            match () {
                _ if !inside || corner => BACKDROP,
                _ if x < (health * 112.0).round() as i32 => fill,
                _ => TRACK,
            }
        })
    }

    fn tint(img: &Image, f: impl Fn(u8, usize) -> u8) -> Image {
        let mut img = img.clone();
        for (i, v) in img.rgba.iter_mut().enumerate() {
            if i % 4 < 3 {
                *v = f(*v, i % 4);
            }
        }
        img
    }

    fn read(cal: &BarCalibration, img: &Image) -> Option<f32> {
        read_bar(
            &img.crop(cal.bar),
            LeftToRight,
            &[cal.fill],
            cal.full,
            cal.track,
        )
    }

    #[test]
    fn a_bar_that_changes_colour_reads_with_any_margin() {
        for margin in [(0, 0), (4, 4), (6, 6), (8, 8), (0, 4), (6, 0)] {
            for (health, fill) in [(0.6, DIM_YELLOW), (0.2, RED)] {
                let cal = calibrate_bar(&roblox(health, fill, margin), LeftToRight, true)
                    .unwrap_or_else(|e| panic!("{margin:?} at {health}: {e:?}"));
                assert_eq!((cal.fill, cal.track), (fill, Some(TRACK)), "{margin:?}");
                for (want, fill) in [
                    (1.0, GREEN),
                    (0.6, YELLOW),
                    (0.6, DIM_YELLOW),
                    (0.2, RED),
                    (0.05, RED),
                ] {
                    let v = read(&cal, &roblox(want, fill, margin))
                        .unwrap_or_else(|| panic!("{margin:?}: {want} unread"));
                    assert!((v - want).abs() <= 0.05, "{margin:?}: {want} read {v}");
                }
            }
        }
    }

    #[test]
    fn a_tinted_screen_never_reads_a_wrong_high() {
        let cal = calibrate_bar(&roblox(0.6, DIM_YELLOW, (6, 6)), LeftToRight, true).unwrap();
        // The red glow of low health, half over everything.
        let glow = |v: u8, c: usize| ((u16::from(v) + if c == 0 { 255 } else { 0 }) / 2) as u8;
        let v = read(&cal, &tint(&roblox(0.1, RED, (6, 6)), glow));
        assert!(v.is_some_and(|v| v <= 0.15), "{v:?}");
        // A fade to 60 % brightness: the right value or unknown.
        let dark = |v: u8, _| (f32::from(v) * 0.6) as u8;
        for (want, fill) in [(1.0, GREEN), (0.6, YELLOW), (0.2, RED), (0.1, RED)] {
            let v = read(&cal, &tint(&roblox(want, fill, (6, 6)), dark));
            assert!(v.is_none_or(|v| (v - want).abs() <= 0.05), "{want}: {v:?}");
            let v = read(&cal, &tint(&roblox(want, fill, (6, 6)), glow));
            assert!(v.is_none_or(|v| v <= want + 0.05), "glow {want}: {v:?}");
        }
    }

    #[test]
    fn an_empty_bar_is_death_and_a_hidden_one_unknown() {
        let cal = calibrate_bar(&roblox(0.6, DIM_YELLOW, (4, 4)), LeftToRight, true).unwrap();
        assert_eq!(read(&cal, &roblox(0.0, RED, (4, 4))), Some(0.0));
        let grass = |x: u32, _| if x < 40 { [40, 200, 60] } else { [90, 90, 140] };
        for scene in [image(120, 20, |_, _| BACKDROP), image(120, 20, grass)] {
            assert_eq!(read(&cal, &scene), None);
        }
        // Without a learned track an empty bar stays unknown, as before.
        assert_eq!(read_bar(&bar(0), LeftToRight, &[FILL], 1.0, None), None);
    }

    #[test]
    fn a_mark_past_the_bar_is_refused() {
        let blob = image(120, 20, |x, y| {
            if (30..90).contains(&x) && (4..16).contains(&y) {
                [240; 3]
            } else {
                BACKDROP
            }
        });
        assert_eq!(
            calibrate_bar(&blob, LeftToRight, true),
            Err(BarProblem::Overflow)
        );
        // A full bar with margins learns the bar, not the scene around it.
        let cal = calibrate_bar(&roblox(1.0, GREEN, (8, 8)), LeftToRight, true).unwrap();
        assert_eq!((cal.fill, cal.track, cal.bar), (GREEN, None, Region::FULL));
        assert_eq!(read(&cal, &roblox(1.0, GREEN, (8, 8))), Some(1.0));
    }

    #[test]
    fn other_games_keep_the_one_colour_bar() {
        // Minecraft: ten hearts of two halves, red when filled, grey when empty, on a dark scene.
        const GREY: [u8; 3] = [110, 110, 110];
        let hearts = |points: u32| {
            image(90, 9, move |x, y| match (x % 9, y) {
                (8, _) | (_, 8) => EMPTY,
                (col, _) if 2 * (x / 9) + u32::from(col >= 4) < points => FILL,
                _ => GREY,
            })
        };
        let cal = calibrate_bar(&hearts(14), LeftToRight, false).unwrap();
        assert_eq!((cal.fill, cal.track, cal.bar), (FILL, None, Region::FULL));
        assert!((cal.full - 0.69).abs() < 0.01, "{}", cal.full);
        for (points, want) in [(20, 1.0), (10, 0.71), (1, 0.065)] {
            let v = read_bar(&hearts(points), LeftToRight, &[FILL], cal.full, None).unwrap();
            assert!((v - want).abs() < 0.01, "{points}: {v}");
        }
        // A dark track is never learned without the opt-in, and an empty bar stays unknown.
        let cal = calibrate_bar(&bar(60), LeftToRight, false).unwrap();
        assert_eq!((cal.fill, cal.track), (FILL, None));
        assert_eq!(
            read_bar(&bar(0), LeftToRight, &[FILL], cal.full, None),
            None
        );
    }

    #[test]
    fn a_full_bar_in_the_learned_colour_is_full_and_grey_is_not_fill() {
        let cal = calibrate_bar(&roblox(0.6, DIM_YELLOW, (4, 4)), LeftToRight, true).unwrap();
        assert_eq!(read(&cal, &roblox(1.0, DIM_YELLOW, (4, 4))), Some(1.0));
        // Grey scenery beside a dark red one is not a damaged bar.
        let grey = image(
            120,
            20,
            |x, _| if x < 60 { [128; 3] } else { [123, 46, 47] },
        );
        assert_eq!(read(&cal, &grey), None);
    }

    #[test]
    fn a_hidden_bar_over_dark_red_is_no_death() {
        let cal = calibrate_bar(&roblox(0.6, DIM_YELLOW, (4, 4)), LeftToRight, true).unwrap();
        let brick = |x: u32, y: u32| {
            if x.is_multiple_of(16) || y.is_multiple_of(6) {
                [118, 44, 45]
            } else {
                [123, 46, 47]
            }
        };
        let scenes = [
            image(120, 20, |_, _| [123, 46, 47]),
            image(120, 20, brick),
            image(120, 20, |_, _| [120, 45, 45]),
        ];
        let start = Instant::now();
        // One fresh picture every 100 ms through the same gate the watcher uses.
        let run = |reads: &mut dyn Iterator<Item = Option<f32>>| {
            let mut t = HealthTracker::default();
            let mut changes = Vec::new();
            for (i, sample) in reads.enumerate() {
                let sample = believe_empty(sample, t.stable());
                let at = start + Duration::from_millis(i as u64 * 100);
                changes.extend(t.feed(sample, at));
            }
            changes
        };
        for scene in &scenes {
            let full = std::iter::repeat_n(Some(1.0), 3);
            let hidden = std::iter::repeat_n(read(&cal, scene), 40);
            let changes = run(&mut full.chain(hidden));
            assert!(!changes.contains(&Some(0.0)), "{changes:?}");
        }
        // A real slide to death is still reported.
        let slide = [0.2, 0.05, 0.0].map(|h| read(&cal, &roblox(h, RED, (4, 4))));
        assert_eq!(slide[2], Some(0.0));
        let changes = run(&mut slide.iter().flat_map(|&s| [s, s]));
        assert_eq!(changes.last(), Some(&Some(0.0)), "{changes:?}");
    }

    #[test]
    fn calibration_refuses_a_bar_that_is_not_full() {
        assert!(
            calibrate_bar(
                &image(64, 64, |x, y| [x as u8 * 4, y as u8 * 4, 0]),
                LeftToRight,
                false
            )
            .is_err()
        );
        assert!(calibrate_bar(&Image::default(), LeftToRight, false).is_err());
        assert!(calibrate_bar(&Image::default(), LeftToRight, true).is_err());
    }

    #[test]
    fn numbers() {
        use NumberReading::{Nothing, Several, Value};
        for (text, value) in [
            ("87", 87.0),
            ("HP 1O/100", 10.0),
            ("+ 50 |", 50.0),
            ("5 / 100", 5.0),
        ] {
            assert_eq!(parse_health_number(text, 100.0), Value(value), "{text}");
        }
        for text in ["0 20", "20 12.000", "20 | 50/100"] {
            assert_eq!(parse_health_number(text, 100.0), Several, "{text}");
        }
        for (text, glyphs, reading) in [
            ("20 20 20 20", 2, Value(20.0)),
            ("2020 20", 2, Value(20.0)),
            ("77 777", 1, Value(7.0)),
            ("lOO 100", 3, Value(100.0)),
            ("20 20 2", 2, Nothing),
            ("20 26", 2, Nothing),
            ("20", 2, Nothing),
            ("150 150", 3, Nothing),
            ("", 0, Nothing),
        ] {
            assert_eq!(parse_repeated(text, glyphs, 100.0), reading, "{text}");
        }
        assert!(lost_digits(20.0, 2.0) && lost_digits(20.0, 0.0) && lost_digits(100.0, 10.0));
        assert!(!lost_digits(20.0, 5.0) && !lost_digits(20.0, 20.0) && !lost_digits(9.0, 90.0));
        for bad in ["", "abc", "150", "12x", "99999999999", "-"] {
            assert_eq!(parse_health_number(bad, 100.0), Nothing, "{bad}");
        }
        assert_eq!(parse_health_number("5", 0.0), Nothing);
        assert_eq!(parse_health_number("5", f32::NAN), Nothing);
    }

    #[test]
    fn tracker_ignores_glitches_and_reports_unknown_late() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut t = HealthTracker::default();
        assert_eq!(t.feed(Some(1.0), at(0)), None);
        assert_eq!(t.feed(Some(1.0), at(100)), Some(Some(1.0)));
        assert_eq!(t.feed(Some(0.1), at(200)), None);
        assert_eq!(t.feed(Some(1.0), at(300)), None);
        assert_eq!(t.feed(None, at(400)), None);
        assert_eq!(t.feed(None, at(2800)), None);
        assert_eq!(t.feed(None, at(2900)), Some(None));
        assert_eq!(t.feed(None, at(5400)), None);
    }

    #[test]
    fn a_misread_number_is_not_health_and_a_real_drop_is_fast() {
        let start = Instant::now();
        // One read every 300 ms. Returns the changes and when they were reported.
        let run = |reads: &[Option<f32>]| {
            let mut t = HealthTracker::default();
            let changes = reads.iter().enumerate().filter_map(|(i, &points)| {
                let ms = i as u64 * 300;
                let change = t.feed_points(points, 100.0, start + Duration::from_millis(ms))?;
                Some((ms, change.map(|h| (h * 100.0).round())))
            });
            changes.collect::<Vec<_>>()
        };
        let n = Some;
        let known = (300, n(20.0));
        assert_eq!(run(&[n(20.0), n(20.0), n(2.0), n(20.0)]), [known]);
        assert_eq!(run(&[n(20.0), n(20.0), n(0.0), n(0.0), n(20.0)]), [known]);
        assert_eq!(run(&[n(20.0), n(20.0), n(2.0), n(0.0), n(20.0)]), [known]);
        assert_eq!(run(&[n(20.0), n(20.0), None, None, n(20.0)]), [known]);
        // Reported 300 ms after the first read of an ordinary drop, 600 ms after a doubtful one.
        assert_eq!(
            run(&[n(100.0), n(100.0), n(35.0), n(35.0)]),
            [(300, n(100.0)), (900, n(35.0))]
        );
        assert_eq!(
            run(&[n(20.0), n(20.0), n(0.0), n(0.0), n(0.0)]),
            [known, (1200, n(0.0))]
        );
        assert_eq!(run(&[n(100.0), n(98.0)]), [(300, n(98.0))]);
        // Next to death a zero is within the reading noise, but must still repeat exactly.
        let three = (300, n(3.0));
        assert_eq!(run(&[n(3.0), n(3.0), n(0.0), n(3.0)]), [three]);
        assert_eq!(
            run(&[n(3.0), n(3.0), n(0.0), n(0.0)]),
            [three, (900, n(0.0))]
        );
        // Dying from five of a thousand points is a tiny step, but still a death.
        let mut t = HealthTracker::default();
        let mut feed = |h| t.feed(Some(h), start);
        assert_eq!([feed(0.005), feed(0.005)], [None, Some(n(0.005))]);
        assert_eq!([feed(0.0), feed(0.0)], [None, Some(n(0.0))]);
    }

    #[test]
    fn vignette_needs_a_red_edge_and_a_normal_centre() {
        let edge = |x: u32, y: u32| !(10..86).contains(&x) || !(6..48).contains(&y);
        let normal = image(96, 54, |_, _| [60, 70, 80]);
        let hurt = image(96, 54, |x, y| {
            if edge(x, y) {
                [180, 20, 20]
            } else {
                [60, 70, 80]
            }
        });
        let red = image(96, 54, |_, _| [180, 20, 20]);
        let dt = Duration::from_millis(100);
        let run = |gate: &mut VignetteGate, img: &Image, frames| {
            let (e, c) = edge_and_center_redness(img);
            (0..frames)
                .filter_map(|_| gate.feed(e, c, dt))
                .collect::<Vec<bool>>()
        };
        let mut gate = VignetteGate::default();
        assert_eq!(run(&mut gate, &normal, 30), [false; 0]);
        assert_eq!(run(&mut gate, &hurt, 2), [false; 0]);
        assert_eq!(run(&mut gate, &normal, 5), [false; 0]);
        assert_eq!(run(&mut gate, &hurt, 30), [true]);
        assert_eq!(run(&mut gate, &normal, 30), [false]);
        assert_eq!(run(&mut gate, &red, 30), [false; 0]);
        // Starting inside a tinted scene is the baseline, not low health.
        assert_eq!(run(&mut VignetteGate::default(), &hurt, 60), [false; 0]);
        // Nor is a warm scene that appears from a dim picture after a window change.
        let dim = image(96, 54, |_, _| [8; 3]);
        let mut gate = VignetteGate::default();
        assert_eq!(run(&mut gate, &dim, 10), [false; 0]);
        assert_eq!(run(&mut gate, &hurt, 60), [false; 0]);
    }

    #[test]
    fn a_toast_that_settles_while_none_may_be_read_is_read_afterwards() {
        let dt = Duration::from_millis(100);
        let flat = |v: u8| image(20, 6, move |_, _| [v; 3]);
        let mut d = SettleDetector::default();
        d.feed(flat(10), dt, true);
        assert!((0..20).all(|_| !d.feed(flat(99), dt, false)));
        assert_eq!((0..20).filter(|_| d.feed(flat(99), dt, true)).count(), 1);
    }

    #[test]
    fn settle_fires_once_per_toast_and_never_while_moving() {
        let dt = Duration::from_millis(100);
        let flat = |v: u8| image(20, 6, move |_, _| [v; 3]);
        let mut d = SettleDetector::default();
        assert!((0..20).all(|_| !d.feed(flat(10), dt, true)));
        assert!((0..20).all(|i| !d.feed(flat(i * 13), dt, true)));
        assert_eq!((0..20).filter(|_| d.feed(flat(99), dt, true)).count(), 1);
    }

    #[test]
    fn achievement_phrases() {
        for yes in [
            "Achievement Unlocked\nFirst Blood",
            "ACHIEVEMENT EARNED",
            "Başarım kazanıldı!",
            "BAŞARIM KİLİDİ AÇILDI",
            "Kupa kazanıldı",
        ] {
            assert!(is_achievement_text(yes), "{yes}");
        }
        for no in [
            "",
            "Achievements",
            "Mission unlocked",
            "Başarımlar",
            "Kapı açıldı",
        ] {
            assert!(!is_achievement_text(no), "{no}");
        }
    }

    #[test]
    fn hdr_conversion_is_safe() {
        assert_eq!(scrgb_to_srgb8(f32::NAN), 0);
        assert_eq!(scrgb_to_srgb8(-1.0), 0);
        assert_eq!(scrgb_to_srgb8(SDR_WHITE), 255);
        assert_eq!(scrgb_to_srgb8(100.0), 255);
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0x7c00), 0.0);
    }

    #[test]
    fn regions_and_crops() {
        let bad = [
            (0.5, 0.0, 0.6, 0.1),
            (0.0, 0.0, 0.0, 0.1),
            (f32::NAN, 0.0, 0.1, 0.1),
        ];
        assert!(
            bad.iter()
                .all(|&(x, y, w, h)| !Region { x, y, w, h }.is_valid())
        );
        let corner = Region {
            x: 0.99,
            y: 0.99,
            w: 0.01,
            h: 0.01,
        };
        assert_eq!(corner.pixels(10, 10), (9, 9, 10, 10));
        let img = image(10, 10, |x, _| if x < 5 { [255, 0, 0] } else { [128; 3] });
        assert_eq!(
            img.crop(Region {
                x: 0.5,
                y: 0.0,
                w: 0.5,
                h: 1.0
            })
            .pixel(0, 0),
            [128; 3]
        );
    }
}
