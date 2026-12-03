//! Finds the viewer's eyes with the display's tracking camera.
//!
//! Frames are processed in memory. Nothing is stored unless the caller writes a
//! [`clip`], and nothing is sent anywhere.

mod camera;
pub mod clip;
mod detect;
mod geometry;
#[cfg(target_os = "macos")]
mod macos;
mod patch;

pub use camera::{Frame, HEIGHT, WIDTH, open_camera};
pub use detect::{Detector, Face};
pub use geometry::{Position, locate};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no SpatialLabs tracking camera found")]
    NoCamera,
    #[error("no permission to use the camera; allow it in System Settings > Privacy & Security")]
    Denied,
    #[error("the tracking camera does not offer 1280x480 at 60 frames per second")]
    NoFormat,
    #[error("camera: {0}")]
    Camera(String),
    #[error("face detection: {0}")]
    Detect(String),
    #[error("clip: {0}")]
    Clip(#[from] std::io::Error),
    #[error("the tracking camera is only supported on macOS so far")]
    Unsupported,
}

pub type Result<T> = std::result::Result<T, Error>;
