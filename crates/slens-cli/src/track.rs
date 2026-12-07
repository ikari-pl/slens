//! `slens track`.

use anyhow::{Result, anyhow};
use slens_core::Session;
use slens_core::calibration::CameraGeometry;
use slens_render::{Eye, EyeSample};
use slens_track::{Detector, Frame, clip, locate, open_camera};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant, SystemTime};

#[derive(clap::Args)]
pub struct Options {
    /// Save the camera frames to this new file (about 37 MB per second). It will show your
    /// face and the room: keep it private.
    #[arg(long, value_name = "FILE", conflicts_with = "replay")]
    record: Option<PathBuf>,
    /// Use a recorded clip instead of the camera.
    #[arg(long, value_name = "FILE")]
    replay: Option<PathBuf>,
    /// Stop after this many seconds.
    #[arg(long, default_value_t = 30.0)]
    seconds: f64,
    /// Print one line per frame with everything measured, for analysis.
    #[arg(long)]
    csv: bool,
}

/// Track in the background, sending believable positions until the receiver is gone.
///
/// If tracking fails, `stop` is set: weaving for a position that no longer follows the
/// viewer would look like a broken display rather than a stopped tracker.
pub fn follow(geometry: CameraGeometry, stop: Arc<AtomicBool>) -> Result<Receiver<EyeSample>> {
    let mut detector = Detector::new()?;
    let frames = open_camera()?;
    let (send, receive) = channel();
    std::thread::spawn(move || {
        let fail = |why: String| {
            eprintln!("tracking stopped: {why}");
            stop.store(true, Relaxed);
        };
        loop {
            let frame = match frames.recv_timeout(Duration::from_secs(3)) {
                Ok(f) => f,
                Err(RecvTimeoutError::Timeout) => return fail("the camera sends no frames".into()),
                Err(RecvTimeoutError::Disconnected) => return fail("the camera stopped".into()),
            };
            let p = match detector.find(&frame.luma) {
                Ok(Some(faces)) => locate(&geometry, faces),
                Ok(None) => continue,
                Err(e) => return fail(e.to_string()),
            };
            let [x, y, z] = p.eyes;
            let believable =
                (5.0..8.0).contains(&p.apart) && p.miss < 8.0 && (25.0..150.0).contains(&z);
            let sample = EyeSample {
                eye: Eye { x, y, z },
                captured: Some(frame.captured),
            };
            if believable && send.send(sample).is_err() {
                return;
            }
        }
    });
    Ok(receive)
}

pub fn run(options: &Options) -> Result<()> {
    let length = Duration::try_from_secs_f64(options.seconds)?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    ctrlc::set_handler(move || flag.store(true, Relaxed))?;

    let geometry = CameraGeometry::from_board(&mut Session::open()?)?;
    let mut report = Report::new(Detector::new()?, geometry, options.csv)?;

    if let Some(path) = &options.replay {
        for frame in clip::Reader::open(path)? {
            if stop.load(Relaxed) {
                break;
            }
            report.frame(&frame?, false)?;
        }
        return report.finish();
    }

    // The camera first: if it cannot open, no empty clip is left behind to block a retry.
    let frames = open_camera()?;
    let mut writer = options
        .record
        .as_deref()
        .map(clip::Writer::create)
        .transpose()?;
    if writer.is_some() {
        eprintln!("recording for {} s", options.seconds);
    }
    let start = Instant::now();
    while start.elapsed() < length && !stop.load(Relaxed) {
        let frame = match frames.recv_timeout(Duration::from_secs(3)) {
            Ok(f) => f,
            Err(RecvTimeoutError::Timeout) => return Err(anyhow!("the camera sends no frames")),
            Err(RecvTimeoutError::Disconnected) => return Err(anyhow!("the camera stopped")),
        };
        // Detect nothing while recording, so that no frame is lost to it.
        match &mut writer {
            Some(w) => {
                w.write(&frame)?;
                report.frames += 1;
            }
            None => report.frame(&frame, true)?,
        }
    }
    if let Some(w) = writer {
        w.finish()?;
        eprintln!(
            "{} frames in {:.1} s",
            report.frames,
            start.elapsed().as_secs_f64()
        );
        return Ok(());
    }
    report.finish()
}

struct Report {
    detector: Detector,
    geometry: CameraGeometry,
    csv: bool,
    frames: u32,
    found: u32,
    work: Vec<Duration>,
    ages: Vec<Duration>,
    printed: Instant,
}

impl Report {
    fn new(detector: Detector, geometry: CameraGeometry, csv: bool) -> Result<Self> {
        if csv {
            writeln!(
                std::io::stdout(),
                "time,x,y,z,apart,miss,score1,score2,l1x,l1y,r1x,r1y,l2x,l2y,r2x,r2y"
            )?;
        }
        Ok(Self {
            detector,
            geometry,
            csv,
            frames: 0,
            found: 0,
            work: Vec::new(),
            ages: Vec::new(),
            printed: Instant::now(),
        })
    }

    fn frame(&mut self, frame: &Frame, live: bool) -> Result<()> {
        let start = Instant::now();
        let faces = self.detector.find(&frame.luma)?;
        self.work.push(start.elapsed());
        self.frames += 1;
        let Some([a, b]) = faces else {
            return Ok(());
        };
        self.found += 1;
        let p = locate(&self.geometry, [a, b]);
        if live && let Ok(age) = frame.captured.elapsed() {
            self.ages.push(age);
        }
        let [x, y, z] = p.eyes;
        if self.csv {
            let t = frame.captured.duration_since(SystemTime::UNIX_EPOCH)?;
            let pixels: Vec<String> = [a, b]
                .iter()
                .flat_map(|f| f.eyes.as_flattened().to_vec())
                .map(|v| format!("{v:.3}"))
                .collect();
            writeln!(
                std::io::stdout(),
                "{:.4},{x:.3},{y:.3},{z:.3},{:.3},{:.3},{:.3},{:.3},{}",
                t.as_secs_f64(),
                p.apart,
                p.miss,
                a.score,
                b.score,
                pixels.join(",")
            )?;
        } else if self.printed.elapsed() > Duration::from_millis(500) {
            self.printed = Instant::now();
            println!(
                "eyes {x:5.1} {y:5.1} {z:5.1} cm  {:.1} cm apart  rays miss by {:.1} mm",
                p.apart, p.miss
            );
        }
        Ok(())
    }

    fn finish(mut self) -> Result<()> {
        let mut summary = |name: &str, times: fn(&mut Self) -> &mut Vec<Duration>| {
            let t = times(&mut self);
            t.sort();
            if let (Some(median), Some(p99)) = (t.get(t.len() / 2), t.get(t.len() * 99 / 100)) {
                eprintln!("{name}: median {median:.1?}, 99% within {p99:.1?}");
            }
        };
        summary("detection time", |r| &mut r.work);
        summary("camera to eye position", |r| &mut r.ages);
        eprintln!("eyes found in {} of {} frames", self.found, self.frames);
        Ok(())
    }
}
