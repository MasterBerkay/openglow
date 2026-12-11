//! Monitor list on Linux.
//!
//! Wayland gives ordinary clients no way to pick "the primary output", so the
//! list comes from KDE's `kscreen-doctor -j` (name, position, size, primary,
//! HDR). Without it, the connected DRM connectors in sysfs are used.

use crate::MonitorInfo;
use std::process::Command;

/// One output with its position in the desktop (logical pixels).
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
    pub hdr: bool,
}

pub fn list() -> Vec<MonitorInfo> {
    outputs()
        .into_iter()
        .map(|o| MonitorInfo { name: o.name, width: o.width, height: o.height, primary: o.primary, hdr: o.hdr })
        .collect()
}

pub fn outputs() -> Vec<Output> {
    let mut found = kscreen().unwrap_or_else(drm);
    if !found.is_empty() && !found.iter().any(|o| o.primary) {
        found[0].primary = true;
    }
    found
}

fn kscreen() -> Option<Vec<Output>> {
    let out = Command::new("kscreen-doctor").arg("-j").output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_kscreen(&String::from_utf8_lossy(&out.stdout))
}

pub(crate) fn parse_kscreen(json: &str) -> Option<Vec<Output>> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let mut outputs: Vec<(i64, Output)> = v
        .get("outputs")?
        .as_array()?
        .iter()
        .filter(|o| o["enabled"].as_bool() == Some(true) && o["connected"].as_bool() == Some(true))
        .filter_map(|o| {
            let scale = o["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
            let w = o["size"]["width"].as_u64()? as u32;
            let h = o["size"]["height"].as_u64()? as u32;
            let output = Output {
                name: o["name"].as_str()?.to_string(),
                x: o["pos"]["x"].as_i64().unwrap_or(0) as i32,
                y: o["pos"]["y"].as_i64().unwrap_or(0) as i32,
                // kscreen reports the mode in physical pixels; the portal and the
                // desktop layout use logical ones.
                width: (w as f64 / scale).round() as u32,
                height: (h as f64 / scale).round() as u32,
                primary: o["priority"].as_i64() == Some(1),
                hdr: o["hdr"].as_bool().unwrap_or(false),
            };
            Some((o["priority"].as_i64().unwrap_or(i64::MAX), output))
        })
        .collect();
    outputs.sort_by_key(|(priority, _)| *priority);
    Some(outputs.into_iter().map(|(_, o)| o).collect())
}

/// Fallback: `/sys/class/drm/card*-<connector>` with status "connected".
fn drm() -> Vec<Output> {
    let Ok(dir) = std::fs::read_dir("/sys/class/drm") else { return Vec::new() };
    let mut found: Vec<Output> = dir
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let (_, connector) = file.split_once('-').filter(|(card, _)| card.starts_with("card"))?;
            let status = std::fs::read_to_string(e.path().join("status")).ok()?;
            if status.trim() != "connected" {
                return None;
            }
            let modes = std::fs::read_to_string(e.path().join("modes")).ok()?;
            let (w, h) = modes.lines().next()?.split_once('x')?;
            Some(Output {
                name: connector.to_string(),
                x: 0,
                y: 0,
                width: w.trim().parse().ok()?,
                height: h.trim().trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok()?,
                primary: false,
                hdr: false,
            })
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kscreen_json_is_parsed_primary_first() {
        let json = r#"{"outputs":[
            {"name":"DP-2","enabled":true,"connected":true,"pos":{"x":0,"y":0},"size":{"width":2560,"height":1440},"scale":1,"priority":2,"hdr":false},
            {"name":"DP-1","enabled":true,"connected":true,"pos":{"x":2560,"y":0},"size":{"width":2560,"height":1440},"scale":1,"priority":1,"hdr":true},
            {"name":"HDMI-A-1","enabled":false,"connected":true,"pos":{"x":0,"y":0},"size":{"width":1920,"height":1080},"scale":1,"priority":0}
        ]}"#;
        let o = parse_kscreen(json).unwrap();
        assert_eq!(o.len(), 2);
        assert_eq!(o[0].name, "DP-1");
        assert!(o[0].primary && o[0].hdr);
        assert_eq!((o[0].x, o[0].width), (2560, 2560));
        assert_eq!(o[1].name, "DP-2");
        assert!(!o[1].primary);
    }
}
