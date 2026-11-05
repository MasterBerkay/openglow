//! Core of OpenGlow: everything that is not platform specific.
//!
//! * [`protocol`] – the "RB"/"SC" wire format spoken by the strip controller
//! * [`device`]   – finding and talking to the strip over USB HID
//! * [`layout`]   – where each LED sits around the screen
//! * [`color`]    – turning a small screen image into LED colours
//! * [`engine`]   – the background loop tying capture, colour and device together
//!
//! Screen capture lives in the separate `openglow-capture` crate and plugs in
//! through [`engine::FrameSource`].

pub mod color;
pub mod config;
pub mod device;
pub mod engine;
pub mod layout;
pub mod protocol;

pub use config::Settings;
pub use protocol::Rgb;
