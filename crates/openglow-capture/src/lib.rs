//! Screen capture backends for OpenGlow.
//!
//! * Windows: DXGI Desktop Duplication. The frame stays on the GPU, is
//!   downscaled there with mipmaps (a real box filter), and only a tiny
//!   image (~100–160 px wide) is copied back to the CPU.
//! * Linux: planned (PipeWire / wlr-screencopy).

use openglow_core::engine::{CaptureError, FrameSource, SourceFactory};
use serde::Serialize;

#[cfg(windows)]
mod dxgi;

#[derive(Clone, Debug, Serialize)]
pub struct MonitorInfo {
    /// Device name such as `\\.\DISPLAY1`; used in [`openglow_core::Settings::monitor`].
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
    /// Windows HDR is enabled on this monitor.
    pub hdr: bool,
}

/// Lists the monitors that can be captured.
pub fn list_monitors() -> Vec<MonitorInfo> {
    #[cfg(windows)]
    {
        dxgi::list_monitors()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// The default capture backend for this platform.
pub struct PlatformCapture {
    /// Smallest width the downscaled image may have.
    pub min_width: u32,
}

impl Default for PlatformCapture {
    fn default() -> Self {
        Self { min_width: 96 }
    }
}

impl SourceFactory for PlatformCapture {
    fn open(&self, monitor: Option<&str>) -> Result<Box<dyn FrameSource>, CaptureError> {
        #[cfg(windows)]
        {
            Ok(Box::new(dxgi::DxgiSource::open(monitor, self.min_width)?))
        }
        #[cfg(not(windows))]
        {
            let _ = monitor;
            Err(CaptureError::Failed("screen capture is not implemented on this platform yet".into()))
        }
    }
}
