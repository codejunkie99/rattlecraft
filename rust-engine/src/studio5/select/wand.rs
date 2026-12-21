//! Selections by color similarity: Magic Wand, Grow and Similar.

use rayon::prelude::*;

use super::mask;
use crate::rt_core::raster::{Mask8, Surface};

/// Width of the square that gives the sample color, as text in JSON.
pub const SAMPLE_SIZES: &[&str] = &["1", "3", "5", "11", "31", "51", "101"];

/// The pixel as four values that are 0 for transparent pixels.
#[inline(always)]
fn key(p: &[u8]) -> [u8; 4] {
    let a = p[3];
    if a == 255 { [p[0], p[1], p[2], a] } else { [mask::mul(p[0], a), mask::mul(p[1], a), mask::mul(p[2], a), a] }
}

/// The largest difference of a channel.
#[inline(always)]
fn difference(a: [u8; 4], b: [u8; 4]) -> u8 {
    a[0].abs_diff(b[0]).max(a[1].abs_diff(b[1])).max(a[2].abs_diff(b[2])).max(a[3].abs_diff(b[3]))
}

/// The mean of the pixels in a square of `size` pixels around `(x, y)`.
pub fn sample(img: &Surface, x: u32, y: u32, size: u32) -> [u8; 4] {
    let r = size / 2;
    let (mut sum, mut n) = ([0u64; 4], 0u64);
    for sy in y.saturating_sub(r)..=(y + r).min(img.h - 1) {
        let row = &img.data[sy as usize * img.w as usize * 4..][..img.w as usize * 4];
        for p in row[x.saturating_sub(r) as usize * 4..((x + r).min(img.w - 1) as usize + 1) * 4].chunks_exact(4) {
            for (s, v) in sum.iter_mut().zip(key(p)) {
                *s += v as u64;
            }
            n += 1;
        }
    }
    sum.map(|s| ((s + n / 2) / n.max(1)) as u8)
}

/// State of a pixel during the search.
const OTHER: u8 = 0;
const SIMILAR: u8 = 1;
const SELECTED: u8 = 2;

/// Marks the similar pixels that connect to a seed. Pixels connect at their four sides.
fn flood(class: &mut [u8], w: usize, h: usize, seeds: Vec<(u32, u32)>) {
    let mut stack = seeds;
    while let Some((x, y)) = stack.pop() {
        let (x, y) = (x as usize, y as usize);
        let row = y * w;
        if class[row + x] != SIMILAR {
            continue;
        }
        let left = class[row..row + x].iter().rposition(|&c| c != SIMILAR).map_or(0, |p| p + 1);
        let right = class[row + x..row + w].iter().position(|&c| c != SIMILAR).map_or(w, |p| x + p);
        class[row + left..row + right].fill(SELECTED);
        for ny in [y.wrapping_sub(1), y + 1] {
            if ny >= h {
                continue;
            }
            // One seed for each run of similar pixels that touches this run.
            let mut open = false;
            for (i, &c) in class[ny * w + left..ny * w + right].iter().enumerate() {
                if c == SIMILAR && !open {
                    stack.push(((left + i) as u32, ny as u32));
                }
                open = c == SIMILAR;
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Wand {
    pub tolerance: u8,
    pub contiguous: bool,
    pub anti_alias: bool,
    pub sample_size: u32,
}

/// Selects the pixels with a color that is similar to the color at `(x, y)`.
///
/// A pixel is similar if no channel differs by more than the tolerance. Transparent pixels
/// are similar only to transparent pixels.
pub fn magic_wand(img: &Surface, x: u32, y: u32, o: Wand) -> Mask8 {
    let (w, h) = (img.w as usize, img.h as usize);
    let (x, y) = (x.min(img.w - 1), y.min(img.h - 1));
    let color = sample(img, x, y, o.sample_size.max(1));
    let similar = |p: &[u8]| difference(key(p), color) <= o.tolerance;
    let mut class: Vec<u8> = img.data.par_chunks_exact(4).with_min_len(4096).map(|p| similar(p) as u8).collect();
    if o.contiguous {
        // With a mean color, the clicked pixel itself can be different. It is always selected.
        class[y as usize * w + x as usize] = SIMILAR;
        flood(&mut class, w, h, vec![(x, y)]);
    } else {
        class.par_iter_mut().with_min_len(4096).for_each(|c| *c *= SELECTED);
    }
    if o.anti_alias {
        anti_alias(img, &class, Some((color, o.tolerance)))
    } else {
        Mask8 { w: img.w, h: img.h, data: class.iter().map(|&c| if c == SELECTED { 255 } else { 0 }).collect() }
    }
}

/// The mask of a region with hard pixel edges. The edge pixels get partial values from the
/// colors of the image.
pub fn soft_edges(img: &Surface, on: &[bool]) -> Mask8 {
    let class: Vec<u8> = on.iter().map(|&v| if v { SELECTED } else { OTHER }).collect();
    anti_alias(img, &class, None)
}

/// Gives the pixels at the edge of a region the part of the pixel that belongs to the region.
///
/// An edge pixel of an image is a mix of the two colors at its sides. The function reads these
/// colors from the pixels near the edge and calculates the part of the inner color. At an edge
/// without a clear step in color, the color distance `(color, tolerance)` gives the position of
/// the edge inside the pixel.
fn anti_alias(img: &Surface, class: &[u8], level: Option<([u8; 4], u8)>) -> Mask8 {
    let (w, h) = (img.w as usize, img.h as usize);
    let at = |x: i32, y: i32| -> Option<usize> {
        (x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h).then(|| y as usize * w + x as usize)
    };
    let selected = |i: usize| class[i] == SELECTED;
    // True if a pixel of the other class is at one of the 8 sides and corners.
    let at_edge = |x: i32, y: i32, own: bool| {
        (-1..=1).any(|j| (-1..=1).any(|i| at(x + i, y + j).is_some_and(|n| selected(n) != own)))
    };
    let mut out = Mask8::new(img.w, img.h, 0);
    out.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let above = y.saturating_sub(1) * w;
        let below = (y + 1).min(h - 1) * w;
        for (x, v) in row.iter_mut().enumerate() {
            let own = selected(y * w + x);
            // A fast test for the usual case: three columns with equal classes.
            let (a, b) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let same = [above, y * w, below].iter().all(|r| class[r + a..=r + b].iter().all(|&c| (c == SELECTED) == own));
            if same {
                *v = if own { 255 } else { 0 };
                continue;
            }
            let (xi, yi) = (x as i32, y as i32);
            let mut inner = Mean::default();
            let mut outer = Mean::default();
            for j in -2..=2 {
                for i in -2..=2 {
                    let Some(n) = at(xi + i, yi + j) else { continue };
                    let side = selected(n);
                    if !at_edge(xi + i, yi + j, side) {
                        (if side { &mut inner } else { &mut outer }).add(key(&img.data[n * 4..n * 4 + 4]));
                    }
                }
            }
            let c = key(&img.data[(y * w + x) * 4..][..4]);
            let step = inner.get().zip(outer.get());
            let tolerance = level.map_or(0, |l| l.1) as f32;
            *v = match step {
                Some((s, o)) if s.iter().zip(&o).any(|(a, b)| (a - b).abs() > 2.0 * tolerance + 8.0) => {
                    let (mut dot, mut len) = (0.0, 0.0);
                    for k in 0..4 {
                        dot += (c[k] as f32 - o[k]) * (s[k] - o[k]);
                        len += (s[k] - o[k]) * (s[k] - o[k]);
                    }
                    ((dot / len).clamp(0.0, 1.0) * 255.0 + 0.5) as u8
                }
                _ => match level {
                    Some((color, tolerance)) => {
                        let d = |x: i32, y: i32| {
                            let n = at(x.clamp(0, w as i32 - 1), y.clamp(0, h as i32 - 1)).unwrap_or(0);
                            difference(key(&img.data[n * 4..n * 4 + 4]), color) as f32
                        };
                        let gx = (d(xi + 1, yi) - d(xi - 1, yi)) / 2.0;
                        let gy = (d(xi, yi + 1) - d(xi, yi - 1)) / 2.0;
                        let slope = gx.hypot(gy).max(1.0);
                        let t = 0.5 + (tolerance as f32 + 0.5 - d(xi, yi)) / slope;
                        (t.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
                    }
                    None => own as u8 * 255,
                },
            };
        }
    });
    out
}

#[derive(Default)]
struct Mean {
    sum: [u32; 4],
    n: u32,
}

impl Mean {
    fn add(&mut self, c: [u8; 4]) {
        for (s, v) in self.sum.iter_mut().zip(c) {
            *s += v as u32;
        }
        self.n += 1;
    }

    fn get(&self) -> Option<[f32; 4]> {
        (self.n > 0).then(|| self.sum.map(|s| s as f32 / self.n as f32))
    }
}

/// A set of RGB colors: one bit for each of the 2²⁴ colors.
struct ColorSet {
    /// 4 words for the red values, for each pair of green and blue: `[blue][green][red / 64]`.
    bits: Vec<u64>,
    transparent: bool,
}

const ROW: usize = 4;
const PLANE: usize = 256 * ROW;

impl ColorSet {
    fn new() -> Self {
        Self { bits: vec![0; 256 * PLANE], transparent: false }
    }

    fn insert(&mut self, p: &[u8]) {
        if p[3] < 128 {
            self.transparent = true;
        } else {
            self.bits[p[2] as usize * PLANE + p[1] as usize * ROW + p[0] as usize / 64] |= 1 << (p[0] % 64);
        }
    }

    #[inline(always)]
    fn contains(&self, p: &[u8]) -> bool {
        if p[3] < 128 {
            self.transparent
        } else {
            self.bits[p[2] as usize * PLANE + p[1] as usize * ROW + p[0] as usize / 64] >> (p[0] % 64) & 1 != 0
        }
    }

    /// Adds all colors that differ from a color of the set by at most `t` in each channel.
    fn grow(&mut self, t: u8) {
        self.bits.par_chunks_mut(PLANE).for_each(|plane| {
            for row in plane.chunks_exact_mut(ROW) {
                if row.iter().any(|&v| v != 0) {
                    grow_bits(row, t as usize);
                }
            }
            grow_blocks(plane, ROW, t as usize);
        });
        grow_blocks(&mut self.bits, PLANE, t as usize);
    }
}

/// Sets each bit that is at most `t` positions from a bit that is set.
fn grow_bits(row: &mut [u64], t: usize) {
    let mut up: [u64; ROW] = std::array::from_fn(|i| row[i]);
    let mut down = up;
    for step in doubling(t) {
        let (words, bits) = (step / 64, step % 64);
        let get = |v: &[u64; ROW], i: Option<usize>| i.and_then(|i| v.get(i)).copied().unwrap_or(0);
        let (u, d) = (up, down);
        for i in 0..ROW {
            let hi = get(&u, i.checked_sub(words));
            let lo = get(&u, i.checked_sub(words + 1));
            up[i] |= hi << bits | if bits > 0 { lo >> (64 - bits) } else { 0 };
            let lo = get(&d, Some(i + words));
            let hi = get(&d, Some(i + words + 1));
            down[i] |= lo >> bits | if bits > 0 { hi << (64 - bits) } else { 0 };
        }
    }
    for (r, (u, d)) in row.iter_mut().zip(up.iter().zip(&down)) {
        *r = u | d;
    }
}

/// Combines each block with the blocks that are at most `t` positions away.
fn grow_blocks(data: &mut [u64], size: usize, t: usize) {
    let mut down = data.to_vec();
    for step in doubling(t) {
        let shift = step * size;
        if shift >= data.len() {
            break;
        }
        // The order makes sure that each step reads values from before the step.
        for i in (shift..data.len()).rev() {
            data[i] |= data[i - shift];
        }
        for i in 0..down.len() - shift {
            down[i] |= down[i + shift];
        }
    }
    data.iter_mut().zip(&down).for_each(|(a, b)| *a |= b);
}

/// Steps that extend a range from 1 to `t + 1` positions. Each step is not larger than the range.
fn doubling(t: usize) -> impl Iterator<Item = usize> {
    let mut have = 1;
    std::iter::from_fn(move || {
        let step = have.min(t + 1 - have);
        have += step;
        (step > 0).then_some(step)
    })
}

/// The colors of the selected pixels, with all colors in the tolerance. Pixels that are at
/// least 50 % selected count. If no such pixel exists, all selected pixels count.
fn selected_colors(img: &Surface, sel: &Mask8, tolerance: u8) -> ColorSet {
    let limit = if sel.data.iter().any(|&v| v >= 128) { 128 } else { 1 };
    let mut set = ColorSet::new();
    for (p, &v) in img.data.chunks_exact(4).zip(&sel.data) {
        if v >= limit {
            set.insert(p);
        }
    }
    set.grow(tolerance);
    set
}

/// Adds the pixels that connect to the selection and have a color of the selection.
pub fn grow(img: &Surface, sel: &Mask8, tolerance: u8, smooth: bool) -> Mask8 {
    let (w, h) = (img.w as usize, img.h as usize);
    let set = selected_colors(img, sel, tolerance);
    let mut class: Vec<u8> =
        img.data.par_chunks_exact(4).with_min_len(4096).map(|p| if set.contains(p) { SIMILAR } else { OTHER }).collect();
    let mut seeds = Vec::new();
    for (i, &v) in sel.data.iter().enumerate() {
        if v < 128 {
            continue;
        }
        let (x, y) = (i % w, i / w);
        // Pixels inside of the selection are not seeds, because their neighbours are selected too.
        let edge = x == 0 || y == 0 || x + 1 == w || y + 1 == h
            || [i - 1, i + 1, i - w, i + w].iter().any(|&n| sel.data[n] < 128);
        if edge {
            class[i] = SIMILAR;
            seeds.push((x as u32, y as u32));
        } else {
            class[i] = SELECTED;
        }
    }
    flood(&mut class, w, h, seeds);
    finish(img, sel, class, smooth)
}

/// Adds all pixels of the image that have a color of the selection.
pub fn similar(img: &Surface, sel: &Mask8, tolerance: u8, smooth: bool) -> Mask8 {
    let set = selected_colors(img, sel, tolerance);
    let class = img
        .data
        .par_chunks_exact(4)
        .with_min_len(4096)
        .zip(sel.data.par_iter().with_min_len(4096))
        .map(|(p, &v)| if v >= 128 || set.contains(p) { SELECTED } else { OTHER })
        .collect();
    finish(img, sel, class, smooth)
}

fn finish(img: &Surface, sel: &Mask8, class: Vec<u8>, smooth: bool) -> Mask8 {
    let new = if smooth {
        anti_alias(img, &class, None)
    } else {
        Mask8 { w: img.w, h: img.h, data: class.iter().map(|&c| if c == SELECTED { 255 } else { 0 }).collect() }
    };
    // The old selection keeps its soft edges.
    mask::zip_map(&new, sel, u8::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::studio5::select::distance::test_noise;
    use crate::studio5::select::mask::stats;
    use crate::studio5::select::shapes::{Frame, ellipse};

    const HARD: Wand = Wand { tolerance: 0, contiguous: true, anti_alias: false, sample_size: 1 };

    fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Surface {
        let mut s = Surface::blank(w, h);
        for y in 0..h {
            for x in 0..w {
                let p = f(x, y);
                s.set_pixel(x, y, Rgba8::new(p[0], p[1], p[2], p[3]));
            }
        }
        s
    }

    #[test]
    fn the_tolerance_is_exact() {
        // Each column has one gray level.
        let ramp = image(256, 3, |x, _| [x as u8, x as u8, x as u8, 255]);
        for tolerance in [0u8, 1, 28, 32, 255] {
            let m = magic_wand(&ramp, 100, 1, Wand { tolerance, ..HARD });
            let (lo, hi) = (100u32.saturating_sub(tolerance as u32), (100 + tolerance as u32).min(255));
            assert_eq!(stats(&m).bounds, Some((lo, 0, hi - lo + 1, 3)), "tolerance {tolerance}");
        }
        // One channel decides.
        let mixed = image(3, 1, |x, _| [[10, 10, 10, 255], [10, 10, 40, 255], [20, 20, 20, 255]][x as usize]);
        assert_eq!(magic_wand(&mixed, 0, 0, Wand { tolerance: 10, contiguous: false, ..HARD }).data, [255, 0, 255]);
    }

    #[test]
    fn contiguous_selects_only_connected_pixels() {
        // Two white squares that touch at a corner, on black.
        let img = image(20, 20, |x, y| if (x < 10) == (y < 10) { [255; 4] } else { [0, 0, 0, 255] });
        assert_eq!(stats(&magic_wand(&img, 2, 2, HARD)).selected, 100);
        assert_eq!(stats(&magic_wand(&img, 2, 2, Wand { contiguous: false, ..HARD })).selected, 200);
    }

    #[test]
    fn the_flood_is_equal_to_a_simple_search() {
        for seed in 0..12u64 {
            let (w, h) = (37usize, 29usize);
            let base: Vec<u8> = test_noise(w * h, seed + 1).iter().map(|v| (v % 10 < 6) as u8).collect();
            let start = base.iter().position(|&c| c == SIMILAR).unwrap_or(0);
            let mut got = base.clone();
            flood(&mut got, w, h, vec![((start % w) as u32, (start / w) as u32)]);
            let mut want = base.clone();
            want[start] = SELECTED;
            loop {
                let mut changed = false;
                for i in 0..w * h {
                    if want[i] != SIMILAR {
                        continue;
                    }
                    let (x, y) = (i % w, i / w);
                    let near = (x > 0 && want[i - 1] == SELECTED)
                        || (x + 1 < w && want[i + 1] == SELECTED)
                        || (y > 0 && want[i - w] == SELECTED)
                        || (y + 1 < h && want[i + w] == SELECTED);
                    if near {
                        want[i] = SELECTED;
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            assert_eq!(got, want, "seed {seed}");
        }
    }

    #[test]
    fn transparent_pixels_are_similar_to_transparent_pixels() {
        let img = image(4, 1, |x, _| [[200, 0, 0, 0], [0, 90, 0, 0], [0, 0, 0, 255], [200, 0, 0, 255]][x as usize]);
        let all = Wand { tolerance: 30, contiguous: false, ..HARD };
        assert_eq!(magic_wand(&img, 0, 0, all).data, [255, 255, 0, 0]);
        assert_eq!(magic_wand(&img, 2, 0, all).data, [0, 0, 255, 0]);
    }

    #[test]
    fn a_sample_square_gives_the_mean_color() {
        let img = image(30, 30, |x, y| if (x + y) % 2 == 0 { [90, 90, 90, 255] } else { [110, 110, 110, 255] });
        assert_eq!(sample(&img, 15, 15, 1)[0], 90);
        assert_eq!(sample(&img, 15, 15, 5)[0], 100);
        assert_eq!(sample(&img, 0, 0, 101)[0], 100);
        // With the mean color, both gray levels are in the tolerance.
        let m = magic_wand(&img, 15, 15, Wand { tolerance: 10, sample_size: 5, ..HARD });
        assert_eq!(stats(&m).selected, 900);
    }

    #[test]
    fn anti_aliasing_restores_the_coverage_of_an_edge_pixel() {
        let (a, b) = ([220.0, 40.0, 30.0], [20.0, 90.0, 200.0]);
        let circle = ellipse(120, 120, Frame { x0: 20.4, y0: 20.0, x1: 99.0, y1: 98.6 });
        let img = image(120, 120, |x, y| {
            let t = circle.get(x, y) as f32 / 255.0;
            let c = |i: usize| (a[i] * t + b[i] * (1.0 - t)) as u8;
            [c(0), c(1), c(2), 255]
        });
        for contiguous in [true, false] {
            let m = magic_wand(&img, 60, 60, Wand { tolerance: 32, contiguous, anti_alias: true, sample_size: 1 });
            let worst = m.data.iter().zip(&circle.data).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(worst <= Some(12), "{worst:?}");
        }
        // The hard selection has a larger error in its area.
        let hard = magic_wand(&img, 60, 60, Wand { tolerance: 32, ..HARD });
        assert!((stats(&hard).area() - stats(&circle).area()).abs() > 50.0);
    }

    #[test]
    fn hard_image_edges_stay_hard_and_a_ramp_gives_a_soft_edge() {
        let hard = image(20, 9, |x, _| if x < 10 { [255; 4] } else { [0, 0, 0, 255] });
        let m = magic_wand(&hard, 3, 3, Wand { tolerance: 32, anti_alias: true, ..HARD });
        assert!(m.data.iter().all(|&v| v == 0 || v == 255));
        let ramp = image(64, 9, |x, _| [x as u8 * 4, x as u8 * 4, x as u8 * 4, 255]);
        let m = magic_wand(&ramp, 0, 3, Wand { tolerance: 41, anti_alias: true, ..HARD });
        // The level 41.5 is between column 10 (40) and column 11 (44).
        assert_eq!((m.get(9, 3), m.get(12, 3)), (255, 0));
        assert!(m.get(10, 3) > 200 && m.get(11, 3) < 30, "{} {}", m.get(10, 3), m.get(11, 3));
    }

    #[test]
    fn a_color_set_grows_by_the_exact_tolerance() {
        for (color, t) in [([100u8, 0, 255], 10u8), ([63, 64, 128], 33), ([5, 250, 7], 0), ([0, 0, 0], 255), ([200, 100, 50], 70)] {
            let mut set = ColorSet::new();
            set.insert(&[color[0], color[1], color[2], 255]);
            set.grow(t);
            for axis in 0..3 {
                for v in 0..=255u8 {
                    let mut p = [color[0], color[1], color[2], 255];
                    p[axis] = v;
                    assert_eq!(set.contains(&p), v.abs_diff(color[axis]) <= t, "{color:?} {t} {p:?}");
                }
            }
            let count: u64 = set.bits.iter().map(|b| b.count_ones() as u64).sum();
            let side = |c: u8| (c as u64 + t as u64).min(255) - (c as u64).saturating_sub(t as u64) + 1;
            assert_eq!(count, side(color[0]) * side(color[1]) * side(color[2]));
        }
    }

    #[test]
    fn grow_needs_a_connection_and_similar_does_not() {
        // Bands of 10 columns: 100, 110, 200, 105.
        let img = image(40, 10, |x, _| {
            let v = [100, 110, 200, 105][x as usize / 10];
            [v, v, v, 255]
        });
        let mut sel = Mask8::new(40, 10, 0);
        for y in 3..6 {
            for x in 2..6 {
                sel.set(x, y, 255);
            }
        }
        assert_eq!(stats(&grow(&img, &sel, 9, true)).bounds, Some((0, 0, 10, 10)));
        assert_eq!(stats(&grow(&img, &sel, 10, true)).bounds, Some((0, 0, 20, 10)));
        assert_eq!(stats(&similar(&img, &sel, 9, true)).selected, 200);
        assert_eq!(stats(&similar(&img, &sel, 10, false)).selected, 300);
        // The colors of all selected pixels count, not only their mean.
        sel.set(25, 5, 255);
        assert_eq!(stats(&similar(&img, &sel, 0, false)).selected, 200);
    }
}
