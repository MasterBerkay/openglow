//! Talking to the strip controller over USB HID.

use crate::protocol::{self, DeviceInfo, Rgb};
use hidapi::{HidApi, HidDevice};
use std::time::{Duration, Instant};

pub const VID: u16 = 0x1A86;
pub const PID: u16 = 0xFE07;
/// HID output report payload size; each report is prefixed with report id 0.
const REPORT_SIZE: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    #[error("HID error: {0}")]
    Hid(#[from] hidapi::HidError),
    #[error("no strip found (VID 1A86, PID FE07)")]
    NotFound,
}

pub struct Strip {
    dev: HidDevice,
    pub path: String,
    pub info: Option<DeviceInfo>,
}

impl Strip {
    /// Opens the first connected strip (vendor-defined interface 0).
    pub fn open_first(api: &mut HidApi) -> Result<Strip, DeviceError> {
        api.refresh_devices()?;
        let candidate = api
            .device_list()
            .find(|d| d.vendor_id() == VID && d.product_id() == PID && d.interface_number() == 0)
            .ok_or(DeviceError::NotFound)?;
        let path = candidate.path().to_string_lossy().into_owned();
        let dev = candidate.open_device(api)?;
        let mut strip = Strip { dev, path, info: None };
        strip.info = strip.read_info().ok().flatten();
        Ok(strip)
    }

    /// Sends a packet, split into 64-byte HID reports.
    pub fn write_packet(&self, packet: &[u8]) -> Result<(), DeviceError> {
        let mut report = [0u8; REPORT_SIZE + 1];
        for chunk in packet.chunks(REPORT_SIZE) {
            report.fill(0);
            report[1..=chunk.len()].copy_from_slice(chunk);
            self.dev.write(&report)?;
        }
        Ok(())
    }

    /// Sends a packet and waits for the reply with the same action byte.
    fn request(&self, packet: &[u8], timeout: Duration) -> Result<Option<Vec<u8>>, DeviceError> {
        self.write_packet(packet)?;
        let deadline = Instant::now() + timeout;
        let mut buf = [0u8; REPORT_SIZE];
        while Instant::now() < deadline {
            let n = self.dev.read_timeout(&mut buf, 50)?;
            if n >= 5 && &buf[0..2] == b"RB" && buf[4] == packet[4] {
                return Ok(Some(buf[..n].to_vec()));
            }
        }
        Ok(None)
    }

    pub fn read_info(&self) -> Result<Option<DeviceInfo>, DeviceError> {
        let reply = self.request(&protocol::read_device_info(), Duration::from_millis(500))?;
        Ok(reply.as_deref().and_then(protocol::parse_device_info))
    }

    /// Shows one colour per LED (index 0 = LED 1).
    pub fn set_leds(&self, colors: &[Rgb]) -> Result<(), DeviceError> {
        let segments = protocol::segments_from_leds(colors);
        self.write_packet(&protocol::sync_frame(&segments))
    }

    pub fn turn_off(&self) -> Result<(), DeviceError> {
        self.write_packet(&protocol::turn_off())
    }
}
