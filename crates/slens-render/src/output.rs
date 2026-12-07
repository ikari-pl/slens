//! The full-screen output window and the test patterns shown in it.

use crate::motion::Motion;
use crate::renderer::{FORMAT, Frame, Renderer};
use crate::weave::{Eye, PANEL};
use slens_core::calibration::Optics;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

/// `println!` panics when the output is closed, and a panic inside a macOS event handler
/// aborts the process with the lens still on.
macro_rules! say {
    ($($arg:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no SpatialLabs display found")]
    NoPanel,
    #[error("the display has no usable 3840x2160 mode without scaling")]
    NoNativeMode,
    #[error("the output is {0}x{1} pixels instead of 3840x2160, so nothing was woven")]
    NotNative(u32, u32),
    #[error(
        "HDR is on for this display, or its state is unknown; turn HDR off in System \
         Settings > Displays"
    )]
    Hdr,
    #[error("the display was disconnected or left its native mode")]
    DisplayChanged,
    #[error("cannot open the output window: {0}")]
    Window(String),
    #[error("graphics: {0}")]
    Graphics(String),
    #[error("weaving is only implemented on macOS so far")]
    Unsupported,
}

/// Samples older than this, or from the future, are not used to predict movement.
const TRUSTED_AGE: Duration = Duration::from_millis(500);

/// A measured eye position.
#[derive(Debug, Clone, Copy)]
pub struct EyeSample {
    pub eye: Eye,
    /// When the camera saw it, if known.
    pub captured: Option<SystemTime>,
}

pub struct PatternOptions {
    pub eye: Eye,
    /// Measured eye positions, replacing `eye` as they arrive.
    pub live: Option<mpsc::Receiver<EyeSample>>,
    /// Close when this becomes true.
    pub stop: Arc<AtomicBool>,
    /// Runs on every way out, including Quit from the menu, where nothing after
    /// [`show_pattern`] does.
    pub on_exit: Box<dyn FnMut()>,
}

/// Show woven test patterns until Escape, and report frame pacing.
#[cfg(not(target_os = "macos"))]
pub fn show_pattern(_: Optics, _: PatternOptions) -> Result<(), Error> {
    Err(Error::Unsupported)
}

/// Show woven test patterns until Escape, and report frame pacing.
#[cfg(target_os = "macos")]
pub fn show_pattern(optics: Optics, options: PatternOptions) -> Result<(), Error> {
    let display = crate::macos::find_panel().ok_or(Error::NoPanel)?;
    let mode = crate::macos::NativeMode::enter(display).ok_or(Error::NoNativeMode)?;
    let events = EventLoop::new().map_err(|e| Error::Window(e.to_string()))?;
    let frame = Frame::new(&optics, options.eye);
    let mut app = App {
        display,
        refresh_rate: mode.refresh_rate(),
        start: frame,
        frame: Arc::new(Mutex::new(frame)),
        optics: Some(optics),
        live: options.live,
        nudge: Eye {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
        base: options.eye,
        steady: options.eye,
        motion: Arc::default(),
        side: -1.0,
        cursor: (0.0, 0.0),
        stop: options.stop,
        on_exit: options.on_exit,
        recent: VecDeque::new(),
        moved_at: None,
        checked: Instant::now(),
        running: None,
        result: Ok(()),
    };
    events
        .run_app(&mut app)
        .map_err(|e| Error::Window(e.to_string()))?;
    app.result
}

struct Running {
    window: Arc<Window>,
    thread: std::thread::JoinHandle<()>,
    errors: mpsc::Receiver<Error>,
}

struct App {
    display: u32,
    refresh_rate: f64,
    start: Frame,
    frame: Arc<Mutex<Frame>>,
    optics: Option<Optics>,
    live: Option<mpsc::Receiver<EyeSample>>,
    /// `base` averaged over about half a second, for the vernier.
    steady: Eye,
    motion: Arc<Mutex<Motion>>,
    /// Adjustment by keyboard, on top of `base`.
    nudge: Eye,
    base: Eye,
    /// Which eye is looking at the vernier: -1 left, 1 right.
    side: f64,
    cursor: (f64, f64),
    stop: Arc<AtomicBool>,
    on_exit: Box<dyn FnMut()>,
    /// Sideways positions of the last 100 ms or so.
    recent: VecDeque<(SystemTime, f64)>,
    /// When the head last moved sideways, give or take 50 ms.
    moved_at: Option<SystemTime>,
    /// When the display was last checked.
    checked: Instant,
    running: Option<Running>,
    result: Result<(), Error>,
}

impl App {
    #[cfg(target_os = "macos")]
    fn open(&mut self, events: &ActiveEventLoop) -> Result<(), Error> {
        use winit::platform::macos::{MonitorHandleExtMacOS, WindowExtMacOS};
        let monitor = events
            .available_monitors()
            .find(|m| m.native_id() == self.display)
            .ok_or(Error::NoPanel)?;
        let window = events
            .create_window(
                Window::default_attributes()
                    .with_title("slens")
                    .with_decorations(false)
                    .with_position(monitor.position())
                    .with_inner_size(monitor.size()),
            )
            .map_err(|e| Error::Window(e.to_string()))?;
        if crate::macos::hdr_is_on(self.display) != Some(false) {
            return Err(Error::Hdr);
        }
        window.set_simple_fullscreen(true);
        window.set_cursor_visible(false);
        window.focus_window();
        let size = window.inner_size();
        if (size.width, size.height) != PANEL {
            return Err(Error::NotNative(size.width, size.height));
        }
        let window = Arc::new(window);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        // On macOS this has to happen on the main thread; presenting does not.
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| Error::Graphics(e.to_string()))?;
        let optics = self.optics.take().expect("opened once");
        let (frame, stop, rate) = (self.frame.clone(), self.stop.clone(), self.refresh_rate);
        let motion = self.motion.clone();
        let (send, errors) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            // Also when this thread panics, so that the window closes.
            let _stop = StopOnDrop(stop.clone());
            if let Err(e) = present(&instance, &surface, &optics, &frame, &motion, &stop, rate) {
                let _ = send.send(e);
            }
        });
        self.running = Some(Running {
            window,
            thread,
            errors,
        });
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    fn open(&mut self, _: &ActiveEventLoop) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    fn finish(&mut self) {
        self.stop.store(true, Relaxed);
        let Some(running) = self.running.take() else {
            return;
        };
        // Waiting for a frame has no time limit of its own, for example when the display is
        // gone, so do not insist.
        let deadline = Instant::now() + Duration::from_secs(2);
        while !running.thread.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        running.window.set_visible(false);
        let failure = if let Ok(e) = running.errors.try_recv() {
            Some(e)
        } else if !running.thread.is_finished() {
            Some(Error::Graphics("the render thread is stuck".into()))
        } else if running.thread.join().is_err() {
            Some(Error::Graphics("the render thread panicked".into()))
        } else {
            None
        };
        if let (Ok(()), Some(e)) = (&self.result, failure) {
            self.result = Err(e);
        }
    }

    /// Weaving is only right while the display stays as it was when we started.
    #[cfg(target_os = "macos")]
    fn check_display(&self) -> Result<(), Error> {
        use winit::platform::macos::MonitorHandleExtMacOS;
        let window = self.running.as_ref().map(|r| &r.window);
        let here = window
            .and_then(|w| w.current_monitor())
            .is_some_and(|m| m.native_id() == self.display);
        if !here || !crate::macos::in_native_mode(self.display) {
            return Err(Error::DisplayChanged);
        }
        if crate::macos::hdr_is_on(self.display) != Some(false) {
            return Err(Error::Hdr);
        }
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    fn check_display(&self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    fn eye_for(&self, pattern: u32) -> Eye {
        if pattern == VERNIER {
            self.steady
        } else {
            self.base
        }
    }

    /// A click on the vernier's bright bar: print the sample and go to the next strip.
    fn click(&mut self) {
        let mut f = self.frame.lock().unwrap();
        if f.pattern == 0
            && let Some(since) = self.moved_at.and_then(|t| t.elapsed().ok())
        {
            say!(
                "RECOVERED {} ms after the head stopped (includes your reaction time)",
                since.as_millis()
            );
        }
        if f.pattern != VERNIER {
            return;
        }
        let centre = (
            384.0 + 768.0 * f64::from(f.cell % 5),
            360.0 + 720.0 * f64::from(f.cell / 5),
        );
        let (dx, dy) = (self.cursor.0 - centre.0, self.cursor.1 - centre.1);
        if dx.abs() > 360.0 || dy.abs() > 60.0 {
            return;
        }
        say!(
            "SAMPLE side {} cell {} eye {:.3} {:.3} {:.3} pixel {:.0} {:.0} ramp {:+.4} offset {:+.3} pitch {:.5} slant {:.5}",
            if self.side < 0.0 { "L" } else { "R" },
            f.cell,
            f.eye.x,
            f.eye.y,
            f.eye.z,
            self.cursor.0,
            self.cursor.1,
            dx / 720.0,
            f.offset,
            f.pitch,
            f.slant
        );
        f.cell = (f.cell + 1) % 15;
        if f.cell == 0 {
            self.side = -self.side;
            say!(
                "now the {} eye",
                if self.side < 0.0 { "left" } else { "right" }
            );
        }
    }

    fn key(&mut self, key: &Key) {
        let mut f = self.frame.lock().unwrap();
        match key {
            Key::Named(NamedKey::Escape) => self.stop.store(true, Relaxed),
            Key::Named(NamedKey::ArrowLeft) => self.nudge.x -= 0.25,
            Key::Named(NamedKey::ArrowRight) => self.nudge.x += 0.25,
            Key::Named(NamedKey::ArrowUp) => self.nudge.y += 0.5,
            Key::Named(NamedKey::ArrowDown) => self.nudge.y -= 0.5,
            Key::Character(c) => match c.as_str() {
                "1" | "2" | "3" | "4" | "5" => f.pattern = c.parse::<u32>().unwrap() - 1,
                "-" => self.nudge.z -= 1.0,
                "=" | "+" => self.nudge.z += 1.0,
                "[" => f.offset -= 0.02,
                "]" => f.offset += 0.02,
                "p" => f.pitch -= 0.0002,
                "P" => f.pitch += 0.0002,
                "l" => f.slant -= 0.0002,
                "L" => f.slant += 0.0002,
                "d" => f.delay = f.delay.saturating_sub(Duration::from_millis(5)),
                "D" => f.delay += Duration::from_millis(5),
                "e" => self.side = -self.side,
                "s" => f.swap = !f.swap,
                "r" => {
                    self.nudge = Eye {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    };
                    *f = Frame {
                        pattern: f.pattern,
                        ..self.start
                    }
                }
                _ => return,
            },
            _ => return,
        }
        f.nudge = self.nudge;
        f.eye = aim(self.eye_for(f.pattern), self.nudge, self.side, f.pattern);
        if let Some(r) = &self.running {
            r.window.set_cursor_visible(f.pattern == VERNIER);
        }
        say!(
            "eye {:.2} {:.2} {:.2} cm  nudge {:+.2} {:+.2} {:+.2}  offset {:+.2}  pitch {:.4}  slant {:.4}  swap {}  delay {} ms  pattern {}",
            f.eye.x,
            f.eye.y,
            f.eye.z,
            self.nudge.x,
            self.nudge.y,
            self.nudge.z,
            f.offset,
            f.pitch,
            f.slant,
            f.swap,
            f.delay.as_millis(),
            f.pattern + 1
        );
    }
}

const VERNIER: u32 = 4;
/// Half the usual distance between the eyes, cm.
const HALF_IPD: f64 = 3.25;

/// The point to weave for: between the eyes, or one eye for the vernier.
fn moved(eye: Eye, by: Eye) -> Eye {
    Eye {
        x: eye.x + by.x,
        y: eye.y + by.y,
        z: (eye.z + by.z).max(20.0),
    }
}

fn aim(eye: Eye, by: Eye, side: f64, pattern: u32) -> Eye {
    let to_eye = if pattern == VERNIER {
        side * HALF_IPD
    } else {
        0.0
    };
    Eye {
        x: eye.x + by.x + to_eye,
        y: eye.y + by.y,
        z: (eye.z + by.z).max(20.0),
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.running.is_none()
            && let Err(e) = self.open(events)
        {
            self.result = Err(e);
            events.exit();
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let handled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.event(event)));
        if handled.is_err() {
            self.result = Err(Error::Window("input handling panicked".into()));
            self.stop.store(true, Relaxed);
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        (self.on_exit)();
        self.finish();
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if self.running.is_some() && self.checked.elapsed() > Duration::from_secs(1) {
            self.checked = Instant::now();
            if let Err(e) = self.check_display() {
                self.result = Err(e);
                self.stop.store(true, Relaxed);
            }
        }
        if self.stop.load(Relaxed) {
            events.exit();
        }
        self.follow_eyes();
        events.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(4),
        ));
    }
}

impl App {
    fn event(&mut self, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.stop.store(true, Relaxed),
            WindowEvent::Resized(size) if (size.width, size.height) != PANEL => {
                self.result = Err(Error::NotNative(size.width, size.height));
                self.stop.store(true, Relaxed);
            }
            WindowEvent::CursorMoved { position, .. } => self.cursor = (position.x, position.y),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: winit::event::MouseButton::Left,
                ..
            } => self.click(),
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        state: ElementState::Pressed,
                        logical_key,
                        ..
                    },
                ..
            } => self.key(&logical_key),
            _ => {}
        }
    }

    fn follow_eyes(&mut self) {
        let mut fresh = None;
        while let Some(s) = self.live.as_ref().and_then(|l| l.try_recv().ok()) {
            let towards = |a: f64, b: f64| a + 0.06 * (b - a);
            self.steady = Eye {
                x: towards(self.steady.x, s.eye.x),
                y: towards(self.steady.y, s.eye.y),
                z: towards(self.steady.z, s.eye.z),
            };
            fresh = Some(s);
            // Predict only from times that fit this machine's clock. A sender whose clock is
            // off would otherwise push every frame the full extrapolation limit ahead, and
            // after an untimed sample the old timed ones would outvote it.
            let Some(t) = s
                .captured
                .filter(|t| t.elapsed().is_ok_and(|a| a < TRUSTED_AGE))
            else {
                self.motion.lock().unwrap().clear();
                self.recent.clear();
                continue;
            };
            self.motion.lock().unwrap().push(t, s.eye);
            self.recent.push_back((t, s.eye.x));
            if self.recent.len() > 6 {
                self.recent.pop_front();
            }
            let (t0, x0) = self.recent[0];
            let dt = t.duration_since(t0).unwrap_or_default();
            // 3 cm/s is clearly moving and clearly above the tracking noise.
            if (s.eye.x - x0).abs() > 3.0 * dt.as_secs_f64() && !dt.is_zero() {
                self.moved_at = Some(t0 + dt / 2);
            }
        }
        if let Some(s) = fresh {
            self.base = s.eye;
            let mut f = self.frame.lock().unwrap();
            f.eye = aim(self.eye_for(f.pattern), self.nudge, self.side, f.pattern);
        }
    }
}

/// Weave and present on every display refresh until told to stop.
#[cfg(target_os = "macos")]
fn present(
    instance: &wgpu::Instance,
    surface: &wgpu::Surface,
    optics: &Optics,
    frame: &Mutex<Frame>,
    motion: &Mutex<Motion>,
    stop: &AtomicBool,
    refresh_rate: f64,
) -> Result<(), Error> {
    let graphics = |e: &dyn std::fmt::Display| Error::Graphics(e.to_string());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        compatible_surface: Some(surface),
        ..Default::default()
    }))
    .map_err(|e| graphics(&e))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
        .map_err(|e| graphics(&e))?;
    let mut config = surface
        .get_default_config(&adapter, PANEL.0, PANEL.1)
        .ok_or(graphics(&"the GPU cannot draw to this display"))?;
    // Not an sRGB format: the weave works on encoded values.
    config.format = FORMAT;
    config.present_mode = wgpu::PresentMode::Fifo;
    config.desired_maximum_frame_latency = 1;
    let configure = || {
        surface.configure(&device, &config);
        crate::macos::disable_colour_matching(surface);
    };
    configure();
    let renderer = Renderer::new(&device, &queue, FORMAT, optics, "fs");

    // The first second is start-up and not counted.
    let begin = Instant::now() + Duration::from_secs(1);
    let mut ages = Vec::new();
    let mut counted = 0u32;
    let mut last = begin;
    let mut lost = 0;
    while !stop.load(Relaxed) {
        let texture = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                lost += 1;
                if lost > 100 {
                    return Err(Error::Graphics("the output surface keeps failing".into()));
                }
                std::thread::sleep(Duration::from_millis(10));
                configure();
                continue;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return Err(Error::Graphics("the output surface is invalid".into()));
            }
            _ => {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
        };
        lost = 0;
        let view = texture.texture.create_view(&Default::default());
        let mut now = *frame.lock().unwrap();
        let newest = {
            let motion = motion.lock().unwrap();
            let seen = SystemTime::now() + now.delay;
            if now.pattern != VERNIER
                && let Some(eye) = motion.at(seen)
            {
                now.eye = moved(eye, now.nudge);
            }
            motion.newest()
        };
        queue.submit([renderer.draw(&device, &queue, &view, &now)]);
        queue.present(texture);
        if let Some(age) = newest.and_then(|t| t.elapsed().ok()) {
            ages.push(age);
        }
        if Instant::now() > begin {
            counted += 1;
            last = Instant::now();
        }
    }
    ages.sort();
    if let (Some(median), Some(p95)) = (ages.get(ages.len() / 2), ages.get(ages.len() * 95 / 100)) {
        say!(
            "camera to drawing: median {} ms, 95% within {} ms (the display adds more)",
            median.as_millis(),
            p95.as_millis()
        );
    }
    let seconds = (last - begin).as_secs_f64();
    if seconds > 1.0 {
        say!(
            "{counted} frames in {seconds:.1} s; the display refreshed about {:.0} times",
            seconds * refresh_rate
        );
    }
    Ok(())
}
