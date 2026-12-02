//! What a session needs from the outside world, so it can be tested without a board.

use crate::{Error, Result, device};
use std::io::{self, Read, Write};
use std::time::Duration;

/// An open serial connection. Reads return `TimedOut` when nothing has arrived yet.
pub(crate) trait Transport: Read + Write {
    /// Drop anything already received.
    fn discard_input(&mut self) -> io::Result<()>;
}

pub(crate) trait Connector {
    fn present(&mut self) -> Result<bool>;
    fn open(&mut self) -> Result<Box<dyn Transport>>;
    fn sleep(&mut self, d: Duration);
}

/// The real board, pinned to one unit by USB serial number so that a re-enumeration
/// cannot hand us a different board.
pub(crate) struct UsbConnector {
    pub board: device::Board,
}

impl UsbConnector {
    fn find(&self) -> Result<Option<device::Board>> {
        Ok(device::find_boards()?
            .into_iter()
            .find(|b| b.pid == device::PID && b.serial == self.board.serial))
    }
}

impl Connector for UsbConnector {
    fn present(&mut self) -> Result<bool> {
        Ok(self.find()?.is_some())
    }

    fn open(&mut self) -> Result<Box<dyn Transport>> {
        let board = self.find()?.ok_or(Error::NoBoard)?;
        Ok(Box::new(SerialTransport(device::open(&board.port_name)?)))
    }

    fn sleep(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
}

struct SerialTransport(Box<dyn serialport::SerialPort>);

impl Read for SerialTransport {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for SerialTransport {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Transport for SerialTransport {
    fn discard_input(&mut self) -> io::Result<()> {
        self.0
            .clear(serialport::ClearBuffer::Input)
            .map_err(io::Error::from)
    }
}
