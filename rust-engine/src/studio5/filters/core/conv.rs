//! Convolution: weighted sums along rows and columns, a recursive Gaussian, running sums for
//! boxes, and small two-dimensional kernels.
//!
//! All functions repeat the edge pixels outside the image. The runner adds transparent pixels
//! around a layer when the edge must be transparent.

use rayon::prelude::*;

use super::super::registry::FilterContext;
use super::img::{Buf, each_row};

/// The number of rows in one parallel task.
const ROWS: usize = 16;
/// The number of channel values that one inner loop handles. The rows of a kernel then fit
/// in the processor cache.
const BLOCK: usize = 256;
/// The number of channel values in one column strip of a recursive filter.
const STRIP: usize = 64;

/// Adds the sum of `at(i) * k[i]` to `acc`. Four rows for each pass keep the loads and stores
/// of `acc` low.
#[inline(always)]
fn add_taps<'a>(acc: &mut [f32], k: &[f32], at: impl Fn(usize) -> &'a [f32]) {
    let n = acc.len();
    let mut i = 0;
    while i + 4 <= k.len() {
        let (a, b, c, d) = (&at(i)[..n], &at(i + 1)[..n], &at(i + 2)[..n], &at(i + 3)[..n]);
        let (ka, kb, kc, kd) = (k[i], k[i + 1], k[i + 2], k[i + 3]);
        for x in 0..n {
            acc[x] += a[x] * ka + b[x] * kb + c[x] * kc + d[x] * kd;
        }
        i += 4;
    }
    for (i, &w) in k.iter().enumerate().skip(i) {
        for (o, v) in acc.iter_mut().zip(at(i)) {
            *o += v * w;
        }
    }
}

/// Copies `src` to `out` with `m` pixels of the edge color on each side.
pub fn pad_row<const N: usize>(src: &[[f32; N]], m: usize, out: &mut Vec<[f32; N]>) {
    out.clear();
    out.extend(std::iter::repeat_n(src[0], m));
    out.extend_from_slice(src);
    out.extend(std::iter::repeat_n(src[src.len() - 1], m));
}

/// Adds a border that repeats the edge pixels.
pub fn pad<const N: usize>(src: &Buf<N>, mx: usize, my: usize) -> Buf<N> {
    let w = src.w + 2 * mx;
    let mut out = Buf::new(w, src.h + 2 * my);
    out.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let s = src.row_clamped(y as isize - my as isize);
        row[..mx].fill(s[0]);
        row[mx..mx + src.w].copy_from_slice(s);
        row[mx + src.w..].fill(s[src.w - 1]);
    });
    out
}

/// Convolves the rows with a kernel of odd length.
pub fn fir_x<const N: usize>(ctx: &FilterContext, src: &Buf<N>, k: &[f32]) -> Result<Buf<N>, String> {
    let (w, r) = (src.w, k.len() / 2);
    let mut out = Buf::new(w, src.h);
    each_row(ctx, &mut out.px, w * ROWS, |chunk, rows| {
        let mut line = Vec::with_capacity(w + 2 * r);
        for (j, row) in rows.chunks_exact_mut(w).enumerate() {
            pad_row(src.row(chunk * ROWS + j), r, &mut line);
            let line = line.as_flattened();
            for (b, acc) in row.as_flattened_mut().chunks_mut(BLOCK).enumerate() {
                let n = acc.len();
                add_taps(acc, k, |i| &line[b * BLOCK + i * N..][..n]);
            }
        }
    })?;
    Ok(out)
}

/// Convolves the columns with a kernel of odd length.
pub fn fir_y<const N: usize>(ctx: &FilterContext, src: &Buf<N>, k: &[f32]) -> Result<Buf<N>, String> {
    let (w, r) = (src.w, k.len() / 2);
    let mut out = Buf::new(w, src.h);
    each_row(ctx, &mut out.px, w * ROWS, |chunk, rows| {
        for x0 in (0..w * N).step_by(BLOCK) {
            for (j, row) in rows.chunks_exact_mut(w).enumerate() {
                let y = (chunk * ROWS + j) as isize - r as isize;
                let acc = &mut row.as_flattened_mut()[x0..(x0 + BLOCK).min(w * N)];
                let n = acc.len();
                add_taps(acc, k, |i| &src.row_clamped(y + i as isize).as_flattened()[x0..x0 + n]);
            }
        }
    })?;
    Ok(out)
}

/// One pixel of a kernel: the offset of the source pixel, and the weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tap {
    pub dx: i32,
    pub dy: i32,
    pub w: f32,
}

/// Convolves with a kernel of any shape: `out(x, y)` is the sum of `src(x + dx, y + dy) * w`.
/// Use it for small kernels, because it reads a border of the kernel size around the image.
pub fn taps<const N: usize>(ctx: &FilterContext, src: &Buf<N>, taps: &[Tap]) -> Result<Buf<N>, String> {
    let mx = taps.iter().map(|t| t.dx.unsigned_abs() as usize).max().unwrap_or(0);
    let my = taps.iter().map(|t| t.dy.unsigned_abs() as usize).max().unwrap_or(0);
    let big = pad(src, mx, my);
    let flat = big.px.as_flattened();
    let at: Vec<usize> = taps.iter().map(|t| ((my as i32 + t.dy) as usize * big.w + (mx as i32 + t.dx) as usize) * N).collect();
    let k: Vec<f32> = taps.iter().map(|t| t.w).collect();
    let w = src.w;
    let mut out = Buf::new(w, src.h);
    each_row(ctx, &mut out.px, w * ROWS, |chunk, rows| {
        for x0 in (0..w * N).step_by(BLOCK) {
            for (j, row) in rows.chunks_exact_mut(w).enumerate() {
                let start = (chunk * ROWS + j) * big.w * N + x0;
                let acc = &mut row.as_flattened_mut()[x0..(x0 + BLOCK).min(w * N)];
                let n = acc.len();
                add_taps(acc, &k, |i| &flat[at[i] + start..][..n]);
            }
        }
    })?;
    Ok(out)
}

/// Splits an image into column strips of `strip` pixels. Each strip has one slice for each row.
fn strips<T>(data: &mut [T], w: usize, strip: usize) -> Vec<Vec<&mut [T]>> {
    let h = data.len() / w;
    let mut out: Vec<Vec<&mut [T]>> = (0..w.div_ceil(strip)).map(|_| Vec::with_capacity(h)).collect();
    for row in data.chunks_mut(w) {
        for (s, part) in row.chunks_mut(strip).enumerate() {
            out[s].push(part);
        }
    }
    out
}

/// The kernel of a Gaussian with this standard deviation. The sum of the weights is 1.
pub fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    if sigma <= 0.0 {
        return vec![1.0];
    }
    let r = (4.0 * sigma).ceil().max(1.0) as i32;
    let k: Vec<f64> = (-r..=r).map(|i| (-0.5 * (i as f64 / sigma as f64).powi(2)).exp()).collect();
    let sum: f64 = k.iter().sum();
    k.iter().map(|v| (v / sum) as f32).collect()
}

/// Above this standard deviation the recursive filter is faster than the direct sum.
const RECURSIVE_SIGMA: f32 = 6.0;

/// A Gaussian as the sum of three damped oscillations. Each one needs a constant number of
/// operations for each pixel, for any radius. The largest difference to the exact Gaussian is
/// 1e-5 of its peak.
struct Recursive {
    /// The factor from one pixel to the next one: real and imaginary part.
    z: [[f32; 2]; 3],
    /// The weights of the output.
    a: [[f32; 2]; 3],
    /// The state after an infinite number of pixels with the value 1: forward and backward.
    first: [[f32; 2]; 3],
    last: [[f32; 2]; 3],
}

impl Recursive {
    fn new(sigma: f32) -> Self {
        // Amplitudes, damping and frequency from a least squares fit to exp(-x² / 2).
        const FIT: [[f64; 4]; 3] = [
            [3.15430164, 7.31238935, 2.18270131, 0.52662053],
            [-2.3128115, -0.91994832, 2.15161127, 1.61617273],
            [0.15850142, -0.04389723, 2.07925407, 2.85678822],
        ];
        type C = [f64; 2];
        let mul = |a: C, b: C| -> C { [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]] };
        let inv = |a: C| -> C {
            let n = a[0] * a[0] + a[1] * a[1];
            [a[0] / n, -a[1] / n]
        };
        let s = sigma as f64;
        let z = FIT.map(|[_, _, b, w]| [(-b / s).exp() * (w / s).cos(), (-b / s).exp() * (w / s).sin()]);
        let a = FIT.map(|[a, c, _, _]| [a, -c]);
        let first = z.map(|z| inv([1.0 - z[0], -z[1]]));
        let mut last = z;
        let mut sum = 0.0;
        for i in 0..3 {
            last[i] = mul(z[i], first[i]);
            sum += mul(a[i], first[i])[0] + mul(a[i], last[i])[0];
        }
        let f = |m: [C; 3]| m.map(|c| [c[0] as f32, c[1] as f32]);
        Self { z: f(z), a: f(a.map(|c| [c[0] / sum, c[1] / sum])), first: f(first), last: f(last) }
    }

    /// Filters `n` lines side by side. `line(i)` gives the values at position `i`.
    #[inline(always)]
    fn run<'a>(&self, len: usize, n: usize, input: impl Fn(usize) -> &'a [f32], mut output: impl FnMut(usize, &[f32], bool)) {
        let mut re = [[0.0f32; STRIP]; 3];
        let mut im = [[0.0f32; STRIP]; 3];
        let mut sum = [0.0f32; STRIP];
        let start = |re: &mut [[f32; STRIP]; 3], im: &mut [[f32; STRIP]; 3], x: &[f32], k: &[[f32; 2]; 3]| {
            for p in 0..3 {
                for c in 0..n {
                    re[p][c] = x[c] * k[p][0];
                    im[p][c] = x[c] * k[p][1];
                }
            }
        };
        start(&mut re, &mut im, input(0), &self.first);
        for i in 0..len {
            let x = &input(i)[..n];
            sum[..n].fill(0.0);
            for p in 0..3 {
                let ([zr, zi], [ar, ai]) = (self.z[p], self.a[p]);
                let (re, im, sum) = (&mut re[p][..n], &mut im[p][..n], &mut sum[..n]);
                for c in 0..n {
                    let r = zr * re[c] - zi * im[c] + x[c];
                    let i = zr * im[c] + zi * re[c];
                    re[c] = r;
                    im[c] = i;
                    sum[c] += ar * r - ai * i;
                }
            }
            output(i, &sum[..n], false);
        }
        start(&mut re, &mut im, input(len - 1), &self.last);
        for i in (0..len).rev() {
            let x = &input(i)[..n];
            sum[..n].fill(0.0);
            for p in 0..3 {
                let ([zr, zi], [ar, ai]) = (self.z[p], self.a[p]);
                let (re, im, sum) = (&mut re[p][..n], &mut im[p][..n], &mut sum[..n]);
                for c in 0..n {
                    sum[c] += ar * re[c] - ai * im[c];
                    let r = re[c] + x[c];
                    re[c] = zr * r - zi * im[c];
                    im[c] = zr * im[c] + zi * r;
                }
            }
            output(i, &sum[..n], true);
        }
    }
}

fn recursive_x<const N: usize>(ctx: &FilterContext, src: &Buf<N>, sigma: f32) -> Result<Buf<N>, String> {
    let g = Recursive::new(sigma);
    let w = src.w;
    // Several rows side by side, because each step waits for the result of the step before.
    let group = (16 / N).max(1);
    let mut out = Buf::new(w, src.h);
    each_row(ctx, &mut out.px, w * group, |chunk, rows| {
        let y0 = chunk * group;
        let n = rows.len() / w;
        let mut lanes = vec![0.0f32; w * n * N];
        for j in 0..n {
            for (l, p) in lanes.chunks_exact_mut(n * N).zip(src.row(y0 + j)) {
                l[j * N..(j + 1) * N].copy_from_slice(p);
            }
        }
        let mut result = vec![0.0f32; w * n * N];
        g.run(
            w,
            n * N,
            |i| &lanes[i * n * N..(i + 1) * n * N],
            |i, v, add| {
                let o = &mut result[i * n * N..(i + 1) * n * N];
                if add { o.iter_mut().zip(v).for_each(|(o, v)| *o += v) } else { o.copy_from_slice(v) }
            },
        );
        for (j, row) in rows.chunks_exact_mut(w).enumerate() {
            for (o, l) in row.iter_mut().zip(result.chunks_exact(n * N)) {
                o.copy_from_slice(&l[j * N..(j + 1) * N]);
            }
        }
    })?;
    Ok(out)
}

fn recursive_y<const N: usize>(ctx: &FilterContext, src: &Buf<N>, sigma: f32) -> Result<Buf<N>, String> {
    let g = Recursive::new(sigma);
    let mut out = Buf::new(src.w, src.h);
    let step = STRIP / N;
    strips(&mut out.px, src.w, step).into_par_iter().enumerate().for_each(|(s, mut rows)| {
        if ctx.cancelled() {
            return;
        }
        let x0 = s * step;
        let n = rows[0].len();
        g.run(
            src.h,
            n * N,
            |i| src.row(i)[x0..x0 + n].as_flattened(),
            |i, v, add| {
                let o = rows[i].as_flattened_mut();
                if add { o.iter_mut().zip(v).for_each(|(o, v)| *o += v) } else { o.copy_from_slice(v) }
            },
        );
    });
    ctx.check()?;
    Ok(out)
}

/// Gaussian blur with a different standard deviation for each axis.
pub fn gaussian_xy<const N: usize>(ctx: &FilterContext, src: &Buf<N>, sx: f32, sy: f32) -> Result<Buf<N>, String> {
    let row = |s: &Buf<N>| if sx <= RECURSIVE_SIGMA { fir_x(ctx, s, &gaussian_kernel(sx)) } else { recursive_x(ctx, s, sx) };
    let col = |s: &Buf<N>| if sy <= RECURSIVE_SIGMA { fir_y(ctx, s, &gaussian_kernel(sy)) } else { recursive_y(ctx, s, sy) };
    match (sx > 0.0 && src.w > 1, sy > 0.0 && src.h > 1) {
        (false, false) => Ok(src.clone()),
        (true, false) => row(src),
        (false, true) => col(src),
        (true, true) => col(&row(src)?),
    }
}

pub fn gaussian<const N: usize>(ctx: &FilterContext, src: &Buf<N>, sigma: f32) -> Result<Buf<N>, String> {
    gaussian_xy(ctx, src, sigma, sigma)
}

/// The distance at which the weights of [`gaussian`] are too small to change an 8-bit value.
pub fn gaussian_reach(sigma: f32) -> u32 {
    (4.0 * sigma.max(0.0)).ceil() as u32 + 1
}

/// Averages boxes of `2 * r + 1` pixels along one line. `r` can have a fraction: then the two
/// outer pixels count in part. `n` lines run side by side.
#[inline(always)]
pub fn box_line<'a>(len: usize, n: usize, r: f32, input: impl Fn(usize) -> &'a [f32], mut output: impl FnMut(usize, &[f32])) {
    let whole = r.floor() as usize;
    let part = (r - r.floor()) as f64;
    let norm = 1.0 / (2.0 * r as f64 + 1.0);
    let at = |i: isize| input(i.clamp(0, len as isize - 1) as usize);
    // The sum of the complete pixels for the first position. Repeated edge pixels are
    // multiplied, so a very large radius costs nothing.
    let mut sum = [0.0f64; STRIP];
    for (s, v) in sum[..n].iter_mut().zip(at(0)) {
        *s = *v as f64 * (whole as f64 + 1.0);
    }
    for i in 1..=whole.min(len - 1) {
        for (s, v) in sum[..n].iter_mut().zip(input(i)) {
            *s += *v as f64;
        }
    }
    if whole > len - 1 {
        for (s, v) in sum[..n].iter_mut().zip(input(len - 1)) {
            *s += *v as f64 * (whole - (len - 1)) as f64;
        }
    }
    let mut out = [0.0f32; STRIP];
    let reach = whole as isize;
    for i in 0..len as isize {
        let (a, b) = (&at(i - reach - 1)[..n], &at(i + reach + 1)[..n]);
        for c in 0..n {
            out[c] = ((sum[c] + part * (a[c] as f64 + b[c] as f64)) * norm) as f32;
        }
        output(i as usize, &out[..n]);
        let old = &at(i - reach)[..n];
        for c in 0..n {
            sum[c] += b[c] as f64 - old[c] as f64;
        }
    }
}

/// Box blur. The box has `2 * r + 1` pixels on each axis.
pub fn box_blur<const N: usize>(ctx: &FilterContext, src: &Buf<N>, rx: f32, ry: f32) -> Result<Buf<N>, String> {
    let w = src.w;
    let mut mid;
    let src = if rx > 0.0 {
        mid = Buf::new(w, src.h);
        each_row(ctx, &mut mid.px, w, |y, row| {
            let s = src.row(y);
            box_line(w, N, rx, |i| &s[i], |i, v| row[i].copy_from_slice(v));
        })?;
        &mid
    } else {
        src
    };
    if ry <= 0.0 {
        return Ok(src.clone());
    }
    let mut out = Buf::new(w, src.h);
    let step = STRIP / N;
    strips(&mut out.px, w, step).into_par_iter().enumerate().for_each(|(s, mut rows)| {
        if ctx.cancelled() {
            return;
        }
        let x0 = s * step;
        let n = rows[0].len();
        box_line(src.h, n * N, ry, |i| src.row(i)[x0..x0 + n].as_flattened(), |i, v| rows[i].as_flattened_mut().copy_from_slice(v));
    });
    ctx.check()?;
    Ok(out)
}

/// Exchanges rows and columns.
pub fn transpose<const N: usize>(src: &Buf<N>) -> Buf<N> {
    const TILE: usize = 16;
    let mut out = Buf::new(src.h, src.w);
    out.px.par_chunks_mut(src.h * TILE).enumerate().for_each(|(chunk, rows)| {
        let x0 = chunk * TILE;
        for y0 in (0..src.h).step_by(TILE) {
            for (j, row) in rows.chunks_exact_mut(src.h).enumerate() {
                for (y, o) in row[y0..(y0 + TILE).min(src.h)].iter_mut().enumerate() {
                    *o = src.px[(y0 + y) * src.w + x0 + j];
                }
            }
        }
    });
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A test image with values from 0 to 1 and no visible order.
    pub fn noise<const N: usize>(w: usize, h: usize) -> Buf<N> {
        let mut n = 12345u32;
        let mut b = Buf::new(w, h);
        for v in b.px.as_flattened_mut() {
            n = n.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = (n >> 16) as f32 / 65535.0;
        }
        b
    }

    pub fn difference<const N: usize>(a: &Buf<N>, b: &Buf<N>) -> f32 {
        assert_eq!((a.w, a.h), (b.w, b.h));
        a.px.as_flattened().iter().zip(b.px.as_flattened()).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
    }

    /// Two-dimensional convolution, directly from the definition.
    fn slow<const N: usize>(src: &Buf<N>, kx: &[f32], ky: &[f32]) -> Buf<N> {
        let (rx, ry) = (kx.len() as isize / 2, ky.len() as isize / 2);
        let mut out = Buf::new(src.w, src.h);
        for y in 0..src.h {
            for x in 0..src.w {
                let mut sum = [0.0f64; N];
                for (j, wy) in ky.iter().enumerate() {
                    let row = src.row_clamped(y as isize + j as isize - ry);
                    for (i, wx) in kx.iter().enumerate() {
                        let p = row[(x as isize + i as isize - rx).clamp(0, src.w as isize - 1) as usize];
                        for c in 0..N {
                            sum[c] += p[c] as f64 * *wx as f64 * *wy as f64;
                        }
                    }
                }
                out.px[y * src.w + x] = sum.map(|v| v as f32);
            }
        }
        out
    }

    #[test]
    fn the_direct_convolution_agrees_with_the_definition() {
        let ctx = FilterContext::default();
        let img = noise::<4>(75, 38);
        let (kx, ky) = ([0.1, 0.2, 0.4, 0.05, 0.25], [0.5, 0.2, 0.3]);
        let fast = fir_y(&ctx, &fir_x(&ctx, &img, &kx).unwrap(), &ky).unwrap();
        assert!(difference(&fast, &slow(&img, &kx, &ky)) < 1e-6);
        let list: Vec<Tap> =
            (0..3i32).flat_map(|j| (0..5i32).map(move |i| Tap { dx: i - 2, dy: j - 1, w: kx[i as usize] * ky[j as usize] })).collect();
        assert!(difference(&taps(&ctx, &img, &list).unwrap(), &fast) < 1e-6);
    }

    #[test]
    fn the_recursive_gaussian_agrees_with_the_exact_kernel() {
        let ctx = FilterContext::default();
        for (w, h) in [(130, 70), (1, 40), (40, 1), (3, 2)] {
            let img = noise::<4>(w, h);
            for sigma in [1.5f32, 6.5, 12.0, 40.0] {
                // A long kernel, so that only the error of the recursion remains.
                let r = (6.0 * sigma) as i32;
                let k: Vec<f64> = (-r..=r).map(|i| (-0.5 * (i as f64 / sigma as f64).powi(2)).exp()).collect();
                let sum: f64 = k.iter().sum();
                let k: Vec<f32> = k.iter().map(|v| (v / sum) as f32).collect();
                let exact = slow(&img, &k, &k);
                let fast = recursive_y(&ctx, &recursive_x(&ctx, &img, sigma).unwrap(), sigma).unwrap();
                let d = difference(&fast, &exact);
                assert!(d < 1e-4, "{w}x{h} sigma {sigma}: {d}");
                assert!(difference(&gaussian(&ctx, &img, sigma).unwrap(), &exact) < 3e-4);
            }
        }
    }

    #[test]
    fn blurs_keep_a_flat_image_and_the_mean_value() {
        let ctx = FilterContext::default();
        let mut flat = Buf::<4>::new(50, 30);
        flat.px.fill([0.25, 0.5, 0.75, 1.0]);
        for s in [0.0, 0.3, 5.0, 6.1, 80.0, 1000.0] {
            assert!(difference(&gaussian(&ctx, &flat, s).unwrap(), &flat) < 2e-5, "{s}");
            assert!(difference(&box_blur(&ctx, &flat, s, s).unwrap(), &flat) < 1e-6, "{s}");
        }
        // A point far from the edges keeps its sum.
        let mut dot = Buf::<1>::new(201, 201);
        dot.px[100 * 201 + 100] = [1.0];
        let g = gaussian(&ctx, &dot, 10.0).unwrap();
        let sum: f32 = g.px.iter().map(|p| p[0]).sum();
        assert!((sum - 1.0).abs() < 1e-4, "{sum}");
        let var: f32 = g.px.iter().enumerate().map(|(i, p)| p[0] * ((i % 201) as f32 - 100.0).powi(2)).sum();
        assert!((var - 100.0).abs() < 0.1, "the variance is the square of the radius: {var}");
    }

    #[test]
    fn the_box_agrees_with_the_definition_also_with_a_fraction() {
        let ctx = FilterContext::default();
        let img = noise::<4>(45, 33);
        for r in [0.25f32, 1.0, 2.5, 20.0, 70.75] {
            let whole = r.ceil() as i32;
            let k: Vec<f32> = (-whole..=whole).map(|i| if i.abs() as f32 <= r { 1.0 } else { r.fract() } / (2.0 * r + 1.0)).collect();
            let d = difference(&box_blur(&ctx, &img, r, r).unwrap(), &slow(&img, &k, &k));
            assert!(d < 1e-5, "{r}: {d}");
        }
        assert!(difference(&box_blur(&ctx, &noise::<1>(1, 9), 3.0, 0.0).unwrap(), &noise::<1>(1, 9)) < 1e-6);
    }

    #[test]
    fn transpose_two_times_gives_the_same_image() {
        let img = noise::<4>(37, 18);
        let t = transpose(&img);
        assert_eq!((t.w, t.h), (18, 37));
        assert_eq!(t.px[5 * 18 + 3], img.px[3 * 37 + 5]);
        assert_eq!(transpose(&t).px, img.px);
    }
}
