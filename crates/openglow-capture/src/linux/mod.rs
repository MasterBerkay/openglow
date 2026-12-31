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

use crate::{PlatformCapture, WrongScreen};
use openglow_core::color::Frame;
use openglow_core::engine::{CaptureError, FrameSource};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// A portal request without an answer for this long is given up and asked
/// again. (The KDE portal sometimes never answers a request made right after
/// unlocking.)
const PORTAL_TIMEOUT: Duration = Duration::from_secs(120);

/// Portal bookkeeping shared by all sources of one [`PlatformCapture`].
#[derive(Clone, Default)]
pub struct PortalState(Arc<Mutex<PortalInner>>);

#[derive(Default)]
struct PortalInner {
    /// A portal request is running (possibly a picker waiting for the user)
    /// since this moment.
    busy: Option<Instant>,
    /// Bumped when a running request is abandoned; a worker whose generation
    /// is no longer current must not touch the shared state any more.
    generation: u64,
    /// The answer to the picker for this monitor choice was no use. We don't ask
    /// again until another display is chosen in the settings (or the app
    /// restarts), otherwise the picker would pop up every second.
    refused: Option<(String, Refusal)>,
    /// Called when the user shared another screen than the chosen one.
    on_wrong_screen: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// An answer to the screen picker that OpenGlow cannot use.
#[derive(Clone, Debug, PartialEq)]
enum Refusal {
    /// The user closed the picker.
    Declined,
    WrongScreen(WrongScreen),
}

impl Refusal {
    fn message(&self) -> String {
        match self {
            Refusal::Declined => {
                "screen sharing was declined; use \"Choose again\" or pick another display".into()
            }
            Refusal::WrongScreen(w) => w.to_string(),
        }
    }
}

impl PortalState {
    /// Starts a portal request and returns its generation.
    fn begin(&self, key: &str) -> Result<u64, CaptureError> {
        let mut p = self.0.lock().unwrap();
        if let Some(since) = p.busy {
            if since.elapsed() < PORTAL_TIMEOUT {
                return Err(CaptureError::Failed(
                    "waiting for the screen selection: answer the screen sharing window, \
                     or use \"Choose again\""
                        .into(),
                ));
            }
            log::warn!("the screen sharing portal did not answer; asking again");
            p.generation += 1;
        }
        if let Some((_, refusal)) = p.refused.as_ref().filter(|(refused, _)| refused == key) {
            return Err(CaptureError::Failed(refusal.message()));
        }
        p.refused = None;
        p.busy = Some(Instant::now());
        Ok(p.generation)
    }

    /// Whether a worker of `generation` still owns the request.
    fn is_current(&self, generation: u64) -> bool {
        self.0.lock().unwrap().generation == generation
    }

    fn finish(&self, generation: u64, key: &str, refusal: Option<Refusal>) {
        let mut p = self.0.lock().unwrap();
        if p.generation != generation {
            return; // abandoned: a newer request owns the state
        }
        p.busy = None;
        let wrong_screen = matches!(refusal, Some(Refusal::WrongScreen(_)));
        p.refused = refusal.map(|r| (key.to_string(), r));
        let notify = p.on_wrong_screen.clone().filter(|_| wrong_screen);
        drop(p); // the callback may look at the state
        if let Some(notify) = notify {
            notify();
        }
    }

    /// The other screen the user shared, while that is why nothing is captured.
    pub fn wrong_screen(&self) -> Option<WrongScreen> {
        match &self.0.lock().unwrap().refused {
            Some((_, Refusal::WrongScreen(w))) => Some(w.clone()),
            _ => None,
        }
    }

    pub fn on_wrong_screen(&self, notify: impl Fn() + Send + Sync + 'static) {
        self.0.lock().unwrap().on_wrong_screen = Some(Arc::new(notify));
    }

    /// Forgets every pending request and refusal, so the next open asks again.
    pub fn reset(&self) {
        let mut p = self.0.lock().unwrap();
        p.generation += 1;
        p.busy = None;
        p.refused = None;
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
        let generation = cap.portal.begin(&key)?;

        let (quit, quit_rx) = pipewire::channel::channel();
        let shared = Arc::new(Shared::default());
        let config = stream::Config {
            key: key.clone(),
            monitor: monitor.map(str::to_string),
            tokens: tokens::TokenStore::new(cap.state_dir.clone()),
            min_width: cap.min_width.max(1) as usize,
            max_fps: cap.max_fps.clamp(1, 1000),
            generation,
        };
        let worker_shared = shared.clone();
        let portal = cap.portal.clone();
        let spawned = std::thread::Builder::new()
            .name("openglow-screencast".into())
            .spawn(move || stream::run(config, worker_shared, quit_rx, portal));
        if let Err(e) = spawned {
            cap.portal.finish(generation, &key, None);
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

    /// Setting the portal up again may show its picker, so keep the stream
    /// running while the LEDs are off for a lock or the screensaver.
    fn keep_during_blackout(&self) -> bool {
        true
    }
}

/// Forgets the remembered screen choices so the next capture shows the picker.
pub fn reselect(cap_state: &PortalState, state_dir: Option<std::path::PathBuf>) {
    cap_state.reset();
    tokens::TokenStore::new(state_dir).clear();
}

impl Drop for PortalSource {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wakes the PipeWire loop; it quits and closes the portal session.
        let _ = self.quit.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_request_at_a_time_until_reset() {
        let p = PortalState::default();
        let first = p.begin("").unwrap();
        assert!(p.begin("").is_err(), "second request while the first is pending");
        p.reset();
        let second = p.begin("").unwrap();
        assert_ne!(first, second);
        // The abandoned worker finishing late must not clear the new request.
        p.finish(first, "", None);
        assert!(p.begin("").is_err());
        p.finish(second, "", None);
        assert!(p.begin("").is_ok());
    }

    #[test]
    fn declined_is_not_asked_again_for_the_same_display() {
        let p = PortalState::default();
        let g = p.begin("DP-1").unwrap();
        p.finish(g, "DP-1", Some(Refusal::Declined));
        assert!(p.begin("DP-1").is_err());
        let g = p.begin("DP-2").unwrap();
        p.finish(g, "DP-2", None);
        p.reset();
        assert!(p.begin("DP-1").is_ok());
    }

    fn wrong() -> WrongScreen {
        WrongScreen { picked: "DP-2".into(), wanted: "DP-1".into() }
    }

    #[test]
    fn a_wrong_screen_is_not_asked_again_until_the_user_acts() {
        let p = PortalState::default();
        let g = p.begin("").unwrap();
        p.finish(g, "", Some(Refusal::WrongScreen(wrong())));
        for _ in 0..3 {
            assert!(p.begin("").is_err(), "the picker would pop up again");
        }
        assert_eq!(p.wrong_screen(), Some(wrong()));
        // Another display in the settings.
        assert!(p.begin("DP-2").is_ok());
        assert_eq!(p.wrong_screen(), None);
        // "Choose again".
        let p = PortalState::default();
        let g = p.begin("").unwrap();
        p.finish(g, "", Some(Refusal::WrongScreen(wrong())));
        p.reset();
        assert_eq!(p.wrong_screen(), None);
        assert!(p.begin("").is_ok());
    }

    #[test]
    fn the_app_hears_about_a_wrong_screen_once() {
        let p = PortalState::default();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (seen, state) = (calls.clone(), p.clone());
        p.on_wrong_screen(move || {
            assert!(state.wrong_screen().is_some());
            seen.fetch_add(1, Ordering::SeqCst);
        });
        let g = p.begin("").unwrap();
        p.finish(g, "", Some(Refusal::WrongScreen(wrong())));
        let _ = p.begin("");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
