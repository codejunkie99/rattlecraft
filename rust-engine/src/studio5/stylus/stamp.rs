//! The coverage of one dab, evaluated row by row in document pixels.

use std::sync::Arc;

use super::brush::{Texture, TextureMode};
use super::tip::{Level, TipImage, reduce_area};
use super::util::{IRect, pixel_noise};

/// Number of pixels that the engine evaluates at one time.
pub const SPAN: usize = 64;

/// Pixel numbers as floating point numbers. A table lets the compiler use vector instructions.
const RAMP: [f32; SPAN] = {
    let mut r = [0.0; SPAN];
    let mut i = 0;
    while i < SPAN {
        r[i] = i as f32;
        i += 1;
    }
    r
};

/// The line that one bristle leaves between two dabs, in document pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strand {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub radius: f32,
    pub alpha: f32,
}

/// The shape of the tip for one dab.
#[derive(Clone, Debug)]
pub enum DabTip {
    /// Hardness from 0 to 1.
    Round { hardness: f32 },
    /// The longer side of the image has the size of the brush.
    Image(Arc<TipImage>),
    /// Lines in document coordinates.
    Bristles(Arc<Vec<Strand>>),
}

#[derive(Clone, Debug)]
enum Kind {
    /// `outer` is the radius without paint, `k` is 1 / width of the edge.
    Circle {
        outer: f32,
        k: f32,
        soft: f32,
    },
    Ellipse {
        fall: f32,
        fine: bool,
    },
    Image {
        image: Arc<TipImage>,
        level: usize,
        blend: f32,
        taps: u32,
        step: (f32, f32),
        reach: f32,
    },
    Bristles(Arc<Vec<Strand>>),
}

/// A dab at its position in the document.
#[derive(Clone, Debug)]
pub struct Stamp {
    /// All pixels with coverage are in this rectangle.
    pub rect: IRect,
    cx: f32,
    cy: f32,
    /// From pixels to tip coordinates: the nominal edge has the distance 1 from the centre.
    inv: [f32; 4],
    fwd: [f32; 4],
    kind: Kind,
    /// Full or no coverage, as for the pencil.
    aliased: bool,
}

pub fn mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0] * b[0] + a[1] * b[2], a[0] * b[1] + a[1] * b[3], a[2] * b[0] + a[3] * b[2], a[2] * b[1] + a[3] * b[3]]
}

/// The largest and the smallest scale of a linear map, and the direction with the largest scale.
pub fn scales(m: [f32; 4]) -> (f32, f32, (f32, f32)) {
    let (a, b, d) = (m[0] * m[0] + m[2] * m[2], m[0] * m[1] + m[2] * m[3], m[1] * m[1] + m[3] * m[3]);
    let (mean, diff) = ((a + d) * 0.5, (a - d) * 0.5);
    let r = diff.hypot(b);
    let angle = 0.5 * b.atan2(diff);
    ((mean + r).max(0.0).sqrt(), (mean - r).max(0.0).sqrt(), (angle.cos(), angle.sin()))
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

impl Stamp {
    /// Places a tip. `m` maps tip coordinates to pixels: for a round tip with the diameter `d`
    /// it has the scale `d / 2`. `None` means that the dab has no valid size or position.
    pub fn new(tip: &DabTip, center: (f32, f32), m: [f32; 4], aliased: bool) -> Option<Self> {
        let (mut cx, mut cy) = center;
        if let DabTip::Bristles(strands) = tip {
            let mut r = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for s in strands.iter() {
                let e = s.radius.max(0.5) + 0.5;
                r = [r[0].min(s.x0.min(s.x1) - e), r[1].min(s.y0.min(s.y1) - e), r[2].max(s.x0.max(s.x1) + e), r[3].max(s.y0.max(s.y1) + e)];
            }
            let rect = outer_rect(r[0], r[1], r[2], r[3])?;
            let det = m[0] * m[3] - m[1] * m[2];
            if !(det.is_finite() && det != 0.0 && cx.is_finite() && cy.is_finite()) {
                return None;
            }
            let inv = [m[3] / det, -m[1] / det, -m[2] / det, m[0] / det];
            return Some(Self { rect, cx, cy, inv, fwd: m, kind: Kind::Bristles(strands.clone()), aliased });
        }
        let (big, small, _) = scales(m);
        if !(big.is_finite() && cx.is_finite() && cy.is_finite() && big > 0.0) {
            return None;
        }
        // A flat tip still has a width, so that the inverse exists.
        let mut m = m;
        if small < 0.02 * big || small < 0.05 {
            m = widen(m, (0.02 * big).max(0.05));
        }
        if aliased {
            // The pencil has whole pixels: an odd size is on a pixel centre, an even size is
            // between two pixels.
            let (sx, sy) = (m[0].hypot(m[1]) * 2.0, m[2].hypot(m[3]) * 2.0);
            let snap = |c: f32, size: f32| if (size.round().max(1.0) as i64) % 2 == 1 { c.floor() + 0.5 } else { c.round() };
            (cx, cy) = (snap(cx, sx), snap(cy, sy));
            let (_, small, _) = scales(m);
            if small < 0.5 {
                m = widen(m, 0.5);
            }
        }
        let det = m[0] * m[3] - m[1] * m[2];
        if !det.is_finite() || det == 0.0 {
            return None;
        }
        let inv = [m[3] / det, -m[1] / det, -m[2] / det, m[0] / det];
        let (big, small, _) = scales(m);
        let (kind, ex, ey) = match tip {
            DabTip::Round { hardness } => {
                let h = if aliased { 1.0 } else { hardness.clamp(0.0, 1.0) };
                let fall = 2.0 * (1.0 - h);
                let reach = 1.0 + fall * 0.5;
                let (ex, ey) = (m[0].hypot(m[1]) * reach + 0.75, m[2].hypot(m[3]) * reach + 0.75);
                let fine = !aliased && small < 2.5;
                let kind = if !fine && !aliased && big - small < 1e-3 * big {
                    let width = (fall * big).max(1.0);
                    Kind::Circle { outer: big + width * 0.5, k: 1.0 / width, soft: (fall * big - 1.0).clamp(0.0, 1.0) }
                } else {
                    Kind::Ellipse { fall, fine }
                };
                (kind, ex, ey)
            }
            DabTip::Image(image) => {
                let half = image.side() as f32 * 0.5;
                // Size of a pixel in the image, in image pixels.
                let (s1, s2, e) = scales([inv[0] * half, inv[1] * half, inv[2] * half, inv[3] * half]);
                let foot = s2.max(s1 / 8.0).max(1.0);
                let taps = if aliased { 1 } else { ((s1 / foot - 0.1).ceil().max(1.0) as u32).min(8) };
                let last = image.levels().len() - 1;
                let lod = foot.log2().min(last as f32);
                let level = lod.floor() as usize;
                let blend = lod - level as f32;
                // A small difference between two levels is not visible.
                let (level, blend) = if blend < 0.04 || level == last {
                    (level, 0.0)
                } else if blend > 0.96 {
                    (level + 1, 0.0)
                } else {
                    (level, blend)
                };
                let (w, h) = (image.width() as f32 / half * 0.5, image.height() as f32 / half * 0.5);
                // The interpolation makes the image larger by a half pixel of the reduced copy.
                let grow = (1u32 << (level + (blend > 0.0) as usize)) as f32 / half * 0.5;
                let (w, h) = (w + grow, h + grow);
                let (ex, ey) = (m[0].abs() * w + m[1].abs() * h + 0.75, m[2].abs() * w + m[3].abs() * h + 0.75);
                (Kind::Image { image: image.clone(), level, blend, taps, step: e, reach: grow * half + s1 }, ex, ey)
            }
            DabTip::Bristles(_) => return None,
        };
        let rect = outer_rect(cx - ex, cy - ey, cx + ex, cy + ey)?;
        Some(Self { rect, cx, cy, inv, fwd: m, kind, aliased })
    }

    /// The document position of a point of the tip.
    pub fn to_document(&self, u: f32, v: f32) -> (f32, f32) {
        let m = self.fwd;
        (self.cx + m[0] * u + m[1] * v, self.cy + m[2] * u + m[3] * v)
    }

    /// The point of the tip at a document position.
    pub fn to_tip(&self, x: f32, y: f32) -> (f32, f32) {
        let ((dx, dy), i) = ((x - self.cx, y - self.cy), self.inv);
        (i[0] * dx + i[1] * dy, i[2] * dx + i[3] * dy)
    }

    /// Writes the coverage of the pixels from `x0` in the row `y`. `out` has at most
    /// [`SPAN`] values.
    pub fn cover_row(&self, y: i32, x0: i32, out: &mut [f32]) {
        debug_assert!(out.len() <= SPAN);
        let bx = x0 as f32 + 0.5 - self.cx;
        let dy = y as f32 + 0.5 - self.cy;
        let [a, b, c, d] = self.inv;
        match &self.kind {
            Kind::Circle { outer, k, soft } => {
                let (outer, k, soft, dy2) = (*outer, *k, *soft, dy * dy);
                for (o, r) in out.iter_mut().zip(&RAMP) {
                    let dx = bx + r;
                    let t = ((outer - (dx * dx + dy2).sqrt()) * k).max(0.0).min(1.0);
                    *o = t + (t * t * (3.0 - 2.0 * t) - t) * soft;
                }
            }
            Kind::Ellipse { fall, fine } => {
                let (fall, bu, bv) = (*fall, b * dy, d * dy);
                if self.aliased {
                    for (o, r) in out.iter_mut().zip(&RAMP) {
                        let dx = bx + r;
                        let (u, v) = (a * dx + bu, c * dx + bv);
                        *o = if u * u + v * v <= 1.0 { 1.0 } else { 0.0 };
                    }
                    return;
                }
                for (o, r) in out.iter_mut().zip(&RAMP) {
                    let dx = bx + r;
                    let (u, v) = (a * dx + bu, c * dx + bv);
                    let f = (u * u + v * v + 1e-12).sqrt();
                    let (gx, gy) = (a * u + c * v, b * u + d * v);
                    // Change of `f` for one pixel. It converts the distance to pixels.
                    let g = ((gx * gx + gy * gy).sqrt() / f).max(1e-6);
                    let w = fall.max(g);
                    let t = ((1.0 + 0.5 * w - f) / w).max(0.0).min(1.0);
                    let s = (w / g - 1.0).max(0.0).min(1.0);
                    *o = t + (t * t * (3.0 - 2.0 * t) - t) * s;
                }
                if *fine {
                    self.refine(bx, dy, fall, out);
                }
            }
            Kind::Image { image, level, blend, taps, step, reach } => {
                let half = image.side() as f32 * 0.5;
                let (w, h) = (image.width() as f32, image.height() as f32);
                let (jx, jy) = (a * half, c * half);
                let (tx, ty) = ((a * bx + b * dy) * half + w * 0.5, (c * bx + d * dy) * half + h * 0.5);
                out.fill(0.0);
                // Only the part of the row inside the image needs an evaluation.
                let (mut lo, mut hi) = (0.0f32, out.len() as f32 - 1.0);
                for (t, j, size) in [(tx, jx, w), (ty, jy, h)] {
                    if j.abs() < 1e-9 {
                        if t < -reach || t > size + reach {
                            return;
                        }
                    } else {
                        let (p, q) = ((-reach - t) / j, (size + reach - t) / j);
                        lo = lo.max(p.min(q));
                        hi = hi.min(p.max(q));
                    }
                }
                if !(hi >= lo) {
                    return;
                }
                let (lo, hi) = (lo.floor().max(0.0) as usize, (hi.ceil() as usize).min(out.len() - 1));
                let levels = image.levels();
                let Some(fine) = levels.get(*level) else { return };
                let coarse: Option<&Level> = if *blend > 0.0 { levels.get(level + 1) } else { None };
                let k = 1.0 / (1u32 << level) as f32;
                for (o, r) in out[lo..=hi].iter_mut().zip(&RAMP[lo..=hi]) {
                    let (px, py) = (tx + jx * r, ty + jy * r);
                    let mut sum = 0.0;
                    for i in 0..*taps {
                        let q = (i as f32 + 0.5) / *taps as f32 - 0.5;
                        let (ox, oy) = (step.0 * q, step.1 * q);
                        let (qx, qy) = (px + (a * ox + b * oy) * half, py + (c * ox + d * oy) * half);
                        let v = fine.sample(qx * k, qy * k);
                        sum += match coarse {
                            Some(l) => v + (l.sample(qx * k * 0.5, qy * k * 0.5) - v) * blend,
                            None => v,
                        };
                    }
                    *o = sum / *taps as f32;
                }
                if self.aliased {
                    for o in out.iter_mut() {
                        *o = if *o >= 0.5 { 1.0 } else { 0.0 };
                    }
                }
            }
            Kind::Bristles(strands) => {
                out.fill(0.0);
                let py = y as f32 + 0.5;
                for s in strands.iter() {
                    let radius = s.radius.max(0.5);
                    let reach = radius + 0.5;
                    if py < s.y0.min(s.y1) - reach || py > s.y0.max(s.y1) + reach {
                        continue;
                    }
                    let from = (s.x0.min(s.x1) - reach - x0 as f32 - 0.5).ceil().max(0.0) as usize;
                    let to = ((s.x0.max(s.x1) + reach - x0 as f32).floor().max(0.0) as usize).min(out.len());
                    if from >= to {
                        continue;
                    }
                    let (vx, vy) = (s.x1 - s.x0, s.y1 - s.y0);
                    let k = 1.0 / (vx * vx + vy * vy).max(1e-12);
                    // A bristle that is thinner than a pixel covers only a part of the pixel.
                    let alpha = s.alpha * (2.0 * s.radius).min(1.0);
                    let wy = py - s.y0;
                    for (o, r) in out[from..to].iter_mut().zip(&RAMP[from..to]) {
                        let wx = x0 as f32 + 0.5 + r - s.x0;
                        let t = ((wx * vx + wy * vy) * k).max(0.0).min(1.0);
                        let (ex, ey) = (wx - vx * t, wy - vy * t);
                        let c = (reach - (ex * ex + ey * ey).sqrt()).max(0.0).min(1.0);
                        *o = o.max(c * alpha);
                    }
                }
                if self.aliased {
                    for o in out.iter_mut() {
                        *o = if *o >= 0.5 { 1.0 } else { 0.0 };
                    }
                }
            }
        }
    }

    /// Exact coverage of the edge pixels of a small tip. The distance to an ellipse is not
    /// exact near a strong curvature, so 64 positions in each pixel replace it.
    fn refine(&self, bx: f32, dy: f32, fall: f32, out: &mut [f32]) {
        let [a, b, c, d] = self.inv;
        let (inner, outer) = (1.0 - 0.5 * fall, 1.0 + 0.5 * fall);
        // Largest change of `f` from the centre of a pixel to a corner.
        let (big, _, _) = scales(self.inv);
        let reach = big * 0.71;
        for (o, r) in out.iter_mut().zip(&RAMP) {
            let dx = bx + r;
            let f = (a * dx + b * dy).hypot(c * dx + d * dy);
            if f - reach >= outer {
                *o = 0.0;
                continue;
            }
            if f + reach <= inner {
                *o = 1.0;
                continue;
            }
            let mut sum = 0.0;
            for j in 0..8 {
                let sy = dy + (j as f32 - 3.5) / 8.0;
                for i in 0..8 {
                    let sx = dx + (i as f32 - 3.5) / 8.0;
                    let f = (a * sx + b * sy).hypot(c * sx + d * sy);
                    sum += if fall > 1e-3 { smooth(((outer - f) / fall).clamp(0.0, 1.0)) } else { (f <= 1.0) as u8 as f32 };
                }
            }
            *o = sum / 64.0;
        }
    }
}

/// Makes the short axis of a linear map at least `least` pixels long.
fn widen(m: [f32; 4], least: f32) -> [f32; 4] {
    let (big, small, t) = scales(m);
    if small >= least || big <= 0.0 {
        return m;
    }
    // The long axis in pixels, then both short axes. The determinant gives the side on which
    // the short axis is.
    let e = ((m[0] * t.0 + m[1] * t.1) / big, (m[2] * t.0 + m[3] * t.1) / big);
    let (px, py) = (-e.1, e.0);
    let (qx, qy) = (-t.1, t.0);
    let sign = if m[0] * m[3] - m[1] * m[2] < 0.0 { -1.0 } else { 1.0 };
    let add = (least - small) * sign;
    let k = (least / big).max(1.0);
    [(m[0] + add * px * qx) * k, (m[1] + add * px * qy) * k, (m[2] + add * py * qx) * k, (m[3] + add * py * qy) * k]
}

fn outer_rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Option<IRect> {
    let ok = |v: f32| v.is_finite() && v.abs() < 2.0e7;
    if !(ok(x0) && ok(y0) && ok(x1) && ok(y1)) || x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some(IRect::new(x0.floor() as i32, y0.floor() as i32, x1.ceil() as i32, y1.ceil() as i32))
}

/// A pattern in the scale and with the tones of the brush, aligned with the document.
#[derive(Clone, Debug)]
pub struct TextureMap {
    w: usize,
    h: usize,
    /// Pattern pixels for each document pixel. 1 means that the tile has the final size.
    step: f32,
    data: Arc<Vec<f32>>,
    pub mode: TextureMode,
}

impl TextureMap {
    pub fn new(t: &Texture) -> Option<Self> {
        let p = t.pattern.as_deref()?;
        // Slope of the tone curve: 1 at 0, almost a threshold at 100.
        let slope = ((t.contrast / 100.0 + 1.0).clamp(0.5, 1.98) * std::f32::consts::FRAC_PI_4).tan();
        let tone: Vec<f32> = (0..256)
            .map(|v| {
                let v = v as f32 / 255.0;
                let v = if t.invert { 1.0 - v } else { v };
                ((v - 0.5) * slope + 0.5 + t.brightness / 255.0).clamp(0.0, 1.0)
            })
            .collect();
        let (w, h) = (p.width() as usize, p.height() as usize);
        let data: Vec<f32> = p.data().iter().map(|v| tone[*v as usize]).collect();
        let scale = t.scale / 100.0;
        if scale > 1.0 {
            return Some(Self { w, h, step: 1.0 / scale, data: Arc::new(data), mode: t.mode });
        }
        let (nw, nh) = (((w as f32 * scale).round() as usize).max(1), ((h as f32 * scale).round() as usize).max(1));
        let data = if (nw, nh) == (w, h) { data } else { reduce_area(&data, w, h, nw, nh) };
        Some(Self { w: nw, h: nh, step: 1.0, data: Arc::new(data), mode: t.mode })
    }

    /// Writes the height of the texture for the pixels from `x0` in the row `y`.
    pub fn row(&self, x0: i32, y: i32, out: &mut [f32]) {
        if self.step == 1.0 {
            let row = &self.data[y.rem_euclid(self.h as i32) as usize * self.w..][..self.w];
            let mut x = x0.rem_euclid(self.w as i32) as usize;
            for o in out.iter_mut() {
                *o = row[x];
                x += 1;
                if x == self.w {
                    x = 0;
                }
            }
            return;
        }
        let wrap = |v: f32, n: usize| {
            let f = v.floor();
            ((f as i64).rem_euclid(n as i64) as usize, v - f)
        };
        let (y0, fy) = wrap((y as f32 + 0.5) * self.step - 0.5, self.h);
        let (a, b) = (&self.data[y0 * self.w..][..self.w], &self.data[(y0 + 1) % self.h * self.w..][..self.w]);
        for (i, o) in out.iter_mut().enumerate() {
            let (x, fx) = wrap(((x0 + i as i32) as f32 + 0.5) * self.step - 0.5, self.w);
            let x1 = if x + 1 == self.w { 0 } else { x + 1 };
            let (t, u) = (a[x] + (a[x1] - a[x]) * fx, b[x] + (b[x1] - b[x]) * fx);
            *o = t + (u - t) * fy;
        }
    }
}

/// Combines the coverage `t` with the height `p` of a texture. `d` is the depth. All values
/// are from 0 to 1. The result is 0 where `t` is 0.
#[inline]
pub fn combine(mode: TextureMode, t: f32, p: f32, d: f32) -> f32 {
    match mode {
        TextureMode::Multiply => t * (1.0 - d * (1.0 - p)),
        TextureMode::Subtract => (t - d * p).max(0.0),
        TextureMode::Darken => t.min(1.0 - d * (1.0 - p)),
        TextureMode::Overlay => {
            let p = 0.5 + d * (p - 0.5);
            if t < 0.5 { 2.0 * t * p } else { 1.0 - 2.0 * (1.0 - t) * (1.0 - p) }
        }
        TextureMode::ColorDodge => {
            let q = 1.0 - d * p;
            if t <= 0.0 {
                0.0
            } else if t >= q {
                1.0
            } else {
                t / q
            }
        }
        TextureMode::ColorBurn => {
            let q = 1.0 - d * (1.0 - p);
            if 1.0 - t >= q { if t >= 1.0 { 1.0 } else { 0.0 } } else { 1.0 - (1.0 - t) / q }
        }
        TextureMode::LinearBurn => (t - d * (1.0 - p)).max(0.0),
        TextureMode::HardMix => t + ((3.0 * t - 2.0 * (1.0 - p)).clamp(0.0, 1.0) - t) * d,
        TextureMode::LinearHeight => {
            let low = d * (1.0 - p);
            if t <= low { 0.0 } else { (t - low) / (1.0 - low) }
        }
        TextureMode::Height => ((t - d * (1.0 - p)) * (1.0 + 9.0 * d)).clamp(0.0, 1.0),
    }
}

/// Adds grain to the soft parts of a row. The parts with full or no paint do not change.
pub fn add_noise(y: i32, x0: i32, seed: u32, out: &mut [f32]) {
    for (i, o) in out.iter_mut().enumerate() {
        let c = *o;
        if c > 0.0 && c < 1.0 {
            let n = pixel_noise(x0 + i as i32, y, seed) - 0.5;
            *o = (c + n * 3.0 * c * (1.0 - c)).clamp(0.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::stylus::tip::Pattern;
    use std::f32::consts::PI;

    fn circle(r: f32) -> [f32; 4] {
        [r, 0.0, 0.0, r]
    }

    fn mask(s: &Stamp) -> (IRect, Vec<f32>) {
        let r = s.rect;
        let mut out = vec![0.0; r.w() * r.h()];
        for (j, row) in out.chunks_mut(r.w()).enumerate() {
            for (k, part) in row.chunks_mut(SPAN).enumerate() {
                s.cover_row(r.y0 + j as i32, r.x0 + (k * SPAN) as i32, part);
            }
        }
        (r, out)
    }

    fn area(s: &Stamp) -> f32 {
        mask(s).1.iter().sum()
    }

    #[test]
    fn a_hard_round_dab_has_the_area_of_a_circle_at_each_sub_pixel_position() {
        for r in [0.4f32, 0.5, 1.0, 1.7, 2.4, 3.0, 5.5, 10.0, 30.0, 100.0] {
            for (dx, dy) in [(0.0, 0.0), (0.5, 0.5), (0.13, 0.77), (0.9, 0.31)] {
                let s = Stamp::new(&DabTip::Round { hardness: 1.0 }, (120.0 + dx, 120.0 + dy), circle(r), false).unwrap();
                let (a, want) = (area(&s), PI * r * r);
                // The linear edge of one pixel adds pi / 12.
                assert!((a - want).abs() < 0.02 * want + 0.3, "radius {r}: {a} instead of {want}");
                assert!(mask(&s).1.iter().all(|v| (0.0..=1.0).contains(v)));
            }
        }
    }

    #[test]
    fn an_ellipse_has_the_correct_area_and_direction() {
        for (rx, ry) in [(20.0f32, 5.0f32), (40.0, 1.5), (6.0, 0.8), (3.0, 60.0)] {
            for deg in [0.0f32, 30.0, 90.0, 137.0] {
                let (s, c) = deg.to_radians().sin_cos();
                let m = [c * rx, -s * ry, s * rx, c * ry];
                let st = Stamp::new(&DabTip::Round { hardness: 1.0 }, (100.3, 99.6), m, false).unwrap();
                let (a, want) = (area(&st), PI * rx * ry);
                assert!((a - want).abs() < 0.04 * want + 0.5, "{rx} {ry} {deg}: {a} instead of {want}");
                // Second moments show the direction of the long axis.
                let (r, v) = mask(&st);
                let (mut xx, mut xy, mut yy) = (0.0f64, 0.0f64, 0.0f64);
                for (i, m) in v.iter().enumerate() {
                    let (x, y) = (r.x0 as f64 + (i % r.w()) as f64 + 0.5 - 100.3, r.y0 as f64 + (i / r.w()) as f64 + 0.5 - 99.6);
                    xx += *m as f64 * x * x;
                    xy += *m as f64 * x * y;
                    yy += *m as f64 * y * y;
                }
                let long = if rx > ry { deg } else { deg + 90.0 } as f64;
                let angle = (0.5 * (2.0 * xy).atan2(xx - yy)).to_degrees();
                let d = (angle - long).rem_euclid(180.0);
                assert!(d.min(180.0 - d) < 1.5, "{rx} {ry}: {angle} instead of {long}");
            }
        }
    }

    #[test]
    fn a_soft_dab_has_half_coverage_at_the_nominal_radius_and_decreases_outward() {
        for h in [0.0f32, 0.3, 0.8] {
            let r = 40.0;
            let s = Stamp::new(&DabTip::Round { hardness: h }, (100.5, 100.5), circle(r), false).unwrap();
            let mut row = [0.0f32; SPAN];
            s.cover_row(100, 100, &mut row);
            let mut row2 = [0.0f32; SPAN];
            s.cover_row(100, 100 + SPAN as i32, &mut row2);
            assert!((row[40] - 0.5).abs() < 1e-3, "{}", row[40]);
            assert!(row.windows(2).all(|w| w[1] <= w[0] + 1e-6));
            assert!((row[(h * r) as usize] - 1.0).abs() < 1e-3);
            let end = ((2.0 - h) * r) as usize;
            assert_eq!(if end < SPAN { row[end] } else { row2[end - SPAN] }, 0.0);
        }
    }

    #[test]
    fn a_short_axis_gets_a_minimum_length_and_keeps_its_direction() {
        for m in [[20.0f32, 0.0, 0.0, 0.0], [3.0, 4.0, 6.0, 8.01], [-5.0, 1.0, 10.0, -2.1], [0.0, 9.0, 0.01, 0.0]] {
            let w = widen(m, 0.5);
            let ((b0, _, t0), (b1, s1, t1)) = (scales(m), scales(w));
            assert!((b0 - b1).abs() < 1e-3 && (s1 - 0.5).abs() < 1e-3, "{m:?}: {b0} {b1} {s1}");
            assert!((t0.0 * t1.0 + t0.1 * t1.1).abs() > 0.999, "{m:?}: {t0:?} {t1:?}");
        }
    }

    #[test]
    fn a_circle_and_an_ellipse_with_equal_axes_agree() {
        let a = Stamp::new(&DabTip::Round { hardness: 0.6 }, (50.2, 50.9), circle(12.0), false).unwrap();
        let b = Stamp::new(&DabTip::Round { hardness: 0.6 }, (50.2, 50.9), [12.0, 0.0, 0.0, 12.02], false).unwrap();
        for y in 30..72 {
            let (mut p, mut q) = ([0.0f32; 60], [0.0f32; 60]);
            a.cover_row(y, 20, &mut p);
            b.cover_row(y, 20, &mut q);
            for (u, v) in p.iter().zip(&q) {
                assert!((u - v).abs() < 0.01, "{u} {v}");
            }
        }
    }

    #[test]
    fn the_pencil_has_whole_pixels_with_known_counts() {
        for (size, count) in [(1.0f32, 1.0f32), (2.0, 4.0), (3.0, 9.0), (4.0, 12.0), (5.0, 21.0)] {
            for (dx, dy) in [(0.1, 0.4), (0.6, 0.9), (0.5, 0.5)] {
                let s = Stamp::new(&DabTip::Round { hardness: 1.0 }, (20.0 + dx, 30.0 + dy), circle(size / 2.0), true).unwrap();
                let v = mask(&s).1;
                assert!(v.iter().all(|c| *c == 0.0 || *c == 1.0));
                assert_eq!(v.iter().sum::<f32>(), count, "size {size} at {dx} {dy}");
            }
        }
    }

    #[test]
    fn a_bitmap_tip_keeps_its_coverage_at_each_scale_and_angle() {
        let image = Arc::new(TipImage::from_fn(90, 60, |x, y| if (x - 45.0).hypot((y - 30.0) * 1.5) < 40.0 { 0.8 } else { 0.0 }));
        let full = image.mean() * 90.0 * 60.0;
        for size in [3.0f32, 9.0, 23.0, 45.0, 90.0, 200.0] {
            for deg in [0.0f32, 45.0, 73.0] {
                let (s, c) = deg.to_radians().sin_cos();
                let r = size / 2.0;
                let st = Stamp::new(&DabTip::Image(image.clone()), (150.7, 151.2), [c * r, -s * r, s * r, c * r], false).unwrap();
                let want = full * (size / 90.0).powi(2);
                let a = area(&st);
                assert!((a - want).abs() < 0.03 * want + 0.3, "size {size} angle {deg}: {a} instead of {want}");
            }
        }
        // A flat tip uses several positions for each pixel.
        let st = Stamp::new(&DabTip::Image(image.clone()), (150.0, 150.0), [45.0, 0.0, 0.0, 6.0], false).unwrap();
        let want = full * 6.0 / 45.0;
        assert!((area(&st) - want).abs() < 0.05 * want, "{} instead of {want}", area(&st));
        // At the original size and at a whole pixel, the dab is the image.
        let st = Stamp::new(&DabTip::Image(image.clone()), (45.0, 30.0), circle(45.0), false).unwrap();
        let mut row = [0.0f32; 64];
        st.cover_row(30, 0, &mut row);
        for (x, v) in row.iter().enumerate() {
            assert!((v - image.values()[30 * 90 + x] as f32 / 65535.0).abs() < 1e-4);
        }
    }

    #[test]
    fn all_coverage_is_inside_the_rectangle() {
        let image = Arc::new(TipImage::from_fn(31, 17, |_, _| 1.0));
        for tip in [
            DabTip::Round { hardness: 0.0 },
            DabTip::Round { hardness: 1.0 },
            DabTip::Image(image),
            DabTip::Bristles(Arc::new(vec![Strand { x0: 98.0, y0: 101.0, x1: 104.0, y1: 97.0, radius: 1.2, alpha: 0.7 }])),
        ] {
            for m in [circle(3.0), [9.0, -4.0, 3.0, 2.0], [0.0, 7.0, -7.0, 0.0], [20.0, 0.0, 0.0, 0.0], [-6.0, 0.5, 0.0, 9.0]] {
                let s = Stamp::new(&tip, (100.3, 100.8), m, false).unwrap();
                for y in 60..140 {
                    for x0 in [60, 100] {
                        let mut row = [0.0f32; 40];
                        s.cover_row(y, x0, &mut row);
                        for (i, v) in row.iter().enumerate() {
                            let x = x0 + i as i32;
                            assert!(v.is_finite() && (0.0..=1.0).contains(v));
                            if x < s.rect.x0 || x >= s.rect.x1 || y < s.rect.y0 || y >= s.rect.y1 {
                                assert_eq!(*v, 0.0, "{tip:?} {m:?} {x} {y}");
                            }
                        }
                    }
                }
            }
        }
        assert!(Stamp::new(&DabTip::Round { hardness: 1.0 }, (f32::NAN, 0.0), circle(3.0), false).is_none());
        assert!(Stamp::new(&DabTip::Round { hardness: 1.0 }, (0.0, 0.0), circle(f32::INFINITY), false).is_none());
        assert!(Stamp::new(&DabTip::Round { hardness: 1.0 }, (0.0, 0.0), [0.0; 4], false).is_none());
        assert!(Stamp::new(&DabTip::Bristles(Arc::new(vec![])), (0.0, 0.0), circle(1.0), false).is_none());
    }

    #[test]
    fn textures_repeat_and_modes_have_known_values() {
        let p = Arc::new(Pattern::new("p", 3, 2, vec![0, 51, 102, 153, 204, 255]).unwrap());
        let t = Texture { enabled: true, pattern: Some(p), ..Texture::default() };
        let map = TextureMap::new(&t).unwrap();
        let mut row = [0.0f32; 7];
        map.row(-4, 3, &mut row);
        for (i, v) in row.iter().enumerate() {
            let want = [0.6, 0.8, 1.0][(i as i32 - 4).rem_euclid(3) as usize];
            assert!((v - want).abs() < 1e-5, "{i}: {v}");
        }
        let inv = TextureMap::new(&Texture { invert: true, ..t.clone() }).unwrap();
        inv.row(-4, 3, &mut row);
        assert!((row[1] - 0.4).abs() < 1e-5 || (row[1] - 0.2).abs() < 1e-5);
        // The mean does not change with the scale.
        for scale in [34.0, 50.0, 100.0, 250.0, 1000.0] {
            let m = TextureMap::new(&Texture { scale, ..t.clone() }).unwrap();
            let (mut sum, mut n) = (0.0f32, 0.0f32);
            for y in 0..60 {
                let mut r = [0.0f32; 60];
                m.row(-30, y - 30, &mut r);
                sum += r.iter().sum::<f32>();
                n += 60.0;
            }
            assert!((sum / n - 0.5).abs() < 0.02, "{scale}: {}", sum / n);
        }
        use TextureMode::*;
        for mode in [Multiply, Subtract, Darken, Overlay, ColorDodge, ColorBurn, LinearBurn, HardMix, LinearHeight, Height] {
            for i in 0..=10 {
                for j in 0..=10 {
                    let (p, d) = (i as f32 / 10.0, j as f32 / 10.0);
                    assert_eq!(combine(mode, 0.0, p, d), 0.0, "{mode:?} {p} {d}");
                    let mut last = 0.0;
                    for k in 0..=20 {
                        let v = combine(mode, k as f32 / 20.0, p, d);
                        assert!((0.0..=1.0 + 1e-6).contains(&v) && v >= last - 1e-5, "{mode:?} {p} {d}: {v}");
                        last = v;
                    }
                }
            }
            assert!((combine(mode, 0.4, 0.3, 0.0) - 0.4).abs() < 1e-6, "{mode:?} without depth");
        }
        assert!((combine(Multiply, 0.5, 0.4, 1.0) - 0.2).abs() < 1e-6);
        assert!((combine(LinearBurn, 0.9, 0.4, 1.0) - 0.3).abs() < 1e-6);
        assert!((combine(ColorDodge, 0.3, 0.4, 1.0) - 0.5).abs() < 1e-6);
        assert!((combine(LinearHeight, 0.8, 0.4, 1.0) - 0.5).abs() < 1e-6);
    }
}
