//! DXGI Desktop Duplication with GPU downscaling.
//!
//! Per frame:
//! 1. `AcquireNextFrame` hands us the desktop as a GPU texture (no copy to the CPU).
//! 2. Copy it into a texture with a full mip chain and let the GPU `GenerateMips`.
//! 3. Copy one small mip level (≥ `min_width` px wide) into a staging texture.
//! 4. Map that tiny texture and copy it out — a few dozen kilobytes instead of
//!    the full frame GDI-based tools read back every time.
//!
//! HDR: with Windows HDR on, the classic 8-bit duplication is a poor, much too
//! dark conversion. We then ask for FP16 scRGB frames (`DuplicateOutput1`),
//! downscale those on the GPU as well, and convert the tiny image on the CPU:
//! divide by the user's SDR white level, roll off highlights, encode as sRGB.

use crate::MonitorInfo;
use openglow_core::color::Frame;
use openglow_core::engine::{CaptureError, FrameSource};
use std::time::Duration;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

fn wide_to_string(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

/// All attached outputs together with the adapter they belong to.
fn outputs() -> Vec<(IDXGIAdapter1, IDXGIOutput, DXGI_OUTPUT_DESC)> {
    let mut found = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return found;
    };
    let mut a = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(a) } {
        let mut o = 0;
        while let Ok(output) = unsafe { adapter.EnumOutputs(o) } {
            if let Ok(desc) = unsafe { output.GetDesc() } {
                if desc.AttachedToDesktop.as_bool() {
                    found.push((adapter.clone(), output, desc));
                }
            }
            o += 1;
        }
        a += 1;
    }
    found
}

fn is_primary(desc: &DXGI_OUTPUT_DESC) -> bool {
    desc.DesktopCoordinates.left == 0 && desc.DesktopCoordinates.top == 0
}

/// True when the output runs in HDR (PQ / BT.2020 colour space).
fn output_is_hdr(output: &IDXGIOutput) -> bool {
    output
        .cast::<IDXGIOutput6>()
        .ok()
        .and_then(|o| unsafe { o.GetDesc1() }.ok())
        .is_some_and(|d| d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020)
}

/// The "SDR content brightness" slider of an HDR monitor, as an scRGB value
/// (1.0 = 80 nits). Windows' default is 2.5 (200 nits).
fn sdr_white_level(device_name: &str) -> Option<f32> {
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).is_err() {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None)
            .is_err()
        {
            return None;
        }
        for p in &paths[..np as usize] {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            src.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            src.header.adapterId = p.sourceInfo.adapterId;
            src.header.id = p.sourceInfo.id;
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 || wide_to_string(&src.viewGdiDeviceName) != device_name {
                continue;
            }
            let mut wl = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            wl.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
            wl.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
            wl.header.adapterId = p.targetInfo.adapterId;
            wl.header.id = p.targetInfo.id;
            if DisplayConfigGetDeviceInfo(&mut wl.header) == 0 && wl.SDRWhiteLevel > 0 {
                return Some(wl.SDRWhiteLevel as f32 / 1000.0);
            }
        }
        None
    }
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = ((h >> 10) & 0x1f) as i32;
    let mant = (h & 0x3ff) as f32;
    sign * match exp {
        0 => mant * (2.0f32).powi(-24),
        31 => f32::INFINITY,
        e => (1.0 + mant / 1024.0) * (2.0f32).powi(e - 15),
    }
}

/// scRGB (linear, 1.0 = 80 nits) → 8-bit sRGB, relative to the SDR white level.
fn hdr_to_srgb8(v: f32, sdr_white: f32) -> u8 {
    let mut x = (v / sdr_white).max(0.0);
    // Soft roll-off above 80 % so HDR highlights don't all clip to the same white.
    if x > 0.8 {
        x = 0.8 + 0.2 * (1.0 - (-(x - 0.8) / 0.2).exp());
    }
    let s = if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
    (s.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    outputs()
        .into_iter()
        .map(|(_, output, d)| {
            let r = d.DesktopCoordinates;
            MonitorInfo {
                name: wide_to_string(&d.DeviceName),
                width: (r.right - r.left) as u32,
                height: (r.bottom - r.top) as u32,
                primary: is_primary(&d),
                hdr: output_is_hdr(&output),
            }
        })
        .collect()
}

fn failed(what: &str, e: windows::core::Error) -> CaptureError {
    CaptureError::Failed(format!("{what}: {e}"))
}

struct MipChain {
    texture: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    level: u32,
    staging: ID3D11Texture2D,
    small_w: u32,
    small_h: u32,
}

pub struct DxgiSource {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    dupl: IDXGIOutputDuplication,
    min_width: u32,
    chain: Option<MipChain>,
    buf: Vec<u8>,
    /// SDR white in scRGB units; only used for FP16 (HDR) frames.
    sdr_white: f32,
}

impl DxgiSource {
    pub fn open(monitor: Option<&str>, min_width: u32) -> Result<Self, CaptureError> {
        let all = outputs();
        let (adapter, output, desc) = all
            .iter()
            .find(|(_, _, d)| monitor.is_some_and(|m| wide_to_string(&d.DeviceName) == m))
            .or_else(|| all.iter().find(|(_, _, d)| is_primary(d)))
            .or_else(|| all.first())
            .cloned()
            .ok_or_else(|| CaptureError::Failed("no monitor found".into()))?;
        log::info!("capturing {}", wide_to_string(&desc.DeviceName));

        let mut device = None;
        let mut ctx = None;
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )
        }
        .map_err(|e| failed("D3D11CreateDevice", e))?;
        let device = device.ok_or_else(|| CaptureError::Failed("no D3D11 device".into()))?;
        let ctx = ctx.ok_or_else(|| CaptureError::Failed("no D3D11 context".into()))?;

        let name = wide_to_string(&desc.DeviceName);
        let hdr = output_is_hdr(&output);
        let mut dupl = None;
        if hdr {
            // DuplicateOutput1 requires per-monitor DPI awareness (on this thread is enough).
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
            if let Ok(o5) = output.cast::<IDXGIOutput5>() {
                let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];
                match unsafe { o5.DuplicateOutput1(&device, 0, &formats) } {
                    Ok(d) => dupl = Some(d),
                    Err(e) => log::warn!("HDR duplication unavailable, falling back to 8-bit: {e}"),
                }
            }
        }
        let dupl = match dupl {
            Some(d) => d,
            None => {
                let output1: IDXGIOutput1 = output.cast().map_err(|e| failed("IDXGIOutput1", e))?;
                unsafe { output1.DuplicateOutput(&device) }.map_err(|e| failed("DuplicateOutput", e))?
            }
        };
        let sdr_white = if hdr { sdr_white_level(&name).unwrap_or(2.5) } else { 1.0 };
        log::info!("{name}: HDR={hdr}, SDR white = {:.0} nits", sdr_white * 80.0);

        Ok(Self { device, ctx, dupl, min_width: min_width.max(16), chain: None, buf: Vec::new(), sdr_white })
    }

    fn ensure_chain(&mut self, width: u32, height: u32, format: DXGI_FORMAT) -> Result<(), CaptureError> {
        if let Some(c) = &self.chain {
            if c.width == width && c.height == height && c.format == format {
                return Ok(());
            }
        }
        if format != DXGI_FORMAT_B8G8R8A8_UNORM && format != DXGI_FORMAT_R16G16B16A16_FLOAT {
            return Err(CaptureError::Failed(format!("unsupported desktop format {}", format.0)));
        }

        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 0, // full chain
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
        };
        let mut texture = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .map_err(|e| failed("CreateTexture2D(mip)", e))?;
        let texture = texture.ok_or_else(|| CaptureError::Failed("no mip texture".into()))?;
        let mut srv = None;
        unsafe { self.device.CreateShaderResourceView(&texture, None, Some(&mut srv)) }
            .map_err(|e| failed("CreateShaderResourceView", e))?;
        let srv = srv.ok_or_else(|| CaptureError::Failed("no SRV".into()))?;

        // Largest mip level that is still at least `min_width` wide.
        let mut level = 0;
        while (width >> (level + 1)) >= self.min_width && (height >> (level + 1)) >= 8 {
            level += 1;
        }
        let small_w = (width >> level).max(1);
        let small_h = (height >> level).max(1);

        let sdesc = D3D11_TEXTURE2D_DESC {
            Width: small_w,
            Height: small_h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        unsafe { self.device.CreateTexture2D(&sdesc, None, Some(&mut staging)) }
            .map_err(|e| failed("CreateTexture2D(staging)", e))?;
        let staging = staging.ok_or_else(|| CaptureError::Failed("no staging texture".into()))?;

        log::info!("desktop {width}x{height} → mip level {level} = {small_w}x{small_h}");
        self.buf = vec![0; (small_w * small_h * 4) as usize];
        self.chain = Some(MipChain { texture, srv, width, height, format, level, staging, small_w, small_h });
        Ok(())
    }

    /// Copies the newly acquired desktop texture into the mip chain.
    fn grab(&mut self, resource: &IDXGIResource) -> Result<(), CaptureError> {
        let tex: ID3D11Texture2D = resource.cast().map_err(|e| failed("ID3D11Texture2D", e))?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut desc) };
        self.ensure_chain(desc.Width, desc.Height, desc.Format)?;
        let chain = self.chain.as_ref().expect("chain");
        unsafe { self.ctx.CopySubresourceRegion(&chain.texture, 0, 0, 0, 0, &tex, 0, None) };
        Ok(())
    }

    /// Downscales on the GPU and reads the small image back.
    fn read_small(&mut self) -> Result<(), CaptureError> {
        let chain = self.chain.as_ref().expect("chain");
        unsafe {
            self.ctx.GenerateMips(&chain.srv);
            self.ctx.CopySubresourceRegion(&chain.staging, 0, 0, 0, 0, &chain.texture, chain.level, None);
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe { self.ctx.Map(&chain.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }
            .map_err(|e| failed("Map", e))?;
        let (w, h) = (chain.small_w as usize, chain.small_h as usize);
        let row = w * 4;
        let hdr = chain.format == DXGI_FORMAT_R16G16B16A16_FLOAT;
        let src_row = if hdr { w * 8 } else { row };
        for y in 0..h {
            // SAFETY: Map succeeded; each row has RowPitch >= the row size of the format.
            let src = unsafe {
                std::slice::from_raw_parts((mapped.pData as *const u8).add(y * mapped.RowPitch as usize), src_row)
            };
            let dst = &mut self.buf[y * row..(y + 1) * row];
            if hdr {
                for x in 0..w {
                    let ch = |c: usize| f16_to_f32(u16::from_le_bytes([src[x * 8 + c * 2], src[x * 8 + c * 2 + 1]]));
                    let (r, g, b) = (ch(0), ch(1), ch(2));
                    dst[x * 4] = hdr_to_srgb8(b, self.sdr_white);
                    dst[x * 4 + 1] = hdr_to_srgb8(g, self.sdr_white);
                    dst[x * 4 + 2] = hdr_to_srgb8(r, self.sdr_white);
                    dst[x * 4 + 3] = 255;
                }
            } else {
                dst.copy_from_slice(src);
            }
        }
        unsafe { self.ctx.Unmap(&chain.staging, 0) };
        Ok(())
    }
}

impl FrameSource for DxgiSource {
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<Frame<'_>>, CaptureError> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
        match unsafe { self.dupl.AcquireNextFrame(ms, &mut info, &mut resource) } {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => return Err(CaptureError::Lost(e.to_string())),
            Err(e) => return Err(failed("AcquireNextFrame", e)),
        }

        // Only the mouse moved: no new image (but the frame must still be released).
        let new_image = info.LastPresentTime != 0;
        let grabbed = match (&resource, new_image) {
            (Some(res), true) => self.grab(res),
            _ => Ok(()),
        };
        drop(resource);
        let _ = unsafe { self.dupl.ReleaseFrame() };
        grabbed?;

        if !new_image {
            return Ok(None);
        }
        self.read_small()?;
        let chain = self.chain.as_ref().expect("chain");
        Ok(Some(Frame {
            width: chain.small_w as usize,
            height: chain.small_h as usize,
            stride: (chain.small_w * 4) as usize,
            bgra: &self.buf,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats() {
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0x4000), 2.0);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert!((f16_to_f32(0x3555) - 0.333).abs() < 0.001);
    }

    #[test]
    fn sdr_white_maps_to_white() {
        assert!(hdr_to_srgb8(2.5, 2.5) >= 240);
        assert_eq!(hdr_to_srgb8(0.0, 2.5), 0);
        // 18 % grey of SDR white ≈ sRGB 118
        let g = hdr_to_srgb8(0.18 * 2.5, 2.5);
        assert!((115..=121).contains(&g), "{g}");
    }
}
