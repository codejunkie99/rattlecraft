//! The renderer of the Camera Raw filter.
//!
//! Order of the steps: geometry, masks, noise reduction, white balance and calibration, dehaze,
//! tone, curves, color, vignette, then sharpening and grain on the encoded image.

use rayon::prelude::*;

use super::color::{BLOCK, ColorLines, ColorOps, Line, calibration, fit_gamut, wheel_vector, white_balance, white_balance_stops};
use super::detail::{NoiseSettings, SharpenSettings, fringe_edges, reduce_noise, sharpen_signal};
use super::masks::{LocalAdjust, rasterize};
use super::optics::{Geometry, VignetteShape};
use super::params::{DevelopParams, VignetteStyle};
use super::tone::{BLACK_OFFSET, ZoneAmounts, Zones, channel_curves, contrast, contrast_k, master_curve, shoulder, shoulder_q, toe};
use crate::rt_core::raster::Surface;
use crate::studio5::deep::DeepBuffer;
use crate::studio5::photo::color::{DECODE8, SPACES, Transfer, lms_to_oklab, mul3, oklab_to_lms, srgb_decode, srgb_encode};
use crate::studio5::photo::fastmath::{UnitLut, exp2, log2, smoothstep};
use crate::studio5::photo::lens::LensProfile;
use crate::studio5::photo::linalg::Mat3;
use crate::studio5::photo::plane::{Plane, extreme, gaussian, gaussian_kernel, guided, guided_self, shrink};
use crate::studio5::photo::warp::rows_of;

/// An image in linear light with the working primaries.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    pub rgb: [Plane; 3],
    /// Straight alpha. `None` means that all pixels are opaque.
    pub alpha: Option<Plane>,
}

impl Frame {
    pub fn w(&self) -> usize {
        self.rgb[0].w
    }

    pub fn h(&self) -> usize {
        self.rgb[0].h
    }

    /// The luminance with the sRGB transfer curve, 0..1.
    pub fn encoded_luminance(&self) -> Plane {
        let (t, l) = (Transfer::get(), SPACES.luma);
        let mut out = Plane::new(self.w(), self.h(), 0.0);
        out.rows_mut(|y, row| {
            let (r, g, b) = (self.rgb[0].row(y), self.rgb[1].row(y), self.rgb[2].row(y));
            for (x, o) in row.iter_mut().enumerate() {
                *o = t.encode(l[0] * r[x] + l[1] * g[x] + l[2] * b[x]);
            }
        });
        out
    }

    /// Decodes an 8-bit surface.
    pub fn from_surface(s: &Surface) -> Self {
        let (w, h) = (s.w as usize, s.h as usize);
        let (t, m) = (&*DECODE8, SPACES.srgb_to_work);
        Self::build(w, h, |i| {
            let p = &s.data[i * 4..i * 4 + 4];
            (mul3(&m, [t[p[0] as usize], t[p[1] as usize], t[p[2] as usize]]), p[3] as f32 / 255.0)
        })
    }

    /// Converts a deep buffer. `linear` is true for 32-bit documents, which store linear light.
    pub fn from_deep(b: &DeepBuffer, linear: bool) -> Self {
        let m = SPACES.srgb_to_work;
        let t = Transfer::get();
        Self::build(b.w as usize, b.h as usize, |i| {
            let p = &b.rgba[i * 4..i * 4 + 4];
            let f = |v: f32| {
                let v = if v.is_finite() { v } else { 0.0 };
                if linear {
                    v.clamp(-1e6, 1e6)
                } else if (0.0..=1.0).contains(&v) {
                    t.decode(v)
                } else {
                    srgb_decode(v.clamp(0.0, 16.0) as f64) as f32
                }
            };
            (mul3(&m, [f(p[0]), f(p[1]), f(p[2])]), if p[3].is_finite() { p[3].clamp(0.0, 1.0) } else { 0.0 })
        })
    }

    fn build(w: usize, h: usize, px: impl Fn(usize) -> ([f32; 3], f32) + Sync) -> Self {
        let mut p: [Plane; 4] = std::array::from_fn(|_| Plane::new(w, h, 0.0));
        rows_of(&mut p).into_par_iter().enumerate().for_each(|(y, [r, g, b, a])| {
            for x in 0..w {
                let (c, alpha) = px(y * w + x);
                (r[x], g[x], b[x], a[x]) = (c[0], c[1], c[2], alpha);
            }
        });
        let [r, g, b, a] = p;
        let opaque = a.data.par_iter().with_min_len(8192).all(|v| *v >= 1.0);
        Self { rgb: [r, g, b], alpha: (!opaque).then_some(a) }
    }

    /// The same image with another size. A smaller image contains the mean of the pixels.
    pub fn resized(&self, w: usize, h: usize) -> Self {
        let f = (self.w() / w.max(1)).min(self.h() / h.max(1)).max(1);
        let small = |p: &Plane| if f > 1 { shrink(p, f).resized(w, h) } else { p.resized(w, h) };
        Self { rgb: [small(&self.rgb[0]), small(&self.rgb[1]), small(&self.rgb[2])], alpha: self.alpha.as_ref().map(small) }
    }
}

/// What the renderer must know about the image.
#[derive(Clone, Copy, Debug)]
pub struct RenderOptions<'a> {
    /// Size of the image relative to the original. A preview has a value below 1.
    pub scale: f32,
    /// Sensor data: the renderer adds the base curve and keeps light above white for the
    /// highlights slider.
    pub raw: bool,
    /// Keeps light above white in the result, for 32-bit documents.
    pub hdr: bool,
    pub lens: Option<&'a LensProfile>,
    /// Focal length relative to the half diagonal, for the perspective corrections.
    pub focal: Option<f64>,
}

impl Default for RenderOptions<'_> {
    fn default() -> Self {
        Self { scale: 1.0, raw: false, hdr: false, lens: None, focal: None }
    }
}

/// The local masks of an image with their adjustments.
struct Locals {
    masks: Vec<(Plane, LocalAdjust)>,
}

impl Locals {
    fn any(&self, get: impl Fn(&LocalAdjust) -> f32) -> bool {
        self.masks.iter().any(|(_, a)| get(a) != 0.0)
    }

    /// Adds the value of each mask to a block that starts at (x, y).
    fn add(&self, x: usize, y: usize, n: usize, out: &mut Line, get: impl Fn(&LocalAdjust) -> f32) {
        for (m, a) in &self.masks {
            let v = get(a);
            if v != 0.0 {
                for (o, m) in out[..n].iter_mut().zip(&m.row(y)[x..x + n]) {
                    *o += m * v;
                }
            }
        }
    }

    fn plane(&self, w: usize, h: usize, global: f32, get: impl Fn(&LocalAdjust) -> f32 + Sync) -> Plane {
        let mut p = Plane::new(w, h, global);
        for (m, a) in &self.masks {
            let v = get(a);
            if v != 0.0 {
                p.data.par_iter_mut().zip(&m.data).with_min_len(8192).for_each(|(o, m)| *o += m * v);
            }
        }
        p
    }
}

/// Removes noise when the sliders or a mask ask for it.
fn noise_step(f: &mut Frame, p: &DevelopParams, locals: &Locals, o: &RenderOptions) {
    let local = locals.any(|a| a.noise);
    if p.noise_luminance <= 0.0 && p.noise_color <= 0.0 && !local {
        return;
    }
    let s = NoiseSettings {
        luminance: p.noise_luminance,
        detail: p.noise_detail,
        contrast: p.noise_contrast,
        color: p.noise_color,
        color_detail: p.noise_color_detail,
    };
    let plane = local.then(|| {
        let mut n = locals.plane(f.w(), f.h(), p.noise_luminance, |a| a.noise);
        n.data.iter_mut().for_each(|v| *v = v.min(100.0));
        n
    });
    reduce_noise(&mut f.rgb, &s, o.scale, plane.as_ref());
}

/// White balance and calibration.
fn matrix_step(f: &mut Frame, p: &DevelopParams, locals: &Locals) {
    let m = calibration(p).mul(&white_balance(p.temperature, p.tint));
    let local = locals.any(|a| a.temperature) || locals.any(|a| a.tint);
    if m == Mat3::IDENTITY && !local {
        return;
    }
    let k = m.as_f32();
    let (kt, kn) = (white_balance_stops(100.0, 0.0), white_balance_stops(0.0, 100.0));
    let w = f.w();
    rows_of(&mut f.rgb).into_par_iter().enumerate().for_each(|(y, [r, g, b])| {
        for ((r, g), b) in r.iter_mut().zip(g.iter_mut()).zip(b.iter_mut()) {
            let v = mul3(&k, [*r, *g, *b]);
            (*r, *g, *b) = (v[0].max(0.0), v[1].max(0.0), v[2].max(0.0));
        }
        if local {
            for x0 in (0..w).step_by(BLOCK) {
                let n = BLOCK.min(w - x0);
                let (mut t, mut u) = ([0.0; BLOCK], [0.0; BLOCK]);
                locals.add(x0, y, n, &mut t, |a| a.temperature / 100.0);
                locals.add(x0, y, n, &mut u, |a| a.tint / 100.0);
                for (c, row) in [&mut *r, &mut *g, &mut *b].into_iter().enumerate() {
                    for (i, v) in row[x0..x0 + n].iter_mut().enumerate() {
                        *v *= exp2(t[i] * kt[c] + u[i] * kn[c]);
                    }
                }
            }
        }
    });
}

/// The haze in an image: its color and its thickness for each pixel, 0..1.
struct Haze {
    air: [f32; 3],
    map: Plane,
}

/// Estimates haze with the dark channel. In a clear image, each area contains a dark pixel in at
/// least one channel. Haze adds light to all channels, so the smallest value shows its thickness.
fn find_haze(f: &Frame) -> Haze {
    let (w, h) = (f.w(), f.h());
    let sub = w.max(h).div_ceil(480).max(1);
    let small: [Plane; 3] = std::array::from_fn(|k| shrink(&f.rgb[k], sub));
    let (sw, sh) = (small[0].w, small[0].h);
    let low = Plane::from_fn(sw, sh, |x, y| small[0].at(x, y).min(small[1].at(x, y)).min(small[2].at(x, y)));
    let r = (sw.max(sh) / 70).max(2);
    let dark = extreme(&low, r, false);
    // The haziest areas show the color of the haze itself.
    let limit = dark.percentile(0.99);
    let (mut sum, mut n) = ([0.0f64; 3], 0.0f64);
    for i in 0..dark.data.len() {
        if dark.data[i] >= limit {
            (0..3).for_each(|k| sum[k] += small[k].data[i] as f64);
            n += 1.0;
        }
    }
    let mean = sum.map(|v| (v / n.max(1.0)) as f32);
    let l = SPACES.luma;
    let y = (l[0] * mean[0] + l[1] * mean[1] + l[2] * mean[2]).max(1e-4);
    // Haze is bright. A dark image without haze must not get a dark haze color.
    let level = y.max(0.45);
    let air = mean.map(|v| (level * (0.4 + 0.6 * v / y)).clamp(0.2, 4.0));
    let thick = Plane::from_fn(sw, sh, |x, y| (0..3).map(|k| small[k].at(x, y) / air[k]).fold(f32::MAX, f32::min));
    let thick = extreme(&thick, r, false).map(|v| v.clamp(0.0, 1.0));
    // The guided filter moves the edges of the map to the edges of the image.
    let guide = Plane::from_fn(sw, sh, |x, y| (l[0] * small[0].at(x, y) + l[1] * small[1].at(x, y) + l[2] * small[2].at(x, y)).min(2.0).sqrt());
    let smooth = guided(&guide, &thick, r * 4, 2e-3, 2.min(r));
    Haze { air, map: smooth.resized(w, h) }
}

fn dehaze_step(f: &mut Frame, p: &DevelopParams, locals: &Locals) {
    let local = locals.any(|a| a.dehaze);
    if p.dehaze == 0.0 && !local {
        return;
    }
    let haze = find_haze(f);
    let (w, air) = (f.w(), haze.air);
    let l = SPACES.luma;
    let gray = l[0] * air[0] + l[1] * air[1] + l[2] * air[2];
    rows_of(&mut f.rgb).into_par_iter().enumerate().for_each(|(y, mut rows)| {
        let map = haze.map.row(y);
        for x0 in (0..w).step_by(BLOCK) {
            let n = BLOCK.min(w - x0);
            let mut d = [p.dehaze / 100.0; BLOCK];
            if local {
                locals.add(x0, y, n, &mut d, |a| a.dehaze / 100.0);
            }
            for i in 0..n {
                let (k, m) = (d[i].clamp(-1.0, 1.0), map[x0 + i].clamp(0.0, 1.0));
                if k >= 0.0 {
                    let t = (1.0 - 0.92 * k * m).max(0.12);
                    // Less haze also means less light. A small gain keeps the brightness natural.
                    let gain = 1.0 + 0.25 * k * m;
                    for (c, a) in air.iter().enumerate() {
                        let v = &mut rows[c][x0 + i];
                        *v = ((*v - a) / t + a).max(0.0) * gain;
                    }
                } else {
                    let t = 1.0 + k * (0.3 + 0.45 * m);
                    for row in rows.iter_mut() {
                        let v = &mut row[x0 + i];
                        *v = *v * t + gray.min(0.85) * (1.0 - t);
                    }
                }
            }
        }
    });
}

/// Brightness maps for the tone functions, in stops relative to white.
struct Maps {
    lum: Plane,
    /// The brightness without the local detail.
    base: Plane,
    texture: Option<Plane>,
}

fn build_maps(f: &Frame, texture: bool, scale: f32) -> Maps {
    let l = SPACES.luma;
    let mut lum = Plane::new(f.w(), f.h(), 0.0);
    lum.rows_mut(|y, row| {
        let (r, g, b) = (f.rgb[0].row(y), f.rgb[1].row(y), f.rgb[2].row(y));
        for (((o, r), g), b) in row.iter_mut().zip(r).zip(g).zip(b) {
            *o = log2((l[0] * r + l[1] * g + l[2] * b).max(0.0) + BLACK_OFFSET);
        }
    });
    let r = ((f.w().max(f.h()) as f32 * 0.015).round() as usize).max(2);
    let (base, texture) = rayon::join(
        || guided_self(&lum, r, 0.6, (r / 6).clamp(1, 8)),
        || {
            texture.then(|| {
                let (a, b) = rayon::join(|| gaussian(&lum, (0.7 * scale).max(0.3)), || gaussian(&lum, (3.6 * scale).max(0.8)));
                a.zip(&b, |a, b| a - b)
            })
        },
    );
    Maps { lum, base, texture }
}

/// The tone and color functions for one set of parameters.
struct Look<'a> {
    p: &'a DevelopParams,
    locals: &'a Locals,
    zones: Zones,
    local_zones: bool,
    /// Brightest light of the image before the exposure.
    peak: f32,
    master: Option<UnitLut>,
    channels: Option<[UnitLut; 3]>,
    color: ColorOps,
    overlay: Vec<[f32; 2]>,
    vignette: Option<VignetteShape>,
    hdr: bool,
    tone: bool,
}

impl<'a> Look<'a> {
    fn new(p: &'a DevelopParams, locals: &'a Locals, f: &Frame, o: &RenderOptions) -> Self {
        let zones: ZoneAmounts = [p.highlights, p.shadows, p.whites, p.blacks].map(|v| v / 100.0);
        let local_zones = locals.any(|a| a.highlights) || locals.any(|a| a.shadows) || locals.any(|a| a.whites) || locals.any(|a| a.blacks);
        // A few very bright pixels must not make the complete image darker.
        let peak = if o.raw || o.hdr {
            let v: Vec<f32> = f.rgb.iter().map(|p| p.percentile(0.999)).collect();
            v.iter().fold(1.0f32, |a, b| a.max(*b)).min(16.0)
        } else {
            1.0
        };
        let master = master_curve(p, o.raw);
        let light = p.exposure != 0.0
            || locals.any(|a| a.exposure)
            || peak > 1.0
            || (p.vignette_amount > 0.0 && p.vignette_style == VignetteStyle::HighlightPriority);
        let tone =
            master.is_some() || p.contrast != 0.0 || locals.any(|a| a.contrast) || p.blacks < 0.0 || locals.any(|a| a.blacks) || (light && !o.hdr);
        Self {
            zones: Zones::new(zones, peak.log2()),
            local_zones,
            peak,
            master,
            channels: channel_curves(p),
            color: ColorOps::new(p),
            overlay: locals.masks.iter().map(|(_, a)| wheel_vector(a.color_hue, a.color_saturation)).collect(),
            vignette: (p.vignette_amount != 0.0).then(|| VignetteShape::new(p, f.w(), f.h())),
            p,
            locals,
            hdr: o.hdr,
            tone,
        }
    }

    fn needs_maps(&self) -> bool {
        self.zones.active
            || self.local_zones
            || self.p.clarity != 0.0
            || self.p.texture != 0.0
            || self.locals.any(|a| a.clarity)
            || self.locals.any(|a| a.texture)
    }

    /// The change of the light by the vignette in stops.
    fn vignette_stops(&self, style: VignetteStyle, x0: usize, y: usize, n: usize) -> Option<Line> {
        let s = self.vignette.as_ref().filter(|_| self.p.vignette_style == style)?;
        let a = self.p.vignette_amount / 100.0;
        let k = if a < 0.0 { 3.6 * a } else { 2.0 * a };
        let mut out = [0.0; BLOCK];
        for (i, v) in out[..n].iter_mut().enumerate() {
            *v = k * s.at((x0 + i) as f32, y as f32);
        }
        Some(out)
    }

    /// Renders one row. The input is working light and the result is linear sRGB.
    fn row(&self, y: usize, rows: &mut [&mut [f32]; 3], maps: Option<&Maps>, edges: Option<&Plane>) {
        let w = rows[0].len();
        let (p, locals) = (self.p, self.locals);
        let to_lms = SPACES.work_to_lms;
        let to_srgb = SPACES.work_to_srgb;
        let lms_to_srgb = lms_to_srgb();
        for x0 in (0..w).step_by(BLOCK) {
            let n = BLOCK.min(w - x0);
            let mut c = [[0.0f32; BLOCK]; 3];
            for (c, r) in c.iter_mut().zip(rows.iter()) {
                c[..n].copy_from_slice(&r[x0..x0 + n]);
            }
            let mut ev = [p.exposure; BLOCK];
            locals.add(x0, y, n, &mut ev, |a| a.exposure);
            let light = ev;
            if let Some(v) = self.vignette_stops(VignetteStyle::HighlightPriority, x0, y, n) {
                let keep = p.vignette_highlights / 100.0;
                for i in 0..n {
                    // Bright areas can keep their light, as in a real lens with strong highlights.
                    let top = c[0][i].max(c[1][i]).max(c[2][i]);
                    ev[i] += v[i] * (1.0 - keep * smoothstep(0.25, 1.0, top));
                }
            }
            if let Some(m) = maps {
                self.local_tone(x0, y, n, m, &mut ev);
            }
            for c in &mut c {
                for i in 0..BLOCK {
                    c[i] *= exp2(ev[i]);
                }
            }
            if self.tone {
                self.tone_block(x0, y, n, &light, &mut c);
            }
            if let Some(t) = &self.channels {
                for (c, t) in c.iter_mut().zip(t) {
                    for v in c.iter_mut() {
                        let u = v.max(0.0).sqrt();
                        let r = t.get(u) * u.max(1.0);
                        *v = r * r;
                    }
                }
            }
            if self.color.active() {
                let [mut l, mut a, mut b] = [[0.0f32; BLOCK]; 3];
                for i in 0..BLOCK {
                    let o = lms_to_oklab(mul3(&to_lms, [c[0][i], c[1][i], c[2][i]]));
                    (l[i], a[i], b[i]) = (o[0], o[1], o[2]);
                }
                let mut v = ColorLines::new();
                v.vibrance = [p.vibrance / 100.0; BLOCK];
                v.saturation = [p.saturation / 100.0; BLOCK];
                locals.add(x0, y, n, &mut v.vibrance, |a| a.vibrance / 100.0);
                locals.add(x0, y, n, &mut v.saturation, |a| a.saturation / 100.0);
                if self.color.local_hue {
                    locals.add(x0, y, n, &mut v.hue, |a| a.hue.to_radians());
                }
                if self.color.local_tint {
                    for ((m, _), t) in locals.masks.iter().zip(&self.overlay) {
                        for (i, m) in m.row(y)[x0..x0 + n].iter().enumerate() {
                            v.tint_a[i] += m * t[0];
                            v.tint_b[i] += m * t[1];
                        }
                    }
                }
                if let Some(e) = edges {
                    v.edge[..n].copy_from_slice(&e.row(y)[x0..x0 + n]);
                }
                self.color.apply(&mut l, &mut a, &mut b, &v);
                for i in 0..BLOCK {
                    let o = mul3(&lms_to_srgb, oklab_to_lms([l[i], a[i], b[i]]));
                    (c[0][i], c[1][i], c[2][i]) = (o[0], o[1], o[2]);
                }
            } else {
                for i in 0..BLOCK {
                    let o = mul3(&to_srgb, [c[0][i], c[1][i], c[2][i]]);
                    (c[0][i], c[1][i], c[2][i]) = (o[0], o[1], o[2]);
                }
            }
            if let Some(v) = self.vignette_stops(VignetteStyle::ColorPriority, x0, y, n) {
                let keep = p.vignette_highlights / 100.0;
                for i in 0..n {
                    let top = c[0][i].max(c[1][i]).max(c[2][i]);
                    let k = exp2(v[i] * (1.0 - keep * smoothstep(0.25, 1.0, top)));
                    c.iter_mut().for_each(|c| c[i] *= k);
                }
            }
            if self.hdr {
                for c in &mut c {
                    c.iter_mut().for_each(|v| *v = v.max(0.0));
                }
            } else {
                for i in 0..BLOCK {
                    (c[0][i], c[1][i], c[2][i]) = fit_gamut(c[0][i], c[1][i], c[2][i]);
                }
            }
            for (c, r) in c.iter().zip(rows.iter_mut()) {
                r[x0..x0 + n].copy_from_slice(&c[..n]);
            }
        }
    }

    /// Adds highlights, shadows, whites, blacks, clarity and texture to the stops of a block.
    fn local_tone(&self, x0: usize, y: usize, n: usize, m: &Maps, ev: &mut Line) {
        let (p, locals) = (self.p, self.locals);
        let (lum, base) = (&m.lum.row(y)[x0..x0 + n], &m.base.row(y)[x0..x0 + n]);
        let mut b = [0.0; BLOCK];
        for i in 0..n {
            b[i] = base[i] + ev[i];
        }
        let mut d = [0.0f32; BLOCK];
        if self.zones.active {
            for i in 0..n {
                d[i] = self.zones.global(b[i]);
            }
        }
        if self.local_zones {
            let mut z = [[0.0; BLOCK]; 4];
            let [hi, sh, wh, bl] = &mut z;
            locals.add(x0, y, n, hi, |a| a.highlights / 100.0);
            locals.add(x0, y, n, sh, |a| a.shadows / 100.0);
            locals.add(x0, y, n, wh, |a| a.whites / 100.0);
            locals.add(x0, y, n, bl, |a| a.blacks / 100.0);
            for i in 0..n {
                d[i] += self.zones.local(b[i], &[z[0][i], z[1][i], z[2][i], z[3][i]]);
            }
        }
        let mut c = [p.clarity / 100.0; BLOCK];
        locals.add(x0, y, n, &mut c, |a| a.clarity / 100.0);
        let mut t = [p.texture / 100.0; BLOCK];
        locals.add(x0, y, n, &mut t, |a| a.texture / 100.0);
        for i in 0..n {
            let v = b[i] + d[i];
            // The middle tones get the full effect. Noise in the dark parts and white areas do not.
            let mid = smoothstep(-9.0, -5.0, v) * (1.0 - 0.65 * smoothstep(-1.5, 0.0, v));
            let detail = lum[i] - base[i];
            // The limit keeps strong edges free of light lines.
            let soft = detail / (1.0 + 0.5 * detail.abs());
            let k = c[i].clamp(-1.0, 1.0);
            d[i] += k * soft * mid * if k > 0.0 { 1.1 } else { 0.8 };
        }
        if let Some(tex) = &m.texture {
            for (i, v) in tex.row(y)[x0..x0 + n].iter().enumerate() {
                let k = t[i].clamp(-1.0, 1.0);
                let dark = smoothstep(-9.0, -6.0, b[i]);
                d[i] += k * dark * v / (1.0 + 0.8 * v.abs()) * if k > 0.0 { 1.3 } else { 0.8 };
            }
        }
        for i in 0..n {
            ev[i] += d[i];
        }
    }

    /// Applies the tone curves to the largest and the smallest channel. The middle channel keeps
    /// its relative place between them, so the hue does not change.
    fn tone_block(&self, x0: usize, y: usize, n: usize, light: &Line, c: &mut [Line; 3]) {
        let (p, locals) = (self.p, self.locals);
        let mut k = [p.contrast / 100.0; BLOCK];
        locals.add(x0, y, n, &mut k, |a| a.contrast / 100.0);
        let mut t = [-p.blacks / 100.0; BLOCK];
        locals.add(x0, y, n, &mut t, |a| -a.blacks / 100.0);
        let [r, g, b] = c;
        let (mut hi, mut lo) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
        for i in 0..BLOCK {
            (r[i], g[i], b[i]) = (r[i].max(0.0), g[i].max(0.0), b[i].max(0.0));
            hi[i] = r[i].max(g[i]).max(b[i]);
            lo[i] = r[i].min(g[i]).min(b[i]);
            k[i] = contrast_k(k[i].clamp(-1.0, 1.0));
            t[i] = t[i].clamp(0.0, 1.0) * 0.02;
        }
        let (mut fh, mut fl) = (hi, lo);
        let black = p.blacks < 0.0 || locals.any(|a| a.blacks);
        for f in [&mut fh, &mut fl] {
            if black {
                for i in 0..BLOCK {
                    f[i] = toe(f[i], t[i]);
                }
            }
            if !self.hdr {
                for i in 0..BLOCK {
                    f[i] = shoulder(f[i], shoulder_q(self.peak * exp2(light[i])));
                }
            }
            for i in 0..BLOCK {
                f[i] = contrast(f[i].max(0.0).sqrt(), k[i]);
            }
            if let Some(m) = &self.master {
                for v in f.iter_mut() {
                    *v = m.get(*v) * v.max(1.0);
                }
            }
            for v in f.iter_mut() {
                *v *= *v;
            }
        }
        for i in 0..BLOCK {
            let s = (fh[i] - fl[i]) / (hi[i] - lo[i]).max(1e-9);
            r[i] = fl[i] + (r[i] - lo[i]) * s;
            g[i] = fl[i] + (g[i] - lo[i]) * s;
            b[i] = fl[i] + (b[i] - lo[i]) * s;
        }
    }
}

fn lms_to_srgb() -> [f32; 9] {
    static M: std::sync::LazyLock<[f32; 9]> = std::sync::LazyLock::new(|| {
        let f = |m: &[f32; 9]| Mat3(m.map(|v| v as f64));
        f(&SPACES.work_to_srgb).mul(&f(&SPACES.lms_to_work)).as_f32()
    });
    *M
}

/// Random values with the mean 0 and the standard deviation 1 that look like film grain.
/// `size` and `roughness` are the sliders.
fn grain(w: usize, h: usize, size: f32, roughness: f32, seed: u32, scale: f32) -> Plane {
    let white = |salt: u32| {
        Plane::from_fn(w, h, |x, y| {
            // An integer hash of the position gives the same grain on each computer.
            let mut v =
                (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_add(salt).wrapping_mul(0xC2B2_AE3D);
            v = (v ^ (v >> 15)).wrapping_mul(0x2C1B_3C6D);
            v = (v ^ (v >> 12)).wrapping_mul(0x297A_2D39);
            v ^= v >> 15;
            // The sum of four uniform numbers is almost a normal distribution.
            let s: u32 = (0..4).map(|i| v >> (8 * i) & 255).sum();
            (s as f32 - 510.0) / 147.8
        })
    };
    let blurred = |p: Plane, sigma: f32| {
        if sigma < 0.3 {
            return p;
        }
        let k = gaussian_kernel(sigma.min(6.0));
        let power: f32 = k[0] * k[0] + 2.0 * k[1..].iter().map(|v| v * v).sum::<f32>();
        // The blur makes the values smaller. The factor restores the standard deviation 1.
        let b = gaussian(&p, sigma.min(6.0));
        b.map(|v| v / power)
    };
    let sigma = 0.25 + 2.0 * (size / 100.0).powf(1.3);
    let fine = blurred(white(1), sigma * scale);
    let rough = roughness / 100.0;
    if rough == 0.0 {
        return fine;
    }
    let coarse = blurred(white(2), sigma * 2.6 * scale + 0.4);
    let (a, b) = ((1.0 - 0.45 * rough * rough).sqrt(), rough * 0.45f32.sqrt());
    fine.zip(&coarse, |f, c| a * f + b * c)
}

/// Sharpening, grain and the painted vignette. The input is linear sRGB. The output is encoded,
/// or linear for a 32-bit document.
fn finish(f: &mut Frame, p: &DevelopParams, locals: &Locals, o: &RenderOptions, vignette: Option<&VignetteShape>) {
    let (w, h) = (f.w(), f.h());
    let t = Transfer::get();
    let encode = move |v: f32| if v <= 1.0 { t.encode(v) } else { srgb_encode(v as f64) as f32 };
    let decode = move |v: f32| if v <= 1.0 { t.decode(v) } else { srgb_decode(v as f64) as f32 };
    let sharpen = p.sharpen_amount > 0.0 || locals.any(|a| a.sharpness);
    let paint = vignette.filter(|_| p.vignette_style == VignetteStyle::PaintOverlay);
    let effects = sharpen || p.grain_amount > 0.0 || paint.is_some();
    if o.hdr && !effects {
        return;
    }
    rows_of(&mut f.rgb).into_par_iter().for_each(|rows| {
        for v in rows.into_iter().flatten() {
            *v = encode(*v);
        }
    });
    if !effects {
        return;
    }
    let mut y = Plane::new(w, h, 0.0);
    y.rows_mut(|i, row| {
        let (r, g, b) = (f.rgb[0].row(i), f.rgb[1].row(i), f.rgb[2].row(i));
        for (x, v) in row.iter_mut().enumerate() {
            *v = 0.2126 * r[x] + 0.7152 * g[x] + 0.0722 * b[x];
        }
    });
    let signal = sharpen.then(|| {
        let s = SharpenSettings { radius: p.sharpen_radius * o.scale, detail: p.sharpen_detail, masking: p.sharpen_masking };
        // A preview has no fine detail, so the same strength would look too sharp.
        let k = o.scale.clamp(0.2, 1.0);
        let amount = locals.plane(w, h, p.sharpen_amount / 50.0, |a| a.sharpness / 50.0);
        sharpen_signal(&y, &s, |x, r| amount.at(x, r) * k)
    });
    let noise = (p.grain_amount > 0.0).then(|| grain(w, h, p.grain_size, p.grain_roughness, p.seed, o.scale));
    let (ga, va) = (p.grain_amount / 100.0 * 0.16, p.vignette_amount / 100.0);
    rows_of(&mut f.rgb).into_par_iter().enumerate().for_each(|(i, mut rows)| {
        let ys = y.row(i);
        for x in 0..w {
            let mut d = signal.as_ref().map_or(0.0, |s| s.at(x, i));
            if let Some(n) = &noise {
                // Film has the strongest grain in the middle tones.
                let v = ys[x].clamp(0.0, 1.0);
                d += ga * n.at(x, i) * (0.3 + 2.8 * v * (1.0 - v));
            }
            let mix = paint.map_or(0.0, |s| va * s.at(x as f32, i as f32));
            for row in rows.iter_mut() {
                let mut v = (row[x] + d).max(0.0);
                if mix != 0.0 {
                    v += (if mix > 0.0 { 1.0 } else { 0.0 } - v) * mix.abs();
                }
                row[x] = if o.hdr { decode(v) } else { v.min(1.0) };
            }
        }
    });
}

/// The result of the renderer.
pub struct Rendered {
    /// sRGB values: encoded 0..1, or linear light for `hdr`.
    pub frame: Frame,
    /// Number of lines that the upright function used.
    pub lines: usize,
}

/// Renders an image. The parameters must not contain automatic functions, see
/// [`super::auto::resolve`].
pub fn render(mut f: Frame, params: &DevelopParams, o: &RenderOptions) -> Rendered {
    let p = &params.canonical();
    let geometry = Geometry::new(p, o.lens, &f, o.focal);
    let lines = geometry.lines;
    f = geometry.apply(f);
    if f.w() == 0 || f.h() == 0 {
        return Rendered { frame: f, lines };
    }
    let locals = Locals {
        masks: p
            .masks
            .iter()
            .map(|m| {
                let mut plane = rasterize(m, &f.rgb);
                let k = m.amount / 100.0;
                plane.data.par_iter_mut().with_min_len(8192).for_each(|v| *v *= k);
                (plane, m.adjust)
            })
            .collect(),
    };
    noise_step(&mut f, p, &locals, o);
    matrix_step(&mut f, p, &locals);
    dehaze_step(&mut f, p, &locals);
    let look = Look::new(p, &locals, &f, o);
    let maps = look.needs_maps().then(|| build_maps(&f, p.texture != 0.0 || locals.any(|a| a.texture), o.scale));
    let edges = look.color.defringe.then(|| fringe_edges(&f.encoded_luminance(), o.scale));
    rows_of(&mut f.rgb).into_par_iter().enumerate().for_each(|(y, mut rows)| look.row(y, &mut rows, maps.as_ref(), edges.as_ref()));
    drop(maps);
    finish(&mut f, p, &locals, o, look.vignette.as_ref());
    Rendered { frame: f, lines }
}

impl Frame {
    /// Converts encoded sRGB planes to an 8-bit surface.
    pub fn to_surface(&self) -> Surface {
        let (w, h) = (self.w(), self.h());
        let mut data = vec![0u8; w * h * 4];
        data.par_chunks_mut((w * 4).max(1)).enumerate().for_each(|(y, row)| {
            let (r, g, b) = (self.rgb[0].row(y), self.rgb[1].row(y), self.rgb[2].row(y));
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                // The conversion to u8 limits the value and turns NaN into 0.
                let q = |v: f32| (v * 255.0 + 0.5) as u8;
                px[0] = q(r[x]);
                px[1] = q(g[x]);
                px[2] = q(b[x]);
                px[3] = self.alpha.as_ref().map_or(255, |a| q(a.at(x, y)));
            }
        });
        let mut s = Surface::blank(w as u32, h as u32);
        if s.data.len() == data.len() {
            s.data = data;
        }
        s
    }

    /// Converts sRGB planes to a deep buffer without a change of the values.
    pub fn to_deep(&self) -> DeepBuffer {
        let (w, h) = (self.w(), self.h());
        let mut data = vec![0.0f32; w * h * 4];
        data.par_chunks_mut((w * 4).max(1)).enumerate().for_each(|(y, row)| {
            let (r, g, b) = (self.rgb[0].row(y), self.rgb[1].row(y), self.rgb[2].row(y));
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                (px[0], px[1], px[2]) = (r[x], g[x], b[x]);
                px[3] = self.alpha.as_ref().map_or(1.0, |a| a.at(x, y));
            }
        });
        DeepBuffer { w: w as u32, h: h as u32, rgba: std::sync::Arc::new(data) }
    }
}
