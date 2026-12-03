//! Factory calibration: lens optics, correction maps, tracking camera geometry.
//!
//! Block layouts, the optics archive password and the `.eini` encoding follow
//! `FactoryCalibration.swift` and `FactoryOpticalProfile.swift` in
//! <https://github.com/Fulviuus/macdissey-3d> (MIT, Copyright (c) 2026 Fulviuus; the
//! licence text is in `auth.rs`).

use crate::{Calibration, Error, Result, Session};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;

/// Lens geometry. Lengths in pixels are panel subpixels or centimetres as noted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lens {
    /// Horizontal lens pitch, in subpixels.
    pub pitch: f64,
    /// Horizontal lens shift per unit of height.
    pub slant: f64,
    /// Distance from the subpixels to the lens, cm.
    pub spacing_cm: f64,
    /// Refractive index between them.
    pub index: f64,
    /// Pixel size, cm.
    pub pixel_cm: f64,
}

/// An 8-bit greyscale map over the whole screen, top row first.
#[derive(Clone, PartialEq)]
pub struct Map {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Clone)]
pub struct Optics {
    pub lens: Lens,
    /// Added to the phase: `a / 255` cycles.
    pub phase_map: Map,
    /// Scales the viewing-angle term: `b / 255 - 0.5`.
    pub angle_map: Map,
    /// False for [`Optics::nominal`].
    pub calibrated: bool,
}

impl Optics {
    /// Published numbers for a similar panel and flat maps. Good enough to see something,
    /// not to judge quality.
    pub fn nominal() -> Self {
        let flat = |v| Map {
            width: 1,
            height: 1,
            pixels: vec![v],
        };
        Self {
            lens: Lens {
                pitch: 5.4156,
                slant: 0.2892,
                spacing_cm: 0.226,
                index: 1.52,
                pixel_cm: 0.01554,
            },
            phase_map: flat(0),
            angle_map: flat(128),
            calibrated: false,
        }
    }

    /// Read from the board, which takes a few seconds.
    pub fn from_board(session: &mut Session) -> Result<Self> {
        let chip = session.read_calibration(Calibration::Chip)?;
        Self::from_block(&session.read_calibration(Calibration::Optics)?, &chip)
    }

    /// Read from the files the vendor software unpacks on Windows, in
    /// `C:\\ProgramData\\Simulated Reality\\Devices\\<serial>`.
    pub fn from_dir(dir: &Path) -> Result<Self> {
        let read = |name: &str| {
            std::fs::read(dir.join(name)).map_err(|e| bad(format!("cannot read {name}: {e}")))
        };
        Self::from_files(
            &read("3dstack.eini")?,
            &read("3DStackCorrection_A.png")?,
            &read("3DStackCorrection_B.png")?,
        )
    }

    fn from_block(block: &[u8], chip: &[u8]) -> Result<Self> {
        if chip.len() != 32 {
            return Err(bad("unexpected chip identity"));
        }
        let size = block
            .first_chunk::<4>()
            .map(|b| u32::from_le_bytes(*b) as usize);
        let archive = size
            .and_then(|n| block.get(4..4usize.checked_add(n)?))
            .ok_or(bad("truncated optics block"))?;
        let digest = Sha256::new()
            .chain_update(chip)
            .chain_update(b"FEwCid:-(Twb2Mw.")
            .finalize();
        let password: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let archive_error = |e| bad(format!("optics archive: {e}"));
        let mut reader = sevenz_rust2::ArchiveReader::new(
            std::io::Cursor::new(archive),
            password.as_str().into(),
        )
        .map_err(archive_error)?;
        // Both maps and the settings are far smaller; do not unpack anything absurd.
        if reader.archive().files.iter().any(|f| f.size() > 16 << 20) {
            return Err(bad("optics archive has an oversized file"));
        }
        let mut file = |name: &str| {
            reader
                .read_file(&format!("temp/{name}"))
                .map_err(archive_error)
        };
        Self::from_files(
            &file("3dstack.eini")?,
            &file("3DStackCorrection_A.png")?,
            &file("3DStackCorrection_B.png")?,
        )
    }

    fn from_files(eini: &[u8], a: &[u8], b: &[u8]) -> Result<Self> {
        Ok(Self {
            lens: parse_lens(&decode_eini(eini))?,
            phase_map: decode_map(a)?,
            angle_map: decode_map(b)?,
            calibrated: true,
        })
    }
}

/// The tracking camera's two views and how they sit to each other and to the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraGeometry {
    /// `fx fy cx cy` in pixels: the left half of the frame, then the right half.
    pub intrinsics: [[f64; 4]; 2],
    /// OpenCV order: `k1 k2 p1 p2 k3 k4 k5 k6`.
    pub distortion: [[f64; 8]; 2],
    /// View 1 to view 2: `x2 = R(rotation) x1 + translation`; a rotation vector and mm.
    pub rotation: [f64; 3],
    pub translation_mm: [f64; 3],
    /// Camera to screen.
    pub to_screen_cm: [f64; 3],
    pub to_screen_degrees: [f64; 3],
}

impl CameraGeometry {
    pub fn from_board(session: &mut Session) -> Result<Self> {
        Self::from_blocks(
            &session.read_calibration(Calibration::Camera)?,
            &session.read_calibration(Calibration::Tracker)?,
        )
    }

    /// From the replies to `SR+CALCAM` and `SR+CALET`.
    pub fn from_blocks(camera: &[u8], tracker: &[u8]) -> Result<Self> {
        let c = doubles::<30>(camera, 248)?;
        let t = doubles::<6>(tracker, 56)?;
        let part = |from: usize| std::array::from_fn(|i| c[from + i]);
        let g = Self {
            intrinsics: [part(0), part(4)],
            distortion: [
                std::array::from_fn(|i| c[8 + i]),
                std::array::from_fn(|i| c[16 + i]),
            ],
            rotation: std::array::from_fn(|i| c[24 + i]),
            translation_mm: std::array::from_fn(|i| c[27 + i]),
            to_screen_cm: std::array::from_fn(|i| t[i]),
            to_screen_degrees: std::array::from_fn(|i| t[3 + i]),
        };
        if g.intrinsics.iter().any(|k| k[0] <= 0.0 || k[1] <= 0.0) || g.translation_mm[0] == 0.0 {
            return Err(bad("camera numbers out of range"));
        }
        Ok(g)
    }
}

/// A block is its used size, the version 1, then doubles; all little-endian.
fn doubles<const N: usize>(block: &[u8], size: u32) -> Result<[f64; N]> {
    let mut header = size.to_le_bytes().to_vec();
    header.extend(1u32.to_le_bytes());
    let body = block
        .strip_prefix(&header[..])
        .ok_or(bad("unsupported camera block"))?;
    let mut out = [0.0; N];
    for (i, o) in out.iter_mut().enumerate() {
        let bytes = body
            .get(i * 8..i * 8 + 8)
            .and_then(|b| b.try_into().ok())
            .ok_or(bad("truncated camera block"))?;
        *o = f64::from_le_bytes(bytes);
        if !o.is_finite() {
            return Err(bad("camera number is not finite"));
        }
    }
    Ok(out)
}

fn bad(problem: impl Into<String>) -> Error {
    Error::Calibration(problem.into())
}

/// Each little-endian word is XORed with the (encoded) word after it.
fn decode_eini(data: &[u8]) -> String {
    let mut padded = data.to_vec();
    padded.resize(data.len().next_multiple_of(4), b' ');
    let words: Vec<u32> = padded
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let next = words.iter().skip(1).chain(std::iter::once(&0x7263_7365));
    let bytes: Vec<u8> = words
        .iter()
        .zip(next)
        .flat_map(|(w, n)| (w ^ n).to_le_bytes())
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn parse_lens(ini: &str) -> Result<Lens> {
    let mut section = "";
    let mut values = HashMap::new();
    for line in ini.lines() {
        let line = line.split(';').next().unwrap_or_default().trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
        } else if let Some((key, value)) = line.split_once('=') {
            values.insert(format!("{section}.{}", key.trim()), value.trim());
        }
    }
    let number = |key: &str| {
        values
            .get(key)
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .ok_or_else(|| bad(format!("no usable {key}")))
    };
    if values.get("Panel.pixel_layout") != Some(&"LRGB") {
        return Err(bad("unsupported subpixel layout"));
    }
    if values.contains_key("3DStack.phc") && number("3DStack.phc")? != 0.0 {
        return Err(bad("unsupported phase offset (phc)"));
    }
    let lens = Lens {
        pitch: number("3DStack.pitch")?,
        slant: number("3DStack.slant")?,
        spacing_cm: number("3DStack.d_cm")?,
        index: number("3DStack.n")?,
        pixel_cm: number("Panel.pixel_size_cm")?,
    };
    if lens.pitch > 0.0 && lens.spacing_cm > 0.0 && lens.index > 1.0 && lens.pixel_cm > 0.0 {
        Ok(lens)
    } else {
        Err(bad("lens numbers out of range"))
    }
}

fn decode_map(png: &[u8]) -> Result<Map> {
    let error = |e: png::DecodingError| bad(format!("correction map: {e}"));
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .map_err(error)?;
    let info = reader.info();
    if info.width > 3840 || info.height > 2160 {
        return Err(bad("correction map is larger than the screen"));
    }
    let mut pixels = vec![0; reader.output_buffer_size().ok_or(bad("huge map"))?];
    let info = reader.next_frame(&mut pixels).map_err(error)?;
    if (info.color_type, info.bit_depth) != (png::ColorType::Grayscale, png::BitDepth::Eight) {
        return Err(bad("correction map is not 8-bit greyscale"));
    }
    Ok(Map {
        width: info.width,
        height: info.height,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = "\n[3DStack]\nd_cm = 0.2\nn = 1.5 ; comment\npitch = 5.5\nslant = 0.3\n\n\
                       [Info]\nSerialnumber = X\n\n[Panel]\npixel_layout = LRGB\npixel_size_cm = 0.0155\n";

    fn encode_eini(text: &str) -> Vec<u8> {
        let mut b = text.as_bytes().to_vec();
        b.resize(b.len().next_multiple_of(4), b' ');
        let mut next = 0x7263_7365;
        for c in b.chunks_exact_mut(4).rev() {
            next ^= u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            c.copy_from_slice(&next.to_le_bytes());
        }
        b
    }

    #[test]
    fn lens_numbers_survive_the_eini_encoding() {
        let lens = parse_lens(&decode_eini(&encode_eini(INI))).unwrap();
        assert_eq!(
            lens,
            Lens {
                pitch: 5.5,
                slant: 0.3,
                spacing_cm: 0.2,
                index: 1.5,
                pixel_cm: 0.0155
            }
        );
    }

    #[test]
    fn unusable_settings_are_rejected() {
        assert!(parse_lens(&INI.replace("LRGB", "RGB")).is_err());
        assert!(parse_lens(&INI.replace("pitch = 5.5", "pitch = nan")).is_err());
        assert!(parse_lens(&INI.replace("pitch = 5.5", "")).is_err());
        assert!(parse_lens(&format!("{INI}[3DStack]\nphc = 1\n")).is_err());
        assert!(Optics::from_block(&[255; 8], &[b'a'; 32]).is_err());
    }

    #[test]
    fn camera_blocks_are_checked() {
        let block = |size: u32, n: usize| {
            let mut b = size.to_le_bytes().to_vec();
            b.extend(1u32.to_le_bytes());
            b.extend((1..=n).flat_map(|i| (i as f64).to_le_bytes()));
            b.resize(256, 0xff);
            b
        };
        let g = CameraGeometry::from_blocks(&block(248, 30), &block(56, 6)).unwrap();
        assert_eq!(g.intrinsics[1], [5.0, 6.0, 7.0, 8.0]);
        assert_eq!(g.distortion[1][7], 24.0);
        assert_eq!(g.translation_mm, [28.0, 29.0, 30.0]);
        assert_eq!(g.to_screen_degrees, [4.0, 5.0, 6.0]);
        assert!(CameraGeometry::from_blocks(&block(56, 30), &block(56, 6)).is_err());
        assert!(CameraGeometry::from_blocks(&block(248, 30)[..100], &block(56, 6)).is_err());
    }

    /// Uses a real unit's blocks from the git-ignored `local/probes/cal`.
    #[test]
    #[ignore = "needs local/probes/cal"]
    fn real_blocks_decode() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../local/probes/cal");
        let read = |n: &str| std::fs::read(dir.join(n)).unwrap();
        let optics = Optics::from_block(&read("cal3d.bin"), &read("chip.bin")).unwrap();
        assert!((5.0..6.0).contains(&optics.lens.pitch));
        assert_eq!(
            (optics.phase_map.width, optics.phase_map.height),
            (960, 540)
        );
        assert_eq!(optics.angle_map.pixels.len(), 960 * 540);
    }
}
