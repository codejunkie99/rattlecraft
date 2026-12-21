//! Matting: soft opacity for hair, fur and motion blur, and the true colors of the object.
//!
//! A mask gives a trimap: sure object, sure background and an unknown band between them. In the
//! band, closed-form matting (Levin, Lischinski and Weiss 2008) finds the opacity: in each small
//! window the opacity is a linear function of the color. A multi-level solver then finds the
//! colors of the object without the background (Germer et al. 2020).

use rayon::prelude::*;

use super::img::{Area2, Plane, bounds, distance_to, dot, invert_sym, mul_sym, resize_surface, round_u8, split_rgb};
use super::progress::Step;
use crate::rt_core::raster::{Mask8, Surface};

/// The variance that the matting windows add to each color channel, on the 0 to 1 scale.
const EPSILON: f32 = 1e-5;
/// The solver uses a smaller copy when the area of the band has more pixels.
const MAX_PIXELS: usize = 900_000;

/// Makes a trimap from a mask: 255 is object, 0 is background, 128 is unknown. The unknown band
/// reaches `inner` pixels into the object and `outer` pixels into the background.
pub fn trimap(mask: &Mask8, inner: f32, outer: f32) -> Mask8 {
    let (w, h) = (mask.w as usize, mask.h as usize);
    let solid: Vec<bool> = mask.data.iter().map(|v| *v >= 250).collect();
    let empty: Vec<bool> = mask.data.iter().map(|v| *v <= 5).collect();
    let not = |v: &[bool]| v.iter().map(|b| !b).collect::<Vec<_>>();
    let (to_soft, to_mask) = rayon::join(|| distance_to(&not(&solid), w, h), || distance_to(&not(&empty), w, h));
    let mut out = Mask8::new(mask.w, mask.h, 128);
    for (i, o) in out.data.iter_mut().enumerate() {
        if solid[i] && to_soft.data[i] > inner {
            *o = 255;
        } else if empty[i] && to_mask.data[i] > outer {
            *o = 0;
        }
    }
    out
}

/// The matting Laplacian of an image in the form of windows of 3 x 3 pixels.
struct Laplacian {
    w: usize,
    h: usize,
    color: Vec<[f32; 3]>,
    /// The mean color and the inverse covariance of the window around each inner pixel.
    windows: Vec<([f32; 3], [f32; 6])>,
}

impl Laplacian {
    fn new(color: Vec<[f32; 3]>, w: usize, h: usize) -> Self {
        let windows = (0..w * h)
            .into_par_iter()
            .with_min_len(1024)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if x == 0 || y == 0 || x + 1 >= w || y + 1 >= h {
                    return ([0.0; 3], [0.0; 6]);
                }
                let (mut m, mut s) = ([0.0f32; 3], [0.0f32; 6]);
                for yy in y - 1..=y + 1 {
                    for c in &color[yy * w + x - 1..=yy * w + x + 1] {
                        (0..3).for_each(|k| m[k] += c[k] / 9.0);
                        for (k, (a, b)) in [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)].iter().enumerate() {
                            s[k] += c[*a] * c[*b] / 9.0;
                        }
                    }
                }
                for (k, (a, b)) in [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)].iter().enumerate() {
                    s[k] -= m[*a] * m[*b];
                    if a == b {
                        s[k] = s[k].max(0.0) + EPSILON / 9.0;
                    }
                }
                (m, invert_sym(&s))
            })
            .collect();
        Self { w, h, color, windows }
    }

    /// The product of the Laplacian matrix and a vector. The matrix is never stored: each window
    /// fits a linear function of the color, and the result is the sum of the residuals.
    fn apply(&self, p: &[f32]) -> Vec<f32> {
        let (w, h) = (self.w, self.h);
        let fit: Vec<([f32; 3], f32)> = (0..w * h)
            .into_par_iter()
            .with_min_len(1024)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if x == 0 || y == 0 || x + 1 >= w || y + 1 >= h {
                    return ([0.0; 3], 0.0);
                }
                let (m, inv) = &self.windows[i];
                let (mut mean, mut cross) = (0.0f32, [0.0f32; 3]);
                for yy in y - 1..=y + 1 {
                    for j in yy * w + x - 1..=yy * w + x + 1 {
                        mean += p[j] / 9.0;
                        (0..3).for_each(|k| cross[k] += (self.color[j][k] - m[k]) * p[j] / 9.0);
                    }
                }
                let a = mul_sym(inv, cross);
                (a, mean - dot(a, *m))
            })
            .collect();
        (0..w * h)
            .into_par_iter()
            .with_min_len(1024)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let mut sum = 0.0;
                for yy in y.saturating_sub(1).max(1)..=(y + 1).min(h.saturating_sub(2)) {
                    for xx in x.saturating_sub(1).max(1)..=(x + 1).min(w.saturating_sub(2)) {
                        let (a, b) = &fit[yy * w + xx];
                        sum += p[i] - dot(*a, self.color[i]) - b;
                    }
                }
                sum
            })
            .collect()
    }
}

/// Computes the opacity (0 to 1) from a trimap. Known pixels keep their value.
pub fn alpha(image: &Surface, tri: &Mask8, step: &Step) -> Result<Plane, String> {
    let (w, h) = (image.w as usize, image.h as usize);
    if tri.data.len() != w * h {
        return Err("The trimap and the image have different sizes".into());
    }
    let mut out = Plane { w, h, data: tri.data.iter().map(|v| if *v == 255 { 1.0 } else { 0.0 }).collect() };
    let unknown = |i: usize| tri.data[i] != 0 && tri.data[i] != 255;
    let Some(b) = bounds(w, h, unknown) else { return Ok(out) };
    let area = b.grown(3, w, h);
    let (part, map) = cut(image, tri, &area);
    let count = area.w() * area.h();
    let solved = if count > MAX_PIXELS {
        // A smaller copy gives the start, and a guided filter transfers it to the full size.
        let k = (MAX_PIXELS as f32 / count as f32).sqrt();
        let (sw, sh) = (((area.w() as f32 * k) as usize).max(3), ((area.h() as f32 * k) as usize).max(3));
        let small = resize_surface(&part, sw, sh);
        let coarse = Plane { w: area.w(), h: area.h(), data: map.iter().map(|v| *v as f32).collect() }.resized(sw, sh);
        let known: Vec<u8> = coarse
            .data
            .iter()
            .map(|v| {
                if *v > 254.0 {
                    255
                } else if *v < 1.0 {
                    0
                } else {
                    128
                }
            })
            .collect();
        let a = solve(&small, &known, step)?.resized(area.w(), area.h());
        let guide = split_rgb(&part).map(|p| p.map(|v| v / 255.0));
        super::img::guided_filter_rgb(&guide, &a, (1.5 / k).ceil() as usize + 1, 1e-4)
    } else {
        solve(&part, &map, step)?
    };
    for y in 0..area.h() {
        for x in 0..area.w() {
            let i = (y + area.y0) * w + x + area.x0;
            if unknown(i) {
                out.data[i] = solved.at(x, y).clamp(0.0, 1.0);
            }
        }
    }
    Ok(out)
}

fn cut(image: &Surface, tri: &Mask8, a: &Area2) -> (Surface, Vec<u8>) {
    let w = image.w as usize;
    let mut s = Surface::blank(a.w() as u32, a.h() as u32);
    let mut t = vec![0u8; a.w() * a.h()];
    for y in 0..a.h() {
        let from = (y + a.y0) * w + a.x0;
        s.data[y * a.w() * 4..(y + 1) * a.w() * 4].copy_from_slice(&image.data[from * 4..(from + a.w()) * 4]);
        t[y * a.w()..(y + 1) * a.w()].copy_from_slice(&tri.data[from..from + a.w()]);
    }
    (s, t)
}

/// Solves the linear system of closed-form matting with conjugate gradients.
fn solve(image: &Surface, tri: &[u8], step: &Step) -> Result<Plane, String> {
    let (w, h) = (image.w as usize, image.h as usize);
    let color: Vec<[f32; 3]> = image.data.chunks_exact(4).map(|p| [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]).collect();
    // The start value follows the distances to the known object and to the known background.
    let to_in = distance_to(&tri.iter().map(|v| *v == 255).collect::<Vec<_>>(), w, h);
    let to_out = distance_to(&tri.iter().map(|v| *v == 0).collect::<Vec<_>>(), w, h);
    let mut x: Vec<f32> = (0..w * h).map(|i| to_out.data[i] / (to_in.data[i] + to_out.data[i]).max(1e-6)).collect();
    if w < 3 || h < 3 {
        return Ok(Plane { w, h, data: x });
    }
    let l = Laplacian::new(color, w, h);
    const LAMBDA: f32 = 100.0;
    let known: Vec<f32> = tri.iter().map(|v| if *v == 0 || *v == 255 { LAMBDA } else { 0.0 }).collect();
    let apply = |p: &[f32]| -> Vec<f32> {
        let mut v = l.apply(p);
        v.iter_mut().zip(&known).zip(p).for_each(|((v, k), p)| *v += k * p + 1e-6 * p);
        v
    };
    let inner = |a: &[f32], b: &[f32]| -> f64 {
        a.par_chunks(4096)
            .zip(b.par_chunks(4096))
            .map(|(a, b)| a.iter().zip(b).map(|(a, b)| *a as f64 * *b as f64).sum::<f64>())
            .collect::<Vec<_>>()
            .iter()
            .sum()
    };
    let target: Vec<f32> = tri.iter().map(|v| if *v == 255 { LAMBDA } else { 0.0 }).collect();
    let ax = apply(&x);
    let mut r: Vec<f32> = target.iter().zip(&ax).map(|(t, a)| t - a).collect();
    let scale: Vec<f32> = known.iter().map(|k| 1.0 / (k + 4.0)).collect();
    let mut z: Vec<f32> = r.iter().zip(&scale).map(|(r, s)| r * s).collect();
    let mut p = z.clone();
    let mut rz = inner(&r, &z);
    let first = rz.max(1e-12);
    const ROUNDS: usize = 250;
    for k in 0..ROUNDS {
        if k % 8 == 0 {
            step.set(k as f32 / ROUNDS as f32)?;
        }
        if rz < first * 1e-7 || rz <= 1e-12 {
            break;
        }
        let q = apply(&p);
        let pq = inner(&p, &q);
        if !(pq > 0.0) {
            break;
        }
        let a = (rz / pq) as f32;
        x.iter_mut().zip(&p).for_each(|(x, p)| *x += a * p);
        r.iter_mut().zip(&q).for_each(|(r, q)| *r -= a * q);
        z.iter_mut().zip(r.iter().zip(&scale)).for_each(|(z, (r, s))| *z = r * s);
        let next = inner(&r, &z);
        let b = (next / rz) as f32;
        rz = next;
        p.iter_mut().zip(&z).for_each(|(p, z)| *p = z + b * *p);
    }
    step.set(1.0)?;
    Ok(Plane { w, h, data: x })
}

/// Estimates the colors of the object. The input pixel is a mix of the object and the background
/// with the opacity `alpha`; the result has the object color and no color from the background.
pub fn foreground(image: &Surface, alpha: &Plane) -> Surface {
    let (w, h) = (image.w as usize, image.h as usize);
    let mut sizes = vec![(w, h)];
    while let Some((a, b)) = sizes.last().copied().filter(|(a, b)| *a > 1 || *b > 1) {
        sizes.push((a.div_ceil(2), b.div_ceil(2)));
    }
    let (mut f, mut b, mut last) = (vec![[0.5f32; 3]], vec![[0.5f32; 3]], (1usize, 1usize));
    for (k, (lw, lh)) in sizes.iter().copied().enumerate().rev() {
        let (img, a) = if k == 0 { (image.clone_surface(), alpha.clone()) } else { (resize_surface(image, lw, lh), alpha.resized(lw, lh)) };
        let up = |v: &[[f32; 3]]| -> Vec<[f32; 3]> {
            (0..lw * lh).map(|i| v[(i / lw * last.1 / lh).min(last.1 - 1) * last.0 + (i % lw * last.0 / lw).min(last.0 - 1)]).collect()
        };
        (f, b) = (up(&f), up(&b));
        last = (lw, lh);
        for _ in 0..if k > 4 { 10 } else { 3 } {
            // For each pixel: the mix gives the image color, and both colors are smooth where the
            // opacity changes.
            let new: Vec<([f32; 3], [f32; 3])> = (0..lw * lh)
                .into_par_iter()
                .with_min_len(1024)
                .map(|i| {
                    let (x, y) = (i % lw, i / lw);
                    let a0 = a.data[i];
                    let (a1, mut s) = (1.0 - a0, 0.0f32);
                    let (mut fs, mut bs) = ([0.0f32; 3], [0.0f32; 3]);
                    let near = [(x > 0).then(|| i - 1), (x + 1 < lw).then(|| i + 1), (y > 0).then(|| i - lw), (y + 1 < lh).then(|| i + lw)];
                    for j in near.into_iter().flatten() {
                        let k = 5e-3 + (a0 - a.data[j]).abs();
                        s += k;
                        (0..3).for_each(|c| {
                            fs[c] += k * f[j][c];
                            bs[c] += k * b[j][c];
                        });
                    }
                    let (m00, m01, m11) = (a0 * a0 + s, a0 * a1, a1 * a1 + s);
                    let det = (m00 * m11 - m01 * m01).max(1e-12);
                    let p = &img.data[i * 4..i * 4 + 3];
                    let (mut nf, mut nb) = ([0.0; 3], [0.0; 3]);
                    for c in 0..3 {
                        let v = p[c] as f32 / 255.0;
                        let (r0, r1) = (a0 * v + fs[c], a1 * v + bs[c]);
                        nf[c] = ((m11 * r0 - m01 * r1) / det).clamp(0.0, 1.0);
                        nb[c] = ((m00 * r1 - m01 * r0) / det).clamp(0.0, 1.0);
                    }
                    (nf, nb)
                })
                .collect();
            for (i, (nf, nb)) in new.into_iter().enumerate() {
                f[i] = nf;
                b[i] = nb;
            }
        }
    }
    let mut out = image.clone_surface();
    for (i, p) in out.data.chunks_exact_mut(4).enumerate() {
        // A solid pixel has the object color already.
        if alpha.data[i] < 0.998 {
            (0..3).for_each(|c| p[c] = round_u8(f[i][c] * 255.0));
        }
    }
    out
}

/// Finds a soft opacity from a mask. `radius` is the half width of the band in pixels that the
/// method decides again.
pub fn refine(image: &Surface, mask: &Mask8, radius: f32, step: &Step) -> Result<Plane, String> {
    alpha(image, &trimap(mask, radius, radius), step)
}

#[cfg(test)]
mod tests {
    use super::super::progress::Progress;
    use super::super::testimg::{blob, clouds, compose};
    use super::*;

    /// A disc with a soft border and thin hairs.
    fn hairy(w: usize, h: usize) -> (Surface, Plane) {
        let truth = Plane::from_fn(w, h, |x, y| {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = blob(x, y, w as f32 * 0.5, h as f32 * 0.5, 45.0, 0.0, 1.0);
            let angle = (y - h as f32 * 0.5).atan2(x - w as f32 * 0.5);
            let hair = if d < 0.0 && d > -14.0 { ((angle * 26.0).cos() * 4.0 - 2.6).clamp(0.0, 1.0) * (1.0 + d / 14.0) * 0.9 } else { 0.0 };
            ((d + 2.0) / 4.0).clamp(0.0, 1.0).max(hair)
        });
        let s = compose(
            w,
            h,
            |x, y| [40.0 + 30.0 * clouds(x, y, 50.0, 1), 120.0 + 20.0 * clouds(x, y, 40.0, 2), 60.0],
            |x, _| [200.0 + x * 0.1, 110.0, 60.0],
            &truth,
            0.0,
            5,
        );
        (s, truth)
    }

    fn error(a: &Plane, b: &Plane, f: impl Fn(usize) -> bool) -> f32 {
        let list: Vec<f32> = (0..a.data.len()).filter(|i| f(*i)).map(|i| (a.data[i] - b.data[i]).abs()).collect();
        list.iter().sum::<f32>() / list.len().max(1) as f32
    }

    #[test]
    fn the_opacity_of_hair_is_recovered() {
        let (w, h) = (180, 150);
        let (s, truth) = hairy(w, h);
        let hard = truth.map(|v| (v > 0.5) as u8 as f32).to_mask();
        let tri = trimap(&hard, 6.0, 18.0);
        let a = alpha(&s, &tri, &Progress::default().whole()).unwrap();
        let band = |i: usize| tri.data[i] == 128;
        let (new, old) = (error(&a, &truth, band), error(&Plane::from_mask(&hard), &truth, band));
        assert!(new < 0.035 && new < 0.4 * old, "mean error {new}, hard mask {old}");
        for i in 0..w * h {
            assert!(tri.data[i] == 128 || (a.data[i] - tri.data[i] as f32 / 255.0).abs() < 1e-6);
        }
    }

    #[test]
    fn the_object_color_has_no_background_color() {
        let (s, truth) = hairy(180, 150);
        let f = foreground(&s, &truth);
        let mut worst = 0.0f32;
        for (i, a) in truth.data.iter().enumerate().filter(|(_, a)| **a > 0.3) {
            let want = [200.0 + (i % 180) as f32 * 0.1, 110.0, 60.0];
            let d = (0..3).map(|c| (f.data[i * 4 + c] as f32 - want[c]).abs()).fold(0.0, f32::max);
            worst = worst.max(d * a);
        }
        assert!(worst < 16.0, "largest color error {worst}");
    }

    #[test]
    fn a_trimap_has_the_requested_band() {
        let mut m = Mask8::new(60, 40, 0);
        for y in 10..30 {
            for x in 20..40 {
                m.set(x, y, 255);
            }
        }
        let t = trimap(&m, 3.0, 5.0);
        assert_eq!([t.get(30, 20), t.get(21, 20), t.get(16, 20), t.get(10, 20)], [255, 128, 128, 0]);
        let empty = trimap(&Mask8::new(9, 9, 0), 3.0, 3.0);
        assert!(empty.data.iter().all(|v| *v == 0));
        let s = Surface::blank(9, 9);
        assert!(alpha(&s, &Mask8::new(4, 4, 0), &Progress::default().whole()).is_err());
        assert_eq!(alpha(&Surface::blank(2, 2), &Mask8::new(2, 2, 128), &Progress::default().whole()).unwrap().data.len(), 4);
    }
}
