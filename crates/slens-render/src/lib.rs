//! Weaving: showing a different image to each eye through the panel's lens.

#![cfg_attr(not(target_os = "macos"), allow(dead_code, unused_imports))]

#[cfg(target_os = "macos")]
mod macos;
mod motion;
mod output;
mod renderer;
mod weave;

pub use output::{Error, EyeSample, PatternOptions, show_pattern};
pub use weave::{Eye, PANEL, phase};
