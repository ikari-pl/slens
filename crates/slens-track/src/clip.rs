//! Recorded camera frames, for testing the tracker on the same input again.
//!
//! A clip shows the viewer's face: keep it private.

use crate::{Frame, HEIGHT, WIDTH};
use std::io::{BufReader, BufWriter, Error, ErrorKind, Read, Result, Write};
use std::path::Path;
use std::time::{Duration, SystemTime};

const MAGIC: &[u8; 8] = b"SLCLIP1\n";

pub struct Writer(BufWriter<std::fs::File>);

impl Writer {
    pub fn create(path: &Path) -> Result<Self> {
        let mut file = BufWriter::new(std::fs::File::create_new(path)?);
        file.write_all(MAGIC)?;
        Ok(Self(file))
    }

    pub fn write(&mut self, frame: &Frame) -> Result<()> {
        let at = frame
            .captured
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(Error::other)?;
        self.0.write_all(&at.as_secs_f64().to_le_bytes())?;
        self.0.write_all(&frame.luma)
    }

    pub fn finish(mut self) -> Result<()> {
        self.0.flush()
    }
}

pub struct Reader(BufReader<std::fs::File>);

impl Reader {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = BufReader::new(std::fs::File::open(path)?);
        let mut magic = [0; 8];
        file.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(Error::new(ErrorKind::InvalidData, "not a slens clip"));
        }
        Ok(Self(file))
    }
}

impl Iterator for Reader {
    type Item = Result<Frame>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut at = [0; 8];
        match self.0.read_exact(&mut at) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return None,
            Err(e) => return Some(Err(e)),
        }
        let mut luma = vec![0; 2 * WIDTH * HEIGHT];
        let read = self.0.read_exact(&mut luma).and_then(|()| {
            let since = Duration::try_from_secs_f64(f64::from_le_bytes(at))
                .map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
            Ok(Frame {
                captured: SystemTime::UNIX_EPOCH + since,
                luma,
            })
        });
        Some(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_a_round_trip() {
        let path = std::env::temp_dir().join(format!("slens-clip-{}", std::process::id()));
        let frame = Frame {
            captured: SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_250),
            luma: (0..2 * WIDTH * HEIGHT).map(|i| i as u8).collect(),
        };
        let mut w = Writer::create(&path).unwrap();
        w.write(&frame).unwrap();
        w.write(&frame).unwrap();
        w.finish().unwrap();
        assert!(Writer::create(&path).is_err(), "must not overwrite a clip");
        let back: Vec<Frame> = Reader::open(&path).unwrap().map(Result::unwrap).collect();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(back.len(), 2);
        assert!(back[1].luma == frame.luma);
        let off = back[0].captured.duration_since(frame.captured);
        assert!(off.unwrap_or_default() < Duration::from_micros(2));
    }
}
