//! `slens` — control the Acer SpatialLabs View 27 (PSV27-2) lenticular lens.

mod track;

use anyhow::Result;
use clap::{Parser, Subcommand};
use slens_core::calibration::{CameraGeometry, Optics};
use slens_core::{Session, device};
use slens_render::{Eye, EyeSample, PatternOptions};
use std::io::BufRead;
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicBool, atomic::Ordering::Relaxed};
use std::time::{Duration, SystemTime};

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
    /// Follow the viewer's eyes with the tracking camera.
    ///
    /// Frames stay in memory unless you record them. Ctrl-C stops.
    Track(track::Options),
    /// Show woven test patterns for a fixed eye position, full screen.
    ///
    /// The lens is on while this runs and the display may change mode. Keys: 1 red/blue,
    /// 2 white/black, 3 depth scene, 4 phase slices, 5 vernier (click the bright bar with one
    /// eye closed; e switches eyes); arrows and -/= move the eye position;
    /// [ ] offset, d/D display delay, p/P pitch, l/L slant; s swaps the eyes; r resets; Escape quits.
    Pattern {
        /// Eye position in cm from the screen centre: right,up,distance.
        #[arg(long, default_value = "0,5,65", value_parser = parse_eye, allow_hyphen_values = true)]
        eye: Eye,
        /// Follow the viewer with the tracking camera. Frames stay in memory.
        #[arg(long, conflicts_with = "eye_stdin")]
        track: bool,
        /// Read eye positions from standard input, one `x y z` line in cm each,
        /// optionally followed by the capture time in seconds since 1970.
        #[arg(long)]
        eye_stdin: bool,
        /// Use the vendor's calibration files from this folder instead of the board's.
        #[arg(long, value_name = "DIR", conflicts_with = "nominal")]
        calibration: Option<PathBuf>,
        /// Use published numbers for a similar panel instead of factory calibration.
        #[arg(long)]
        nominal: bool,
    },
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
        Cmd::Track(options) => track::run(&options)?,
        Cmd::Pattern {
            eye,
            track,
            eye_stdin,
            calibration,
            nominal,
        } => pattern(eye, track, eye_stdin, calibration, nominal)?,
    }
    Ok(())
}

fn set(on: bool) -> Result<()> {
    Session::open()?.set_lens(on)?;
    println!("lens: {}", on_off(on));
    Ok(())
}

fn parse_eye(s: &str) -> Result<Eye, String> {
    let v: Vec<f64> = s
        .split(',')
        .map(|p| p.trim().parse().map_err(|_| format!("not a number: {p}")))
        .collect::<Result<_, _>>()?;
    match v[..] {
        [x, y, z] if z >= 20.0 && v.iter().all(|n| n.is_finite()) => Ok(Eye { x, y, z }),
        _ => Err("expected right,up,distance with a distance of at least 20".into()),
    }
}

fn parse_sample(line: &str) -> Option<EyeSample> {
    let v: Vec<&str> = line.split_whitespace().collect();
    let eye = parse_eye(&v.get(..3)?.join(",")).ok()?;
    let captured = match v.get(3) {
        Some(t) => {
            let since = Duration::try_from_secs_f64(t.parse().ok()?).ok()?;
            SystemTime::UNIX_EPOCH.checked_add(since)
        }
        None => None,
    };
    Some(EyeSample { eye, captured })
}

/// Switches the lens off again however the pattern ends, short of a hard kill.
struct LensOn(Option<Session>);

impl Drop for LensOn {
    fn drop(&mut self) {
        // After a failure or a replug the old session is useless, and it holds the port, so it
        // has to go before a new one can open.
        let off = self.0.take().is_some_and(|mut s| s.set_lens(false).is_ok());
        if !off && let Err(e) = Session::open().and_then(|mut s| s.set_lens(false)) {
            eprintln!("could not switch the lens off ({e}); run `slens off`");
        }
    }
}

fn pattern(
    eye: Eye,
    track: bool,
    eye_stdin: bool,
    calibration: Option<PathBuf>,
    nominal: bool,
) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    ctrlc::set_handler(move || flag.store(true, Relaxed))?;

    let mut live = eye_stdin.then(|| {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().split(b'\n').map_while(Result::ok) {
                if let Some(sample) = parse_sample(&String::from_utf8_lossy(&line))
                    && send.send(sample).is_err()
                {
                    return;
                }
            }
            eprintln!("no more eye positions; staying at the last one");
        });
        receive
    });

    let mut session = Session::open()?;
    let optics = match calibration {
        Some(dir) => Optics::from_dir(&dir)?,
        None if nominal => Optics::nominal(),
        None => Optics::from_board(&mut session)?,
    };
    if track {
        live = Some(track::follow(
            CameraGeometry::from_board(&mut session)?,
            stop.clone(),
        )?);
    }
    if !optics.calibrated {
        println!("uncalibrated: expect a poor image");
    }
    let mut lens = LensOn(Some(session));
    if let Some(s) = &mut lens.0 {
        s.set_lens(true)?;
    }
    let mut lens = Some(lens);
    slens_render::show_pattern(
        optics,
        PatternOptions {
            eye,
            live,
            stop,
            on_exit: Box::new(move || drop(lens.take())),
        },
    )?;
    Ok(())
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}
