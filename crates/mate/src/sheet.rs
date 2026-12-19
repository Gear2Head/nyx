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

fn top(pixels: &SharedPixelBuffer<Rgba8Pixel>, x0: u32, w: u32) -> Option<u32> {
    let px = pixels.as_slice();
    (0..pixels.height())
        .find(|&y| (x0..x0 + w).any(|x| px[(y * pixels.width() + x) as usize].a == 255))
}

pub fn strip(tier: Tier, manifest: &Manifest, state: MateState) -> Result<Strip, ManifestError> {
    let mut r = reader(tier.png())?;
    if r.info().interlaced || r.output_color_type() != (png::ColorType::Rgba, png::BitDepth::Eight)
    {
        return Err(sheet_error(
            "the sheet must be 8-bit RGBA without interlace",
        ));
    }
    let (w, h) = (r.info().width, manifest.frame_h());
    let first = manifest.clip(state).row() * h;
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    let line = w as usize * 4;
    let out = buf.make_mut_bytes();
    for y in 0..first + h {
        let row = r
            .next_row()
            .map_err(sheet_error)?
            .ok_or_else(|| sheet_error("the sheet ends early"))?;
        if y >= first {
            let at = (y - first) as usize * line;
            out[at..at + line].copy_from_slice(&row.data()[..line]);
        }
    }
    let fw = manifest.frame_w();
    let base = top(&buf, 0, fw);
    let dy = (0..manifest.clip(state).frames())
        .map(|f| match (top(&buf, f * fw, fw), base) {
            (Some(t), Some(b)) => t as i32 - b as i32,
            _ => 0,
        })
        .collect();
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
        let strip_bytes = strip(Tier::S128, &m, MateState::Idle)
            .unwrap()
            .pixels
            .as_bytes()
            .len();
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

    #[test]
    fn broken_sheet_is_an_error() {
        assert!(matches!(
            dimensions(b"not a png"),
            Err(ManifestError::Sheet(_))
        ));
    }
}
