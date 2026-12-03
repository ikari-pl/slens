//! From eye pixels in the two views to centimetres from the screen centre.

use crate::Face;
use slens_core::calibration::CameraGeometry;

/// The viewer's eyes: cm from the screen centre, right, up and out towards the viewer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    /// Midpoint between the eyes.
    pub eyes: [f64; 3],
    /// Distance between the eyes, cm. Far from 6 to 7 means a bad measurement.
    pub apart: f64,
    /// How far the two camera rays miss each other, mm; the worse of the two eyes.
    pub miss: f64,
}

/// Triangulate both eyes.
pub fn locate(geometry: &CameraGeometry, faces: [Face; 2]) -> Position {
    let eye = |i: usize| {
        let pixel = |view: usize| faces[view].eyes[i].map(f64::from);
        let (point, miss) = triangulate(geometry, pixel(0), pixel(1));
        (to_screen(geometry, point), miss)
    };
    let ((a, miss_a), (b, miss_b)) = (eye(0), eye(1));
    Position {
        eyes: std::array::from_fn(|i| (a[i] + b[i]) / 2.0),
        apart: (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt(),
        miss: miss_a.max(miss_b),
    }
}

type V3 = [f64; 3];

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Rotation matrix of a rotation vector.
fn rotation(r: V3) -> [V3; 3] {
    let angle = dot(r, r).sqrt();
    if angle < 1e-12 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    let k = r.map(|v| v / angle);
    let (s, c) = angle.sin_cos();
    let cross = [[0.0, -k[2], k[1]], [k[2], 0.0, -k[0]], [-k[1], k[0], 0.0]];
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            f64::from(u8::from(i == j)) * c + (1.0 - c) * k[i] * k[j] + s * cross[i][j]
        })
    })
}

/// Pixel to a point on the plane at distance 1, with the lens distortion removed.
fn undistort(pixel: [f64; 2], k: [f64; 4], d: [f64; 8]) -> [f64; 2] {
    let (x0, y0) = ((pixel[0] - k[2]) / k[0], (pixel[1] - k[3]) / k[1]);
    let (mut x, mut y) = (x0, y0);
    for _ in 0..20 {
        let r = x * x + y * y;
        let inverse =
            (1.0 + ((d[7] * r + d[6]) * r + d[5]) * r) / (1.0 + ((d[4] * r + d[1]) * r + d[0]) * r);
        let dx = 2.0 * d[2] * x * y + d[3] * (r + 2.0 * x * x);
        let dy = d[2] * (r + 2.0 * y * y) + 2.0 * d[3] * x * y;
        (x, y) = ((x0 - dx) * inverse, (y0 - dy) * inverse);
    }
    [x, y]
}

/// The point closest to both rays in view 1's coordinates (mm), and their distance there.
fn triangulate(g: &CameraGeometry, p1: [f64; 2], p2: [f64; 2]) -> (V3, f64) {
    let a = undistort(p1, g.intrinsics[0], g.distortion[0]);
    let b = undistort(p2, g.intrinsics[1], g.distortion[1]);
    // x2 = R x1 + t, so view 2 sits at -R'(t) and its directions turn with R'.
    let r = rotation(g.rotation);
    let back = |v: V3| -> V3 { std::array::from_fn(|i| (0..3).map(|j| r[j][i] * v[j]).sum()) };
    let u = [a[0], a[1], 1.0];
    let v = back([b[0], b[1], 1.0]);
    let origin = back(g.translation_mm.map(|t| -t));
    let (uu, vv, uv) = (dot(u, u), dot(v, v), dot(u, v));
    let (uo, vo) = (dot(u, origin), dot(v, origin));
    let denominator = uu * vv - uv * uv;
    let s = (uo * vv - vo * uv) / denominator;
    let t = (uo * uv - vo * uu) / denominator;
    let p = u.map(|c| c * s);
    let q: V3 = std::array::from_fn(|i| origin[i] + v[i] * t);
    let gap: V3 = std::array::from_fn(|i| p[i] - q[i]);
    (
        std::array::from_fn(|i| (p[i] + q[i]) / 2.0),
        dot(gap, gap).sqrt(),
    )
}

/// View 1 coordinates (mm) to screen coordinates (cm), after `DisplayTransform.swift` in
/// <https://github.com/Fulviuus/macdissey-3d> (MIT, Copyright (c) 2026 Fulviuus; the licence
/// text is in `slens-core/src/auth.rs`).
fn to_screen(g: &CameraGeometry, mm: V3) -> V3 {
    let p = mm.map(|v| v / 10.0);
    let t = g.to_screen_cm;
    let [ax, ay, az] = g.to_screen_degrees.map(f64::to_radians);
    let (sx, cx) = ax.sin_cos();
    let (sy, cy) = ay.sin_cos();
    let (sz, cz) = (az + std::f64::consts::PI).sin_cos();
    let y = t[1] / cy + p[1];
    let z1 = p[2] * cy + sy * y;
    let y1 = cy * y - p[2] * sy;
    let (st, ct) = (sx / cx * cy).atan().sin_cos();
    let x1 = p[0] + t[0] / cx;
    let x2 = ct * x1 - st * z1;
    [
        x2 * cz + sz * y1,
        cz * y1 - x2 * sz,
        ct * z1 + t[2] + st * x1,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: CameraGeometry = CameraGeometry {
        intrinsics: [[478.0, 479.0, 317.0, 232.0], [477.0, 478.0, 320.0, 238.0]],
        distortion: [
            [0.13, -0.21, -0.001, 0.002, 0.14, 0.0, 0.0, 0.0],
            [0.13, -0.23, 0.001, 0.002, 0.15, 0.0, 0.0, 0.0],
        ],
        rotation: [-0.002, -0.004, 0.005],
        translation_mm: [120.0, -1.1, -0.7],
        to_screen_cm: [6.0, -18.0, -5.0],
        to_screen_degrees: [0.0, -14.0, 0.0],
    };

    /// The forward camera model, written separately from `undistort`.
    fn project(p: V3, k: [f64; 4], d: [f64; 8]) -> [f64; 2] {
        let (x, y) = (p[0] / p[2], p[1] / p[2]);
        let r = x * x + y * y;
        let radial = (1.0 + d[0] * r + d[1] * r * r + d[4] * r * r * r)
            / (1.0 + d[5] * r + d[6] * r * r + d[7] * r * r * r);
        let xd = x * radial + 2.0 * d[2] * x * y + d[3] * (r + 2.0 * x * x);
        let yd = y * radial + d[2] * (r + 2.0 * y * y) + 2.0 * d[3] * x * y;
        [k[0] * xd + k[2], k[1] * yd + k[3]]
    }

    #[test]
    fn triangulation_undoes_projection() {
        let r = rotation(G.rotation);
        for p in [
            [0.0, 0.0, 700.0],
            [-250.0, 120.0, 550.0],
            [180.0, -150.0, 900.0],
        ] {
            let second: V3 = std::array::from_fn(|i| dot(r[i], p) + G.translation_mm[i]);
            let (found, miss) = triangulate(
                &G,
                project(p, G.intrinsics[0], G.distortion[0]),
                project(second, G.intrinsics[1], G.distortion[1]),
            );
            for i in 0..3 {
                assert!((found[i] - p[i]).abs() < 0.01, "{found:?} vs {p:?}");
            }
            assert!(miss < 0.01);
        }
    }

    /// A camera 18 cm above the screen centre, 6 cm to one side, tilted down by 14 degrees.
    #[test]
    fn screen_coordinates_by_hand() {
        // On the camera's axis the point only drops by the tilt.
        let (s, c) = 14f64.to_radians().sin_cos();
        let [x, y, z] = to_screen(&G, [0.0, 0.0, 600.0]);
        assert!((x + 6.0).abs() < 1e-9, "{x}");
        assert!((y - (18.0 - 60.0 * s)).abs() < 1e-9, "{y}");
        assert!((z - (60.0 * c + 18.0 * s / c - 5.0)).abs() < 1e-9, "{z}");
        // Right in the camera image is the viewer's left, down is down.
        let [x2, y2, _] = to_screen(&G, [100.0, 100.0, 600.0]);
        assert!(x2 < x && y2 < y);
    }
}
