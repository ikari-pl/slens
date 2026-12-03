//! Save the board's factory calibration blocks to a directory, unparsed.
//! The files identify the unit: keep them private.

use slens_core::{Calibration, Session};
use std::path::PathBuf;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: read_calibration DIR")?,
    );
    std::fs::create_dir_all(&dir)?;
    let mut session = Session::open()?;
    for (which, name) in [
        (Calibration::Camera, "calcam.bin"),
        (Calibration::Tracker, "calet.bin"),
        (Calibration::Optics, "cal3d.bin"),
        (Calibration::Chip, "chip.bin"),
    ] {
        let start = Instant::now();
        let data = session.read_calibration(which)?;
        std::fs::write(dir.join(name), &data)?;
        println!("{name}: {} bytes in {:.1?}", data.len(), start.elapsed());
    }
    Ok(())
}
