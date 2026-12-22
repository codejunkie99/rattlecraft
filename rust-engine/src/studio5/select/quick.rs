//! Quick Selection: a brush that grows a selection to the edges of an object.
//!
//! The first use of an image calculates a [`RegionMap`]. Each step of a stroke then works on
//! the regions: it compares the colors and the texture under the brush with the rest of the
//! image, and it finds the best border with a minimum cut (Boykov and Jolly, 2001). The path
//! from the brush to a region costs more when it crosses an edge, so a similar color behind an
//! edge is not selected (Price, Morse and Cohen, "Geodesic graph cut", 2010).
//!
//! The UI calls [`begin`] when the button goes down, [`extend`] for the pointer events of
//! each frame, and [`finish`] when the button goes up. A stroke is one undo step.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::Value;

use super::lab::{distance2, lab};
use super::mask::{self, Combine, Stats};
use super::maxflow::Graph;
use super::regions::{FEATURES, Mixture, RegionMap};
use super::{distance, sources, wand};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// `New`, `Add` or `Subtract`.
    pub mode: Combine,
    /// Finds the border again in full resolution at the end of the stroke and makes it smooth.
    pub auto_enhance: bool,
    pub sample_all_layers: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { mode: Combine::Add, auto_enhance: true, sample_all_layers: true }
    }
}

/// The map of the image that the last stroke used. The number identifies the pixels.
#[derive(Clone)]
pub struct Cache {
    pub key: u64,
    pub map: Arc<RegionMap>,
}

/// A stroke that is not complete.
#[derive(Clone)]
pub struct Stroke {
    map: Arc<RegionMap>,
    options: Options,
    /// The selection before the stroke.
    base: Arc<Mask8>,
    /// The regions that were selected before the stroke.
    selected: Vec<bool>,
    /// Working pixels under the brush, and their number in each region.
    painted: Vec<bool>,
    under: Vec<u32>,
    /// Regions that the center of the brush touched.
    center: Vec<bool>,
    last: Option<(f32, f32)>,
    /// The largest radius of the brush in document pixels.
    radius: f32,
    /// The regions that the stroke adds or removes.
    result: Vec<bool>,
}

/// A number that changes when the pixels change.
fn fingerprint(img: &Surface) -> u64 {
    let rows: Vec<u64> = img
        .data
        .par_chunks(img.w.max(1) as usize * 4)
        .map(|row| {
            let mut h = 0xcbf2_9ce4_8422_2325u64;
            let mut words = row.chunks_exact(8);
            for w in &mut words {
                h = (h ^ w.iter().rev().fold(0, |a, &b| a << 8 | b as u64)).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
            }
            words.remainder().iter().fold(h, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
        })
        .collect();
    rows.iter().fold((img.w as u64) << 32 | img.h as u64, |h, r| (h ^ r).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(31))
}

/// Calculates the regions of the image, if they are not in the session. Call it when the
/// tool becomes active, so the first stroke starts without a delay.
pub fn prepare(s: &mut StudioSession, all_layers: bool) -> Result<Arc<RegionMap>, String> {
    let img = sources::image(s, all_layers)?;
    let key = fingerprint(&img);
    if let Some(c) = s.v5.select.quick.as_ref().filter(|c| c.key == key) {
        return Ok(c.map.clone());
    }
    let map = Arc::new(RegionMap::new(Arc::new(img)));
    s.v5.select.quick = Some(Cache { key, map: map.clone() });
    Ok(map)
}

/// Starts a stroke and adds one undo step.
pub fn begin(s: &mut StudioSession, options: Options) -> Result<(), String> {
    if options.mode == Combine::Intersect {
        return Err("Quick Selection has the modes new, add and subtract".into());
    }
    let map = prepare(s, options.sample_all_layers)?;
    let old = mask::current(s);
    if options.mode == Combine::Subtract && old.is_none() {
        return Err("There is no selection. Make a selection before you subtract from it.".into());
    }
    s.push_history("Quick Selection");
    let base = match old {
        Some(m) if options.mode != Combine::New => m,
        _ => Mask8::new(s.doc.w, s.doc.h, 0),
    };
    s.v5.select.stroke = Some(Box::new(Stroke::new(map, options, base)));
    Ok(())
}

/// Adds brush positions to the stroke and updates the selection of the document. `radius` is
/// the radius of the brush in document pixels.
pub fn extend(s: &mut StudioSession, points: &[(f32, f32)], radius: f32) -> Result<Stats, String> {
    let stroke = s.v5.select.stroke.as_mut().ok_or("No quick selection stroke is active")?;
    stroke.paint(points, radius);
    stroke.solve();
    let m = stroke.mask();
    let st = mask::stats(&m);
    s.doc.has_selection = st.bounds.is_some();
    s.doc.selection = if st.bounds.is_some() { m } else { Mask8::new(1, 1, 0) };
    Ok(st)
}

/// Ends the stroke. The result describes the selection.
pub fn finish(s: &mut StudioSession) -> Result<Value, String> {
    let stroke = s.v5.select.stroke.take().ok_or("No quick selection stroke is active")?;
    let m = if stroke.options.auto_enhance { stroke.enhance() } else { stroke.mask() };
    let st = mask::stats(&m);
    s.doc.has_selection = st.bounds.is_some();
    if st.bounds.is_some() {
        s.doc.selection = m;
    } else {
        s.doc.selection = Mask8::new(1, 1, 0);
        s.v5.select.last = Some(stroke.base);
    }
    Ok(mask::report(&st))
}

/// Cost of a border without an edge for each working pixel side.
const BORDER: f32 = 9.0;
/// The largest effect of the colors on one working pixel.
const COLOR_LIMIT: f32 = 6.0;
/// The effect on one working pixel that has the same color inside and outside of the brush. It
/// is positive, so the stroke grows until the distance has a larger effect.
const GROWTH: f32 = 0.3;
/// Capacity units for a cost of 1.
const UNITS: f32 = 16.0;

impl Stroke {
    fn new(map: Arc<RegionMap>, options: Options, base: Mask8) -> Self {
        let n = map.regions.len();
        let mut sums = vec![0u64; n];
        // The value in the middle of each block is sufficient to classify the regions.
        for y in 0..map.h {
            let row = (y * map.scale + map.scale / 2).min(base.h as usize - 1) * base.w as usize;
            for x in 0..map.w {
                let v = base.data[row + (x * map.scale + map.scale / 2).min(base.w as usize - 1)];
                sums[map.label[y * map.w + x] as usize] += v as u64;
            }
        }
        let selected = sums.iter().zip(&map.regions).map(|(&s, r)| s * 2 > r.size as u64 * 255).collect();
        Self {
            options,
            base: Arc::new(base),
            selected,
            painted: vec![false; map.w * map.h],
            under: vec![0; n],
            center: vec![false; n],
            last: None,
            radius: 1.0,
            result: vec![false; n],
            map,
        }
    }

    /// Marks the working pixels under the brush, along a line from the last position.
    fn paint(&mut self, points: &[(f32, f32)], radius: f32) {
        let (w, h) = (self.map.w as i32, self.map.h as i32);
        let scale = self.map.scale as f32;
        let radius = if radius.is_finite() { radius.clamp(0.5, 5000.0) } else { 0.5 };
        self.radius = self.radius.max(radius);
        let r = radius / scale;
        for &(x, y) in points {
            if !(x.is_finite() && y.is_finite()) {
                continue;
            }
            let to = ((x / scale).clamp(-1e5, 1e5), (y / scale).clamp(-1e5, 1e5));
            let from = self.last.unwrap_or(to);
            self.last = Some(to);
            let (dx, dy) = (to.0 - from.0, to.1 - from.1);
            let len2 = dx * dx + dy * dy;
            let x0 = ((from.0.min(to.0) - r).floor() as i32).max(0);
            let x1 = ((from.0.max(to.0) + r).ceil() as i32).min(w - 1);
            let y0 = ((from.1.min(to.1) - r).floor() as i32).max(0);
            let y1 = ((from.1.max(to.1) + r).ceil() as i32).min(h - 1);
            for py in y0..=y1 {
                for px in x0..=x1 {
                    let (ex, ey) = (px as f32 + 0.5 - from.0, py as f32 + 0.5 - from.1);
                    let t = if len2 > 0.0 { ((ex * dx + ey * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                    let i = (py * w + px) as usize;
                    if (ex - t * dx).powi(2) + (ey - t * dy).powi(2) <= r * r && !self.painted[i] {
                        self.painted[i] = true;
                        self.under[self.map.label[i] as usize] += 1;
                    }
                }
            }
            if to.0 >= 0.0 && to.1 >= 0.0 && to.0 < w as f32 && to.1 < h as f32 {
                self.center[self.map.label[to.1 as usize * w as usize + to.0 as usize] as usize] = true;
            }
        }
    }

    /// Finds the regions that belong to the stroke.
    fn solve(&mut self) {
        let map = &*self.map;
        let n = map.regions.len();
        let subtract = self.options.mode == Combine::Subtract;
        // Only these regions can change.
        let free = |r: usize| self.selected[r] == subtract;
        let seed: Vec<bool> = (0..n).map(|r| self.center[r] || self.under[r] * 2 >= map.regions[r].size.max(1)).collect();
        if !seed.iter().any(|&s| s) {
            self.result.fill(false);
            return;
        }
        let sample = |r: usize, weight: u32| (map.regions[r].feature, weight.max(1) as f32);
        let brush: Vec<_> = (0..n).filter(|&r| seed[r]).map(|r| sample(r, self.under[r])).collect();
        let rest: Vec<usize> = (0..n).filter(|&r| !seed[r] && free(r)).collect();
        let stride = rest.len().div_ceil(3000).max(1);
        let other: Vec<_> = rest.iter().step_by(stride).map(|&r| sample(r, map.regions[r].size)).collect();
        // A brush with few pixels does not show the complete range of the colors, so the smallest
        // spread is large. It is the same for both: in an even area, both densities are equal.
        let (inner, outer) = (Mixture::fit(&brush, 4, 3.5), Mixture::fit(&other, 6, 3.5));
        let color: Vec<f32> = map
            .regions
            .par_iter()
            .with_min_len(512)
            .map(|r| {
                if outer.is_empty() {
                    return COLOR_LIMIT / 2.0;
                }
                (inner.log_density(&r.feature) - outer.log_density(&r.feature)).clamp(-COLOR_LIMIT, COLOR_LIMIT)
            })
            .collect();
        let way = self.distances(&seed);
        // The stroke reaches farther with a large brush.
        let reach = 10.0 * self.radius + 0.12 * (map.image.w as f32).hypot(map.image.h as f32);
        let mut node = vec![u32::MAX; n];
        let mut count = 0;
        for r in 0..n {
            if free(r) || seed[r] {
                node[r] = count;
                count += 1;
            }
        }
        let sigma = map.mean_gradient.max(2.0);
        let mut g = Graph::new(count as usize, map.borders.len());
        for r in 0..n {
            if node[r] == u32::MAX {
                continue;
            }
            let v = if seed[r] {
                1e6
            } else {
                // Near the brush the distance has no effect, so a dab grows also in an even area.
                let far = 1.5 * (way[r] / reach - 0.25).max(0.0);
                map.regions[r].size as f32 * (color[r] + GROWTH - far).max(-2.0 * COLOR_LIMIT) * UNITS
            };
            g.terminal(node[r] as usize, v.max(0.0) as i32, (-v).max(0.0) as i32);
        }
        for b in &map.borders {
            let (i, j) = (node[b.a as usize], node[b.b as usize]);
            let e = b.gradient / sigma;
            let cost = b.length * (BORDER * (-0.5 * e * e).exp() + 0.3) * UNITS;
            match (i != u32::MAX, j != u32::MAX) {
                (true, true) => g.edge(i as usize, j as usize, cost as i32, cost as i32),
                // A border to a region that is selected already disappears when both are selected.
                (true, false) if !subtract => g.terminal(i as usize, cost as i32, 0),
                (false, true) if !subtract => g.terminal(j as usize, cost as i32, 0),
                _ => {}
            }
        }
        g.solve();
        // Only the part that connects to the brush.
        let mut result = seed.clone();
        let mut stack: Vec<usize> = (0..n).filter(|&r| seed[r]).collect();
        while let Some(r) = stack.pop() {
            for &(k, _) in map.neighbours(r) {
                let k = k as usize;
                if !result[k] && node[k] != u32::MAX && g.on_source_side(node[k] as usize) {
                    result[k] = true;
                    stack.push(k);
                }
            }
        }
        self.result = result;
    }

    /// The length of the shortest way from the brush to each region in document pixels. An
    /// edge on the way makes it longer.
    fn distances(&self, seed: &[bool]) -> Vec<f32> {
        let map = &*self.map;
        let sigma = map.mean_gradient.max(2.0);
        let scale = map.scale as f32;
        let mut dist = vec![f32::INFINITY; seed.len()];
        let mut heap = BinaryHeap::new();
        for (r, _) in seed.iter().enumerate().filter(|s| *s.1) {
            dist[r] = 0.0;
            heap.push(Reverse((0u32, r as u32)));
        }
        while let Some(Reverse((d, r))) = heap.pop() {
            let r = r as usize;
            if d as f32 / 16.0 > dist[r] + 0.1 {
                continue;
            }
            let a = &map.regions[r];
            for &(k, border) in map.neighbours(r) {
                let b = &map.regions[k as usize];
                let e = (map.borders[border as usize].gradient / sigma).min(6.0);
                let step = (a.x - b.x).hypot(a.y - b.y) * scale * (1.0 + 1.5 * e * e);
                let next = dist[r] + step;
                if next < dist[k as usize] - 1e-3 {
                    dist[k as usize] = next;
                    heap.push(Reverse(((next * 16.0) as u32, k)));
                }
            }
        }
        dist.iter_mut().for_each(|d| *d = d.min(1e7));
        dist
    }

    /// The pixels of the document that belong to the stroke. Near the border, the color of
    /// each document pixel tells to which of the regions around it the pixel belongs.
    fn pixels(&self) -> Vec<bool> {
        let map = &*self.map;
        let (w, h, k) = (map.w, map.h, map.scale);
        let (iw, ih) = (map.image.w as usize, map.image.h as usize);
        let on = |i: usize| self.result[map.label[i] as usize];
        let mut out = vec![false; iw * ih];
        out.par_chunks_mut(iw * k).enumerate().for_each(|(y, rows)| {
            for x in 0..w {
                let i = y * w + x;
                let (x0, x1) = (x.saturating_sub(1), (x + 1).min(w - 1));
                let (y0, y1) = (y.saturating_sub(1), (y + 1).min(h - 1));
                let own = on(i);
                let same = (y0..=y1).all(|j| (x0..=x1).all(|i| on(j * w + i) == own));
                let columns = x * k..((x + 1) * k).min(iw);
                if same || k == 1 {
                    if own {
                        rows.chunks_mut(iw).for_each(|row| row[columns.clone()].fill(true));
                    }
                    continue;
                }
                for (j, row) in rows.chunks_mut(iw).enumerate() {
                    for px in columns.clone() {
                        let p = &map.image.data[((y * k + j) * iw + px) * 4..][..4];
                        let c = lab(p[0], p[1], p[2]);
                        let (fx, fy) = ((px as f32 + 0.5) / k as f32, (y * k + j) as f32 / k as f32 + 0.5 / k as f32);
                        let mut best = (f32::MAX, own);
                        for ny in y0..=y1 {
                            for nx in x0..=x1 {
                                let r = &map.regions[map.label[ny * w + nx] as usize];
                                let away = (nx as f32 + 0.5 - fx).powi(2) + (ny as f32 + 0.5 - fy).powi(2);
                                let d = distance2(c, [r.feature[0], r.feature[1], r.feature[2]]) + 40.0 * away;
                                if d < best.0 {
                                    best = (d, on(ny * w + nx));
                                }
                            }
                        }
                        row[px] = best.1;
                    }
                }
            }
        });
        out
    }

    fn merge(&self, part: &Mask8) -> Mask8 {
        match self.options.mode {
            Combine::Subtract => mask::zip_map(&self.base, part, |a, b| a.min(255 - b)),
            _ => mask::zip_map(&self.base, part, u8::max),
        }
    }

    /// The selection of the document with the stroke.
    fn mask(&self) -> Mask8 {
        let data = self.pixels().into_iter().map(|v| if v { 255 } else { 0 }).collect();
        self.merge(&Mask8 { w: self.map.image.w, h: self.map.image.h, data })
    }

    /// The selection with a border that was calculated in full resolution.
    fn enhance(&self) -> Mask8 {
        let rough = self.pixels();
        let exact = cut_band(&self.map.image, &rough, self.map.scale as f32 + 2.5);
        self.merge(&wand::soft_edges(&self.map.image, &exact))
    }
}

/// Finds the best border near a rough border.
///
/// All pixels within `reach` pixels of the rough border are free. The colors on both sides of
/// the band tell to which side a pixel belongs. The border prefers edges of the image.
pub fn cut_band(img: &Surface, rough: &[bool], reach: f32) -> Vec<bool> {
    let (w, h) = (img.w as usize, img.h as usize);
    let bytes = |side: bool| rough.iter().map(|&v| (v == side) as u8).collect::<Vec<u8>>();
    let limit = reach.ceil() as u32 + 1;
    let (to_in, to_out) = (distance::nearest(w, h, &bytes(true), limit), distance::nearest(w, h, &bytes(false), limit));
    let near = |i: usize| {
        let p = if rough[i] { to_out[i] } else { to_in[i] };
        if p == distance::NONE {
            return false;
        }
        let (sx, sy) = distance::unpack(p);
        let (dx, dy) = (sx as f32 - (i % w) as f32, sy as f32 - (i / w) as f32);
        dx * dx + dy * dy <= reach * reach
    };
    let mut node = vec![u32::MAX; w * h];
    let mut band = Vec::new();
    for i in 0..w * h {
        if near(i) {
            node[i] = band.len() as u32;
            band.push(i as u32);
        }
    }
    if band.is_empty() {
        return rough.to_vec();
    }
    let color = |i: usize| lab(img.data[i * 4], img.data[i * 4 + 1], img.data[i * 4 + 2]);
    // Mean colors of the two sides outside of the band, from a coarse grid of sums.
    let sides = SideColors::new(img, rough, &node, reach);
    let pull: Vec<f32> = band
        .par_iter()
        .map(|&i| {
            let i = i as usize;
            let c = color(i);
            match sides.at(i % w, i / w) {
                (Some(a), Some(b)) => {
                    // The spread of the colors on both sides scales the difference.
                    let (da, db) = (distance2(c, a.0) / a.1, distance2(c, b.0) / b.1);
                    // Without a difference between the sides there is no edge to find. Then the
                    // border stays, because a minimum cut always prefers a shorter border.
                    let even = 8.0 * (1.0 - distance2(a.0, b.0) / (a.1 + b.1)).max(0.0);
                    ((db - da) * 0.5).clamp(-8.0, 8.0) + if rough[i] { even } else { -even }
                }
                // One side is too small to show its color, for example after a click with a small
                // brush. The value is large enough to keep a region of a few pixels.
                _ => {
                    if rough[i] {
                        20.0
                    } else {
                        -20.0
                    }
                }
            }
        })
        .collect();
    // The mean step between neighbours in the band gives the scale of an edge.
    let step = |i: usize, n: usize| distance2(color(i), color(n));
    let (mut sum, mut count) = (0.0f64, 0u32);
    for &i in band.iter().step_by(3) {
        let i = i as usize;
        if i % w + 1 < w {
            sum += step(i, i + 1) as f64;
            count += 1;
        }
    }
    let beta = 1.0 / (2.0 * (sum / count.max(1) as f64) as f32).max(8.0);
    let mut g = Graph::new(band.len(), band.len() * 4);
    for (k, &i) in band.iter().enumerate() {
        let i = i as usize;
        let v = (pull[k] * 100.0) as i32;
        g.terminal(k, v.max(0), (-v).max(0));
        let (x, y) = (i % w, i / w);
        for (dx, dy, weight) in
            [(1i32, 0i32, 1.0f32), (0, 1, 1.0), (1, 1, 0.7), (-1, 1, 0.7), (-1, 0, 1.0), (0, -1, 1.0), (-1, -1, 0.7), (1, -1, 0.7)]
        {
            let (nx, ny) = (x as i32 + dx, y as i32 + dy);
            if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                continue;
            }
            let n = ny as usize * w + nx as usize;
            let cost = (weight * (600.0 * (-beta * step(i, n)).exp() + 20.0)) as i32;
            if node[n] == u32::MAX {
                // The neighbour has a fixed side.
                if rough[n] { g.terminal(k, cost, 0) } else { g.terminal(k, 0, cost) }
            } else if (dy, dx) > (0, 0) {
                g.edge(k, node[n] as usize, cost, cost);
            }
        }
    }
    g.solve();
    let mut out = rough.to_vec();
    for (k, &i) in band.iter().enumerate() {
        out[i as usize] = g.on_source_side(k);
    }
    out
}

/// Mean color and spread of the pixels on one side of a border.
type Side = ([f32; 3], f32);

/// Mean colors of the fixed pixels inside and outside of a border, for each block of pixels.
struct SideColors {
    block: usize,
    w: usize,
    inside: Vec<Option<Side>>,
    outside: Vec<Option<Side>>,
}

impl SideColors {
    fn new(img: &Surface, rough: &[bool], node: &[u32], reach: f32) -> Self {
        let (iw, ih) = (img.w as usize, img.h as usize);
        let block = (reach.ceil() as usize).max(4);
        let (w, h) = (iw.div_ceil(block), ih.div_ceil(block));
        // Sums of the color, of its square and of the number of pixels.
        let mut sums = vec![[[0.0f32; 5]; 2]; w * h];
        sums.par_chunks_mut(w).enumerate().for_each(|(by, row)| {
            for y in by * block..((by + 1) * block).min(ih) {
                for x in 0..iw {
                    let i = y * iw + x;
                    if node[i] != u32::MAX {
                        continue;
                    }
                    let p = &img.data[i * 4..][..4];
                    let c = lab(p[0], p[1], p[2]);
                    let s = &mut row[x / block][rough[i] as usize];
                    for k in 0..3 {
                        s[k] += c[k];
                    }
                    s[3] += c[0] * c[0] + c[1] * c[1] + c[2] * c[2];
                    s[4] += 1.0;
                }
            }
        });
        // The blocks around a pixel are at most two blocks away.
        let side = |side: usize| {
            (0..w * h)
                .into_par_iter()
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    let mut s = [0.0f32; 5];
                    for j in y.saturating_sub(2)..=(y + 2).min(h - 1) {
                        for i in x.saturating_sub(2)..=(x + 2).min(w - 1) {
                            s.iter_mut().zip(&sums[j * w + i][side]).for_each(|(a, b)| *a += b);
                        }
                    }
                    (s[4] >= 4.0).then(|| {
                        let m = [s[0] / s[4], s[1] / s[4], s[2] / s[4]];
                        let spread = s[3] / s[4] - m.iter().map(|v| v * v).sum::<f32>();
                        (m, spread.max(0.0) + 12.0)
                    })
                })
                .collect::<Vec<_>>()
        };
        Self { block, w, inside: side(1), outside: side(0) }
    }

    fn at(&self, x: usize, y: usize) -> (Option<Side>, Option<Side>) {
        let i = y / self.block * self.w + x / self.block;
        (self.inside[i], self.outside[i])
    }
}

const _: () = assert!(FEATURES >= 3);
