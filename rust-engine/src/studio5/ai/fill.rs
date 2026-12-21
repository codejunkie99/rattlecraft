//! Content-aware fill: patch-based synthesis from coarse to fine.
//!
//! The method alternates between two steps on an image pyramid (Wexler, Shechtman and Irani 2007):
//! find the most similar source patch for each patch that touches the hole, and set each pixel in
//! the hole to a weighted mean of the patches that cover it. The search is PatchMatch (Barnes et
//! al. 2009). A texture value next to the color helps in fine textures (Newson et al. 2014). At
//! the end, a smooth correction removes the color step at the border of the hole.

use rayon::prelude::*;

use super::img::{Area2, Plane, Rng, bounds, distance_to, round_u8};
use super::progress::Step;
use crate::rt_core::raster::Surface;

/// Half of the patch side: patches have 7 x 7 pixels.
const R: usize = 3;
const SIDE: usize = 2 * R + 1;
/// Rows in one parallel task of the search. A task reads the rows of other tasks from a copy.
const ROWS: usize = 24;

/// Red, green, blue and local texture strength.
type Px = [f32; 4];

/// How strongly the fill changes its colors to match the surroundings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColorMatch {
    None,
    /// A limited correction, sufficient for soft light changes.
    Default,
    High,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub color: ColorMatch,
    /// The largest rotation of a source patch in degrees. 0 keeps the direction.
    pub rotation: f32,
    /// Allows source patches in 80 % and 125 % size.
    pub scale: bool,
    /// Allows source patches that are mirrored left to right.
    pub mirror: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { color: ColorMatch::Default, rotation: 0.0, scale: false, mirror: false }
    }
}

/// An image from which patches come: the original or a rotated, scaled or mirrored copy.
struct Source {
    w: usize,
    px: Vec<Px>,
    /// True where a complete patch around the pixel is usable.
    center: Vec<bool>,
    h: usize,
}

/// One size of the image.
struct Level {
    w: usize,
    h: usize,
    px: Vec<Px>,
    hole: Vec<bool>,
    source: Vec<bool>,
}

/// The source patch of one target patch: number of the source image, x and y of the center.
type Match = [u16; 3];

/// Fills the pixels where `hole` is true. Patches come from pixels where `source` is true.
/// Pixels outside the hole do not change.
pub fn fill(image: &Surface, hole: &[bool], source: &[bool], opt: &Options, step: &Step) -> Result<Surface, String> {
    let (w, h) = (image.w as usize, image.h as usize);
    let Some(_) = bounds(w, h, |i| hole[i]) else { return Ok(image.clone_surface()) };
    if w < SIDE || h < SIDE {
        return Err(format!("The image must have at least {SIDE} x {SIDE} pixels"));
    }
    let first = first_level(image, hole, source);
    // This check must use the pixels of the level: transparent pixels are not in them.
    if !patch_centers(w, h, &first.source).contains(&true) {
        return Err("There is no area of 7 x 7 opaque pixels to copy from. Make the sampling area larger or the selection smaller. Transparent pixels cannot be copied.".into());
    }
    let mut levels = vec![first];
    loop {
        let l = &levels[levels.len() - 1];
        let depth = hole_depth(l);
        if depth <= 2.5 || l.w.min(l.h) < 6 * SIDE || levels.len() == 9 {
            break;
        }
        let next = smaller(l);
        if !patch_centers(next.w, next.h, &next.source).contains(&true) {
            break;
        }
        levels.push(next);
    }
    // The finest level has the most pixels, so the work grows by a factor of 4 for each level.
    let mut cost: Vec<f32> = (0..levels.len()).map(|i| 0.25f32.powi(i as i32) * if i == 0 { 1.0 } else { 2.0 }).collect();
    let all: f32 = cost.iter().sum();
    cost.iter_mut().for_each(|c| *c /= all);
    let last = levels.len() - 1;
    let mut done = 0.0;
    let mut found: Option<Field> = None;
    for k in (0..=last).rev() {
        let part = step.part(done, done + cost[k] * 0.95);
        done += cost[k] * 0.95;
        let sources = sources_of(&levels[k], opt);
        let level = &mut levels[k];
        let mut field = match &found {
            None => {
                diffuse(level);
                Field::random(level, &sources)
            }
            Some(coarse) => {
                let f = coarse.finer(level, &sources);
                f.vote(level, &sources, 1.0);
                f
            }
        };
        let rounds = if k == last { 12 } else { (k + 2).min(6) };
        for r in 0..rounds {
            part.set(r as f32 / rounds as f32)?;
            field.search(level, &sources, (k * 64 + r) as u64, if k == last { 3 } else { 2 });
            field.vote(level, &sources, if r + 1 == rounds && k == 0 { 0.12 } else { 1.0 });
        }
        if k == 0 {
            let voted = field.values(level, &sources, 1.0, true);
            match_colors(level, &voted, opt.color);
        }
        found = Some(field);
    }
    let mut out = image.clone_surface();
    let level = &levels[0];
    out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            if level.hole[y * w + x] {
                let p = level.px[y * w + x];
                row[x * 4..x * 4 + 4].copy_from_slice(&[round_u8(p[0]), round_u8(p[1]), round_u8(p[2]), 255]);
            }
        }
    });
    step.set(1.0)?;
    Ok(out)
}

fn first_level(image: &Surface, hole: &[bool], source: &[bool]) -> Level {
    let (w, h) = (image.w as usize, image.h as usize);
    let known: Vec<bool> = (0..w * h).map(|i| !hole[i] && image.data[i * 4 + 3] >= 250).collect();
    let y = super::img::luma(image);
    // The strength of the gradient, only from pairs of known pixels.
    let at = |i: usize, j: usize| if known[i] && known[j] { (y.data[i] - y.data[j]).abs() } else { 0.0 };
    let grad = Plane::from_fn(w, h, |x, yy| {
        let i = yy * w + x;
        (if x + 1 < w { at(i, i + 1) } else { 0.0 }) + (if yy + 1 < h { at(i, i + w) } else { 0.0 })
    });
    let n = Plane { w, h, data: known.iter().map(|k| *k as u8 as f32).collect() }.box_mean(2);
    let texture = grad.box_mean(2).zip(&n, |g, n| g / n.max(0.04));
    let px = (0..w * h)
        .into_par_iter()
        .with_min_len(4096)
        .map(|i| {
            if known[i] { [image.data[i * 4] as f32, image.data[i * 4 + 1] as f32, image.data[i * 4 + 2] as f32, texture.data[i]] } else { [0.0; 4] }
        })
        .collect();
    Level { w, h, px, hole: hole.to_vec(), source: (0..w * h).map(|i| source[i] && known[i]).collect() }
}

/// Half the size. A pixel that touches the hole belongs to the hole.
fn smaller(l: &Level) -> Level {
    let (w, h) = (l.w.div_ceil(2), l.h.div_ceil(2));
    let mut out = Level { w, h, px: vec![[0.0; 4]; w * h], hole: vec![false; w * h], source: vec![false; w * h] };
    for y in 0..h {
        for x in 0..w {
            let (mut sum, mut n) = ([0.0f32; 4], 0.0f32);
            let (mut hole, mut source) = (false, true);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let j = (y * 2 + dy).min(l.h - 1) * l.w + (x * 2 + dx).min(l.w - 1);
                hole |= l.hole[j];
                source &= l.source[j];
                if !l.hole[j] {
                    n += 1.0;
                    (0..4).for_each(|c| sum[c] += l.px[j][c]);
                }
            }
            let i = y * w + x;
            out.px[i] = sum.map(|v| v / n.max(1.0));
            out.hole[i] = hole;
            out.source[i] = source && !hole;
        }
    }
    out
}

/// The largest distance of a pixel in the hole to a known pixel.
fn hole_depth(l: &Level) -> f32 {
    let known: Vec<bool> = l.hole.iter().map(|h| !h).collect();
    distance_to(&known, l.w, l.h).data.iter().fold(0.0, |a, b| a.max(*b))
}

/// Marks the pixels that are the center of a patch with only usable pixels.
fn patch_centers(w: usize, h: usize, ok: &[bool]) -> Vec<bool> {
    let bad: Vec<bool> = ok.iter().map(|v| !v).collect();
    // Two passes with a sliding count: first along the rows, then along the columns.
    let run = |src: &[bool], w: usize, h: usize| -> Vec<bool> {
        let mut out = vec![true; w * h];
        for y in 0..h {
            let row = &src[y * w..(y + 1) * w];
            let mut last_bad = 0usize;
            for x in 0..w {
                if row[x] {
                    last_bad = x + 1;
                }
                if x + 1 >= SIDE {
                    out[y * w + x - R] = last_bad > x + 1 - SIDE;
                }
            }
        }
        out
    };
    let rows = run(&bad, w, h);
    let mut turned = vec![false; w * h];
    (0..h).for_each(|y| (0..w).for_each(|x| turned[x * h + y] = rows[y * w + x]));
    let columns = run(&turned, h, w);
    (0..w * h).map(|i| !columns[(i % w) * h + i / w]).collect()
}

/// The first guess: each layer of the hole gets the mean of its known neighbors.
fn diffuse(l: &mut Level) {
    let (w, h) = (l.w as isize, l.h as isize);
    let mut known: Vec<bool> = l.hole.iter().map(|v| !v).collect();
    let mut open: Vec<usize> = (0..l.hole.len()).filter(|i| l.hole[*i]).collect();
    while !open.is_empty() {
        let new: Vec<(usize, Px)> = open
            .iter()
            .filter_map(|i| {
                let (x, y) = (*i as isize % w, *i as isize / w);
                let (mut sum, mut n) = ([0.0f32; 4], 0.0f32);
                for dy in -2..=2 {
                    for dx in -2..=2 {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx >= 0 && ny >= 0 && nx < w && ny < h && known[(ny * w + nx) as usize] {
                            let k = 1.0 / (dx * dx + dy * dy) as f32;
                            n += k;
                            (0..4).for_each(|c| sum[c] += k * l.px[(ny * w + nx) as usize][c]);
                        }
                    }
                }
                (n > 0.0).then(|| (*i, sum.map(|v| v / n)))
            })
            .collect();
        if new.is_empty() {
            break;
        }
        for (i, p) in &new {
            l.px[*i] = *p;
            known[*i] = true;
        }
        open.retain(|i| !known[*i]);
    }
}

/// The original image and its changed copies.
fn sources_of(l: &Level, opt: &Options) -> Vec<Source> {
    let make = |w: usize, h: usize, px: Vec<Px>, ok: Vec<bool>| Source { w, h, center: patch_centers(w, h, &ok), px };
    let mut out = vec![make(l.w, l.h, l.px.clone(), l.source.clone())];
    // Reads the image at a turned and scaled position. The result is usable if all pixels that
    // take part in the interpolation are usable.
    let warp = |w: usize, h: usize, at: &(dyn Fn(f32, f32) -> (f32, f32) + Sync)| {
        let v: Vec<(Px, bool)> = (0..w * h)
            .into_par_iter()
            .with_min_len(1024)
            .map(|i| {
                let (x, y) = at((i % w) as f32, (i / w) as f32);
                let (x0, y0) = (x.floor(), y.floor());
                if x0 < 0.0 || y0 < 0.0 || x0 + 1.0 >= l.w as f32 || y0 + 1.0 >= l.h as f32 {
                    return ([0.0; 4], false);
                }
                let (fx, fy) = (x - x0, y - y0);
                let j = y0 as usize * l.w + x0 as usize;
                let near = [(j, (1.0 - fx) * (1.0 - fy)), (j + 1, fx * (1.0 - fy)), (j + l.w, (1.0 - fx) * fy), (j + l.w + 1, fx * fy)];
                (std::array::from_fn(|c| near.iter().map(|(j, k)| l.px[*j][c] * k).sum()), near.iter().all(|(j, k)| *k < 1e-4 || l.source[*j]))
            })
            .collect();
        make(w, h, v.iter().map(|v| v.0).collect(), v.iter().map(|v| v.1).collect())
    };
    if opt.mirror {
        let mut px = l.px.clone();
        let mut ok = l.source.clone();
        px.chunks_mut(l.w).for_each(|r| r.reverse());
        ok.chunks_mut(l.w).for_each(|r| r.reverse());
        out.push(make(l.w, l.h, px, ok));
    }
    let (cx, cy) = (l.w as f32 * 0.5 - 0.5, l.h as f32 * 0.5 - 0.5);
    if opt.rotation > 0.0 {
        // Six directions cover the allowed range.
        for k in [-3.0f32, -2.0, -1.0, 1.0, 2.0, 3.0] {
            let (s, c) = (opt.rotation.min(180.0) * k / 3.0).to_radians().sin_cos();
            out.push(warp(l.w, l.h, &move |x, y| (cx + c * (x - cx) - s * (y - cy), cy + s * (x - cx) + c * (y - cy))));
        }
    }
    if opt.scale {
        for k in [0.8f32, 1.25] {
            let (w, h) = (((l.w as f32 * k) as usize).max(1), ((l.h as f32 * k) as usize).max(1));
            out.push(warp(w, h, &move |x, y| ((x + 0.5) / k - 0.5, (y + 0.5) / k - 0.5)));
        }
    }
    out
}

/// The nearest source patch of each target patch.
struct Field {
    w: usize,
    /// Rows of target patch centers: the row and its centers.
    rows: Vec<(usize, Vec<u16>)>,
    /// For each pixel, the position in `found`, or `NONE`.
    index: Vec<u32>,
    found: Vec<(Match, f32)>,
}

const NONE: u32 = u32::MAX;

impl Field {
    /// The target patches: all patches in the image that contain a pixel of the hole.
    fn empty(l: &Level) -> Field {
        let near = distance_like(&l.hole, l.w, l.h);
        let mut rows = Vec::new();
        let mut index = vec![NONE; l.w * l.h];
        let mut n = 0u32;
        for y in R..l.h - R {
            let xs: Vec<u16> = (R..l.w - R).filter(|x| near[y * l.w + x]).map(|x| x as u16).collect();
            for x in &xs {
                index[y * l.w + *x as usize] = n;
                n += 1;
            }
            if !xs.is_empty() {
                rows.push((y, xs));
            }
        }
        Field { w: l.w, rows, index, found: vec![([0; 3], f32::INFINITY); n as usize] }
    }

    fn random(l: &Level, sources: &[Source]) -> Field {
        let mut f = Self::empty(l);
        let list = centers(sources);
        let mut rng = Rng(0x5eed);
        for (m, _) in f.found.iter_mut() {
            *m = list[rng.below(list.len())];
        }
        f
    }

    /// Transfers the matches to a level with two times the size.
    fn finer(&self, l: &Level, sources: &[Source]) -> Field {
        let mut f = Self::empty(l);
        let list = centers(sources);
        let mut rng = Rng(0xf11e);
        let ch = self.index.len() / self.w;
        for (y, xs) in &f.rows {
            for x in xs {
                let x = *x as usize;
                // Near the image border, the nearest coarse patch gives the match.
                let (cx, cy) = ((x / 2).clamp(R, self.w - R - 1), (*y / 2).clamp(R, ch - R - 1));
                let from = self.index[cy * self.w + cx];
                let mut m = list[rng.below(list.len())];
                if from != NONE {
                    let [k, sx, sy] = self.found[from as usize].0;
                    let s = &sources[k as usize];
                    let nx = (sx as isize * 2 + x as isize - cx as isize * 2).clamp(0, s.w as isize - 1) as usize;
                    let ny = (sy as isize * 2 + *y as isize - cy as isize * 2).clamp(0, s.h as isize - 1) as usize;
                    // A position that is not usable moves to a usable one nearby.
                    'near: for r in 0..4isize {
                        for dy in -r..=r {
                            for dx in -r..=r {
                                let (qx, qy) = (nx as isize + dx, ny as isize + dy);
                                if qx >= 0 && qy >= 0 && (qx as usize) < s.w && (qy as usize) < s.h && s.center[qy as usize * s.w + qx as usize] {
                                    m = [k, qx as u16, qy as u16];
                                    break 'near;
                                }
                            }
                        }
                    }
                }
                f.found[f.index[y * l.w + x] as usize].0 = m;
            }
        }
        f
    }

    /// Improves the matches: a patch tests the shifted matches of its neighbors, and random
    /// positions at growing accuracy around its own match.
    fn search(&mut self, l: &Level, sources: &[Source], seed: u64, passes: usize) {
        let list = centers(sources);
        // The colors changed since the last search, so all costs are new.
        let index = &self.index;
        let w = self.w;
        self.found = self
            .rows
            .par_iter()
            .flat_map_iter(|(y, xs)| {
                let found = &self.found;
                xs.iter().map(move |x| {
                    let m = found[index[y * w + *x as usize] as usize].0;
                    (m, cost(l, *x as usize, *y, sources, m, f32::INFINITY))
                })
            })
            .collect();
        for pass in 0..passes {
            let old = &self.found;
            let forward = pass % 2 == 0;
            let new: Vec<Vec<(Match, f32)>> = self
                .rows
                .par_chunks(ROWS)
                .map(|rows| {
                    let first = index[rows[0].0 * w + rows[0].1[0] as usize] as usize;
                    let count: usize = rows.iter().map(|r| r.1.len()).sum();
                    let mut mine = old[first..first + count].to_vec();
                    let mut visit = |y: usize, x: usize| {
                        let at = index[y * w + x] as usize;
                        let (mut best, mut low) = mine[at - first];
                        let mut rng = Rng(seed ^ ((pass as u64) << 56) ^ ((y as u64) << 28) ^ x as u64);
                        let d: isize = if forward { -1 } else { 1 };
                        for (nx, ny) in [(x as isize + d, y as isize), (x as isize, y as isize + d)] {
                            let j = index[(ny * w as isize + nx) as usize];
                            if j == NONE {
                                continue;
                            }
                            let j = j as usize;
                            let m = if (first..first + count).contains(&j) { mine[j - first].0 } else { old[j].0 };
                            try_match(l, x, y, sources, m[0], m[1] as isize + x as isize - nx, m[2] as isize + y as isize - ny, &mut best, &mut low);
                        }
                        for _ in 0..2 {
                            let m = list[rng.below(list.len())];
                            try_match(l, x, y, sources, m[0], m[1] as isize, m[2] as isize, &mut best, &mut low);
                        }
                        let s = &sources[best[0] as usize];
                        let mut r = (s.w.max(s.h) / 4) as isize;
                        while r >= 1 {
                            let (dx, dy) = (rng.below(2 * r as usize + 1) as isize - r, rng.below(2 * r as usize + 1) as isize - r);
                            try_match(l, x, y, sources, best[0], best[1] as isize + dx, best[2] as isize + dy, &mut best, &mut low);
                            r /= 3;
                        }
                        mine[at - first] = (best, low);
                    };
                    if forward {
                        rows.iter().for_each(|(y, xs)| xs.iter().for_each(|x| visit(*y, *x as usize)));
                    } else {
                        rows.iter().rev().for_each(|(y, xs)| xs.iter().rev().for_each(|x| visit(*y, *x as usize)));
                    }
                    mine
                })
                .collect();
            self.found = new.concat();
        }
    }

    /// Sets the pixels in the hole to the weighted mean of the patches.
    fn vote(&self, l: &mut Level, sources: &[Source], sharp: f32) {
        let v = self.values(l, sources, sharp, false);
        for (i, p) in v {
            l.px[i] = p;
        }
    }

    /// The weighted mean of the source patches that cover each pixel of the hole, or, with
    /// `ring`, each known pixel next to the hole. A small `sharp` prefers the best patch.
    fn values(&self, l: &Level, sources: &[Source], sharp: f32, ring: bool) -> Vec<(usize, Px)> {
        let (w, h) = (l.w, l.h);
        let mut costs: Vec<f32> = self.found.iter().map(|f| f.1).filter(|c| c.is_finite()).collect();
        let sigma = (super::img::quantile(&mut costs, 0.75) * sharp).max(1.0);
        let wanted = |x: usize, y: usize| {
            let i = y * w + x;
            if !ring {
                return l.hole[i];
            }
            let next = |c: bool, j: usize| c && l.hole[j];
            !l.hole[i] && (next(x > 0, i.wrapping_sub(1)) || next(x + 1 < w, i + 1) || next(y > 0, i.wrapping_sub(w)) || next(y + 1 < h, i + w))
        };
        (0..h)
            .into_par_iter()
            .flat_map_iter(|y| {
                let mut out = Vec::new();
                for x in (0..w).filter(|x| wanted(*x, y)) {
                    let (mut sum, mut n, mut low) = ([0.0f32; 4], 0.0f32, f32::INFINITY);
                    let mut terms: [(f32, Px); SIDE * SIDE] = [(f32::INFINITY, [0.0; 4]); SIDE * SIDE];
                    let mut count = 0;
                    for cy in y.saturating_sub(R)..=(y + R).min(h - 1) {
                        for cx in x.saturating_sub(R)..=(x + R).min(w - 1) {
                            let j = self.index[cy * w + cx];
                            if j == NONE {
                                continue;
                            }
                            let ([k, sx, sy], c) = self.found[j as usize];
                            let s = &sources[k as usize];
                            // A match is always the center of a complete patch.
                            let p = s.px[(sy as usize + y - cy) * s.w + sx as usize + x - cx];
                            let c = if c.is_finite() { c } else { sigma };
                            terms[count] = (c, p);
                            count += 1;
                            low = low.min(c);
                        }
                    }
                    for (c, p) in &terms[..count] {
                        let k = (-(c - low) / (2.0 * sigma)).exp();
                        n += k;
                        (0..4).for_each(|q| sum[q] += k * p[q]);
                    }
                    if n > 0.0 {
                        out.push((y * w + x, sum.map(|v| v / n)));
                    }
                }
                out
            })
            .collect()
    }
}

/// All usable patch centers of all sources.
fn centers(sources: &[Source]) -> Vec<Match> {
    let mut out = Vec::new();
    for (k, s) in sources.iter().enumerate() {
        out.extend(s.center.iter().enumerate().filter(|(_, c)| **c).map(|(i, _)| [k as u16, (i % s.w) as u16, (i / s.w) as u16]));
    }
    out
}

/// True for pixels at most `R` pixels away from the hole in x and in y.
fn distance_like(hole: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut out = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            if hole[y * w + x] {
                // Only the first and last pixel of a run need the full square.
                let inner = x > 0
                    && x + 1 < w
                    && y > 0
                    && y + 1 < h
                    && hole[y * w + x - 1]
                    && hole[y * w + x + 1]
                    && hole[(y - 1) * w + x]
                    && hole[(y + 1) * w + x];
                if inner {
                    out[y * w + x] = true;
                    continue;
                }
                for yy in y.saturating_sub(R)..=(y + R).min(h - 1) {
                    out[yy * w + x.saturating_sub(R)..=yy * w + (x + R).min(w - 1)].fill(true);
                }
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn try_match(l: &Level, x: usize, y: usize, sources: &[Source], k: u16, sx: isize, sy: isize, best: &mut Match, low: &mut f32) {
    let s = &sources[k as usize];
    if sx < 0 || sy < 0 || sx as usize >= s.w || sy as usize >= s.h || !s.center[sy as usize * s.w + sx as usize] {
        return;
    }
    let m = [k, sx as u16, sy as u16];
    if m == *best {
        return;
    }
    let c = cost(l, x, y, sources, m, *low);
    if c < *low {
        *low = c;
        *best = m;
    }
}

/// The sum of the squared differences of two patches. Stops when the sum is above `limit`.
fn cost(l: &Level, x: usize, y: usize, sources: &[Source], [k, sx, sy]: Match, limit: f32) -> f32 {
    let s = &sources[k as usize];
    let mut sum = 0.0f32;
    for d in 0..SIDE {
        let a = &l.px[(y + d - R) * l.w + x - R..][..SIDE];
        let b = &s.px[(sy as usize + d - R) * s.w + sx as usize - R..][..SIDE];
        let mut part = [0.0f32; 4];
        for (a, b) in a.iter().zip(b) {
            for c in 0..4 {
                let e = a[c] - b[c];
                part[c] += e * e;
            }
        }
        sum += part[0] + part[1] + part[2] + part[3];
        if sum >= limit {
            return sum;
        }
    }
    sum
}

/// Adds a smooth field to the filled pixels, so that the colors agree at the border of the hole.
fn match_colors(l: &mut Level, ring: &[(usize, Px)], mode: ColorMatch) {
    let limit = match mode {
        ColorMatch::None => return,
        ColorMatch::Default => 24.0,
        ColorMatch::High => 255.0,
    };
    let mut fixed: Vec<Option<[f32; 3]>> = vec![None; l.w * l.h];
    for (i, p) in ring {
        // Large differences are edges that the fill continues. They are not a change of light.
        fixed[*i] = Some(std::array::from_fn(|c| {
            let d = l.px[*i][c] - p[c];
            d.clamp(-limit, limit) * if mode == ColorMatch::High { 1.0 } else { 1.0 / (1.0 + (d / 40.0).powi(4)) }
        }));
    }
    let field = membrane(l.w, l.h, &l.hole, &fixed);
    for (i, d) in field.iter().enumerate().filter(|(i, _)| l.hole[*i]) {
        (0..3).for_each(|c| l.px[i][c] += d[c]);
    }
}

/// The smoothest field in `inside` that agrees with the fixed values next to it (the Laplace
/// equation). A coarse solution gives the start for each finer size.
pub fn membrane(w: usize, h: usize, inside: &[bool], fixed: &[Option<[f32; 3]>]) -> Vec<[f32; 3]> {
    let mut v = vec![[0.0f32; 3]; w * h];
    if w > 4 && h > 4 {
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let (mut ci, mut cf) = (vec![false; cw * ch], vec![None; cw * ch]);
        for y in 0..ch {
            for x in 0..cw {
                let (mut sum, mut n, mut any) = ([0.0f32; 3], 0.0f32, false);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let j = (y * 2 + dy).min(h - 1) * w + (x * 2 + dx).min(w - 1);
                    any |= inside[j];
                    if let Some(f) = fixed[j] {
                        n += 1.0;
                        (0..3).for_each(|c| sum[c] += f[c]);
                    }
                }
                // A cell with fixed pixels stays fixed, so a thin part keeps its values.
                if n > 0.0 {
                    cf[y * cw + x] = Some(sum.map(|s| s / n));
                } else {
                    ci[y * cw + x] = any;
                }
            }
        }
        if ci.contains(&true) || cf.iter().any(Option::is_some) {
            let coarse = membrane(cw, ch, &ci, &cf);
            v.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    if inside[y * w + x] {
                        *o = coarse[(y / 2) * cw + x / 2];
                    }
                }
            });
        }
    }
    for (v, f) in v.iter_mut().zip(fixed) {
        if let Some(f) = f {
            *v = *f;
        }
    }
    let cells: [Vec<u32>; 2] = std::array::from_fn(|k| (0..w * h).filter(|i| inside[*i] && (i % w + i / w) % 2 == k).map(|i| i as u32).collect());
    // Two groups like the fields of a chess board: a pixel depends only on the other group.
    for _ in 0..30 {
        for list in &cells {
            let new: Vec<[f32; 3]> = list
                .par_iter()
                .with_min_len(1024)
                .map(|i| {
                    let i = *i as usize;
                    let (x, y) = (i % w, i / w);
                    let (mut sum, mut n) = ([0.0f32; 3], 0.0f32);
                    let mut add = |j: usize| {
                        if inside[j] || fixed[j].is_some() {
                            n += 1.0;
                            (0..3).for_each(|c| sum[c] += v[j][c]);
                        }
                    };
                    if x > 0 {
                        add(i - 1);
                    }
                    if x + 1 < w {
                        add(i + 1);
                    }
                    if y > 0 {
                        add(i - w);
                    }
                    if y + 1 < h {
                        add(i + w);
                    }
                    if n == 0.0 { v[i] } else { std::array::from_fn(|c| v[i][c] + 1.5 * (sum[c] / n - v[i][c])) }
                })
                .collect();
            for (i, p) in list.iter().zip(new) {
                v[*i as usize] = p;
            }
        }
    }
    v
}

/// Fills a hole and reads only a part of the image near it: the time depends on the size of the
/// hole, not on the size of the image. `reach` is the width of the sampling area around the hole
/// in pixels; without it, the size of the hole gives the width.
pub fn fill_near(image: &Surface, hole: &[bool], source: &[bool], reach: Option<usize>, opt: &Options, step: &Step) -> Result<Surface, String> {
    let (w, h) = (image.w as usize, image.h as usize);
    let Some(b) = bounds(w, h, |i| hole[i]) else { return Ok(image.clone_surface()) };
    let auto = (b.w().max(b.h())).clamp(80, 500);
    let area: Area2 = b.grown(reach.unwrap_or(auto).max(SIDE + 1), w, h);
    let (aw, ah) = (area.w(), area.h());
    let mut part = Surface::blank(aw as u32, ah as u32);
    let (mut ph, mut ps) = (vec![false; aw * ah], vec![false; aw * ah]);
    for y in 0..ah {
        let from = (y + area.y0) * w + area.x0;
        part.data[y * aw * 4..(y + 1) * aw * 4].copy_from_slice(&image.data[from * 4..(from + aw) * 4]);
        ph[y * aw..(y + 1) * aw].copy_from_slice(&hole[from..from + aw]);
        ps[y * aw..(y + 1) * aw].copy_from_slice(&source[from..from + aw]);
    }
    let done = fill(&part, &ph, &ps, opt, step)?;
    let mut out = image.clone_surface();
    for y in 0..ah {
        let to = (y + area.y0) * w + area.x0;
        for x in (0..aw).filter(|x| ph[y * aw + x]) {
            out.data[(to + x) * 4..(to + x) * 4 + 4].copy_from_slice(&done.data[(y * aw + x) * 4..(y * aw + x) * 4 + 4]);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::progress::{CANCELLED, Progress};
    use super::super::testimg::psnr_where;
    use super::*;

    fn picture(w: usize, h: usize, f: impl Fn(f32, f32) -> [f32; 3]) -> Surface {
        let mut s = Surface::blank(w as u32, h as u32);
        for (i, p) in s.data.chunks_exact_mut(4).enumerate() {
            let c = f((i % w) as f32, (i / w) as f32);
            p.copy_from_slice(&[round_u8(c[0]), round_u8(c[1]), round_u8(c[2]), 255]);
        }
        s
    }

    /// Fills a rectangle and returns the error against the original in dB.
    fn restore(s: &Surface, r: [usize; 4], opt: &Options) -> f32 {
        let (w, h) = (s.w as usize, s.h as usize);
        let hole: Vec<bool> = (0..w * h).map(|i| (r[0]..r[2]).contains(&(i % w)) && (r[1]..r[3]).contains(&(i / w))).collect();
        let mut broken = s.clone_surface();
        for (p, h) in broken.data.chunks_exact_mut(4).zip(&hole) {
            if *h {
                p.copy_from_slice(&[255, 0, 255, 255]);
            }
        }
        let out = fill(&broken, &hole, &vec![true; w * h], opt, &Progress::default().whole()).unwrap();
        for (i, h) in hole.iter().enumerate().filter(|(_, h)| !**h) {
            assert!(!h && out.data[i * 4..i * 4 + 4] == broken.data[i * 4..i * 4 + 4], "a pixel outside the hole changed");
        }
        psnr_where(&out, s, |i| hole[i])
    }

    #[test]
    fn a_periodic_texture_is_restored() {
        let s = picture(160, 120, |x, y| {
            let tile = (x as i32 % 16 < 8) != (y as i32 % 12 < 6);
            let c = if tile { 200.0 } else { 70.0 };
            [c, c * 0.8, 40.0 + (x as i32 % 16) as f32 * 6.0]
        });
        let v = restore(&s, [60, 40, 100, 76], &Options::default());
        assert!(v > 30.0, "PSNR {v}");
    }

    #[test]
    fn a_straight_edge_and_a_soft_gradient_continue_through_the_hole() {
        let s = picture(160, 120, |x, y| if y + 0.4 * x > 90.0 { [60.0 + x * 0.3, 90.0, 60.0] } else { [150.0 + x * 0.3, 180.0, 230.0] });
        let v = restore(&s, [60, 40, 92, 80], &Options::default());
        assert!(v > 24.0, "PSNR {v}");
    }

    #[test]
    fn mirrored_and_rotated_patches_are_available() {
        let s = picture(120, 90, |x, y| [(x * 1.5).min(255.0), y * 2.0, 90.0]);
        for opt in [Options { mirror: true, ..Default::default() }, Options { rotation: 30.0, scale: true, ..Default::default() }] {
            let v = restore(&s, [50, 30, 74, 54], &opt);
            assert!(v > 22.0, "PSNR {v}");
        }
    }

    #[test]
    fn the_membrane_agrees_with_a_linear_field() {
        let (w, h) = (60, 44);
        let inside: Vec<bool> = (0..w * h).map(|i| (10..50).contains(&(i % w)) && (8..36).contains(&(i / w))).collect();
        let truth = |i: usize| [(i % w) as f32, (i / w) as f32 * 2.0, 5.0];
        let fixed: Vec<Option<[f32; 3]>> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                (!inside[i] && x > 0 && y > 0 && x + 1 < w && y + 1 < h).then(|| truth(i))
            })
            .collect();
        let v = membrane(w, h, &inside, &fixed);
        let worst = (0..w * h).filter(|i| inside[*i]).map(|i| (0..3).map(|c| (v[i][c] - truth(i)[c]).abs()).fold(0.0, f32::max)).fold(0.0, f32::max);
        assert!(worst < 0.8, "{worst}");
    }

    #[test]
    fn unusual_holes_give_an_error_or_a_result() {
        let s = picture(40, 30, |x, _| [x * 5.0, 10.0, 10.0]);
        let p = Progress::default();
        let all = vec![true; 1200];
        let opt = Options::default();
        assert!(fill(&s, &all, &all, &opt, &p.whole()).is_err(), "no source");
        assert_eq!(fill(&s, &vec![false; 1200], &all, &opt, &p.whole()).unwrap().data, s.data);
        // A hole at the image border, as for a larger canvas.
        let side: Vec<bool> = (0..1200).map(|i| i % 40 >= 28).collect();
        let out = fill(&s, &side, &all, &opt, &p.whole()).unwrap();
        assert!(out.data.chunks_exact(4).all(|p| p[3] == 255));
        p.start();
        p.cancel();
        assert_eq!(fill(&s, &side, &all, &opt, &p.whole()).err(), Some(CANCELLED.into()));
        let tiny = Surface::blank(3, 3);
        assert!(fill(&tiny, &[true; 9], &[true; 9], &opt, &Progress::default().whole()).is_err());
    }

    #[test]
    fn transparent_pixels_are_not_copied() {
        let (w, h) = (32usize, 22usize);
        let hole: Vec<bool> = (0..w * h).map(|i| i % w < 4 || i / w >= h - 3).collect();
        let run = |alpha: fn(usize) -> u8, near: bool| {
            let mut s = picture(w, h, |x, y| [x * 4.0, y * 5.0, 90.0]);
            s.data.chunks_exact_mut(4).enumerate().for_each(|(i, p)| p[3] = alpha(i % w));
            let (all, opt, progress) = (vec![true; w * h], Options::default(), Progress::default());
            if near { fill_near(&s, &hole, &all, None, &opt, &progress.whole()) } else { fill(&s, &hole, &all, &opt, &progress.whole()) }
        };
        for near in [false, true] {
            // Transparent, half transparent, and opaque stripes that are smaller than a patch.
            let alphas: [fn(usize) -> u8; 3] = [|_| 0, |_| 201, |x| if x % 7 == 0 { 0 } else { 255 }];
            for alpha in alphas {
                assert!(run(alpha, near).is_err_and(|e| e.contains("opaque")));
            }
            // A small opaque area is sufficient.
            let out = run(|x| if (8..16).contains(&x) { 255 } else { 0 }, near).unwrap();
            assert!(hole.iter().zip(out.data.chunks_exact(4)).all(|(h, p)| !h || p[3] == 255));
        }
    }

    #[test]
    fn the_result_is_the_same_with_one_and_with_three_threads() {
        let s = picture(120, 90, |x, y| [120.0 + 60.0 * (x * 0.7).sin(), 100.0 + 50.0 * (y * 0.5).cos(), 90.0]);
        let hole: Vec<bool> = (0..120 * 90).map(|i| (40..80).contains(&(i % 120)) && (30..60).contains(&(i / 120))).collect();
        let run = |n| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap();
            pool.install(|| fill(&s, &hole, &vec![true; 120 * 90], &Options::default(), &Progress::default().whole()).unwrap().data)
        };
        assert_eq!(run(1), run(3));
    }
}
