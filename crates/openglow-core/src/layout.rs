//! Where each LED sits around the screen, and which screen area it samples.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Top,
    Right,
    Bottom,
}

/// A run of LEDs along one side of the screen, in strip order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edge {
    pub side: Side,
    pub count: u16,
}

/// Normalised rectangle (0..1 in both axes, origin top-left).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// Edges in the order the strip runs, starting at LED 1.
    pub edges: Vec<Edge>,
    /// Seen from the front: clockwise means left side runs bottom→top,
    /// top runs left→right, right runs top→bottom, bottom runs right→left.
    pub clockwise: bool,
    /// How far into the screen each LED samples, as a fraction of the screen.
    pub depth: f32,
}

impl Default for Layout {
    /// DX Light "PC SYNC Backlight" (id 000603) on a 27" monitor, verified on hardware:
    /// LED 1 bottom-left, 17 up the left, 29 along the top, 17 down the right.
    fn default() -> Self {
        Self {
            edges: vec![
                Edge { side: Side::Left, count: 17 },
                Edge { side: Side::Top, count: 29 },
                Edge { side: Side::Right, count: 17 },
            ],
            clockwise: true,
            depth: 0.12,
        }
    }
}

impl Layout {
    pub fn led_count(&self) -> usize {
        self.edges.iter().map(|e| e.count as usize).sum()
    }

    /// One sampling rectangle per LED, in strip order.
    pub fn regions(&self) -> Vec<Rect> {
        let d = self.depth.clamp(0.02, 0.5);
        let mut out = Vec::with_capacity(self.led_count());
        for edge in &self.edges {
            let n = edge.count.max(1) as f32;
            for i in 0..edge.count {
                let (mut t0, mut t1) = (i as f32 / n, (i + 1) as f32 / n);
                if !self.clockwise {
                    (t0, t1) = (1.0 - t1, 1.0 - t0);
                }
                out.push(match edge.side {
                    Side::Left => Rect { x0: 0.0, x1: d, y0: 1.0 - t1, y1: 1.0 - t0 },
                    Side::Top => Rect { x0: t0, x1: t1, y0: 0.0, y1: d },
                    Side::Right => Rect { x0: 1.0 - d, x1: 1.0, y0: t0, y1: t1 },
                    Side::Bottom => Rect { x0: 1.0 - t1, x1: 1.0 - t0, y0: 1.0 - d, y1: 1.0 },
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_verified_strip() {
        let l = Layout::default();
        assert_eq!(l.led_count(), 63);
        let r = l.regions();
        // LED 1: bottom-left corner, left edge.
        assert_eq!(r[0].x0, 0.0);
        assert!(r[0].y1 > 0.99);
        // LED 17: top of the left edge.
        assert!(r[16].y0 < 0.01);
        // LED 18: left end of the top edge.
        assert_eq!(r[17].y0, 0.0);
        assert!(r[17].x0 < 0.01);
        // LED 46: right end of the top edge; LED 47 top of the right edge.
        assert!(r[45].x1 > 0.99);
        assert!(r[46].x1 > 0.99 && r[46].y0 < 0.01);
        // LED 63: bottom-right.
        assert!(r[62].y1 > 0.99 && r[62].x1 > 0.99);
    }

    #[test]
    fn counter_clockwise_reverses_each_edge() {
        let l = Layout { clockwise: false, ..Layout::default() };
        let r = l.regions();
        assert!(r[0].y0 < 0.01, "left edge now runs top→bottom");
    }
}
