//! Changes a model into tables and constants for fast use on pixels.
//!
//! The byte path and the float path use the same formulas in 32-bit floating point, so they
//! agree. No formula contains an 8-bit step.

use std::sync::Arc;

use super::PixelAdjustment;
use super::curve::{Curve, Interpolation, Spline};
use super::gradient::TABLE_PARTS;
use super::looks;
use super::model::*;
use super::tone::*;

/// Input values above this limit are not useful. The limit keeps infinity out of the formulas.
const HIGHEST: f32 = 1e6;

/// Makes the fast form of an adjustment. The model should be valid. A model with bad values
/// gives a wrong color, but no panic.
pub fn prepare(a: &Adjustment) -> Arc<dyn PixelAdjustment> {
    if a.is_neutral() {
        return Arc::new(Identity);
    }
    match a {
        Adjustment::BrightnessContrast(b) if b.use_legacy => Tones::arc([(); 3].map(|()| legacy_contrast(b)), false),
        Adjustment::BrightnessContrast(b) => Tones::arc([(); 3].map(|()| brightness_contrast(b)), false),
        Adjustment::Levels(l) => Tones::arc([1, 2, 3].map(|c| levels(&l.channels[c], &l.channels[0])), false),
        Adjustment::Curves(c) => Tones::arc([1, 2, 3].map(|i| curves(&c.channels[i], &c.channels[0], c.interpolation)), false),
        Adjustment::Exposure(e) => Arc::new(ExposureMap::new(e)),
        Adjustment::Vibrance(v) => Colors::arc(vibrance(v)),
        Adjustment::HueSaturation(h) if h.colorize => Colors::arc(colorize(h)),
        Adjustment::HueSaturation(h) => Colors::arc(hue_saturation(h)),
        Adjustment::ColorBalance(c) => Colors::arc(color_balance(c)),
        Adjustment::BlackAndWhite(b) => Colors::arc(black_and_white(b)),
        Adjustment::PhotoFilter(p) => Colors::arc(photo_filter(p)),
        Adjustment::ChannelMixer(m) => Colors::arc(channel_mixer(m)),
        Adjustment::ColorLookup(l) => {
            let Some(table) = l.table.clone().or_else(|| looks::table(&l.look)) else { return Arc::new(Identity) };
            if table.validate().is_err() {
                return Arc::new(Identity);
            }
            Arc::new(Colors { top: table.top(), clip: false, dither: l.dither, f: move |c| table.eval(c) })
        }
        Adjustment::Invert => Tones::arc([(); 3].map(|()| |v: f32| 1.0 - v), true),
        Adjustment::Posterize(p) => Tones::arc([(); 3].map(|()| posterize(p.levels)), true),
        Adjustment::Threshold(t) => {
            let level = t.level as f32 - 0.5;
            let f = move |c| [if luma(c) * 255.0 >= level { 1.0 } else { 0.0 }; 3];
            Arc::new(Colors { top: 1.0, clip: true, dither: false, f })
        }
        Adjustment::GradientMap(g) => Arc::new(Colors { top: 1.0, clip: true, dither: g.dither, f: gradient_map(g) }),
        Adjustment::SelectiveColor(s) => Colors::arc(selective_color(s)),
    }
}

/// An adjustment that changes nothing.
pub struct Identity;

impl PixelAdjustment for Identity {
    fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        rgb
    }

    fn apply_linear(&self, rgb: [f32; 3]) -> [f32; 3] {
        rgb
    }

    fn is_identity(&self) -> bool {
        true
    }

    fn apply_row(&self, _row: &mut [f32]) {}
    fn apply_row_linear(&self, _row: &mut [f32]) {}
    fn apply_row_u8(&self, _row: &mut [u8], _x: u32, _y: u32) {}
}

// --- Adjustments of one channel at a time --------------------------------------------------

/// One function for each channel.
struct Tones<F> {
    f: [F; 3],
    /// The output for white. Values above white continue in proportion to it.
    white: [f32; 3],
    /// Values above white count as white.
    clip: bool,
    bytes: [[u8; 256]; 3],
}

impl<F: Fn(f32) -> f32 + Send + Sync + 'static> Tones<F> {
    fn arc(f: [F; 3], clip: bool) -> Arc<dyn PixelAdjustment> {
        let white = [f[0](1.0), f[1](1.0), f[2](1.0)];
        let bytes = std::array::from_fn(|c| std::array::from_fn(|i| to_byte(f[c](UNIT[i]))));
        Arc::new(Self { f, white, clip, bytes })
    }

    #[inline(always)]
    fn channel(&self, c: usize, v: f32) -> f32 {
        if v > 1.0 && !self.clip {
            self.white[c] * v.min(HIGHEST)
        } else {
            // NaN and negative values count as black.
            self.f[c](v.max(0.0).min(1.0))
        }
    }
}

impl<F: Fn(f32) -> f32 + Send + Sync + 'static> PixelAdjustment for Tones<F> {
    #[inline(always)]
    fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        [self.channel(0, c[0]), self.channel(1, c[1]), self.channel(2, c[2])]
    }

    fn apply_row_u8(&self, row: &mut [u8], _x: u32, _y: u32) {
        map_bytes(&self.bytes, row);
    }
}

fn map_bytes(bytes: &[[u8; 256]; 3], row: &mut [u8]) {
    for p in row.chunks_exact_mut(4) {
        p[0] = bytes[0][p[0] as usize];
        p[1] = bytes[1][p[1] as usize];
        p[2] = bytes[2][p[2] as usize];
    }
}

/// The curves for the brightness and the contrast. The end points stay, so no tone clips. The
/// brightness moves the midtones most. The contrast makes an S-shape around the middle gray.
fn brightness_contrast(b: &BrightnessContrast) -> impl Fn(f32) -> f32 + Send + Sync + 'static + use<> {
    let s = b.brightness.unsigned_abs().min(150) as f32 / 100.0;
    let light = Curve::from_points(&[(0.0, 0.0), (130.0 - 26.0 * s, 130.0 + 51.0 * s), (233.0 - 48.0 * s, 233.0 + 10.0 * s), (255.0, 255.0)]);
    let d = 0.3 * b.contrast.clamp(-100, 100) as f32;
    let steep = Curve::from_points(&[(0.0, 0.0), (63.75, 63.75 - d), (191.25, 191.25 + d), (255.0, 255.0)]);
    let (light, steep) = (Spline::new(&light, Interpolation::Natural), Spline::new(&steep, Interpolation::Natural));
    let (up, down) = (b.brightness > 0, b.brightness < 0);
    let contrast = b.contrast != 0;
    move |v| {
        // A negative brightness is the mirror image of a positive one.
        let v = if up {
            light.eval(v)
        } else if down {
            1.0 - light.eval(1.0 - v)
        } else {
            v
        };
        if contrast { steep.eval(v) } else { v }
    }
}

/// The linear method: it adds the brightness and multiplies the distance from the middle gray.
fn legacy_contrast(b: &BrightnessContrast) -> impl Fn(f32) -> f32 + Send + Sync + 'static + use<> {
    let add = b.brightness.clamp(-100, 100) as f32 / 255.0;
    let c = b.contrast.clamp(-100, 100) as f32 / 100.0;
    // At 100, the slope has no limit and the result is a threshold between 127 and 128.
    let slope = if c < 0.0 { 1.0 + c } else { 1.0 / (1.0 - c).max(1e-5) };
    move |v| ((v + add - 0.5) * slope + 0.5).clamp(0.0, 1.0)
}

/// One channel of Levels.
struct LevelsMap {
    black: f32,
    scale: f32,
    power: Option<Power>,
    out: f32,
    range: f32,
}

impl LevelsMap {
    fn new(l: &LevelsChannel) -> Self {
        let black = l.input_black as f32 / 255.0;
        let gamma = l.gamma.clamp(0.1, 9.99);
        Self {
            black,
            scale: 1.0 / (l.input_white as f32 / 255.0 - black).max(1e-4),
            power: (gamma != 1.0).then(|| Power::new(1.0 / gamma)),
            out: l.output_black as f32 / 255.0,
            range: (l.output_white - l.output_black) as f32 / 255.0,
        }
    }

    #[inline(always)]
    fn eval(&self, v: f32) -> f32 {
        let t = ((v - self.black) * self.scale).clamp(0.0, 1.0);
        let t = match &self.power {
            Some(p) => p.eval(t),
            None => t,
        };
        self.out + self.range * t
    }
}

fn levels(channel: &LevelsChannel, composite: &LevelsChannel) -> impl Fn(f32) -> f32 + Send + Sync + 'static + use<> {
    let neutral = LevelsChannel::default();
    let first = (*channel != neutral).then(|| LevelsMap::new(channel));
    let second = (*composite != neutral).then(|| LevelsMap::new(composite));
    move |v| {
        let v = first.as_ref().map_or(v, |l| l.eval(v));
        second.as_ref().map_or(v, |l| l.eval(v))
    }
}

fn curves(channel: &Curve, composite: &Curve, i: Interpolation) -> impl Fn(f32) -> f32 + Send + Sync + 'static + use<> {
    let first = (!channel.is_neutral()).then(|| Spline::new(channel, i));
    let second = (!composite.is_neutral()).then(|| Spline::new(composite, i));
    move |v| {
        let v = first.as_ref().map_or(v, |s| s.eval(v));
        second.as_ref().map_or(v, |s| s.eval(v))
    }
}

/// Equal parts of the 256 input tones. The first part becomes black and the last one white.
fn posterize(levels: i32) -> impl Fn(f32) -> f32 + Send + Sync + 'static {
    let n = levels.clamp(2, 255) as f32;
    // The small addition removes the error of the division by 255. It is less than one 16-bit step.
    move |v| ((v * (255.0 / 256.0) + 2e-6) * n).floor() / (n - 1.0)
}

/// Exposure works in linear light. A 32-bit document already contains linear light.
struct ExposureMap {
    gain: f32,
    offset: f32,
    power: Option<Power>,
    bytes: [[u8; 256]; 3],
}

impl ExposureMap {
    fn new(e: &Exposure) -> Self {
        let gamma = e.gamma.clamp(0.01, 9.99);
        let power = (gamma != 1.0).then(|| Power::new(1.0 / gamma));
        let mut m = Self { gain: e.exposure.clamp(-20.0, 20.0).exp2(), offset: e.offset, power, bytes: [[0; 256]; 3] };
        m.bytes = [std::array::from_fn(|i| to_byte(m.encoded(UNIT[i]))); 3];
        m
    }

    #[inline(always)]
    fn linear(&self, v: f32) -> f32 {
        let v = (v.max(0.0).min(HIGHEST) * self.gain + self.offset).max(0.0);
        match &self.power {
            Some(p) => p.eval(v),
            None => v,
        }
    }

    #[inline(always)]
    fn encoded(&self, v: f32) -> f32 {
        let t = transfer();
        t.encode(self.linear(t.decode(v.min(HIGHEST))))
    }
}

impl PixelAdjustment for ExposureMap {
    #[inline(always)]
    fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        [self.encoded(c[0]), self.encoded(c[1]), self.encoded(c[2])]
    }

    #[inline(always)]
    fn apply_linear(&self, c: [f32; 3]) -> [f32; 3] {
        [self.linear(c[0]), self.linear(c[1]), self.linear(c[2])]
    }

    fn apply_row_u8(&self, row: &mut [u8], _x: u32, _y: u32) {
        map_bytes(&self.bytes, row);
    }
}

// --- Adjustments of the complete color -----------------------------------------------------

/// A function of the complete color. The function gets values from 0 to `top` only.
struct Colors<F> {
    f: F,
    top: f32,
    /// Values above `top` count as `top`. Without this, the function gets the color at a lower
    /// intensity, and the result gets the original intensity again.
    clip: bool,
    dither: bool,
}

impl<F: Fn([f32; 3]) -> [f32; 3] + Send + Sync + 'static> Colors<F> {
    fn arc(f: F) -> Arc<dyn PixelAdjustment> {
        Arc::new(Self { f, top: 1.0, clip: false, dither: false })
    }
}

impl<F: Fn([f32; 3]) -> [f32; 3] + Send + Sync + 'static> PixelAdjustment for Colors<F> {
    #[inline(always)]
    fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        let inside = |v: f32| v >= 0.0 && v <= self.top;
        if inside(c[0]) && inside(c[1]) && inside(c[2]) {
            return (self.f)(c);
        }
        let limit = if self.clip { self.top } else { HIGHEST };
        // The order of `max` and `min` changes NaN to 0.
        let c = c.map(|v| v.max(0.0).min(limit));
        let k = (max3(c) / self.top).max(1.0);
        (self.f)(c.map(|v| v / k)).map(|v| v * k)
    }

    fn dither(&self) -> bool {
        self.dither
    }
}

/// The weight of a skin tone. `q` is the hue in units of 60 degrees, from -1 (magenta) through
/// 0 (red) to 1 (yellow). Skin has hues from red to orange.
#[inline(always)]
fn skin(q: f32) -> f32 {
    ((q + 0.25) * 4.0).min((1.0 - q) * 3.0).clamp(0.0, 1.0)
}

fn vibrance(v: &Vibrance) -> impl Fn([f32; 3]) -> [f32; 3] + Send + Sync + 'static + use<> {
    let amount = v.vibrance as f32 / 100.0;
    let saturation = 1.0 + v.saturation as f32 / 100.0;
    let protection = if v.vibrance > 0 { v.skin_protection as f32 / 100.0 } else { 0.0 };
    move |c| {
        let (mx, l) = (max3(c), luma(c));
        let d = mx - min3(c);
        if d <= 0.0 {
            return c;
        }
        let s = if c[0] == mx { protection * skin((c[1] - c[2]) / d) } else { 0.0 };
        let k = saturation * (1.0 + amount * (1.0 - d) * (1.0 - s));
        clip_color([l + (c[0] - l) * k, l + (c[1] - l) * k, l + (c[2] - l) * k], l)
    }
}

/// Mixes with white (positive) or with black (negative).
#[inline(always)]
fn lighten(c: [f32; 3], l: f32) -> [f32; 3] {
    let (k, add) = if l > 0.0 { (1.0 - l, l) } else { (1.0 + l, 0.0) };
    [c[0] * k + add, c[1] * k + add, c[2] * k + add]
}

/// The weight of a color range at a hue in degrees.
fn range_weight(bounds: &[i32; 4], hue: i32) -> f32 {
    let turn = |from: i32, to: i32| (to - from).rem_euclid(360) as f32;
    let [a, b, c, d] = *bounds;
    let x = turn(a, hue);
    let (up, flat, end) = (turn(a, b), turn(a, b) + turn(b, c), turn(a, b) + turn(b, c) + turn(c, d));
    if x < up {
        x / up
    } else if x <= flat {
        1.0
    } else if x < end {
        (end - x) / (end - flat)
    } else {
        0.0
    }
}

fn hue_saturation(h: &HueSaturation) -> impl Fn([f32; 3]) -> [f32; 3] + Send + Sync + 'static + use<> {
    // The bounds are whole degrees, so straight lines between the 361 entries are exact. Each
    // entry has the change of the hue (in units of 60 degrees), of the saturation and of the
    // lightness.
    let table: Vec<[f32; 3]> = (0..=360)
        .map(|hue| {
            let mut sum = [h.hue as f32 / 60.0, h.saturation as f32 / 100.0, 0.0];
            for r in &h.ranges {
                let w = range_weight(&r.bounds, hue);
                sum[0] += w * r.hue as f32 / 60.0;
                sum[1] += w * r.saturation as f32 / 100.0;
                sum[2] += w * r.lightness as f32 / 100.0;
            }
            [sum[0], sum[1].clamp(-1.0, 1.0), sum[2]]
        })
        .collect();
    let light = h.lightness as f32 / 100.0;
    move |c| {
        let (mx, mn) = (max3(c), min3(c));
        let d = mx - mn;
        if d <= 0.0 {
            return lighten(c, light);
        }
        let hue = hue6(c, mx, d);
        let p = hue * 60.0;
        let i = (p as usize).min(359);
        let [turn, saturation, local] = lerp3(table[i], table[i + 1], p - i as f32);
        let mut out = c;
        if turn != 0.0 || saturation != 0.0 {
            let l = (mx + mn) * 0.5;
            // The largest distance between the channels at this lightness.
            let room = 1.0 - (2.0 * l - 1.0).abs();
            let k = if saturation > 0.0 { 1.0 / (1.0 - saturation) } else { 1.0 + saturation };
            let d = (d * k).min(room);
            let mut hue = hue + turn;
            while hue >= 6.0 {
                hue -= 6.0;
            }
            while hue < 0.0 {
                hue += 6.0;
            }
            out = from_hue6(hue, l - d * 0.5, d);
        }
        // A gray pixel has no hue, so the lightness of a range has less effect near gray.
        lighten(out, (light + local * (2.0 * d).min(1.0)).clamp(-1.0, 1.0))
    }
}

fn colorize(h: &HueSaturation) -> impl Fn([f32; 3]) -> [f32; 3] + Send + Sync + 'static + use<> {
    let tint = from_hue6((h.colorize_hue as f32).rem_euclid(360.0) / 60.0, -0.5, 1.0).map(|v| v * h.colorize_saturation as f32 / 100.0);
    let light = h.colorize_lightness as f32 / 100.0;
    move |c| {
        let l = (max3(c) + min3(c)) * 0.5;
        let d = 1.0 - (2.0 * l - 1.0).abs();
        lighten([l + d * tint[0], l + d * tint[1], l + d * tint[2]], light)
    }
}

fn color_balance(b: &ColorBalance) -> impl Fn([f32; 3]) -> [f32; 3] + Send + Sync + 'static + use<> {
    let [s, m, h] = [b.shadows, b.midtones, b.highlights].map(|r| r.map(|v| v as f32 / 255.0));
    let preserve = b.preserve_luminosity;
    move |c| {
        let y = luma(c);
        let (ws, wm, wh) = ((1.0 - y) * (1.0 - y), 4.0 * y * (1.0 - y), y * y);
        let shift = |i: usize| c[i] + ws * s[i] + wm * m[i] + wh * h[i];
        let out = [shift(0), shift(1), shift(2)];
        if preserve { set_luma(out, y) } else { out.map(|v| v.max(0.0).min(1.0)) }
    }
}

fn black_and_white(b: &BlackAndWhite) -> impl Fn([f32; 3]) -> [f32; 3] + Send + Sync + 'static + use<> {
    let w = b.weights().map(|v| v as f32 / 100.0);
    let tint = b.tint.then(|| unit3(b.tint_color));
    move |c| {
        let (mx, mn) = (max3(c), min3(c));
        let mid = c[0].min(c[1]).max(c[0].max(c[1]).min(c[2]));
        // A color is a gray, plus a part of one primary color (red, green or blue), plus a part
        // of one secondary color (yellow, cyan or magenta).
        let primary = if c[0] == mx {
            w[0]
        } else if c[1] == mx {
            w[2]
        } else {
            w[4]
        };
        let secondary = if c[2] == mn {
            w[1]
        } else if c[0] == mn {
            w[3]
        } else {
            w[5]
        };
        let gray = (mn + (mx - mid) * primary + (mid - mn) * secondary).max(0.0).min(1.0);
        match tint {
            Some(t) => set_luma(t, gray),
            None => [gray; 3],
        }
    }
}

fn photo_filter(p: &PhotoFilter) -> impl Fn([f32; 3]) -> [f32; 3] + Send + Sync + 'static + use<> {
    let density = p.density as f32 / 100.0;
    let f = unit3(p.color).map(|v| 1.0 - density + density * v);
    let preserve = p.preserve_luminosity;
    move |c| {
        let out = [c[0] * f[0], c[1] * f[1], c[2] * f[2]];
        if preserve { set_luma(out, luma(c)) } else { out }
    }
}

fn channel_mixer(m: &ChannelMixer) -> impl Fn([f32; 3]) -> [f32; 3] + Send + Sync + 'static + use<> {
    let rows = if m.monochrome { [m.gray; 3] } else { [m.red, m.green, m.blue] };
    let r = rows.map(|r| r.map(|v| v as f32 / 100.0));
    move |c| {
        let row = |r: &[f32; 4]| (r[0] * c[0] + r[1] * c[1] + r[2] * c[2] + r[3]).max(0.0);
        [row(&r[0]), row(&r[1]), row(&r[2])]
    }
}

fn gradient_map(g: &GradientMap) -> impl Fn([f32; 3]) -> [f32; 3] + Send + Sync + 'static + use<> {
    let table = g.gradient.table(g.method, g.reverse);
    move |c| {
        let p = luma(c) * TABLE_PARTS as f32;
        let i = (p as usize).min(TABLE_PARTS - 1);
        let (a, b, t) = (&table[i], &table[i + 1], p - i as f32);
        let mix = |k: usize| lerp(a[k], b[k], t);
        lerp3(c, [mix(0), mix(1), mix(2)], mix(3))
    }
}

fn selective_color(s: &SelectiveColor) -> impl Fn([f32; 3]) -> [f32; 3] + Send + Sync + 'static + use<> {
    // Most adjustments change only some of the nine ranges.
    let active: Vec<(usize, [f32; 4])> =
        s.ranges.iter().enumerate().filter(|(_, r)| **r != [0; 4]).map(|(i, r)| (i, r.map(|v| v as f32 / 100.0))).collect();
    let relative = s.method == InkMethod::Relative;
    move |c| {
        let (mx, mn) = (max3(c), min3(c));
        let mid = c[0].min(c[1]).max(c[0].max(c[1]).min(c[2]));
        let mut out = c;
        for (range, [ink_c, ink_m, ink_y, ink_k]) in &active {
            // How much of the color belongs to the range.
            let w = match range {
                0 if c[0] == mx => mx - mid,
                1 if c[2] == mn => mid - mn,
                2 if c[1] == mx => mx - mid,
                3 if c[0] == mn => mid - mn,
                4 if c[2] == mx => mx - mid,
                5 if c[1] == mn => mid - mn,
                6 => (mn - 0.5) * 2.0,
                7 => 1.0 - ((mx - 0.5).abs() + (mn - 0.5).abs()),
                8 => (0.5 - mx) * 2.0,
                _ => 0.0,
            };
            if w > 0.0 {
                for (i, ink) in [ink_c, ink_m, ink_y].into_iter().enumerate() {
                    let v = c[i];
                    let change = (-1.0 - ink) * ink_k - ink;
                    let change = if relative { change * (1.0 - v) } else { change };
                    out[i] += change.clamp(-v, 1.0 - v) * w;
                }
            }
        }
        out.map(|v| v.max(0.0).min(1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::adjust::lut::Lut;

    fn close(a: [f32; 3], b: [f32; 3], e: f32) {
        assert!((0..3).all(|i| (a[i] - b[i]).abs() <= e), "{a:?} and {b:?}");
    }

    /// Checks one color. The expected values in the tests below are calculated by hand.
    fn gives(a: Adjustment, input: [f32; 3], want: [f32; 3]) {
        close(prepare(&a).apply(input), want, 2e-5);
    }

    fn bytes(a: Adjustment, input: [u8; 3]) -> [u8; 3] {
        let mut row = [input[0], input[1], input[2], 77];
        prepare(&a).apply_row_u8(&mut row, 0, 0);
        assert_eq!(row[3], 77, "the alpha stays");
        [row[0], row[1], row[2]]
    }

    const RED: [f32; 3] = [1.0, 0.0, 0.0];
    const PALE: [f32; 3] = [0.6, 0.4, 0.4];

    /// Strong settings of each type, for tests that apply to all types.
    fn samples() -> Vec<Adjustment> {
        let curve = Curve::from_points(&[(0.0, 10.0), (70.0, 40.0), (180.0, 220.0), (255.0, 240.0)]);
        let mut hue = HueSaturation { hue: 35, saturation: 40, lightness: -10, ..Default::default() };
        hue.ranges[0].hue = -50;
        hue.ranges[4].saturation = -80;
        hue.ranges[2].lightness = 60;
        let mut opacity = Gradient::evenly(&[[20, 0, 90], [250, 60, 10], [255, 250, 200]]);
        opacity.opacities = vec![OpacityStop { opacity: 0.3, ..Default::default() }, OpacityStop { pos: 1.0, ..Default::default() }];
        let mut selective = SelectiveColor::default();
        selective.ranges = std::array::from_fn(|i| [i as i32 * 10 - 40, 30, -25, 15 - i as i32 * 5]);
        let level = LevelsChannel { input_black: 20, gamma: 1.4, input_white: 230, output_black: 12, output_white: 250 };
        let mut v = vec![
            Adjustment::BrightnessContrast(BrightnessContrast { brightness: 60, contrast: 35, use_legacy: false }),
            Adjustment::BrightnessContrast(BrightnessContrast { brightness: -90, contrast: -60, use_legacy: false }),
            Adjustment::BrightnessContrast(BrightnessContrast { brightness: 30, contrast: 40, use_legacy: true }),
            Adjustment::Levels(Levels { channels: [level, LevelsChannel { gamma: 0.5, ..Default::default() }, level, Default::default()] }),
            Adjustment::Curves(Curves { channels: [curve.clone(), Curve::default(), curve, Curve::default()], ..Default::default() }),
            Adjustment::Exposure(Exposure { exposure: 0.8, offset: -0.01, gamma: 1.3 }),
            Adjustment::Vibrance(Vibrance { vibrance: 70, saturation: 20, skin_protection: 60 }),
            Adjustment::Vibrance(Vibrance { vibrance: -60, saturation: -20, skin_protection: 60 }),
            Adjustment::HueSaturation(hue),
            Adjustment::HueSaturation(HueSaturation { colorize: true, colorize_hue: 210, colorize_lightness: 12, ..Default::default() }),
            Adjustment::ColorBalance(ColorBalance {
                shadows: [-20, 10, 40],
                midtones: [30, 0, -30],
                highlights: [10, 5, -60],
                preserve_luminosity: true,
            }),
            Adjustment::ColorBalance(ColorBalance {
                shadows: [-20, 10, 40],
                midtones: [30, 0, -30],
                highlights: [90, 5, -60],
                preserve_luminosity: false,
            }),
            Adjustment::BlackAndWhite(BlackAndWhite { tint: true, reds: -40, blues: 250, ..Default::default() }),
            Adjustment::PhotoFilter(PhotoFilter { density: 80, ..Default::default() }),
            Adjustment::ChannelMixer(ChannelMixer { red: [70, 50, -20, 5], monochrome: false, ..Default::default() }),
            Adjustment::ChannelMixer(ChannelMixer { monochrome: true, ..Default::default() }),
            Adjustment::ColorLookup(ColorLookup { look: "Teal and Orange".into(), ..Default::default() }),
            Adjustment::ColorLookup(ColorLookup { look: "Cross Process".into(), dither: true, ..Default::default() }),
            Adjustment::Invert,
            Adjustment::Posterize(Posterize { levels: 6 }),
            Adjustment::Threshold(Threshold { level: 100 }),
            Adjustment::GradientMap(GradientMap { gradient: opacity, method: GradientMethod::Perceptual, ..Default::default() }),
            Adjustment::GradientMap(GradientMap { dither: true, reverse: true, ..Default::default() }),
            Adjustment::SelectiveColor(selective),
        ];
        assert!(v.iter_mut().all(|a| a.validate().is_ok() && !a.is_neutral()));
        assert!(TYPES.iter().all(|t| v.iter().any(|a| a.key() == t.0)), "one sample for each type");
        v
    }

    /// Colors from the complete range: all grays and a grid with uneven steps.
    fn colors() -> Vec<[u8; 3]> {
        let mut v: Vec<[u8; 3]> = (0..=255).map(|i| [i; 3]).collect();
        for r in (0..=255).step_by(17) {
            for g in (0..=255).step_by(15) {
                v.extend((0..=255).step_by(51).map(|b| [r as u8, g as u8, b as u8]));
            }
        }
        v
    }

    #[test]
    fn neutral_parameters_do_not_change_a_pixel() {
        let mut neutral: Vec<Adjustment> = TYPES
            .iter()
            .filter(|t| !matches!(t.0, "blackAndWhite" | "photoFilter" | "invert" | "posterize" | "threshold" | "gradientMap"))
            .map(|t| Adjustment::new(t.0).unwrap())
            .collect();
        neutral.push(Adjustment::BrightnessContrast(BrightnessContrast { use_legacy: true, ..Default::default() }));
        neutral.push(Adjustment::GradientMap(GradientMap {
            gradient: Gradient { opacities: vec![OpacityStop { opacity: 0.0, ..Default::default() }], ..Default::default() },
            ..Default::default()
        }));
        for a in neutral {
            let p = prepare(&a);
            assert!(p.is_identity(), "{a:?}");
            for c in colors() {
                let mut row = [c[0], c[1], c[2], 9];
                p.apply_row_u8(&mut row, 3, 4);
                assert_eq!(row, [c[0], c[1], c[2], 9]);
            }
            for c in [[0.1, -2.0, 7.5], [0.123_456_7, 0.9, 1.0]] {
                assert_eq!((p.apply(c), p.apply_linear(c)), (c, c));
            }
        }
        // These types always change colors. They have settings that keep a gray image.
        let keeps_gray = [
            Adjustment::BlackAndWhite(BlackAndWhite::default()),
            Adjustment::GradientMap(GradientMap::default()),
            Adjustment::PhotoFilter(PhotoFilter { color: [255; 3], density: 100, ..Default::default() }),
        ];
        for a in keeps_gray {
            for i in 0..=255 {
                assert_eq!(bytes(a.clone(), [i; 3]), [i; 3], "{a:?}");
            }
        }
        // The inverse of the inverse is the image. A second Posterize or Threshold has no effect.
        for c in colors() {
            assert_eq!(bytes(Adjustment::Invert, bytes(Adjustment::Invert, c)), c);
            for a in [Adjustment::Posterize(Posterize { levels: 7 }), Adjustment::Threshold(Threshold { level: 90 })] {
                let once = bytes(a.clone(), c);
                assert_eq!(bytes(a, once), once);
            }
        }
    }

    #[test]
    fn brightness_and_contrast_have_known_values() {
        let bc = |brightness, contrast, use_legacy| Adjustment::BrightnessContrast(BrightnessContrast { brightness, contrast, use_legacy });
        // The control points for a brightness of 100: (104, 181) and (185, 243).
        gives(bc(100, 0, false), [104.0 / 255.0, 185.0 / 255.0, 1.0], [181.0 / 255.0, 243.0 / 255.0, 1.0]);
        // The mirror image for -100.
        gives(bc(-100, 0, false), [151.0 / 255.0, 70.0 / 255.0, 0.0], [74.0 / 255.0, 12.0 / 255.0, 0.0]);
        gives(bc(0, 100, false), [0.25, 0.5, 0.75], [33.75 / 255.0, 0.5, 221.25 / 255.0]);
        gives(bc(0, -50, false), [0.25, 0.5, 0.75], [78.75 / 255.0, 0.5, 176.25 / 255.0]);
        assert_eq!(bytes(bc(20, 0, true), [0, 100, 250]), [20, 120, 255]);
        // Contrast 50 doubles the distance from 127.5.
        assert_eq!(bytes(bc(0, 50, true), [100, 128, 200]), [73, 129, 255]);
        assert_eq!(bytes(bc(0, 100, true), [127, 128, 0]), [0, 255, 0]);
        assert_eq!(bytes(bc(0, -100, true), [0, 90, 255]), [128, 128, 128]);
    }

    #[test]
    fn brightness_and_contrast_never_reverse_the_tones() {
        for (b, c) in (-150..=150).map(|b| (b, 0)).chain((-100..=100).map(|c| (0, c))).chain([(150, 100), (-150, -100), (75, -40)]) {
            let p = prepare(&Adjustment::BrightnessContrast(BrightnessContrast { brightness: b, contrast: c, use_legacy: false }));
            let y: Vec<f32> = (0..=1000).map(|i| p.apply([i as f32 / 1000.0; 3])[0]).collect();
            assert!(y.windows(2).all(|w| w[1] >= w[0] - 1e-6), "brightness {b}, contrast {c}");
            assert!(y[0].abs() < 1e-6 && (y[1000] - 1.0).abs() < 1e-6, "black and white stay: {b} {c}");
        }
    }

    #[test]
    fn levels_have_known_values() {
        let one = LevelsChannel { input_black: 50, gamma: 2.0, input_white: 200, output_black: 10, output_white: 240 };
        let l = |c: [LevelsChannel; 4]| Adjustment::Levels(Levels { channels: c });
        let n = LevelsChannel::default();
        // 125 is the middle of 50 and 200. √0.5 = 0.70711, and 10 + 230 · 0.70711 = 172.63.
        gives(l([one, n, n, n]), [125.0 / 255.0, 0.1, 0.9], [172.634_56 / 255.0, 10.0 / 255.0, 240.0 / 255.0]);
        assert_eq!(bytes(l([one, n, n, n]), [125, 50, 200]), [173, 10, 240]);
        // The red channel first (100 becomes 200) and then the composite (200 becomes 55).
        let red = LevelsChannel { input_white: 127, ..n };
        let inverse = LevelsChannel { output_black: 255, output_white: 0, ..n };
        assert_eq!(bytes(l([inverse, red, n, n]), [100, 100, 0]), [54, 155, 255]);
        for gamma in [0.1, 0.5, 2.2, 9.99] {
            let p = prepare(&l([LevelsChannel { gamma, ..n }, n, n, n]));
            for i in 0..=65_535 {
                let v = i as f32 / 65_535.0;
                let want = (v as f64).powf(1.0 / gamma as f64);
                assert!((p.apply([v; 3])[1] as f64 - want).abs() < 7.6e-6, "gamma {gamma}, {v}: less than half of a 16-bit step");
            }
        }
    }

    #[test]
    fn the_channel_curve_comes_before_the_composite_curve() {
        let flat = |v: f32| Curve { pencil: Some(vec![v; 256]), ..Default::default() };
        let mut composite = flat(0.0);
        composite.pencil.as_mut().unwrap()[10] = 200.0;
        let c = Curves { channels: [composite, flat(10.0), flat(11.0), Curve::default()], ..Default::default() };
        assert_eq!(bytes(Adjustment::Curves(c), [99, 99, 10]), [200, 0, 200]);
    }

    #[test]
    fn exposure_works_in_linear_light() {
        let e = |exposure, offset, gamma| prepare(&Adjustment::Exposure(Exposure { exposure, offset, gamma }));
        close(e(1.0, 0.0, 1.0).apply_linear([0.25, 0.5, 3.0]), [0.5, 1.0, 6.0], 1e-6);
        close(e(0.0, 0.1, 1.0).apply_linear([0.0, 0.2, 0.9]), [0.1, 0.3, 1.0], 1e-6);
        close(e(0.0, -0.1, 2.0).apply_linear([0.05, 0.35, 1.31]), [0.0, 0.5, 1.1], 1e-5);
        // The encoded value 0.5 is 0.214041 in linear light. Two times this light is 0.685 encoded.
        let want = 1.055 * (2.0f64 * ((0.5f64 + 0.055) / 1.055).powf(2.4)).powf(1.0 / 2.4) - 0.055;
        close(e(1.0, 0.0, 1.0).apply([0.5; 3]), [want as f32; 3], 4e-6);
        // One stop up and one stop down give the image again.
        let (up, down) = (e(1.0, 0.0, 1.0), e(-1.0, 0.0, 1.0));
        close(down.apply(up.apply([0.1, 0.5, 0.9])), [0.1, 0.5, 0.9], 1e-5);
    }

    #[test]
    fn vibrance_has_known_values() {
        let v = |vibrance, saturation, skin_protection| Adjustment::Vibrance(Vibrance { vibrance, saturation, skin_protection });
        // The luminosity of the color (0.6, 0.4, 0.4) is 0.46.
        gives(v(0, 100, 50), PALE, [0.74, 0.34, 0.34]);
        gives(v(0, -100, 50), PALE, [0.46; 3]);
        // The distance between the channels is 0.2, so the factor is 1 + 0.8.
        gives(v(100, 0, 0), PALE, [0.712, 0.352, 0.352]);
        gives(v(100, 0, 100), PALE, PALE);
        gives(v(-100, 0, 100), PALE, [0.488, 0.448, 0.448]);
        // The same color as a blue is not a skin tone.
        gives(v(100, 0, 100), [0.4, 0.4, 0.6], [0.422 + (0.4 - 0.422) * 1.8, 0.422 + (0.4 - 0.422) * 1.8, 0.422 + (0.6 - 0.422) * 1.8]);
        // A saturated color changes less than a pale color.
        gives(v(100, 0, 0), RED, RED);
        gives(v(80, 80, 0), [0.3; 3], [0.3; 3]);
    }

    #[test]
    fn hue_and_saturation_have_known_values() {
        let h = |f: &dyn Fn(&mut HueSaturation)| {
            let mut h = HueSaturation::default();
            f(&mut h);
            Adjustment::HueSaturation(h)
        };
        gives(h(&|h| h.hue = 120), RED, [0.0, 1.0, 0.0]);
        gives(h(&|h| h.hue = -120), RED, [0.0, 0.0, 1.0]);
        gives(h(&|h| h.hue = 180), [0.6, 0.5, 0.4], [0.4, 0.5, 0.6]);
        gives(h(&|h| h.saturation = -100), RED, [0.5; 3]);
        gives(h(&|h| h.saturation = 50), PALE, [0.7, 0.3, 0.3]);
        gives(h(&|h| h.saturation = 100), PALE, RED);
        gives(h(&|h| h.lightness = 50), PALE, [0.8, 0.7, 0.7]);
        gives(h(&|h| h.lightness = -50), PALE, [0.3, 0.2, 0.2]);
        // Reds: a complete effect at 0 degrees, half at 30 degrees, none at 60 degrees.
        let reds = h(&|h| h.ranges[0].hue = 60);
        gives(reds.clone(), RED, [1.0, 1.0, 0.0]);
        gives(reds.clone(), [1.0, 0.5, 0.0], [1.0, 1.0, 0.0]);
        gives(reds.clone(), [1.0, 1.0, 0.0], [1.0, 1.0, 0.0]);
        gives(reds.clone(), [0.0, 0.3, 1.0], [0.0, 0.3, 1.0]);
        gives(reds, [0.5; 3], [0.5; 3]);
        gives(h(&|h| h.ranges[0].lightness = 50), RED, [1.0, 0.5, 0.5]);
        gives(h(&|h| h.ranges[0].lightness = 50), [0.25; 3], [0.25; 3]);
        let tint = |hue, saturation, lightness| {
            h(&|h| (h.colorize, h.colorize_hue, h.colorize_saturation, h.colorize_lightness) = (true, hue, saturation, lightness))
        };
        gives(tint(240, 100, 0), [0.5; 3], [0.0, 0.0, 1.0]);
        gives(tint(240, 50, 0), [0.25; 3], [0.125, 0.125, 0.375]);
        gives(tint(360, 100, 100), [0.5; 3], [1.0; 3]);
    }

    #[test]
    fn color_ranges_cover_the_wheel_without_gaps() {
        for hue in 0..360 {
            let sum: f32 = HUE_BOUNDS.iter().map(|b| range_weight(b, hue)).sum();
            assert!((sum - 1.0).abs() < 1e-6, "{hue}: {sum}");
        }
        assert_eq!([range_weight(&[0; 4], 0), range_weight(&[0; 4], 1)], [1.0, 0.0]);
        assert_eq!([range_weight(&[350, 350, 10, 10], 0), range_weight(&[350, 350, 10, 10], 11)], [1.0, 0.0]);
    }

    #[test]
    fn color_balance_has_known_values() {
        let c = |shadows, midtones, highlights, preserve_luminosity| {
            Adjustment::ColorBalance(ColorBalance { shadows, midtones, highlights, preserve_luminosity })
        };
        // 51 is 0.2 of the range. The weights at 0.5 are 0.25 for shadows, 1 and 0.25.
        gives(c([51, 0, 0], [0; 3], [0; 3], false), [0.5; 3], [0.55, 0.5, 0.5]);
        gives(c([0; 3], [51, 0, -51], [0; 3], false), [0.5; 3], [0.7, 0.5, 0.3]);
        gives(c([0; 3], [0; 3], [0, 51, 0], false), [1.0, 0.7, 1.0], [1.0, 0.7 + 0.2 * 0.823 * 0.823, 1.0]);
        gives(c([0; 3], [51, 0, 0], [0; 3], true), [0.5; 3], [0.64, 0.44, 0.44]);
        gives(c([90; 3], [90; 3], [90; 3], true), [0.5; 3], [0.5; 3]);
    }

    #[test]
    fn black_and_white_has_known_values() {
        let b = BlackAndWhite::default();
        for (c, want) in [
            (RED, 0.4),
            ([1.0, 1.0, 0.0], 0.6),
            ([0.0, 1.0, 0.0], 0.4),
            ([0.0, 1.0, 1.0], 0.6),
            ([0.0, 0.0, 1.0], 0.2),
            ([1.0, 0.0, 1.0], 0.8),
            // Orange is one half red and one half yellow.
            ([1.0, 0.5, 0.0], 0.5),
            // 0.2 gray, 0.3 of green and 0.4 of cyan.
            ([0.2, 0.9, 0.6], 0.2 + 0.3 * 0.4 + 0.4 * 0.6),
        ] {
            gives(Adjustment::BlackAndWhite(b.clone()), c, [want; 3]);
        }
        // The luminosity of the tint (225, 211, 179) is 0.830118. For a gray of 0.5, all three
        // channels move down by 0.330118.
        gives(Adjustment::BlackAndWhite(BlackAndWhite { tint: true, ..b }), [0.5; 3], [0.552_235, 0.497_333, 0.371_843]);
    }

    #[test]
    fn photo_filter_and_channel_mixer_have_known_values() {
        let p = |preserve_luminosity| {
            Adjustment::PhotoFilter(PhotoFilter { filter: CUSTOM.into(), color: [255, 0, 0], density: 50, preserve_luminosity })
        };
        gives(p(false), [1.0; 3], [1.0, 0.5, 0.5]);
        gives(p(true), [0.5; 3], [0.675, 0.425, 0.425]);
        gives(p(true), [1.0; 3], [1.0; 3]);
        let m = ChannelMixer { red: [0, 100, 0, 10], green: [50, 0, 50, 0], blue: [-100, 0, 100, 0], ..Default::default() };
        gives(Adjustment::ChannelMixer(m), [0.2, 0.6, 0.8], [0.7, 0.5, 0.6]);
        let m = ChannelMixer { red: [200, 0, 0, 0], ..Default::default() };
        gives(Adjustment::ChannelMixer(m.clone()), [0.8, 0.1, 0.0], [1.6, 0.1, 0.0]);
        assert_eq!(bytes(Adjustment::ChannelMixer(m), [200, 1, 2]), [255, 1, 2]);
        gives(Adjustment::ChannelMixer(ChannelMixer { monochrome: true, ..Default::default() }), [1.0, 0.0, 0.5], [0.5; 3]);
    }

    #[test]
    fn invert_posterize_and_threshold_have_known_values() {
        for i in 0..=255u8 {
            assert_eq!(bytes(Adjustment::Invert, [i, 0, 255]), [255 - i, 255, 0]);
            assert_eq!(bytes(Adjustment::Posterize(Posterize { levels: 4 }), [i; 3]), [i / 64 * 85; 3]);
            assert_eq!(bytes(Adjustment::Posterize(Posterize { levels: 2 }), [i; 3]), [i / 128 * 255; 3]);
            for level in [1, 128, 255] {
                let want = if i as i32 >= level { 255 } else { 0 };
                assert_eq!(bytes(Adjustment::Threshold(Threshold { level }), [i; 3]), [want; 3]);
            }
        }
        // The first and the last tone are black and white for each number of levels.
        for levels in 2..=255 {
            let a = Adjustment::Posterize(Posterize { levels });
            assert_eq!(bytes(a.clone(), [0, 255, 0]), [0, 255, 0], "{levels}");
            let mut tones: Vec<u8> = (0..=255).map(|i| bytes(a.clone(), [i; 3])[0]).collect();
            tones.dedup();
            assert_eq!(tones.len(), levels as usize);
        }
        // Red has the luminosity 76.5.
        assert_eq!(bytes(Adjustment::Threshold(Threshold { level: 76 }), [255, 0, 0]), [255; 3]);
        assert_eq!(bytes(Adjustment::Threshold(Threshold { level: 78 }), [255, 0, 0]), [0; 3]);
    }

    #[test]
    fn gradient_map_has_known_values() {
        let map = |g: Gradient, reverse| Adjustment::GradientMap(GradientMap { gradient: g, reverse, ..Default::default() });
        gives(map(Gradient::default(), false), RED, [0.3; 3]);
        gives(map(Gradient::default(), true), RED, [0.7; 3]);
        let mut g = Gradient::two([255, 0, 0], [0, 0, 255]);
        gives(map(g.clone(), false), [0.25; 3], [0.75, 0.0, 0.25]);
        g.opacities = vec![OpacityStop { opacity: 0.5, ..Default::default() }];
        gives(map(g, false), [0.25; 3], [0.5, 0.125, 0.25]);
    }

    #[test]
    fn selective_color_has_known_values() {
        let s = |range: usize, inks, method| {
            let mut s = SelectiveColor { method, ..Default::default() };
            s.ranges[range] = inks;
            Adjustment::SelectiveColor(s)
        };
        use InkMethod::{Absolute, Relative};
        // Pure red contains no cyan ink, so a relative change has no effect.
        gives(s(0, [50, 0, 0, 0], Relative), RED, RED);
        gives(s(0, [50, 0, 0, 0], Absolute), RED, [0.5, 0.0, 0.0]);
        // The weight of the reds is 0.8 - 0.2 = 0.6. The cyan ink is 0.2: 0.5 · 0.2 · 0.6 = 0.06.
        let c = [0.8, 0.2, 0.2];
        gives(s(0, [50, 0, 0, 0], Relative), c, [0.74, 0.2, 0.2]);
        gives(s(0, [0, 0, 0, 50], Relative), c, [0.74, 0.08, 0.08]);
        gives(s(3, [50, 0, 0, 0], Relative), c, c);
        // Whites: the weight of 0.75 is 0.5. Neutrals: the weight of 0.5 is 1. Blacks: 0.25 has 0.5.
        gives(s(6, [0, 0, 0, -100], Relative), [0.75; 3], [0.875; 3]);
        gives(s(7, [20, 0, 0, 0], Absolute), [0.5; 3], [0.3, 0.5, 0.5]);
        gives(s(8, [0, 40, 0, 0], Absolute), [0.25; 3], [0.25, 0.125, 0.25]);
        // Yellows: the weight of (0.9, 0.7, 0.1) is 0.7 - 0.1 = 0.6. The yellow ink is 0.9.
        gives(s(1, [0, 0, 100, 0], Relative), [0.9, 0.7, 0.1], [0.9, 0.7, 0.1 - 0.1 * 0.6]);
    }

    #[test]
    fn color_lookup_uses_the_table_of_the_file() {
        let swap = Lut::from_fn("swap", 3, |[r, g, b]| [b, r, g * 0.5]);
        let l = ColorLookup { table: Some(Arc::new(swap)), ..Default::default() };
        gives(Adjustment::ColorLookup(l.clone()), [0.2, 0.6, 1.0], [1.0, 0.2, 0.3]);
        // A table for high dynamic range covers the inputs up to its limit.
        let mut wide = Lut::from_fn("wide", 2, |c| c);
        wide.cube.as_mut().unwrap().max = [4.0; 3];
        let l = ColorLookup { table: Some(Arc::new(wide)), ..Default::default() };
        gives(Adjustment::ColorLookup(l), [2.0, 4.0, 8.0], [0.5, 1.0, 2.0]);
        let broken = ColorLookup { table: Some(Arc::new(Lut::default())), ..Default::default() };
        assert!(prepare(&Adjustment::ColorLookup(broken)).is_identity());
    }

    #[test]
    fn bytes_and_floats_agree_for_every_type() {
        for a in samples() {
            let p = prepare(&a);
            // With noise, a byte can be the neighbor of the nearest byte.
            let limit = if p.dither() { 1.0 / 255.0 } else { 0.5 / 255.0 };
            for (i, c) in colors().into_iter().enumerate() {
                let f = p.apply(unit3(c)).map(|v| v.clamp(0.0, 1.0));
                let mut row = [c[0], c[1], c[2], 0];
                p.apply_row_u8(&mut row, i as u32, 7);
                for k in 0..3 {
                    assert!((row[k] as f32 / 255.0 - f[k]).abs() <= limit + 1e-6, "{a:?} {c:?}: {row:?} {f:?}");
                }
            }
        }
    }

    #[test]
    fn rows_have_the_result_of_single_pixels() {
        for a in samples() {
            let p = prepare(&a);
            let input: Vec<f32> = colors().iter().flat_map(|c| [c[0] as f32 / 200.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 0.4]).collect();
            for linear in [false, true] {
                let mut row = input.clone();
                if linear {
                    p.apply_row_linear(&mut row)
                } else {
                    p.apply_row(&mut row)
                }
                for (x, y) in input.chunks_exact(4).zip(row.chunks_exact(4)) {
                    let c = [x[0], x[1], x[2]];
                    let want = if linear { p.apply_linear(c) } else { p.apply(c) };
                    assert_eq!(y, [want[0], want[1], want[2], 0.4], "{a:?}");
                }
            }
        }
    }

    #[test]
    fn sixteen_bit_values_keep_their_precision() {
        for a in samples() {
            // These types have few output tones by definition, or they mix the channels to one.
            if matches!(a.key(), "posterize" | "threshold") {
                continue;
            }
            let p = prepare(&a);
            let out: Vec<f32> = (0..=65_535).map(|i| p.apply([i as f32 / 65_535.0; 3])[1]).collect();
            // An 8-bit step inside a formula would give a jump of 1/255 after 256 equal values.
            let jump = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
            // The gamma of Levels and of Exposure has an infinite slope at the black point. The
            // exact first step is 0.0008 for Levels and up to 0.0007 for Exposure, so these types
            // have a different limit.
            let limit = if matches!(a.key(), "levels" | "exposure") { 1.0 / 255.0 / 4.0 } else { 1.0 / 255.0 / 10.0 };
            assert!(jump < limit, "{a:?}: {jump}");
            let mut tones: Vec<u32> = out.iter().map(|v| v.to_bits()).collect();
            tones.sort_unstable();
            tones.dedup();
            assert!(tones.len() > 20_000, "{a:?}: {}", tones.len());
        }
    }

    #[test]
    fn bright_and_bad_values_are_safe() {
        for a in samples() {
            let p = prepare(&a);
            for c in [[f32::NAN; 3], [f32::INFINITY, 0.5, 0.0], [f32::NEG_INFINITY, -1.0, f32::MAX], [1e30, 2.0, 0.1]] {
                assert!(p.apply(c).iter().all(|v| v.is_finite()), "{a:?} {c:?} {:?}", p.apply(c));
                assert!(p.apply_linear(c).iter().all(|v| v.is_finite()), "{a:?} {c:?} {:?}", p.apply_linear(c));
            }
            // The result has no jump at white.
            let (w, above) = (p.apply([1.0; 3]), p.apply([1.0001; 3]));
            close(w, above, 2e-3);
        }
        // Tones above white stay above white, and a color keeps its hue.
        let p = prepare(&Adjustment::BrightnessContrast(BrightnessContrast { brightness: 50, ..Default::default() }));
        assert_eq!(p.apply([4.0; 3]), [4.0; 3]);
        assert_eq!(prepare(&Adjustment::Invert).apply([4.0; 3]), [0.0; 3]);
        let gray = prepare(&Adjustment::Vibrance(Vibrance { saturation: -100, ..Default::default() }));
        close(gray.apply([2.0, 0.0, 0.0]), [0.6; 3], 1e-5);
    }

    #[test]
    fn models_with_bad_values_do_not_panic() {
        let bad = [
            Adjustment::Levels(Levels {
                channels: [LevelsChannel { input_black: 255, gamma: f32::NAN, input_white: 0, output_black: -9, output_white: 999 }; 4],
            }),
            Adjustment::Exposure(Exposure { exposure: f32::INFINITY, offset: f32::NAN, gamma: 0.0 }),
            Adjustment::Posterize(Posterize { levels: 0 }),
            Adjustment::Threshold(Threshold { level: i32::MIN }),
            Adjustment::BrightnessContrast(BrightnessContrast { brightness: i32::MIN, contrast: i32::MAX, use_legacy: false }),
            Adjustment::BrightnessContrast(BrightnessContrast { brightness: i32::MIN, contrast: i32::MAX, use_legacy: true }),
            Adjustment::HueSaturation(HueSaturation { hue: 100_000, saturation: 900, ..Default::default() }),
            Adjustment::GradientMap(GradientMap { gradient: Gradient { colors: vec![], ..Default::default() }, ..Default::default() }),
            Adjustment::ColorLookup(ColorLookup { look: "no such look".into(), ..Default::default() }),
            Adjustment::Curves(Curves { channels: std::array::from_fn(|_| Curve { points: vec![], pencil: None }), ..Default::default() }),
        ];
        for a in bad {
            let p = prepare(&a);
            for c in [[0.0; 3], [0.2, 0.5, 0.9], [1.0; 3]] {
                p.apply(c);
                p.apply_linear(c);
            }
            assert!(a.clone().validate().is_err() || a.key() == "x", "{a:?}");
        }
    }

    #[test]
    fn the_models_survive_a_round_trip_through_json() {
        for a in samples() {
            let text = a.to_json().to_string();
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!((v["version"].as_u64(), v["type"].as_str()), (Some(1), Some(a.key())));
            assert_eq!(Adjustment::from_json(&v).unwrap(), a);
        }
        let table = Arc::new(Lut::from_fn("t", 4, |c| c.map(|v| v * 0.77)));
        let a = Adjustment::ColorLookup(ColorLookup { table: Some(table), file: "é.cube".into(), ..Default::default() });
        assert_eq!(Adjustment::from_json(&a.to_json()).unwrap(), a);
        for bad in [
            "{}",
            "[]",
            "null",
            r#"{"type":"unknown"}"#,
            r#"{"type":"levels","channels":[]}"#,
            r#"{"type":"levels","version":"x"}"#,
            r#"{"type":"posterize","levels":1}"#,
        ] {
            assert!(Adjustment::from_json(&serde_json::from_str(bad).unwrap()).is_err(), "{bad}");
        }
    }
}
