//! Single-channel float images and the spatial filters of the photo commands.

use rayon::prelude::*;

/// Rows of one parallel task in filters with a running sum. The value is fixed, so the rounding
/// of the sums does not depend on the number of threads.
const BAND: usize = 64;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plane {
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
}

impl Plane {
    pub fn new(w: usize, h: usize, v: f32) -> Self {
        Self { w, h, data: vec![v; w * h] }
    }

    /// Fills each pixel with `f(x, y)`.
    pub fn from_fn(w: usize, h: usize, f: impl Fn(usize, usize) -> f32 + Sync) -> Self {
        let mut p = Self::new(w, h, 0.0);
        p.rows_mut(|y, row| {
            for (x, v) in row.iter_mut().enumerate() {
                *v = f(x, y);
            }
        });
        p
    }

    #[inline(always)]
    pub fn row(&self, y: usize) -> &[f32] {
        &self.data[y * self.w..(y + 1) * self.w]
    }

    #[inline(always)]
    pub fn at(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.w + x]
    }

    /// The pixel at (x, y). A position outside gives the nearest pixel of the border.
    #[inline(always)]
    pub fn clamped(&self, x: isize, y: isize) -> f32 {
        let x = x.clamp(0, self.w as isize - 1) as usize;
        let y = y.clamp(0, self.h as isize - 1) as usize;
        self.data[y * self.w + x]
    }

    /// Runs `f` on each row in parallel.
    pub fn rows_mut(&mut self, f: impl Fn(usize, &mut [f32]) + Sync + Send) {
        if self.w > 0 {
            self.data.par_chunks_mut(self.w).enumerate().for_each(|(y, row)| f(y, row));
        }
    }

    pub fn map(&self, f: impl Fn(f32) -> f32 + Sync + Send) -> Plane {
        Plane { w: self.w, h: self.h, data: self.data.par_iter().with_min_len(8192).map(|&v| f(v)).collect() }
    }

    pub fn zip(&self, o: &Plane, f: impl Fn(f32, f32) -> f32 + Sync + Send) -> Plane {
        debug_assert_eq!((self.w, self.h), (o.w, o.h));
        let mut out = Plane::new(self.w, self.h, 0.0);
        out.rows_mut(|y, row| {
            for ((v, a), b) in row.iter_mut().zip(self.row(y)).zip(o.row(y)) {
                *v = f(*a, *b);
            }
        });
        out
    }

    /// Bilinear sample at a pixel position. Pixel centers are at whole numbers.
    #[inline(always)]
    pub fn bilinear(&self, x: f32, y: f32) -> f32 {
        let x = x.clamp(0.0, (self.w - 1) as f32);
        let y = y.clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let x1 = (x0 + 1).min(self.w - 1);
        let y1 = (y0 + 1).min(self.h - 1);
        let (a, b) = (self.at(x0, y0), self.at(x1, y0));
        let (c, d) = (self.at(x0, y1), self.at(x1, y1));
        let (t, u) = (a + (b - a) * fx, c + (d - c) * fx);
        t + (u - t) * fy
    }

    /// Sum in double precision. The order of the additions is fixed.
    pub fn sum(&self) -> f64 {
        self.data.par_chunks(self.w.max(1)).map(|r| r.iter().map(|&v| v as f64).sum::<f64>()).collect::<Vec<_>>().iter().sum()
    }

    pub fn mean(&self) -> f64 {
        self.sum() / self.data.len().max(1) as f64
    }

    /// The value below which the part `q` (0..1) of a regular sample of the pixels lies.
    pub fn percentile(&self, q: f32) -> f32 {
        self.percentiles(&[q])[0]
    }

    pub fn percentiles(&self, qs: &[f32]) -> Vec<f32> {
        let step = (self.data.len() / 200_000).max(1);
        // A step that shares a factor with the width reads only some columns.
        let step = if step > 1 && self.w % step == 0 { step + 1 } else { step };
        let mut v: Vec<f32> = self.data.iter().step_by(step).copied().filter(|v| v.is_finite()).collect();
        if v.is_empty() {
            return vec![0.0; qs.len()];
        }
        v.sort_unstable_by(f32::total_cmp);
        qs.iter().map(|q| v[((v.len() - 1) as f32 * q.clamp(0.0, 1.0)).round() as usize]).collect()
    }

    /// Resamples to another size with bilinear interpolation. Use [`shrink`] first for a large reduction.
    pub fn resized(&self, w: usize, h: usize) -> Plane {
        if (w, h) == (self.w, self.h) {
            return self.clone();
        }
        let (sx, sy) = (self.w as f32 / w as f32, self.h as f32 / h as f32);
        let cols: Vec<(u32, u32, f32)> = (0..w).map(|x| tap(x, sx, self.w)).collect();
        let mut out = Plane::new(w, h, 0.0);
        out.rows_mut(|y, row| {
            let (y0, y1, fy) = tap(y, sy, self.h);
            let (r0, r1) = (self.row(y0 as usize), self.row(y1 as usize));
            for (v, &(x0, x1, fx)) in row.iter_mut().zip(&cols) {
                let (x0, x1) = (x0 as usize, x1 as usize);
                let a = r0[x0] + (r0[x1] - r0[x0]) * fx;
                let b = r1[x0] + (r1[x1] - r1[x0]) * fx;
                *v = a + (b - a) * fy;
            }
        });
        out
    }
}

/// The two source pixels and the weight of the second one for output pixel `x`.
fn tap(x: usize, scale: f32, n: usize) -> (u32, u32, f32) {
    let p = ((x as f32 + 0.5) * scale - 0.5).clamp(0.0, (n - 1) as f32);
    let i = p as usize;
    (i as u32, (i + 1).min(n - 1) as u32, p - i as f32)
}

/// Averages blocks of `f` x `f` pixels. The last row and column can average fewer pixels.
pub fn shrink(src: &Plane, f: usize) -> Plane {
    if f <= 1 {
        return src.clone();
    }
    let (w, h) = (src.w.div_ceil(f), src.h.div_ceil(f));
    let mut out = Plane::new(w, h, 0.0);
    out.rows_mut(|y, row| {
        let ys = y * f..((y + 1) * f).min(src.h);
        let ny = ys.len();
        for sy in ys {
            for (v, c) in row.iter_mut().zip(src.row(sy).chunks(f)) {
                *v += c.iter().sum::<f32>() / c.len() as f32;
            }
        }
        for v in row.iter_mut() {
            *v /= ny as f32;
        }
    });
    out
}

/// Convolves rows and columns with a symmetric kernel. `k[0]` is the center weight. `hole` is the
/// distance between two taps. The border pixels repeat.
pub fn convolve(src: &Plane, k: &[f32], hole: usize) -> Plane {
    let (w, h) = (src.w, src.h);
    let r = (k.len() - 1) * hole;
    let mut tmp = Plane::new(w, h, 0.0);
    if w == 0 || h == 0 {
        return tmp;
    }
    tmp.data.par_chunks_mut(w).enumerate().for_each_init(
        || vec![0.0f32; w + 2 * r],
        |pad, (y, out)| {
            let s = src.row(y);
            pad[..r].fill(s[0]);
            pad[r..r + w].copy_from_slice(s);
            pad[r + w..].fill(s[w - 1]);
            for (o, v) in out.iter_mut().zip(s) {
                *o = v * k[0];
            }
            for (i, &c) in k.iter().enumerate().skip(1) {
                let d = i * hole;
                let (a, b) = (&pad[r - d..r - d + w], &pad[r + d..r + d + w]);
                for ((o, a), b) in out.iter_mut().zip(a).zip(b) {
                    *o += c * (a + b);
                }
            }
        },
    );
    let mut out = Plane::new(w, h, 0.0);
    out.rows_mut(|y, row| {
        for (o, v) in row.iter_mut().zip(tmp.row(y)) {
            *o = v * k[0];
        }
        for (i, &c) in k.iter().enumerate().skip(1) {
            let d = i * hole;
            let (a, b) = (tmp.row(y.saturating_sub(d)), tmp.row((y + d).min(h - 1)));
            for ((o, a), b) in row.iter_mut().zip(a).zip(b) {
                *o += c * (a + b);
            }
        }
    });
    out
}

/// One half of a normalized Gaussian kernel, from the center outwards.
pub fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let r = (sigma * 3.0).ceil().max(1.0) as usize;
    let mut k: Vec<f32> = (0..=r).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let sum = k[0] + 2.0 * k[1..].iter().sum::<f32>();
    k.iter_mut().for_each(|v| *v /= sum);
    k
}

/// Gaussian blur. A large sigma uses three box filters, which cost the same for each radius.
pub fn gaussian(src: &Plane, sigma: f32) -> Plane {
    if sigma < 0.05 {
        return src.clone();
    }
    if sigma <= 6.0 {
        return convolve(src, &gaussian_kernel(sigma), 1);
    }
    // Three boxes with the radii r and r + 1 match the variance of the Gaussian.
    let ideal = (12.0 * sigma * sigma / 3.0 + 1.0).sqrt();
    let lo = ((ideal - 1.0) / 2.0).floor() as usize;
    let wl = (2 * lo + 1) as f32;
    let m = ((12.0 * sigma * sigma - 3.0 * wl * wl - 12.0 * wl - 9.0) / (-4.0 * wl - 4.0)).round() as i32;
    let mut p = src.clone();
    for i in 0..3 {
        p = box_mean(&p, if i < m { lo } else { lo + 1 });
    }
    p
}

/// Mean of the pixels in a square with radius `r`. At the border the square contains only the
/// pixels of the image. The time does not depend on the radius.
pub fn box_mean(src: &Plane, r: usize) -> Plane {
    let (w, h) = (src.w, src.h);
    if r == 0 || w == 0 || h == 0 {
        return src.clone();
    }
    let mut tmp = Plane::new(w, h, 0.0);
    tmp.rows_mut(|y, out| {
        let s = src.row(y);
        let mut sum: f64 = s[..(r + 1).min(w)].iter().map(|&v| v as f64).sum();
        let full = 1.0 / (2 * r + 1) as f64;
        for x in 0..w {
            let (lo, hi) = (x.saturating_sub(r), (x + r).min(w - 1));
            let inv = if hi - lo == 2 * r { full } else { 1.0 / (hi - lo + 1) as f64 };
            out[x] = (sum * inv) as f32;
            if x + r + 1 < w {
                sum += s[x + r + 1] as f64;
            }
            if x >= r {
                sum -= s[x - r] as f64;
            }
        }
    });
    let mut out = Plane::new(w, h, 0.0);
    out.data.par_chunks_mut(w * BAND).enumerate().for_each(|(b, band)| {
        let y0 = b * BAND;
        let mut sum = vec![0.0f32; w];
        for y in y0.saturating_sub(r)..=(y0 + r).min(h - 1) {
            add(&mut sum, tmp.row(y));
        }
        for (i, row) in band.chunks_mut(w).enumerate() {
            let y = y0 + i;
            let (lo, hi) = (y.saturating_sub(r), (y + r).min(h - 1));
            let inv = 1.0 / (hi - lo + 1) as f32;
            for (o, s) in row.iter_mut().zip(&sum) {
                *o = s * inv;
            }
            if y + r + 1 < h {
                add(&mut sum, tmp.row(y + r + 1));
            }
            if y >= r {
                for (s, v) in sum.iter_mut().zip(tmp.row(y - r)) {
                    *s -= v;
                }
            }
        }
    });
    out
}

fn add(sum: &mut [f32], row: &[f32]) {
    for (s, v) in sum.iter_mut().zip(row) {
        *s += v;
    }
}

/// Largest (or smallest) value in a square with radius `r`, with the van Herk method.
pub fn extreme(src: &Plane, r: usize, largest: bool) -> Plane {
    let pick = if largest { f32::max } else { f32::min };
    fn line(s: &[f32], r: usize, pick: fn(f32, f32) -> f32, out: &mut [f32], buf: &mut [Vec<f32>; 2]) {
        let n = s.len();
        let k = 2 * r + 1;
        let m = (n + 2 * r).div_ceil(k) * k;
        let at = |i: usize| s[i.saturating_sub(r).min(n - 1)];
        let [fwd, bwd] = buf;
        fwd.clear();
        fwd.extend((0..m).map(at));
        bwd.clone_from(fwd);
        for i in 0..m {
            if i % k != 0 {
                fwd[i] = pick(fwd[i - 1], fwd[i]);
            }
            let j = m - 1 - i;
            if j % k != k - 1 {
                bwd[j] = pick(bwd[j + 1], bwd[j]);
            }
        }
        for (i, o) in out.iter_mut().enumerate() {
            *o = pick(bwd[i], fwd[i + 2 * r]);
        }
    }
    if r == 0 || src.data.is_empty() {
        return src.clone();
    }
    let mut tmp = Plane::new(src.w, src.h, 0.0);
    tmp.data.par_chunks_mut(src.w).enumerate().for_each_init(Default::default, |b, (y, out)| line(src.row(y), r, pick, out, b));
    let t = transpose(&tmp);
    let mut u = Plane::new(t.w, t.h, 0.0);
    u.data.par_chunks_mut(t.w).enumerate().for_each_init(Default::default, |b, (y, out)| line(t.row(y), r, pick, out, b));
    transpose(&u)
}

pub fn transpose(src: &Plane) -> Plane {
    let mut out = Plane::new(src.h, src.w, 0.0);
    if src.data.is_empty() {
        return out;
    }
    // Blocks of 16 rows keep the reads inside the cache.
    out.data.par_chunks_mut(src.h * 16).enumerate().for_each(|(b, rows)| {
        for y in 0..src.h {
            let s = &src.row(y)[b * 16..((b + 1) * 16).min(src.w)];
            for (i, v) in s.iter().enumerate() {
                rows[i * src.h + y] = *v;
            }
        }
    });
    out
}

/// Edge-preserving smoothing with the guided filter of He, Sun and Tang, with the image as its own
/// guide. `eps` is the variance that separates texture from edges. The filter computes its linear
/// model on an image that is `sub` times smaller, which gives almost the same result.
pub fn guided_self(src: &Plane, r: usize, eps: f32, sub: usize) -> Plane {
    let sub = sub.clamp(1, r.max(1));
    let small = shrink(src, sub);
    let r = (r / sub).max(1);
    let mean = box_mean(&small, r);
    let sq = box_mean(&small.map(|v| v * v), r);
    let mut a = Plane::new(small.w, small.h, 0.0);
    a.rows_mut(|y, row| {
        for ((o, m), s) in row.iter_mut().zip(mean.row(y)).zip(sq.row(y)) {
            let var = (s - m * m).max(0.0);
            *o = var / (var + eps);
        }
    });
    let b = mean.zip(&a, |m, a| m * (1.0 - a));
    guided_apply(src, &box_mean(&a, r), &box_mean(&b, r), sub)
}

/// Smooths `src` so that its edges follow `guide`.
pub fn guided(guide: &Plane, src: &Plane, r: usize, eps: f32, sub: usize) -> Plane {
    let sub = sub.clamp(1, r.max(1));
    let (g, p) = (shrink(guide, sub), shrink(src, sub));
    let r = (r / sub).max(1);
    let (mg, mp) = (box_mean(&g, r), box_mean(&p, r));
    let gg = box_mean(&g.map(|v| v * v), r);
    let gp = box_mean(&g.zip(&p, |a, b| a * b), r);
    let mut a = Plane::new(g.w, g.h, 0.0);
    a.rows_mut(|y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let (m, n) = (mg.at(x, y), mp.at(x, y));
            *o = (gp.at(x, y) - m * n) / ((gg.at(x, y) - m * m).max(0.0) + eps);
        }
    });
    let mut b = Plane::new(g.w, g.h, 0.0);
    b.rows_mut(|y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            *o = mp.at(x, y) - a.at(x, y) * mg.at(x, y);
        }
    });
    guided_apply(guide, &box_mean(&a, r), &box_mean(&b, r), sub)
}

/// Computes `a * guide + b` with coefficients that are `sub` times smaller than the guide.
fn guided_apply(guide: &Plane, a: &Plane, b: &Plane, sub: usize) -> Plane {
    if sub <= 1 {
        let mut out = Plane::new(guide.w, guide.h, 0.0);
        out.rows_mut(|y, row| {
            for (((o, g), a), b) in row.iter_mut().zip(guide.row(y)).zip(a.row(y)).zip(b.row(y)) {
                *o = a * g + b;
            }
        });
        return out;
    }
    let k = 1.0 / sub as f32;
    let cols: Vec<(u32, u32, f32)> = (0..guide.w).map(|x| tap(x, k, a.w)).collect();
    let mut out = Plane::new(guide.w, guide.h, 0.0);
    out.data.par_chunks_mut(guide.w.max(1)).enumerate().for_each_init(
        || (vec![0.0f32; a.w], vec![0.0f32; a.w]),
        |(ra, rb), (y, row)| {
            // Interpolate the rows first, then the columns. This halves the work of a 2D sample.
            let (y0, y1, fy) = tap(y, k, a.h);
            let (y0, y1) = (y0 as usize, y1 as usize);
            for (o, (p, q)) in ra.iter_mut().zip(a.row(y0).iter().zip(a.row(y1))) {
                *o = p + (q - p) * fy;
            }
            for (o, (p, q)) in rb.iter_mut().zip(b.row(y0).iter().zip(b.row(y1))) {
                *o = p + (q - p) * fy;
            }
            for ((o, g), &(x0, x1, fx)) in row.iter_mut().zip(guide.row(y)).zip(&cols) {
                let (x0, x1) = (x0 as usize, x1 as usize);
                let a = ra[x0] + (ra[x1] - ra[x0]) * fx;
                let b = rb[x0] + (rb[x1] - rb[x0]) * fx;
                *o = a * g + b;
            }
        },
    );
    out
}

const BINOMIAL: [f32; 3] = [6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];

/// Half-size image for a Gaussian pyramid. The new size rounds up.
pub fn pyr_down(src: &Plane) -> Plane {
    let (w, h) = (src.w.div_ceil(2), src.h.div_ceil(2));
    let mut tmp = Plane::new(w, src.h, 0.0);
    tmp.rows_mut(|y, out| {
        let s = src.row(y);
        let n = s.len() as isize;
        let at = |i: isize| s[reflect(i, n)];
        for (x, o) in out.iter_mut().enumerate() {
            let c = 2 * x;
            *o = if c >= 2 && c + 2 < s.len() {
                BINOMIAL[0] * s[c] + BINOMIAL[1] * (s[c - 1] + s[c + 1]) + BINOMIAL[2] * (s[c - 2] + s[c + 2])
            } else {
                let c = c as isize;
                BINOMIAL[0] * at(c) + BINOMIAL[1] * (at(c - 1) + at(c + 1)) + BINOMIAL[2] * (at(c - 2) + at(c + 2))
            };
        }
    });
    let mut out = Plane::new(w, h, 0.0);
    let n = src.h as isize;
    out.rows_mut(|y, row| {
        let c = 2 * y as isize;
        let r = |d: isize| tmp.row(reflect(c + d, n));
        let (a, b, m, d, e) = (r(-2), r(-1), r(0), r(1), r(2));
        for (x, o) in row.iter_mut().enumerate() {
            *o = BINOMIAL[0] * m[x] + BINOMIAL[1] * (b[x] + d[x]) + BINOMIAL[2] * (a[x] + e[x]);
        }
    });
    out
}

/// Double-size image. `w` and `h` give the exact size of the larger level.
pub fn pyr_up(src: &Plane, w: usize, h: usize) -> Plane {
    let mut tmp = Plane::new(w, src.h, 0.0);
    let n = src.w as isize;
    tmp.rows_mut(|y, out| {
        let s = src.row(y);
        for (x, o) in out.iter_mut().enumerate() {
            let i = (x / 2) as isize;
            *o = if x % 2 == 0 {
                (s[reflect_half(i - 1, n)] + 6.0 * s[reflect_half(i, n)] + s[reflect_half(i + 1, n)]) * 0.125
            } else {
                (s[reflect_half(i, n)] + s[reflect_half(i + 1, n)]) * 0.5
            };
        }
    });
    let mut out = Plane::new(w, h, 0.0);
    let n = src.h as isize;
    out.rows_mut(|y, row| {
        let i = (y / 2) as isize;
        let b = tmp.row(reflect_half(i, n));
        let c = tmp.row(reflect_half(i + 1, n));
        if y % 2 == 0 {
            let a = tmp.row(reflect_half(i - 1, n));
            for (x, o) in row.iter_mut().enumerate() {
                *o = (a[x] + 6.0 * b[x] + c[x]) * 0.125;
            }
        } else {
            for (x, o) in row.iter_mut().enumerate() {
                *o = (b[x] + c[x]) * 0.5;
            }
        }
    });
    out
}

#[inline(always)]
fn reflect(i: isize, n: isize) -> usize {
    let i = if i < 0 { -i } else { i };
    let i = if i >= n { 2 * n - 2 - i } else { i };
    i.clamp(0, n - 1) as usize
}

/// Reflection for the coarse level of a pyramid: the sample after the last one is the last one.
#[inline(always)]
fn reflect_half(i: isize, n: isize) -> usize {
    i.clamp(0, n - 1) as usize
}

/// Number of pyramid levels until the short side has `smallest` pixels or fewer.
pub fn pyramid_levels(w: usize, h: usize, smallest: usize) -> usize {
    let mut n = 1;
    let mut s = w.min(h);
    while s > smallest.max(2) && n < 16 {
        s = s.div_ceil(2);
        n += 1;
    }
    n
}

pub fn gaussian_pyramid(src: Plane, levels: usize) -> Vec<Plane> {
    let mut v = vec![src];
    for _ in 1..levels.max(1) {
        let next = pyr_down(&v[v.len() - 1]);
        v.push(next);
    }
    v
}

/// Band-pass levels from fine to coarse. The last level is the low-pass rest.
pub fn laplacian_pyramid(src: Plane, levels: usize) -> Vec<Plane> {
    let mut g = gaussian_pyramid(src, levels);
    for i in 0..g.len() - 1 {
        let up = pyr_up(&g[i + 1], g[i].w, g[i].h);
        g[i].data.par_iter_mut().zip(&up.data).with_min_len(8192).for_each(|(a, b)| *a -= b);
    }
    g
}

/// Reverses [`laplacian_pyramid`].
pub fn collapse(mut pyramid: Vec<Plane>) -> Plane {
    let mut cur = pyramid.pop().unwrap_or_default();
    while let Some(mut l) = pyramid.pop() {
        let up = pyr_up(&cur, l.w, l.h);
        l.data.par_iter_mut().zip(&up.data).with_min_len(8192).for_each(|(a, b)| *a += b);
        cur = l;
    }
    cur
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::photo::linalg::Rng;

    fn noise(w: usize, h: usize, seed: u64) -> Plane {
        let mut r = Rng::new(seed);
        Plane { w, h, data: (0..w * h).map(|_| r.unit() as f32).collect() }
    }

    fn largest_difference(a: &Plane, b: &Plane) -> f32 {
        assert_eq!((a.w, a.h), (b.w, b.h));
        a.data.iter().zip(&b.data).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max)
    }

    #[test]
    fn the_box_filter_equals_the_direct_sum() {
        let s = noise(37, 150, 1);
        for r in [1usize, 4, 50] {
            let got = box_mean(&s, r);
            let want = Plane::from_fn(s.w, s.h, |x, y| {
                let (mut t, mut n) = (0.0f64, 0);
                for v in y.saturating_sub(r)..=(y + r).min(s.h - 1) {
                    for u in x.saturating_sub(r)..=(x + r).min(s.w - 1) {
                        t += s.at(u, v) as f64;
                        n += 1;
                    }
                }
                (t / n as f64) as f32
            });
            assert!(largest_difference(&got, &want) < 1e-5, "radius {r}");
        }
    }

    #[test]
    fn a_gaussian_blur_has_the_requested_variance() {
        for sigma in [0.7f32, 2.0, 5.9, 9.0, 25.0] {
            let n = 401;
            let mut s = Plane::new(n, n, 0.0);
            s.data[n / 2 * n + n / 2] = 1.0;
            let b = gaussian(&s, sigma);
            let var: f64 = (0..n).flat_map(|y| (0..n).map(move |x| (x, y))).map(|(x, y)| b.at(x, y) as f64 * (x as f64 - 200.0).powi(2)).sum();
            assert!((b.sum() - 1.0).abs() < 1e-3);
            assert!((var.sqrt() / sigma as f64 - 1.0).abs() < 0.02, "sigma {sigma}: {}", var.sqrt());
        }
    }

    #[test]
    fn the_extreme_filter_equals_the_direct_search() {
        let s = noise(23, 31, 2);
        for (r, largest) in [(1usize, true), (3, false), (40, true)] {
            let want = Plane::from_fn(s.w, s.h, |x, y| {
                let mut v = s.at(x, y);
                for b in y.saturating_sub(r)..=(y + r).min(s.h - 1) {
                    for a in x.saturating_sub(r)..=(x + r).min(s.w - 1) {
                        v = if largest { v.max(s.at(a, b)) } else { v.min(s.at(a, b)) };
                    }
                }
                v
            });
            assert_eq!(largest_difference(&extreme(&s, r, largest), &want), 0.0, "{r} {largest}");
        }
    }

    #[test]
    fn a_pyramid_collapses_to_the_same_image() {
        for (w, h) in [(64, 48), (101, 57), (5, 200), (1, 1), (2, 3)] {
            let s = noise(w, h, 3);
            let p = laplacian_pyramid(s.clone(), pyramid_levels(w, h, 4));
            assert!(largest_difference(&collapse(p), &s) < 1e-5, "{w}x{h}");
        }
        // The reduced image must not move: the mean position of a spot stays the same.
        let spot = Plane::from_fn(64, 64, |x, y| (-((x as f32 - 32.0).powi(2) + (y as f32 - 24.0).powi(2)) / 30.0).exp());
        let d = pyr_down(&spot);
        let cx = d.data.iter().enumerate().map(|(i, v)| (i % 32) as f64 * *v as f64).sum::<f64>() / d.sum();
        assert!((cx * 2.0 - 32.0).abs() < 0.01, "{cx}");
    }

    #[test]
    fn the_guided_filter_keeps_a_step_and_removes_texture() {
        let mut r = Rng::new(9);
        let tex: Vec<f32> = (0..128 * 64).map(|_| (r.unit() as f32 - 0.5) * 0.1).collect();
        let s = Plane::from_fn(128, 64, |x, y| if x < 64 { 0.0 } else { 4.0 } + tex[y * 128 + x]);
        for sub in [1usize, 4] {
            let g = guided_self(&s, 12, 0.05, sub);
            assert!((g.at(20, 30)).abs() < 0.02 && (g.at(110, 30) - 4.0).abs() < 0.02, "{sub}");
            assert!((g.at(60, 30)).abs() < 0.15 && (g.at(67, 30) - 4.0).abs() < 0.15, "{sub}");
            let same = guided(&s, &s, 12, 0.05, sub);
            assert!(largest_difference(&g, &same) < 1e-3, "{sub}");
        }
    }

    #[test]
    fn resizing_keeps_a_gradient_and_small_images_work() {
        let s = Plane::from_fn(80, 40, |x, y| (x as f32 + 0.5) / 80.0 + (y as f32 + 0.5) / 40.0);
        let b = s.resized(160, 90);
        assert!((b.at(80, 45) - (80.5 / 160.0 + 45.5 / 90.0)).abs() < 1e-3);
        let q = shrink(&s, 7);
        assert_eq!((q.w, q.h), (12, 6));
        let block: f32 = (0..49).map(|i| s.at(21 + i % 7, 14 + i / 7)).sum::<f32>() / 49.0;
        assert!((q.at(3, 2) - block).abs() < 1e-5);
        assert!((q.at(11, 5) - (0..15).map(|i| s.at(77 + i % 3, 35 + i / 3)).sum::<f32>() / 15.0).abs() < 1e-5);
        let one = Plane::new(1, 1, 0.5);
        for p in [gaussian(&one, 2.0), box_mean(&one, 9), one.resized(3, 2), extreme(&one, 2, true), guided_self(&one, 4, 0.1, 2), transpose(&one)] {
            assert!(p.data.iter().all(|v| (v - 0.5).abs() < 1e-6));
        }
        assert_eq!(transpose(&transpose(&s)), s);
    }
}
