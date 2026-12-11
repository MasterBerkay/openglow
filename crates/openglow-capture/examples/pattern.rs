//! Strip check without screen capture:
//! `cargo run --release -p openglow-capture --example pattern -- [seconds]`
//! Shows the layout test pattern (left red, top green, right blue, bottom
//! white), then static white, then turns the LEDs off.

use openglow_capture::PlatformCapture;
use openglow_core::config::Mode;
use openglow_core::engine::EngineHandle;
use openglow_core::protocol::Rgb;
use openglow_core::Settings;
use std::time::Duration;

fn main() {
    let secs: f32 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(8.0);
    let mut settings = Settings { mode: Mode::Off, ..Settings::default() };
    let mut engine = EngineHandle::spawn(settings.clone(), Box::new(PlatformCapture::default()));
    std::thread::sleep(Duration::from_millis(500));
    println!("connected={} device={:?}", engine.status().connected, engine.status().device);
    println!("test pattern: left red, top green, right blue");
    engine.test_pattern(Duration::from_secs_f32(secs));
    std::thread::sleep(Duration::from_secs_f32(secs));
    println!("static white");
    settings.mode = Mode::Static;
    settings.static_color = Rgb::new(255, 255, 255);
    engine.update(settings);
    std::thread::sleep(Duration::from_secs_f32(secs));
    engine.stop();
    println!("off");
}
