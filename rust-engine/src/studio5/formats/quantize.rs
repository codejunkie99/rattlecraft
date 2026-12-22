//! Color reduction for PNG-8 and GIF: an adaptive palette and two kinds of dither.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::rt_core::raster::Surface;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dither {
    None,
    /// Moves the error of each pixel to its neighbors.
    Diffusion,
    /// Uses a fixed 8 × 8 threshold pattern.
    Pattern,
}

pub struct Indexed {
    pub palette: Vec<[u8; 4]>,
    pub index: Vec<u8>,
}

/// How a pixel keeps its opacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpha {
    /// The palette holds colors with partial opacity.
    Full,
    /// A pixel is opaque or completely transparent.
    OneBit,
}

#[derive(Clone, Copy, Default)]
struct Bin {
    count: f64,
    sum: [f64; 4],
}

impl Bin {
    fn mean(&self) -> [f64; 4] {
        self.sum.map(|s| s / self.count.max(1.0))
    }
}

/// Weights of red, green, blue and opacity for the distance between two colors.
const WEIGHT: [f64; 4] = [0.65, 1.0, 0.45, 1.0];

fn distance(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    (0..4).map(|i| WEIGHT[i] * (a[i] - b[i]) * (a[i] - b[i])).sum()
}

/// Reduces a surface to at most `max` colors. The result has the exact colors if the surface
/// has no more than `max` of them.
pub fn quantize(s: &Surface, max: usize, alpha: Alpha, dither: Dither, strength: f32) -> Indexed {
    let max = max.clamp(2, 256);
    let mut px: Vec<[u8; 4]> = s.data.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
    if alpha == Alpha::OneBit {
        px.iter_mut().for_each(|c| c[3] = if c[3] >= 128 { 255 } else { 0 });
    }
    // Invisible colors must not use a place in the palette.
    px.iter_mut().filter(|c| c[3] == 0).for_each(|c| *c = [0; 4]);
    if let Some(out) = exact(&px, max) {
        return out;
    }
    let clear = px.par_iter().any(|c| c[3] == 0);
    let room = max - clear as usize;
    let mut palette = adaptive(&px, room.max(1));
    palette.sort_unstable();
    palette.dedup();
    if clear {
        palette.insert(0, [0; 4]);
    }
    let index = map(&px, s.w as usize, &palette, dither, strength.clamp(0.0, 1.0));
    Indexed { palette, index }
}

fn exact(px: &[[u8; 4]], max: usize) -> Option<Indexed> {
    let mut seen: HashMap<[u8; 4], usize> = HashMap::new();
    for c in px {
        if !seen.contains_key(c) {
            if seen.len() == max {
                return None;
            }
            seen.insert(*c, 0);
        }
    }
    let mut palette: Vec<[u8; 4]> = seen.keys().copied().collect();
    // Transparent entries first, so that the transparency table of a PNG file is short.
    palette.sort_unstable_by_key(|c| (c[3], *c));
    seen.extend(palette.iter().enumerate().map(|(i, c)| (*c, i)));
    Some(Indexed { index: px.iter().map(|c| seen[c] as u8).collect(), palette })
}

fn adaptive(px: &[[u8; 4]], max: usize) -> Vec<[u8; 4]> {
    // 5 bits for each color channel and 3 bits for the opacity.
    let mut bins = vec![Bin::default(); 1 << 18];
    for c in px.iter().filter(|c| c[3] > 0) {
        let i = (c[0] as usize >> 3) << 13 | (c[1] as usize >> 3) << 8 | (c[2] as usize >> 3) << 3 | c[3] as usize >> 5;
        bins[i].count += 1.0;
        (0..4).for_each(|k| bins[i].sum[k] += c[k] as f64);
    }
    bins.retain(|b| b.count > 0.0);
    let spread = |list: &[Bin]| -> (usize, f64) {
        let n: f64 = list.iter().map(|b| b.count).sum();
        let mean: [f64; 4] = std::array::from_fn(|k| list.iter().map(|b| b.sum[k]).sum::<f64>() / n.max(1.0));
        let var: [f64; 4] = std::array::from_fn(|k| WEIGHT[k] * list.iter().map(|b| b.count * (b.sum[k] / b.count - mean[k]).powi(2)).sum::<f64>());
        let axis = (0..4).max_by(|a, b| var[*a].total_cmp(&var[*b])).unwrap_or(0);
        (axis, var[axis])
    };
    let mut boxes: Vec<(Vec<Bin>, usize, f64)> = Vec::new();
    let (axis, var) = spread(&bins);
    boxes.push((bins.clone(), axis, var));
    while boxes.len() < max {
        let Some(at) = (0..boxes.len()).filter(|i| boxes[*i].0.len() > 1).max_by(|a, b| boxes[*a].2.total_cmp(&boxes[*b].2)) else { break };
        let (mut list, axis, _) = boxes.swap_remove(at);
        list.sort_by(|a, b| (a.sum[axis] / a.count).total_cmp(&(b.sum[axis] / b.count)));
        // Split at the mean, which follows the shape of the colors better than the median.
        let n: f64 = list.iter().map(|b| b.count).sum();
        let mean = list.iter().map(|b| b.sum[axis]).sum::<f64>() / n;
        let cut = list.partition_point(|b| b.sum[axis] / b.count < mean).clamp(1, list.len() - 1);
        let high = list.split_off(cut);
        for part in [list, high] {
            let (axis, var) = spread(&part);
            boxes.push((part, axis, var));
        }
    }
    let mut centers: Vec<[f64; 4]> = boxes
        .iter()
        .map(|(list, ..)| {
            let mut sum = Bin::default();
            list.iter().for_each(|b| {
                sum.count += b.count;
                (0..4).for_each(|k| sum.sum[k] += b.sum[k]);
            });
            sum.mean()
        })
        .collect();
    for _ in 0..4 {
        let near: Vec<usize> = bins.par_iter().map(|b| nearest_center(&centers, &b.mean())).collect();
        let mut sums = vec![Bin::default(); centers.len()];
        for (b, i) in bins.iter().zip(near) {
            sums[i].count += b.count;
            (0..4).for_each(|k| sums[i].sum[k] += b.sum[k]);
        }
        for (c, s) in centers.iter_mut().zip(&sums) {
            if s.count > 0.0 {
                *c = s.mean();
            }
        }
    }
    centers.iter().map(|c| c.map(|v| v.round().clamp(0.0, 255.0) as u8)).collect()
}

fn nearest_center(centers: &[[f64; 4]], c: &[f64; 4]) -> usize {
    let mut best = (0, f64::MAX);
    for (i, p) in centers.iter().enumerate() {
        let d = distance(p, c);
        if d < best.1 {
            best = (i, d);
        }
    }
    best.0
}

/// Finds the nearest palette entry. The entries are in the order of their green value, so
/// that the search can stop early.
struct Finder {
    entries: Vec<([f32; 4], u8)>,
    start: [u16; 256],
}

impl Finder {
    fn new(palette: &[[u8; 4]]) -> Self {
        let mut entries: Vec<([f32; 4], u8)> = palette.iter().enumerate().map(|(i, c)| (c.map(f32::from), i as u8)).collect();
        entries.sort_by(|a, b| a.0[1].total_cmp(&b.0[1]));
        let start = std::array::from_fn(|g| entries.partition_point(|e| e.0[1] < g as f32) as u16);
        Self { entries, start }
    }

    fn find(&self, c: [f32; 4]) -> usize {
        let mut best = (0, f32::MAX);
        let from = self.start[c[1].clamp(0.0, 255.0) as usize] as usize;
        let test = |i: usize, best: &mut (usize, f32)| -> bool {
            let (p, id) = &self.entries[i];
            let g = c[1] - p[1];
            if g * g >= best.1 {
                return false;
            }
            let d = 0.65 * (c[0] - p[0]).powi(2) + g * g + 0.45 * (c[2] - p[2]).powi(2) + (c[3] - p[3]).powi(2);
            if d < best.1 {
                *best = (*id as usize, d);
            }
            true
        };
        for i in from..self.entries.len() {
            if !test(i, &mut best) {
                break;
            }
        }
        for i in (0..from).rev() {
            if !test(i, &mut best) {
                break;
            }
        }
        best.0
    }
}

fn map(px: &[[u8; 4]], w: usize, palette: &[[u8; 4]], dither: Dither, strength: f32) -> Vec<u8> {
    let find = Finder::new(palette);
    let clear = palette.iter().position(|c| c[3] == 0);
    if dither != Dither::Diffusion || strength == 0.0 {
        // The size of a step between two palette colors, for the amplitude of the pattern.
        let step = if dither == Dither::Pattern { strength * 255.0 / (palette.len() as f32).cbrt() * 0.6 } else { 0.0 };
        return px
            .par_iter()
            .enumerate()
            .map(|(i, c)| match clear {
                Some(t) if c[3] == 0 => t as u8,
                _ => {
                    let t = step * (bayer(i % w, i / w) - 0.5);
                    find.find([c[0] as f32 + t, c[1] as f32 + t, c[2] as f32 + t, c[3] as f32]) as u8
                }
            })
            .collect();
    }
    let mut out = vec![0u8; px.len()];
    let (mut now, mut next) = (vec![[0.0f32; 3]; w + 2], vec![[0.0f32; 3]; w + 2]);
    for (y, line) in px.chunks_exact(w).enumerate() {
        // Odd rows run from right to left. This prevents visible diagonal lines.
        let reverse = y % 2 == 1;
        for k in 0..w {
            let x = if reverse { w - 1 - k } else { k };
            let c = line[x];
            if let (0, Some(t)) = (c[3], clear) {
                out[y * w + x] = t as u8;
                continue;
            }
            let want: [f32; 3] = std::array::from_fn(|i| (c[i] as f32 + now[x + 1][i]).clamp(0.0, 255.0));
            let i = find.find([want[0], want[1], want[2], c[3] as f32]);
            out[y * w + x] = i as u8;
            for ch in 0..3 {
                let e = (want[ch] - palette[i][ch] as f32) * strength / 16.0;
                let (ahead, behind) = if reverse { (x, x + 2) } else { (x + 2, x) };
                now[ahead][ch] += e * 7.0;
                next[behind][ch] += e * 3.0;
                next[x + 1][ch] += e * 5.0;
                next[ahead][ch] += e;
            }
        }
        std::mem::swap(&mut now, &mut next);
        next.iter_mut().for_each(|e| *e = [0.0; 3]);
    }
    out
}

fn bayer(x: usize, y: usize) -> f32 {
    let (x, y) = (x as u32 & 7, y as u32 & 7);
    let d = x ^ y;
    let v = (d & 1) << 5 | (y & 1) << 4 | (d >> 1 & 1) << 3 | (y >> 1 & 1) << 2 | (d >> 2 & 1) << 1 | (y >> 2 & 1);
    (v as f32 + 0.5) / 64.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn ramp(w: u32, h: u32) -> Surface {
        let mut s = Surface::new(w, h, Rgba8::transparent());
        for y in 0..h {
            for x in 0..w {
                s.set_pixel(x, y, Rgba8::new((x * 255 / w) as u8, (y * 255 / h) as u8, 128, if x < 4 { 0 } else { 255 }));
            }
        }
        s
    }

    #[test]
    fn few_colors_stay_exact_and_many_colors_use_the_complete_palette() {
        let mut s = Surface::new(8, 8, Rgba8::new(1, 2, 3, 255));
        s.set_pixel(3, 3, Rgba8::new(200, 0, 0, 77));
        let q = quantize(&s, 2, Alpha::Full, Dither::Diffusion, 1.0);
        assert_eq!((q.palette[q.index[27] as usize], q.palette[q.index[0] as usize]), ([200, 0, 0, 77], [1, 2, 3, 255]));
        let s = ramp(128, 96);
        for (dither, limit) in [(Dither::None, 9.0), (Dither::Diffusion, 9.0), (Dither::Pattern, 14.0)] {
            let q = quantize(&s, 256, Alpha::OneBit, dither, 1.0);
            assert!(q.palette.len() > 200 && q.palette.len() <= 256 && q.palette[0] == [0; 4]);
            let mut error = 0.0;
            for (c, i) in s.data.chunks_exact(4).zip(&q.index) {
                let p = q.palette[*i as usize];
                assert_eq!(p[3], c[3]);
                if c[3] > 0 {
                    error += (0..3).map(|k| (c[k] as f64 - p[k] as f64).abs()).sum::<f64>() / 3.0;
                }
            }
            assert!(error / (s.data.len() as f64 / 4.0) < limit, "{dither:?} {error}");
        }
    }

    #[test]
    fn diffusion_keeps_the_mean_of_a_flat_color() {
        let mut s = Surface::new(64, 64, Rgba8::new(100, 100, 100, 255));
        // Colors that force a palette without the flat color.
        s.set_pixel(0, 0, Rgba8::black());
        s.set_pixel(1, 0, Rgba8::white());
        let q = map(
            &s.data.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect::<Vec<_>>(),
            64,
            &[[0, 0, 0, 255], [255, 255, 255, 255]],
            Dither::Diffusion,
            1.0,
        );
        let mean = q.iter().map(|i| *i as f64 * 255.0).sum::<f64>() / q.len() as f64;
        assert!((mean - 100.0).abs() < 3.0, "{mean}");
    }
}
