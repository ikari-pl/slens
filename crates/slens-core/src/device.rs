//! Discovery and opening of the "SR Lens Switch Board".

use crate::{Error, Result};
use serialport::{SerialPort, SerialPortType};
use std::time::Duration;

/// LeiaSR / Dimenco lens controller USB vendor id.
pub const VID: u16 = 0x354B;

/// The only product id known to speak this protocol. Nothing is ever sent to another one,
/// which could be a different product or a board in its bootloader.
pub const PID: u16 = 0x0116;

/// Serial line rate used by the `SR+` command protocol.
const BAUD: u32 = 19_200;

#[derive(Clone)]
pub struct Board {
    pub port_name: String,
    pub pid: u16,
    pub serial: Option<String>,
    pub product: Option<String>,
}

/// Leaves out the serial number, which identifies the unit.
impl std::fmt::Debug for Board {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Board")
            .field("port_name", &self.port_name)
            .field("pid", &self.pid)
            .field("product", &self.product)
            .finish_non_exhaustive()
    }
}

/// All attached USB serial devices with the lens board's vendor id, whatever their product
/// id.
pub fn find_boards() -> Result<Vec<Board>> {
    let mut out = Vec::new();
    for p in serialport::available_ports().map_err(Error::Enumerate)? {
        // macOS lists each device twice (/dev/cu.* and /dev/tty.*); keep the cu side.
        if cfg!(target_os = "macos") && p.port_name.starts_with("/dev/tty.") {
            continue;
        }
        if let SerialPortType::UsbPort(info) = p.port_type
            && info.vid == VID
        {
            out.push(Board {
                port_name: p.port_name,
                pid: info.pid,
                serial: info.serial_number,
                product: info.product,
            });
        }
    }
    Ok(out)
}

/// The first attached board with the supported product id.
pub fn first_board() -> Result<Board> {
    find_boards()?
        .into_iter()
        .find(|b| b.pid == PID)
        .ok_or(Error::NoBoard)
}

/// Open at 19200 8N1 with RTS asserted and DTR de-asserted, as seen on the wire from the
/// vendor software.
pub(crate) fn open(port_name: &str) -> Result<Box<dyn SerialPort>> {
    let mut port = serialport::new(port_name, BAUD)
        .data_bits(serialport::DataBits::Eight)
        .parity(serialport::Parity::None)
        .stop_bits(serialport::StopBits::One)
        .flow_control(serialport::FlowControl::None)
        .timeout(Duration::from_millis(50))
        .open()
        .map_err(|source| Error::Open {
            port: port_name.to_owned(),
            source,
        })?;
    port.write_request_to_send(true)
        .and_then(|()| port.write_data_terminal_ready(false))
        .map_err(Error::ControlLines)?;
    Ok(port)
}
