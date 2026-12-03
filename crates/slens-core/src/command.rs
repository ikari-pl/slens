//! The complete set of commands this crate can send.

/// Payloads are fixed-size bytes rather than text, so no caller can smuggle in a command.
#[derive(Clone, Copy)]
pub(crate) enum Command {
    /// Idle console: start the `SR+` session. The board re-enumerates on USB.
    StartSession,
    Info,
    /// Login step 1: our challenge to the board.
    SetHostNonce([u8; 64]),
    /// Login step 2: the board's proof over our challenge.
    GetBoardProof,
    /// Login step 3: the board's challenge to us.
    GetBoardNonce,
    /// Login step 4: our response.
    SetHostResponse([u8; 32]),
    GetLens,
    SetLens(bool),
    /// Read-only; the vendor software sends these once at startup.
    ReadCalibration(Calibration),
}

/// Factory data stored on the board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Calibration {
    /// Tracking camera intrinsics and extrinsics.
    Camera,
    /// Tracking camera position relative to the display.
    Tracker,
    /// Lens optics.
    Optics,
    /// Chip identity, which unlocks the optics block.
    Chip,
}

impl Command {
    /// Name for error messages; never includes nonces or responses.
    pub fn name(&self) -> &'static str {
        match self {
            Self::StartSession => "S",
            Self::Info => "SR+INFO",
            Self::SetHostNonce(_) => "SR+NONCE=",
            Self::GetBoardProof => "SR+AUTH",
            Self::GetBoardNonce => "SR+NONCE",
            Self::SetHostResponse(_) => "SR+AUTH=",
            Self::GetLens => "SR+LENS",
            Self::SetLens(_) => "SR+LENS=",
            Self::ReadCalibration(Calibration::Camera) => "SR+CALCAM",
            Self::ReadCalibration(Calibration::Tracker) => "SR+CALET",
            Self::ReadCalibration(Calibration::Optics) => "SR+CAL3D",
            Self::ReadCalibration(Calibration::Chip) => "SR+CHIP",
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut s = self.name().to_owned();
        match self {
            Self::SetHostNonce(b) => s.push_str(&hex_upper(b)),
            Self::SetHostResponse(b) => s.push_str(&hex_upper(b)),
            Self::SetLens(on) => s.push(if *on { '1' } else { '0' }),
            _ => {}
        }
        s.push('\r');
        s.into_bytes()
    }
}

fn hex_upper(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// Decode exactly `N` bytes of hex.
pub(crate) fn decode_hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let b = s.as_bytes();
    if b.len() != N * 2 || !b.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let mut out = [0; N];
    for (o, pair) in out.iter_mut().zip(s.as_bytes().chunks(2)) {
        *o = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `U` alone on a line starts the bootloader. Every command must be one line that is
    /// either the session start or an `SR+` command.
    #[test]
    fn no_command_can_reach_the_bootloader() {
        let mut all = vec![
            Command::StartSession,
            Command::Info,
            Command::GetBoardProof,
            Command::GetBoardNonce,
            Command::GetLens,
            Command::SetLens(true),
            Command::SetLens(false),
            Command::ReadCalibration(Calibration::Camera),
            Command::ReadCalibration(Calibration::Tracker),
            Command::ReadCalibration(Calibration::Optics),
            Command::ReadCalibration(Calibration::Chip),
        ];
        for b in 0..=255 {
            all.push(Command::SetHostNonce([b; 64]));
            all.push(Command::SetHostResponse([b; 32]));
        }
        for c in all {
            let bytes = c.encode();
            let (last, body) = bytes.split_last().unwrap();
            assert_eq!(*last, b'\r');
            assert!(!body.contains(&b'\r') && !body.contains(&b'\n'));
            assert!(body == b"S" || body.starts_with(b"SR+"), "{}", c.name());
        }
    }

    /// These two can reach the idle console, which might act on single characters.
    #[test]
    fn commands_sent_before_the_session_contain_no_u() {
        for c in [Command::Info, Command::StartSession] {
            assert!(!c.encode().to_ascii_uppercase().contains(&b'U'));
        }
    }

    #[test]
    fn hex_is_strict() {
        assert_eq!(decode_hex::<2>("aB01"), Some([0xab, 0x01]));
        assert_eq!(decode_hex::<2>("aB0"), None);
        assert_eq!(decode_hex::<2>("+B01"), None);
    }
}
