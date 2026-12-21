//! The median of the pixels around each pixel.
//!
//! The large version keeps one histogram for each column. The time for one pixel does not
//! depend on the radius (method of S. Perreault and P. Hébert, 2007).

use rayon::prelude::*;

use super::super::registry::FilterContext;
use super::img::{each_row, surface_from, surface_rows};
use crate::rt_core::raster::Surface;

/// Replaces each channel with its median in a square of `2 * r + 1` pixels. Transparent pixels
/// have no color, so only the pixels with alpha count for the color channels.
pub fn median(ctx: &FilterContext, s: &Surface, r: usize) -> Result<Surface, String> {
    if r == 0 {
        return Ok(s.clone_surface());
    }
    let holes = s.data.par_chunks(4096).any(|c| c.chunks_exact(4).any(|p| p[3] == 0));
    if r == 1 && !holes {
        return median3(ctx, s);
    }
    let (w, h) = (s.w as usize, s.h as usize);
    let solid = !holes && s.data.par_chunks(4096).all(|c| c.chunks_exact(4).all(|p| p[3] == 255));
    // Each task starts with a complete histogram, so a task needs more rows than the radius.
    let rows = (2 * r + 1).max(64).min(h);
    let mut data = s.data.clone();
    each_row(ctx, &mut data, w * 4 * rows, |chunk, out| {
        let mut state = Histograms::new(w);
        for c in 0..if solid { 3 } else { 4 } {
            state.run(ctx, s, r, c, chunk * rows, out, holes && c < 3);
        }
    })?;
    Ok(surface_from(w, h, data))
}

/// The median of 3 x 3 pixels with minimum and maximum operations only.
fn median3(ctx: &FilterContext, s: &Surface) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    let n = w * 4;
    let med = |a: u8, b: u8, c: u8| a.min(b).max(a.max(b).min(c));
    surface_rows(ctx, w, h, |y, out| {
        let row = |y: usize| &s.data[y * n..(y + 1) * n];
        let (a, b, c) = (row(y.saturating_sub(1)), row(y), row((y + 1).min(h - 1)));
        // The sorted values of each column, with one more column at each end.
        let (mut lo, mut mid, mut hi) = (vec![0u8; n + 8], vec![0u8; n + 8], vec![0u8; n + 8]);
        for i in 0..n {
            lo[i + 4] = a[i].min(b[i]).min(c[i]);
            mid[i + 4] = med(a[i], b[i], c[i]);
            hi[i + 4] = a[i].max(b[i]).max(c[i]);
        }
        for v in [&mut lo, &mut mid, &mut hi] {
            v.copy_within(4..8, 0);
            v.copy_within(n..n + 4, n + 4);
        }
        let (lo, mid, hi) = (&lo[..n + 8], &mid[..n + 8], &hi[..n + 8]);
        for i in 0..n {
            let l = lo[i].max(lo[i + 4]).max(lo[i + 8]);
            let m = med(mid[i], mid[i + 4], mid[i + 8]);
            let u = hi[i].min(hi[i + 4]).min(hi[i + 8]);
            out[i] = med(l, m, u);
        }
    })
}

/// The histograms of all columns, for one channel and `2 * r + 1` rows.
struct Histograms {
    /// Counts for the upper four bits of a value.
    coarse: Vec<[u16; 16]>,
    /// Counts for each value, in 16 groups.
    fine: Vec<[[u16; 16]; 16]>,
}

impl Histograms {
    fn new(w: usize) -> Self {
        Self { coarse: vec![[0; 16]; w], fine: vec![[[0; 16]; 16]; w] }
    }

    /// Adds a row to the columns, or removes it.
    fn update(&mut self, row: &[u8], c: usize, add: bool, skip: bool) {
        let one = if add { 1u16 } else { u16::MAX };
        for ((p, coarse), fine) in row.chunks_exact(4).zip(&mut self.coarse).zip(&mut self.fine) {
            if skip && p[3] == 0 {
                continue;
            }
            let (hi, lo) = ((p[c] >> 4) as usize, (p[c] & 15) as usize);
            coarse[hi] = coarse[hi].wrapping_add(one);
            fine[hi][lo] = fine[hi][lo].wrapping_add(one);
        }
    }

    fn run(&mut self, ctx: &FilterContext, s: &Surface, r: usize, c: usize, y0: usize, out: &mut [u8], skip: bool) {
        let (w, h) = (s.w as usize, s.h as usize);
        let row = |y: i64| &s.data[y.clamp(0, h as i64 - 1) as usize * w * 4..][..w * 4];
        self.coarse.fill([0; 16]);
        self.fine.fill([[0; 16]; 16]);
        for d in -(r as i64)..=r as i64 {
            self.update(row(y0 as i64 + d), c, true, skip);
        }
        let col = |x: i64| x.clamp(0, w as i64 - 1) as usize;
        let ri = r as i64;
        for (j, line) in out.chunks_exact_mut(w * 4).enumerate() {
            if ctx.cancelled() {
                return;
            }
            if j > 0 {
                let y = (y0 + j) as i64;
                self.update(row(y - ri - 1), c, false, skip);
                self.update(row(y + ri), c, true, skip);
            }
            let mut coarse = [0u32; 16];
            for d in -ri..=ri {
                add16(&mut coarse, &self.coarse[col(d)]);
            }
            let mut fine = [[0u32; 16]; 16];
            // The column for which each group of `fine` is up to date.
            let mut done = [i64::MIN; 16];
            for x in 0..w as i64 {
                if x > 0 {
                    move16(&mut coarse, &self.coarse[col(x + ri)], &self.coarse[col(x - ri - 1)]);
                }
                let count: u32 = coarse.iter().sum();
                if count == 0 {
                    continue;
                }
                let rank = count.div_ceil(2);
                let (mut below, mut k) = (0, 0);
                while below + coarse[k] < rank {
                    below += coarse[k];
                    k += 1;
                }
                let f = &mut fine[k];
                if done[k] < x - ri {
                    *f = [0; 16];
                    for d in -ri..=ri {
                        add16(f, &self.fine[col(x + d)][k]);
                    }
                } else {
                    for i in done[k] + 1..=x {
                        move16(f, &self.fine[col(i + ri)][k], &self.fine[col(i - ri - 1)][k]);
                    }
                }
                done[k] = x;
                let mut v = 0;
                while below + f[v] < rank {
                    below += f[v];
                    v += 1;
                }
                line[x as usize * 4 + c] = (k * 16 + v) as u8;
            }
        }
    }
}

#[inline(always)]
fn add16(a: &mut [u32; 16], b: &[u16; 16]) {
    for i in 0..16 {
        a[i] += b[i] as u32;
    }
}

#[inline(always)]
fn move16(a: &mut [u32; 16], new: &[u16; 16], old: &[u16; 16]) {
    for i in 0..16 {
        a[i] = a[i] + new[i] as u32 - old[i] as u32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: usize, h: usize, holes: bool) -> Surface {
        let mut n = 3u32;
        let data = (0..w * h * 4)
            .map(|i| {
                n = n.wrapping_mul(1664525).wrapping_add(1013904223);
                match i % 4 {
                    3 if holes && n >> 30 == 0 => 0,
                    3 if holes => (n >> 24) as u8 | 1,
                    3 => 255,
                    _ => (n >> 24) as u8,
                }
            })
            .collect();
        surface_from(w, h, data)
    }

    fn slow(s: &Surface, r: i32) -> Surface {
        let mut out = s.clone_surface();
        for y in 0..s.h as i32 {
            for x in 0..s.w as i32 {
                for c in 0..4 {
                    let mut v: Vec<u8> = Vec::new();
                    for j in y - r..=y + r {
                        for i in x - r..=x + r {
                            let (i, j) = (i.clamp(0, s.w as i32 - 1), j.clamp(0, s.h as i32 - 1));
                            let p = &s.data[(j * s.w as i32 + i) as usize * 4..][..4];
                            if c == 3 || p[3] > 0 {
                                v.push(p[c]);
                            }
                        }
                    }
                    v.sort();
                    if !v.is_empty() {
                        out.data[(y * s.w as i32 + x) as usize * 4 + c] = v[v.len().div_ceil(2) - 1];
                    }
                }
            }
        }
        out
    }

    #[test]
    fn the_fast_median_agrees_with_sorting() {
        let ctx = FilterContext::default();
        for (w, h) in [(40, 90), (1, 20), (20, 1), (2, 2)] {
            for holes in [false, true] {
                let s = image(w, h, holes);
                for r in [1usize, 2, 5, 30] {
                    assert_eq!(median(&ctx, &s, r).unwrap().data, slow(&s, r as i32).data, "{w}x{h} {r} {holes}");
                }
            }
        }
    }
}
