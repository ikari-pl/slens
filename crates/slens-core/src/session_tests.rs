//! Protocol tests against scripted, synthetic transcripts.

use super::*;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::rc::Rc;

/// What the fake board does after receiving a command.
enum Then {
    Reply(String),
    /// Reply delivered in several reads.
    Chunks(Vec<&'static str>),
    Silence,
    Unplug,
    /// Vanishes before the write completes.
    FailWrite,
}
use Then::*;

#[derive(Default)]
struct Board {
    /// Expected command (prefix match when it ends in `=`) and reaction.
    script: VecDeque<(&'static str, Then)>,
    incoming: VecDeque<Vec<u8>>,
    unplugged: bool,
    sent: Vec<String>,
    /// Successive answers to `present()`, `None` being an error; then always true.
    presence: VecDeque<Option<bool>>,
    opens: u32,
    /// Opens after the first that fail.
    failing_reopens: u32,
}

type Shared = Rc<RefCell<Board>>;
struct Port(Shared);
struct Conn(Shared);

impl Read for Port {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut b = self.0.borrow_mut();
        if let Some(chunk) = b.incoming.pop_front() {
            buf[..chunk.len()].copy_from_slice(&chunk);
            return Ok(chunk.len());
        }
        Err(if b.unplugged {
            ErrorKind::BrokenPipe.into()
        } else {
            ErrorKind::TimedOut.into()
        })
    }
}

impl Write for Port {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut b = self.0.borrow_mut();
        let cmd = std::str::from_utf8(buf)
            .unwrap()
            .strip_suffix('\r')
            .unwrap();
        let (want, then) = b
            .script
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected command {cmd}"));
        assert!(
            cmd == want || (want.ends_with('=') && cmd.starts_with(want)),
            "expected {want}, got {cmd}"
        );
        b.sent.push(cmd.to_owned());
        match then {
            Reply(r) => b.incoming.push_back(r.into_bytes()),
            Chunks(c) => b.incoming.extend(c.iter().map(|s| s.as_bytes().to_vec())),
            Silence => {}
            Unplug => b.unplugged = true,
            FailWrite => {
                b.unplugged = true;
                return Err(ErrorKind::BrokenPipe.into());
            }
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Transport for Port {
    fn discard_input(&mut self) -> io::Result<()> {
        self.0.borrow_mut().incoming.clear();
        Ok(())
    }
}

impl Connector for Conn {
    fn present(&mut self) -> Result<bool> {
        self.0
            .borrow_mut()
            .presence
            .pop_front()
            .unwrap_or(Some(true))
            .ok_or(Error::NoBoard)
    }
    fn open(&mut self) -> Result<Box<dyn Transport>> {
        let mut b = self.0.borrow_mut();
        if b.opens > 0 && b.failing_reopens > 0 {
            b.failing_reopens -= 1;
            return Err(Error::NoBoard);
        }
        b.opens += 1;
        b.unplugged = false;
        b.incoming.clear();
        Ok(Box::new(Port(self.0.clone())))
    }
    fn sleep(&mut self, _: Duration) {}
}

fn fake_response(nonce: &[u8; 64], chip: &[u8; 16], secure: &[u8; 16]) -> [u8; 32] {
    assert_eq!((nonce[0], chip[0], secure[0]), (0xAB, 0x11, 0x22));
    [0x5A; 32]
}

fn board(script: Vec<(&'static str, Then)>) -> Shared {
    Rc::new(RefCell::new(Board {
        script: script.into(),
        ..Default::default()
    }))
}

fn connect(b: &Shared) -> Result<Session> {
    Session::connect(
        &mut Conn(b.clone()),
        fake_response,
        Duration::from_millis(5),
    )
}

fn ok(body: &str) -> Then {
    Reply(format!("\r\n{body}\r\nOK\r\n"))
}

fn error(msg: &str) -> Then {
    Reply(format!("\r\nERROR {msg}\r\n"))
}

fn info(authenticated: u8, lens: u8) -> Then {
    ok(&format!(
        "Hardware: 16\r\nFirmware: 3.16.49\r\nChipID: {}\r\nSEChipID: {}\r\n\
         Authenticated: {authenticated}\r\nLens enabled: {lens}",
        "11".repeat(16),
        "22".repeat(16)
    ))
}

fn login_until_response() -> Vec<(&'static str, Then)> {
    vec![
        ("SR+INFO", info(0, 0)),
        ("SR+INFO", info(0, 0)),
        ("SR+NONCE=", ok("aa01")),
        ("SR+AUTH", ok(&format!("21aa{}", "cd".repeat(32)))),
        ("SR+NONCE", ok(&format!("{}aa01", "ab".repeat(64)))),
    ]
}

#[test]
fn idle_console_starts_a_session_and_reopens() {
    let b = board(vec![
        ("SR+INFO", error("UNKNOWN")),
        ("S", Unplug),
        ("SR+INFO", info(0, 0)),
    ]);
    b.borrow_mut().presence = [Some(true), None, Some(false), None, Some(true)].into();
    connect(&b).unwrap();
    assert_eq!(b.borrow().opens, 2);
    assert!(
        b.borrow().presence.is_empty(),
        "must see it vanish and return"
    );
}

#[test]
fn reset_during_the_write_of_s_and_slow_reopen_are_survived() {
    let b = board(vec![
        ("SR+INFO", error("UNKNOWN")),
        ("S", FailWrite),
        ("SR+INFO", info(0, 0)),
    ]);
    b.borrow_mut().failing_reopens = 5;
    connect(&b).unwrap();
    b.borrow_mut().failing_reopens = 1000;
    b.borrow_mut().script = [("SR+INFO", error("UNKNOWN")), ("S", FailWrite)].into();
    assert!(matches!(connect(&b), Err(Error::NoBoard)));
}

#[test]
fn identifiers_are_redacted() {
    let id = "11".repeat(16);
    let b = board(vec![
        ("SR+INFO", info(1, 0)),
        ("SR+INFO", info(1, 0)),
        ("SR+LENS", error(&format!("BAD {id}"))),
    ]);
    let mut s = connect(&b).unwrap();
    assert!(!format!("{:?}", s.info().unwrap()).contains(&id));
    let e = s.lens().unwrap_err();
    assert!(!format!("{e} {e:?}").contains(&id));
    assert!(e.to_string().contains("BAD"));
}

#[test]
fn board_that_never_returns_is_reported() {
    let b = board(vec![("SR+INFO", Silence), ("S", error("X"))]);
    b.borrow_mut().presence = vec![Some(false); 1000].into();
    assert!(matches!(connect(&b), Err(Error::DidNotReturn)));
}

#[test]
fn nothing_but_info_and_s_reaches_a_board_that_stays_idle() {
    let b = board(vec![
        ("SR+INFO", error("UNKNOWN")),
        ("S", error("X")),
        ("SR+INFO", error("UNKNOWN")),
    ]);
    assert!(matches!(connect(&b), Err(Error::NoSession)));
    assert_eq!(b.borrow().sent, ["SR+INFO", "S", "SR+INFO"]);
}

#[test]
fn login_accepted_then_lens_on() {
    let mut s = login_until_response();
    s.extend([
        ("SR+AUTH=", Reply("\r\nOK\r\n".into())),
        ("SR+INFO", info(1, 0)),
        ("SR+LENS=1", Reply("\r\nOK\r\n".into())),
        ("SR+LENS", ok("1")),
    ]);
    let b = board(s);
    connect(&b).unwrap().set_lens(true).unwrap();
    assert!(b.borrow().script.is_empty());
    assert!(
        b.borrow()
            .sent
            .contains(&format!("SR+AUTH={}", "5A".repeat(32)))
    );
}

#[test]
fn login_rejected() {
    let mut s = login_until_response();
    s.push(("SR+AUTH=", error("AUTH")));
    assert!(matches!(
        connect(&board(s)).unwrap().set_lens(true),
        Err(Error::LoginRejected)
    ));
}

#[test]
fn existing_login_is_reused() {
    let b = board(vec![
        ("SR+INFO", info(1, 1)),
        ("SR+INFO", info(1, 1)),
        ("SR+LENS=0", Reply("\r\nOK\r\n".into())),
        ("SR+LENS", ok("0")),
    ]);
    connect(&b).unwrap().set_lens(false).unwrap();
}

#[test]
fn not_authenticated_and_unchanged_lens_are_distinct() {
    let b = board(vec![
        ("SR+INFO", info(1, 0)),
        ("SR+INFO", info(1, 0)),
        ("SR+LENS=1", error("NOT AUTHENTICATED")),
        ("SR+INFO", info(1, 0)),
        ("SR+LENS=1", Reply("\r\nOK\r\n".into())),
        ("SR+LENS", ok("0")),
    ]);
    let mut s = connect(&b).unwrap();
    assert!(matches!(s.set_lens(true), Err(Error::NotAuthenticated)));
    assert!(matches!(s.set_lens(true), Err(Error::LensUnchanged)));
}

#[test]
fn split_replies_are_joined_and_truncated_ones_time_out() {
    let b = board(vec![
        ("SR+INFO", info(1, 0)),
        ("SR+LENS", Chunks(vec!["\r", "\n1\r\nO", "K\r\n"])),
        ("SR+LENS", Chunks(vec!["\r\n1\r\nOK"])),
    ]);
    let mut s = connect(&b).unwrap();
    assert!(s.lens().unwrap());
    assert!(matches!(s.lens(), Err(Error::Timeout { .. })));
    // A late reply must not answer the next command.
    assert!(matches!(s.lens(), Err(Error::Broken)));
}

#[test]
fn unplug_mid_command() {
    let b = board(vec![("SR+INFO", info(1, 0)), ("SR+LENS", Unplug)]);
    assert!(matches!(
        connect(&b).unwrap().lens(),
        Err(Error::Disconnected {
            during: "SR+LENS",
            ..
        })
    ));
}

#[test]
fn calibration_payload_may_contain_the_terminator() {
    let b = board(vec![
        ("SR+INFO", info(1, 0)),
        ("SR+INFO", info(1, 0)),
        ("SR+CALET", Chunks(vec!["\r\nab\r\nOK\r\n", "cd\r\nOK\r\n"])),
        ("SR+INFO", info(1, 0)),
        ("SR+CALCAM", error("NOT AUTHENTICATED")),
    ]);
    let mut s = connect(&b).unwrap();
    let got = s.read_calibration(Calibration::Tracker).unwrap();
    assert_eq!(got, b"ab\r\nOK\r\ncd");
    assert!(matches!(
        s.read_calibration(Calibration::Camera),
        Err(Error::NotAuthenticated)
    ));
}
