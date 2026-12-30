//! From a small screen image to LED colours.
//!
//! Pipeline per LED:
//! 1. average the LED's screen area in *linear* light (correct colour mixing);
//!    with `vivid`, colourful pixels count for more than shadow and haze
//! 2. `vivid`: the colour as an LED has to show it, and a lift for dim scenes
//! 3. black level, saturation, gamma, white balance  → target colour
//! 4. smoothing towards the target: movement calmly, a new scene quickly
//! 5. brightness and a strip-wide power budget
//! 6. channel order and conversion to 8-bit

use crate::config::{Mode, Settings};
use crate::layout::Rect;
use crate::protocol::Rgb;

/// A downscaled screen image in BGRA8 (the format DXGI hands out).
pub struct Frame<'a> {
    pub width: usize,
    pub height: usize,
    /// Bytes per row.
    pub stride: usize,
    pub bgra: &'a [u8],
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Saturation change around the luma (grey) point, without hue shift.
///
/// * A boost (`sat > 1`) is weighted by the colour's own chroma: white, greys and
///   near-neutral colours (a game's slightly warm "white") get almost no boost, so
///   a tiny tint is not blown up into yellow; clearly coloured pixels get the full one.
/// * Instead of clamping each channel (which turns e.g. orange into yellow), the
///   distance from grey is scaled only as far as all channels stay inside 0..1, so
///   the hue stays exactly the same.
pub(crate) fn saturate(rgb: [f32; 3], sat: f32) -> [f32; 3] {
    /// Below this chroma (max - min, 0..1) there is no boost, above `FULL` the full one.
    const NEUTRAL: f32 = 0.04;
    const FULL: f32 = 0.25;
    if (sat - 1.0).abs() <= f32::EPSILON {
        return rgb;
    }
    let max = rgb[0].max(rgb[1]).max(rgb[2]);
    let min = rgb[0].min(rgb[1]).min(rgb[2]);
    let mut k = if sat > 1.0 { 1.0 + (sat - 1.0) * smoothstep(NEUTRAL, FULL, max - min) } else { sat };
    let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    for v in rgb {
        let d = v - luma;
        if d > 1e-6 {
            k = k.min((1.0 - luma) / d);
        } else if d < -1e-6 {
            k = k.min(luma / -d);
        }
    }
    let k = k.max(0.0);
    rgb.map(|v| (luma + (v - luma) * k).clamp(0.0, 1.0))
}

/// How much more a fully coloured, bright pixel counts than a grey one at `vivid` = 1.
const COLOUR_WEIGHT: f32 = 63.0;
/// The lift brings a scene's LEDs to about this level (0..1) …
const LIFT_TO: f32 = 0.8;
/// … but never makes them more than this much brighter: the second value for a
/// normally lit scene, the first for a nearly black one, so night stays night.
const MAX_LIFT: [f32; 2] = [1.3, 2.6];

/// Average change of the strip's targets (0..1) from one picture to the next at which it
/// starts to count as a new scene, and at which it certainly is one. Movement and
/// fades are spread over many pictures and stay below this.
const SCENE_CUT: [f32; 2] = [0.08, 0.16];
/// A new scene fades in with this part of the smoothing time …
const CUT_SMOOTHING: f32 = 0.12;
/// … which returns to the normal smoothing over about this many seconds.
const CUT_SECS: f32 = 0.4;

fn max3(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2])
}

/// How colourful a colour is, whatever its brightness: 0 = grey, 1 = pure.
fn purity(c: [f32; 3]) -> f32 {
    let max = max3(c);
    if max <= 1e-6 { 0.0 } else { (max - c[0].min(c[1]).min(c[2])) / max }
}

/// Brings out skin tones (screen values in and out).
///
/// Skin in a dim or cool scene is only a few steps away from grey, but people see it as
/// clearly warm. Without this the LEDs next to a face turn grey and lose from any blue
/// behind it. Only soft reds and oranges change: greys have no warmth to bring out,
/// bright warm whites must stay white, and strong colours need no help.
fn bring_out_skin(c: [f32; 3], vivid: f32) -> [f32; 3] {
    let [r, g, b] = c;
    let p = purity(c);
    // Red leads and green is not (much) below blue: from pink-red to orange-yellow.
    if r <= g || r <= b || p <= 0.0 {
        return c;
    }
    let hue = (g - b) / (r - g.min(b)); // -1 magenta, 0 red, 1 yellow
    let amount = vivid
        * smoothstep(0.03, 0.08, p)
        * (1.0 - smoothstep(0.3, 0.5, p))
        * (1.0 - smoothstep(0.6, 0.85, r))
        * smoothstep(-0.4, -0.1, hue)
        * (1.0 - smoothstep(0.7, 0.95, hue));
    // The same brightness with a stronger, slightly orange skin colour.
    let strength = (p * 3.0).min(0.4).max(p);
    let skin = [r, r * (1.0 - 0.6 * strength), r * (1.0 - strength)];
    std::array::from_fn(|i| c[i] + (skin[i] - c[i]) * amount)
}

/// Turns an average in linear light into the values for the strip.
///
/// Screen values are gamma-encoded but an LED's output is proportional to its
/// value, so sending screen values as they are makes every colour paler than on
/// the screen. `vivid` keeps the brightness (the largest channel) and moves the
/// *proportions* of the channels to what an LED needs. Near-greys keep the screen
/// values, because a slight tint would show as a clear colour on the wall.
fn for_led(lin: [f32; 3], vivid: f32) -> [f32; 3] {
    let screen = lin.map(linear_to_srgb);
    let (max, max_lin) = (max3(screen), max3(lin));
    if vivid <= 0.0 || max_lin <= 1e-6 {
        return screen;
    }
    let screen = bring_out_skin(screen, vivid);
    let lin = screen.map(srgb_to_linear);
    let k = vivid * smoothstep(0.08, 0.3, purity(screen));
    std::array::from_fn(|i| screen[i] + (lin[i] / max_lin * max - screen[i]) * k)
}

/// Brightens a dim scene. Each LED keeps its colour; LEDs that are already bright are
/// lifted less, so a lit wall does not drown out a face, and so are grey LEDs.
fn lift(colors: &mut [[f32; 3]], vivid: f32) {
    if vivid <= 0.0 || colors.is_empty() {
        return;
    }
    let level = (colors.iter().map(|c| max3(*c).powi(2)).sum::<f32>() / colors.len() as f32).sqrt();
    let most = MAX_LIFT[0] + (MAX_LIFT[1] - MAX_LIFT[0]) * smoothstep(0.05, 0.3, level);
    let gain = (LIFT_TO / level.max(1e-3)).clamp(1.0, most);
    for c in colors {
        let k = 1.0 + (gain - 1.0) * vivid * (0.4 + 0.6 * smoothstep(0.05, 0.35, purity(*c)));
        let k = 1.0 + (k - 1.0) * (1.0 - 0.6 * smoothstep(0.2, 0.45, max3(*c)));
        // Up to full brightness and no further: clipping one channel would shift the hue.
        let k = k.min(1.0 / max3(*c).max(1e-3)).max(1.0);
        *c = c.map(|v| v * k);
    }
}

/// Average of a block of pixels in linear light. Coloured pixels count for more
/// the higher `vivid` is, so leaves win from the shadows between them. Purity counts
/// more than brightness, so a deep blue sky is not drowned out by a bright pale spot.
fn average(f: &Frame, lut: &[f32; 256], [x0, y0, x1, y1]: [usize; 4], vivid: f32) -> [f32; 3] {
    let mut acc = [0.0f32; 3];
    let mut total = 0.0;
    for y in y0..y1 {
        let row = &f.bgra[y * f.stride..];
        for x in x0..x1 {
            let p = &row[x * 4..x * 4 + 3];
            let max = p[0].max(p[1]).max(p[2]);
            let chroma = (max - p[0].min(p[1]).min(p[2])) as f32;
            // Nearly black pixels have no reliable colour, only noise.
            let purity = if max > 5 { chroma / max as f32 } else { 0.0 };
            let w = 1.0 + vivid * COLOUR_WEIGHT * purity * purity * chroma / 255.0;
            acc[0] += w * lut[p[2] as usize];
            acc[1] += w * lut[p[1] as usize];
            acc[2] += w * lut[p[0] as usize];
            total += w;
        }
    }
    acc.map(|v| v / total)
}

/// Mixes the whole picture's colour into one LED's (both in linear light).
///
/// A plain mix gives every LED the same tint. With `vivid` the picture adds its light,
/// but an LED that has a colour of its own keeps it; only (nearly) black edges take
/// on the colour of the scene.
fn add_ambience(own: [f32; 3], global: [f32; 3], mix: f32, vivid: f32) -> [f32; 3] {
    let mixed: [f32; 3] = std::array::from_fn(|k| own[k] * (1.0 - mix) + global[k] * mix);
    let level = max3(own);
    let keep = vivid * smoothstep(0.001, 0.015, level);
    if keep <= 0.0 {
        return mixed;
    }
    let brighter = max3(mixed) / level;
    std::array::from_fn(|k| mixed[k] + (own[k] * brighter - mixed[k]) * keep)
}

/// Fraction of the frame hidden by black bars on each side.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct Crop {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

/// Detects letterbox/pillarbox bars.
///
/// * Works on *time*, not frames: a paused video produces no new frames, so the
///   switch must still happen once the candidate has been stable long enough.
/// * Tolerates overlays inside a bar (titles, subtitles, player controls): the bar
///   ends where real picture content starts, i.e. the first run of several
///   consecutive non-dark lines, as long as most lines before it are dark.
/// * Bars must come in pairs (top+bottom or left+right), so a dark sky on one
///   side is not mistaken for a bar.
#[derive(Default)]
struct LetterboxDetector {
    candidate: Crop,
    candidate_since: f32,
    current: Crop,
}

impl LetterboxDetector {
    /// A pixel counts as "bar" below this value (~9 %); video bars are often 16–20, not 0.
    const DARK: u8 = 24;
    /// A line may contain this fraction of brighter pixels and still be a bar (noise).
    const NOISE: f32 = 0.02;
    const MAX_BAR: f32 = 0.35;
    /// Average fraction of bright pixels allowed inside a bar (titles, controls).
    const MAX_OVERLAY: f32 = 0.3;
    /// How long a new candidate must be stable before it is used, in seconds.
    const STABLE_SECS: f32 = 0.6;

    /// Length of the bar on one side. `bright(i)` is the fraction of bright pixels
    /// in line `i` (counted from that side's edge); `n` is the number of lines.
    fn bar_len(n: usize, bright: &dyn Fn(usize) -> f32) -> usize {
        let dark = |i: usize| bright(i) <= Self::NOISE;
        let limit = (n as f32 * Self::MAX_BAR) as usize;
        // Picture content = at least 10 % of the lines bright in a row; text and
        // player controls inside a bar are thinner than that.
        let run = (n / 10).clamp(4, 12);
        let Some(start) = (0..limit).find(|&r| (r..r + run).all(|i| i < n && !dark(i))) else {
            return 0;
        };
        if start < 2 || !dark(start - 1) {
            return 0;
        }
        // The bar may hold a title or controls, but must be mostly dark pixels.
        let mean = (0..start).map(bright).sum::<f32>() / start as f32;
        if mean <= Self::MAX_OVERLAY { start } else { 0 }
    }

    /// Combines both sides of one axis into a symmetric bar size (or none).
    fn pair(a: usize, b: usize, n: usize) -> usize {
        let tol = (n / 20).max(2);
        if a >= 2 && b >= 2 && a.abs_diff(b) <= tol { a.max(b) } else { 0 }
    }

    /// Looks at a new frame and updates the candidate crop.
    fn observe(&mut self, f: &Frame, clock: f32) {
        let (w, h) = (f.width, f.height);
        let px = |x: usize, y: usize| {
            let i = y * f.stride + x * 4;
            f.bgra[i].max(f.bgra[i + 1]).max(f.bgra[i + 2])
        };
        let row_bright = |y: usize| (0..w).filter(|&x| px(x, y) >= Self::DARK).count() as f32 / w as f32;
        let col_bright = |x: usize| (0..h).filter(|&y| px(x, y) >= Self::DARK).count() as f32 / h as f32;
        if (0..h).all(|y| row_bright(y) <= Self::NOISE) {
            return; // entirely dark frame: no information, keep what we have
        }
        let top = Self::bar_len(h, &|i| row_bright(i));
        let bottom = Self::bar_len(h, &|i| row_bright(h - 1 - i));
        let left = Self::bar_len(w, &|i| col_bright(i));
        let right = Self::bar_len(w, &|i| col_bright(w - 1 - i));
        let tb = Self::pair(top, bottom, h) as f32 / h as f32;
        let lr = Self::pair(left, right, w) as f32 / w as f32;
        let cand = Crop { top: tb, bottom: tb, left: lr, right: lr };
        if cand != self.candidate {
            self.candidate = cand;
            self.candidate_since = clock;
        }
    }

    /// Adopts the candidate once it has been stable. Returns true when the crop changed.
    fn promote(&mut self, clock: f32) -> bool {
        if self.candidate != self.current && clock - self.candidate_since >= Self::STABLE_SECS {
            self.current = self.candidate;
            return true;
        }
        false
    }
}

/// Copy of the last screen image, so the colours can be recomputed without a new frame.
#[derive(Default)]
struct LastFrame {
    width: usize,
    height: usize,
    bgra: Vec<u8>,
}

pub struct Processor {
    settings: Settings,
    regions: Vec<Rect>,
    lut: [f32; 256],
    target: Vec<[f32; 3]>,
    state: Vec<[f32; 3]>,
    letterbox: LetterboxDetector,
    crop: Crop,
    last: LastFrame,
    clock: f32,
    /// 1 right after a scene cut, fading to 0.
    cut: f32,
}

impl Processor {
    pub fn new(settings: &Settings) -> Self {
        let mut lut = [0.0; 256];
        for (i, v) in lut.iter_mut().enumerate() {
            *v = srgb_to_linear(i as f32 / 255.0);
        }
        let mut p = Self {
            settings: settings.clone(),
            regions: Vec::new(),
            lut,
            target: Vec::new(),
            state: Vec::new(),
            letterbox: LetterboxDetector::default(),
            crop: Crop::default(),
            last: LastFrame::default(),
            clock: 0.0,
            cut: 0.0,
        };
        p.configure(settings);
        p
    }

    pub fn configure(&mut self, settings: &Settings) {
        self.settings = settings.clone();
        self.regions = settings.layout.regions();
        let n = self.regions.len();
        self.target.resize(n, [0.0; 3]);
        self.state.resize(n, [0.0; 3]);
        if !settings.letterbox {
            self.crop = Crop::default();
            self.letterbox = LetterboxDetector::default();
        }
        if settings.mode == Mode::Screen {
            self.resample(); // new layout/colour settings apply to the current picture at once
        }
    }

    pub fn led_count(&self) -> usize {
        self.regions.len()
    }

    pub fn crop(&self) -> Crop {
        self.crop
    }

    /// Takes a new screen image and updates the target colours.
    pub fn ingest(&mut self, f: &Frame) {
        if f.width == 0 || f.height == 0 {
            return;
        }
        // Keep a tightly packed copy (a few dozen KB).
        let row = f.width * 4;
        self.last.width = f.width;
        self.last.height = f.height;
        self.last.bgra.resize(row * f.height, 0);
        for y in 0..f.height {
            self.last.bgra[y * row..(y + 1) * row].copy_from_slice(&f.bgra[y * f.stride..y * f.stride + row]);
        }
        if self.settings.letterbox {
            self.letterbox.observe(f, self.clock);
            if self.letterbox.promote(self.clock) {
                self.crop = self.letterbox.current;
            }
        }
        let before = self.target.clone();
        self.resample();
        self.notice_cut(&before);
    }

    /// Speeds up the smoothing for a moment when most of the strip changed at once.
    fn notice_cut(&mut self, before: &[[f32; 3]]) {
        let change = |(a, b): (&[f32; 3], &[f32; 3])| (0..3).map(|k| (a[k] - b[k]).abs()).fold(0.0, f32::max);
        let total: f32 = self.target.iter().zip(before).map(change).sum();
        let mean = total / before.len().max(1) as f32;
        self.cut = self.cut.max(smoothstep(SCENE_CUT[0], SCENE_CUT[1], mean));
    }

    /// Recomputes the target colours from the last frame.
    fn resample(&mut self) {
        if self.last.width == 0 {
            return;
        }
        let last = std::mem::take(&mut self.last);
        let f = Frame { width: last.width, height: last.height, stride: last.width * 4, bgra: &last.bgra };
        self.sample(&f);
        self.last = last;
    }

    fn sample(&mut self, f: &Frame) {
        let c = self.crop;
        let (cw, ch) = (1.0 - c.left - c.right, 1.0 - c.top - c.bottom);
        let s = &self.settings;

        // Average colour of the whole (cropped) picture, in linear light.
        let mut mix = s.ambience;
        let mut global = [0.0f32; 3];
        if mix > 0.0 {
            let x0 = ((c.left * f.width as f32) as usize).min(f.width - 1);
            let x1 = (((1.0 - c.right) * f.width as f32) as usize).clamp(x0 + 1, f.width);
            let y0 = ((c.top * f.height as f32) as usize).min(f.height - 1);
            let y1 = (((1.0 - c.bottom) * f.height as f32) as usize).clamp(y0 + 1, f.height);
            global = average(f, &self.lut, [x0, y0, x1, y1], s.vivid);
            // In a dark scene black stays black, instead of glowing in the colour of the
            // one lit thing in the picture.
            let scene = linear_to_srgb(max3(average(f, &self.lut, [x0, y0, x1, y1], 0.0)));
            mix *= 1.0 - s.vivid * (1.0 - smoothstep(0.15, 0.45, scene));
        }
        let mut colors = Vec::with_capacity(self.regions.len());
        for r in &self.regions {
            let fx = |x: f32| ((c.left + x * cw) * f.width as f32) as usize;
            let fy = |y: f32| ((c.top + y * ch) * f.height as f32) as usize;
            let x0 = fx(r.x0).min(f.width - 1);
            let y0 = fy(r.y0).min(f.height - 1);
            let x1 = fx(r.x1).clamp(x0 + 1, f.width);
            let y1 = fy(r.y1).clamp(y0 + 1, f.height);

            let mut lin = average(f, &self.lut, [x0, y0, x1, y1], s.vivid);
            if mix > 0.0 {
                lin = add_ambience(lin, global, mix, s.vivid);
            }
            colors.push(for_led(lin, s.vivid));
        }
        lift(&mut colors, s.vivid);

        for (target, mut rgb) in self.target.iter_mut().zip(colors) {
            // Black level: fade out near-black while keeping the hue.
            let m = rgb[0].max(rgb[1]).max(rgb[2]);
            let bl = s.black_level;
            if m <= bl {
                rgb = [0.0; 3];
            } else if bl > 0.0 {
                let k = ((m - bl) / (1.0 - bl)) / m;
                rgb = rgb.map(|v| v * k);
            }
            rgb = saturate(rgb, s.saturation);
            if (s.gamma - 1.0).abs() > f32::EPSILON {
                rgb = rgb.map(|v| v.powf(s.gamma));
            }
            for (v, g) in rgb.iter_mut().zip(s.white_balance) {
                *v *= g;
            }
            *target = rgb;
        }
    }

    /// Forgets the smoothed colours, so the next frames fade in from black.
    pub fn reset_smoothing(&mut self) {
        self.state.fill([0.0; 3]);
    }

    /// Sets every LED's target to one colour (static mode / off).
    pub fn set_uniform(&mut self, c: Rgb) {
        let v = [c.r, c.g, c.b].map(|x| x as f32 / 255.0);
        let before = self.target.clone();
        self.target.fill(v);
        self.notice_cut(&before);
    }

    /// Advances smoothing by `dt` seconds and returns the colours to send.
    pub fn step(&mut self, dt: f32) -> Vec<Rgb> {
        self.clock += dt;
        if self.settings.mode == Mode::Screen && self.settings.letterbox && self.letterbox.promote(self.clock) {
            self.crop = self.letterbox.current;
            self.resample();
        }
        let s = &self.settings;
        let tau = s.smoothing_ms * (1.0 - (1.0 - CUT_SMOOTHING) * self.cut);
        let alpha = if tau <= 0.0 { 1.0 } else { 1.0 - (-dt * 1000.0 / tau).exp() };
        for (st, t) in self.state.iter_mut().zip(&self.target) {
            for k in 0..3 {
                st[k] += alpha * (t[k] - st[k]);
            }
        }
        self.cut *= (-dt / CUT_SECS).exp();

        let brightness = if s.mode == Mode::Off { 0.0 } else { s.brightness };
        let mut out: Vec<[f32; 3]> = self.state.iter().map(|c| c.map(|v| (v * brightness).clamp(0.0, 1.0))).collect();

        // Strip-wide power budget: scale everything down only when the total is too high.
        let total: f32 = out.iter().map(|c| c[0] + c[1] + c[2]).sum();
        let budget = s.power_limit * 3.0 * out.len() as f32;
        if total > budget && total > 0.0 {
            let k = budget / total;
            for c in &mut out {
                *c = c.map(|v| v * k);
            }
        }

        out.iter()
            .map(|c| {
                let [r, g, b] = c.map(|v| (v * 255.0).round() as u8);
                s.color_order.apply(Rgb::new(r, g, b))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, bgr: [u8; 3]) -> Vec<u8> {
        (0..w * h).flat_map(|_| [bgr[0], bgr[1], bgr[2], 255]).collect()
    }

    fn neutral() -> Settings {
        Settings {
            smoothing_ms: 0.0,
            saturation: 1.0,
            gamma: 1.0,
            black_level: 0.0,
            power_limit: 1.0,
            letterbox: false,
            ambience: 0.0,
            vivid: 0.0,
            ..Settings::default()
        }
    }

    fn chroma(c: Rgb) -> u8 {
        c.r.max(c.g).max(c.b) - c.r.min(c.g).min(c.b)
    }

    fn hue(c: [f32; 3]) -> f32 {
        let [r, g, b] = c;
        (3f32.sqrt() * (g - b)).atan2(2.0 * r - g - b)
    }

    /// Full-screen white at maximum saturation must give white LEDs, not yellow.
    #[test]
    fn white_and_greys_stay_neutral_at_max_saturation() {
        for v in [255u8, 200, 128, 60, 20] {
            let px = solid(64, 36, [v, v, v]);
            let f = Frame { width: 64, height: 36, stride: 64 * 4, bgra: &px };
            let mut p = Processor::new(&Settings { saturation: 3.0, ..neutral() });
            p.ingest(&f);
            let out = p.step(1.0);
            assert!(out.iter().all(|c| c.r == c.g && c.g == c.b), "grey {v}: {:?}", out[0]);
            assert!(out[0].r.abs_diff(v) <= 1, "grey {v} changed brightness: {:?}", out[0]);
        }
    }

    /// A game's slightly warm white (255,248,235) must stay near-white, not turn yellow.
    #[test]
    fn warm_off_white_is_not_boosted_to_yellow() {
        let px = solid(64, 36, [235, 248, 255]); // BGRA
        let f = Frame { width: 64, height: 36, stride: 64 * 4, bgra: &px };
        let mut p = Processor::new(&Settings { saturation: 2.0, ..neutral() });
        p.ingest(&f);
        let c = p.step(1.0)[0];
        assert!(chroma(c) <= 22, "off-white became {c:?}");
    }

    #[test]
    fn saturated_red_stays_red_and_gets_more_saturated() {
        let src = [0.8, 0.3, 0.25];
        let out = saturate(src, 2.0);
        assert!(out[0] > out[1] && out[1] > out[2]);
        let (c0, c1) = (src[0] - src[2], out[0] - out[2]);
        assert!(c1 > c0 * 1.5, "chroma {c0} -> {c1}");
        assert!((hue(src) - hue(out)).abs() < 1e-3, "hue shifted");
        // Pure red is already at the limit and stays pure red.
        assert_eq!(saturate([1.0, 0.0, 0.0], 3.0), [1.0, 0.0, 0.0]);
    }

    /// Boosting must not push a channel out of range and change the hue (orange -> yellow).
    #[test]
    fn saturation_never_shifts_hue() {
        for src in [[1.0, 0.6, 0.2], [0.2, 0.9, 0.95], [0.5, 0.4, 0.9], [0.95, 0.9, 0.1]] {
            for sat in [0.5, 1.5, 2.0, 3.0] {
                let out = saturate(src, sat);
                assert!(out.iter().all(|v| (0.0..=1.0).contains(v)));
                assert!((hue(src) - hue(out)).abs() < 1e-3, "{src:?} x{sat} -> {out:?}");
            }
        }
    }

    #[test]
    fn solid_colour_passes_through() {
        let px = solid(64, 36, [0, 0, 255]); // red in BGRA
        let f = Frame { width: 64, height: 36, stride: 64 * 4, bgra: &px };
        let mut p = Processor::new(&neutral());
        p.ingest(&f);
        let out = p.step(1.0 / 60.0);
        assert_eq!(out.len(), 63);
        assert!(out.iter().all(|c| *c == Rgb::new(255, 0, 0)));
    }

    #[test]
    fn power_limit_caps_white() {
        let px = solid(64, 36, [255, 255, 255]);
        let f = Frame { width: 64, height: 36, stride: 64 * 4, bgra: &px };
        let mut p = Processor::new(&Settings { power_limit: 0.5, ..neutral() });
        p.ingest(&f);
        let out = p.step(1.0);
        assert!(out.iter().all(|c| c.r == 128 && c.g == 128 && c.b == 128));
    }

    #[test]
    fn smoothing_converges() {
        let px = solid(32, 18, [0, 255, 0]);
        let f = Frame { width: 32, height: 18, stride: 32 * 4, bgra: &px };
        let mut p = Processor::new(&Settings { smoothing_ms: 100.0, ..neutral() });
        p.ingest(&f);
        let first = p.step(1.0 / 60.0)[0].g;
        assert!(first > 0 && first < 255);
        let mut last = 0;
        for _ in 0..120 {
            last = p.step(1.0 / 60.0)[0].g;
        }
        assert_eq!(last, 255);
    }

    #[test]
    fn letterbox_bars_are_ignored() {
        // 64x36 image: 6 black rows top and bottom, blue in between.
        let (w, h) = (64, 36);
        let mut px = solid(w, h, [255, 0, 0]);
        for y in (0..6).chain(h - 6..h) {
            for x in 0..w {
                px[(y * w + x) * 4..(y * w + x) * 4 + 3].fill(0);
            }
        }
        let f = Frame { width: w, height: h, stride: w * 4, bgra: &px };
        let mut p = Processor::new(&Settings { letterbox: true, ..neutral() });
        p.ingest(&f);
        p.step(1.0);
        p.ingest(&f);
        let out = p.step(1.0);
        // Top-edge LED 18 must be blue instead of black.
        assert_eq!(out[17], Rgb::new(0, 0, 255));
        assert!((p.crop().top - 6.0 / 36.0).abs() < 1e-6);
    }

    /// Real capture (fullscreen film, 160x90): bottom bar 11 rows of pure black,
    /// top bar 11 rows but with a title/logo in rows 3–8, and bars at value ~20.
    #[test]
    fn letterbox_with_text_inside_the_bar() {
        let (w, h) = (160, 90);
        let mut px = solid(w, h, [40, 120, 200]);
        let set = |px: &mut Vec<u8>, x: usize, y: usize, v: u8| px[(y * w + x) * 4..(y * w + x) * 4 + 3].fill(v);
        for y in (0..11).chain(h - 11..h) {
            for x in 0..w {
                set(&mut px, x, y, 20);
            }
        }
        for y in 3..9 {
            for x in 50..110 {
                set(&mut px, x, y, 90); // text in the top bar
            }
        }
        let f = Frame { width: w, height: h, stride: w * 4, bgra: &px };
        let mut p = Processor::new(&Settings { letterbox: true, ..neutral() });
        p.ingest(&f);
        p.step(1.0);
        p.ingest(&f);
        assert!((p.crop().top - 11.0 / 90.0).abs() < 1e-6, "top {:?}", p.crop());
        assert!((p.crop().bottom - 11.0 / 90.0).abs() < 1e-6);
    }

    /// YouTube paused: title text in the top bar's outer lines, player controls in
    /// the bottom bar's outer lines, and a dark picture edge.
    #[test]
    fn letterbox_with_player_overlays() {
        let (w, h) = (160, 90);
        let mut px = solid(w, h, [30, 90, 200]);
        let set = |px: &mut Vec<u8>, x: usize, y: usize, v: u8| px[(y * w + x) * 4..(y * w + x) * 4 + 3].fill(v);
        for y in (0..12).chain(h - 12..h) {
            for x in 0..w {
                set(&mut px, x, y, 0);
            }
        }
        for x in 2..40 {
            set(&mut px, x, 1, 230); // title, top-left
            set(&mut px, x, 2, 230);
        }
        for x in 1..w - 1 {
            set(&mut px, x, h - 5, 200); // progress bar
        }
        for y in h - 3..h - 1 {
            for x in (2..w).step_by(9) {
                set(&mut px, x, y, 230); // buttons
                set(&mut px, x + 1, y, 230);
            }
        }
        let f = Frame { width: w, height: h, stride: w * 4, bgra: &px };
        let mut p = Processor::new(&Settings { letterbox: true, ..neutral() });
        p.ingest(&f);
        p.step(1.0);
        assert!((p.crop().top - 12.0 / 90.0).abs() < 1e-6, "{:?}", p.crop());
        assert!((p.crop().bottom - 12.0 / 90.0).abs() < 1e-6);
    }

    /// A paused video delivers one frame and then nothing: the crop must still be applied.
    #[test]
    fn letterbox_applies_without_new_frames() {
        let (w, h) = (160, 90);
        let mut px = solid(w, h, [0, 128, 255]); // orange
        for y in (0..12).chain(h - 12..h) {
            for x in 0..w {
                px[(y * w + x) * 4..(y * w + x) * 4 + 3].fill(0);
            }
        }
        let f = Frame { width: w, height: h, stride: w * 4, bgra: &px };
        let mut p = Processor::new(&Settings { letterbox: true, ..neutral() });
        p.ingest(&f); // the only frame
        let mut out = Vec::new();
        for _ in 0..60 {
            out = p.step(1.0 / 60.0); // one second without frames
        }
        assert!(p.crop().top > 0.1);
        assert_eq!(out[17], Rgb::new(255, 128, 0), "top LED shows the picture, not the bar");
    }

    /// Ambience mixes the picture's average colour into dark edges.
    #[test]
    fn ambience_lights_up_dark_edges() {
        let (w, h) = (160, 90);
        let mut px = solid(w, h, [0, 0, 0]);
        for y in 30..60 {
            for x in 60..100 {
                px[(y * w + x) * 4..(y * w + x) * 4 + 3].copy_from_slice(&[0, 128, 255]); // orange centre
            }
        }
        let f = Frame { width: w, height: h, stride: w * 4, bgra: &px };
        let mut plain = Processor::new(&neutral());
        plain.ingest(&f);
        assert_eq!(plain.step(1.0)[0], Rgb::BLACK);
        let mut moody = Processor::new(&Settings { ambience: 0.5, ..neutral() });
        moody.ingest(&f);
        let c = moody.step(1.0)[0];
        assert!(c.r > c.g && c.g > c.b && c.r > 40, "{c:?}");
    }

    /// Dark content on one side only (night sky) must not be treated as a bar.
    #[test]
    fn one_sided_dark_area_is_not_a_bar() {
        let (w, h) = (160, 90);
        let mut px = solid(w, h, [40, 120, 200]);
        for y in 0..20 {
            for x in 0..w {
                px[(y * w + x) * 4..(y * w + x) * 4 + 3].fill(5);
            }
        }
        let f = Frame { width: w, height: h, stride: w * 4, bgra: &px };
        let mut p = Processor::new(&Settings { letterbox: true, ..neutral() });
        p.ingest(&f);
        p.step(1.0);
        p.ingest(&f);
        assert_eq!(p.crop(), Crop::default());
    }

    /// Runs a picture of the given pixels (RGB) until the colours have settled.
    fn settled(s: &Settings, pixel: impl Fn(usize, usize) -> [u8; 3]) -> Rgb {
        let (w, h) = (96, 54);
        let px: Vec<u8> =
            (0..w * h).flat_map(|i| pixel(i % w, i / w)).collect::<Vec<_>>().chunks(3).flat_map(|c| [c[2], c[1], c[0], 255]).collect();
        let mut p = Processor::new(s);
        p.ingest(&Frame { width: w, height: h, stride: w * 4, bgra: &px });
        p.step(1000.0)[30]
    }

    /// Sunlit leaves between shadows and haze, like a jungle scene in a film: the
    /// plain average is a dim grey-green, the strip should show a bright green.
    #[test]
    fn vivid_brings_out_green_in_a_dim_jungle() {
        let jungle = |x: usize, y: usize| match (x + y) % 4 {
            0 => [60, 110, 40],
            1 => [70, 80, 75],
            _ => [14, 18, 12],
        };
        let plain = settled(&neutral(), jungle);
        let vivid = settled(&Settings { vivid: 0.8, ..neutral() }, jungle);
        let share = |c: Rgb| c.g as f32 / (c.r as f32 + c.g as f32 + c.b as f32);
        assert!(vivid.g as f32 > plain.g as f32 * 1.8, "{plain:?} -> {vivid:?}");
        assert!(share(vivid) > 0.55 && share(plain) < 0.45, "{plain:?} -> {vivid:?}");
    }

    #[test]
    fn vivid_keeps_greys_neutral_and_night_dark() {
        let s = Settings { vivid: 1.0, ..neutral() };
        for v in [255u8, 128, 60, 20] {
            let c = settled(&s, |_, _| [v; 3]);
            assert!(c.r == c.g && c.g == c.b, "grey {v}: {c:?}");
        }
        assert!(chroma(settled(&s, |_, _| [255, 248, 235])) <= 22, "warm white stays white");
        let night = settled(&s, |_, _| [6, 8, 16]);
        assert!(night.b < 30, "{night:?}");
        assert_eq!(settled(&s, |_, _| [0; 3]), Rgb::BLACK);
    }

    /// A dimly lit face next to a blue wall: the LEDs at the face are warm, not grey.
    #[test]
    fn skin_in_a_dark_blue_scene_stays_warm() {
        let s = Settings { vivid: 0.8, ..neutral() };
        let c = settled(&s, |x, _| if x < 60 { [46, 42, 42] } else { [32, 74, 103] });
        assert!(c.r > 46 && c.r as f32 > 1.2 * c.b as f32 && c.g >= c.b, "{c:?}");
        // Not skin: grey, and the warm white of a game or lamp.
        assert_eq!(bring_out_skin([0.2; 3], 1.0), [0.2; 3]);
        assert_eq!(bring_out_skin([1.0, 0.97, 0.92], 1.0), [1.0, 0.97, 0.92]);
        assert_eq!(bring_out_skin([0.1, 0.3, 0.4], 1.0), [0.1, 0.3, 0.4]);
    }

    /// Ambience lights a black edge in the scene's colour, but does not tint a blue one.
    #[test]
    fn ambience_leaves_an_led_its_own_colour() {
        let (blue, orange) = ([0.02, 0.05, 0.2], [0.8, 0.3, 0.05]);
        let plain = add_ambience(blue, orange, 0.2, 0.0);
        let vivid = add_ambience(blue, orange, 0.2, 1.0);
        assert!(plain[0] > plain[2], "{plain:?}");
        assert!(vivid[2] > vivid[1] && vivid[1] > vivid[0], "{vivid:?}");
        assert!((max3(vivid) - max3(plain)).abs() < 1e-6, "same amount of light");
        let edge = add_ambience([0.0; 3], orange, 0.2, 1.0);
        assert!(edge[0] > edge[1] && edge[1] > edge[2], "{edge:?}");
    }

    /// The lift stops at full brightness instead of clipping, which would shift the hue.
    #[test]
    fn lift_keeps_the_proportions_of_a_colour() {
        let before = [[0.3, 0.15, 0.03], [0.9, 0.45, 0.09], [0.0; 3]];
        let mut after = before;
        lift(&mut after, 1.0);
        assert!(after[0][0] > before[0][0]);
        assert!(after.iter().all(|c| max3(*c) <= 1.0 + 1e-6));
        for c in &after[..2] {
            assert!((c[1] / c[0] - 0.5).abs() < 1e-3 && (c[2] / c[0] - 0.1).abs() < 1e-3, "{c:?}");
        }
    }

    /// A cut to another scene is there quickly; something moving past one edge is calm.
    #[test]
    fn a_new_scene_is_faster_than_movement() {
        let (w, h) = (96, 54);
        // Progress of LED 1 (bottom left) after 100 ms when the picture left of `edge` turns white.
        let progress = |edge: usize| {
            let mut p = Processor::new(&Settings { smoothing_ms: 500.0, ..neutral() });
            let picture = |edge: usize| -> Vec<u8> {
                (0..w * h).flat_map(|i| if i % w < edge { [220, 220, 220, 255] } else { [20, 20, 20, 255] }).collect()
            };
            for (edge, seconds) in [(0, 1000.0), (edge, 0.0)] {
                p.ingest(&Frame { width: w, height: h, stride: w * 4, bgra: &picture(edge) });
                p.step(seconds);
            }
            let mut c = Rgb::BLACK;
            for _ in 0..6 {
                c = p.step(1.0 / 60.0)[0];
            }
            (c.r as f32 - 20.0) / 200.0
        };
        let (cut, movement) = (progress(w), progress(4));
        assert!(cut > 0.6, "cut {cut}");
        assert!(movement > 0.0 && movement < 0.2, "movement {movement}");
    }
}
