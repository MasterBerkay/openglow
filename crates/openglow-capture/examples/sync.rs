//! Headless end-to-end test: `cargo run --release -p openglow-capture --example sync -- [seconds]`
//! Syncs the primary monitor to the strip and prints statistics every second.

use openglow_capture::{PlatformCapture, list_monitors};
use openglow_core::Settings;
use openglow_core::engine::EngineHandle;
use std::time::Duration;

fn main() {
    let secs: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(20);
    for m in list_monitors() {
        println!("monitor {} {}x{}{}{}", m.name, m.width, m.height, if m.primary { " (primary)" } else { "" }, if m.hdr { " HDR" } else { "" });
    }
    let mut settings = Settings::default();
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<f32>().ok());
    if let Some(v) = env("OPENGLOW_GAMMA") { settings.gamma = v; }
    if let Some(v) = env("OPENGLOW_BLACK") { settings.black_level = v; }
    let mut engine = EngineHandle::spawn(settings, Box::new(PlatformCapture::default()));
    for _ in 0..secs {
        std::thread::sleep(Duration::from_secs(1));
        let s = engine.status();
        let first = s.colors.first().copied().unwrap_or_default();
        println!(
            "connected={} capturing={} sent/s={:.0} captures/s={:.0} cpu/tick={:.2} ms led1=({},{},{}) crop t/b/l/r={:.2}/{:.2}/{:.2}/{:.2} {}",
            s.connected, s.capturing, s.fps, s.capture_fps, s.frame_ms, first.r, first.g, first.b,
            s.crop.top, s.crop.bottom, s.crop.left, s.crop.right,
            s.error.unwrap_or_default()
        );
    }
    // Average colour per edge of the default layout (left 1-17, top 18-46, right 47-63).
    let s = engine.status();
    let edge_avg = |a: usize, b: usize| {
        let c = &s.colors[a..b.min(s.colors.len())];
        let n = c.len().max(1) as u32;
        let sum = c.iter().fold((0u32, 0u32, 0u32), |acc, x| (acc.0 + x.r as u32, acc.1 + x.g as u32, acc.2 + x.b as u32));
        (sum.0 / n, sum.1 / n, sum.2 / n)
    };
    if s.colors.len() >= 63 {
        println!("avg left {:?} top {:?} right {:?}", edge_avg(0, 17), edge_avg(17, 46), edge_avg(46, 63));
        println!("all: {:?}", s.colors.iter().map(|c| (c.r, c.g, c.b)).collect::<Vec<_>>());
    }
    engine.stop();
    println!("stopped (LEDs off)");
}
