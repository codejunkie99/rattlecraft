//! Color tables for indexed documents: the choice of colors, the nearest color, and dither.

use std::collections::HashMap;
use std::sync::OnceLock;

use rayon::prelude::*;

/// 32 cells on each axis of the RGB cube.
const CELLS: usize = 32;

/// Finds the nearest color of a table. The result is exact: each cell of the RGB cube keeps
/// the colors that can be nearest for a point in the cell. A cell is built at its first use.
pub struct Matcher {
    colors: Vec<[u8; 3]>,
    cells: Vec<OnceLock<Box<[u8]>>>,
}

fn distance(a: [u8; 3], b: [u8; 3]) -> i32 {
    (0..3).map(|i| (a[i] as i32 - b[i] as i32).pow(2)).sum()
}

impl Matcher {
    /// Uses at most the first 256 colors.
    pub fn new(colors: &[[u8; 3]]) -> Self {
        let mut cells = Vec::with_capacity(CELLS * CELLS * CELLS);
        cells.resize_with(CELLS * CELLS * CELLS, OnceLock::new);
        Self { colors: colors[..colors.len().min(256)].to_vec(), cells }
    }

    pub fn colors(&self) -> &[[u8; 3]] {
        &self.colors
    }

    /// The color at a position. A position outside the table gives black.
    pub fn color(&self, i: u8) -> [u8; 3] {
        self.colors.get(i as usize).copied().unwrap_or([0; 3])
    }

    fn cell(&self, rgb: [u8; 3]) -> &[u8] {
        let c = rgb.map(|v| v as usize / (256 / CELLS));
        self.cells[(c[0] * CELLS + c[1]) * CELLS + c[2]].get_or_init(|| {
            let low = c.map(|v| (v * (256 / CELLS)) as i32);
            // The smallest and the largest distance from a color to a point in the cell.
            let range = |p: [u8; 3]| {
                let (mut near, mut far) = (0, 0);
                for i in 0..3 {
                    let v = p[i] as i32;
                    let high = low[i] + (256 / CELLS) as i32 - 1;
                    let d = (low[i] - v).max(v - high).max(0);
                    near += d * d;
                    far += (v - low[i]).abs().max((v - high).abs()).pow(2);
                }
                (near, far)
            };
            let limit = self.colors.iter().map(|p| range(*p).1).min().unwrap_or(0);
            (0..self.colors.len()).filter(|&i| range(self.colors[i]).0 <= limit).map(|i| i as u8).collect()
        })
    }

    /// The position of the nearest color. Equal distances give the first color.
    #[inline]
    pub fn nearest(&self, rgb: [u8; 3]) -> u8 {
        let mut best = (i32::MAX, 0);
        for &i in self.cell(rgb) {
            let d = distance(self.colors[i as usize], rgb);
            if d < best.0 {
                best = (d, i);
            }
        }
        best.1
    }

    /// The position of an equal color.
    pub fn exact(&self, rgb: [u8; 3]) -> Option<u8> {
        let i = self.nearest(rgb);
        (self.colors.get(i as usize) == Some(&rgb)).then_some(i)
    }
}

/// The colors of an image with their number of pixels.
pub struct ColorCount(HashMap<[u8; 3], u64>);

impl ColorCount {
    /// Counts the pixels with an alpha of 128 or more in RGBA data.
    pub fn new<'a>(images: impl Iterator<Item = &'a [u8]>) -> Self {
        let mut total: HashMap<[u8; 3], u64> = HashMap::new();
        for data in images {
            let parts: Vec<HashMap<[u8; 3], u64>> = data
                .par_chunks(1 << 20)
                .map(|part| {
                    let mut m = HashMap::new();
                    let mut run = ([0u8; 3], 0u64);
                    // Equal neighbors are common, so a run needs only one access to the map.
                    for p in part.chunks_exact(4).filter(|p| p[3] >= 128) {
                        let c = [p[0], p[1], p[2]];
                        if c == run.0 {
                            run.1 += 1;
                        } else {
                            if run.1 > 0 {
                                *m.entry(run.0).or_insert(0) += run.1;
                            }
                            run = (c, 1);
                        }
                    }
                    if run.1 > 0 {
                        *m.entry(run.0).or_insert(0) += run.1;
                    }
                    m
                })
                .collect();
            for part in parts {
                if total.is_empty() {
                    total = part;
                } else {
                    part.into_iter().for_each(|(c, n)| *total.entry(c).or_insert(0) += n);
                }
            }
        }
        Self(total)
    }

    pub fn distinct(&self) -> usize {
        self.0.len()
    }

    /// All colors in a fixed order: dark to light, then by red, green and blue.
    pub fn exact(&self) -> Vec<[u8; 3]> {
        let mut v: Vec<[u8; 3]> = self.0.keys().copied().collect();
        v.sort_unstable_by_key(|c| (luma(*c), *c));
        v
    }

    /// Groups the colors with 6 bits for each channel. The mean color of a group is exact, so
    /// the groups lose almost no quality and keep the time short for a photograph.
    fn groups(&self) -> Vec<Group> {
        let mut bins: HashMap<u32, [f64; 5]> = HashMap::new();
        for (c, n) in &self.0 {
            let key = (c[0] as u32 >> 2) << 12 | (c[1] as u32 >> 2) << 6 | c[2] as u32 >> 2;
            let b = bins.entry(key).or_insert([0.0; 5]);
            let w = *n as f64;
            b[0] += w;
            for i in 0..3 {
                b[i + 1] += w * c[i] as f64;
            }
            b[4] += w * c.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
        }
        let mut keys: Vec<u32> = bins.keys().copied().collect();
        // The iteration order of the map is random. A fixed order gives a fixed palette.
        keys.sort_unstable();
        keys.iter()
            .map(|k| {
                let b = bins[k];
                Group { weight: b[0], mean: [b[1] / b[0], b[2] / b[0], b[3] / b[0]] }
            })
            .collect()
    }
}

#[derive(Clone, Copy)]
struct Group {
    weight: f64,
    mean: [f64; 3],
}

fn luma(c: [u8; 3]) -> u32 {
    c[0] as u32 * 299 + c[1] as u32 * 587 + c[2] as u32 * 114
}

struct Bucket {
    groups: Vec<Group>,
    weight: f64,
    mean: [f64; 3],
    /// Sum of the squared distances to the mean for each axis.
    spread: [f64; 3],
}

impl Bucket {
    fn new(groups: Vec<Group>) -> Self {
        let weight: f64 = groups.iter().map(|g| g.weight).sum();
        let mean = std::array::from_fn(|i| groups.iter().map(|g| g.weight * g.mean[i]).sum::<f64>() / weight.max(1e-12));
        let spread = std::array::from_fn(|i| groups.iter().map(|g| g.weight * (g.mean[i] - mean[i]).powi(2)).sum());
        Self { groups, weight, mean, spread }
    }

    fn axis(&self) -> usize {
        // Green has the largest effect on the brightness, so it wins when two axes are equal.
        [1, 0, 2].into_iter().fold(1, |best, i| if self.spread[i] > self.spread[best] { i } else { best })
    }

    fn color(&self) -> [u8; 3] {
        self.mean.map(|v| v.round().clamp(0.0, 255.0) as u8)
    }
}

/// How the adaptive palette finds its colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Divides the colors at the median of the longest axis until enough boxes exist.
    MedianCut,
    /// Starts with boxes of small variance, then moves each color to the mean of its pixels.
    KMeans,
}

/// Chooses at most `count` colors for an image. `fixed` colors are always in the result.
pub fn adaptive(colors: &ColorCount, count: usize, method: Method, fixed: &[[u8; 3]]) -> Vec<[u8; 3]> {
    let count = count.clamp(1, 256);
    let mut keep: Vec<[u8; 3]> = Vec::new();
    for c in fixed.iter().take(count) {
        if !keep.contains(c) {
            keep.push(*c);
        }
    }
    let free = count - keep.len();
    let missing = colors.0.keys().filter(|c| !keep.contains(c)).count();
    let mut out: Vec<[u8; 3]>;
    if missing <= free {
        out = colors.exact();
        out.retain(|c| !keep.contains(c));
    } else if free == 0 {
        out = Vec::new();
    } else {
        let groups = colors.groups();
        let mut boxes = vec![Bucket::new(groups.clone())];
        while boxes.len() < free {
            let score = |b: &Bucket| match method {
                Method::MedianCut => b.weight * b.spread[b.axis()].sqrt(),
                Method::KMeans => b.spread.iter().sum(),
            };
            let Some(pick) = (0..boxes.len())
                .filter(|&i| boxes[i].groups.len() > 1)
                .max_by(|&a, &b| score(&boxes[a]).total_cmp(&score(&boxes[b])).then(b.cmp(&a)))
            else {
                break;
            };
            let b = boxes.swap_remove(pick);
            let (left, right) = split(b, method);
            boxes.push(Bucket::new(left));
            boxes.push(Bucket::new(right));
        }
        out = boxes.iter().map(Bucket::color).collect();
        if method == Method::KMeans {
            refine(&groups, &mut out, &keep);
        }
    }
    out.extend(keep);
    out.sort_unstable_by_key(|c| (luma(*c), *c));
    out.dedup();
    out
}

/// Divides a box along its longest axis. Both parts have at least one group.
fn split(mut b: Bucket, method: Method) -> (Vec<Group>, Vec<Group>) {
    let axis = b.axis();
    b.groups.sort_by(|p, q| p.mean[axis].total_cmp(&q.mean[axis]));
    let n = b.groups.len();
    let at = match method {
        Method::MedianCut => {
            let mut sum = 0.0;
            b.groups.iter().position(|g| {
                sum += g.weight;
                sum >= b.weight * 0.5
            })
        }
        Method::KMeans => {
            // The position that gives the smallest variance in the two parts is the position
            // with the largest variance between the parts.
            let total: f64 = b.groups.iter().map(|g| g.weight * g.mean[axis]).sum();
            let (mut w, mut s) = (0.0, 0.0);
            let mut best = (f64::NEG_INFINITY, 0);
            for (i, g) in b.groups.iter().enumerate().take(n - 1) {
                w += g.weight;
                s += g.weight * g.mean[axis];
                let gain = s * s / w + (total - s).powi(2) / (b.weight - w).max(1e-12);
                if gain > best.0 {
                    best = (gain, i);
                }
            }
            Some(best.1)
        }
    };
    let right = b.groups.split_off((at.unwrap_or(0) + 1).clamp(1, n - 1));
    (b.groups, right)
}

/// Lloyd's algorithm on the color groups. The fixed colors attract pixels but do not move.
fn refine(groups: &[Group], colors: &mut [[u8; 3]], fixed: &[[u8; 3]]) {
    let mut centers: Vec<[f64; 3]> = colors.iter().chain(fixed).map(|c| c.map(|v| v as f64)).collect();
    let free = colors.len();
    let mut last = f64::INFINITY;
    for _ in 0..24 {
        // A sort by one axis limits the search to the centers that are near on this axis.
        let mut order: Vec<usize> = (0..centers.len()).collect();
        order.sort_by(|&a, &b| centers[a][1].total_cmp(&centers[b][1]));
        let sorted: Vec<[f64; 3]> = order.iter().map(|&i| centers[i]).collect();
        let parts: Vec<(Vec<[f64; 4]>, f64)> = groups
            .par_chunks(4096)
            .map(|part| {
                let mut sums = vec![[0.0f64; 4]; centers.len()];
                let mut error = 0.0;
                for g in part {
                    let (i, d) = nearest_center(&sorted, g.mean);
                    let s = &mut sums[order[i]];
                    s[0] += g.weight;
                    (0..3).for_each(|c| s[c + 1] += g.weight * g.mean[c]);
                    error += d * g.weight;
                }
                (sums, error)
            })
            .collect();
        let error: f64 = parts.iter().map(|p| p.1).sum();
        for (i, center) in centers.iter_mut().enumerate().take(free) {
            let mut s = [0.0; 4];
            for (sums, _) in &parts {
                (0..4).for_each(|c| s[c] += sums[i][c]);
            }
            if s[0] > 0.0 {
                *center = [s[1] / s[0], s[2] / s[0], s[3] / s[0]];
            }
        }
        if error >= last * 0.9995 {
            break;
        }
        last = error;
    }
    for (c, center) in colors.iter_mut().zip(&centers) {
        *c = center.map(|v| v.round().clamp(0.0, 255.0) as u8);
    }
}

fn nearest_center(sorted: &[[f64; 3]], p: [f64; 3]) -> (usize, f64) {
    let start = sorted.partition_point(|c| c[1] < p[1]);
    let mut best = (0, f64::INFINITY);
    let mut test = |i: usize| {
        let c = sorted[i];
        let axis = (c[1] - p[1]).powi(2);
        if axis >= best.1 {
            return false;
        }
        let d = axis + (c[0] - p[0]).powi(2) + (c[2] - p[2]).powi(2);
        if d < best.1 {
            best = (i, d);
        }
        true
    };
    for i in (0..start).rev() {
        if !test(i) {
            break;
        }
    }
    for i in start..sorted.len() {
        if !test(i) {
            break;
        }
    }
    best
}

/// The 216 colors with the channel values 0, 51, 102, 153, 204 and 255.
pub fn web() -> Vec<[u8; 3]> {
    cube(6)
}

/// The largest color cube that has at most `count` colors: 8, 27, 64, 125 or 216.
pub fn uniform(count: usize) -> Vec<[u8; 3]> {
    cube((2..=6).rev().find(|n| n * n * n <= count).unwrap_or(2))
}

fn cube(n: usize) -> Vec<[u8; 3]> {
    let v = |i: usize| ((i * 255 + (n - 1) / 2) / (n - 1)) as u8;
    (0..n * n * n).map(|i| [v(i / (n * n)), v(i / n % n), v(i % n)]).collect()
}

/// Reads an `.act` color table: 256 colors, and optionally the number of used colors.
pub fn read_act(bytes: &[u8]) -> Result<Vec<[u8; 3]>, String> {
    if bytes.len() != 768 && bytes.len() != 772 {
        return Err(format!("A color table file has 768 or 772 bytes, but this file has {}", bytes.len()));
    }
    let count = match bytes.get(768..770) {
        Some(n) => match u16::from_be_bytes([n[0], n[1]]) as usize {
            0 => 256,
            n => n.min(256),
        },
        None => 256,
    };
    Ok(bytes[..768].chunks_exact(3).take(count).map(|c| [c[0], c[1], c[2]]).collect())
}

/// Writes an `.act` color table with the number of colors and no transparent color.
pub fn write_act(colors: &[[u8; 3]]) -> Vec<u8> {
    let mut out: Vec<u8> = colors.iter().take(256).flatten().copied().collect();
    out.resize(768, 0);
    out.extend_from_slice(&(colors.len().min(256) as u16).to_be_bytes());
    out.extend_from_slice(&0xffffu16.to_be_bytes());
    out
}

/// How colors that are not in the table become a mixture of table colors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dither {
    None,
    /// Gives the error of a pixel to its neighbors (Floyd and Steinberg).
    Diffusion,
    /// A regular 8x8 pattern.
    Pattern,
    /// An irregular pattern.
    Noise,
}

/// The 8x8 ordered dither matrix with the values 0..63.
pub fn bayer8(x: usize, y: usize) -> usize {
    let (x, y) = (x & 7, y & 7);
    let q = x ^ y;
    (0..3).fold(0, |v, i| v | (q >> i & 1) << (5 - 2 * i) | (y >> i & 1) << (4 - 2 * i))
}

/// A fixed pseudo-random number for a pixel position.
pub fn hash2(x: u32, y: u32, seed: u32) -> u32 {
    let mut h = x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca77) ^ seed.wrapping_mul(0xc2b2_ae3d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^ h >> 15
}

/// Gives each RGBA pixel a position in the color table. `amount` (0..1) is the part of the
/// error that the dither uses. `keep_exact` does not dither a color that is in the table.
/// Pixels with an alpha below 128 get position 0 and do not take part in the dither.
pub fn index_image(rgba: &[u8], w: usize, table: &Matcher, dither: Dither, amount: f32, keep_exact: bool) -> Vec<u8> {
    let mut out = vec![0u8; rgba.len() / 4];
    let w = w.max(1);
    if table.colors.is_empty() {
        return out;
    }
    if dither == Dither::Diffusion && amount > 0.0 {
        diffuse(rgba, w, table, amount, keep_exact, &mut out);
        return out;
    }
    out.par_chunks_mut(w).zip(rgba.par_chunks(w * 4)).enumerate().for_each(|(y, (row, src))| {
        let mut last = ([0u8; 3], table.nearest([0; 3]));
        for (x, (o, p)) in row.iter_mut().zip(src.chunks_exact(4)).enumerate() {
            if p[3] < 128 {
                continue;
            }
            let c = [p[0], p[1], p[2]];
            if c != last.0 {
                last = (c, table.nearest(c));
            }
            if matches!(dither, Dither::None | Dither::Diffusion) || amount <= 0.0 || (keep_exact && table.color(last.1) == c) {
                *o = last.1;
                continue;
            }
            let rank = match dither {
                Dither::Noise => hash2(x as u32, y as u32, 7) as usize >> 28,
                _ => bayer8(x, y) >> 2,
            };
            *o = mixture(c, table, amount, last.1)[rank];
        }
    });
    out
}

/// 16 table colors whose mean is near `c`, from dark to light. The dither pattern selects one
/// of them for each pixel, so an area shows the correct color for any table.
fn mixture(c: [u8; 3], table: &Matcher, amount: f32, first: u8) -> [u8; 16] {
    let mut list = [first; 16];
    let mut error = [0.0f32; 3];
    for slot in &mut list {
        let want: [u8; 3] = std::array::from_fn(|i| (c[i] as f32 + error[i] * amount + 0.5).clamp(0.0, 255.0) as u8);
        *slot = table.nearest(want);
        let got = table.color(*slot);
        for i in 0..3 {
            error[i] += c[i] as f32 - got[i] as f32;
        }
    }
    list.sort_unstable_by_key(|&i| (luma(table.color(i)), i));
    list
}

fn diffuse(rgba: &[u8], w: usize, table: &Matcher, amount: f32, keep_exact: bool, out: &mut [u8]) {
    // One extra column on each side removes the tests for the image border.
    let mut now = vec![[0.0f32; 3]; w + 2];
    let mut next = vec![[0.0f32; 3]; w + 2];
    for (y, (row, src)) in out.chunks_mut(w).zip(rgba.chunks(w * 4)).enumerate() {
        next.fill([0.0; 3]);
        // The direction changes for each row. This prevents diagonal lines in flat areas.
        let back = y % 2 == 1;
        let count = row.len();
        for step in 0..count {
            let x = if back { count - 1 - step } else { step };
            let p = &src[x * 4..x * 4 + 4];
            if p[3] < 128 {
                continue;
            }
            let c = [p[0], p[1], p[2]];
            if keep_exact && let Some(i) = table.exact(c) {
                row[x] = i;
                continue;
            }
            let want: [f32; 3] = std::array::from_fn(|i| (c[i] as f32 + now[x + 1][i]).clamp(0.0, 255.0));
            let i = table.nearest(want.map(|v| (v + 0.5) as u8));
            row[x] = i;
            let got = table.color(i);
            let (ahead, behind) = if back { (x, x + 2) } else { (x + 2, x) };
            for ch in 0..3 {
                let e = (want[ch] - got[ch] as f32) * amount;
                now[ahead][ch] += e * (7.0 / 16.0);
                next[behind][ch] += e * (3.0 / 16.0);
                next[x + 1][ch] += e * (5.0 / 16.0);
                next[ahead][ch] += e * (1.0 / 16.0);
            }
        }
        std::mem::swap(&mut now, &mut next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A smooth image with many colors.
    fn photo(w: usize, h: usize) -> Vec<u8> {
        (0..w * h)
            .flat_map(|i| {
                let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
                let v = [0.5 + 0.5 * (x * 7.0).sin() * y, x * (1.0 - y * 0.6), 0.3 + 0.7 * (x * 3.0 + y * 5.0).cos().abs()];
                [(v[0] * 255.0) as u8, (v[1] * 255.0) as u8, (v[2] * 255.0) as u8, 255]
            })
            .collect()
    }

    fn error(rgba: &[u8], index: &[u8], t: &Matcher) -> f64 {
        let sum: f64 = rgba.chunks_exact(4).zip(index).map(|(p, i)| distance([p[0], p[1], p[2]], t.color(*i)) as f64).sum();
        sum / (index.len() * 3) as f64
    }

    #[test]
    fn the_cell_search_finds_the_same_color_as_a_complete_search() {
        let colors: Vec<[u8; 3]> = (0..256u32).map(|i| hash2(i, 3, 1).to_le_bytes()).map(|b| [b[0], b[1], b[2]]).collect();
        let m = Matcher::new(&colors);
        for i in 0..60_000u32 {
            let b = hash2(i, 9, 2).to_le_bytes();
            let c = [b[0], b[1], b[2]];
            let best = (0..256).min_by_key(|&k| (distance(colors[k], c), k)).unwrap();
            assert_eq!(m.nearest(c) as usize, best, "{c:?}");
        }
        assert_eq!(m.exact(colors[17]), Some(17));
        assert_eq!(Matcher::new(&[]).nearest([1, 2, 3]), 0);
        assert_eq!(Matcher::new(&[]).color(9), [0; 3]);
    }

    #[test]
    fn an_image_with_few_colors_keeps_them_all() {
        let mut data = Vec::new();
        for i in 0..200u32 {
            data.extend_from_slice(&[(i % 50) as u8 * 5, 7, 200, 255]);
        }
        data.extend_from_slice(&[1, 2, 3, 0]);
        let count = ColorCount::new([data.as_slice()].into_iter());
        assert_eq!(count.distinct(), 50, "a transparent pixel is not a color of the image");
        for method in [Method::MedianCut, Method::KMeans] {
            assert_eq!(adaptive(&count, 64, method, &[]), count.exact());
        }
    }

    #[test]
    fn k_means_has_a_smaller_error_than_median_cut_and_both_are_better_than_a_cube() {
        let img = photo(160, 120);
        let count = ColorCount::new([img.as_slice()].into_iter());
        let run = |colors: Vec<[u8; 3]>| {
            let m = Matcher::new(&colors);
            error(&img, &index_image(&img, 160, &m, Dither::None, 1.0, true), &m)
        };
        let median = run(adaptive(&count, 64, Method::MedianCut, &[]));
        let means = run(adaptive(&count, 64, Method::KMeans, &[]));
        let fixed = run(uniform(64));
        assert!(means < median && median < fixed / 4.0, "{means} {median} {fixed}");
        assert_eq!(adaptive(&count, 64, Method::KMeans, &[]), adaptive(&count, 64, Method::KMeans, &[]));
    }

    #[test]
    fn fixed_colors_are_always_in_the_palette() {
        let img = photo(64, 64);
        let count = ColorCount::new([img.as_slice()].into_iter());
        for method in [Method::MedianCut, Method::KMeans] {
            for n in [2, 3, 16, 255] {
                let p = adaptive(&count, n, method, &[[0, 0, 0], [255, 255, 255], [0, 0, 0]]);
                assert!(p.len() <= n && p.contains(&[0, 0, 0]) && p.contains(&[255, 255, 255]), "{n}: {}", p.len());
            }
        }
        assert_eq!(adaptive(&count, 1, Method::MedianCut, &[]).len(), 1);
    }

    #[test]
    fn dither_keeps_the_mean_color_of_a_flat_area() {
        let table = Matcher::new(&[[0, 0, 0], [255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255], [255, 255, 0]]);
        let color = [150u8, 120, 90];
        let img: Vec<u8> = (0..64 * 64).flat_map(|_| [color[0], color[1], color[2], 255]).collect();
        for d in [Dither::Diffusion, Dither::Pattern, Dither::Noise] {
            let index = index_image(&img, 64, &table, d, 1.0, false);
            for ch in 0..3 {
                let mean = index.iter().map(|i| table.color(*i)[ch] as f64).sum::<f64>() / index.len() as f64;
                assert!((mean - color[ch] as f64).abs() < 9.0, "{d:?} channel {ch}: {mean}");
            }
        }
        // Without dither all pixels have one color.
        let flat = index_image(&img, 64, &table, Dither::None, 1.0, false);
        assert!(flat.iter().all(|i| *i == flat[0]));
        assert_eq!(index_image(&img, 64, &table, Dither::Pattern, 0.0, false), flat);
    }

    #[test]
    fn exact_colors_stay_and_transparent_pixels_take_no_part() {
        let table = Matcher::new(&[[10, 10, 10], [200, 200, 200]]);
        let mut img: Vec<u8> = (0..32 * 32).flat_map(|i| if i % 32 < 16 { [10, 10, 10, 255] } else { [120, 120, 120, 255] }).collect();
        img[3] = 0;
        for d in [Dither::Diffusion, Dither::Pattern, Dither::Noise] {
            let index = index_image(&img, 32, &table, d, 1.0, true);
            assert!((0..32 * 32).filter(|i| i % 32 < 16).all(|i| index[i] == 0), "{d:?}");
            assert!(index.contains(&1), "{d:?}");
        }
    }

    #[test]
    fn the_dither_matrix_contains_each_value_one_time() {
        let mut seen = [false; 64];
        for y in 0..8 {
            for x in 0..8 {
                seen[bayer8(x, y)] = true;
            }
        }
        assert!(seen.iter().all(|s| *s));
        assert_eq!((bayer8(0, 0), bayer8(4, 4), bayer8(4, 0)), (0, 1, 2));
    }

    #[test]
    fn standard_tables_and_table_files() {
        assert_eq!(web().len(), 216);
        assert_eq!(web()[215], [255, 255, 255]);
        assert_eq!(web()[1], [0, 0, 51]);
        assert_eq!([2, 8, 26, 27, 64, 124, 125, 256].map(|n| uniform(n).len()), [8, 8, 8, 27, 64, 64, 125, 216]);
        let act = write_act(&web());
        assert_eq!((act.len(), read_act(&act).unwrap()), (772, web()));
        assert_eq!(read_act(&act[..768]).unwrap().len(), 256);
        for n in (0..800).filter(|n| *n != 768 && *n != 772) {
            assert!(read_act(&vec![0; n]).is_err());
        }
    }
}
