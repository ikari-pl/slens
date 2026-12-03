//! Where a subpixel sits under the slanted lens, as seen from one viewing position.
//!
//! A subpixel at `s` is seen through the lens at `s + d tan(m)`, where `m` is the viewing
//! angle after refraction. That point, along the slant and divided by the lens pitch, is
//! the phase in cycles: one half of each cycle goes to the left eye, the other to the right.
//!
//! The formula agrees with `WeaverMath.cpp` in <https://github.com/Fulviuus/macdissey-3d>
//! and the use of the maps and the crosstalk filter follow `shaders.py` in
//! <https://github.com/m-j-tilley/just-weave> (both MIT). `weave.wgsl` is the same formula
//! on the GPU; keep the two in step.

use slens_core::calibration::{Lens, Map, Optics};

/// Panel size in pixels. The maps and pixel coordinates are for exactly this size.
pub const PANEL: (u32, u32) = (3840, 2160);

/// Midpoint between the viewer's eyes, in cm from the centre of the screen: right, up, and
/// out towards the viewer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Eye {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// Phase in cycles (not wrapped) of subpixel `channel` (0 = red) of pixel `x`, `y`.
pub fn phase(optics: &Optics, eye: Eye, x: u32, y: u32, channel: u32) -> f64 {
    let Lens {
        pitch,
        slant,
        spacing_cm,
        index: n,
        pixel_cm,
    } = optics.lens;
    let (cx, cy) = (
        f64::from(x) - f64::from(PANEL.0) / 2.0,
        f64::from(y) - f64::from(PANEL.1) / 2.0,
    );
    let (dx, dy, ez) = (
        eye.x / pixel_cm - cx,
        -eye.y / pixel_cm - cy,
        eye.z / pixel_cm,
    );
    let d = spacing_cm / pixel_cm;
    // The eye's distance is measured from the panel, the refraction happens at the lens.
    let q = 1.0 - d / (ez * n);
    let u = dx + slant * dy;
    let bend = (1.0 + (dx * dx + dy * dy) * (n * n - 1.0) * (q / (n * ez)).powi(2)).sqrt();
    let shift = 3.0 * d * q * u / (pitch * n * ez * bend);
    let under_lens = (3.0 * (cx + slant * cy) + f64::from(channel)) / pitch;
    let (u01, v01) = (
        (f64::from(x) + 0.5) / f64::from(PANEL.0),
        (f64::from(y) + 0.5) / f64::from(PANEL.1),
    );
    let a = sample(&optics.phase_map, u01, v01);
    let b = sample(&optics.angle_map, u01, v01);
    under_lens + shift - 2.0 * (u / ez) * (b - 0.5) + a
}

/// Bilinear, clamped at the edges, 0 to 1: what a GPU sampler does.
fn sample(map: &Map, u: f64, v: f64) -> f64 {
    let axis = |t: f64, size: u32| {
        let p = (t * f64::from(size) - 0.5).clamp(0.0, f64::from(size - 1));
        let i = p.floor();
        (i as usize, (i as usize + 1).min(size as usize - 1), p - i)
    };
    let (x0, x1, fx) = axis(u, map.width);
    let (y0, y1, fy) = axis(v, map.height);
    let at = |x, y| f64::from(map.pixels[y * map.width as usize + x]) / 255.0;
    let row = |y| at(x0, y) * (1.0 - fx) + at(x1, y) * fx;
    row(y0) * (1.0 - fy) + row(y1) * fy
}

#[cfg(test)]
mod tests {
    use super::*;

    const EYE: Eye = Eye {
        x: 0.0,
        y: 0.0,
        z: 60.0,
    };

    fn flat() -> Optics {
        let mut o = Optics::nominal();
        // A map value that is exactly neutral does not exist in 8 bits; remove the term.
        o.angle_map.pixels = vec![0];
        o
    }

    /// Straight ahead there is no refraction, so the phase is the lens coordinate alone.
    #[test]
    fn centre_pixel_by_hand() {
        let o = flat();
        for c in 0..3 {
            let got = phase(&o, EYE, 1920, 1080, c);
            assert!((got - f64::from(c) / 5.4156).abs() < 1e-12);
        }
        // One pixel right is three subpixels; the eye is then one pixel to the left, which
        // pulls back by the small-angle shift. The angle map is 0, so it adds u/ez.
        let d = 0.226 / 0.01554;
        let ez = 60.0 / 0.01554;
        let q = 1.0 - d / (ez * 1.52);
        let expected = 3.0 / 5.4156 - 3.0 * d * q / (5.4156 * 1.52 * ez) - 1.0 / ez;
        assert!((phase(&o, EYE, 1921, 1080, 0) - expected).abs() < 1e-6);
    }

    /// Compare with Snell's law solved directly, away from the simplifications above.
    #[test]
    fn matches_snell_off_axis() {
        let o = flat();
        let l = o.lens;
        for (ex, ey, x, y) in [(10.0, -5.0, 100, 2000), (-20.0, 8.0, 3800, 50)] {
            let eye = Eye {
                x: ex,
                y: ey,
                z: 70.0,
            };
            let (cx, cy) = (f64::from(x) - 1920.0, f64::from(y) - 1080.0);
            let (px, py) = (cx * l.pixel_cm, cy * l.pixel_cm);
            let (rx, ry) = (ex - px, -ey - py);
            let r = rx.hypot(ry);
            // Find where the ray leaves the lens plane so that it reaches the eye.
            let (mut lo, mut hi) = (0.0, r);
            for _ in 0..200 {
                let h = (lo + hi) / 2.0;
                let inside = h / f64::hypot(h, l.spacing_cm);
                let outside = (r - h) / f64::hypot(r - h, 70.0 - l.spacing_cm);
                if l.index * inside < outside {
                    lo = h
                } else {
                    hi = h
                }
            }
            let (hx, hy) = (lo * rx / r, lo * ry / r);
            let exact = 3.0 * (px + hx + l.slant * (py + hy)) / (l.pitch * l.pixel_cm);
            let u = (rx + l.slant * ry) / 70.0;
            let got = phase(&o, eye, x, y, 0) - u; // minus the angle-map term
            assert!((got - exact).abs() < 0.01, "{got} vs {exact}");
        }
    }

    /// One centimetre of head movement at 60 cm is about 0.087 cycles on this kind of panel.
    #[test]
    fn head_movement_sensitivity() {
        let mut o = flat();
        o.angle_map.pixels = vec![128];
        let moved = Eye { x: 1.0, ..EYE };
        let per_cm = phase(&o, moved, 1920, 1080, 0) - phase(&o, EYE, 1920, 1080, 0);
        assert!((0.083..0.091).contains(&per_cm), "{per_cm}");
    }
}
