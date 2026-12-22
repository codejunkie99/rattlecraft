//! Commands that work on a layer or on a region: frequency separation, dodge and burn layers,
//! skin smoothing, dust and line removal, whitening, and Content-Aware Move.

use rayon::prelude::*;
use serde_json::{Value, json};

use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::{AdjustmentParams, Layer, LayerKind};
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;
use crate::studio5::params::{ParamSpec, Unit};

use super::brush::{Sample, parse_points};
use super::canvas::{Bounds, CLEAR, Plane, Px, SAMPLE_NAMES, SampleFrom, layer_image, to_byte};
use super::clone::sampled;
use super::gradient::{from_oklab, to_oklab};
use super::heal::{DIFFUSION, SpotKind, check_size, heal_group, heal_spots, options, paint_plain, paint_result, read_offset, read_region, seamless};
use super::mix::{lerp, rgb};
use super::region::{Component, components, crop, distance_to, masked_blur, selection_on};
use super::stroke::{report, with_target};
use super::{read, specs};

// ---- Filters ----

/// Changes rows into columns. `w` is the length of a row.
fn turn<T: Copy + Send + Sync>(data: &[T], w: usize) -> Vec<T> {
    let h = data.len() / w;
    (0..data.len()).into_par_iter().map(|i| data[(i % h) * w + i / h]).collect()
}

/// Runs a filter on each row and then on each column.
fn both_ways<T: Copy + Send + Sync>(mut data: Vec<T>, w: usize, f: impl Fn(&mut [T]) + Sync) -> Vec<T> {
    let h = data.len() / w;
    data.par_chunks_mut(w).for_each(&f);
    let mut turned = turn(&data, w);
    turned.par_chunks_mut(h).for_each(&f);
    turn(&turned, h)
}

/// The radii of three running means that together have the variance of a Gauss curve.
fn box_radii(sigma: f32) -> [usize; 3] {
    let v = 12.0 * sigma * sigma;
    let mut low = (v / 3.0 + 1.0).sqrt().floor();
    if low % 2.0 == 0.0 {
        low -= 1.0;
    }
    let m = ((v - 3.0 * low * low - 12.0 * low - 9.0) / (-4.0 * low - 4.0)).round();
    std::array::from_fn(|i| {
        let size = if (i as f32) < m { low } else { low + 2.0 };
        ((size - 1.0) / 2.0) as usize
    })
}

/// A Gauss blur that uses only the cells with a weight. For a large `sigma` it uses three
/// running means, so the time does not depend on the radius.
fn blur(px: &[Px], weight: impl Fn(usize) -> f32 + Sync, w: usize, sigma: f32) -> Vec<Px> {
    if sigma < 6.0 || px.is_empty() {
        return masked_blur(px, weight, w, sigma);
    }
    let radii = box_radii(sigma);
    let data: Vec<Px> = px
        .par_iter()
        .enumerate()
        .map(|(i, p)| {
            let m = weight(i);
            [p[0] * m, p[1] * m, p[2] * m, m]
        })
        .collect();
    let mut out = both_ways(data, w, |line: &mut [Px]| {
        let n = line.len();
        let mut sum = vec![[0.0f64; 4]; n + 1];
        for r in radii {
            for i in 0..n {
                sum[i + 1] = std::array::from_fn(|c| sum[i][c] + line[i][c] as f64);
            }
            let k = 1.0 / (2 * r + 1) as f64;
            for (i, o) in line.iter_mut().enumerate() {
                let (a, b) = (i.saturating_sub(r), (i + r + 1).min(n));
                *o = std::array::from_fn(|c| ((sum[b][c] - sum[a][c]) * k) as f32);
            }
        }
    });
    out.par_iter_mut().for_each(|o| *o = if o[3] > 1e-6 { [o[0] / o[3], o[1] / o[3], o[2] / o[3], 1.0] } else { CLEAR });
    out
}

/// An edge-preserving blur: a guided filter with the picture as its own guide. Changes with a
/// contrast much below `edge` go away, and stronger edges stay.
fn smooth(px: &[Px], weight: impl Fn(usize) -> f32 + Sync, w: usize, sigma: f32, edge: f32) -> Vec<Px> {
    let mean = blur(px, &weight, w, sigma);
    let squares: Vec<Px> = px.par_iter().map(|p| p.map(|v| v * v)).collect();
    let squares = blur(&squares, &weight, w, sigma);
    let keep: Vec<f32> = mean
        .par_iter()
        .zip(&squares)
        .map(|(m, s)| {
            // One value for all channels keeps the colors together.
            let var = (0..3).map(|c| s[c] - m[c] * m[c]).fold(0.0, f32::max);
            var / (var + edge * edge)
        })
        .collect();
    let base: Vec<Px> = mean.par_iter().zip(&keep).map(|(m, k)| [m[0] * (1.0 - k), m[1] * (1.0 - k), m[2] * (1.0 - k), 1.0]).collect();
    let gain: Vec<Px> = keep.par_iter().map(|k| [*k, 0.0, 0.0, 1.0]).collect();
    let (base, gain) = (blur(&base, &weight, w, sigma), blur(&gain, &weight, w, sigma));
    px.par_iter()
        .enumerate()
        .map(|(i, p)| {
            let (b, k) = (base[i], gain[i][0]);
            [b[0] + k * p[0], b[1] + k * p[1], b[2] + k * p[2], p[3]]
        })
        .collect()
}

/// The median of each channel in a square window with the radius `r`. Transparent pixels do
/// not count.
fn median(px: &[Px], w: usize, r: usize) -> Vec<Px> {
    let bytes: Vec<[u8; 4]> = px.par_iter().map(|p| p.map(to_byte)).collect();
    let h = px.len() / w.max(1);
    let mut out = vec![CLEAR; px.len()];
    out.par_chunks_mut(w.max(1)).enumerate().for_each(|(y, row)| {
        // A histogram in two steps: 16 groups with 16 values.
        let mut fine = [[0u32; 256]; 3];
        let mut coarse = [[0u32; 16]; 3];
        let mut count = 0u32;
        let rows = y.saturating_sub(r)..(y + r + 1).min(h);
        let mut column = |x: usize, add: bool, fine: &mut [[u32; 256]; 3], coarse: &mut [[u32; 16]; 3]| {
            let d = if add { 1 } else { u32::MAX };
            for v in rows.clone() {
                let p = bytes[v * w + x];
                if p[3] > 0 {
                    count = count.wrapping_add(d);
                    for c in 0..3 {
                        let (f, g) = (&mut fine[c][p[c] as usize], &mut coarse[c][p[c] as usize / 16]);
                        *f = f.wrapping_add(d);
                        *g = g.wrapping_add(d);
                    }
                }
            }
            count
        };
        let mut n = 0;
        for x in 0..r.min(w) {
            n = column(x, true, &mut fine, &mut coarse);
        }
        for (x, o) in row.iter_mut().enumerate() {
            if x + r < w {
                n = column(x + r, true, &mut fine, &mut coarse);
            }
            if x > r {
                n = column(x - r - 1, false, &mut fine, &mut coarse);
            }
            if n == 0 {
                continue;
            }
            for c in 0..3 {
                let mut left = n.div_ceil(2);
                let mut g = 0;
                while coarse[c][g] < left {
                    left -= coarse[c][g];
                    g += 1;
                }
                let mut v = g * 16;
                while fine[c][v] < left {
                    left -= fine[c][v];
                    v += 1;
                }
                o[c] = v as f32 / 255.0;
            }
            o[3] = 1.0;
        }
    });
    out
}

/// The largest value in a window with the radius `r`, for each cell of a line. The time does
/// not depend on the radius (van Herk).
fn slide_max(line: &mut [f32], r: usize) {
    let (n, k) = (line.len(), 2 * r + 1);
    let at = |i: usize| if i >= r && i < n + r { line[i - r] } else { f32::MIN };
    let total = n + 2 * r;
    let (mut before, mut after) = (vec![0.0; total], vec![0.0; total]);
    for i in 0..total {
        before[i] = if i % k == 0 { at(i) } else { at(i).max(before[i - 1]) };
    }
    for i in (0..total).rev() {
        after[i] = if i % k == k - 1 || i + 1 == total { at(i) } else { at(i).max(after[i + 1]) };
    }
    for (i, o) in line.iter_mut().enumerate() {
        *o = after[i].max(before[i + k - 1]);
    }
}

/// How much darker each cell is than its surroundings, for details that are smaller than the
/// window. A constant change of brightness gives 0.
fn dark_detail(v: &[f32], w: usize, r: usize) -> Vec<f32> {
    let high = both_ways(v.to_vec(), w, |l| slide_max(l, r));
    let low: Vec<f32> = high.par_iter().map(|v| -v).collect();
    let closed = both_ways(low, w, |l| slide_max(l, r));
    closed.par_iter().zip(v).map(|(c, v)| -c - v).collect()
}

/// Horizontal parts of an area, so that large layers do not need much memory.
fn bands(area: Bounds) -> impl Iterator<Item = Bounds> {
    const ROWS: i32 = 1024;
    (0..area.h().div_ceil(ROWS as usize) as i32)
        .map(move |i| Bounds::new(area.x0, area.y0 + i * ROWS, area.x1, (area.y0 + (i + 1) * ROWS).min(area.y1)))
}

// ---- New layers ----

/// Adds a layer directly above the layer with the index `at`, in the same group.
pub fn insert_above(session: &mut StudioSession, at: usize, mut l: Layer) -> u32 {
    l.parent_id = session.doc.layers.get(at).map_or(0, |b| b.parent_id);
    session.doc.add_layer(l);
    let last = session.doc.layers.len() - 1;
    let to = (at + 1).min(last);
    session.doc.layers[to..].rotate_right(1);
    session.doc.active_layer = to;
    session.doc.layers[to].id
}

pub const FREQUENCY_SPECS: &[ParamSpec] = &[
    ParamSpec::float("radius", "Radius", Unit::Pixels, 0.5, 250.0, 8.0),
    ParamSpec::choice("method", "Method", &["gaussian", "median", "edgePreserving"], 0),
    ParamSpec::float("edge", "Edge Contrast", Unit::Percent, 1.0, 100.0, 10.0),
];
/// The median filter needs more time for a larger radius.
const MAX_MEDIAN: f32 = 100.0;

/// `retouch.frequencySeparation`: makes a layer with color and light and a layer with texture.
pub fn frequency_separation(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(FREQUENCY_SPECS, params)?;
    let (radius, method, edge) = (v.float("radius"), v.choice("method"), v.float("edge") / 100.0);
    if method == 1 && radius > MAX_MEDIAN {
        return Err(format!("`radius` must be between 0.5 and {MAX_MEDIAN} for the median method"));
    }
    let i = session.active_layer_idx();
    let l = session.doc.layers.get(i).filter(|l| l.kind == LayerKind::Raster).ok_or("Select a pixel layer for the frequency separation")?;
    let source = layer_image(session, l.id).ok_or("Select a pixel layer for the frequency separation")?;
    let b = source.bounds();
    if b.is_empty() {
        return Err("The layer has no pixels".into());
    }
    let (w, h) = (b.w() as u32, b.h() as u32);
    let new = |name: &[u8]| {
        let mut n = Layer::new_raster(0, name, w, h, Rgba8::transparent());
        n.offset_x = b.x0;
        n.offset_y = b.y0;
        n
    };
    let (mut low, mut high) = (new(b"Low Frequency"), new(b"High Frequency"));
    low.opacity = l.opacity;
    low.blend = l.blend;
    low.has_mask = l.has_mask;
    low.mask = l.mask.clone();
    low.flags.mask_enabled = l.flags.mask_enabled;
    low.flags.clipped = l.flags.clipped;
    high.blend = BlendMode::LinearLight;
    high.flags.clipped = true;
    let margin = if method == 1 { radius.ceil() as i32 } else { (radius * 7.0).ceil() as i32 + 4 };
    for band in bands(b) {
        let win = band.grow(margin).intersect(b);
        let px = source.read(win);
        let soft = match method {
            0 => blur(&px, |i| px[i][3], win.w(), radius),
            1 => median(&px, win.w(), radius.round().max(1.0) as usize),
            _ => smooth(&px, |i| px[i][3], win.w(), radius, edge),
        };
        let (px, soft) = (crop(&px, win, band, CLEAR), crop(&soft, win, band, CLEAR));
        let (at, row) = ((band.y0 - b.y0) as usize * b.w() * 4, b.w() * 4);
        let size = band.area() * 4;
        low.pixels.data[at..at + size].par_chunks_mut(row).zip(high.pixels.data[at..at + size].par_chunks_mut(row)).enumerate().for_each(
            |(j, (low, high))| {
                for i in 0..b.w() {
                    let (p, s) = (px[j * b.w() + i], soft[j * b.w() + i]);
                    let a = to_byte(p[3]);
                    if a == 0 {
                        continue;
                    }
                    for c in 0..3 {
                        let (l, h) = split(to_byte(p[c]), to_byte(s[c]));
                        low[i * 4 + c] = l;
                        high[i * 4 + c] = h;
                    }
                    low[i * 4 + 3] = a;
                    high[i * 4 + 3] = a;
                }
            },
        );
    }
    session.push_history("Frequency Separation");
    let low = insert_above(session, i, low);
    let high = insert_above(session, i + 1, high);
    // The two new layers together show the same picture, so the original is not necessary.
    session.doc.layers[i].flags.visible = false;
    session.dirty = true;
    Ok(json!({"lowLayer": low, "highLayer": high, "originalLayer": session.doc.layers[i].id, "hidden": true}))
}

/// Divides a value into a low part and a Linear Light part. `low + 2 * high - 255` is the
/// value. This needs an odd difference, so the low part can change by one level.
fn split(value: u8, low: u8) -> (u8, u8) {
    let (v, mut l) = (value as i32, low as i32);
    if (v - l) % 2 == 0 {
        l += if v > l || (v == l && l < 255) { 1 } else { -1 };
    }
    (l as u8, ((v - l + 255) / 2) as u8)
}

pub const LAYERS_SPECS: &[ParamSpec] = &[
    ParamSpec::choice("method", "Method", &["grayLayer", "curves"], 0),
    ParamSpec::choice("mode", "Mode", &["overlay", "softLight"], 0),
    ParamSpec::int("strength", "Curve Strength", Unit::None, 1, 100, 30),
];

/// `retouch.dodgeBurnLayers`: adds the layers for dodge and burn without a change of the picture.
pub fn dodge_burn_layers(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(LAYERS_SPECS, params)?;
    let (w, h, i) = (session.doc.w, session.doc.h, session.active_layer_idx());
    session.push_history("Dodge and Burn Layers");
    let ids = if v.choice("method") == 0 {
        // These gray values give the exact color of the layer below in the blend functions.
        let (mode, gray) = if v.choice("mode") == 0 { (BlendMode::Overlay, 128) } else { (BlendMode::SoftLight, 127) };
        let mut l = Layer::new_raster(0, b"Dodge & Burn", w, h, Rgba8::new(gray, gray, gray, 255));
        l.blend = mode;
        vec![insert_above(session, i, l)]
    } else {
        let s = v.int("strength") as i16;
        let curve = |name: &[u8], midtones: i16| {
            let mut l = Layer::new_adjustment(
                0,
                name,
                AdjustmentParams::Curves { shadows: midtones / 3, midtones, highlights: midtones / 3, black_pt: 0, white_pt: 255 },
            );
            l.has_mask = true;
            l.flags.mask_enabled = true;
            l.mask = Mask8::new(w, h, 0);
            l
        };
        let burn = insert_above(session, i, curve(b"Burn", -s));
        vec![burn, insert_above(session, i + 1, curve(b"Dodge", s))]
    };
    session.dirty = true;
    Ok(json!({"layers": ids}))
}

// ---- Pixel commands ----

/// Changes the selected pixels of the layer. `f` gets a window of pixels, its width and its
/// position, and gives the new pixels.
fn filter(session: &mut StudioSession, label: &str, margin: i32, f: impl Fn(&[Px], Bounds) -> Vec<Px>) -> Result<Value, String> {
    let (mut target, area) = with_target(session, Plane::Pixels, |_, t| {
        let all = t.before.bounds().intersect(t.canvas);
        Ok(selection_on(t, all).1)
    })?;
    let (before, selection) = (target.before.clone(), target.selection().cloned());
    let all = before.bounds().intersect(target.canvas);
    for band in bands(area) {
        let win = band.grow(margin).intersect(all);
        let new = f(&before.read(win), win);
        let done = target.render(session, band, &|y, x0, out| {
            before.read_row(y, x0, out);
            let at = (y - win.y0) as usize * win.w() + (x0 - win.x0) as usize;
            for (i, (o, n)) in out.iter_mut().zip(&new[at..]).enumerate() {
                let s = selection.as_ref().map_or(1.0, |m| m.get((x0 + i as i32) as u32, y as u32) as f32 / 255.0);
                *o = [o[0] + (n[0] - o[0]) * s, o[1] + (n[1] - o[1]) * s, o[2] + (n[2] - o[2]) * s, o[3]];
            }
        });
        if let Err(e) = done {
            target.cancel(session);
            return Err(e);
        }
    }
    let mut out = report(target.commit(session, label)?);
    out["selected"] = json!(area.json());
    Ok(out)
}

pub const SKIN_SPECS: &[ParamSpec] = &[
    ParamSpec::float("amount", "Amount", Unit::Percent, 0.0, 100.0, 60.0),
    ParamSpec::float("radius", "Radius", Unit::Pixels, 2.0, 100.0, 12.0),
    ParamSpec::float("detail", "Texture Size", Unit::Pixels, 0.5, 20.0, 2.0),
    ParamSpec::float("texture", "Texture", Unit::Percent, 0.0, 200.0, 100.0),
    ParamSpec::float("edge", "Edge Contrast", Unit::Percent, 1.0, 100.0, 10.0),
    ParamSpec::bool("skinOnly", "Skin Colors Only", true),
];

/// How much a color looks like skin, from 0 to 1. The limits in Cb and Cr are the published
/// ones (Chai and Ngan: Cb 77 to 127, Cr 133 to 173) with a soft change outside.
pub fn skin_weight(c: [f32; 3]) -> f32 {
    let [r, g, b] = c.map(|v| v * 255.0);
    let cb = 128.0 - 0.168_736 * r - 0.331_264 * g + 0.5 * b;
    let cr = 128.0 + 0.5 * r - 0.418_688 * g - 0.081_312 * b;
    let inside = |v: f32, lo: f32, hi: f32| (1.0 - (lo - v).max(v - hi).max(0.0) / 8.0).max(0.0);
    inside(cb, 77.0, 127.0) * inside(cr, 133.0, 173.0)
}

/// `retouch.skinSmoothing`: removes blotches between the size of the texture and `radius`.
pub fn skin_smoothing(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(SKIN_SPECS, params)?;
    let (amount, radius, detail) = (v.float("amount") / 100.0, v.float("radius"), v.float("detail"));
    let (texture, edge, skin) = (v.float("texture") / 100.0, v.float("edge") / 100.0, v.bool("skinOnly"));
    let margin = (radius * 7.0 + detail * 3.0).ceil() as i32 + 4;
    filter(session, "Skin Smoothing", margin, |px, win| {
        let weight = |i: usize| px[i][3];
        // The texture is the difference to a small blur. It comes back after the strong blur.
        let soft = blur(px, weight, win.w(), detail);
        let base = smooth(&soft, weight, win.w(), radius, edge);
        px.par_iter()
            .enumerate()
            .map(|(i, p)| {
                let t = amount * if skin { skin_weight(rgb(base[i])) } else { 1.0 };
                let new: Px = std::array::from_fn(|c| (base[i][c] + (p[c] - soft[i][c]) * texture).clamp(0.0, 1.0));
                lerp(*p, [new[0], new[1], new[2], p[3]], t)
            })
            .collect()
    })
}

pub const DUST_SPECS: &[ParamSpec] = &[
    ParamSpec::int("maxSize", "Largest Spot", Unit::Pixels, 1, 200, 12),
    ParamSpec::int("threshold", "Threshold", Unit::None, 1, 255, 24),
    ParamSpec::choice("spots", "Spots", &["both", "dark", "light"], 0),
    ParamSpec::int("seed", "Random Seed", Unit::None, 0, 1_000_000, 1),
];
/// The largest number of spots in one command.
const MAX_SPOTS: usize = 50_000;

/// `retouch.removeDust`: finds small spots and heals them with pixels from their surroundings.
pub fn remove_dust(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(DUST_SPECS, params)?;
    let (size, limit, kind, seed) = (v.int("maxSize") as usize, v.int("threshold") as f32 / 255.0, v.choice("spots"), v.int("seed") as u32);
    let r = size / 2 + 1;
    let (mut target, (rows, spots)) = with_target(session, Plane::Pixels, |_, target| {
        let all = target.before.bounds().intersect(target.canvas);
        let (weight, area) = selection_on(target, all);
        let w = area.w();
        let mut found = vec![false; area.area()];
        for band in bands(area) {
            let win = band.grow(2 * r as i32 + 2).intersect(all);
            let px = target.before.read(win);
            let mut worst = vec![0.0f32; px.len()];
            for c in 0..3 {
                for sign in [1.0, -1.0] {
                    if (kind == 1 && sign < 0.0) || (kind == 2 && sign > 0.0) {
                        continue;
                    }
                    let one: Vec<f32> = px.par_iter().map(|p| sign * p[c]).collect();
                    worst.par_iter_mut().zip(dark_detail(&one, win.w(), r)).for_each(|(a, b)| *a = a.max(b));
                }
            }
            for y in band.y0..band.y1 {
                let from = (y - win.y0) as usize * win.w() + (band.x0 - win.x0) as usize;
                let to = (y - area.y0) as usize * w;
                let sel = (y - all.y0) as usize * all.w() + (band.x0 - all.x0) as usize;
                for i in 0..w {
                    found[to + i] = worst[from + i] > limit && px[from + i][3] > 0.0 && weight[sel + i] > 0.0;
                }
            }
        }
        // A larger group is a part of the picture, not dust.
        let mut dust = vec![false; found.len()];
        let mut spots = 0;
        for g in components(&found, w.max(1)) {
            if g.bounds.w() <= size && g.bounds.h() <= size {
                spots += 1;
                g.cells.iter().for_each(|i| dust[*i] = true);
            }
        }
        if spots > MAX_SPOTS {
            return Err(format!("There are {spots} spots. The maximum is {MAX_SPOTS}. Use a larger `threshold`."));
        }
        // The edge of a spot is soft, so the healed area is a little larger.
        let near: Vec<bool> = distance_to(&dust, w.max(1)).iter().map(|d| *d <= 2.0).collect();
        let healed: Vec<(Component, Vec<Px>)> = components(&near, w.max(1))
            .into_par_iter()
            .map(|g| {
                let c = heal_group(&target.before, target.canvas, area, &near, &g, SpotKind::ProximityMatch, Some(Default::default()), seed)?;
                Ok((g, c))
            })
            .collect::<Result<_, String>>()?;
        let mut rows: Vec<Vec<(i32, Px)>> = vec![Vec::new(); area.h()];
        for (g, colors) in &healed {
            for (i, c) in g.cells.iter().zip(colors) {
                rows[i / w].push(((i % w) as i32 + area.x0, *c));
            }
        }
        Ok(((area, rows), spots))
    })?;
    let (area, rows) = rows;
    let (before, selection) = (target.before.clone(), target.selection().cloned());
    let done = target.render(session, area, &|y, x0, out| {
        before.read_row(y, x0, out);
        for (x, c) in &rows[(y - area.y0) as usize] {
            if *x >= x0 && *x < x0 + out.len() as i32 && c[3] > 0.0 {
                let o = &mut out[(x - x0) as usize];
                let s = selection.as_ref().map_or(1.0, |m| m.get(*x as u32, y as u32) as f32 / 255.0);
                *o = [o[0] + (c[0] - o[0]) * s, o[1] + (c[1] - o[1]) * s, o[2] + (c[2] - o[2]) * s, o[3]];
            }
        }
    });
    if let Err(e) = done {
        target.cancel(session);
        return Err(e);
    }
    let mut out = report(target.commit(session, "Remove Dust")?);
    out["spots"] = json!(spots);
    Ok(out)
}

pub const LINE_SPECS: &[ParamSpec] = specs![
    [
        ParamSpec::float("width", "Width", Unit::Pixels, 1.0, 500.0, 8.0),
        ParamSpec::choice("type", "Type", &["proximityMatch", "contentAware", "createTexture"], 0),
        ParamSpec::int("seed", "Random Seed", Unit::None, 0, 1_000_000, 1),
    ],
    DIFFUSION,
    [ParamSpec::choice("sample", "Sample", SAMPLE_NAMES, 0)]
];

/// `retouch.removeLine`: heals a wire or another line along a path.
pub fn remove_line(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(LINE_SPECS, params)?;
    let points = parse_points(params)?;
    if points.len() < 2 {
        return Err("`points` must have 2 or more points".into());
    }
    let half = v.float("width") as f64 / 2.0;
    let kind = [SpotKind::ProximityMatch, SpotKind::ContentAware, SpotKind::CreateTexture][v.choice("type").min(2)];
    let (o, seed, from) = (options(&v), v.int("seed") as u32, SampleFrom::from_index(v.choice("sample")));
    let (mut target, (area, cover, healed, parts)) = with_target(session, Plane::Pixels, |session, target| {
        let r = half.ceil() as i32 + 1;
        let box_of = |a: &Sample, b: &Sample| {
            Bounds::new(
                a.x.min(b.x).floor() as i32 - r,
                a.y.min(b.y).floor() as i32 - r,
                a.x.max(b.x).ceil() as i32 + r,
                a.y.max(b.y).ceil() as i32 + r,
            )
            .intersect(target.canvas)
        };
        let area = points.windows(2).fold(Bounds::EMPTY, |b, p| b.union(box_of(&p[0], &p[1])));
        check_size(area)?;
        if area.is_empty() {
            return Ok((area, Vec::new(), Vec::new(), 0));
        }
        // Each pixel belongs to the nearest place on the path. Short parts of the path can take
        // their pixels from different places, so the line can cross different objects.
        let length = (half * 8.0).max(64.0);
        let (w, mut cover, mut place) = (area.w(), vec![0.0f32; area.area()], vec![(f64::MAX, 0u32); area.area()]);
        let mut start = 0.0;
        for p in points.windows(2) {
            let (dx, dy) = (p[1].x - p[0].x, p[1].y - p[0].y);
            let len = dx.hypot(dy);
            let b = box_of(&p[0], &p[1]);
            for y in b.y0..b.y1 {
                for x in b.x0..b.x1 {
                    let (qx, qy) = (x as f64 + 0.5 - p[0].x, y as f64 + 0.5 - p[0].y);
                    let t = if len > 0.0 { ((qx * dx + qy * dy) / (len * len)).clamp(0.0, 1.0) } else { 0.0 };
                    let d = (qx - t * dx).hypot(qy - t * dy);
                    let i = (y - area.y0) as usize * w + (x - area.x0) as usize;
                    if d < place[i].0 {
                        place[i] = (d, ((start + t * len) / length) as u32);
                        cover[i] = (half + 0.5 - d).clamp(0.0, 1.0) as f32;
                    }
                }
            }
            start += len;
        }
        let inside: Vec<bool> = cover.iter().map(|c| *c > 0.0).collect();
        let mut groups: std::collections::BTreeMap<u32, Component> = Default::default();
        for i in (0..inside.len()).filter(|i| inside[*i]) {
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            let g = groups.entry(place[i].1).or_insert(Component { bounds: Bounds::EMPTY, cells: Vec::new() });
            g.bounds = g.bounds.union(Bounds::new(x, y, x + 1, y + 1));
            g.cells.push(i);
        }
        let dest = sampled(session, target, from, false);
        let parts: Vec<Component> = groups.into_values().collect();
        let colors: Vec<Vec<Px>> = parts
            .par_iter()
            .enumerate()
            .map(|(n, g)| heal_group(&dest, target.canvas, area, &inside, g, kind, Some(o), seed.wrapping_add(n as u32)))
            .collect::<Result<_, String>>()?;
        let mut healed = vec![CLEAR; area.area()];
        for (g, colors) in parts.iter().zip(colors) {
            g.cells.iter().zip(colors).for_each(|(i, c)| healed[*i] = c);
        }
        Ok((area, cover, healed, parts.len()))
    })?;
    if !area.is_empty()
        && let Err(e) = paint_result(&mut target, session, area, &cover, &healed, BlendMode::Normal, 1.0)
    {
        target.cancel(session);
        return Err(e);
    }
    let mut out = report(target.commit(session, "Remove Line")?);
    out["parts"] = json!(parts);
    Ok(out)
}

pub const WHITEN_SPECS: &[ParamSpec] = &[
    ParamSpec::choice("part", "Part", &["teeth", "eyes"], 0),
    ParamSpec::float("amount", "Whitening", Unit::Percent, 0.0, 100.0, 60.0),
    ParamSpec::float("brightness", "Brightness", Unit::Percent, 0.0, 100.0, 25.0),
    ParamSpec::float("feather", "Feather", Unit::Pixels, 0.0, 100.0, 2.0),
];

/// The new color of a tooth or of the white of an eye. Dark, very red and very colorful pixels
/// (lips, gums, iris) keep their color.
pub fn whiten_color(c: [f32; 3], eyes: bool, amount: f32, brightness: f32) -> [f32; 3] {
    let [l, a, b] = to_oklab(c);
    let ramp = |v: f32, from: f32, to: f32| ((v - from) / (to - from)).clamp(0.0, 1.0);
    let light = if eyes { ramp(l, 0.5, 0.7) } else { ramp(l, 0.35, 0.55) };
    let red = if eyes { 1.0 - ramp(a, 0.09, 0.14) } else { 1.0 - ramp(a - 0.5 * b.max(0.0), 0.03, 0.07) };
    let t = light * red * (1.0 - ramp(a.hypot(b), 0.13, 0.2));
    // Teeth are yellow and eyes have red veins. The other direction changes less.
    let (ka, kb) = if eyes { (1.0, 0.7) } else { (0.7, 1.0) };
    let toward = |v: f32, k: f32| if v > 0.0 { v * (1.0 - amount * k * t) } else { v };
    let new = from_oklab([l + (1.0 - l) * 0.5 * brightness * t, toward(a, ka), toward(b, kb)]);
    new.map(|v| v.clamp(0.0, 1.0))
}

/// `retouch.whiten`: makes teeth or the white of the eyes in a region less yellow or red.
pub fn whiten(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(WHITEN_SPECS, params)?;
    let (eyes, amount, brightness, feather) = (v.choice("part") == 1, v.float("amount") / 100.0, v.float("brightness") / 100.0, v.float("feather"));
    let (mut target, (area, cover)) = with_target(session, Plane::Pixels, |_, target| {
        let (area, cover) = read_region(target, params)?;
        check_size(area)?;
        if feather < 0.1 {
            return Ok((area, cover));
        }
        let wide = area.grow((feather * 3.0).ceil() as i32).intersect(target.canvas);
        let px: Vec<Px> = crop(&cover, area, wide, 0.0).into_iter().map(|c| [c, 0.0, 0.0, 1.0]).collect();
        Ok((wide, blur(&px, |_| 1.0, wide.w(), feather).into_iter().map(|p| p[0]).collect()))
    })?;
    let new: Vec<Px> = target
        .before
        .read(area)
        .into_par_iter()
        .map(|p| {
            let c = whiten_color(rgb(p), eyes, amount, brightness);
            [c[0], c[1], c[2], p[3]]
        })
        .collect();
    let (before, w, selection) = (target.before.clone(), area.w(), target.selection().cloned());
    let done = target.render(session, area, &|y, x0, out| {
        before.read_row(y, x0, out);
        let at = (y - area.y0) as usize * w + (x0 - area.x0) as usize;
        for (i, o) in out.iter_mut().enumerate() {
            let s = selection.as_ref().map_or(1.0, |m| m.get((x0 + i as i32) as u32, y as u32) as f32 / 255.0);
            // The cover already contains the selection. This stops the feather at its edge.
            *o = lerp(*o, new[at + i], cover[at + i].min(s).clamp(0.0, 1.0));
        }
    });
    if let Err(e) = done {
        target.cancel(session);
        return Err(e);
    }
    Ok(report(target.commit(session, if eyes { "Whiten Eyes" } else { "Whiten Teeth" })?))
}

pub const MOVE_SPECS: &[ParamSpec] = specs![
    [ParamSpec::choice("mode", "Mode", &["move", "extend"], 0), ParamSpec::int("seed", "Random Seed", Unit::None, 0, 1_000_000, 1),],
    DIFFUSION,
    [ParamSpec::choice("sample", "Sample", SAMPLE_NAMES, 0)]
];

/// `retouch.contentAwareMove`: moves a region and fills its old place, or copies it.
pub fn content_aware_move(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(MOVE_SPECS, params)?;
    let (dx, dy) = read_offset(params)?.ok_or("Missing `offset`: give [dx, dy] in pixels")?;
    let (o, seed, keep, from) = (options(&v), v.int("seed") as u32, v.choice("mode") == 1, SampleFrom::from_index(v.choice("sample")));
    let (mut target, (area, cover, healed)) = with_target(session, Plane::Pixels, |session, target| {
        let (from_area, cover) = read_region(target, params)?;
        let to_area = from_area.shift(dx, dy);
        let area = from_area.union(to_area).grow(2).intersect(target.canvas);
        check_size(area)?;
        let dest = sampled(session, target, from, false);
        let (w, old) = (area.w(), crop(&cover, from_area, area, 0.0));
        let mut px = dest.read(area);
        let mut out_cover = vec![0.0f32; area.area()];
        if !keep {
            let hole: Vec<bool> = old.iter().map(|c| *c > 0.0).collect();
            let filled = heal_spots(&dest, target.canvas, area, &hole, SpotKind::ContentAware, Some(o), seed)?;
            for i in 0..px.len() {
                if hole[i] {
                    px[i] = lerp(px[i], filled[i], old[i]);
                    out_cover[i] = 1.0;
                }
            }
        }
        // The object comes from the old picture. Its border gets the colors of the new place.
        let new = crop(&cover, to_area, area, 0.0);
        let inside: Vec<bool> = new.iter().map(|c| *c > 0.0).collect();
        let source = dest.read(area.shift(-dx, -dy));
        let joined = seamless(area, &inside, &px, &source, o, false);
        for i in 0..w * area.h() {
            if inside[i] && joined[i][3] > 0.0 {
                px[i] = lerp(px[i], joined[i], new[i]);
                out_cover[i] = 1.0;
            }
        }
        Ok((area, out_cover, px))
    })?;
    // The new place is outside the selection, so the selection must not limit the result.
    if let Err(e) = paint_plain(&mut target, session, area, &cover, &healed) {
        target.cancel(session);
        return Err(e);
    }
    let mut out = report(target.commit(session, if keep { "Content-Aware Extend" } else { "Content-Aware Move" })?);
    out["offset"] = json!([dx, dy]);
    Ok(out)
}
