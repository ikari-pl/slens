use std::time::Duration;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "no SR Lens Switch Board found (USB 354b); is the monitor powered and its USB data \
         cable connected to this machine?"
    )]
    NoBoard,
    #[error("cannot open {port}: {source}")]
    Open {
        port: String,
        source: serialport::Error,
    },
    #[error("cannot list serial ports: {0}")]
    Enumerate(serialport::Error),
    #[error("cannot set the serial control lines: {0}")]
    ControlLines(serialport::Error),
    #[error("the board disconnected during {during}: {source}")]
    Disconnected {
        during: &'static str,
        source: std::io::Error,
    },
    #[error("no complete reply to {command} within {after:?}")]
    Timeout {
        command: &'static str,
        after: Duration,
    },
    #[error("the board answered {command} with: {message}")]
    Board {
        command: &'static str,
        message: String,
    },
    #[error("the connection failed earlier; open a new session")]
    Broken,
    #[error("the board is not logged in")]
    NotAuthenticated,
    #[error("the board rejected the login")]
    LoginRejected,
    #[error("unexpected reply to {command}: {problem}")]
    Malformed {
        command: &'static str,
        problem: &'static str,
    },
    #[error("the board did not come back after starting a session")]
    DidNotReturn,
    #[error("the board did not enter session mode")]
    NoSession,
    #[error("the lens did not change state")]
    LensUnchanged,
    #[error("factory calibration: {0}")]
    Calibration(String),
    #[error("no secure random numbers available: {0}")]
    Random(getrandom::Error),
}
