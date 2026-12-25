use std::io::Cursor;

use slint::{Rgba8Pixel, SharedPixelBuffer};

use crate::state::{Manifest, ManifestError, MateState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    S32,
    S64,
    S128,
}

impl Tier {
    pub const ALL: [Tier; 3] = [Tier::S32, Tier::S64, Tier::S128];

    pub fn size(self) -> u32 {
        match self {
            Tier::S32 => 32,
            Tier::S64 => 64,
            Tier::S128 => 128,
        }
    }

    pub fn for_target(px: u32) -> (Tier, u32) {
        let tier = Tier::ALL
            .into_iter()
            .rev()
            .find(|t| t.size() <= px)
            .unwrap_or(Tier::S32);
        (tier, (px / tier.size()).max(1))
    }

    pub fn png(self) -> &'static [u8] {
        match self {
            Tier::S32 => include_bytes!("../assets/sprites/nyx_mate_32.png"),
            Tier::S64 => include_bytes!("../assets/sprites/nyx_mate_64.png"),
            Tier::S128 => include_bytes!("../assets/sprites/nyx_mate_128.png"),
        }
    }

    pub fn json(self) -> &'static str {
        match self {
            Tier::S32 => include_str!("../assets/sprites/nyx_mate_32.json"),
            Tier::S64 => include_str!("../assets/sprites/nyx_mate_64.json"),
            Tier::S128 => include_str!("../assets/sprites/nyx_mate_128.json"),
        }
    }
}

fn sheet_error(e: impl std::fmt::Display) -> ManifestError {
    ManifestError::Sheet(e.to_string())
}

fn reader(png_bytes: &[u8]) -> Result<png::Reader<Cursor<&[u8]>>, ManifestError> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::ALPHA);
    decoder.read_info().map_err(sheet_error)
}

pub(crate) fn dimensions(png_bytes: &[u8]) -> Result<(u32, u32), ManifestError> {
    let r = reader(png_bytes)?;
    Ok((r.info().width, r.info().height))
}

pub struct Strip {
    pub pixels: SharedPixelBuffer<Rgba8Pixel>,
    pub dy: Vec<i32>,
}

pub const MAX_STRIP_BYTES: u64 = 1_200_000;

fn top(pixels: &SharedPixelBuffer<Rgba8Pixel>, x0: u32, w: u32) -> Option<u32> {
    let px = pixels.as_slice();
    (0..pixels.height())
        .find(|&y| (x0..x0 + w).any(|x| px[(y * pixels.width() + x) as usize].a > 0))
}

pub(crate) fn lifts(pixels: &SharedPixelBuffer<Rgba8Pixel>, fw: u32, frames: u32) -> Vec<i32> {
    let tops: Vec<Option<u32>> = (0..frames).map(|f| top(pixels, f * fw, fw)).collect();
    let base = tops.iter().flatten().next().copied();
    tops.iter()
        .map(|t| match (t, base) {
            (Some(t), Some(b)) => *t as i32 - b as i32,
            _ => 0,
        })
        .collect()
}

pub fn strip(tier: Tier, manifest: &Manifest, state: MateState) -> Result<Strip, ManifestError> {
    strip_from(tier.png(), manifest, state)
}

fn strip_from(
    png_bytes: &[u8],
    manifest: &Manifest,
    state: MateState,
) -> Result<Strip, ManifestError> {
    let mut r = reader(png_bytes)?;
    if r.info().interlaced || r.output_color_type() != (png::ColorType::Rgba, png::BitDepth::Eight)
    {
        return Err(sheet_error(
            "the sheet must be 8-bit RGBA without interlace",
        ));
    }
    let (w, sheet_h) = (r.info().width, r.info().height);
    let (fw, h) = (manifest.frame_w(), manifest.frame_h());
    let clip = manifest.clip(state);
    if u64::from(clip.frames()) * u64::from(fw) > u64::from(w)
        || (u64::from(clip.row()) + 1) * u64::from(h) > u64::from(sheet_h)
    {
        return Err(sheet_error("the manifest does not fit this sheet"));
    }
    if u64::from(w) * u64::from(h) * 4 > MAX_STRIP_BYTES {
        return Err(sheet_error("the strip is over the memory budget"));
    }
    let first = clip.row() * h;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let line = w as usize * 4;
    let out = buf.make_mut_bytes();
    for y in 0..first + h {
        let row = r
            .next_row()
            .map_err(sheet_error)?
            .ok_or_else(|| sheet_error("the sheet ends early"))?;
        if y >= first {
            let data = row
                .data()
                .get(..line)
                .ok_or_else(|| sheet_error("a row is short"))?;
            let at = (y - first) as usize * line;
            out[at..at + line].copy_from_slice(data);
        }
    }
    let dy = lifts(&buf, fw, clip.frames());
    Ok(Strip { pixels: buf, dy })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::LEVEL_LEN;

    #[test]
    fn tier_follows_the_target_size() {
        assert_eq!(Tier::for_target(0), (Tier::S32, 1));
        assert_eq!(Tier::for_target(26), (Tier::S32, 1));
        assert_eq!(Tier::for_target(32), (Tier::S32, 1));
        assert_eq!(Tier::for_target(63), (Tier::S32, 1));
        assert_eq!(Tier::for_target(64), (Tier::S64, 1));
        assert_eq!(Tier::for_target(127), (Tier::S64, 1));
        assert_eq!(Tier::for_target(128), (Tier::S128, 1));
        assert_eq!(Tier::for_target(300), (Tier::S128, 2));
    }

    #[test]
    fn every_tier_matches_its_sheet() {
        for tier in Tier::ALL {
            let m = Manifest::bundled(tier).unwrap();
            assert_eq!((m.frame_w(), m.frame_h()), (tier.size(), tier.size()));
            for state in MateState::ALL {
                let c = m.clip(state);
                let Strip { pixels: buf, dy } = strip(tier, &m, state).unwrap();
                assert_eq!(dy.len(), c.frames() as usize);
                assert_eq!(dy[0], 0);
                let px = buf.as_slice();
                let mut seen = [u32::MAX, u32::MAX, 0, 0];
                for f in 0..c.frames() {
                    for y in 0..m.frame_h() {
                        for x in 0..m.frame_w() {
                            let a = px[(y * buf.width() + f * m.frame_w() + x) as usize].a;
                            assert!(a == 0 || a == 255, "{tier:?} {state:?} {f} alpha {a}");
                            if a == 255 {
                                seen = [
                                    seen[0].min(x),
                                    seen[1].min(y),
                                    seen[2].max(x + 1),
                                    seen[3].max(y + 1),
                                ];
                            }
                        }
                    }
                }
                assert!(seen[0] != u32::MAX, "{tier:?} {state:?} is empty");
                let [x0, y0, x1, y1] = seen;
                assert_eq!(c.bounds(), [x0, y0, x1 - x0, y1 - y0], "{tier:?} {state:?}");
                for [ax, ay] in c.anchors().all() {
                    assert!(ax < m.frame_w() && ay < m.frame_h(), "{tier:?} {state:?}");
                }
            }
        }
    }

    #[test]
    fn tiers_share_their_timing() {
        let base = Manifest::bundled(Tier::S32).unwrap();
        for tier in Tier::ALL {
            let m = Manifest::bundled(tier).unwrap();
            for state in MateState::ALL {
                let (a, b) = (base.clip(state), m.clip(state));
                assert_eq!(
                    (a.row(), a.frames(), a.looping(), a.ms()),
                    (b.row(), b.frames(), b.looping(), b.ms()),
                    "{tier:?} {state:?}"
                );
            }
        }
    }

    #[test]
    fn largest_tier_stays_inside_the_memory_budget() {
        let m = Manifest::bundled(Tier::S128).unwrap();
        let strip_bytes = MateState::ALL
            .iter()
            .map(|&s| strip(Tier::S128, &m, s).unwrap().pixels.as_bytes().len())
            .max()
            .unwrap();
        let levels = LEVEL_LEN * 4 + 16;
        assert_eq!(strip_bytes, 512 * 128 * 4);
        assert!(strip_bytes + levels + Tier::S128.png().len() < 1_200_000);
    }

    #[test]
    fn hop_frames_report_their_lift() {
        let m = Manifest::bundled(Tier::S64).unwrap();
        let dy = strip(Tier::S64, &m, MateState::Playful).unwrap().dy;
        assert!(dy.iter().any(|&d| d < 0), "{dy:?}");
    }

    fn tiny_manifest() -> Manifest {
        let states: Vec<String> = MateState::ALL
            .iter()
            .enumerate()
            .map(|(i, s)| {
                format!(
                    r#""{}": {{ "row": {i}, "frames": 3, "loop": true, "ms": [1, 1, 1], "bounds": [0, 0, 1, 1], "anchors": {{ "head_top": [0, 0], "ear_l": [0, 0], "ear_r": [0, 0], "mouth": [0, 0], "hand": [0, 0] }} }}"#,
                    format!("{s:?}").to_lowercase()
                )
            })
            .collect();
        let json = format!(
            r#"{{ "frame_w": 4, "frame_h": 4, "fps": 12, "states": {{ {} }} }}"#,
            states.join(", ")
        );
        Manifest::parse(&json, 12, 32).unwrap()
    }

    fn encode(w: u32, h: u32, color: png::ColorType, depth: png::BitDepth, data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut e = png::Encoder::new(&mut bytes, w, h);
        e.set_color(color);
        e.set_depth(depth);
        if color == png::ColorType::Indexed {
            e.set_palette(vec![0u8, 0, 0]);
        }
        e.write_header().unwrap().write_image_data(data).unwrap();
        bytes
    }

    fn rgba(w: u32, h: u32, opaque: &[(u32, u32)]) -> Vec<u8> {
        let mut data = vec![0u8; (w * h * 4) as usize];
        for &(x, y) in opaque {
            data[((y * w + x) * 4 + 3) as usize] = 255;
        }
        encode(w, h, png::ColorType::Rgba, png::BitDepth::Eight, &data)
    }

    fn crc(bytes: &[u8]) -> u32 {
        let mut c = !0u32;
        for &b in bytes {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 == 1 {
                    (c >> 1) ^ 0xEDB8_8320
                } else {
                    c >> 1
                };
            }
        }
        !c
    }

    fn sheet_err(r: Result<Strip, ManifestError>) -> bool {
        matches!(r, Err(ManifestError::Sheet(_)))
    }

    #[test]
    fn empty_first_frame_takes_the_next_as_base() {
        let m = tiny_manifest();
        let png_bytes = rgba(12, 32, &[(5, 3), (9, 1)]);
        let s = strip_from(&png_bytes, &m, MateState::Idle).unwrap();
        assert_eq!(s.dy, vec![0, 0, -2]);
        let blank = strip_from(&rgba(12, 32, &[]), &m, MateState::Idle).unwrap();
        assert_eq!(blank.dy, vec![0, 0, 0]);
    }

    #[test]
    fn manifest_that_does_not_fit_the_sheet_is_refused() {
        let m = tiny_manifest();
        assert!(sheet_err(strip_from(
            &rgba(8, 32, &[]),
            &m,
            MateState::Idle
        )));
        assert!(sheet_err(strip_from(
            &rgba(12, 16, &[]),
            &m,
            MateState::Surprised
        )));
        assert!(strip_from(&rgba(12, 16, &[]), &m, MateState::Idle).is_ok());
        let big = Manifest::bundled(Tier::S128).unwrap();
        assert!(sheet_err(strip(Tier::S32, &big, MateState::Idle)));
    }

    #[test]
    fn wide_sheets_are_refused_before_allocating() {
        let m = tiny_manifest();
        let wide = rgba(80_000, 32, &[]);
        assert!(sheet_err(strip_from(&wide, &m, MateState::Idle)));
    }

    #[test]
    fn palette_decodes_and_other_formats_are_refused() {
        let m = tiny_manifest();
        let grey = encode(
            12,
            32,
            png::ColorType::Grayscale,
            png::BitDepth::Eight,
            &[0; 12 * 32],
        );
        let palette = encode(
            12,
            32,
            png::ColorType::Indexed,
            png::BitDepth::Eight,
            &[0; 12 * 32],
        );
        let deep = encode(
            12,
            32,
            png::ColorType::Rgba,
            png::BitDepth::Sixteen,
            &[0; 12 * 32 * 8],
        );
        let opaque = strip_from(&palette, &m, MateState::Idle).unwrap();
        assert!(opaque.pixels.as_slice().iter().all(|p| p.a == 255));
        for (name, bytes) in [("grey", grey), ("deep", deep)] {
            let ty = reader(&bytes).unwrap().output_color_type();
            assert!(
                sheet_err(strip_from(&bytes, &m, MateState::Idle)),
                "{name} {ty:?}"
            );
        }
    }

    #[test]
    fn interlaced_and_truncated_sheets_are_refused() {
        let m = tiny_manifest();
        let mut laced = rgba(12, 32, &[]);
        laced[28] = 1;
        let sum = crc(&laced[12..29]);
        laced[29..33].copy_from_slice(&sum.to_be_bytes());
        assert!(reader(&laced).unwrap().info().interlaced);
        assert!(sheet_err(strip_from(&laced, &m, MateState::Idle)));
        let whole = rgba(12, 32, &[]);
        let cut = &whole[..45];
        assert!(sheet_err(strip_from(cut, &m, MateState::Surprised)));
    }

    #[test]
    fn broken_sheet_is_an_error() {
        assert!(matches!(
            dimensions(b"not a png"),
            Err(ManifestError::Sheet(_))
        ));
    }
}
