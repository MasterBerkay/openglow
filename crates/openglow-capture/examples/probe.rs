//! Letterbox diagnostics: prints per-row brightness of the downscaled capture.
//! `cargo run --release -p openglow-capture --example probe -- [seconds] [monitor]`

use openglow_capture::PlatformCapture;
use openglow_core::engine::SourceFactory;
use std::time::{Duration, Instant};

fn main() {
    let secs: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(8);
    let monitor = std::env::args().nth(2);
    let mut src = PlatformCapture::default().open(monitor.as_deref()).expect("open capture");
    let end = Instant::now() + Duration::from_secs(secs);
    let mut shown = 0;
    while Instant::now() < end {
        let Some(f) = src.next_frame(Duration::from_millis(100)).expect("frame") else { continue };
        shown += 1;
        if let Ok(path) = std::env::var("OPENGLOW_DUMP") {
            // Raw BGRA dump of the downscaled frame plus its size, for inspection.
            let mut out = Vec::with_capacity(f.width * f.height * 4);
            for y in 0..f.height {
                out.extend_from_slice(&f.bgra[y * f.stride..y * f.stride + f.width * 4]);
            }
            std::fs::write(&path, &out).expect("write dump");
            println!("dumped {}x{} to {path}", f.width, f.height);
            return;
        }
        if shown % 30 != 1 {
            continue;
        }
        let px = |x: usize, y: usize| {
            let i = y * f.stride + x * 4;
            f.bgra[i].max(f.bgra[i + 1]).max(f.bgra[i + 2])
        };
        // For each row: max value, and 95th percentile (robust against single bright pixels).
        let row_stats = |y: usize| {
            let mut v: Vec<u8> = (0..f.width).map(|x| px(x, y)).collect();
            v.sort_unstable();
            (v[v.len() - 1], v[v.len() * 95 / 100])
        };
        println!("frame {}x{} — rows top→: (max/p95)", f.width, f.height);
        let top: Vec<String> = (0..16).map(|y| format!("{:?}", row_stats(y))).collect();
        let bot: Vec<String> = (0..16).map(|y| format!("{:?}", row_stats(f.height - 1 - y))).collect();
        println!("  top    {}", top.join(" "));
        println!("  bottom {}", bot.join(" "));
    }
}
