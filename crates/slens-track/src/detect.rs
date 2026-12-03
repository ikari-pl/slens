//! Face and eye detection with YuNet (Shiqi Yu, MIT, see `models/LICENSE.yunet`).

use crate::{Error, HEIGHT, Result, WIDTH};
use tract_onnx::prelude::*;

const MODEL: &[u8] = include_bytes!("../models/face_detection_yunet_2026may.onnx");
const MIN_SCORE: f32 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    pub score: f32,
    /// Pixels: left, top, width, height.
    pub area: [f32; 4],
    /// Eye centres in pixels, the one further left in the image first.
    pub eyes: [[f32; 2]; 2],
}

pub struct Detector(Arc<TypedRunnableModel>);

impl Detector {
    pub fn new() -> Result<Self> {
        tract_onnx::onnx()
            .model_for_read(&mut std::io::Cursor::new(MODEL))
            .and_then(|m| m.with_input_fact(0, f32::fact([1, 3, HEIGHT, WIDTH]).into()))
            .and_then(|m| m.into_optimized())
            .and_then(|m| m.into_runnable())
            .map(Self)
            .map_err(|e| Error::Detect(e.to_string()))
    }

    /// The largest face in each half of a frame.
    pub fn find(&self, luma: &[u8]) -> Result<[Option<Face>; 2]> {
        std::thread::scope(|s| {
            let left = s.spawn(|| self.find_in_view(luma, 0));
            let right = self.find_in_view(luma, 1)?;
            let left = left
                .join()
                .map_err(|_| Error::Detect("a detection thread panicked".into()))??;
            Ok([left, right])
        })
    }

    fn find_in_view(&self, luma: &[u8], view: usize) -> Result<Option<Face>> {
        // The model wants blue, green, red from 0 to 255; the camera has brightness only.
        let input = tract_ndarray::Array4::from_shape_fn((1, 3, HEIGHT, WIDTH), |(_, _, y, x)| {
            f32::from(luma[y * 2 * WIDTH + view * WIDTH + x])
        });
        let outputs = self
            .0
            .run(tvec!(input.into_tensor().into()))
            .map_err(|e| Error::Detect(e.to_string()))?;
        let views = outputs
            .iter()
            .map(|o| o.try_as_plain_ram())
            .collect::<TractResult<Vec<_>>>()
            .map_err(|e| Error::Detect(e.to_string()))?;
        let slices = views
            .iter()
            .map(|v| v.as_slice::<f32>())
            .collect::<TractResult<Vec<_>>>()
            .map_err(|e| Error::Detect(e.to_string()))?;
        Ok(decode(&slices))
    }
}

/// Outputs are class, objectness, box and landmarks, each for strides 8, 16 and 32.
fn decode(outputs: &[&[f32]]) -> Option<Face> {
    let mut best: Option<Face> = None;
    for (i, stride) in [8usize, 16, 32].into_iter().enumerate() {
        let columns = WIDTH / stride;
        let (class, object) = (outputs[i], outputs[3 + i]);
        let (area, points) = (outputs[6 + i], outputs[9 + i]);
        for cell in 0..class.len() {
            let score = (class[cell].clamp(0.0, 1.0) * object[cell].clamp(0.0, 1.0)).sqrt();
            if score < MIN_SCORE {
                continue;
            }
            let s = stride as f32;
            let (column, row) = ((cell % columns) as f32, (cell / columns) as f32);
            let a = &area[cell * 4..][..4];
            let (w, h) = (a[2].exp() * s, a[3].exp() * s);
            let p = &points[cell * 10..][..4];
            let eye = |i: usize| [(column + p[i * 2]) * s, (row + p[i * 2 + 1]) * s];
            let face = Face {
                score,
                area: [
                    (column + a[0]) * s - w / 2.0,
                    (row + a[1]) * s - h / 2.0,
                    w,
                    h,
                ],
                eyes: [eye(0), eye(1)],
            };
            // Overlapping hits on one face differ a little in size: prefer clearly larger
            // faces, and among similar ones the surest hit.
            let better = best.is_none_or(|b| {
                let ratio = w / b.area[2];
                ratio > 1.3 || (ratio > 1.0 / 1.3 && score > b.score)
            });
            if better {
                best = Some(face);
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_grid() {
        let cells = [4800, 1200, 300];
        let mut out: Vec<Vec<f32>> = [1, 1, 4, 10]
            .iter()
            .flat_map(|n| cells.map(|c| vec![0.0; c * n]))
            .collect();
        // Stride 16: column 10, row 5.
        let cell = 5 * 40 + 10;
        out[1][cell] = 0.9;
        out[4][cell] = 0.9;
        out[7][cell * 4..][..4].copy_from_slice(&[0.5, 0.5, 2.0, 2.0]);
        out[10][cell * 10..][..4].copy_from_slice(&[-1.0, 0.25, 2.0, 0.5]);
        let slices: Vec<&[f32]> = out.iter().map(Vec::as_slice).collect();
        let f = decode(&slices).unwrap();
        assert!((f.score - 0.9).abs() < 1e-5);
        assert_eq!(f.eyes, [[144.0, 84.0], [192.0, 88.0]]);
        assert!((f.area[2] - 16.0 * 2f32.exp()).abs() < 1e-3);
    }

    #[test]
    fn finds_nothing_in_an_empty_room() {
        let d = Detector::new().unwrap();
        assert_eq!(d.find(&vec![90; 2 * WIDTH * HEIGHT]).unwrap(), [None, None]);
    }
}
