//! Blur and sharpen filters on float pixels.
//!
//! All filters repeat the edge pixels outside the image. The caller gives premultiplied
//! colors, so transparent pixels do not change the color of their neighbors.

use rayon::prelude::*;

use super::pixels::{Planes, rows_per_task};

/// Exchanges rows and columns. A filter for rows then also works for columns.
pub fn transpose(p: &Planes) -> Planes {
    let mut out = Planes::new(p.h, p.w, p.n);
    let n = p.n;
    let (w, h) = (p.w, p.h);
    const BLOCK: usize = 16;
    out.data.par_chunks_mut((h * n * BLOCK).max(1)).enumerate().for_each(|(block, columns)| {
        let x0 = block * BLOCK;
        let count = columns.len() / (h * n);
        for y in 0..h {
            let src = &p.data[(y * w + x0) * n..(y * w + x0 + count) * n];
            for (i, s) in src.chunks_exact(n).enumerate() {
                let at = (i * h + y) * n;
                columns[at..at + n].copy_from_slice(s);
            }
        }
    });
    out
}

/// Runs a row filter on the rows and then on the columns.
fn both_axes(p: &Planes, f: &(impl Fn(&mut [f32]) + Sync)) -> Planes {
    let mut out = p.clone();
    let pass = |p: &mut Planes| {
        let (len, w) = (p.row_len().max(1), p.w);
        p.data.par_chunks_mut(len).with_min_len(rows_per_task(w)).for_each(f);
    };
    pass(&mut out);
    let mut turned = transpose(&out);
    pass(&mut turned);
    transpose(&turned)
}

/// Calls a function with the number of channels as a constant, so the compiler can use
/// vector instructions.
macro_rules! with_channels {
    ($n:expr, $f:ident ( $($arg:expr),* )) => {
        match $n {
            1 => $f::<1>($($arg),*),
            2 => $f::<2>($($arg),*),
            3 => $f::<3>($($arg),*),
            4 => $f::<4>($($arg),*),
            _ => $f::<5>($($arg),*),
        }
    };
}

/// Gaussian blur. `sigma` is the standard deviation in pixels. The error of the recursive
/// form is less than 2 parts in a million of the kernel, so 16-bit results are exact.
pub fn gaussian(p: &Planes, sigma: f32) -> Planes {
    if !(sigma > 0.0) || p.data.is_empty() || p.n > 5 {
        return p.clone();
    }
    if sigma < 4.0 {
        let radius = (sigma * 5.0).ceil().max(1.0) as usize;
        let raw: Vec<f64> = (0..=radius).map(|i| (-0.5 * (i as f64 / sigma as f64).powi(2)).exp()).collect();
        let sum = raw[0] + 2.0 * raw[1..].iter().sum::<f64>();
        let kernel: Vec<f32> = raw.iter().map(|v| (v / sum) as f32).collect();
        both_axes(p, &|row: &mut [f32]| with_channels!(p.n, convolve(row, &kernel)))
    } else {
        let filter = Recursive::new(sigma as f64);
        both_axes(p, &|row: &mut [f32]| with_channels!(p.n, recursive(row, &filter)))
    }
}

/// Symmetric convolution of one row. `kernel[0]` is the center.
fn convolve<const N: usize>(row: &mut [f32], kernel: &[f32]) {
    let r = kernel.len() - 1;
    let w = row.len() / N;
    let mut wide: Vec<[f32; N]> = Vec::with_capacity(w + 2 * r);
    let at = |x: usize| -> [f32; N] { std::array::from_fn(|c| row[x * N + c]) };
    wide.resize(r, at(0));
    wide.extend((0..w).map(at));
    wide.resize(w + 2 * r, at(w - 1));
    for (x, out) in row.chunks_exact_mut(N).enumerate() {
        let window = &wide[x..x + 2 * r + 1];
        let mut sum: [f32; N] = window[r].map(|v| v * kernel[0]);
        for (i, k) in kernel.iter().enumerate().skip(1) {
            let (a, b) = (&window[r - i], &window[r + i]);
            for c in 0..N {
                sum[c] += (a[c] + b[c]) * k;
            }
        }
        out.copy_from_slice(&sum);
    }
}

/// A second-order recursive filter.
struct Section {
    b0: f64,
    b1: f64,
    a1: f64,
    a2: f64,
    /// The output for a constant input of 1. It gives the start values at the image edge.
    gain: f64,
}

impl Section {
    /// The filter with the response `r^n (c cos(tn) + s sin(tn))` for n = 0, 1, 2, ...
    fn new(r: f64, t: f64, c: f64, s: f64) -> Self {
        let (b0, b1) = (c, r * (s * t.sin() - c * t.cos()));
        let (a1, a2) = (-2.0 * r * t.cos(), r * r);
        Self { b0, b1, a1, a2, gain: (b0 + b1) / (1.0 + a1 + a2) }
    }
}

/// The Gaussian as a sum of damped waves (the method of R. Deriche). The time for one pixel
/// does not depend on the radius.
struct Recursive {
    forward: [Section; 3],
    backward: [Section; 3],
    norm: f64,
}

/// Decay, frequency, cosine and sine weight for each wave, for a standard deviation of 1. A
/// least-squares fit to exp(-x*x/2) gave these values. The largest error is 1.94e-6.
const WAVES: [[f64; 4]; 3] = [
    [2.152888136137752, 0.5240064942230562, 3.0807217982686637, 6.771999608105079],
    [2.1185735697848727, 1.6091659617663905, -2.2244681768051486, -0.7238949182789399],
    [2.04022223314705, 2.847955368173607, 0.14374446084510933, -0.05986311099696934],
];

impl Recursive {
    fn new(sigma: f64) -> Self {
        let parts = WAVES.map(|[decay, frequency, c, s]| ((-decay / sigma).exp(), frequency / sigma, c, s));
        let forward = parts.map(|(r, t, c, s)| Section::new(r, t, c, s));
        // The backward part starts one pixel after the center.
        let backward = parts.map(|(r, t, c, s)| Section::new(r, t, r * (c * t.cos() + s * t.sin()), r * (s * t.cos() - c * t.sin())));
        let sum: f64 = forward.iter().chain(&backward).map(|s| s.gain).sum();
        Self { forward, backward, norm: 1.0 / sum }
    }
}

fn recursive<const N: usize>(row: &mut [f32], filter: &Recursive) {
    let w = row.len() / N;
    let input: Vec<[f64; N]> = row.chunks_exact(N).map(|p| std::array::from_fn(|c| p[c] as f64)).collect();
    let mut sum = vec![[0.0f64; N]; w];
    let run = |s: &Section, edge: [f64; N], x: [f64; N], state: &mut ([f64; N], [f64; N], [f64; N]), out: &mut [f64; N]| {
        let _ = edge;
        for c in 0..N {
            let y = s.b0 * x[c] + s.b1 * state.0[c] - s.a1 * state.1[c] - s.a2 * state.2[c];
            state.2[c] = state.1[c];
            state.1[c] = y;
            state.0[c] = x[c];
            out[c] += y;
        }
    };
    let (first, last) = (input[0], input[w - 1]);
    for s in &filter.forward {
        let start = first.map(|v| v * s.gain);
        let mut state = (first, start, start);
        for (x, out) in input.iter().zip(sum.iter_mut()) {
            run(s, first, *x, &mut state, out);
        }
    }
    for s in &filter.backward {
        let start = last.map(|v| v * s.gain);
        let mut state = (last, start, start);
        let mut next = last;
        for (x, out) in input.iter().zip(sum.iter_mut()).rev() {
            run(s, last, next, &mut state, out);
            next = *x;
        }
    }
    for (o, s) in row.chunks_exact_mut(N).zip(&sum) {
        for c in 0..N {
            o[c] = (s[c] * filter.norm) as f32;
        }
    }
}

/// The mean of the pixels in a square with `2 * radius + 1` pixels on each side.
pub fn box_blur(p: &Planes, radius: usize) -> Planes {
    if radius == 0 || p.data.is_empty() || p.n > 5 {
        return p.clone();
    }
    both_axes(p, &|row: &mut [f32]| with_channels!(p.n, mean_row(row, radius)))
}

fn mean_row<const N: usize>(row: &mut [f32], radius: usize) {
    let w = row.len() / N;
    let input: Vec<[f64; N]> = row.chunks_exact(N).map(|p| std::array::from_fn(|c| p[c] as f64)).collect();
    let at = |i: isize| input[i.clamp(0, w as isize - 1) as usize];
    let r = radius as isize;
    let mut sum = [0.0f64; N];
    // Pixels outside the image repeat the edge, so their number is enough.
    let inside = r.min(w as isize - 1);
    for c in 0..N {
        sum[c] = input[0][c] * r as f64 + (0..=inside).map(|i| at(i)[c]).sum::<f64>() + input[w - 1][c] * (r - inside) as f64;
    }
    let scale = 1.0 / (2 * radius + 1) as f64;
    for (x, out) in row.chunks_exact_mut(N).enumerate() {
        let (enter, leave) = (at(x as isize + r + 1), at(x as isize - r));
        for c in 0..N {
            out[c] = (sum[c] * scale) as f32;
            sum[c] += enter[c] - leave[c];
        }
    }
}

/// Unsharp mask: adds the difference to a blurred copy. `amount` 1 is 100 %. Differences
/// smaller than `threshold` stay. Alpha does not change. The pixels have straight alpha.
pub fn unsharp(p: &Planes, amount: f32, sigma: f32, threshold: f32) -> Planes {
    let mut soft = p.clone();
    let opaque = p.is_opaque();
    if !opaque {
        soft.premultiply();
    }
    let mut soft = gaussian(&soft, sigma);
    if !opaque {
        soft.unpremultiply();
    }
    let n = p.n;
    let mut out = p.clone();
    let len = p.row_len().max(1);
    out.for_rows(|y, row| {
        let blurred = &soft.data[y * len..(y + 1) * len];
        for (o, b) in row.chunks_exact_mut(n).zip(blurred.chunks_exact(n)) {
            if o[n - 1] <= 0.0 {
                continue;
            }
            for c in 0..n - 1 {
                let d = o[c] - b[c];
                if d.abs() >= threshold {
                    o[c] += d * amount;
                }
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::deep::palette::hash2;

    fn noise(w: usize, h: usize, n: usize) -> Planes {
        let mut p = Planes::new(w, h, n);
        p.data.iter_mut().enumerate().for_each(|(i, v)| *v = (hash2(i as u32, 3, 1) >> 8) as f32 / 16_777_215.0);
        p
    }

    /// The definition of the blur in f64, with repeated edge pixels.
    fn exact(p: &Planes, sigma: f64) -> Vec<f64> {
        let r = (sigma * 7.0).ceil() as isize;
        let k: Vec<f64> = (-r..=r).map(|i| (-0.5 * (i as f64 / sigma).powi(2)).exp()).collect();
        let sum: f64 = k.iter().sum();
        let (w, h, n) = (p.w as isize, p.h as isize, p.n);
        let pass = |src: &[f64], dx: isize, dy: isize| -> Vec<f64> {
            let mut out = vec![0.0; src.len()];
            for y in 0..h {
                for x in 0..w {
                    for c in 0..n {
                        let v: f64 = (-r..=r)
                            .map(|i| {
                                let (sx, sy) = ((x + i * dx).clamp(0, w - 1), (y + i * dy).clamp(0, h - 1));
                                src[(sy * w + sx) as usize * n + c] * k[(i + r) as usize]
                            })
                            .sum();
                        out[(y * w + x) as usize * n + c] = v / sum;
                    }
                }
            }
            out
        };
        let first: Vec<f64> = p.data.iter().map(|v| *v as f64).collect();
        pass(&pass(&first, 1, 0), 0, 1)
    }

    #[test]
    fn the_gaussian_is_exact_to_less_than_one_16_bit_step() {
        let p = noise(61, 40, 4);
        for sigma in [0.3f32, 1.0, 2.7, 3.99, 4.0, 6.5, 19.0] {
            let got = gaussian(&p, sigma);
            let worst = got.data.iter().zip(exact(&p, sigma as f64)).map(|(a, b)| (*a as f64 - b).abs()).fold(0.0, f64::max);
            assert!(worst < 0.5 / 65535.0, "sigma {sigma}: {worst}");
        }
    }

    #[test]
    fn a_flat_image_stays_flat_for_each_radius() {
        for n in 1..=5 {
            let p = Planes { w: 33, h: 9, n, data: vec![0.7; 33 * 9 * n] };
            for sigma in [0.5, 3.0, 12.0, 400.0, 5000.0] {
                assert!(gaussian(&p, sigma).data.iter().all(|v| (v - 0.7).abs() < 1e-6), "{sigma}");
            }
            for r in [1, 8, 32, 33, 5000] {
                assert!(box_blur(&p, r).data.iter().all(|v| (v - 0.7).abs() < 1e-6), "{r}");
            }
        }
        for (w, h) in [(1, 1), (1, 7), (7, 1), (2, 2)] {
            let p = noise(w, h, 4);
            assert!(gaussian(&p, 9.0).data.iter().chain(&box_blur(&p, 3).data).all(|v| v.is_finite()));
        }
        assert_eq!(gaussian(&Planes::new(0, 0, 4), 2.0).data.len(), 0);
        let p = noise(8, 8, 4);
        assert_eq!((gaussian(&p, 0.0), gaussian(&p, f32::NAN), box_blur(&p, 0)), (p.clone(), p.clone(), p));
    }

    #[test]
    fn the_box_blur_is_the_mean_of_the_square() {
        let p = noise(23, 17, 2);
        for r in [1isize, 2, 5, 30] {
            let got = box_blur(&p, r as usize);
            for (x, y) in [(0, 0), (22, 16), (11, 8), (3, 15)] {
                for c in 0..2 {
                    let mut sum = 0.0;
                    for j in -r..=r {
                        for i in -r..=r {
                            sum += p.pixel((x + i).clamp(0, 22) as usize, (y + j).clamp(0, 16) as usize)[c] as f64;
                        }
                    }
                    let want = sum / ((2 * r + 1) * (2 * r + 1)) as f64;
                    assert!((got.pixel(x as usize, y as usize)[c] as f64 - want).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn unsharp_uses_amount_and_threshold_and_keeps_alpha() {
        let p = noise(40, 30, 4);
        let sharp = unsharp(&p, 0.8, 2.0, 0.0);
        let mut soft = p.clone();
        soft.premultiply();
        let mut soft = gaussian(&soft, 2.0);
        soft.unpremultiply();
        for ((s, o), b) in sharp.data.chunks_exact(4).zip(p.data.chunks_exact(4)).zip(soft.data.chunks_exact(4)) {
            assert_eq!(s[3], o[3]);
            for c in 0..3 {
                assert!((s[c] - (o[c] + 0.8 * (o[c] - b[c]))).abs() < 1e-5);
            }
        }
        assert_eq!(unsharp(&p, 3.0, 2.0, 2.0), p, "no difference reaches the threshold");
        assert_eq!(unsharp(&p, 0.0, 2.0, 0.0), p);
    }

    #[test]
    fn transpose_exchanges_the_axes() {
        let p = noise(35, 18, 3);
        let t = transpose(&p);
        assert_eq!((t.w, t.h), (18, 35));
        assert_eq!(t.pixel(17, 34), p.pixel(34, 17));
        assert_eq!(transpose(&t), p);
    }
}
