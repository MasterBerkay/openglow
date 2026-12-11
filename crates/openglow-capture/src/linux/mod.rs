//! Linux capture: xdg-desktop-portal ScreenCast + PipeWire.
//!
//! [`PortalSource::open`] returns at once; a worker thread asks the portal for
//! the screen (a picker the first time, a restore token afterwards), connects
//! to the PipeWire stream and box-filters every frame down to a small BGRA
//! image. [`FrameSource::next_frame`] only picks up the latest small image, so
//! the engine thread never waits for the portal or the compositor.

mod downscale;
pub mod monitors;
mod stream;
mod tokens;

use crate::PlatformCapture;
use openglow_core::color::Frame;
use openglow_core::engine::{CaptureError, FrameSource};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Portal bookkeeping shared by all sources of one [`PlatformCapture`].
#[derive(Clone, Default)]
pub struct PortalState(Arc<Mutex<PortalInner>>);

#[derive(Default)]
struct PortalInner {
    /// A portal request is running (possibly a picker waiting for the user).
    busy: bool,
    /// The user closed the picker for this monitor choice. We don't ask again
    /// until another display is chosen in the settings (or the app restarts),
    /// otherwise the picker would pop up every second.
    declined: Option<String>,
}

impl PortalState {
    fn begin(&self, key: &str) -> Result<(), CaptureError> {
        let mut p = self.0.lock().unwrap();
        if p.busy {
            return Err(CaptureError::Failed("waiting for the screen selection".into()));
        }
        if p.declined.as_deref() == Some(key) {
            return Err(CaptureError::Failed(
                "screen sharing was declined; choose the display again in the settings".into(),
            ));
        }
        p.declined = None;
        p.busy = true;
        Ok(())
    }

    fn finish(&self, key: &str, declined: bool) {
        let mut p = self.0.lock().unwrap();
        p.busy = false;
        if declined {
            p.declined = Some(key.to_string());
        }
    }
}

/// Why the stream ended.
#[derive(Clone, Debug)]
enum Ended {
    Lost(String),
    Failed(String),
}

/// Latest downscaled frame, written by the PipeWire thread.
#[derive(Default)]
struct Latest {
    seq: u64,
    width: usize,
    height: usize,
    bgra: Vec<u8>,
    ended: Option<Ended>,
}

#[derive(Default)]
struct Shared {
    latest: Mutex<Latest>,
    new_frame: Condvar,
    /// The source was dropped: the worker should stop as soon as it can.
    stop: AtomicBool,
}

impl Shared {
    fn end(&self, why: Ended) {
        let mut l = self.latest.lock().unwrap();
        if l.ended.is_none() {
            l.ended = Some(why);
        }
        self.new_frame.notify_all();
    }

    fn publish(&self, width: usize, height: usize, bgra: &[u8]) {
        let mut l = self.latest.lock().unwrap();
        l.width = width;
        l.height = height;
        l.bgra.clear();
        l.bgra.extend_from_slice(bgra);
        l.seq += 1;
        self.new_frame.notify_all();
    }
}

pub struct PortalSource {
    shared: Arc<Shared>,
    quit: pipewire::channel::Sender<()>,
    seen: u64,
    buf: Vec<u8>,
    width: usize,
    height: usize,
}

impl PortalSource {
    pub fn open(cap: &PlatformCapture, monitor: Option<&str>) -> Result<Self, CaptureError> {
        // Token key: the connector name, or "" for "primary monitor".
        let key = monitor.unwrap_or("").to_string();
        cap.portal.begin(&key)?;

        let (quit, quit_rx) = pipewire::channel::channel();
        let shared = Arc::new(Shared::default());
        let config = stream::Config {
            key: key.clone(),
            monitor: monitor.map(str::to_string),
            tokens: tokens::TokenStore::new(cap.state_dir.clone()),
            min_width: cap.min_width.max(1) as usize,
            max_fps: cap.max_fps.clamp(1, 1000),
        };
        let worker_shared = shared.clone();
        let portal = cap.portal.clone();
        let spawned = std::thread::Builder::new()
            .name("openglow-screencast".into())
            .spawn(move || stream::run(config, worker_shared, quit_rx, portal));
        if let Err(e) = spawned {
            cap.portal.finish(&key, false);
            return Err(CaptureError::Failed(format!("could not start the capture thread: {e}")));
        }
        Ok(Self { shared, quit, seen: 0, buf: Vec::new(), width: 0, height: 0 })
    }
}

impl FrameSource for PortalSource {
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<Frame<'_>>, CaptureError> {
        let mut l = self.shared.latest.lock().unwrap();
        if l.seq == self.seen && l.ended.is_none() && !timeout.is_zero() {
            l = self.shared.new_frame.wait_timeout(l, timeout).unwrap().0;
        }
        if let Some(e) = &l.ended {
            return Err(match e.clone() {
                Ended::Lost(m) => CaptureError::Lost(m),
                Ended::Failed(m) => CaptureError::Failed(m),
            });
        }
        if l.seq == self.seen {
            return Ok(None);
        }
        self.seen = l.seq;
        self.width = l.width;
        self.height = l.height;
        self.buf.clear();
        self.buf.extend_from_slice(&l.bgra);
        drop(l);
        Ok(Some(Frame { width: self.width, height: self.height, stride: self.width * 4, bgra: &self.buf }))
    }
}

impl Drop for PortalSource {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wakes the PipeWire loop; it quits and closes the portal session.
        let _ = self.quit.send(());
    }
}
