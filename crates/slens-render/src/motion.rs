//! Where the eyes will be when a frame reaches the screen.

use crate::weave::Eye;
use std::collections::VecDeque;
use std::time::{Duration, SystemTime};

/// Samples used for the line. On a recorded head moving at up to 30 cm/s this cut the error
/// from a 60 ms delay to about a fifth; more samples lag, fewer are noisy.
const SAMPLES: usize = 4;
/// Samples further apart than this do not belong to one movement.
const GAP: Duration = Duration::from_millis(60);
/// Never extrapolate further than this past the last sample.
const LIMIT: Duration = Duration::from_millis(120);

#[derive(Default)]
pub(crate) struct Motion(VecDeque<(SystemTime, Eye)>);

impl Motion {
    pub fn push(&mut self, at: SystemTime, eye: Eye) {
        if let Some((last, _)) = self.0.back()
            && !at
                .duration_since(*last)
                .is_ok_and(|d| !d.is_zero() && d < GAP)
        {
            self.0.clear();
        }
        self.0.push_back((at, eye));
        if self.0.len() > SAMPLES {
            self.0.pop_front();
        }
    }

    /// Forget the movement so far, so that only newer samples count.
    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// When the newest sample was taken.
    pub fn newest(&self) -> Option<SystemTime> {
        self.0.back().map(|s| s.0)
    }

    /// A straight line through the last samples, read at `at`.
    pub fn at(&self, at: SystemTime) -> Option<Eye> {
        let (newest, last) = *self.0.back()?;
        if self.0.len() < SAMPLES {
            return Some(last);
        }
        let seconds = |t: SystemTime| match t.duration_since(newest) {
            Ok(d) => d.as_secs_f64(),
            Err(e) => -e.duration().as_secs_f64(),
        };
        let ahead = seconds(at).clamp(0.0, LIMIT.as_secs_f64());
        let n = self.0.len() as f64;
        let mean_t = self.0.iter().map(|s| seconds(s.0)).sum::<f64>() / n;
        let spread: f64 = self.0.iter().map(|s| (seconds(s.0) - mean_t).powi(2)).sum();
        let line = |value: fn(&Eye) -> f64| {
            let mean = self.0.iter().map(|s| value(&s.1)).sum::<f64>() / n;
            let slope = self
                .0
                .iter()
                .map(|s| (seconds(s.0) - mean_t) * (value(&s.1) - mean))
                .sum::<f64>()
                / spread;
            mean + slope * (ahead - mean_t)
        };
        Some(Eye {
            x: line(|e| e.x),
            y: line(|e| e.y),
            z: line(|e| e.z),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(1_000_000 + n)
    }

    #[test]
    fn follows_steady_movement_and_stays_put_otherwise() {
        let eye = |n: u64| Eye {
            x: 0.02 * n as f64,
            y: 3.0,
            z: 60.0 - 0.01 * n as f64,
        };
        let mut m = Motion::default();
        assert_eq!(m.at(ms(0)), None);
        m.push(ms(0), eye(0));
        assert_eq!(m.at(ms(50)), Some(eye(0)), "one sample has no speed");
        for n in [17, 33, 50] {
            m.push(ms(n), eye(n));
        }
        let e = m.at(ms(110)).unwrap();
        assert!((e.x - 2.2).abs() < 1e-9 && (e.y - 3.0).abs() < 1e-9 && (e.z - 58.9).abs() < 1e-9);
        // Tracking lost: not past the limit.
        let far = m.at(ms(5000)).unwrap();
        assert!((far.x - 0.02 * 170.0).abs() < 1e-9);
        // After a gap the old movement is forgotten.
        m.push(ms(400), eye(0));
        assert_eq!(m.at(ms(450)), Some(eye(0)));
    }
}
