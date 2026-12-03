//! What the tracker needs from a camera, whatever the operating system.

use crate::Result;
use std::sync::mpsc::Receiver;
use std::time::SystemTime;

/// Size of one view. A frame is the two views side by side.
pub const WIDTH: usize = 640;
pub const HEIGHT: usize = 480;

/// One camera frame: brightness only, `2 * WIDTH` by `HEIGHT`.
#[derive(Clone)]
pub struct Frame {
    pub captured: SystemTime,
    pub luma: Vec<u8>,
}

/// Start the camera. Frames that are not collected in time are dropped, so a slow reader
/// always gets a recent one. The camera stops when the receiver is dropped.
#[cfg(target_os = "macos")]
pub fn open_camera() -> Result<Receiver<Frame>> {
    crate::macos::open()
}

/// Start the camera.
#[cfg(not(target_os = "macos"))]
pub fn open_camera() -> Result<Receiver<Frame>> {
    Err(crate::Error::Unsupported)
}
