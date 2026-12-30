//! User settings (serialised to JSON by the app).

use crate::layout::Layout;
use crate::protocol::Rgb;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Follow the screen.
    Screen,
    /// One fixed colour.
    Static,
    /// LEDs off.
    Off,
}

/// Order in which the strip expects the colour channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorOrder {
    Rgb,
    Rbg,
    Grb,
    Gbr,
    Brg,
    Bgr,
}

impl ColorOrder {
    pub fn apply(self, c: Rgb) -> Rgb {
        let Rgb { r, g, b } = c;
        match self {
            ColorOrder::Rgb => Rgb::new(r, g, b),
            ColorOrder::Rbg => Rgb::new(r, b, g),
            ColorOrder::Grb => Rgb::new(g, r, b),
            ColorOrder::Gbr => Rgb::new(g, b, r),
            ColorOrder::Brg => Rgb::new(b, r, g),
            ColorOrder::Bgr => Rgb::new(b, g, r),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    pub static_color: Rgb,
    /// Capture device name such as `\\.\DISPLAY1`; `None` = primary monitor.
    pub monitor: Option<String>,
    /// Updates per second sent to the strip (capture is throttled to this).
    pub fps: u32,
    /// Overall brightness, 0..1.
    pub brightness: f32,
    /// Smoothing time constant in milliseconds (0 = none).
    pub smoothing_ms: f32,
    /// Saturation multiplier (1 = unchanged).
    pub saturation: f32,
    /// Gamma applied to the sampled colour (1 = unchanged, >1 = more contrast).
    pub gamma: f32,
    /// Colours darker than this (0..1) become black.
    pub black_level: f32,
    /// Maximum total output as a fraction of "all LEDs full white".
    /// 0.33 matches the vendor's per-LED limit in the worst case.
    pub power_limit: f32,
    /// Per-channel gain for white balance.
    pub white_balance: [f32; 3],
    pub color_order: ColorOrder,
    /// Ignore black bars (letterbox/pillarbox) when sampling.
    pub letterbox: bool,
    /// How much light the whole picture adds to every LED (0..1).
    /// 0 = pure edge ambilight; higher = the whole room takes on the scene's mood.
    pub ambience: f32,
    /// How strongly the picture's colours are brought out (0..1). 0 = the plain average
    /// of the screen; higher = purer and, in dim scenes, brighter colours.
    pub vivid: f32,
    pub layout: Layout,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Screen,
            static_color: Rgb::new(255, 140, 60),
            monitor: None,
            fps: 60,
            brightness: 1.0,
            smoothing_ms: 500.0,
            saturation: 1.3,
            gamma: 1.3,
            black_level: 0.04,
            power_limit: 0.33,
            white_balance: [1.0, 1.0, 1.0],
            color_order: ColorOrder::Rgb,
            letterbox: true,
            ambience: 0.05,
            vivid: 0.8,
            layout: Layout::default(),
        }
    }
}

impl Settings {
    /// Brings every value into a sane range (e.g. after loading a hand-edited file).
    pub fn sanitized(mut self) -> Self {
        self.fps = self.fps.clamp(10, 144);
        self.brightness = self.brightness.clamp(0.0, 1.0);
        self.smoothing_ms = self.smoothing_ms.clamp(0.0, 2000.0);
        self.saturation = self.saturation.clamp(0.0, 3.0);
        self.gamma = self.gamma.clamp(0.3, 3.0);
        self.black_level = self.black_level.clamp(0.0, 0.5);
        self.ambience = self.ambience.clamp(0.0, 1.0);
        self.vivid = self.vivid.clamp(0.0, 1.0);
        self.power_limit = self.power_limit.clamp(0.05, 1.0);
        for g in &mut self.white_balance {
            *g = g.clamp(0.0, 1.0);
        }
        self.layout.depth = self.layout.depth.clamp(0.02, 0.5);
        self.layout.edges.retain(|e| e.count > 0);
        self
    }
}
