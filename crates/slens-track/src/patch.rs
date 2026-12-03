//! Finding the surroundings of the eyes again: in the other view, or in the next frame.
//!
//! The detector finds each eye with an error of a pixel or so, differently in each view and
//! frame. Comparing images directly gives differences in position, between the views (which
//! is what the distance depends on) and between frames, to a small fraction of a pixel.

use crate::{Face, HEIGHT, WIDTH};

/// Search range around the expected position, pixels.
const REACH: (i32, i32) = (14, 10);
/// Correlation below which two patches do not show the same thing.
const MATCH: f32 = 0.7;

/// One half of a frame.
#[derive(Clone, Copy)]
pub(crate) struct View<'a> {
    pub luma: &'a [u8],
    pub half: usize,
}

type Eyes = [[f32; 2]; 2];

/// Move the eyes of both views onto matching points. `None` if the views do not match.
pub(crate) fn align(luma: &[u8], faces: [Face; 2]) -> Option<[Face; 2]> {
    let [a, b] = [0, 1].map(|half| View { luma, half });
    // Match both ways and take the middle, so that both detections count.
    let (b_for_a, a_for_b) = std::thread::scope(|s| {
        let first = s.spawn(|| find_again(a, faces[0].eyes, b, faces[1].eyes));
        let second = find_again(b, faces[1].eyes, a, faces[0].eyes);
        (first.join().ok().flatten(), second)
    });
    let mut out = faces;
    out[0].eyes = blend(faces[0].eyes, a_for_b?, 0.5);
    out[1].eyes = blend(faces[1].eyes, b_for_a?, 0.5);
    Some(out)
}

/// `a` moved towards `b` by the fraction `t`.
pub(crate) fn blend(a: Eyes, b: Eyes, t: f32) -> Eyes {
    std::array::from_fn(|e| std::array::from_fn(|i| a[e][i] + t * (b[e][i] - a[e][i])))
}

/// Where the surroundings of the eyes at `from` are in `target`, near `guess`.
pub(crate) fn find_again(source: View, from: Eyes, target: View, guess: Eyes) -> Option<Eyes> {
    let apart = (from[1][0] - from[0][0]).hypot(from[1][1] - from[0][1]);
    let half = (
        (apart * 0.38).clamp(8.0, 40.0) as i32,
        (apart * 0.22).clamp(5.0, 24.0) as i32,
    );
    let templates = [patch(source, from[0], half)?, patch(source, from[1], half)?];
    let score = |eye: usize, dx: i32, dy: i32| -> Option<f32> {
        let at = [guess[eye][0] + dx as f32, guess[eye][1] + dy as f32];
        let p = patch(target, at, half)?;
        Some(p.iter().zip(&templates[eye]).map(|(a, b)| a * b).sum())
    };
    // Both eyes together first: one alone can be mistaken for an eyebrow. Every other pixel
    // is enough, as the surroundings of an eye are smooth.
    let mut best = (f32::MIN, 0, 0);
    for dy in (-REACH.1..=REACH.1).step_by(2) {
        for dx in (-REACH.0..=REACH.0).step_by(2) {
            if let (Some(a), Some(b)) = (score(0, dx, dy), score(1, dx, dy))
                && a + b > best.0
            {
                best = (a + b, dx, dy);
            }
        }
    }
    let mut out = guess;
    for (eye, found) in out.iter_mut().enumerate() {
        let (dx, dy) = climb(best.1, best.2, |x, y| score(eye, x, y))?;
        found[0] += dx;
        found[1] += dy;
    }
    Some(out)
}

/// Go to the nearest maximum, then to the top of a parabola through it and its neighbours.
fn climb(x: i32, y: i32, score: impl Fn(i32, i32) -> Option<f32>) -> Option<(f32, f32)> {
    let (mut top, mut x, mut y) = (score(x, y)?, x, y);
    for _ in 0..6 {
        let mut next = (top, x, y);
        for (nx, ny) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
            .into_iter()
            .chain([
                (x - 1, y - 1),
                (x + 1, y - 1),
                (x - 1, y + 1),
                (x + 1, y + 1),
            ])
        {
            let s = score(nx, ny)?;
            if s > next.0 {
                next = (s, nx, ny);
            }
        }
        if next.0 == top {
            if top < MATCH {
                return None;
            }
            let peak = |before: f32, after: f32| {
                let curve = before - 2.0 * top + after;
                if curve < 0.0 {
                    (0.5 * (before - after) / curve).clamp(-0.5, 0.5)
                } else {
                    0.0
                }
            };
            return Some((
                x as f32 + peak(score(x - 1, y)?, score(x + 1, y)?),
                y as f32 + peak(score(x, y - 1)?, score(x, y + 1)?),
            ));
        }
        (top, x, y) = next;
    }
    None
}

/// The image around a point with mean 0 and length 1, so that brightness and contrast do
/// not matter.
fn patch(view: View, at: [f32; 2], (hw, hh): (i32, i32)) -> Option<Vec<f32>> {
    let mut p = Vec::with_capacity(((2 * hw + 1) * (2 * hh + 1)) as usize);
    // One test for the corners instead of one per pixel.
    let (left, top) = (at[0] - hw as f32, at[1] - hh as f32);
    if !inside(left, top) || !inside(at[0] + hw as f32, at[1] + hh as f32) {
        return None;
    }
    let (ix, iy) = (left as usize, top as usize);
    let (fx, fy) = (left - ix as f32, top - iy as f32);
    let weights = [
        (1.0 - fx) * (1.0 - fy),
        fx * (1.0 - fy),
        (1.0 - fx) * fy,
        fx * fy,
    ];
    let width = 2 * hw as usize + 1;
    for y in 0..2 * hh as usize + 1 {
        let start = (iy + y) * 2 * WIDTH + view.half * WIDTH + ix;
        let (above, below) = (
            &view.luma[start..start + width + 1],
            &view.luma[start + 2 * WIDTH..start + 2 * WIDTH + width + 1],
        );
        p.extend((0..width).map(|x| {
            f32::from(above[x]) * weights[0]
                + f32::from(above[x + 1]) * weights[1]
                + f32::from(below[x]) * weights[2]
                + f32::from(below[x + 1]) * weights[3]
        }));
    }
    let mean = p.iter().sum::<f32>() / p.len() as f32;
    p.iter_mut().for_each(|v| *v -= mean);
    let length = p.iter().map(|v| v * v).sum::<f32>().sqrt();
    if length < 1.0 {
        return None;
    }
    p.iter_mut().for_each(|v| *v /= length);
    Some(p)
}

fn inside(x: f32, y: f32) -> bool {
    x >= 0.0 && y >= 0.0 && x < (WIDTH - 1) as f32 && y < (HEIGHT - 1) as f32
}

/// Brightness between pixels; `None` outside the view.
pub(crate) fn sample(view: View, x: f32, y: f32) -> Option<f32> {
    if !inside(x, y) {
        return None;
    }
    let (ix, iy) = (x as usize, y as usize);
    let (fx, fy) = (x - ix as f32, y - iy as f32);
    let i = iy * 2 * WIDTH + view.half * WIDTH + ix;
    let at = |i: usize| f32::from(view.luma[i]);
    let row = |i: usize| at(i) * (1.0 - fx) + at(i + 1) * fx;
    Some(row(i) * (1.0 - fy) + row(i + 2 * WIDTH) * fy)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same smooth texture in both views, the second one displaced by (-70.3, 2.6).
    #[test]
    fn finds_subpixel_displacement() {
        let texture = |x: f32, y: f32| {
            128.0
                + 40.0 * (x * 0.21).sin() * (y * 0.17).cos()
                + 40.0 * (x * 0.07 + y * 0.11).sin()
                + 30.0 * (x * 0.13 - y * 0.23).cos()
        };
        let mut luma = vec![0; 2 * WIDTH * HEIGHT];
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (fx, fy) = (x as f32, y as f32);
                luma[y * 2 * WIDTH + x] = texture(fx, fy) as u8;
                // Darker, as two sensors never agree.
                luma[y * 2 * WIDTH + WIDTH + x] = (texture(fx + 70.3, fy - 2.6) * 0.7) as u8;
            }
        }
        let face = |eyes| Face {
            score: 1.0,
            area: [0.0; 4],
            eyes,
        };
        // Detections off by a pixel or two in different directions.
        let faces = [
            face([[300.0, 200.0], [350.0, 201.0]]),
            face([[231.2, 201.1], [278.4, 205.0]]),
        ];
        let [a, b] = align(&luma, faces).unwrap();
        for i in 0..2 {
            assert!(
                (b.eyes[i][0] - a.eyes[i][0] + 70.3).abs() < 0.1,
                "{a:?} {b:?}"
            );
            assert!(
                (b.eyes[i][1] - a.eyes[i][1] - 2.6).abs() < 0.1,
                "{a:?} {b:?}"
            );
        }
        let flat = vec![90; 2 * WIDTH * HEIGHT];
        assert!(align(&flat, faces).is_none());
    }
}
