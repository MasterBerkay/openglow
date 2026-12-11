//! CPU box filter: full-size shared-memory frame → small BGRA image.
//!
//! The image is cut into `f × f` blocks (`f = width / min_width`) and every
//! block is averaged. In big blocks only every second row and column is read,
//! which halves the memory traffic and is still far more samples than the
//! colour pipeline needs (every LED region covers dozens of output pixels).

/// Byte order of the four bytes of one source pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// B, G, R, x/A (`BGRx`, `BGRA`).
    Bgr,
    /// R, G, B, x/A (`RGBx`, `RGBA`).
    Rgb,
}

#[derive(Default)]
pub struct Downscaler {
    acc: Vec<[u32; 3]>,
}

impl Downscaler {
    /// Downscales `src` (`width × height` pixels, `stride` bytes per row) into
    /// `out` as tightly packed BGRA and returns the output size, or `None` if
    /// the buffer is smaller than the format says.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &mut self,
        src: &[u8],
        width: usize,
        height: usize,
        stride: usize,
        order: Order,
        min_width: usize,
        out: &mut Vec<u8>,
    ) -> Option<(usize, usize)> {
        if width == 0 || height == 0 || stride < width * 4 {
            return None;
        }
        let f = (width / min_width.max(1)).max(1);
        let ow = (width / f).max(1);
        let oh = (height / f).max(1);
        // Last byte we will read: end of the last used pixel of the last used row.
        let needed = (oh * f - 1) * stride + ow * f * 4;
        if src.len() < needed {
            return None;
        }
        let step = if f >= 8 { 2 } else { 1 };
        let samples_per_axis = f.div_ceil(step) as u32;
        let samples = samples_per_axis * samples_per_axis;
        let (ri, bi) = match order {
            Order::Bgr => (2, 0),
            Order::Rgb => (0, 2),
        };

        out.clear();
        out.reserve(ow * oh * 4);
        self.acc.clear();
        self.acc.resize(ow, [0; 3]);
        for oy in 0..oh {
            self.acc.iter_mut().for_each(|a| *a = [0; 3]);
            for y in (oy * f..oy * f + f).step_by(step) {
                let row = &src[y * stride..y * stride + ow * f * 4];
                for (ox, acc) in self.acc.iter_mut().enumerate() {
                    let block = &row[ox * f * 4..(ox + 1) * f * 4];
                    for px in block.as_chunks::<4>().0.iter().step_by(step) {
                        acc[0] += px[bi] as u32;
                        acc[1] += px[1] as u32;
                        acc[2] += px[ri] as u32;
                    }
                }
            }
            for a in &self.acc {
                out.extend_from_slice(&[
                    ((a[0] + samples / 2) / samples) as u8,
                    ((a[1] + samples / 2) / samples) as u8,
                    ((a[2] + samples / 2) / samples) as u8,
                    255,
                ]);
            }
        }
        Some((ow, oh))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, stride: usize, px: [u8; 4]) -> Vec<u8> {
        let mut v = vec![0u8; stride * h];
        for y in 0..h {
            for x in 0..w {
                v[y * stride + x * 4..y * stride + x * 4 + 4].copy_from_slice(&px);
            }
        }
        v
    }

    #[test]
    fn solid_colour_stays_the_same() {
        let src = solid(2560, 1440, 2560 * 4 + 64, [10, 20, 30, 0]);
        let mut out = Vec::new();
        let (w, h) = Downscaler::default().run(&src, 2560, 1440, 2560 * 4 + 64, Order::Bgr, 96, &mut out).unwrap();
        assert_eq!((w, h), (98, 55));
        assert_eq!(out.len(), w * h * 4);
        assert!(out.as_chunks::<4>().0.iter().all(|p| *p == [10, 20, 30, 255]));
    }

    #[test]
    fn rgb_order_is_swapped_to_bgra() {
        let src = solid(64, 32, 256, [200, 100, 50, 255]);
        let mut out = Vec::new();
        Downscaler::default().run(&src, 64, 32, 256, Order::Rgb, 16, &mut out).unwrap();
        assert_eq!(&out[..4], &[50, 100, 200, 255]);
    }

    #[test]
    fn halves_are_kept_apart() {
        // Left half white, right half black.
        let (w, h) = (192, 108);
        let mut src = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w / 2 {
                src[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let mut out = Vec::new();
        let (ow, _) = Downscaler::default().run(&src, w, h, w * 4, Order::Bgr, 96, &mut out).unwrap();
        assert_eq!(ow, 96);
        assert_eq!(out[0], 255);
        assert_eq!(out[(ow - 1) * 4], 0);
    }

    #[test]
    fn short_buffer_is_rejected() {
        let mut out = Vec::new();
        assert!(Downscaler::default().run(&[0; 100], 64, 64, 256, Order::Bgr, 16, &mut out).is_none());
    }
}
