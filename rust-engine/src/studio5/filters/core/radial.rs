//! Averages along circles (spin) and along lines through a center (zoom).
//!
//! A short path uses single samples of the image. For a long path that is slow. Then the
//! image is read once along rings (or rays), running sums give the averages there, and each
//! pixel reads the result between the nearest rings (or rays).

use std::f32::consts::TAU;

use rayon::prelude::*;

use super::super::registry::FilterContext;
use super::img::{Edge, Img, Px, Sampler, lerp};

/// Up to this length in pixels a path uses single samples.
const DIRECT: f32 = 8.0;
/// From this length on, only the rings or rays count. Between the two lengths the methods mix.
const POLAR: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// A few samples at irregular positions. Fast, with visible grain.
    Draft,
    /// Linear interpolation between pixels.
    Good,
    /// Cubic interpolation between pixels.
    Best,
}

/// The polar image after the average: one row for each ring or ray, with its own length.
struct Lines {
    start: Vec<usize>,
    px: Vec<Px>,
}

impl Lines {
    fn row(&self, i: usize) -> &[Px] {
        &self.px[self.start[i]..self.start[i + 1]]
    }

    /// Builds the rows in parallel. `len(i)` is the length of row `i`.
    fn build(ctx: &FilterContext, rows: usize, len: impl Fn(usize) -> usize, fill: impl Fn(usize, &mut [Px]) + Sync) -> Result<Lines, String> {
        let mut start = Vec::with_capacity(rows + 1);
        start.push(0);
        for i in 0..rows {
            start.push(start[i] + len(i));
        }
        let mut px = vec![[0.0f32; 4]; start[rows]];
        let mut parts = Vec::with_capacity(rows);
        let mut rest = px.as_mut_slice();
        for i in 0..rows {
            let (a, b) = rest.split_at_mut(start[i + 1] - start[i]);
            parts.push(a);
            rest = b;
        }
        parts.into_par_iter().enumerate().for_each(|(i, row)| {
            if !row.is_empty() && !ctx.cancelled() {
                fill(i, row);
            }
        });
        ctx.check()?;
        Ok(Lines { start, px })
    }
}

/// The weights of a Catmull-Rom interpolation between four rows.
fn weights(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [0.5 * (2.0 * t2 - t - t3), 0.5 * (2.0 - 5.0 * t2 + 3.0 * t3), 0.5 * (t + 4.0 * t2 - 3.0 * t3), 0.5 * (t3 - t2)]
}

fn farthest(cx: f32, cy: f32, w: usize, h: usize) -> f32 {
    let (dx, dy) = (cx.abs().max((w as f32 - cx).abs()), cy.abs().max((h as f32 - cy).abs()));
    dx.hypot(dy)
}

/// A number from 0 to 1 that depends only on the position.
fn grain(x: usize, y: usize) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    (h ^ (h >> 15)) as f32 / u32::MAX as f32
}

fn sample(s: &Sampler, q: Quality, x: f32, y: f32) -> Px {
    if q == Quality::Best { s.cubic(x, y) } else { s.bilinear(x, y) }
}

/// The average of `n` samples. `at(t)` gives the position for `t` from -0.5 to 0.5.
fn direct(s: &Sampler, q: Quality, n: usize, shift: f32, at: impl Fn(f32) -> (f32, f32)) -> Px {
    let mut sum = [0.0f32; 4];
    for i in 0..n {
        let (x, y) = at((i as f32 + 0.5 + shift) / n as f32 - 0.5);
        let p = sample(s, q, x, y);
        for c in 0..4 {
            sum[c] += p[c];
        }
    }
    sum.map(|v| v / n as f32)
}

/// Turns the image around `(cx, cy)` and averages all positions from `-angle / 2` to
/// `angle / 2` (radians).
pub fn spin(ctx: &FilterContext, src: &Img, cx: f32, cy: f32, angle: f32, q: Quality) -> Result<Img, String> {
    let (w, h) = (src.w, src.h);
    let angle = angle.clamp(0.0, TAU);
    let s = Sampler { img: src, edge: Edge::Repeat };
    let far = farthest(cx, cy, w, h);
    // Without rings all pixels use single samples, also the ones with a path longer than `DIRECT`.
    let polar = q != Quality::Draft && far * angle >= POLAR;
    let rings = if polar { far.ceil() as usize + 4 } else { 0 };
    // The average is smooth, so eight values for each path length are enough.
    let steps = ((TAU / angle.max(1e-6) * 8.0).ceil() as usize).max(32);
    let source = |r: usize| ((TAU * r as f32).ceil() as usize).max(8);
    let lines = Lines::build(
        ctx,
        rings,
        |r| if (r as f32 + 3.0) * angle < DIRECT { 0 } else { steps.min(source(r)) },
        |r, out| {
            let n = source(r);
            let mut sums = Vec::with_capacity(n + 1);
            let mut acc = [0.0f64; 4];
            sums.push(acc);
            for i in 0..n {
                let (sin, cos) = (i as f32 / n as f32 * TAU).sin_cos();
                let p = sample(&s, q, cx + cos * r as f32, cy + sin * r as f32);
                for c in 0..4 {
                    acc[c] += p[c] as f64;
                }
                sums.push(acc);
            }
            // The integral from sample 0 to position `u`, with complete turns.
            let integral = |u: f64| -> [f64; 4] {
                let turns = (u / n as f64).floor();
                let v = u - turns * n as f64;
                let i = (v as usize).min(n - 1);
                let f = v - i as f64;
                let mut o = [0.0; 4];
                for c in 0..4 {
                    o[c] = turns * acc[c] + sums[i][c] + (sums[i + 1][c] - sums[i][c]) * f;
                }
                o
            };
            let half = (angle as f64 / std::f64::consts::TAU * n as f64 * 0.5).max(0.5);
            let m = out.len();
            for (k, o) in out.iter_mut().enumerate() {
                let u = k as f64 / m as f64 * n as f64 + 0.5;
                let (a, b) = (integral(u - half), integral(u + half));
                for c in 0..4 {
                    o[c] = ((b[c] - a[c]) / (2.0 * half)) as f32;
                }
            }
        },
    )?;
    ctx.report(0.5);
    let ring = |r: usize, turn: f32| -> Px {
        let row = lines.row(r);
        let u = turn * row.len() as f32;
        let i = (u as usize).min(row.len() - 1);
        lerp(row[i], row[if i + 1 == row.len() { 0 } else { i + 1 }], u - i as f32)
    };
    Img::from_rows(ctx, w, h, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let r = dx.hypot(dy);
            let len = r * angle;
            let mix = if polar { ((len - DIRECT) / (POLAR - DIRECT)).clamp(0.0, 1.0) } else { 0.0 };
            let mut a = [0.0; 4];
            if mix < 1.0 {
                let n = (len.ceil() as usize).clamp(1, if q == Quality::Draft { 6 } else { 16 });
                let shift = if q == Quality::Draft && n > 1 { grain(x, y) - 0.5 } else { 0.0 };
                a = direct(&s, if n == 1 { Quality::Best } else { q }, n, shift, |t| {
                    let (sin, cos) = (t * angle).sin_cos();
                    (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos)
                });
            }
            if mix > 0.0 {
                let turn = (dy.atan2(dx) / TAU).rem_euclid(1.0);
                let i = r as usize;
                let k = weights(r - i as f32);
                let mut b = [0.0f32; 4];
                for (j, k) in k.iter().enumerate() {
                    let p = ring((i + j).max(1) - 1, turn);
                    for c in 0..4 {
                        b[c] += p[c] * k;
                    }
                }
                a = lerp(a, b, mix);
            }
            *o = a;
        }
    })
}

/// Makes the image larger and smaller around `(cx, cy)` and averages all factors from
/// `1 - amount / 2` to `1 + amount / 2`.
pub fn zoom(ctx: &FilterContext, src: &Img, cx: f32, cy: f32, amount: f32, q: Quality) -> Result<Img, String> {
    let (w, h) = (src.w, src.h);
    let amount = amount.clamp(0.0, 1.0);
    let s = Sampler { img: src, edge: Edge::Repeat };
    let far = farthest(cx, cy, w, h);
    let polar = q != Quality::Draft && far * amount >= POLAR;
    let rays = if polar { ((TAU * far).ceil() as usize).max(16) } else { 0 };
    // Each ray stores the average at distances with a constant ratio, eight values for each
    // path length.
    let first = DIRECT / amount.max(1e-6) * 0.95;
    let ratio = (1.0 + amount / 8.0).ln();
    let stored = if polar { ((far * 1.01 / first).ln() / ratio).ceil().max(0.0) as usize + 2 } else { 0 };
    let reach = (far * (1.0 + amount * 0.5) * 1.02).ceil() as usize + 2;
    let lines = Lines::build(
        ctx,
        rays,
        |_| stored,
        |k, out| {
            let (sin, cos) = (k as f32 / rays as f32 * TAU).sin_cos();
            let mut sums = Vec::with_capacity(reach + 1);
            let mut acc = [0.0f64; 4];
            sums.push(acc);
            for i in 0..reach {
                let r = i as f32 + 0.5;
                let p = sample(&s, q, cx + cos * r, cy + sin * r);
                for c in 0..4 {
                    acc[c] += p[c] as f64;
                }
                sums.push(acc);
            }
            let integral = |r: f64| -> [f64; 4] {
                let i = (r as usize).min(reach - 1);
                let f = (r - i as f64).min(1.0);
                std::array::from_fn(|c| sums[i][c] + (sums[i + 1][c] - sums[i][c]) * f)
            };
            for (j, o) in out.iter_mut().enumerate() {
                let r = (first * (j as f32 * ratio).exp()) as f64;
                let (r0, r1) = (r * (1.0 - amount as f64 * 0.5), r * (1.0 + amount as f64 * 0.5));
                let (a, b) = (integral(r0), integral(r1));
                for c in 0..4 {
                    o[c] = ((b[c] - a[c]) / (r1 - r0)) as f32;
                }
            }
        },
    )?;
    ctx.report(0.5);
    Img::from_rows(ctx, w, h, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let r = dx.hypot(dy);
            let len = r * amount;
            let mix = if polar { ((len - DIRECT) / (POLAR - DIRECT)).clamp(0.0, 1.0) } else { 0.0 };
            let mut a = [0.0; 4];
            if mix < 1.0 {
                let n = (len.ceil() as usize).clamp(1, if q == Quality::Draft { 6 } else { 16 });
                let shift = if q == Quality::Draft && n > 1 { grain(x, y) - 0.5 } else { 0.0 };
                a = direct(&s, if n == 1 { Quality::Best } else { q }, n, shift, |t| (cx + dx * (1.0 + t * amount), cy + dy * (1.0 + t * amount)));
            }
            if mix > 0.0 {
                let u = (dy.atan2(dx) / TAU).rem_euclid(1.0) * rays as f32;
                let i = u as usize;
                let k = weights(u - i as f32);
                let v = ((r / first).ln() / ratio).clamp(0.0, (stored - 1) as f32);
                let j = (v as usize).min(stored - 2);
                let mut b = [0.0f32; 4];
                for (d, k) in k.iter().enumerate() {
                    let line = lines.row((i + d + rays - 1) % rays);
                    let p = lerp(line[j], line[j + 1], v - j as f32);
                    for c in 0..4 {
                        b[c] += p[c] * k;
                    }
                }
                a = lerp(a, b, mix);
            }
            *o = a;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::conv::tests::difference;
    use super::*;

    /// A smooth image, so that the interpolation error does not hide other errors.
    fn waves(w: usize, h: usize) -> Img {
        let mut i = Img::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (x as f32, y as f32);
                let f = |a: f32, b: f32| 0.5 + 0.5 * (u * a + v * b).sin();
                i.px[y * w + x] = [f(0.21, 0.13), f(-0.11, 0.24), f(0.3, 0.0), 1.0];
            }
        }
        i
    }

    fn slow(img: &Img, at: impl Fn(f32, f32, f32) -> (f32, f32)) -> Img {
        let s = Sampler { img, edge: Edge::Repeat };
        let mut out = Img::new(img.w, img.h);
        for y in 0..img.h {
            for x in 0..img.w {
                out.px[y * img.w + x] = direct(&s, Quality::Best, 600, 0.0, |t| at(x as f32 + 0.5, y as f32 + 0.5, t));
            }
        }
        out
    }

    #[test]
    fn spin_agrees_with_many_single_samples() {
        let img = waves(90, 70);
        let (cx, cy) = (40.0, 30.5);
        // With 0.157 the longest path is between `DIRECT` and `POLAR`.
        for angle in [0.05f32, 0.157, 0.4, 2.5] {
            let want = slow(&img, |x, y, t| {
                let (s, c) = (t * angle).sin_cos();
                (cx + (x - cx) * c - (y - cy) * s, cy + (x - cx) * s + (y - cy) * c)
            });
            for q in [Quality::Good, Quality::Best] {
                let d = difference(&spin(&FilterContext::default(), &img, cx, cy, angle, q).unwrap(), &want);
                assert!(d < 0.03, "{angle} {q:?}: {d}");
            }
        }
    }

    #[test]
    fn zoom_agrees_with_many_single_samples() {
        let img = waves(120, 80);
        let (cx, cy) = (50.0, 44.0);
        for amount in [0.02f32, 0.13, 0.3, 1.0] {
            let want = slow(&img, |x, y, t| (cx + (x - cx) * (1.0 + t * amount), cy + (y - cy) * (1.0 + t * amount)));
            for q in [Quality::Good, Quality::Best] {
                let d = difference(&zoom(&FilterContext::default(), &img, cx, cy, amount, q).unwrap(), &want);
                assert!(d < 0.03, "{amount} {q:?}: {d}");
            }
        }
    }

    /// Images without rings or rays, with some, and with all of them, for each length of the path.
    #[test]
    fn small_images_accept_each_angle_and_amount() {
        let ctx = FilterContext::default();
        for (w, h) in [(1, 1), (1, 40), (40, 1), (24, 16)] {
            let img = waves(w, h);
            for (cx, cy) in [(w as f32 / 2.0, h as f32 / 2.0), (0.0, 0.0), (-9.0, 25.0)] {
                for q in [Quality::Draft, Quality::Good, Quality::Best] {
                    for i in 0..=60 {
                        let k = i as f32 / 60.0;
                        for out in [spin(&ctx, &img, cx, cy, k * TAU, q), zoom(&ctx, &img, cx, cy, k, q)] {
                            let out = out.unwrap();
                            assert_eq!((out.w, out.h), (w, h));
                            // The cubic interpolation can go a little over the values of the image.
                            let valid = out.px.iter().flatten().all(|v| (-0.2..=1.2).contains(v));
                            assert!(valid, "{w}x{h}, center {cx} {cy}, {q:?}, {k}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_center_outside_the_image_is_valid() {
        let img = waves(30, 20);
        let ctx = FilterContext::default();
        for (cx, cy) in [(-50.0, 10.0), (15.0, 400.0), (0.0, 0.0)] {
            spin(&ctx, &img, cx, cy, 1.0, Quality::Good).unwrap();
            zoom(&ctx, &img, cx, cy, 0.5, Quality::Best).unwrap();
        }
        assert!(difference(&spin(&ctx, &img, 15.0, 10.0, 0.0, Quality::Good).unwrap(), &img) < 1e-6);
        assert!(difference(&zoom(&ctx, &img, 15.0, 10.0, 0.0, Quality::Good).unwrap(), &img) < 1e-6);
    }
}
