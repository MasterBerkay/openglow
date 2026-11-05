//! Wire protocol of the Robobloq strip controller (VID 0x1A86, PID 0xFE07).
//!
//! Re-implemented from the protocol description in
//! `docs/DXLight-reverse-engineering.md` and verified on real hardware.
//!
//! Two framings exist:
//!
//! ```text
//! "RB" | len u8    | seq u8 | action u8 | payload… | checksum
//! "SC" | len u16BE | seq u8 | 0x80      | segments… | checksum
//! ```
//!
//! `len` is the total packet length and the checksum is the sum of all
//! preceding bytes modulo 256.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

/// Command bytes for "RB" packets.
pub mod action {
    pub const SYNC_SCREEN: u8 = 0x80;
    pub const READ_DEVICE_INFO: u8 = 0x82;
    pub const SET_SECTION_LED: u8 = 0x86;
    pub const SET_BRIGHTNESS: u8 = 0x87;
    pub const TURN_OFF_LIGHT: u8 = 0x97;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

/// A run of LEDs sharing one colour. LED numbers are 1-based and inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub start: u8,
    pub end: u8,
    pub color: Rgb,
}

static SEQ: AtomicU8 = AtomicU8::new(1);

/// Sequence number shared by all packets: 2, 3, … 254, 1, 2, …
pub fn next_seq() -> u8 {
    let mut cur = SEQ.load(Ordering::Relaxed);
    loop {
        let next = if cur >= 254 { 1 } else { cur + 1 };
        match SEQ.compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(actual) => cur = actual,
        }
    }
}

fn finish(mut buf: Vec<u8>) -> Vec<u8> {
    let last = buf.len() - 1;
    buf[last] = buf[..last].iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
    buf
}

/// Builds an "RB" packet with an explicit sequence number.
pub fn rb_packet_with_seq(seq: u8, action: u8, payload: &[u8]) -> Vec<u8> {
    let len = 6 + payload.len();
    assert!(len <= u8::MAX as usize, "RB packet too long");
    let mut buf = Vec::with_capacity(len);
    buf.extend_from_slice(b"RB");
    buf.push(len as u8);
    buf.push(seq);
    buf.push(action);
    buf.extend_from_slice(payload);
    buf.push(0);
    finish(buf)
}

pub fn rb_packet(action: u8, payload: &[u8]) -> Vec<u8> {
    rb_packet_with_seq(next_seq(), action, payload)
}

fn push_segments(buf: &mut Vec<u8>, segments: &[Segment]) {
    for s in segments {
        buf.extend_from_slice(&[s.start, s.color.r, s.color.g, s.color.b, s.end]);
    }
}

/// Builds the "SC" live-sync frame with an explicit sequence number.
pub fn sync_frame_with_seq(seq: u8, segments: &[Segment]) -> Vec<u8> {
    let len = 7 + segments.len() * 5;
    assert!(len <= u16::MAX as usize, "SC packet too long");
    let mut buf = Vec::with_capacity(len);
    buf.extend_from_slice(b"SC");
    buf.extend_from_slice(&(len as u16).to_be_bytes());
    buf.push(seq);
    buf.push(action::SYNC_SCREEN);
    push_segments(&mut buf, segments);
    buf.push(0);
    finish(buf)
}

/// Live-sync frame (firmware > 1.0.2). Accepts one segment per LED.
pub fn sync_frame(segments: &[Segment]) -> Vec<u8> {
    sync_frame_with_seq(next_seq(), segments)
}

/// Static colours (also works on very old firmware).
pub fn section_led(segments: &[Segment]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(segments.len() * 5);
    push_segments(&mut payload, segments);
    rb_packet(action::SET_SECTION_LED, &payload)
}

pub fn read_device_info() -> Vec<u8> {
    rb_packet(action::READ_DEVICE_INFO, &[])
}

pub fn turn_off() -> Vec<u8> {
    rb_packet(action::TURN_OFF_LIGHT, &[])
}

/// Merges neighbouring LEDs with an identical colour into one segment.
pub fn segments_from_leds(colors: &[Rgb]) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::with_capacity(colors.len());
    for (i, &c) in colors.iter().enumerate().take(u8::MAX as usize) {
        let led = (i + 1) as u8;
        match out.last_mut() {
            Some(last) if last.color == c && last.end + 1 == led => last.end = led,
            _ => out.push(Segment { start: led, end: led, color: c }),
        }
    }
    out
}

/// Answer to [`read_device_info`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    /// Product id from the vendor table, e.g. `000603`.
    pub device_id: String,
    /// Monitor size the strip was sold for, in inches.
    pub display_size: u8,
    /// Number of LEDs on the strip.
    pub led_count: u8,
    pub uuid: String,
    pub firmware: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Parses a device-info reply. The reply's checksum is not reliable
/// (byte 24 is 0 on firmware 1.8.2), so it is deliberately not checked.
pub fn parse_device_info(reply: &[u8]) -> Option<DeviceInfo> {
    if reply.len() < 24 || &reply[0..2] != b"RB" || reply[4] != action::READ_DEVICE_INFO {
        return None;
    }
    Some(DeviceInfo {
        device_id: hex(&reply[5..8]),
        display_size: reply[8],
        led_count: reply[11],
        uuid: hex(&reply[12..20]),
        firmware: format!("{}.{}.{}", reply[21], reply[22], reply[23]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(s: &str) -> Vec<u8> {
        s.split_whitespace().map(|h| u8::from_str_radix(h, 16).unwrap()).collect()
    }

    #[test]
    fn section_led_matches_hardware_capture() {
        let seg = Segment { start: 1, end: 63, color: Rgb::new(255, 0, 0) };
        let mut payload = Vec::new();
        push_segments(&mut payload, &[seg]);
        let pkt = rb_packet_with_seq(2, action::SET_SECTION_LED, &payload);
        assert_eq!(pkt, bytes("52 42 0b 02 86 01 ff 00 00 3f 66"));
    }

    #[test]
    fn sync_frame_matches_hardware_capture() {
        let segs = [
            Segment { start: 1, end: 15, color: Rgb::new(255, 0, 0) },
            Segment { start: 16, end: 30, color: Rgb::new(0, 255, 0) },
            Segment { start: 31, end: 45, color: Rgb::new(0, 0, 255) },
            Segment { start: 46, end: 63, color: Rgb::new(255, 255, 255) },
        ];
        let pkt = sync_frame_with_seq(2, &segs);
        assert_eq!(
            pkt,
            bytes("53 43 00 1b 02 80 01 ff 00 00 0f 10 00 ff 00 1e 1f 00 00 ff 2d 2e ff ff ff 3f 24")
        );
    }

    #[test]
    fn parses_real_device_info() {
        let reply = bytes(
            "52 42 19 02 82 00 06 03 1b 01 00 3f cd ab c6 7b 2b bd be e4 7f 01 08 02 00",
        );
        let info = parse_device_info(&reply).unwrap();
        assert_eq!(info.device_id, "000603");
        assert_eq!(info.display_size, 27);
        assert_eq!(info.led_count, 63);
        assert_eq!(info.uuid, "cdabc67b2bbdbee4");
        assert_eq!(info.firmware, "1.8.2");
    }

    #[test]
    fn merges_equal_neighbours() {
        let red = Rgb::new(255, 0, 0);
        let blue = Rgb::new(0, 0, 255);
        let segs = segments_from_leds(&[red, red, blue, red]);
        assert_eq!(segs.len(), 3);
        assert_eq!((segs[0].start, segs[0].end), (1, 2));
        assert_eq!((segs[1].start, segs[1].end), (3, 3));
        assert_eq!((segs[2].start, segs[2].end), (4, 4));
    }

    #[test]
    fn sequence_wraps() {
        for _ in 0..600 {
            let s = next_seq();
            assert!((1..=254).contains(&s));
        }
    }
}
