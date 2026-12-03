//! Control of the "SR Lens Switch Board" (USB `354b`) over its serial port.
//!
//! The only way to talk to the board is through [`Session`], which sends a closed set of
//! commands. There is deliberately no way to send arbitrary bytes: the board's idle
//! console has a bootloader command that must never be sent.

mod auth;
pub mod calibration;
mod command;
pub mod device;
mod error;
mod session;
mod transport;

pub use command::Calibration;
pub use error::{Error, Result};
pub use session::{Info, Session};
