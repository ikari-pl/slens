//! Face and eye detection with YuNet (Shiqi Yu, MIT, see `models/LICENSE.yunet`).

use crate::patch::{self, View};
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

/// Size of the crop used once a face is known, and where in it the face goes. Keeping the
/// face in the same place and at the same size makes the model's grid-dependent error the
/// same in every frame.
const CROP: (usize, usize) = (320, 256);
const CROP_EYES: f32 = 60.0;
/// Eye distance in pixels per pixel of displacement between the views: about 6.6 cm between
/// the eyes over 12 cm between the cameras. Sizing the crop by the detected eye distance
/// instead would feed the model's own error back to it.
const EYES_PER_DISPARITY: f32 = 0.55;
/// A quarter of the cell size that matters for a face this big, in crop pixels.
const SHIFT: f32 = 4.0;

/// Share of the difference between detected and followed position that goes into each
/// frame: following is precise but drifts, detection jumps but does not drift.
const CORRECTION: f32 = 0.3;

pub struct Detector {
    whole: Arc<TypedRunnableModel>,
    crop: Arc<TypedRunnableModel>,
    last: Option<Last>,
}

/// The previous frame, the faces in it, and how far their eyes moved to get there.
struct Last {
    luma: Vec<u8>,
    faces: [Face; 2],
    moved: [[f32; 2]; 2],
}

impl Last {
    fn apart(&self) -> f32 {
        let middle = |f: &Face| (f.eyes[0][0] + f.eyes[1][0]) / 2.0;
        (middle(&self.faces[1]) - middle(&self.faces[0])) * EYES_PER_DISPARITY
    }
}

fn apart(f: &Face) -> f32 {
    let [a, b] = f.eyes;
    (b[0] - a[0]).hypot(b[1] - a[1])
}

impl Detector {
    pub fn new() -> Result<Self> {
        Ok(Self {
            whole: load(WIDTH, HEIGHT)?,
            crop: load(CROP.0, CROP.1)?,
            last: None,
        })
    }

    /// The same face in both halves of a frame, its eyes on matching points.
    pub fn find(&mut self, luma: &[u8]) -> Result<Option<[Face; 2]>> {
        let last = self.last.take();
        let this = &*self;
        let found = std::thread::scope(|s| {
            let left = s.spawn(|| this.find_in_view(luma, 0, last.as_ref()));
            let right = this.find_in_view(luma, 1, last.as_ref())?;
            let left = left
                .join()
                .map_err(|_| Error::Detect("a detection thread panicked".into()))??;
            Ok::<_, Error>(left.zip(right))
        })?;
        let Some(faces) = found.and_then(|(a, b)| patch::align(luma, [a, b])) else {
            return Ok(None);
        };
        let moved = last.map_or([[0.0; 2]; 2], |l| {
            std::array::from_fn(|v| {
                std::array::from_fn(|i| faces[v].eyes[0][i] - l.faces[v].eyes[0][i])
            })
        });
        self.last = Some(Last {
            luma: luma.to_vec(),
            faces,
            moved,
        });
        Ok(Some(faces))
    }

    fn find_in_view(&self, luma: &[u8], half: usize, last: Option<&Last>) -> Result<Option<Face>> {
        let view = View { luma, half };
        let followed = last.and_then(|l| {
            let before = View {
                luma: &l.luma,
                half,
            };
            let [dx, dy] = l.moved[half];
            let face = l.faces[half];
            let guess = face.eyes.map(|[x, y]| [x + dx, y + dy]);
            let eyes = patch::find_again(before, face.eyes, view, guess)?;
            Some(Face { eyes, ..face })
        });
        let near = match followed {
            Some(f) => Some(f),
            None => {
                let pixel = |x, y| f32::from(luma[y * 2 * WIDTH + half * WIDTH + x]);
                match run(&self.whole, WIDTH, HEIGHT, pixel)? {
                    Some(f) => self.find_in_crop(view, f, apart(&f), 0.0)?,
                    None => None,
                }
            }
        };
        let Some(near) = near else { return Ok(None) };
        let size = match (followed, last) {
            (Some(_), Some(l)) => l.apart(),
            _ => apart(&near),
        };
        // Twice, half a grid cell apart: the model's error follows its grid, so the average
        // of the two has less of it.
        let (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| self.find_in_crop(view, near, size, -SHIFT));
            let b = self.find_in_crop(view, near, size, SHIFT);
            (a.join(), b)
        });
        let a = a.map_err(|_| Error::Detect("a detection thread panicked".into()))??;
        let (Some(a), Some(b)) = (a, b?) else {
            return Ok(None);
        };
        let detected = patch::blend(a.eyes, b.eyes, 0.5);
        Ok(Some(Face {
            score: a.score.min(b.score),
            area: std::array::from_fn(|i| (a.area[i] + b.area[i]) / 2.0),
            eyes: match followed {
                Some(f) => patch::blend(f.eyes, detected, CORRECTION),
                None => detected,
            },
        }))
    }

    /// `apart` is the eye distance in pixels that the crop is sized for.
    fn find_in_crop(&self, view: View, near: Face, apart: f32, shift: f32) -> Result<Option<Face>> {
        let [a, b] = near.eyes;
        if !(8.0..400.0).contains(&apart) {
            return Ok(None);
        }
        let scale = apart / CROP_EYES;
        let left = (a[0] + b[0]) / 2.0 - (CROP.0 as f32 / 2.0 + shift) * scale;
        let top = (a[1] + b[1]) / 2.0 - (CROP.1 as f32 * 0.4 + shift) * scale;
        let found = run(&self.crop, CROP.0, CROP.1, |x, y| {
            let (x, y) = (left + x as f32 * scale, top + y as f32 * scale);
            patch::sample(view, x, y).unwrap_or(0.0)
        })?;
        Ok(found.map(|f| Face {
            score: f.score,
            area: [
                left + f.area[0] * scale,
                top + f.area[1] * scale,
                f.area[2] * scale,
                f.area[3] * scale,
            ],
            eyes: f.eyes.map(|[x, y]| [left + x * scale, top + y * scale]),
        }))
    }
}

fn load(width: usize, height: usize) -> Result<Arc<TypedRunnableModel>> {
    tract_onnx::onnx()
        .model_for_read(&mut std::io::Cursor::new(MODEL))
        .and_then(|m| m.with_input_fact(0, f32::fact([1, 3, height, width]).into()))
        .and_then(|m| m.into_optimized())
        .and_then(|m| m.into_runnable())
        .map_err(|e| Error::Detect(e.to_string()))
}

fn run(
    model: &Arc<TypedRunnableModel>,
    width: usize,
    height: usize,
    pixel: impl Fn(usize, usize) -> f32,
) -> Result<Option<Face>> {
    // The model wants blue, green, red from 0 to 255; the camera has brightness only.
    let mut plane = Vec::with_capacity(width * height);
    for y in 0..height {
        plane.extend((0..width).map(|x| pixel(x, y)));
    }
    let input = Tensor::from_shape(&[1, 3, height, width], &plane.repeat(3));
    let outputs = input
        .and_then(|i| model.run(tvec!(i.into())))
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
    Ok(decode(&slices, width))
}

/// Outputs are class, objectness, box and landmarks, each for strides 8, 16 and 32.
fn decode(outputs: &[&[f32]], width: usize) -> Option<Face> {
    let mut best: Option<Face> = None;
    for (i, stride) in [8usize, 16, 32].into_iter().enumerate() {
        let columns = width / stride;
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
        let f = decode(&slices, WIDTH).unwrap();
        assert!((f.score - 0.9).abs() < 1e-5);
        assert_eq!(f.eyes, [[144.0, 84.0], [192.0, 88.0]]);
        assert!((f.area[2] - 16.0 * 2f32.exp()).abs() < 1e-3);
    }

    #[test]
    fn finds_nothing_in_an_empty_room() {
        let mut d = Detector::new().unwrap();
        assert_eq!(d.find(&vec![90; 2 * WIDTH * HEIGHT]).unwrap(), None);
    }
}
