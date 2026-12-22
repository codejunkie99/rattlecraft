//! Color from scribbles, repair of JPEG blocks, and regions with similar colors.

use std::sync::Arc;

use rayon::prelude::*;

use super::gmm::{Gmm, Sample};
use super::img::{self, Plane, join_rgb, luma, split_rgb};
use super::progress::Step;
use super::segment::{ImageModel, Object, for_stroke};
use crate::rt_core::raster::Surface;

// ---------------------------------------------------------------------------------------------
// Colorize
// ---------------------------------------------------------------------------------------------

/// A color stroke of the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Scribble {
    pub points: Vec<[f32; 2]>,
    pub radius: f32,
    pub color: [u8; 3],
}

/// The blue and the red color difference of an sRGB color.
fn chroma(c: [u8; 3]) -> [f32; 2] {
    let [r, g, b] = c.map(|v| v as f32);
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    [b - y, r - y]
}

/// Gives a gray image the colors of the scribbles. The colors spread to neighbors with a similar
/// gray value (weighted least squares, after Levin, Lischinski and Weiss 2004). The lightness of
/// the image stays.
pub fn colorize(s: &Surface, scribbles: &[Scribble], step: &Step) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    let y = luma(s);
    let mut marks: Vec<Option<[f32; 2]>> = vec![None; w * h];
    for m in scribbles {
        let c = chroma(m.color);
        for_stroke(&m.points, m.radius, 1.0, w, h, |i| marks[i] = Some(c));
    }
    if marks.iter().all(Option::is_none) {
        return Err("No scribble is inside the image".into());
    }
    step.set(0.1)?;
    let color = spread(&y, &marks);
    step.set(0.9)?;
    let mut out = s.clone_surface();
    out.data.par_chunks_exact_mut(4).enumerate().with_min_len(4096).for_each(|(i, p)| {
        let ([b, r], y) = (color[i], y.data[i]);
        let g = -(0.2126 * r + 0.0722 * b) / 0.7152;
        // A color that is too strong for this lightness gets weaker, but it keeps its hue.
        let mut k = 1.0f32;
        for d in [r, g, b] {
            if y + d > 255.0 {
                k = k.min((255.0 - y) / d);
            } else if y + d < 0.0 {
                k = k.min(-y / d);
            }
        }
        p[0] = img::round_u8(y + k * r);
        p[1] = img::round_u8(y + k * g);
        p[2] = img::round_u8(y + k * b);
    });
    step.set(1.0)?;
    Ok(out)
}

/// Spreads the marked values. A half-size solution gives the start values, so a color can travel
/// far with few rounds.
fn spread(y: &Plane, marks: &[Option<[f32; 2]>]) -> Vec<[f32; 2]> {
    let (w, h) = (y.w, y.h);
    let mut v: Vec<[f32; 2]>;
    if w > 16 && h > 16 {
        let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
        let mut sums = vec![([0.0f32; 2], 0.0f32); nw * nh];
        for (i, m) in marks.iter().enumerate() {
            if let Some(c) = m {
                let s = &mut sums[(i / w / 2) * nw + (i % w) / 2];
                s.0[0] += c[0];
                s.0[1] += c[1];
                s.1 += 1.0;
            }
        }
        let small: Vec<Option<[f32; 2]>> = sums.iter().map(|(s, n)| (*n > 0.0).then(|| [s[0] / n, s[1] / n])).collect();
        let coarse = spread(&y.resized(nw, nh), &small);
        v = (0..w * h).map(|i| coarse[(i / w / 2) * nw + (i % w) / 2]).collect();
    } else {
        let (mut sum, mut n) = ([0.0f32; 2], 0.0f32);
        for c in marks.iter().flatten() {
            sum = [sum[0] + c[0], sum[1] + c[1]];
            n += 1.0;
        }
        v = vec![sum.map(|s| s / n.max(1.0)); w * h];
    }
    for (v, m) in v.iter_mut().zip(marks) {
        if let Some(m) = m {
            *v = *m;
        }
    }
    let link = |i: usize, j: usize| (-(y.data[i] - y.data[j]).powi(2) / 50.0).exp() + 1e-3;
    let cells: [Vec<u32>; 2] =
        std::array::from_fn(|k| (0..w * h).filter(|i| marks[*i].is_none() && (i % w + i / w) % 2 == k).map(|i| i as u32).collect());
    for _ in 0..80 {
        for list in &cells {
            let new: Vec<[f32; 2]> = list
                .par_iter()
                .with_min_len(1024)
                .map(|i| {
                    let i = *i as usize;
                    let (px, py) = (i % w, i / w);
                    let near = [(px > 0).then(|| i - 1), (px + 1 < w).then(|| i + 1), (py > 0).then(|| i - w), (py + 1 < h).then(|| i + w)];
                    let (mut sum, mut n) = ([0.0f32; 2], 1e-9f32);
                    for j in near.into_iter().flatten() {
                        let k = link(i, j);
                        n += k;
                        sum = [sum[0] + k * v[j][0], sum[1] + k * v[j][1]];
                    }
                    [v[i][0] + 1.5 * (sum[0] / n - v[i][0]), v[i][1] + 1.5 * (sum[1] / n - v[i][1])]
                })
                .collect();
            for (i, c) in list.iter().zip(new) {
                v[*i as usize] = c;
            }
        }
    }
    v
}

// ---------------------------------------------------------------------------------------------
// JPEG artifacts
// ---------------------------------------------------------------------------------------------

/// How much larger the steps at the borders of 8 x 8 blocks are than the steps inside the
/// blocks, in gray levels. An image that was never a JPEG file has about 0.
pub fn blockiness(p: &Plane) -> f32 {
    let measure = |p: &Plane| -> f32 {
        let (mut edge, mut inner) = ((0.0f64, 0u32), (0.0f64, 0u32));
        for y in 0..p.h {
            let row = p.row(y);
            for x in 1..p.w {
                let d = (row[x] - row[x - 1]).abs() as f64;
                let part = if x % 8 == 0 { &mut edge } else { &mut inner };
                part.0 += d;
                part.1 += 1;
            }
        }
        (edge.0 / edge.1.max(1) as f64 - inner.0 / inner.1.max(1) as f64) as f32
    };
    (0.5 * (measure(p) + measure(&p.transposed()))).max(0.0)
}

/// Reduces blocks and ringing: the method removes small coefficients of a block transform at 16
/// shifted positions and uses the mean of all results (Nosratinia 2001).
pub fn clean_jpeg(s: &Surface, strength: f32, step: &Step) -> Result<(Surface, f32), String> {
    let level = blockiness(&luma(s));
    let mut out = Vec::new();
    for (k, p) in split_rgb(s).iter().enumerate() {
        step.set(k as f32 / 3.0)?;
        // The step of the quantizer is several times larger than the visible step at a border.
        out.push(shifted_limit(p, strength * (4.0 + 5.0 * level)));
    }
    step.set(1.0)?;
    let rgb: [Plane; 3] = out.try_into().map_err(|_| "Internal error in the block filter".to_string())?;
    Ok((join_rgb(&rgb, s), level))
}

/// The matrix of the 8-point cosine transform.
fn cosine() -> [[f32; 8]; 8] {
    std::array::from_fn(|k| {
        std::array::from_fn(|n| {
            let c = if k == 0 { (0.125f32).sqrt() } else { 0.5 };
            c * (std::f32::consts::PI * (2 * n + 1) as f32 * k as f32 / 16.0).cos()
        })
    })
}

type Block = [[f32; 8]; 8];

/// `a` x `b` x transposed `a`, or the inverse of it.
fn transform(a: &Block, b: &Block, inverse: bool) -> Block {
    let k = |i: usize, j: usize| if inverse { a[j][i] } else { a[i][j] };
    let half: Block = std::array::from_fn(|i| std::array::from_fn(|j| (0..8).map(|n| k(i, n) * b[n][j]).sum()));
    std::array::from_fn(|i| std::array::from_fn(|j| (0..8).map(|n| half[i][n] * k(j, n)).sum()))
}

fn shifted_limit(p: &Plane, limit: f32) -> Plane {
    let (w, h) = (p.w as isize, p.h as isize);
    let c = cosine();
    let mut sum = Plane::new(p.w, p.h, 0.0);
    for shift in 0..16isize {
        let (sx, sy) = (shift % 4 * 2, shift / 4 * 2);
        // Rows of blocks do not share pixels, so each task writes its own rows.
        let bands: Vec<(isize, Vec<f32>)> = (0..=(h + 7) / 8)
            .into_par_iter()
            .map(|by| {
                let y0 = by * 8 - sy;
                let mut band = vec![0.0f32; p.w * 8];
                for bx in 0..=(w + 7) / 8 {
                    let x0 = bx * 8 - sx;
                    if x0 >= w || x0 + 8 <= 0 || y0 >= h || y0 + 8 <= 0 {
                        continue;
                    }
                    let block: Block = std::array::from_fn(|j| std::array::from_fn(|i| p.clamped(x0 + i as isize, y0 + j as isize)));
                    let mut f = transform(&c, &block, false);
                    for (j, row) in f.iter_mut().enumerate() {
                        for (i, v) in row.iter_mut().enumerate() {
                            if i + j > 0 && v.abs() < limit {
                                *v = 0.0;
                            }
                        }
                    }
                    let clean = transform(&c, &f, true);
                    for (j, row) in clean.iter().enumerate() {
                        for (i, v) in row.iter().enumerate() {
                            let x = x0 + i as isize;
                            if x >= 0 && x < w {
                                band[j * p.w + x as usize] = *v;
                            }
                        }
                    }
                }
                (y0, band)
            })
            .collect();
        for (y0, band) in &bands {
            for j in 0..8isize {
                let y = y0 + j;
                if y >= 0 && y < h {
                    let (to, from) = (y as usize * p.w, j as usize * p.w);
                    sum.data[to..to + p.w].iter_mut().zip(&band[from..from + p.w]).for_each(|(o, v)| *o += v / 16.0);
                }
            }
        }
    }
    sum
}

// ---------------------------------------------------------------------------------------------
// Similar regions
// ---------------------------------------------------------------------------------------------

/// Finds all regions with the colors of the marked superpixels. `tolerance` is 0 to 1.
pub fn similar(model: &Arc<ImageModel>, marked: &[bool], tolerance: f32) -> Option<Object> {
    let sp = model.superpixels();
    let sample = |i: usize| Sample { color: sp.regions[i].color, cov: sp.regions[i].cov, weight: sp.regions[i].area };
    let list: Vec<Sample> = (0..sp.len()).filter(|i| marked[*i]).map(sample).collect();
    let colors = Gmm::fit(&list)?;
    let mut inside: Vec<f32> = list.iter().map(|s| colors.sample_energy(s)).collect();
    let limit = img::quantile(&mut inside, 0.9) + 1.0 + 14.0 * tolerance;
    let label: Vec<bool> = (0..sp.len()).map(|i| marked[i] || (model.opacity(i) > 0.5 && colors.sample_energy(&sample(i)) <= limit)).collect();
    let bias = label.iter().map(|l| if *l { 4.0 } else { -4.0 }).collect();
    Some(Object::from_labels(model.clone(), label, bias))
}

#[cfg(test)]
mod tests {
    use super::super::progress::Progress;
    use super::super::testimg::{blob, clouds, compose, coverage, iou, psnr};
    use super::*;

    #[test]
    fn scribbles_color_their_own_region_and_keep_the_lightness() {
        let half = coverage(120, 80, |x, _| x - 60.0);
        let gray = compose(120, 80, |_, _| [90.0; 3], |_, _| [170.0; 3], &half, 0.0, 1);
        let marks = [
            Scribble { points: vec![[10.0, 20.0], [40.0, 60.0]], radius: 2.0, color: [160, 60, 60] },
            Scribble { points: vec![[90.0, 40.0]], radius: 3.0, color: [140, 180, 220] },
        ];
        let out = colorize(&gray, &marks, &Progress::default().whole()).unwrap();
        let (a, b) = (out.get_pixel(50, 5), out.get_pixel(115, 75));
        assert!(a.r > a.b + 40 && b.b > b.r + 40, "{a:?} {b:?}");
        let (new, old) = (luma(&out), luma(&gray));
        assert!(new.data.iter().zip(&old.data).all(|(a, b)| (a - b).abs() < 1.5));
        let far = [Scribble { points: vec![[900.0, 900.0]], radius: 2.0, color: [1, 2, 3] }];
        assert!(colorize(&gray, &far, &Progress::default().whole()).is_err());
    }

    #[test]
    fn block_artifacts_get_smaller() {
        let shape = coverage(128, 96, |x, y| blob(x, y, 64.0, 48.0, 26.0, 0.0, 1.0));
        let clean = compose(128, 96, |x, y| [70.0 + 90.0 * clouds(x, y, 50.0, 3), 100.0, 130.0], |_, _| [215.0, 190.0, 90.0], &shape, 0.0, 1);
        // The quantizer of a low-quality file, on the 8 x 8 grid of each channel.
        let c = cosine();
        let coded = split_rgb(&clean).map(|p| {
            let mut out = p.clone();
            for by in 0..12 {
                for bx in 0..16 {
                    let block: Block = std::array::from_fn(|j| std::array::from_fn(|i| p.at(bx * 8 + i, by * 8 + j)));
                    let mut f = transform(&c, &block, false);
                    f.iter_mut().flatten().for_each(|v| *v = (*v / 45.0).round() * 45.0);
                    let back = transform(&c, &f, true);
                    (0..64).for_each(|k| out.data[(by * 8 + k / 8) * 128 + bx * 8 + k % 8] = back[k / 8][k % 8]);
                }
            }
            out
        });
        let coded = join_rgb(&coded, &clean);
        let (out, level) = clean_jpeg(&coded, 1.0, &Progress::default().whole()).unwrap();
        assert!(level > 0.5 && blockiness(&luma(&clean)) < 0.3 * level, "{level} {}", blockiness(&luma(&clean)));
        assert!(blockiness(&luma(&out)) < 0.5 * level);
        assert!(psnr(&out, &clean) > psnr(&coded, &clean) + 0.5, "{} {}", psnr(&out, &clean), psnr(&coded, &clean));
    }

    #[test]
    fn the_block_transform_has_an_inverse() {
        let c = cosine();
        let b: Block = std::array::from_fn(|j| std::array::from_fn(|i| (i * 31 + j * 17) as f32 % 97.0));
        let back = transform(&c, &transform(&c, &b, false), true);
        assert!((0..64).all(|k| (back[k / 8][k % 8] - b[k / 8][k % 8]).abs() < 1e-2));
    }

    #[test]
    fn regions_with_the_same_color_are_found() {
        let two = |x: f32, y: f32| blob(x, y, 80.0, 80.0, 40.0, 0.0, 1.0).max(blob(x, y, 230.0, 90.0, 35.0, 0.0, 1.0));
        let both = coverage(320, 170, two);
        let s = compose(320, 170, |_, y| [60.0, 90.0 + y * 0.1, 140.0], |_, _| [220.0, 120.0, 40.0], &both, 3.0, 2);
        let model = Arc::new(ImageModel::new(s));
        let sp = model.superpixels();
        let marked: Vec<bool> = sp.regions.iter().map(|r| (r.center[0] - 80.0).hypot(r.center[1] - 80.0) < 25.0).collect();
        let o = similar(&model, &marked, 0.3).unwrap();
        assert!(iou(o.mask(), &both) > 0.95, "{}", iou(o.mask(), &both));
        assert!(similar(&model, &vec![false; sp.len()], 0.3).is_none());
    }
}
