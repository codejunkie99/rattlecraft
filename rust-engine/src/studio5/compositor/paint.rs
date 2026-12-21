//! Color sources for fill layers, overlays, strokes and glows: solid, gradient, pattern.

use std::sync::{Arc, LazyLock};

use super::buffer::{LINEAR_OF_U8, Rect, load_u8, srgb_to_linear};
use super::hash::Hasher;
use super::math::{mn, mx};
use super::style::{Contour, GradientFill, GradientStop, GradientStyle};
use crate::rt_core::color::{Rgba8, coord_hash_u8, lerp_u8};
use crate::rt_core::doc::FillSpec;
use crate::rt_core::geom::{cos_deg_fp, isqrt_u64, sin_deg_fp};
use crate::rt_core::raster::Surface;
use crate::studio5::retouch::LiveGradient;

/// Linear light for 4097 steps of encoded values. Linear interpolation between the steps
/// has an error below 1e-6.
static LINEAR_STEPS: LazyLock<Vec<f32>> = LazyLock::new(|| (0..=4097).map(|i| srgb_to_linear(i as f32 / 4096.0)).collect());

#[inline]
pub fn decode(v: f32) -> f32 {
    let x = mn(mx(v, 0.0), 1.0) * 4096.0;
    let i = x as usize;
    let t = &*LINEAR_STEPS;
    t[i] + (t[i + 1] - t[i]) * (x - i as f32)
}

/// A color in the working space of the document.
pub fn working(c: [u8; 3], linear: bool) -> [f32; 3] {
    c.map(|v| if linear { LINEAR_OF_U8[v as usize] } else { v as f32 / 255.0 })
}

/// A number from 0 to 1 that depends only on the position and the seed.
#[inline]
pub fn noise(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1).wrapping_add((y as u32).wrapping_mul(0x85EB_CA77)).wrapping_add(seed.wrapping_mul(0xC2B2_AE3D));
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// A contour as a table. `None` in the callers means the linear contour.
#[derive(Clone, Debug)]
pub struct Curve(Vec<f32>);

const CURVE_STEPS: usize = 1024;

impl Curve {
    pub fn new(c: &Contour) -> Option<Curve> {
        let mut points: Vec<(f32, f32)> =
            c.0.iter().filter(|p| p.0.is_finite() && p.1.is_finite()).map(|p| (p.0.clamp(0.0, 1.0), p.1.clamp(0.0, 1.0))).collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        if points.is_empty() || points.iter().all(|p| (p.0 - p.1).abs() < 1e-6) && points[0].0 == 0.0 && points[points.len() - 1].0 == 1.0 {
            return None;
        }
        let at = |x: f32| {
            let i = points.partition_point(|p| p.0 <= x);
            match (i.checked_sub(1).map(|j| points[j]), points.get(i)) {
                (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0),
                (Some(a), None) => a.1,
                (None, Some(b)) => b.1,
                (None, None) => x,
            }
        };
        Some(Curve((0..=CURVE_STEPS + 1).map(|i| at((i as f32 / CURVE_STEPS as f32).min(1.0))).collect()))
    }

    #[inline]
    pub fn eval(&self, v: f32) -> f32 {
        let x = mn(mx(v, 0.0), 1.0) * CURVE_STEPS as f32;
        let i = x as usize;
        self.0[i] + (self.0[i + 1] - self.0[i]) * (x - i as f32)
    }
}

/// Applies an optional contour.
#[inline(always)]
pub fn shaped(c: &Option<Curve>, v: f32) -> f32 {
    match c {
        Some(c) => c.eval(v),
        None => v,
    }
}

/// The colors of a gradient.
#[derive(Clone, Debug)]
pub struct Ramp {
    stops: Vec<(f32, [f32; 3], f32)>,
    /// For each stop: the change of the three colors and of the opacity in one interval. Empty: straight lines.
    slopes: Vec<[f32; 4]>,
    smoothness: f32,
}

impl Ramp {
    /// The interpolation uses the numbers of the document, as in Photoshop: encoded colors with 8 and 16 bits,
    /// linear light with 32 bits.
    pub fn new(stops: &[GradientStop], smoothness: f32, linear: bool) -> Self {
        let mut s: Vec<(f32, [f32; 3], f32)> = stops
            .iter()
            .map(|s| {
                let pos = if s.pos.is_finite() { s.pos.clamp(0.0, 1.0) } else { 0.0 };
                let op = if s.opacity.is_finite() { s.opacity.clamp(0.0, 1.0) } else { 1.0 };
                (pos, working(s.color, linear), op)
            })
            .collect();
        s.sort_by(|a, b| a.0.total_cmp(&b.0));
        let smoothness = if smoothness.is_finite() { smoothness.clamp(0.0, 1.0) } else { 0.0 };
        let mut slopes = Vec::new();
        if smoothness > 0.0 {
            let value = |i: usize| [s[i].1[0], s[i].1[1], s[i].1[2], s[i].2];
            // Two stops at one position make a hard edge, so the curve ends there.
            let near = |i: usize, j: usize| if s[i].0 == s[j].0 { value(i) } else { value(j) };
            slopes.extend((0..s.len()).map(|i| {
                let (a, b) = (near(i, i.saturating_sub(1)), near(i, (i + 1).min(s.len() - 1)));
                std::array::from_fn(|k| (b[k] - a[k]) * 0.5)
            }));
        }
        Self { stops: s, slopes, smoothness }
    }

    /// The color and the opacity at `t`.
    #[inline]
    pub fn eval(&self, t: f32) -> ([f32; 3], f32) {
        let n = self.stops.len();
        if n == 0 {
            return ([0.0; 3], 0.0);
        }
        let mut i = 0;
        while i < n && self.stops[i].0 <= t {
            i += 1;
        }
        if i == 0 {
            return (self.stops[0].1, self.stops[0].2);
        }
        if i == n {
            return (self.stops[n - 1].1, self.stops[n - 1].2);
        }
        let (a, b) = (&self.stops[i - 1], &self.stops[i]);
        let k = (t - a.0) / (b.0 - a.0);
        let f = |x: f32, y: f32| x + (y - x) * k;
        let (mut c, mut o) = ([f(a.1[0], b.1[0]), f(a.1[1], b.1[1]), f(a.1[2], b.1[2])], f(a.2, b.2));
        if let (Some(p), Some(q)) = (self.slopes.get(i - 1), self.slopes.get(i)) {
            // A cubic Hermite curve minus the straight line. The limits keep the colors between the two stops.
            let bend = |x: f32, y: f32, line: f32, p: f32, q: f32| {
                let d = y - x;
                let v = line + self.smoothness * k * (1.0 - k) * ((p - d) * (1.0 - k) - (q - d) * k);
                mn(mx(v, mn(x, y)), mx(x, y))
            };
            c = [0, 1, 2].map(|j| bend(a.1[j], b.1[j], c[j], p[j], q[j]));
            o = bend(a.2, b.2, o, p[3], q[3]);
        }
        (c, o)
    }

    fn is_opaque(&self) -> bool {
        !self.stops.is_empty() && self.stops.iter().all(|s| s.2 >= 1.0)
    }
}

/// A gradient with its position in the document.
#[derive(Clone, Debug)]
pub struct GradientPaint {
    ramp: Ramp,
    style: GradientStyle,
    center: (f32, f32),
    dir: (f32, f32),
    inv_half: f32,
    turn: f32,
    reverse: bool,
    dither: bool,
}

impl GradientPaint {
    /// `area` is the box that the gradient covers: the layer or the document.
    ///
    /// At a scale of 1, a linear gradient starts and ends on the two lines that touch the
    /// corners of the box. The angle is the direction from the first color to the last one.
    pub fn new(g: &GradientFill, area: Rect, linear: bool) -> Self {
        let finite = |v: f32, d: f32| if v.is_finite() { v } else { d };
        let angle = finite(g.angle_deg, 90.0).rem_euclid(360.0);
        let (sin, cos) = angle.to_radians().sin_cos();
        // The sine and cosine of a multiple of 90 degrees are not exact, which makes the
        // columns of a vertical gradient different.
        let snap = |v: f32| if v.abs() < 1e-6 { 0.0 } else { v };
        let (sin, cos) = (snap(sin), snap(cos));
        let (w, h) = (area.w().max(1) as f32, area.h().max(1) as f32);
        let half = (w * cos.abs() + h * sin.abs()) * 0.5 * finite(g.scale, 1.0).clamp(0.01, 100.0);
        Self {
            ramp: Ramp::new(&g.stops, g.smoothness, linear),
            style: g.style,
            center: ((area.x0 as f32 + area.x1 as f32) * 0.5, (area.y0 as f32 + area.y1 as f32) * 0.5),
            dir: (cos, -sin),
            inv_half: 1.0 / half.max(0.25),
            turn: angle / 360.0,
            reverse: g.reverse,
            dither: g.dither && !linear,
        }
    }

    fn fill_row(&self, y: i32, x0: i32, r: &mut [f32], g: &mut [f32], b: &mut [f32], a: &mut [f32]) {
        let py = y as f32 + 0.5 - self.center.1;
        for i in 0..a.len() {
            let x = x0 + i as i32;
            let px = x as f32 + 0.5 - self.center.0;
            let along = px * self.dir.0 + py * self.dir.1;
            let t = match self.style {
                GradientStyle::Linear => 0.5 + 0.5 * along * self.inv_half,
                GradientStyle::Reflected => along.abs() * self.inv_half,
                GradientStyle::Radial => (px * px + py * py).sqrt() * self.inv_half,
                GradientStyle::Diamond => {
                    let across = px * self.dir.1 - py * self.dir.0;
                    (along.abs() + across.abs()) * self.inv_half
                }
                GradientStyle::Angle => {
                    let turn = (-py).atan2(px) / std::f32::consts::TAU - self.turn;
                    turn - turn.floor()
                }
            };
            let t = mn(mx(t, 0.0), 1.0);
            let (c, o) = self.ramp.eval(if self.reverse { 1.0 - t } else { t });
            // The dither moves each color by less than one 8-bit step, in both directions.
            let d = if self.dither { (noise(x, y, 0x0D17) - 0.5) * (1.0 / 255.0) } else { 0.0 };
            r[i] = mn(mx(c[0] + d, 0.0), 1.0);
            g[i] = mn(mx(c[1] + d, 0.0), 1.0);
            b[i] = mn(mx(c[2] + d, 0.0), 1.0);
            a[i] = o;
        }
    }
}

/// A repeated image with its position in the document.
#[derive(Clone)]
pub struct PatternPaint {
    tile: Arc<Surface>,
    origin: (i32, i32),
    /// Document pixels for each pattern pixel. 1 also covers the patterns that the scene
    /// builder made smaller before.
    scale: f32,
    linear: bool,
}

impl PatternPaint {
    pub fn new(tile: Arc<Surface>, origin: (i32, i32), scale: f32, linear: bool) -> Self {
        Self { tile, origin, scale, linear }
    }

    #[inline]
    fn texel(&self, x: i32, y: i32) -> [u8; 4] {
        let (w, h) = (self.tile.w as i32, self.tile.h as i32);
        let i = (y.rem_euclid(h) as usize * w as usize + x.rem_euclid(w) as usize) * 4;
        match self.tile.data.get(i..i + 4) {
            Some(p) => [p[0], p[1], p[2], p[3]],
            None => [0; 4],
        }
    }

    fn fill_row(&self, y: i32, x0: i32, r: &mut [f32], g: &mut [f32], b: &mut [f32], a: &mut [f32]) {
        let n = a.len();
        if self.scale == 1.0 {
            let (w, h) = (self.tile.w as usize, self.tile.h as i32);
            let row = (y - self.origin.1).rem_euclid(h) as usize * w * 4;
            let Some(px) = self.tile.data.get(row..row + w * 4) else {
                a.fill(0.0);
                return;
            };
            let px = px.as_chunks::<4>().0;
            let mut from = (x0 - self.origin.0).rem_euclid(w as i32) as usize;
            let mut i = 0;
            while i < n {
                let m = (n - i).min(w - from);
                load_u8(&px[from..from + m], &mut r[i..], &mut g[i..], &mut b[i..], &mut a[i..]);
                i += m;
                from = 0;
            }
        } else {
            // Bilinear interpolation of premultiplied colors with a wrap at the edges.
            let k = 1.0 / self.scale;
            let v = ((y - self.origin.1) as f32 + 0.5) * k - 0.5;
            let v0 = v.floor();
            for i in 0..n {
                let u = ((x0 - self.origin.0 + i as i32) as f32 + 0.5) * k - 0.5;
                let u0 = u.floor();
                let (fx, fy) = (u - u0, v - v0);
                let mut s = [0.0f32; 4];
                for (dx, dy, w) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
                    let p = self.texel(u0 as i32 + dx, v0 as i32 + dy);
                    let al = p[3] as f32 * w / 255.0;
                    s[0] += p[0] as f32 / 255.0 * al;
                    s[1] += p[1] as f32 / 255.0 * al;
                    s[2] += p[2] as f32 / 255.0 * al;
                    s[3] += al;
                }
                let d = 1.0 / mx(s[3], 1e-20);
                (r[i], g[i], b[i], a[i]) = (mn(s[0] * d, 1.0), mn(s[1] * d, 1.0), mn(s[2] * d, 1.0), mn(s[3], 1.0));
            }
        }
        if self.linear {
            for v in r[..n].iter_mut().chain(&mut g[..n]).chain(&mut b[..n]) {
                *v = decode(*v);
            }
        }
    }

    /// Adds the pixels and the position to a cache key.
    pub fn feed(&self, h: &mut Hasher) {
        h.word(self.tile.w as u64);
        h.bytes(&self.tile.data);
        h.word(self.origin.0 as u64);
        h.word(self.origin.1 as u64);
        h.float(self.scale);
    }

    /// The brightness of the pattern from 0 to 1, for the bevel texture.
    pub fn brightness(&self, x: i32, y: i32) -> f32 {
        let (mut r, mut g, mut b, mut a) = ([0.0], [0.0], [0.0], [0.0]);
        self.fill_row(y, x, &mut r, &mut g, &mut b, &mut a);
        super::math::lum([r[0], g[0], b[0]]) * a[0]
    }
}

/// Makes a smaller pattern with the average of the covered pixels. The size is a whole
/// number of pixels, so the edges of the pattern still fit together.
pub fn shrink(tile: &Surface, scale: f32) -> Surface {
    let nw = ((tile.w as f32 * scale).round() as u32).clamp(1, tile.w);
    let nh = ((tile.h as f32 * scale).round() as u32).clamp(1, tile.h);
    let mut out = Surface::blank(nw, nh);
    let (sx, sy) = (tile.w as f64 / nw as f64, tile.h as f64 / nh as f64);
    let part = |i: u32, a: f64, b: f64| ((i + 1) as f64).min(b) - (i as f64).max(a);
    for y in 0..nh {
        let (y0, y1) = (y as f64 * sy, (y + 1) as f64 * sy);
        for x in 0..nw {
            let (x0, x1) = (x as f64 * sx, (x + 1) as f64 * sx);
            let mut s = [0.0f64; 4];
            for ty in y0 as u32..(y1.ceil() as u32).min(tile.h) {
                let wy = part(ty, y0, y1).max(0.0);
                for tx in x0 as u32..(x1.ceil() as u32).min(tile.w) {
                    let w = part(tx, x0, x1).max(0.0) * wy;
                    let p = tile.get_pixel(tx, ty);
                    let a = p.a as f64 * w;
                    s[0] += p.r as f64 * a;
                    s[1] += p.g as f64 * a;
                    s[2] += p.b as f64 * a;
                    s[3] += a;
                }
            }
            if s[3] > 0.0 {
                let c = |v: f64| (v / s[3] + 0.5) as u8;
                out.set_pixel(x, y, Rgba8::new(c(s[0]), c(s[1]), c(s[2]), (s[3] / (sx * sy) + 0.5) as u8));
            }
        }
    }
    out
}

/// The color source of a fill layer, an overlay or a stroke.
#[derive(Clone)]
pub enum Paint {
    Solid([f32; 3], f32),
    Gradient(GradientPaint),
    Pattern(PatternPaint),
    /// A fill layer of the base format, with the formula of the base format.
    Base {
        fill: FillSpec,
        w: i32,
        h: i32,
        linear: bool,
    },
    /// A gradient layer of the retouch area. The flag selects linear light.
    Live(Box<LiveGradient>, bool),
    /// A pattern without pixels: the pattern is not in the library.
    Nothing,
}

impl Paint {
    /// True if each pixel is opaque.
    pub fn is_opaque(&self) -> bool {
        match self {
            Paint::Solid(_, a) => *a >= 1.0,
            Paint::Gradient(g) => g.ramp.is_opaque(),
            _ => false,
        }
    }

    /// Writes straight colors and alpha for the pixels from `x0` in row `y`.
    pub fn fill_row(&self, y: i32, x0: i32, r: &mut [f32], g: &mut [f32], b: &mut [f32], a: &mut [f32]) {
        match self {
            Paint::Solid(c, al) => {
                r.fill(c[0]);
                g.fill(c[1]);
                b.fill(c[2]);
                a.fill(*al);
            }
            Paint::Gradient(p) => p.fill_row(y, x0, r, g, b, a),
            Paint::Pattern(p) => p.fill_row(y, x0, r, g, b, a),
            Paint::Base { fill, w, h, linear } => {
                for i in 0..a.len() {
                    let p = base_fill_pixel(*fill, x0 + i as i32, y, *w, *h);
                    let c = working([p.r, p.g, p.b], *linear);
                    (r[i], g[i], b[i], a[i]) = (c[0], c[1], c[2], p.a as f32 / 255.0);
                }
            }
            Paint::Live(live, linear) => {
                for i in 0..a.len() {
                    let c = live.gradient.color(live.from, live.to, x0 + i as i32, y).map(|v| mn(mx(v, 0.0), 1.0));
                    let rgb = [c[0], c[1], c[2]];
                    let rgb = if *linear { rgb.map(decode) } else { rgb };
                    (r[i], g[i], b[i], a[i]) = (rgb[0], rgb[1], rgb[2], c[3]);
                }
            }
            Paint::Nothing => a.fill(0.0),
        }
    }
}

/// One pixel of a fill layer of the base format. The whole-number formula is the one of the
/// first version, so old files keep their exact colors.
pub fn base_fill_pixel(fill: FillSpec, x: i32, y: i32, w: i32, h: i32) -> Rgba8 {
    let (x, y, w, h) = (x as i64, y as i64, w as i64, h as i64);
    let mix = |a: Rgba8, b: Rgba8, t: u8| Rgba8::new(lerp_u8(a.r, b.r, t), lerp_u8(a.g, b.g, t), lerp_u8(a.b, b.b, t), lerp_u8(a.a, b.a, t));
    match fill {
        FillSpec::Solid { color } => color,
        FillSpec::LinearGradient { start, end, angle_deg } => {
            let (ca, sa) = (cos_deg_fp(angle_deg) as i64, sin_deg_fp(angle_deg) as i64);
            let proj = ((x - w / 2) * ca + (y - h / 2) * sa) / 10000;
            let span = (w + h) / 2 + 1;
            mix(start, end, (((proj + span / 2) * 255) / span).clamp(0, 255) as u8)
        }
        FillSpec::RadialGradient { inner, outer } => {
            let (dx, dy) = (x - w / 2, y - h / 2);
            let d = isqrt_u64((dx * dx + dy * dy) as u64) as i64;
            let max = (isqrt_u64(((w / 2) * (w / 2) + (h / 2) * (h / 2) + 1) as u64) as i64).max(1);
            mix(inner, outer, ((d * 255) / max).clamp(0, 255) as u8)
        }
    }
}

/// The threshold of the Dissolve mode from 0 to 255. The pattern is fixed to the document.
#[inline]
pub fn dissolve_threshold(x: i32, y: i32) -> u32 {
    coord_hash_u8(x as u32, y as u32, 7919) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two(a: [u8; 3], b: [u8; 3]) -> Vec<GradientStop> {
        vec![GradientStop { pos: 0.0, color: a, opacity: 1.0 }, GradientStop { pos: 1.0, color: b, opacity: 1.0 }]
    }

    fn gradient(style: GradientStyle, angle: f32) -> GradientFill {
        GradientFill {
            stops: two([0, 0, 0], [255, 255, 255]),
            style,
            angle_deg: angle,
            scale: 1.0,
            reverse: false,
            align_with_layer: false,
            dither: false,
            smoothness: 0.0,
        }
    }

    fn at(p: &GradientPaint, x: i32, y: i32) -> f32 {
        let (mut r, mut g, mut b, mut a) = ([0.0], [0.0], [0.0], [0.0]);
        p.fill_row(y, x, &mut r, &mut g, &mut b, &mut a);
        r[0]
    }

    #[test]
    fn gradients_follow_their_geometry() {
        let area = Rect::new(0, 0, 100, 50);
        // 0 degrees: left to right. 90 degrees: bottom to top.
        let p = GradientPaint::new(&gradient(GradientStyle::Linear, 0.0), area, false);
        assert!((at(&p, 0, 10) - 0.005).abs() < 1e-5);
        assert!((at(&p, 99, 40) - 0.995).abs() < 1e-5);
        let p = GradientPaint::new(&gradient(GradientStyle::Linear, 90.0), area, false);
        assert!((at(&p, 30, 49) - 0.01).abs() < 1e-5);
        assert!((at(&p, 70, 0) - 0.99).abs() < 1e-5);
        assert_eq!(at(&p, 0, 20), at(&p, 99, 20));
        // The half length for 0 degrees is 50 pixels.
        let p = GradientPaint::new(&gradient(GradientStyle::Radial, 0.0), area, false);
        assert!((at(&p, 80, 25) - (30.5f32.hypot(0.5)) / 50.0).abs() < 1e-5);
        let p = GradientPaint::new(&gradient(GradientStyle::Reflected, 0.0), area, false);
        assert!((at(&p, 25, 3) - 0.49).abs() < 1e-5);
        assert!((at(&p, 74, 3) - 0.49).abs() < 1e-5);
        let p = GradientPaint::new(&gradient(GradientStyle::Diamond, 0.0), area, false);
        assert!((at(&p, 60, 30) - (10.5 + 5.5) / 50.0).abs() < 1e-5);
        // The angle style turns counterclockwise from the angle.
        let p = GradientPaint::new(&gradient(GradientStyle::Angle, 0.0), Rect::new(0, 0, 101, 101), false);
        assert!((at(&p, 50, 0) - 0.25).abs() < 1e-5);
        assert!((at(&p, 0, 50) - 0.5).abs() < 1e-5);
        assert!((at(&p, 50, 100) - 0.75).abs() < 1e-5);
    }

    #[test]
    fn stops_interpolate_color_and_opacity_and_can_have_a_hard_edge() {
        let s = |pos, v: u8, opacity| GradientStop { pos, color: [v; 3], opacity };
        let r = Ramp::new(&[s(0.2, 0, 1.0), s(0.5, 100, 0.0), s(0.5, 200, 1.0), s(0.9, 255, 1.0)], 0.0, false);
        assert_eq!(r.eval(0.1), ([0.0; 3], 1.0));
        let (c, o) = r.eval(0.35);
        assert!((c[0] - 50.0 / 255.0).abs() < 1e-5 && (o - 0.5).abs() < 1e-5);
        assert_eq!(r.eval(0.5).0[0], 200.0 / 255.0);
        assert_eq!(r.eval(1.0).0[0], 1.0);
        assert_eq!(Ramp::new(&[], 0.0, false).eval(0.5).1, 0.0);
    }

    #[test]
    fn a_smooth_gradient_has_the_curve_of_photoshop() {
        let r = Ramp::new(&two([0; 3], [255; 3]), 1.0, false);
        // The values come from the merged image of a file that Photoshop wrote: a gradient over 94 pixels.
        for (row, v) in [(5, 0.03069), (12, 0.08619), (26, 0.23189), (47, 0.5), (68, 0.76811), (89, 0.96931)] {
            assert!((r.eval(row as f32 / 94.0).0[0] - v).abs() < 2e-4, "{row}: {:?}", r.eval(row as f32 / 94.0));
        }
        let half = Ramp::new(&two([0; 3], [255; 3]), 0.5, false).eval(0.25).0[0];
        assert!((half - (0.25 + r.eval(0.25).0[0]) / 2.0).abs() < 1e-6);
        // A hard edge and a constant part stay.
        let s = |pos, v: u8| GradientStop { pos, color: [v; 3], opacity: 1.0 };
        let r = Ramp::new(&[s(0.0, 100), s(0.5, 100), s(0.5, 200), s(1.0, 200)], 1.0, false);
        assert_eq!((r.eval(0.3).0[0], r.eval(0.7).0[0]), (100.0 / 255.0, 200.0 / 255.0));
    }

    #[test]
    fn a_gradient_in_a_document_with_32_bits_uses_linear_light() {
        let (c, _) = Ramp::new(&two([0; 3], [255; 3]), 0.0, true).eval(0.5);
        assert!((c[0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn patterns_repeat_and_scale() {
        let mut t = Surface::blank(3, 2);
        for y in 0..2 {
            for x in 0..3 {
                t.set_pixel(x, y, Rgba8::new((x * 60 + y * 20) as u8, 0, 0, 255));
            }
        }
        let t = Arc::new(t);
        let p = PatternPaint::new(t.clone(), (1, 0), 1.0, false);
        let (mut r, mut g, mut b, mut a) = ([0.0; 7], [0.0; 7], [0.0; 7], [0.0; 7]);
        p.fill_row(-1, -2, &mut r, &mut g, &mut b, &mut a);
        let got: Vec<u32> = r.iter().map(|v| (v * 255.0).round() as u32).collect();
        assert_eq!(got, [20, 80, 140, 20, 80, 140, 20]);
        // At 200 %, the center of a pattern pixel is between two document pixels.
        let p = PatternPaint::new(t.clone(), (0, 0), 2.0, false);
        p.fill_row(0, 0, &mut r, &mut g, &mut b, &mut a);
        assert!((r[1] * 255.0 - (0.75 * 0.75 * 0.0 + 0.25 * 0.75 * 60.0 + 0.75 * 0.25 * 20.0 + 0.0625 * 80.0)).abs() < 1e-3);
        // At 1/3, one pixel is the average of the 3 columns.
        let s = shrink(&t, 1.0 / 3.0);
        assert_eq!((s.w, s.h), (1, 1));
        assert_eq!(s.get_pixel(0, 0), Rgba8::new(70, 0, 0, 255));
    }

    #[test]
    fn contours_interpolate_and_linear_contours_disappear() {
        assert!(Curve::new(&Contour(vec![])).is_none());
        assert!(Curve::new(&Contour(vec![(0.0, 0.0), (1.0, 1.0)])).is_none());
        let c = Curve::new(&Contour(vec![(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)])).unwrap();
        assert!((c.eval(0.25) - 0.5).abs() < 1e-6);
        assert!((c.eval(0.5) - 1.0).abs() < 1e-6);
        assert!((c.eval(0.9) - 0.2).abs() < 1e-5);
        assert_eq!(c.eval(1.0), 0.0);
        assert_eq!(c.eval(f32::INFINITY), 0.0);
        // Invalid points do not make a panic.
        assert!(Curve::new(&Contour(vec![(f32::NAN, 1.0), (0.3, f32::INFINITY)])).is_none());
    }

    #[test]
    fn noise_is_uniform() {
        let n = 200 * 200;
        let mut bins = [0u32; 10];
        for y in 0..200 {
            for x in 0..200 {
                bins[(noise(x, y, 7) * 10.0) as usize] += 1;
            }
        }
        assert!(bins.iter().all(|b| (*b as f32 / n as f32 - 0.1).abs() < 0.01), "{bins:?}");
    }
}
