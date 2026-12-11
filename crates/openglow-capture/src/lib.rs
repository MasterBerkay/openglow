//! Screen capture backends for OpenGlow.
//!
//! * Windows: DXGI Desktop Duplication. The frame stays on the GPU, is
//!   downscaled there with mipmaps (a real box filter), and only a tiny
//!   image (~100–160 px wide) is copied back to the CPU.
//! * Linux: the xdg-desktop-portal ScreenCast interface with PipeWire. The
//!   compositor hands over shared-memory frames, which are box-filtered down
//!   to the same small image on the CPU. The portal shows a screen picker the
//!   first time; after that a restore token brings the same screen back
//!   without asking.

use openglow_core::engine::{CaptureError, FrameSource, SourceFactory};
use serde::Serialize;

#[cfg(windows)]
mod dxgi;
#[cfg(target_os = "linux")]
mod linux;

#[derive(Clone, Debug, Serialize)]
pub struct MonitorInfo {
    /// Device name such as `\\.\DISPLAY1` (Windows) or a connector such as `DP-1`
    /// (Linux); used in [`openglow_core::Settings::monitor`].
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
    /// HDR is enabled on this monitor.
    pub hdr: bool,
}

/// Lists the monitors that can be captured.
pub fn list_monitors() -> Vec<MonitorInfo> {
    #[cfg(windows)]
    {
        dxgi::list_monitors()
    }
    #[cfg(target_os = "linux")]
    {
        linux::monitors::list()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Vec::new()
    }
}

/// The default capture backend for this platform.
pub struct PlatformCapture {
    /// Smallest width the downscaled image may have.
    pub min_width: u32,
    /// Linux: most frames per second asked from the compositor. Every frame is
    /// copied into shared memory by the compositor, so this is kept modest.
    pub max_fps: u32,
    /// Linux: folder for the portal's restore tokens (normally the app's config
    /// folder). `None` = `$XDG_CONFIG_HOME/dev.openglow.app`.
    pub state_dir: Option<std::path::PathBuf>,
    #[cfg(target_os = "linux")]
    portal: linux::PortalState,
}

impl Default for PlatformCapture {
    fn default() -> Self {
        Self {
            min_width: 96,
            max_fps: 60,
            state_dir: None,
            #[cfg(target_os = "linux")]
            portal: linux::PortalState::default(),
        }
    }
}

impl PlatformCapture {
    /// Uses `dir` for state that must survive a restart (Linux restore tokens).
    pub fn with_state_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.state_dir = Some(dir.into());
        self
    }

    /// A handle the app keeps to ask for a new screen choice later.
    pub fn selector(&self) -> ScreenSelector {
        ScreenSelector {
            state_dir: self.state_dir.clone(),
            #[cfg(target_os = "linux")]
            portal: self.portal.clone(),
        }
    }
}

/// Asks for a new screen choice: on Linux it forgets the screen sharing
/// portal's remembered choice, so the picker shows on the next capture start
/// (restart the capture afterwards). Does nothing on other platforms.
#[derive(Clone)]
pub struct ScreenSelector {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    state_dir: Option<std::path::PathBuf>,
    #[cfg(target_os = "linux")]
    portal: linux::PortalState,
}

impl ScreenSelector {
    pub fn reselect(&self) {
        #[cfg(target_os = "linux")]
        linux::reselect(&self.portal, self.state_dir.clone());
    }
}

impl SourceFactory for PlatformCapture {
    fn open(&self, monitor: Option<&str>) -> Result<Box<dyn FrameSource>, CaptureError> {
        #[cfg(windows)]
        {
            Ok(Box::new(dxgi::DxgiSource::open(monitor, self.min_width)?))
        }
        #[cfg(target_os = "linux")]
        {
            Ok(Box::new(linux::PortalSource::open(self, monitor)?))
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = monitor;
            Err(CaptureError::Failed("screen capture is not implemented on this platform yet".into()))
        }
    }
}
