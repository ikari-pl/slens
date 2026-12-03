//! The `SR+` command session: enter command mode, log in, switch the lens.

use crate::command::{Calibration, Command, decode_hex};
use crate::transport::{Connector, Transport, UsbConnector};
use crate::{Error, Result, auth, device};
use std::io::ErrorKind;
use std::time::{Duration, Instant};

const REPLY_TIMEOUT: Duration = Duration::from_secs(3);
/// The optics block is large for this link.
const CALIBRATION_TIMEOUT: Duration = Duration::from_secs(120);
/// Silence that marks the end of a binary reply, whose payload may itself contain `OK`.
const QUIET: Duration = Duration::from_millis(700);
const POLL: Duration = Duration::from_millis(50);
/// Polls to wait for the board to drop off USB after `S` (3 s). A faster reset than we can
/// observe is possible, so running out is not an error in itself.
const VANISH_POLLS: u32 = 60;
/// Polls to wait for it to come back (10 s).
const RETURN_POLLS: u32 = 200;
/// Attempts to open it once it is back (3 s).
const OPEN_TRIES: u32 = 60;
/// Time for the serial interface to become usable after it reappears.
const SETTLE: Duration = Duration::from_millis(500);

type Responder = fn(&[u8; 64], &[u8; 16], &[u8; 16]) -> [u8; 32];

/// Parsed `SR+INFO`.
#[derive(Clone)]
pub struct Info {
    pub hardware: String,
    pub firmware: String,
    pub chip_id: String,
    pub se_chip_id: String,
    pub authenticated: bool,
    pub lens_enabled: bool,
}

/// Leaves out the chip IDs, which identify the unit.
impl std::fmt::Debug for Info {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Info")
            .field("hardware", &self.hardware)
            .field("firmware", &self.firmware)
            .field("authenticated", &self.authenticated)
            .field("lens_enabled", &self.lens_enabled)
            .finish_non_exhaustive()
    }
}

impl Info {
    fn parse(lines: &[String]) -> Result<Self> {
        let field = |name: &str, problem| {
            lines
                .iter()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
                .map(|v| v.trim().to_owned())
                .ok_or(malformed(Command::Info, problem))
        };
        let flag = |name: &str, problem| match field(name, problem)?.as_str() {
            "0" => Ok(false),
            "1" => Ok(true),
            _ => Err(malformed(Command::Info, problem)),
        };
        Ok(Self {
            hardware: field("Hardware", "no Hardware field")?,
            firmware: field("Firmware", "no Firmware field")?,
            chip_id: field("ChipID", "no ChipID field")?,
            se_chip_id: field("SEChipID", "no SEChipID field")?,
            authenticated: flag("Authenticated", "bad Authenticated field")?,
            lens_enabled: flag("Lens enabled", "bad Lens enabled field")?,
        })
    }
}

fn malformed(command: Command, problem: &'static str) -> Error {
    Error::Malformed {
        command: command.name(),
        problem,
    }
}

/// A board in `SR+` session mode.
pub struct Session {
    port: Box<dyn Transport>,
    respond: Responder,
    timeout: Duration,
    quiet: Duration,
    /// Set after a timeout or disconnect: a late reply could be taken for the next one's.
    broken: bool,
}

impl Session {
    /// Open the first attached board and make sure it is in session mode.
    pub fn open() -> Result<Self> {
        let board = device::first_board()?;
        Self::connect(
            &mut UsbConnector { board },
            auth::host_response,
            REPLY_TIMEOUT,
        )
    }

    fn connect(conn: &mut dyn Connector, respond: Responder, timeout: Duration) -> Result<Self> {
        let mut session = Self {
            port: conn.open()?,
            respond,
            timeout,
            quiet: QUIET.min(timeout / 2),
            broken: false,
        };
        // Until `SR+INFO` has answered properly we may be talking to the idle console, so
        // nothing but `SR+INFO` and `S` is sent before that. In particular `SR+AUTH`
        // contains a `U`, the console's bootloader command.
        if session.in_session()? {
            return Ok(session);
        }

        // The board resets here. It may answer OK or ERROR, or vanish at any point; whether
        // the session really started is decided by `SR+INFO` below.
        match session
            .send(Command::StartSession)
            .and_then(|()| session.receive(Command::StartSession))
        {
            Ok(_)
            | Err(Error::Board { .. } | Error::Timeout { .. } | Error::Disconnected { .. }) => {}
            Err(e) => return Err(e),
        }
        drop(session.port);

        poll(conn, VANISH_POLLS, false);
        if !poll(conn, RETURN_POLLS, true) {
            return Err(Error::DidNotReturn);
        }
        conn.sleep(SETTLE);

        session.port = reopen(conn)?;
        session.broken = false;
        if session.in_session()? {
            Ok(session)
        } else {
            Err(Error::NoSession)
        }
    }

    fn in_session(&mut self) -> Result<bool> {
        match self.command(Command::Info) {
            Ok(lines) => Ok(lines.iter().any(|l| l.starts_with("Hardware:"))),
            Err(Error::Board { .. } | Error::Timeout { .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn info(&mut self) -> Result<Info> {
        Info::parse(&self.command(Command::Info)?)
    }

    /// Switch the lens, logging in first if needed, and confirm that it switched.
    pub fn set_lens(&mut self, on: bool) -> Result<()> {
        self.ensure_login()?;
        self.command(Command::SetLens(on))?;
        if self.lens()? == on {
            Ok(())
        } else {
            Err(Error::LensUnchanged)
        }
    }

    fn ensure_login(&mut self) -> Result<()> {
        let info = self.info()?;
        if info.authenticated {
            Ok(())
        } else {
            self.login(&info)
        }
    }

    /// Read one factory calibration block, logging in first if needed.
    pub fn read_calibration(&mut self, which: Calibration) -> Result<Vec<u8>> {
        self.ensure_login()?;
        let command = Command::ReadCalibration(which);
        let reply = self
            .send(command)
            .and_then(|()| self.receive_binary(command));
        self.broken = reply.is_err();
        reply
    }

    /// `\r\n<payload>\r\nOK\r\n`, payload length unknown.
    fn receive_binary(&mut self, command: Command) -> Result<Vec<u8>> {
        let start = Instant::now();
        let mut last = start;
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match self.port.read(&mut buf) {
                Ok(n) if n > 0 => {
                    raw.extend_from_slice(&buf[..n]);
                    last = Instant::now();
                }
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                other => {
                    return Err(Error::Disconnected {
                        during: command.name(),
                        source: other.err().unwrap_or(ErrorKind::UnexpectedEof.into()),
                    });
                }
            }
            if last.elapsed() >= self.quiet {
                if let Some(payload) = raw
                    .strip_prefix(b"\r\n")
                    .and_then(|r| r.strip_suffix(b"\r\nOK\r\n"))
                {
                    return Ok(payload.to_vec());
                }
                if raw.starts_with(b"\r\nERROR")
                    && let Some(Err(e)) = parse_reply(command, &raw)
                {
                    return Err(e);
                }
                if !raw.is_empty() && last.elapsed() >= self.timeout {
                    return Err(malformed(command, "incomplete calibration block"));
                }
            }
            if start.elapsed() >= CALIBRATION_TIMEOUT
                || (raw.is_empty() && start.elapsed() >= self.timeout)
            {
                return Err(Error::Timeout {
                    command: command.name(),
                    after: start.elapsed(),
                });
            }
        }
    }

    fn lens(&mut self) -> Result<bool> {
        let lines = self.command(Command::GetLens)?;
        match lines.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["0"] => Ok(false),
            ["1"] => Ok(true),
            _ => Err(malformed(Command::GetLens, "expected 0 or 1")),
        }
    }

    /// Mutual challenge-response login. It lasts until the board leaves the USB bus.
    fn login(&mut self, info: &Info) -> Result<()> {
        let chip = decode_hex(&info.chip_id).ok_or(malformed(Command::Info, "bad ChipID"))?;
        let secure =
            decode_hex(&info.se_chip_id).ok_or(malformed(Command::Info, "bad SEChipID"))?;

        let mut host_nonce = [0u8; 64];
        getrandom::getrandom(&mut host_nonce).map_err(Error::Random)?;
        self.command(Command::SetHostNonce(host_nonce))?;

        // We only check the shape of the board's proof; we do not need it to prove itself.
        let proof = self.single_line(Command::GetBoardProof)?;
        proof
            .strip_prefix("21aa")
            .and_then(decode_hex::<32>)
            .ok_or(malformed(Command::GetBoardProof, "bad proof"))?;

        let reply = self.single_line(Command::GetBoardNonce)?;
        let nonce = reply
            .strip_suffix("aa01")
            .and_then(decode_hex::<64>)
            .ok_or(malformed(Command::GetBoardNonce, "bad nonce"))?;
        if nonce == host_nonce {
            return Err(malformed(Command::GetBoardNonce, "our own nonce came back"));
        }

        let response = (self.respond)(&nonce, &chip, &secure);
        match self.command(Command::SetHostResponse(response)) {
            Ok(_) => {}
            Err(Error::Board { .. } | Error::NotAuthenticated) => return Err(Error::LoginRejected),
            Err(e) => return Err(e),
        }
        if self.info()?.authenticated {
            Ok(())
        } else {
            Err(Error::LoginRejected)
        }
    }

    fn single_line(&mut self, command: Command) -> Result<String> {
        let mut lines = self.command(command)?;
        match lines.len() {
            1 => Ok(lines.remove(0)),
            _ => Err(malformed(command, "expected one line")),
        }
    }

    /// Send a command and return the reply lines before the final `OK`.
    fn command(&mut self, command: Command) -> Result<Vec<String>> {
        if self.broken {
            return Err(Error::Broken);
        }
        let reply = self.send(command).and_then(|()| self.receive(command));
        self.broken = matches!(
            reply,
            Err(Error::Timeout { .. } | Error::Disconnected { .. })
        );
        reply
    }

    /// No `flush`: it can block without limit, and the reply confirms delivery anyway.
    fn send(&mut self, command: Command) -> Result<()> {
        self.port
            .discard_input()
            .and_then(|()| self.port.write_all(&command.encode()))
            .map_err(|source| Error::Disconnected {
                during: command.name(),
                source,
            })
    }

    fn receive(&mut self, command: Command) -> Result<Vec<String>> {
        let deadline = Instant::now() + self.timeout;
        let mut raw = Vec::new();
        let mut buf = [0u8; 512];
        loop {
            match self.port.read(&mut buf) {
                Ok(0) => {
                    return Err(Error::Disconnected {
                        during: command.name(),
                        source: ErrorKind::UnexpectedEof.into(),
                    });
                }
                Ok(n) => raw.extend_from_slice(&buf[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(source) => {
                    return Err(Error::Disconnected {
                        during: command.name(),
                        source,
                    });
                }
            }
            if let Some(reply) = parse_reply(command, &raw) {
                return reply;
            }
            if Instant::now() >= deadline {
                return Err(Error::Timeout {
                    command: command.name(),
                    after: self.timeout,
                });
            }
        }
    }
}

/// `None` until the reply ends with a complete `OK` or `ERROR...` line.
fn parse_reply(command: Command, raw: &[u8]) -> Option<Result<Vec<String>>> {
    let text = String::from_utf8_lossy(raw);
    let text = text.strip_suffix("\r\n")?;
    let mut lines: Vec<String> = text
        .split("\r\n")
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    let last = lines.pop()?;
    if last == "OK" {
        Some(Ok(lines))
    } else if last.starts_with("ERROR") {
        Some(Err(if last.contains("NOT AUTHENTICATED") {
            Error::NotAuthenticated
        } else {
            Error::Board {
                command: command.name(),
                message: redact(&last),
            }
        }))
    } else {
        None
    }
}

/// Hide anything in board text that could be a chip ID, nonce or response.
fn redact(message: &str) -> String {
    message
        .split(|c: char| !c.is_ascii_hexdigit())
        .filter(|run| run.len() >= 16)
        .fold(message.to_owned(), |m, run| m.replace(run, "(hidden)"))
}

/// Poll until the board's presence equals `want`; false if it never did. Listing ports can
/// fail while a device is coming or going, so that only means "ask again".
fn poll(conn: &mut dyn Connector, polls: u32, want: bool) -> bool {
    for _ in 0..polls {
        if conn.present().is_ok_and(|p| p == want) {
            return true;
        }
        conn.sleep(POLL);
    }
    false
}

/// The port can be listed before it can be opened (permissions, other programs probing it).
fn reopen(conn: &mut dyn Connector) -> Result<Box<dyn Transport>> {
    for _ in 1..OPEN_TRIES {
        if let Ok(port) = conn.open() {
            return Ok(port);
        }
        conn.sleep(POLL);
    }
    conn.open()
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
