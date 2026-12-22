//! Fills a hole with patches from the picture around it.
//!
//! The method works from a small version of the picture to the full size. On each size it
//! repeats two steps: find the best source patch for each patch that touches the hole, and
//! compute each hole pixel from the patches that cover it. The search combines the results of
//! the neighbors with random tries. Each random number depends on the position, so the result
//! does not depend on the number of threads.
//!
//! On the full size, each pixel takes the source of its own patch. A gradient-domain solution
//! then removes the seams between the parts.

use rayon::prelude::*;

use super::canvas::{Bounds, CLEAR, Px};
use super::noise::hash;
use super::region::distance_to;
use super::solver::{System, V4};

/// The largest number of hole pixels.
pub const MAX_HOLE: usize = 4_000_000;

/// The task: a grid of pixels with a hole.
pub struct Fill<'a> {
    pub w: usize,
    pub px: &'a [Px],
    /// The pixels to compute.
    pub hole: &'a [bool],
    /// The pixels outside the hole that have a useful color.
    pub known: &'a [bool],
    /// The pixels that can be a source. A source must also be known.
    pub source: &'a [bool],
    pub guide: Option<Guide>,
    pub seed: u32,
}

/// Limits the sources to a place near one offset.
#[derive(Clone, Copy, Debug)]
pub struct Guide {
    /// From a hole pixel to its preferred source.
    pub offset: (i32, i32),
    /// The largest distance from the preferred source, in pixels.
    pub freedom: i32,
}

/// The result for each pixel of the grid. Only the hole pixels have a meaning.
pub struct Filled {
    /// The source colors without a change.
    pub copied: Vec<Px>,
    /// The colors without visible seams between the parts and at the border of the hole.
    pub joined: Vec<Px>,
}

struct Level {
    w: usize,
    h: usize,
    /// The color, and as fourth value the trust in it: 1 for known pixels, less inside the
    /// hole, 0 for pixels without a color.
    px: Vec<Px>,
    hole: Vec<bool>,
    known: Vec<bool>,
    source: Vec<bool>,
}

type Pos = [i32; 2];

/// Patch centers: which are targets, and which can be a source.
struct Search {
    r: i32,
    target: Vec<bool>,
    center: Vec<bool>,
    centers: Vec<Pos>,
    guide: Option<Guide>,
    seed: u32,
}

impl Level {
    fn at(&self, x: i32, y: i32) -> usize {
        y as usize * self.w + x as usize
    }

    /// The grid at half the size.
    fn half(&self) -> Level {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let n = w * h;
        let mut l = Level { w, h, px: vec![CLEAR; n], hole: vec![false; n], known: vec![false; n], source: vec![false; n] };
        for y in 0..h {
            for x in 0..w {
                let (mut sum, mut count, mut hole, mut source) = ([0.0f32; 3], 0.0f32, false, true);
                for v in 2 * y..(2 * y + 2).min(self.h) {
                    for u in 2 * x..(2 * x + 2).min(self.w) {
                        let i = v * self.w + u;
                        hole |= self.hole[i];
                        source &= self.source[i];
                        if self.known[i] {
                            count += 1.0;
                            for c in 0..3 {
                                sum[c] += self.px[i][c];
                            }
                        }
                    }
                }
                let i = y * w + x;
                l.hole[i] = hole;
                l.known[i] = !hole && count > 0.0;
                l.source[i] = source;
                if count > 0.0 {
                    l.px[i] = [sum[0] / count, sum[1] / count, sum[2] / count, 1.0];
                }
            }
        }
        l
    }

    fn set_trust(&mut self) {
        let from: Vec<bool> = self.hole.iter().map(|h| !h).collect();
        let d = distance_to(&from, self.w);
        for i in 0..self.px.len() {
            self.px[i][3] = if self.hole[i] { 1.3f32.powf(-d[i]).max(0.02) } else { self.known[i] as u8 as f32 };
        }
    }

    /// Fills the hole with a smooth surface between the known neighbors.
    fn smooth_start(&mut self) {
        let (w, n) = (self.w, self.px.len());
        let mut sys = System::new(w, self.h, self.hole.clone());
        sys.connect(|_, _| (1.0, [0.0; 4]));
        let (mut mean, mut count) = ([0.0f32; 3], 0.0f32);
        for i in 0..n {
            if self.known[i] {
                count += 1.0;
                for c in 0..3 {
                    mean[c] += (self.px[i][c] - mean[c]) / count;
                }
            }
        }
        for i in 0..n {
            if self.hole[i] {
                sys.tie(i, 1e-5, [mean[0], mean[1], mean[2], 0.0]);
                for j in around(i, w, n) {
                    if self.known[j] {
                        sys.connect_known(i, 1.0, self.px[j]);
                    }
                }
            }
        }
        let mut x = vec![[0.0; 4]; n];
        sys.solve(&mut x, 1e-4, 60);
        for i in 0..n {
            if self.hole[i] {
                let trust = self.px[i][3];
                self.px[i] = [x[i][0], x[i][1], x[i][2], trust];
            }
        }
    }

    /// The mean difference between the patch around `t` and the patch around `s`, with the
    /// trust of the target pixels as weight. Stops early above `limit`.
    fn cost(&self, r: i32, t: Pos, s: Pos, limit: f32) -> f32 {
        let (x0, x1) = ((-r).max(-t[0]), r.min(self.w as i32 - 1 - t[0]));
        let (y0, y1) = ((-r).max(-t[1]), r.min(self.h as i32 - 1 - t[1]));
        let n = (x1 - x0 + 1) as usize;
        let mut weight = 1e-6f32;
        for dy in y0..=y1 {
            let a = self.at(t[0] + x0, t[1] + dy);
            weight += self.px[a..a + n].iter().map(|p| p[3]).sum::<f32>();
        }
        let stop = limit * weight;
        let mut sum = 0.0f32;
        for dy in y0..=y1 {
            let (a, b) = (self.at(t[0] + x0, t[1] + dy), self.at(s[0] + x0, s[1] + dy));
            for (p, q) in self.px[a..a + n].iter().zip(&self.px[b..b + n]) {
                let (d0, d1, d2) = (p[0] - q[0], p[1] - q[1], p[2] - q[2]);
                sum += p[3] * (d0 * d0 + d1 * d1 + d2 * d2);
            }
            if sum > stop {
                return f32::MAX;
            }
        }
        sum / weight
    }
}

/// The neighbors of cell `i` in a grid with `n` cells and the width `w`.
pub fn around(i: usize, w: usize, n: usize) -> impl Iterator<Item = usize> {
    let x = i % w;
    [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (i >= w).then(|| i - w), (i + w < n).then(|| i + w)].into_iter().flatten()
}

impl Search {
    fn new(l: &Level, r: i32, guide: Option<Guide>, seed: u32) -> Search {
        let n = l.w * l.h;
        // Sums over rectangles tell at once if a patch contains only source pixels.
        let sums = |f: &dyn Fn(usize) -> bool| {
            let mut s = vec![0u32; (l.w + 1) * (l.h + 1)];
            for y in 0..l.h {
                let mut row = 0;
                for x in 0..l.w {
                    row += f(y * l.w + x) as u32;
                    s[(y + 1) * (l.w + 1) + x + 1] = s[y * (l.w + 1) + x + 1] + row;
                }
            }
            s
        };
        let (bad, holes) = (sums(&|i| !(l.source[i] && l.known[i])), sums(&|i| l.hole[i]));
        let count = |s: &[u32], x: i32, y: i32| {
            let (x0, y0) = ((x - r).max(0) as usize, (y - r).max(0) as usize);
            let (x1, y1) = (((x + r + 1) as usize).min(l.w), ((y + r + 1) as usize).min(l.h));
            let k = l.w + 1;
            s[y1 * k + x1] + s[y0 * k + x0] - s[y0 * k + x1] - s[y1 * k + x0]
        };
        let (mut target, mut center, mut centers) = (vec![false; n], vec![false; n], Vec::new());
        for y in 0..l.h as i32 {
            for x in 0..l.w as i32 {
                let i = l.at(x, y);
                target[i] = count(&holes, x, y) > 0;
                if x >= r && y >= r && x + r < l.w as i32 && y + r < l.h as i32 && count(&bad, x, y) == 0 {
                    center[i] = true;
                    centers.push([x, y]);
                }
            }
        }
        Search { r, target, center, centers, guide, seed }
    }

    fn valid(&self, l: &Level, t: Pos, s: Pos) -> bool {
        s[0] >= 0
            && s[1] >= 0
            && s[0] < l.w as i32
            && s[1] < l.h as i32
            && self.center[l.at(s[0], s[1])]
            && self.guide.is_none_or(|g| (s[0] - t[0] - g.offset.0).abs() <= g.freedom && (s[1] - t[1] - g.offset.1).abs() <= g.freedom)
    }

    fn random(&self, t: Pos, k: u32) -> u32 {
        hash(t[0] as u32 | (t[1] as u32) << 16, k, self.seed)
    }

    /// A start value for a target without a source.
    fn any(&self, l: &Level, t: Pos) -> Pos {
        if let Some(g) = self.guide {
            // First the preferred place, then random places in the permitted square.
            for k in 0..60u32 {
                let span = 2 * g.freedom + 1;
                let far = |v: u32| if k == 0 { 0 } else { (v % span.max(1) as u32) as i32 - g.freedom };
                let s = [t[0] + g.offset.0 + far(self.random(t, 2 * k)), t[1] + g.offset.1 + far(self.random(t, 2 * k + 1))];
                if self.valid(l, t, s) {
                    return s;
                }
            }
        }
        self.centers[self.random(t, 999) as usize % self.centers.len()]
    }

    fn costs(&self, l: &Level, nnf: &[Pos]) -> Vec<f32> {
        let mut out = vec![f32::MAX; nnf.len()];
        out.par_chunks_mut(l.w).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let i = y * l.w + x;
                if self.target[i] {
                    *o = l.cost(self.r, [x as i32, y as i32], nnf[i], f32::MAX);
                }
            }
        });
        out
    }

    /// Improves the source of each target patch. Each pass reads only the result of the pass
    /// before, so the threads do not change the result.
    fn improve(&self, l: &Level, nnf: &mut Vec<Pos>, cost: &mut Vec<f32>, round: u32) {
        let far = l.w.max(l.h) as i32;
        for (pass, step) in [8, 4, 2, 1].into_iter().enumerate() {
            let next: Vec<(Pos, f32)> = (0..l.w * l.h)
                .into_par_iter()
                .with_min_len(256)
                .map(|i| {
                    let (mut best, mut low) = (nnf[i], cost[i]);
                    if !self.target[i] || low <= 0.0 {
                        return (best, low);
                    }
                    let t = [(i % l.w) as i32, (i / l.w) as i32];
                    let mut consider = |s: Pos| {
                        if s != best && self.valid(l, t, s) {
                            let c = l.cost(self.r, t, s, low);
                            if c < low {
                                (best, low) = (s, c);
                            }
                        }
                    };
                    for (dx, dy) in [(step, 0), (-step, 0), (0, step), (0, -step)] {
                        let (x, y) = (t[0] + dx, t[1] + dy);
                        if x >= 0 && y >= 0 && x < l.w as i32 && y < l.h as i32 && self.target[l.at(x, y)] {
                            let s = nnf[l.at(x, y)];
                            consider([s[0] - dx, s[1] - dy]);
                        }
                    }
                    // Random tries around the best place, with a radius that becomes smaller.
                    let mut radius = self.guide.map_or(far, |g| g.freedom.min(far)) >> pass;
                    let mut k = 1000 + 64 * (round * 4 + pass as u32);
                    while radius >= 1 {
                        let around = best;
                        let span = 2 * radius as u32 + 1;
                        let dx = (self.random(t, k) % span) as i32 - radius;
                        let dy = (self.random(t, k + 1) % span) as i32 - radius;
                        let s = [around[0] + dx, around[1] + dy];
                        if s != best && self.valid(l, t, s) {
                            let c = l.cost(self.r, t, s, low);
                            if c < low {
                                (best, low) = (s, c);
                            }
                        }
                        k += 2;
                        radius /= 3;
                    }
                    (best, low)
                })
                .collect();
            for (i, (s, c)) in next.into_iter().enumerate() {
                nnf[i] = s;
                cost[i] = c;
            }
        }
    }

    /// Computes the hole pixels from all patches that cover them.
    fn vote(&self, l: &mut Level, nnf: &[Pos], cost: &[f32], sharp: f32) {
        let mut sorted: Vec<f32> = cost.iter().zip(&self.target).filter(|(_, t)| **t).map(|(c, _)| *c).collect();
        if sorted.is_empty() {
            return;
        }
        let k = sorted.len() * 3 / 4;
        let spread = (*sorted.select_nth_unstable_by(k, f32::total_cmp).1 * sharp).max(1e-6);
        let new: Vec<Px> = (0..l.px.len())
            .into_par_iter()
            .with_min_len(256)
            .map(|i| {
                if !l.hole[i] {
                    return l.px[i];
                }
                let (x, y) = ((i % l.w) as i32, (i / l.w) as i32);
                let (mut sum, mut weight) = ([0.0f32; 3], 0.0f32);
                let mut best = (f32::MAX, l.px[i]);
                for dy in -self.r..=self.r {
                    for dx in -self.r..=self.r {
                        let (qx, qy) = (x + dx, y + dy);
                        if qx < 0 || qy < 0 || qx >= l.w as i32 || qy >= l.h as i32 {
                            continue;
                        }
                        let q = l.at(qx, qy);
                        let c = l.px[l.at(nnf[q][0] - dx, nnf[q][1] - dy)];
                        if cost[q] < best.0 {
                            best = (cost[q], c);
                        }
                        // A patch with its center near the border of the hole contains more
                        // known pixels, so its match is more reliable.
                        let w = (-cost[q] / (2.0 * spread)).exp() * l.px[q][3];
                        weight += w;
                        for k in 0..3 {
                            sum[k] += w * c[k];
                        }
                    }
                }
                let c = if weight > 1e-20 { sum.map(|s| s / weight) } else { [best.1[0], best.1[1], best.1[2]] };
                [c[0], c[1], c[2], l.px[i][3]]
            })
            .collect();
        l.px = new;
    }
}

/// Fills the hole. An error says that the picture has no usable source.
pub fn fill(f: &Fill) -> Result<Filled, String> {
    let (w, n) = (f.w, f.px.len());
    if w == 0 || n == 0 || !n.is_multiple_of(w) || f.hole.len() != n || f.known.len() != n || f.source.len() != n {
        return Err("The grid of the fill has a wrong size".into());
    }
    let count = f.hole.iter().filter(|h| **h).count();
    if count > MAX_HOLE {
        return Err(format!("The area has {count} pixels. The maximum for a fill from the picture is {MAX_HOLE}."));
    }
    let h = n / w;
    let first = Level {
        w,
        h,
        px: (0..n).map(|i| if f.known[i] { [f.px[i][0], f.px[i][1], f.px[i][2], 1.0] } else { CLEAR }).collect(),
        hole: f.hole.to_vec(),
        known: (0..n).map(|i| f.known[i] && !f.hole[i]).collect(),
        source: (0..n).map(|i| f.source[i] && f.known[i] && !f.hole[i]).collect(),
    };
    let scaled = |k: usize| f.guide.map(|g| Guide { offset: (g.offset.0 >> k, g.offset.1 >> k), freedom: (g.freedom >> k).max(1) });
    // A small picture around the hole can have no complete source patch. Then use smaller ones.
    let r = (1..=3)
        .rev()
        .find(|r| Search::new(&first, *r, None, 0).centers.len() >= 16)
        .ok_or("There are not enough pixels around the area to fill it")?;
    let mut levels = vec![first];
    if count > 0 {
        loop {
            let l = &levels[levels.len() - 1];
            let from: Vec<bool> = l.hole.iter().map(|h| !h).collect();
            let deep = distance_to(&from, l.w).iter().zip(&l.hole).filter(|(_, h)| **h).fold(0.0f32, |m, (d, _)| m.max(*d));
            if deep <= 2.5 || l.w.min(l.h) < 24 {
                break;
            }
            let next = l.half();
            if Search::new(&next, r, None, 0).centers.len() < 64 {
                break;
            }
            levels.push(next);
        }
    }
    let top = levels.len() - 1;
    let mut nnf: Vec<Pos> = Vec::new();
    for k in (0..=top).rev() {
        let l = &mut levels[k];
        l.set_trust();
        let s = Search::new(l, r, scaled(k), f.seed.wrapping_add(k as u32));
        let mut start: Vec<Pos> = vec![[0, 0]; l.px.len()];
        let coarse_w = l.w.div_ceil(2);
        for (i, o) in start.iter_mut().enumerate() {
            if !s.target[i] {
                continue;
            }
            let t = [(i % l.w) as i32, (i / l.w) as i32];
            let from = nnf.get(t[1] as usize / 2 * coarse_w + t[0] as usize / 2).map(|p| [p[0] * 2 + t[0] % 2, p[1] * 2 + t[1] % 2]);
            *o = from.filter(|p| s.valid(l, t, *p)).unwrap_or_else(|| s.any(l, t));
        }
        nnf = start;
        if k == top {
            l.smooth_start();
        } else {
            // All patches count the same here, because the hole has no colors yet.
            let even = vec![0.0; nnf.len()];
            s.vote(l, &nnf, &even, 1.0);
        }
        let targets = s.target.iter().filter(|t| **t).count();
        let rounds = match targets {
            0..2_000 => 10,
            2_000..20_000 => 6,
            20_000..100_000 => 4,
            100_000..400_000 => 2,
            _ => 1,
        };
        for round in 0..rounds {
            let mut cost = s.costs(l, &nnf);
            s.improve(l, &mut nnf, &mut cost, round);
            let sharp = if round + 1 == rounds { 0.2 } else { 1.0 };
            s.vote(l, &nnf, &cost, sharp);
        }
    }
    Ok(join(f, &levels[0], &nnf))
}

/// Copies the source of each hole pixel and removes the seams between different sources.
fn join(f: &Fill, l: &Level, nnf: &[Pos]) -> Filled {
    let (w, n) = (l.w, l.px.len());
    let mut copied = f.px.to_vec();
    for i in 0..n {
        if l.hole[i] {
            copied[i] = f.px[l.at(nnf[i][0], nnf[i][1])];
        }
    }
    let mut sys = System::new(w, l.h, l.hole.clone());
    let shifted = |i: usize, by: usize| -> V4 {
        // The color at pixel `i` for the source offset of pixel `by`. The patch of `by`
        // contains its neighbors, so the position is always inside.
        let (x, y) = ((i % w) as i32, (i / w) as i32);
        let (bx, by_y) = ((by % w) as i32, (by / w) as i32);
        f.px[l.at(nnf[by][0] + x - bx, nnf[by][1] + y - by_y)]
    };
    sys.connect(|i, j| {
        let (a, b) = (shifted(i, i), shifted(j, i));
        let (c, d) = (shifted(i, j), shifted(j, j));
        (1.0, std::array::from_fn(|k| 0.5 * ((a[k] - b[k]) + (c[k] - d[k]))))
    });
    for i in 0..n {
        if l.hole[i] {
            // The weak tie to the voted color stops a slow drift inside a large hole. With a
            // guide, the source has the colors of another place, so they must not count.
            sys.tie(i, if f.guide.is_some() { 1e-5 } else { 0.01 }, [l.px[i][0], l.px[i][1], l.px[i][2], copied[i][3]]);
            for j in around(i, w, n) {
                if l.known[j] {
                    // Wanted: x[i] - known[j] = the difference in the source.
                    let (a, b) = (shifted(i, i), shifted(j, i));
                    sys.connect_known(i, 1.0, std::array::from_fn(|k| f.px[j][k] + a[k] - b[k]));
                }
            }
        }
    }
    let mut x: Vec<V4> = copied.clone();
    sys.solve(&mut x, 1e-4, 80);
    let joined = (0..n).map(|i| if l.hole[i] { x[i].map(|v| v.clamp(0.0, 1.0e3)) } else { f.px[i] }).collect();
    Filled { copied, joined }
}

/// The part of the picture that the fill uses: the hole and a border around it.
pub fn context(hole: Bounds, canvas: Bounds, more: i32) -> Bounds {
    let size = hole.w().max(hole.h()) as i32;
    hole.grow((size + 32).clamp(64, 512) + more).intersect(canvas)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(w: usize, h: usize, f: impl Fn(usize, usize) -> Px, hole: impl Fn(usize, usize) -> bool) -> (Vec<Px>, Vec<bool>, Vec<bool>) {
        let at = |i: usize| (i % w, i / w);
        let holes: Vec<bool> = (0..w * h).map(|i| hole(at(i).0, at(i).1)).collect();
        let known: Vec<bool> = holes.iter().map(|h| !h).collect();
        // The hole has a wrong color. The result must not depend on it.
        let px = (0..w * h).map(|i| if holes[i] { [5.0, 0.0, 5.0, 1.0] } else { f(at(i).0, at(i).1) }).collect();
        (px, holes, known)
    }

    fn worst(a: &[Px], hole: &[bool], w: usize, f: impl Fn(usize, usize) -> Px) -> (f32, f32) {
        let (mut max, mut sum, mut n) = (0.0f32, 0.0f32, 0.0f32);
        for i in 0..a.len() {
            if hole[i] {
                let want = f(i % w, i / w);
                let e = (0..3).map(|c| (a[i][c] - want[c]).abs()).fold(0.0, f32::max);
                max = max.max(e);
                sum += e;
                n += 1.0;
            }
        }
        (max, sum / n)
    }

    #[test]
    fn a_periodic_texture_continues_through_the_hole() {
        // Stripes with a period of 8 pixels and an edge that must continue.
        let f = |x: usize, y: usize| {
            let v = if (x + y) % 8 < 4 { 0.2 } else { 0.8 };
            let r = if y < 40 { v } else { 0.5 * v };
            [r, v, 1.0 - v, 1.0]
        };
        let (px, hole, known) = task(96, 80, f, |x, y| (36..60).contains(&x) && (30..52).contains(&y));
        let r = fill(&Fill { w: 96, px: &px, hole: &hole, known: &known, source: &known, guide: None, seed: 1 }).unwrap();
        let (max, mean) = worst(&r.copied, &hole, 96, f);
        assert!(mean < 0.02, "copied: {max} {mean}");
        let (max, mean) = worst(&r.joined, &hole, 96, f);
        assert!(mean < 0.02, "joined: {max} {mean}");
    }

    #[test]
    fn a_smooth_gradient_comes_back_after_the_seams_are_gone() {
        let f = |x: usize, y: usize| [0.2 + x as f32 * 0.005, 0.7 - y as f32 * 0.004, 0.5, 1.0];
        let (px, hole, known) = task(100, 90, f, |x, y| (40..62).contains(&x) && (35..55).contains(&y));
        let r = fill(&Fill { w: 100, px: &px, hole: &hole, known: &known, source: &known, guide: None, seed: 3 }).unwrap();
        let (max, _) = worst(&r.joined, &hole, 100, f);
        assert!(max < 0.02, "{max}");
    }

    #[test]
    fn a_guide_takes_the_wanted_part_of_the_picture() {
        let f = |x: usize, y: usize| if x < 50 { [0.1, 0.1, 0.1, 1.0] } else { [0.9 - 0.001 * y as f32, 0.9, 0.9, 1.0] };
        let (px, hole, known) = task(100, 60, f, |x, y| (10..30).contains(&x) && (20..40).contains(&y));
        let guide = Some(Guide { offset: (55, 0), freedom: 3 });
        let r = fill(&Fill { w: 100, px: &px, hole: &hole, known: &known, source: &known, guide, seed: 3 }).unwrap();
        for (i, h) in hole.iter().enumerate() {
            assert!(!h || r.copied[i][1] == 0.9);
        }
    }

    #[test]
    fn a_hole_at_the_corner_and_missing_sources_work_or_give_an_error() {
        let f = |x: usize, _: usize| [(x % 5) as f32 * 0.2, 0.3, 0.3, 1.0];
        let (px, hole, known) = task(60, 50, f, |x, y| x < 14 && y < 12);
        let r = fill(&Fill { w: 60, px: &px, hole: &hole, known: &known, source: &known, guide: None, seed: 8 }).unwrap();
        assert!(worst(&r.copied, &hole, 60, f).1 < 0.03);
        let none = vec![false; px.len()];
        assert!(fill(&Fill { w: 60, px: &px, hole: &hole, known: &known, source: &none, guide: None, seed: 8 }).is_err());
        assert!(fill(&Fill { w: 60, px: &px[..7], hole: &hole, known: &known, source: &none, guide: None, seed: 8 }).is_err());
        let all = vec![true; px.len()];
        assert!(fill(&Fill { w: 60, px: &px, hole: &all, known: &none, source: &none, guide: None, seed: 8 }).is_err());
    }

    #[test]
    fn the_result_is_the_same_in_each_run() {
        let f = |x: usize, y: usize| [hash(x as u32, y as u32, 1) as f32 / 4.3e9, (x % 7) as f32 / 7.0, 0.5, 1.0];
        let (px, hole, known) = task(70, 70, f, |x, y| (30..45).contains(&x) && (28..44).contains(&y));
        let go = |threads: usize| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            pool.install(|| fill(&Fill { w: 70, px: &px, hole: &hole, known: &known, source: &known, guide: None, seed: 5 }).unwrap())
        };
        let (a, b) = (go(1), go(3));
        assert_eq!(a.copied, b.copied);
        assert_eq!(a.joined, b.joined);
    }
}
