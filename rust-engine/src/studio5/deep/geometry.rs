//! Finds how an 8-bit command moved the pixels of a layer, and moves other data in the same way.
//!
//! Commands such as rotate, flip, crop and canvas size only know the 8-bit pixels. A
//! comparison of the image before and after the command shows the movement, so the deep
//! pixels and the native channels can follow without a loss of precision.

use rayon::prelude::*;

use super::pixels::rows_per_task;
use crate::rt_core::raster::Surface;

/// The relation between the pixels of a new image and an old image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Geometry {
    FlipH,
    FlipV,
    Half,
    /// A rotation by 90 degrees clockwise.
    Cw,
    /// A rotation by 90 degrees counterclockwise.
    Ccw,
    Transpose,
    Transverse,
    /// The new pixel (x, y) is the old pixel (x + dx, y + dy).
    Shift(i32, i32),
}

impl Geometry {
    /// The old position of a pixel in a new image of `w` by `h` pixels.
    #[inline]
    fn old(self, x: i64, y: i64, w: i64, h: i64) -> (i64, i64) {
        match self {
            Geometry::FlipH => (w - 1 - x, y),
            Geometry::FlipV => (x, h - 1 - y),
            Geometry::Half => (w - 1 - x, h - 1 - y),
            Geometry::Cw => (y, w - 1 - x),
            Geometry::Ccw => (h - 1 - y, x),
            Geometry::Transpose => (y, x),
            Geometry::Transverse => (h - 1 - y, w - 1 - x),
            Geometry::Shift(dx, dy) => (x + dx as i64, y + dy as i64),
        }
    }

    /// The part of the new image that has old pixels: x0, y0, x1, y1.
    fn overlap(self, old: &Surface, new: &Surface) -> (i64, i64, i64, i64) {
        let (w, h) = (new.w as i64, new.h as i64);
        match self {
            Geometry::Shift(dx, dy) => {
                let (dx, dy) = (dx as i64, dy as i64);
                ((-dx).max(0), (-dy).max(0), (old.w as i64 - dx).min(w), (old.h as i64 - dy).min(h))
            }
            _ => (0, 0, w, h),
        }
    }
}

/// Moves the values of an image with `n` values for each pixel. New area gets the default value.
pub fn remap<T: Copy + Default + Send + Sync>(src: &[T], n: usize, from: (u32, u32), to: (u32, u32), g: Geometry) -> Vec<T> {
    let (w0, h0) = (from.0 as i64, from.1 as i64);
    let (w, h) = (to.0 as i64, to.1 as i64);
    let mut out = vec![T::default(); to.0 as usize * to.1 as usize * n];
    let len = (to.0 as usize * n).max(1);
    out.par_chunks_mut(len).with_min_len(rows_per_task(to.0 as usize)).enumerate().for_each(|(y, row)| {
        for (x, o) in row.chunks_exact_mut(n).enumerate() {
            let (sx, sy) = g.old(x as i64, y as i64, w, h);
            if sx >= 0 && sy >= 0 && sx < w0 && sy < h0 {
                let i = (sy as usize * w0 as usize + sx as usize) * n;
                o.copy_from_slice(&src[i..i + n]);
            }
        }
    });
    out
}

#[inline]
fn pixel(s: &Surface, x: i64, y: i64) -> u32 {
    let i = (y as usize * s.w as usize + x as usize) * 4;
    let p = &s.data[i..i + 4];
    u32::from_le_bytes([p[0], p[1], p[2], p[3]])
}

/// Smallest part of equal pixels for a movement. Other pixels can differ, because a command
/// can also draw. The difference between the images then adds this change.
const EQUAL_PARTS: u64 = 1000;
const EQUAL_LIMIT: u64 = 995;

/// True when almost all pixels in the common area are equal.
fn matches(old: &Surface, new: &Surface, g: Geometry) -> bool {
    let (x0, y0, x1, y1) = g.overlap(old, new);
    if x1 <= x0 || y1 <= y0 {
        return false;
    }
    let (w, h) = (new.w as i64, new.h as i64);
    let equal = |x: i64, y: i64| {
        let (sx, sy) = g.old(x, y, w, h);
        pixel(new, x, y) == pixel(old, sx, sy)
    };
    // A coarse grid rejects a wrong candidate in a short time.
    let (nx, ny) = ((x1 - x0).min(24), (y1 - y0).min(24));
    let mut wrong = 0;
    for j in 0..ny {
        for i in 0..nx {
            if !equal(x0 + i * (x1 - x0) / nx, y0 + j * (y1 - y0) / ny) {
                wrong += 1;
                if wrong * 32 > nx * ny {
                    return false;
                }
            }
        }
    }
    let same: u64 = (y0..y1).into_par_iter().map(|y| (x0..x1).filter(|&x| equal(x, y)).count() as u64).sum();
    same * EQUAL_PARTS >= ((x1 - x0) * (y1 - y0)) as u64 * EQUAL_LIMIT
}

/// The movement from `old` to `new`, if the new image shows the old pixels at other positions.
pub fn detect(old: &Surface, new: &Surface) -> Option<Geometry> {
    let mut turns = Vec::new();
    if (old.w, old.h) == (new.w, new.h) {
        turns.extend([Geometry::FlipH, Geometry::FlipV, Geometry::Half]);
    }
    if (old.w, old.h) == (new.h, new.w) {
        turns.extend([Geometry::Cw, Geometry::Ccw, Geometry::Transpose, Geometry::Transverse]);
    }
    if let Some(g) = turns.into_iter().find(|g| matches(old, new, *g)) {
        return Some(g);
    }
    if (old.w, old.h) == (new.w, new.h) {
        return None;
    }
    // The usual positions of a canvas size command: each edge and the center.
    let (dw, dh) = (old.w as i32 - new.w as i32, old.h as i32 - new.h as i32);
    let steps = |d: i32| {
        let mut v = vec![0, d, d / 2, d.div_euclid(2), d - d / 2];
        v.dedup();
        v
    };
    let (sx, sy) = (steps(dw), steps(dh));
    // An image with one color fits at each position. The center test would accept the first
    // position, and this is correct: equal pixels have equal 8-bit values at each position.
    for &dy in &sy {
        for &dx in &sx {
            let g = Geometry::Shift(dx, dy);
            if matches(old, new, g) {
                return Some(g);
            }
        }
    }
    find_shift(old, new)
}

/// Largest size of the image part that the search looks for.
const PATCH: usize = 12;

/// Finds a part of the new image in the old image with a rolling hash.
fn find_shift(old: &Surface, new: &Surface) -> Option<Geometry> {
    // A thin image needs a thin part.
    let (pw, ph) = (PATCH.min(old.w.min(new.w) as usize), PATCH.min(old.h.min(new.h) as usize));
    if pw * ph < 2 * PATCH {
        return None;
    }
    let patches = distinct_patches(new, pw, ph);
    if patches.is_empty() {
        return None;
    }
    const BX: u64 = 0x9e37_79b9_7f4a_7c15;
    const BY: u64 = 0xd6e8_feb8_6659_fd93;
    let power = |b: u64, n: usize| (1..n).fold(1u64, |v, _| v.wrapping_mul(b));
    let (top_x, top_y) = (power(BX, pw), power(BY, ph));
    let mix = |v: u32| (v as u64 ^ 0x5bd1_e995).wrapping_mul(0xff51_afd7_ed55_8ccd);
    let targets: Vec<u64> = patches
        .iter()
        .map(|&(x, y)| {
            (0..ph).fold(0u64, |v, j| {
                let row = (0..pw).fold(0u64, |r, i| r.wrapping_mul(BX).wrapping_add(mix(pixel(new, (x + i) as i64, (y + j) as i64))));
                v.wrapping_mul(BY).wrapping_add(row)
            })
        })
        .collect();
    let (w, h) = (old.w as usize, old.h as usize);
    let columns = w - pw + 1;
    // The hash of each horizontal window, for the last `ph` rows.
    let mut rows = vec![vec![0u64; columns]; ph];
    let mut sums = vec![0u64; columns];
    let mut tests = 0;
    for y in 0..h {
        let mut row = std::mem::take(&mut rows[y % ph]);
        for (s, r) in sums.iter_mut().zip(&row) {
            *s = s.wrapping_sub(r.wrapping_mul(top_y));
        }
        let mut hash = (0..pw - 1).fold(0u64, |r, i| r.wrapping_mul(BX).wrapping_add(mix(pixel(old, i as i64, y as i64))));
        for (x, r) in row.iter_mut().enumerate() {
            hash = hash.wrapping_mul(BX).wrapping_add(mix(pixel(old, (x + pw - 1) as i64, y as i64)));
            *r = hash;
            hash = hash.wrapping_sub(mix(pixel(old, x as i64, y as i64)).wrapping_mul(top_x));
        }
        for (s, r) in sums.iter_mut().zip(&row) {
            *s = s.wrapping_mul(BY).wrapping_add(*r);
        }
        rows[y % ph] = row;
        if y + 1 < ph {
            continue;
        }
        for (x, s) in sums.iter().enumerate() {
            for (t, &(nx, ny)) in targets.iter().zip(&patches) {
                if s == t {
                    let g = Geometry::Shift(x as i32 - nx as i32, (y + 1 - ph) as i32 - ny as i32);
                    if matches(old, new, g) {
                        return Some(g);
                    }
                    tests += 1;
                    if tests >= 48 {
                        return None;
                    }
                }
            }
        }
    }
    None
}

/// Up to 3 parts of the image with many different neighbors. A flat part fits everywhere.
fn distinct_patches(s: &Surface, pw: usize, ph: usize) -> Vec<(usize, usize)> {
    const GRID: usize = 12;
    let (w, h) = (s.w as usize - pw, s.h as usize - ph);
    let mut found: Vec<(usize, (usize, usize))> = Vec::new();
    for j in 0..=GRID {
        for i in 0..=GRID {
            let (x, y) = (w * i / GRID, h * j / GRID);
            let mut score = 0;
            for b in 0..ph {
                for a in 0..pw {
                    let v = pixel(s, (x + a) as i64, (y + b) as i64);
                    score += (a + 1 < pw && v != pixel(s, (x + a + 1) as i64, (y + b) as i64)) as usize;
                    score += (b + 1 < ph && v != pixel(s, (x + a) as i64, (y + b + 1) as i64)) as usize;
                }
            }
            if score >= pw.min(ph) && !found.iter().any(|f| f.1 == (x, y)) {
                found.push((score, (x, y)));
            }
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    found.into_iter().take(3).map(|f| f.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::geom::{Anchor, Rect};
    use crate::studio5::deep::palette::hash2;

    fn noise(w: u32, h: u32) -> Surface {
        let mut s = Surface::blank(w, h);
        for (i, v) in s.data.iter_mut().enumerate() {
            *v = hash2(i as u32, 1, 5) as u8;
        }
        s
    }

    /// The result of `remap` on the 8-bit image must be the image that the command made.
    fn check(old: &Surface, new: &Surface, expect: Geometry) {
        let g = detect(old, new).unwrap_or_else(|| panic!("no movement found, expected {expect:?}"));
        assert_eq!(g, expect);
        assert_eq!(remap(&old.data, 4, (old.w, old.h), (new.w, new.h), g), new.data);
    }

    #[test]
    fn turns_and_flips_are_found() {
        for (w, h) in [(37, 23), (20, 20), (1, 9)] {
            let s = noise(w, h);
            let mut f = s.clone_surface();
            f.flip_h();
            if w > 1 {
                check(&s, &f, Geometry::FlipH);
            }
            let mut f = s.clone_surface();
            f.flip_v();
            check(&s, &f, Geometry::FlipV);
            let mut f = s.clone_surface();
            f.rotate_180();
            if w > 1 {
                check(&s, &f, Geometry::Half);
                check(&s, &s.rotate_90_cw(), Geometry::Cw);
                check(&s, &s.rotate_90_ccw(), Geometry::Ccw);
            }
        }
        let s = noise(31, 14);
        for g in [Geometry::Transpose, Geometry::Transverse] {
            let mut t = Surface::blank(14, 31);
            t.data = remap(&s.data, 4, (31, 14), (14, 31), g);
            check(&s, &t, g);
        }
    }

    #[test]
    fn a_crop_and_a_larger_canvas_are_found() {
        let s = noise(120, 90);
        for (x, y, w, h) in [(17, 9, 60, 50), (0, 0, 40, 90), (71, 33, 49, 57), (5, 60, 100, 13)] {
            check(&s, &s.crop(Rect { x, y, w, h }), Geometry::Shift(x as i32, y as i32));
        }
        for (ax, ay) in [(0, 0), (1, 1), (2, 2), (0, 1)] {
            let a = Anchor { ax, ay };
            let big = s.resize_canvas(151, 98, a, Rgba8::transparent());
            let g = detect(&s, &big).unwrap();
            assert_eq!(remap(&s.data, 4, (120, 90), (151, 98), g), big.data, "{a:?}");
        }
        // Wider and lower at the same time.
        let mixed = s.resize_canvas(160, 40, Anchor { ax: 1, ay: 1 }, Rgba8::transparent());
        let g = detect(&s, &mixed).unwrap();
        assert_eq!(remap(&s.data, 4, (120, 90), (160, 40), g), mixed.data);
    }

    #[test]
    fn a_crop_with_a_small_change_is_found_and_other_images_are_not() {
        let s = noise(120, 90);
        let mut c = s.crop(Rect { x: 11, y: 7, w: 80, h: 70 });
        for x in 0..20 {
            c.set_pixel(30 + x, 30, Rgba8::white());
        }
        assert_eq!(detect(&s, &c), Some(Geometry::Shift(11, 7)));
        assert_eq!(detect(&s, &s.resample_bilinear(60, 45)), None);
        assert_eq!(detect(&s, &noise(90, 120)), None);
        assert_eq!(detect(&noise(3, 3), &noise(200, 200).crop(Rect { x: 50, y: 50, w: 5, h: 5 })), None);
        // A thin part of a large image.
        let s = noise(300, 40);
        check(&s, &s.crop(Rect { x: 77, y: 13, w: 150, h: 3 }), Geometry::Shift(77, 13));
        check(&s, &s.crop(Rect { x: 201, y: 5, w: 4, h: 30 }), Geometry::Shift(201, 5));
    }

    #[test]
    fn an_image_with_one_color_does_not_stop_the_search() {
        let white = Surface::new(300, 200, Rgba8::white());
        assert!(matches!(detect(&white, &Surface::new(100, 50, Rgba8::white())), Some(Geometry::Shift(..))));
        assert_eq!(detect(&white, &Surface::new(100, 50, Rgba8::black())), None);
    }
}
