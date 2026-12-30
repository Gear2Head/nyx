//! Finds the largest face (YuNet, MIT) and turns it into an embedding (SFace, Apache-2.0).

use std::path::Path;

use image::{RgbImage, imageops};
use tract_onnx::prelude::*;

/// YuNet's fixed input side.
const SIDE: u32 = 640;
const CROP: u32 = 112;
const MIN_SCORE: f32 = 0.8;
/// Where the eyes, nose and mouth corners sit in the crop SFace was trained on.
const TEMPLATE: [(f32, f32); 5] = [
    (38.2946, 51.6963),
    (73.5318, 51.5014),
    (56.0252, 71.7366),
    (41.5493, 92.3655),
    (70.7299, 92.2041),
];

type Model = SimplePlan<TypedFact, Box<dyn TypedOp>, Graph<TypedFact, Box<dyn TypedOp>>>;

pub struct Faces {
    detector: Model,
    recognizer: Model,
}

fn load(path: &Path, side: u32) -> TractResult<Model> {
    let side = side as usize;
    onnx()
        .model_for_path(path)?
        .with_input_fact(0, f32::fact([1, 3, side, side]).into())?
        .into_optimized()?
        .into_runnable()
}

/// BGR or RGB planes of 0..255, as both models take them.
fn tensor(picture: &RgbImage, order: [usize; 3]) -> Tensor {
    let (w, h) = picture.dimensions();
    tract_ndarray::Array4::from_shape_fn((1, 3, h as usize, w as usize), |(_, c, y, x)| {
        f32::from(picture.get_pixel(x as u32, y as u32).0[order[c]])
    })
    .into()
}

/// The turn, scale and shift that bring `from` nearest to [`TEMPLATE`]: `[a, b, tx, ty]` of
/// `x' = a*x - b*y + tx`, `y' = b*x + a*y + ty`.
fn similarity(from: &[(f32, f32); 5]) -> Option<[f32; 4]> {
    let mean = |points: &[(f32, f32); 5]| {
        let sum = points
            .iter()
            .fold((0.0, 0.0), |s, p| (s.0 + p.0, s.1 + p.1));
        (sum.0 / 5.0, sum.1 / 5.0)
    };
    let (m, n) = (mean(from), mean(&TEMPLATE));
    let (mut a, mut b, mut length) = (0.0, 0.0, 0.0);
    for (p, q) in from.iter().zip(&TEMPLATE) {
        let (x, y, u, v) = (p.0 - m.0, p.1 - m.1, q.0 - n.0, q.1 - n.1);
        a += x * u + y * v;
        b += x * v - y * u;
        length += x * x + y * y;
    }
    if length <= f32::EPSILON {
        return None;
    }
    let (a, b) = (a / length, b / length);
    Some([a, b, n.0 - a * m.0 + b * m.1, n.1 - b * m.0 - a * m.1])
}

fn align(picture: &RgbImage, points: &[(f32, f32); 5]) -> Option<RgbImage> {
    let [a, b, tx, ty] = similarity(points)?;
    let scale = a * a + b * b;
    if scale <= f32::EPSILON {
        return None;
    }
    let (w, h) = picture.dimensions();
    Some(RgbImage::from_fn(CROP, CROP, |u, v| {
        let (du, dv) = (u as f32 - tx, v as f32 - ty);
        let x = ((a * du + b * dv) / scale).clamp(0.0, (w - 1) as f32);
        let y = ((a * dv - b * du) / scale).clamp(0.0, (h - 1) as f32);
        imageops::interpolate_bilinear(picture, x, y).unwrap_or(image::Rgb([0; 3]))
    }))
}

/// The area and the five points of the `i`th box the detector gave for `stride`; `None` when its
/// output is shorter than that or no number.
fn boxed(boxes: &[f32], points: &[f32], i: usize, stride: u32) -> Option<(f32, [(f32, f32); 5])> {
    let columns = (SIDE / stride) as usize;
    let stride = stride as f32;
    let size = boxes.get(i * 4 + 2..i * 4 + 4)?;
    let points = points.get(i * 10..i * 10 + 10)?;
    let area = (size[0] + size[1]).exp() * stride * stride;
    let (column, row) = ((i % columns) as f32, (i / columns) as f32);
    let found = std::array::from_fn(|k| {
        (
            (points[2 * k] + column) * stride,
            (points[2 * k + 1] + row) * stride,
        )
    });
    (area.is_finite() && points.iter().all(|p| p.is_finite())).then_some((area, found))
}

impl Faces {
    pub fn load(detector: &Path, recognizer: &Path) -> Result<Self, String> {
        Ok(Self {
            detector: load(detector, SIDE).map_err(|e| e.to_string())?,
            recognizer: load(recognizer, CROP).map_err(|e| e.to_string())?,
        })
    }

    /// The five points of the largest face, in `picture`'s pixels.
    fn find(&self, picture: &RgbImage) -> TractResult<Option<[(f32, f32); 5]>> {
        let (w, h) = picture.dimensions();
        let scale = (SIDE as f32 / w.max(h) as f32).min(1.0);
        let small = imageops::resize(
            picture,
            ((w as f32 * scale) as u32).max(1),
            ((h as f32 * scale) as u32).max(1),
            imageops::FilterType::Triangle,
        );
        let mut input = RgbImage::new(SIDE, SIDE);
        imageops::replace(&mut input, &small, 0, 0);
        let outputs = self.detector.run(tvec!(tensor(&input, [2, 1, 0]).into()))?;
        let named = |name: String| -> TractResult<&[f32]> {
            let at = self
                .detector
                .model()
                .output_outlets()?
                .iter()
                .position(|o| {
                    self.detector.model().outlet_label(*o) == Some(name.as_str())
                        || self.detector.model().node(o.node).name == name
                });
            match at {
                Some(at) if at < outputs.len() => outputs[at].as_slice::<f32>(),
                _ => Err(TractError::msg(format!("no output {name}"))),
            }
        };
        let mut best: Option<(f32, [(f32, f32); 5])> = None;
        for stride in [8, 16, 32] {
            let cls = named(format!("cls_{stride}"))?;
            let obj = named(format!("obj_{stride}"))?;
            let boxes = named(format!("bbox_{stride}"))?;
            let kps = named(format!("kps_{stride}"))?;
            for (i, (cls, obj)) in cls.iter().zip(obj).enumerate() {
                if (cls.clamp(0.0, 1.0) * obj.clamp(0.0, 1.0)).sqrt() < MIN_SCORE {
                    continue;
                }
                let (area, points) = boxed(boxes, kps, i, stride)
                    .ok_or_else(|| TractError::msg("broken detector output"))?;
                if best.is_none_or(|(largest, _)| largest < area) {
                    best = Some((area, points.map(|(x, y)| (x / scale, y / scale))));
                }
            }
        }
        Ok(best.map(|(_, points)| points))
    }

    /// `None` when no face is there.
    pub fn embed(&self, picture: &RgbImage) -> Result<Option<Vec<f32>>, String> {
        let run = || -> TractResult<Option<Vec<f32>>> {
            if picture.width() == 0 || picture.height() == 0 {
                return Ok(None);
            }
            let Some(crop) = self.find(picture)?.and_then(|p| align(picture, &p)) else {
                return Ok(None);
            };
            let outputs = self
                .recognizer
                .run(tvec!(tensor(&crop, [0, 1, 2]).into()))?;
            let face = outputs
                .first()
                .ok_or_else(|| TractError::msg("no recognizer output"))?
                .as_slice::<f32>()?;
            // Compared with it, no number is neither the owner's face nor another one.
            if !face.iter().all(|x| x.is_finite()) {
                return Err(TractError::msg("broken recognizer output"));
            }
            Ok(Some(face.to_vec()))
        };
        run().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_already_in_place_stay_and_moved_ones_come_back() {
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        let [a, b, tx, ty] = similarity(&TEMPLATE).unwrap();
        assert!(close(a, 1.0) && close(b, 0.0) && close(tx, 0.0) && close(ty, 0.0));
        let moved = TEMPLATE.map(|(x, y)| (2.0 * x + 30.0, 2.0 * y + 10.0));
        let [a, b, tx, ty] = similarity(&moved).unwrap();
        assert!(close(a, 0.5) && close(b, 0.0) && close(tx, -15.0) && close(ty, -5.0));
        assert_eq!(similarity(&[(1.0, 1.0); 5]), None);
    }

    #[test]
    fn a_short_or_broken_output_is_no_face() {
        let (boxes, points) = (vec![0.0; 8], vec![1.0; 20]);
        let (area, found) = boxed(&boxes, &points, 1, 8).unwrap();
        assert_eq!((area, found[0]), (64.0, (16.0, 8.0)));
        assert_eq!(boxed(&boxes, &points, 2, 8), None);
        assert_eq!(boxed(&boxes, &points[..19], 1, 8), None);
        assert_eq!(boxed(&boxes, &[f32::NAN; 20], 1, 8), None);
    }

    /// Needs the two models and a picture with one face: set `NYX_FACE_TEST` to a folder with
    /// `yunet.onnx`, `sface.onnx` and `face.png`.
    #[test]
    #[ignore = "needs downloaded models"]
    fn a_face_is_found_and_is_itself() {
        let dir = std::path::PathBuf::from(std::env::var_os("NYX_FACE_TEST").unwrap());
        let faces = Faces::load(&dir.join("yunet.onnx"), &dir.join("sface.onnx")).unwrap();
        let picture = image::open(dir.join("face.png")).unwrap().to_rgb8();
        let whole = faces.embed(&picture).unwrap().expect("a face");
        let mirrored = imageops::flip_horizontal(&picture);
        let mirrored = faces.embed(&mirrored).unwrap().expect("a face");
        let score = crate::cosine(&whole, &mirrored);
        assert!(score > crate::decide::FACE_SAME, "{score}");
        assert_eq!(faces.embed(&RgbImage::new(320, 240)).unwrap(), None);
    }
}
