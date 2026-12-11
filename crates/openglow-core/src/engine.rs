//! Background loop: capture → colours → strip.
//!
//! Runs on its own thread. The UI talks to it through [`EngineHandle`]:
//! settings updates go in over a channel, status comes out through a
//! shared [`Status`] snapshot.

use crate::color::{Frame, Processor};
use crate::config::{Mode, Settings};
use crate::device::Strip;
use crate::protocol::{DeviceInfo, Rgb};
use hidapi::HidApi;
use serde::Serialize;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    /// The capture has to be recreated (resolution change, UAC prompt, fullscreen switch …).
    #[error("capture lost: {0}")]
    Lost(String),
    #[error("capture failed: {0}")]
    Failed(String),
}

/// A platform screen capture. Created and used on the engine thread only.
pub trait FrameSource {
    /// Waits up to `timeout` for a new screen image. `Ok(None)` = screen unchanged.
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<Frame<'_>>, CaptureError>;

    /// Keep this source open while the LEDs are forced off (lock, screensaver …)
    /// instead of releasing it. For captures that are expensive or need user
    /// interaction to set up again, such as the Linux screen sharing portal.
    fn keep_during_blackout(&self) -> bool {
        false
    }
}

/// Creates frame sources on the engine thread (COM objects must stay there).
pub trait SourceFactory: Send + 'static {
    fn open(&self, monitor: Option<&str>) -> Result<Box<dyn FrameSource>, CaptureError>;
}

/// Why the LEDs are temporarily forced off. Several can be active at once;
/// the LEDs come back when all of them have cleared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Blackout {
    /// The system is shutting down, restarting or logging off.
    Shutdown,
    Sleep,
    DisplayOff,
    Locked,
    Screensaver,
}

impl Blackout {
    const ALL: [Blackout; 5] =
        [Blackout::Shutdown, Blackout::Sleep, Blackout::DisplayOff, Blackout::Locked, Blackout::Screensaver];

    fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub connected: bool,
    pub device: Option<DeviceInfo>,
    pub capturing: bool,
    /// Updates per second actually sent to the strip.
    pub fps: f32,
    /// Average CPU time per loop iteration (capture + colours + USB), in milliseconds.
    pub frame_ms: f32,
    /// New screen images received per second.
    pub capture_fps: f32,
    pub error: Option<String>,
    /// Black bars currently being ignored.
    pub crop: crate::color::Crop,
    /// Active reasons the LEDs are forced off.
    pub blackout: Vec<Blackout>,
    pub colors: Vec<Rgb>,
}

enum Command {
    Update(Settings),
    TestPattern(Duration),
    RestartCapture,
    Blackout { reason: Blackout, active: bool, ack: Option<Sender<()>> },
    Stop,
}

/// Cheap, cloneable handle for other threads (e.g. the power watcher).
#[derive(Clone)]
pub struct EngineController {
    tx: Sender<Command>,
}

impl EngineController {
    pub fn blackout(&self, reason: Blackout, active: bool) {
        let _ = self.tx.send(Command::Blackout { reason, active, ack: None });
    }

    /// Turns the LEDs off and waits until the "off" frame has been sent
    /// (for shutdown and sleep, where the process may stop right after).
    pub fn blackout_and_wait(&self, reason: Blackout, timeout: Duration) -> bool {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self.tx.send(Command::Blackout { reason, active: true, ack: Some(ack_tx) }).is_err() {
            return false;
        }
        ack_rx.recv_timeout(timeout).is_ok()
    }
}

pub struct EngineHandle {
    tx: Sender<Command>,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
}

impl EngineHandle {
    pub fn spawn(settings: Settings, factory: Box<dyn SourceFactory>) -> Self {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new(Status::default()));
        let st = status.clone();
        let thread = thread::Builder::new()
            .name("openglow-engine".into())
            .spawn(move || run(settings, factory, rx, st))
            .expect("spawn engine thread");
        Self { tx, status, thread: Some(thread) }
    }

    pub fn controller(&self) -> EngineController {
        EngineController { tx: self.tx.clone() }
    }

    pub fn update(&self, settings: Settings) {
        let _ = self.tx.send(Command::Update(settings));
    }

    /// Shows the layout test pattern (left red, top green, right blue, bottom white).
    pub fn test_pattern(&self, duration: Duration) {
        let _ = self.tx.send(Command::TestPattern(duration));
    }

    /// Closes the screen capture and opens it again (e.g. after the user asked
    /// to pick another screen).
    pub fn restart_capture(&self) {
        let _ = self.tx.send(Command::RestartCapture);
    }

    pub fn status(&self) -> Status {
        self.status.lock().map(|s| s.clone()).unwrap_or_default()
    }

    /// Turns the LEDs off and stops the thread.
    pub fn stop(&mut self) {
        let _ = self.tx.send(Command::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn test_pattern_colors(settings: &Settings) -> Vec<Rgb> {
    use crate::layout::Side;
    settings
        .layout
        .edges
        .iter()
        .flat_map(|e| {
            let c = match e.side {
                Side::Left => Rgb::new(255, 0, 0),
                Side::Top => Rgb::new(0, 255, 0),
                Side::Right => Rgb::new(0, 0, 255),
                Side::Bottom => Rgb::new(255, 255, 255),
            };
            std::iter::repeat_n(c, e.count as usize)
        })
        .collect()
}

fn run(mut settings: Settings, factory: Box<dyn SourceFactory>, rx: Receiver<Command>, status: Arc<Mutex<Status>>) {
    let mut api = match HidApi::new() {
        Ok(api) => Some(api),
        Err(e) => {
            log::error!("hidapi init failed: {e}");
            None
        }
    };
    let mut strip: Option<Strip> = None;
    let mut next_device_try = Instant::now();
    let mut source: Option<Box<dyn FrameSource>> = None;
    let mut next_source_try = Instant::now();
    let mut proc = Processor::new(&settings);
    let mut last_sent: Vec<Rgb> = Vec::new();
    let mut last_send_at = Instant::now();
    let mut test_until: Option<Instant> = None;
    let mut last_tick = Instant::now();
    let mut error: Option<String> = None;
    let mut blackout: u8 = 0;

    // Rolling statistics for the status display.
    let mut stat_window = Instant::now();
    let mut sends = 0u32;
    let mut work = Duration::ZERO;
    let mut frames = 0u32;
    let mut iterations = 0u32;
    let (mut fps, mut frame_ms, mut capture_fps) = (0.0f32, 0.0f32, 0.0f32);

    loop {
        // --- commands -------------------------------------------------------
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                Command::Update(new) => {
                    let new = new.sanitized();
                    if new.monitor != settings.monitor || new.mode != Mode::Screen {
                        source = None;
                        next_source_try = Instant::now();
                    }
                    proc.configure(&new);
                    settings = new;
                    last_sent.clear(); // force a resend
                }
                Command::TestPattern(d) => {
                    test_until = Some(Instant::now() + d);
                    last_sent.clear();
                }
                Command::RestartCapture => {
                    source = None;
                    error = None;
                    next_source_try = Instant::now();
                }
                Command::Blackout { reason, active, ack } => {
                    let was = blackout;
                    if active {
                        blackout |= reason.bit();
                    } else {
                        blackout &= !reason.bit();
                    }
                    if blackout != 0 && was == 0 {
                        // Off right now, not at the next tick.
                        if let Some(s) = &strip {
                            let _ = s.set_leds(&vec![Rgb::BLACK; proc.led_count()]);
                        }
                        last_sent = vec![Rgb::BLACK; proc.led_count()];
                        last_send_at = Instant::now();
                        if !source.as_ref().is_some_and(|s| s.keep_during_blackout()) {
                            source = None; // release the screen capture while off
                        }
                        proc.reset_smoothing();
                        log::info!("LEDs off: {reason:?}");
                    } else if blackout == 0 && was != 0 {
                        next_source_try = Instant::now();
                        log::info!("LEDs back on");
                    }
                    if let Some(ack) = ack {
                        let _ = ack.send(());
                    }
                }
                Command::Stop => {
                    if let Some(s) = &strip {
                        let _ = s.set_leds(&vec![Rgb::BLACK; proc.led_count()]);
                    }
                    return;
                }
            }
        }

        // --- device ---------------------------------------------------------
        if strip.is_none() && Instant::now() >= next_device_try {
            next_device_try = Instant::now() + Duration::from_secs(2);
            if let Some(api) = api.as_mut() {
                match Strip::open_first(api) {
                    Ok(s) => {
                        log::info!("strip connected: {:?}", s.info);
                        strip = Some(s);
                        last_sent.clear();
                    }
                    Err(e) => log::debug!("no strip: {e}"),
                }
            }
        }

        let tick = Duration::from_secs_f32(1.0 / settings.fps as f32);
        let started = Instant::now();
        let dt = started.duration_since(last_tick).as_secs_f32().min(0.25);
        last_tick = started;

        // --- colours --------------------------------------------------------
        let testing = test_until.is_some_and(|t| Instant::now() < t);
        if !testing {
            test_until = None;
        }
        let mut capturing = false;
        let colors = if blackout != 0 {
            vec![Rgb::BLACK; proc.led_count()]
        } else if testing {
            test_pattern_colors(&settings)
        } else {
            match settings.mode {
                Mode::Off => proc.set_uniform(Rgb::BLACK),
                Mode::Static => proc.set_uniform(settings.static_color),
                Mode::Screen => {
                    if source.is_none() && Instant::now() >= next_source_try {
                        next_source_try = Instant::now() + Duration::from_secs(1);
                        match factory.open(settings.monitor.as_deref()) {
                            Ok(s) => {
                                source = Some(s);
                                error = None;
                            }
                            Err(e) => error = Some(e.to_string()),
                        }
                    }
                    if let Some(src) = source.as_mut() {
                        capturing = true;
                        // Non-blocking: pacing is done by the sleep at the end of the loop.
                        match src.next_frame(Duration::ZERO) {
                            Ok(Some(frame)) => {
                                proc.ingest(&frame);
                                frames += 1;
                            }
                            Ok(None) => {}
                            Err(e) => {
                                log::warn!("{e}");
                                error = Some(e.to_string());
                                source = None;
                            }
                        }
                    }
                }
            }
            proc.step(dt)
        };

        // --- send -----------------------------------------------------------
        let changed = colors != last_sent;
        if changed || last_send_at.elapsed() > Duration::from_secs(1) {
            if let Some(s) = &strip {
                match s.set_leds(&colors) {
                    Ok(()) => {
                        sends += 1;
                        last_send_at = Instant::now();
                        last_sent = colors.clone();
                    }
                    Err(e) => {
                        log::warn!("strip write failed, reconnecting: {e}");
                        strip = None;
                    }
                }
            }
        }
        work += started.elapsed();
        iterations += 1;

        // --- status ---------------------------------------------------------
        if stat_window.elapsed() >= Duration::from_secs(1) {
            let secs = stat_window.elapsed().as_secs_f32();
            fps = sends as f32 / secs;
            frame_ms = if iterations > 0 { work.as_secs_f32() * 1000.0 / iterations as f32 } else { 0.0 };
            capture_fps = frames as f32 / secs;
            sends = 0;
            frames = 0;
            iterations = 0;
            work = Duration::ZERO;
            stat_window = Instant::now();
        }
        if let Ok(mut st) = status.lock() {
            st.connected = strip.is_some();
            st.device = strip.as_ref().and_then(|s| s.info.clone());
            st.capturing = capturing;
            st.fps = fps;
            st.frame_ms = frame_ms;
            st.capture_fps = capture_fps;
            st.error = error.clone();
            st.crop = proc.crop();
            st.blackout = Blackout::ALL.into_iter().filter(|b| blackout & b.bit() != 0).collect();
            st.colors = colors;
        }

        // --- pacing ---------------------------------------------------------
        let elapsed = started.elapsed();
        if elapsed < tick {
            thread::sleep(tick - elapsed);
        }
    }
}
