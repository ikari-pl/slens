//! `slens` — control the Acer SpatialLabs View 27 (PSV27-2) lenticular lens.

use anyhow::Result;
use clap::{Parser, Subcommand};
use slens_core::{Session, device};

#[derive(Parser)]
#[command(name = "slens", version, about)]
struct Cli {
    /// Print device serials and chip IDs instead of hiding them.
    #[arg(long, global = true)]
    show_ids: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List attached SR Lens Switch Boards.
    List,
    /// Show the board's identity and firmware.
    Info,
    /// Show whether the lens is on.
    Status,
    /// Enable the lenticular lens (3D).
    On,
    /// Disable the lens (2D).
    Off,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let id = |s: &str| {
        if cli.show_ids {
            s.to_owned()
        } else {
            "(hidden, use --show-ids)".to_owned()
        }
    };
    match cli.cmd {
        Cmd::List => {
            let boards = device::find_boards()?;
            if boards.is_empty() {
                println!("no SR Lens Switch Board found (USB {:04x})", device::VID);
            }
            for b in boards {
                println!(
                    "{}  {:04x}:{:04x}  serial {}",
                    b.port_name,
                    device::VID,
                    b.pid,
                    id(b.serial.as_deref().unwrap_or("?"))
                );
            }
        }
        Cmd::Info => {
            let i = Session::open()?.info()?;
            println!("hardware:      {}", i.hardware);
            println!("firmware:      {}", i.firmware);
            println!("chip id:       {}", id(&i.chip_id));
            println!("se chip id:    {}", id(&i.se_chip_id));
            println!(
                "authenticated: {}",
                if i.authenticated { "yes" } else { "no" }
            );
            println!("lens:          {}", on_off(i.lens_enabled));
        }
        Cmd::Status => println!("lens: {}", on_off(Session::open()?.info()?.lens_enabled)),
        Cmd::On => set(true)?,
        Cmd::Off => set(false)?,
    }
    Ok(())
}

fn set(on: bool) -> Result<()> {
    Session::open()?.set_lens(on)?;
    println!("lens: {}", on_off(on));
    Ok(())
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}
