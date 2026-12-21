//! Lens corrections, upright and the manual transforms, in one resampling step.

use rayon::prelude::*;

use super::lines::{Segment, detect, upright};
use super::params::{DevelopParams, Upright};
use super::render::Frame;
use crate::studio5::photo::color::Transfer;
use crate::studio5::photo::fastmath::smoothstep;
use crate::studio5::photo::lens::LensProfile;
use crate::studio5::photo::linalg::Mat3;
use crate::studio5::photo::plane::Plane;
use crate::studio5::photo::warp::{prefilter, sample, warp};

/// Focal length relative to the half diagonal when the image does not contain it. It is the
/// value of a 28 mm lens on a 35 mm camera.
pub const DEFAULT_FOCAL: f64 = 1.3;

/// All corrections that move pixels or change the light by the position.
///
/// Positions are relative to the image center, and the half diagonal is 1.
#[derive(Clone, Debug)]
pub struct Geometry {
    /// From the output to the image without lens errors.
    to_ideal: Mat3,
    lens: LensProfile,
    /// Vignetting slider in stops at the corner, and the exponent of the radius.
    falloff: (f32, f32),
    w: usize,
    h: usize,
    /// Number of lines that the upright function used.
    pub lines: usize,
}

fn half_diagonal(w: usize, h: usize) -> f64 {
    ((w * w + h * h) as f64).sqrt() / 2.0
}

impl Geometry {
    /// Collects the corrections for an image. `frame` is linear working light. `focal` is
    /// relative to the half diagonal.
    pub fn new(p: &DevelopParams, profile: Option<&LensProfile>, frame: &Frame, focal: Option<f64>) -> Self {
        let (w, h) = (frame.w(), frame.h());
        let mut lens = profile.cloned().unwrap_or_default();
        // The slider keeps the corners of a barrel image inside of the frame.
        lens.distortion[0] -= p.lens_distortion as f64 / 100.0 * 0.3;
        lens.ca_red[0] += p.ca_red as f64 / 100.0 * 0.004;
        lens.ca_blue[0] += p.ca_blue as f64 / 100.0 * 0.004;
        if p.remove_ca {
            let [r, b] = estimate_ca(&frame.rgb);
            lens.ca_red = [lens.ca_red[0] + r[0], lens.ca_red[1] + r[1]];
            lens.ca_blue = [lens.ca_blue[0] + b[0], lens.ca_blue[1] + b[1]];
        }
        let focal = focal.unwrap_or(DEFAULT_FOCAL).clamp(0.2, 50.0);
        let mut lines = 0;
        let mut rotation = Mat3::IDENTITY;
        if p.upright != Upright::Off {
            let r = half_diagonal(w, h);
            let segments: Vec<Segment> = if p.upright == Upright::Guided {
                let at = |x: f32, y: f32| ((x as f64 - 0.5) * w as f64 / r, (y as f64 - 0.5) * h as f64 / r);
                p.guides.iter().map(|g| Segment { a: at(g[0], g[1]), b: at(g[2], g[3]) }).collect()
            } else {
                let c = |v: f64, n: usize| (v + 0.5 - n as f64 / 2.0) / r;
                let raw = detect(&frame.encoded_luminance(), 1000);
                raw.iter().map(|s| Segment { a: (c(s.a.0, w), c(s.a.1, h)), b: (c(s.b.0, w), c(s.b.1, h)) }).collect()
            };
            let ideal: Vec<Segment> = segments
                .iter()
                .filter_map(|s| Some(Segment { a: lens.corrected(s.a.0, s.a.1)?, b: lens.corrected(s.b.0, s.b.1)? }))
                .filter(|s| s.length() > 1e-4)
                .collect();
            if let Some(u) = upright(p.upright, &ideal, focal) {
                rotation = u.rotation;
                lines = u.lines;
            }
        }
        let forward = forward_transform(p, &rotation, focal, w, h);
        let mut g = Self {
            to_ideal: forward.inverse().unwrap_or(Mat3::IDENTITY),
            lens,
            falloff: (p.lens_vignette / 100.0 * 1.5, 2.0f32.powf(0.6 + 2.0 * p.lens_vignette_midpoint / 100.0)),
            w,
            h,
            lines,
        };
        if p.fill_frame {
            g.fill();
        }
        g
    }

    pub fn moves_pixels(&self) -> bool {
        self.to_ideal != Mat3::IDENTITY || self.lens.moves_pixels()
    }

    fn changes_light(&self) -> bool {
        self.falloff.0 != 0.0 || self.lens.vignette != [0.0; 3]
    }

    /// The source position of an output position, both in pixels. `None` is behind the camera.
    pub fn source_position(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let r = half_diagonal(self.w, self.h);
        let (cx, cy) = ((self.w as f64 - 1.0) / 2.0, (self.h as f64 - 1.0) / 2.0);
        let (u, v) = self.to_ideal.map((x - cx) / r, (y - cy) / r)?;
        let (u, v) = self.lens.source(u, v);
        Some((u * r + cx, v * r + cy))
    }

    /// The output position of a source position, both in pixels.
    pub fn output_position(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let r = half_diagonal(self.w, self.h);
        let (cx, cy) = ((self.w as f64 - 1.0) / 2.0, (self.h as f64 - 1.0) / 2.0);
        let (u, v) = self.lens.corrected((x - cx) / r, (y - cy) / r)?;
        let (u, v) = self.to_ideal.inverse()?.map(u, v)?;
        Some((u * r + cx, v * r + cy))
    }

    /// Enlarges the output until the source covers all of it.
    fn fill(&mut self) {
        let covered = |g: &Self| {
            // The centers of the border pixels must be inside of the source.
            let (w, h) = (self.w as f64 - 1.0, self.h as f64 - 1.0);
            (0..=32).all(|i| {
                let t = i as f64 / 32.0;
                [(t * w, 0.0), (t * w, h), (0.0, t * h), (w, t * h)]
                    .iter()
                    .all(|&(x, y)| g.source_position(x, y).is_some_and(|(u, v)| u >= -1e-3 && v >= -1e-3 && u <= w + 1e-3 && v <= h + 1e-3))
            })
        };
        if covered(self) {
            return;
        }
        let base = self.to_ideal;
        let zoomed = |z: f64| Self { to_ideal: base.mul(&Mat3::diag(1.0 / z, 1.0 / z, 1.0)), ..self.clone() };
        let (mut lo, mut hi) = (1.0, 8.0);
        if !covered(&zoomed(hi)) {
            return;
        }
        for _ in 0..30 {
            let mid = (lo + hi) / 2.0;
            if covered(&zoomed(mid)) { hi = mid } else { lo = mid }
        }
        self.to_ideal = zoomed(hi).to_ideal;
    }

    /// Source pixels for each output pixel, as a mean of the image.
    fn minification(&self) -> f32 {
        let mut sum = 0.0;
        let mut n = 0.0;
        for i in 0..25 {
            let (x, y) = ((i % 5) as f64 / 4.0 * self.w as f64, (i / 5) as f64 / 4.0 * self.h as f64);
            let (Some(a), Some(b), Some(c)) = (self.source_position(x, y), self.source_position(x + 1.0, y), self.source_position(x, y + 1.0)) else {
                continue;
            };
            let inside = a.0 > 0.0 && a.1 > 0.0 && a.0 < self.w as f64 && a.1 < self.h as f64;
            if inside {
                let det = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
                sum += det.abs().sqrt();
                n += 1.0;
            }
        }
        if n > 0.0 { (sum / n) as f32 } else { 1.0 }
    }

    /// Applies the corrections. Pixels without a source become transparent.
    pub fn apply(&self, mut frame: Frame) -> Frame {
        if self.changes_light() {
            self.correct_light(&mut frame);
        }
        if !self.moves_pixels() {
            return frame;
        }
        let (w, h) = (self.w, self.h);
        let r = half_diagonal(w, h);
        let (cx, cy) = ((w as f64 - 1.0) / 2.0, (h as f64 - 1.0) / 2.0);
        let m = self.to_ideal.0;
        let simple = self.lens.projection == Default::default() && self.lens.distortion == [0.0; 3] && self.lens.tangential == [0.0; 2];
        // `channel` selects the size factor: 0 is red, 1 is green and 2 is blue.
        let coords = |channel: usize| {
            move |y: usize, xs: &mut [f32], ys: &mut [f32]| {
                let v = (y as f64 - cy) / r;
                for (x, (sx, sy)) in xs.iter_mut().zip(ys.iter_mut()).enumerate() {
                    let u = (x as f64 - cx) / r;
                    let d = m[6] * u + m[7] * v + m[8];
                    if d * m[8] <= 1e-9 * m[8].abs() {
                        (*sx, *sy) = (f32::NAN, f32::NAN);
                        continue;
                    }
                    let (mut a, mut b) = ((m[0] * u + m[1] * v + m[2]) / d, (m[3] * u + m[4] * v + m[5]) / d);
                    if channel != 1 {
                        let k = self.lens.channel_scale(a * a + b * b);
                        let k = if channel == 0 { k.0 } else { k.1 };
                        (a, b) = (a * k, b * k);
                    }
                    if !simple {
                        // Far outside of the image, a lens polynomial can turn around and show
                        // the image again. Such positions have no source.
                        if a * a + b * b > 9.0 {
                            (*sx, *sy) = (f32::NAN, f32::NAN);
                            continue;
                        }
                        (a, b) = self.lens.source(a, b);
                    }
                    (*sx, *sy) = ((a * r + cx) as f32, (b * r + cy) as f32);
                }
            }
        };
        let minify = self.minification();
        let alpha = frame.alpha.take();
        if let Some(a) = &alpha {
            // Without this step, the colors of transparent pixels would bleed into the edges.
            frame.rgb.iter_mut().for_each(|p| multiply(p, a));
        }
        let rgb = prefilter(frame.rgb, minify);
        let (mut out, cover) = if self.lens.splits_channels() {
            let ([r], _) = warp(&[&rgb[0]], w, h, coords(0));
            let ([g], c) = warp(&[&rgb[1]], w, h, coords(1));
            let ([b], _) = warp(&[&rgb[2]], w, h, coords(2));
            ([r, g, b], c)
        } else {
            warp(&[&rgb[0], &rgb[1], &rgb[2]], w, h, coords(1))
        };
        drop(rgb);
        // The spline can go below 0 near a strong edge. Light is never negative.
        out.par_iter_mut().for_each(|p| p.data.iter_mut().for_each(|v| *v = v.max(0.0)));
        let mut cover = cover;
        if let Some(a) = alpha {
            let [a] = prefilter([a], minify);
            let ([a], _) = warp(&[&a], w, h, coords(1));
            out.iter_mut().for_each(|p| {
                p.data.par_iter_mut().zip(&a.data).with_min_len(8192).for_each(|(v, a)| *v = if *a > 1e-4 { *v / a.min(1.0) } else { 0.0 });
            });
            multiply(&mut cover, &a);
            cover.data.par_iter_mut().with_min_len(8192).for_each(|v| *v = v.clamp(0.0, 1.0));
        }
        let opaque = cover.data.par_iter().with_min_len(8192).all(|v| *v >= 1.0);
        Frame { rgb: out, alpha: (!opaque).then_some(cover) }
    }

    fn correct_light(&self, frame: &mut Frame) {
        let (w, h) = (self.w, self.h);
        let r = half_diagonal(w, h) as f32;
        let (cx, cy) = ((w as f32 - 1.0) / 2.0, (h as f32 - 1.0) / 2.0);
        let (stops, power) = self.falloff;
        // The gain depends only on the radius, so a table is sufficient.
        let gain: Vec<f32> = (0..=1025)
            .map(|i| {
                let r = i as f32 / 1024.0;
                (stops * r.powf(power)).exp2() * self.lens.light((r * r) as f64) as f32
            })
            .collect();
        for p in &mut frame.rgb {
            p.rows_mut(|y, row| {
                let dy = (y as f32 - cy) / r;
                for (x, v) in row.iter_mut().enumerate() {
                    let dx = (x as f32 - cx) / r;
                    let t = (dx * dx + dy * dy).sqrt().min(1.0) * 1024.0;
                    let i = t as usize;
                    *v *= gain[i] + (gain[i + 1] - gain[i]) * (t - i as f32);
                }
            });
        }
    }
}

fn multiply(p: &mut Plane, k: &Plane) {
    p.data.par_iter_mut().zip(&k.data).with_min_len(8192).for_each(|(v, k)| *v *= k);
}

/// The transform from the image without lens errors to the output.
fn forward_transform(p: &DevelopParams, upright: &Mat3, focal: f64, w: usize, h: usize) -> Mat3 {
    let slider = |v: f32| v as f64 / 100.0;
    let camera = |r: &Mat3| Mat3::diag(focal, focal, 1.0).mul(r).mul(&Mat3::diag(1.0 / focal, 1.0 / focal, 1.0));
    // A negative value makes the top of the image wider, as for a building seen from below.
    let tilt = Mat3::rotation([-slider(p.transform_vertical) * 0.5, 0.0, 0.0]);
    let turn = Mat3::rotation([0.0, -slider(p.transform_horizontal) * 0.5, 0.0]);
    let rotation = turn.mul(&tilt).mul(upright);
    let mut m = Mat3::IDENTITY;
    if rotation != Mat3::IDENTITY {
        m = camera(&rotation);
        // The center of the image stays at its place and keeps its size.
        if let Some((x, y)) = m.map(0.0, 0.0) {
            let e = 1e-5;
            if let (Some(a), Some(b)) = (m.map(e, 0.0), m.map(0.0, e)) {
                let det = ((a.0 - x) * (b.1 - y) - (a.1 - y) * (b.0 - x)) / (e * e);
                let k = 1.0 / det.abs().sqrt().clamp(0.05, 20.0);
                m = Mat3::diag(k, k, 1.0).mul(&Mat3::translation(-x, -y)).mul(&m);
            }
        }
    }
    let r = half_diagonal(w, h);
    let aspect = 2.0f64.powf(slider(p.transform_aspect) * 0.5);
    let k = p.transform_scale as f64 / 100.0;
    let more = Mat3::translation(slider(p.transform_x) * w as f64 / r, slider(p.transform_y) * h as f64 / r)
        .mul(&Mat3::rotation([0.0, 0.0, (p.transform_rotate as f64).to_radians()]))
        .mul(&Mat3::diag(k / aspect, k * aspect, 1.0));
    if more == Mat3::IDENTITY { m } else { more.mul(&m) }
}

/// Finds the size difference of the red and blue images: `c0 + c1 r^2` for each channel.
///
/// Small areas with strong edges give the radial shift between the green channel and the other
/// channel with the largest correlation. A robust fit then finds the two values.
pub fn estimate_ca(rgb: &[Plane; 3]) -> [[f64; 2]; 2] {
    const HALF: isize = 20;
    let (w, h) = (rgb[0].w, rgb[0].h);
    let r = half_diagonal(w, h) as f32;
    let (cx, cy) = ((w as f32 - 1.0) / 2.0, (h as f32 - 1.0) / 2.0);
    if w < 160 || h < 160 {
        return [[0.0; 2]; 2];
    }
    let t = Transfer::get();
    let enc: Vec<Plane> = rgb.iter().map(|p| p.map(|v| t.encode(v))).collect();
    // The strongest radial gradient of each area on a grid.
    let step = (w.max(h) / 40).max(24);
    let margin = HALF as usize + 8;
    let centers: Vec<(usize, usize)> =
        (margin..h - margin).step_by(step).flat_map(|y| (margin..w - margin).step_by(step).map(move |x| (x, y))).collect();
    let mut tiles: Vec<(f32, usize, usize, f32, f32, f32)> = centers
        .par_iter()
        .filter_map(|&(x, y)| {
            let (dx, dy) = (x as f32 - cx, y as f32 - cy);
            let d = (dx * dx + dy * dy).sqrt();
            if d < r * 0.2 {
                return None;
            }
            let (ux, uy) = (dx / d, dy / d);
            let mut e = 0.0;
            for v in (-HALF..HALF).step_by(2) {
                for u in (-HALF..HALF).step_by(2) {
                    let (a, b) = ((x as isize + u) as usize, (y as isize + v) as usize);
                    let g = &enc[1];
                    e += ((g.at(a + 1, b) - g.at(a - 1, b)) * ux + (g.at(a, b + 1) - g.at(a, b - 1)) * uy).powi(2);
                }
            }
            Some((e, x, y, d / r, ux, uy))
        })
        .collect();
    tiles.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.2, a.1).cmp(&(b.2, b.1))));
    tiles.truncate(240);
    tiles.retain(|t| t.0 > 0.02);
    let shift = |channel: usize| -> [f64; 2] {
        let c = &enc[channel];
        // Radius, shift in pixels, weight.
        let found: Vec<(f64, f64, f64)> = tiles
            .par_iter()
            .filter_map(|&(_, x, y, radius, ux, uy)| {
                let correlation = |d: f32| {
                    let (mut n, mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
                    for v in (-HALF..HALF).step_by(2) {
                        for u in -HALF..HALF {
                            let (a, b) = (x as isize + u, y as isize + v);
                            let g = enc[1].at(a as usize, b as usize) as f64;
                            let [o] = sample(&[c], a as f32 + d * ux, b as f32 + d * uy);
                            let o = o as f64;
                            n += 1.0;
                            sa += g;
                            sb += o;
                            saa += g * g;
                            sbb += o * o;
                            sab += g * o;
                        }
                    }
                    let (va, vb) = (saa - sa * sa / n, sbb - sb * sb / n);
                    if va <= 1e-9 || vb <= 1e-9 { 0.0 } else { (sab - sa * sb / n) / (va * vb).sqrt() }
                };
                let coarse: Vec<f64> = (-12..=12).map(|i| correlation(i as f32 * 0.5)).collect();
                let i = (0..coarse.len()).max_by(|&a, &b| coarse[a].total_cmp(&coarse[b]))?;
                if i == 0 || i == coarse.len() - 1 || coarse[i] < 0.85 {
                    return None;
                }
                let (a, b, c) = (coarse[i - 1], coarse[i], coarse[i + 1]);
                let bend = a - 2.0 * b + c;
                if bend > -1e-5 {
                    return None;
                }
                let d = (i as f64 - 12.0 + 0.5 * (a - c) / bend) * 0.5;
                Some((radius as f64, d, b * b * (-bend).sqrt()))
            })
            .collect();
        if found.len() < 8 {
            return [0.0; 2];
        }
        // d = R r (c0 + c1 r^2), with weights that remove outliers.
        let mut fit = [0.0f64; 2];
        let mut limit = 3.0f64;
        for _ in 0..8 {
            let (mut a, mut b) = ([0.0f64; 3], [0.0f64; 2]);
            for &(q, d, w0) in &found {
                let (u, v) = (r as f64 * q, r as f64 * q * q * q);
                let e = (d - u * fit[0] - v * fit[1]) / limit;
                let w = if e.abs() < 1.0 { w0 * (1.0 - e * e).powi(2) } else { 0.0 };
                a[0] += w * u * u;
                a[1] += w * u * v;
                a[2] += w * v * v;
                b[0] += w * u * d;
                b[1] += w * v * d;
            }
            // A small weight for the second value keeps the fit stable with few tiles.
            a[2] += 0.02 * a[0] + 1e-9;
            let det = a[0] * a[2] - a[1] * a[1];
            if det <= 1e-12 {
                return [0.0; 2];
            }
            fit = [(b[0] * a[2] - b[1] * a[1]) / det, (a[0] * b[1] - a[1] * b[0]) / det];
            limit = (limit * 0.6).max(0.3);
        }
        fit.map(|v| v.clamp(-0.02, 0.02))
    };
    [shift(0), shift(2)]
}

/// The strength of the vignette effect for each pixel, 0..1.
///
/// `midpoint`, `roundness` and `feather` are the sliders. The shape is an ellipse with the
/// proportions of the image. A negative roundness makes a rounded rectangle, a positive
/// roundness makes a circle.
#[derive(Clone, Copy, Debug)]
pub struct VignetteShape {
    cx: f32,
    cy: f32,
    ax: f32,
    ay: f32,
    power: f32,
    inner: f32,
    outer: f32,
}

impl VignetteShape {
    pub fn new(p: &DevelopParams, w: usize, h: usize) -> Self {
        let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
        let round = p.vignette_roundness / 100.0;
        // A circle has the radius of the corner distance on both axes.
        let circle = (hw * hw + hh * hh).sqrt() / std::f32::consts::SQRT_2;
        let t = round.max(0.0);
        let (ax, ay) = (hw + (circle - hw) * t, hh + (circle - hh) * t);
        let power = 2.0 + 10.0 * (-round).max(0.0).powi(2);
        let mid = 0.35 + 1.0 * p.vignette_midpoint / 100.0;
        let soft = 0.01 + 0.85 * p.vignette_feather / 100.0;
        Self { cx: hw - 0.5, cy: hh - 0.5, ax, ay, power, inner: mid - soft, outer: mid + soft }
    }

    #[inline(always)]
    pub fn at(&self, x: f32, y: f32) -> f32 {
        let (u, v) = (((x - self.cx) / self.ax).abs(), ((y - self.cy) / self.ay).abs());
        let d = if self.power == 2.0 { (u * u + v * v).sqrt() } else { (u.powf(self.power) + v.powf(self.power)).powf(1.0 / self.power) };
        smoothstep(self.inner, self.outer, d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::photo::linalg::Rng;

    fn frame(w: usize, h: usize, f: impl Fn(f32, f32) -> f32 + Sync) -> Frame {
        let p = Plane::from_fn(w, h, |x, y| f(x as f32, y as f32));
        Frame { rgb: [p.clone(), p.clone(), p], alpha: None }
    }

    fn geometry(v: serde_json::Value, f: &Frame) -> Geometry {
        Geometry::new(&DevelopParams::from_json(&v).unwrap().0, None, f, None)
    }

    #[test]
    fn neutral_sliders_move_nothing() {
        let f = frame(40, 30, |x, y| x * 0.01 + y * 0.02);
        let g = geometry(serde_json::json!({}), &f);
        assert!(!g.moves_pixels() && !g.changes_light());
        assert_eq!(g.apply(f.clone()).rgb, f.rgb);
    }

    #[test]
    fn the_transform_sliders_have_the_documented_direction() {
        let f = frame(200, 100, |_, _| 0.5);
        let at = |v: serde_json::Value, x: f64, y: f64| geometry(v, &f).output_position(x, y).unwrap();
        // The left end of the top row moves to the left when the top becomes wider.
        assert!(at(serde_json::json!({"transformVertical": -50}), 20.0, 10.0).0 < 18.5);
        assert!(at(serde_json::json!({"transformVertical": 50}), 20.0, 10.0).0 > 22.0);
        let (x, y) = at(serde_json::json!({"transformScale": 150}), 149.5, 49.5);
        assert!((x - 174.5).abs() < 1e-6 && (y - 49.5).abs() < 1e-6);
        let (x, y) = at(serde_json::json!({"transformX": 10, "transformY": -20}), 99.5, 49.5);
        assert!((x - 119.5).abs() < 1e-6 && (y - 29.5).abs() < 1e-6);
        // A positive angle turns the image clockwise.
        let (_, y) = at(serde_json::json!({"transformRotate": 10}), 149.5, 49.5);
        assert!(y > 55.0);
        let (x, _) = at(serde_json::json!({"transformAspect": 100}), 149.5, 49.5);
        assert!(x < 145.0);
        // The two directions are reverse functions.
        let g = geometry(serde_json::json!({"transformVertical": -30, "transformRotate": 4, "lensDistortion": 40}), &f);
        let (a, b) = g.source_position(33.0, 71.0).unwrap();
        let (x, y) = g.output_position(a, b).unwrap();
        assert!((x - 33.0).abs() < 1e-5 && (y - 71.0).abs() < 1e-5);
    }

    #[test]
    fn a_rotation_makes_transparent_corners_and_fill_frame_removes_them() {
        let f = frame(160, 120, |x, y| 0.3 + x * 0.001 + y * 0.002);
        let o = geometry(serde_json::json!({"transformRotate": 7}), &f).apply(f.clone());
        let a = o.alpha.unwrap();
        assert!(a.at(0, 0) == 0.0 && a.at(80, 60) == 1.0);
        let o = geometry(serde_json::json!({"transformRotate": 7, "fillFrame": true}), &f).apply(f.clone());
        assert!(o.alpha.is_none_or(|a| a.data.iter().all(|v| *v > 0.99)));
        // The center does not move.
        assert!((o.rgb[0].at(80, 60) - f.rgb[0].at(80, 60)).abs() < 2e-3);
    }

    #[test]
    fn the_distortion_slider_corrects_a_barrel_image() {
        // A straight line at y = 30 that a barrel lens bends towards the corners.
        let (w, h) = (300usize, 200usize);
        let lens = LensProfile { distortion: [-0.12, 0.0, 0.0], ..Default::default() };
        let r = half_diagonal(w, h);
        let f = frame(w, h, |x, y| {
            let (u, v) = lens.corrected((x as f64 - 149.5) / r, (y as f64 - 99.5) / r).unwrap_or((9.0, 9.0));
            let _ = u;
            (-((v * r + 99.5 - 30.0) as f32).powi(2) / 8.0).exp()
        });
        let place = |f: &Frame, x: usize| {
            let (mut s, mut m) = (0.0, 0.0);
            for y in 0..70 {
                let v = f.rgb[1].at(x, y);
                s += v * y as f32;
                m += v;
            }
            s / m
        };
        assert!((place(&f, 5) - place(&f, 150)).abs() > 1.5);
        let o = geometry(serde_json::json!({"lensDistortion": 40}), &f).apply(f);
        assert!((place(&o, 5) - 30.0).abs() < 0.1 && (place(&o, 150) - 30.0).abs() < 0.1, "{} {}", place(&o, 5), place(&o, 150));
        assert!(o.alpha.is_none(), "a barrel correction fills the frame");
    }

    #[test]
    fn the_automatic_function_finds_the_chromatic_aberration() {
        let (w, h) = (500usize, 400usize);
        let r = half_diagonal(w, h);
        let mut rng = Rng::new(7);
        let spots: Vec<(f32, f32, f32)> =
            (0..160).map(|_| (rng.unit() as f32 * w as f32, rng.unit() as f32 * h as f32, 6.0 + rng.unit() as f32 * 14.0)).collect();
        let scene = |x: f32, y: f32| {
            let mut v = 0.12f32;
            for (a, b, s) in &spots {
                let d = ((x - a).powi(2) + (y - b).powi(2)).sqrt() - s;
                v += 0.25 * (0.5 - d * 0.5).clamp(0.0, 1.0);
            }
            v.min(1.0)
        };
        let (red, blue) = (0.006f32, -0.004f32);
        // The red image is larger, so the red channel shows a scene point farther outside.
        let channel = |k: f32| {
            Plane::from_fn(w, h, |x, y| {
                let (dx, dy) = (x as f32 - 249.5, y as f32 - 199.5);
                scene(249.5 + dx / (1.0 + k), 199.5 + dy / (1.0 + k))
            })
        };
        let f = Frame { rgb: [channel(red), channel(0.0), channel(blue)], alpha: None };
        let [cr, cb] = estimate_ca(&f.rgb);
        for q in [0.5f64, 0.9] {
            let err = |c: [f64; 2], k: f32| ((c[0] + c[1] * q * q - k as f64) * q * r).abs();
            assert!(err(cr, red) < 0.15 && err(cb, blue) < 0.15, "{cr:?} {cb:?}");
        }
        let o = geometry(serde_json::json!({"removeCa": true}), &f).apply(f.clone());
        let fringe = |f: &Frame| f.rgb[0].zip(&f.rgb[1], |a, b| (a - b).abs()).mean();
        assert!(fringe(&o) < fringe(&f) * 0.3, "{} {}", fringe(&f), fringe(&o));
        // An image without errors gets no correction.
        let g = Frame { rgb: [channel(0.0), channel(0.0), channel(0.0)], alpha: None };
        assert!(estimate_ca(&g.rgb).iter().flatten().all(|v| v.abs() < 2e-4));
    }

    #[test]
    fn the_vignetting_slider_lights_the_corners() {
        let f = frame(100, 80, |_, _| 0.2);
        let o = geometry(serde_json::json!({"lensVignette": 100}), &f).apply(f);
        assert!(o.rgb[0].at(0, 0) > 0.5 && (o.rgb[0].at(50, 40) - 0.2).abs() < 1e-3);
    }

    #[test]
    fn the_vignette_shape_follows_its_sliders() {
        let shape = |v: serde_json::Value| VignetteShape::new(&DevelopParams::from_json(&v).unwrap().0, 200, 100);
        let s = shape(serde_json::json!({}));
        assert!(s.at(99.5, 49.5) == 0.0 && s.at(0.0, 0.0) > 0.8);
        // The rectangle keeps the middle of the sides equal to an ellipse, but opens the corners.
        let (e, q) =
            (shape(serde_json::json!({"vignetteFeather": 20})), shape(serde_json::json!({"vignetteFeather": 20, "vignetteRoundness": -100})));
        assert!(q.at(25.0, 12.0) < e.at(25.0, 12.0));
        // The circle treats the two directions equally.
        let c = shape(serde_json::json!({"vignetteRoundness": 100}));
        assert!((c.at(99.5 + 45.0, 49.5) - c.at(99.5, 49.5 + 45.0)).abs() < 1e-5);
    }
}
