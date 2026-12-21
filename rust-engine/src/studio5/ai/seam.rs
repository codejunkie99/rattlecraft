//! Content-aware scale: seam carving (Avidan and Shamir 2007) with forward energy (Rubinstein,
//! Shamir and Avidan 2008).
//!
//! Forward energy counts only the new edges, so a seam through a flat cell of a pattern would be
//! free. A second energy for the details in the neighborhood keeps patterns.
//!
//! A seam is a path of pixels from the top to the bottom that crosses little detail. The method
//! removes seams to make an image narrower, and copies seams to make it wider. Each pass takes
//! many seams that do not touch each other, so large changes need only some passes.

use rayon::prelude::*;

use super::img::{Plane, over_gray, resize_surface};
use super::progress::Step;
use super::subject::skin;
use crate::rt_core::raster::{Mask8, Surface};

/// The energy of a protected pixel. It is larger than each sum of color differences in a seam
/// that goes around the area.
const PROTECTED: f32 = 1e5;

/// The window for the details of the neighborhood: this number of pixels to each side.
const DETAIL_RADIUS: usize = 3;
/// The weight of the details in comparison with the new edges of a seam.
const DETAIL_WEIGHT: f32 = 0.5;

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// The part of the size change that seams make, 0 to 1. Normal scaling makes the rest.
    pub amount: f32,
    /// Avoids seams through colors that are similar to skin.
    pub skin: bool,
}

/// The image data that shrinks from pass to pass.
struct Work {
    w: usize,
    h: usize,
    px: Vec<[u8; 4]>,
    /// The color in front of gray, for the energy.
    color: Vec<[i16; 3]>,
    extra: Vec<f32>,
    /// The column of each pixel in the image before the first pass.
    from: Vec<u32>,
}

/// The sum of the absolute differences of two colors.
fn diff(a: [i16; 3], b: [i16; 3]) -> f32 {
    ((a[0] - b[0]).abs() + (a[1] - b[1]).abs() + (a[2] - b[2]).abs()) as f32
}

/// The mean color difference between neighbors in a window around each pixel.
fn details(color: &[[i16; 3]], w: usize, h: usize) -> Vec<f32> {
    let edges = Plane::from_fn(w, h, |x, y| {
        let i = y * w + x;
        let (right, below) = (if x + 1 < w { i + 1 } else { i }, if y + 1 < h { i + w } else { i });
        diff(color[i], color[right]) + diff(color[i], color[below])
    });
    edges.box_mean(DETAIL_RADIUS).map(|v| v.max(0.0) * DETAIL_WEIGHT).data
}

impl Work {
    fn new(s: &Surface, protect: Option<&Mask8>, set: &Settings) -> Work {
        let n = s.w as usize * s.h as usize;
        let px: Vec<[u8; 4]> = s.data.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect();
        let color: Vec<[i16; 3]> = px.par_iter().map(|p| over_gray(p).map(|v| v as i16)).collect();
        let mut extra = details(&color, s.w as usize, s.h as usize);
        if let Some(m) = protect.filter(|m| m.data.len() == n) {
            extra.iter_mut().zip(&m.data).for_each(|(e, m)| *e += *m as f32 / 255.0 * PROTECTED);
        }
        if set.skin {
            extra.par_iter_mut().zip(&px).for_each(|(e, p)| *e += skin([p[0], p[1], p[2]]) * 400.0);
        }
        Work { w: s.w as usize, h: s.h as usize, px, color, extra, from: (0..n).map(|i| (i % s.w as usize) as u32).collect() }
    }

    fn turned(self) -> Work {
        fn turn<T: Copy + Send + Sync>(v: &[T], w: usize, h: usize) -> Vec<T> {
            (0..w * h).into_par_iter().with_min_len(4096).map(|i| v[(i % h) * w + i / h]).collect()
        }
        let (w, h) = (self.w, self.h);
        Work {
            w: h,
            h: w,
            px: turn(&self.px, w, h),
            color: turn(&self.color, w, h),
            extra: turn(&self.extra, w, h),
            from: (0..w * h).map(|i| (i % h) as u32).collect(),
        }
    }

    /// Finds up to `count` seams that do not share pixels. The result marks their pixels: each
    /// row has the same number of marks.
    fn seams(&self, count: usize) -> (Vec<bool>, usize) {
        let (w, h) = (self.w, self.h);
        let mut sum = vec![0.0f32; w * h];
        let mut way = vec![0i8; w * h];
        for y in 0..h {
            let (done, rest) = sum.split_at_mut(y * w);
            let row = &self.color[y * w..(y + 1) * w];
            let above = if y > 0 { &self.color[(y - 1) * w..y * w] } else { row };
            let last = if y > 0 { &done[(y - 1) * w..] } else { &[][..] };
            for x in 0..w {
                let (l, r) = (row[x.saturating_sub(1)], row[(x + 1).min(w - 1)]);
                // The new neighbors after the pixel is gone make the cost.
                let across = diff(l, r);
                let own = self.extra[y * w + x] + across;
                if y == 0 {
                    rest[x] = own;
                    continue;
                }
                let mut best = (last[x], 0i8);
                if x > 0 {
                    let c = last[x - 1] + diff(above[x], l);
                    if c < best.0 {
                        best = (c, -1);
                    }
                }
                if x + 1 < w {
                    let c = last[x + 1] + diff(above[x], r);
                    if c < best.0 {
                        best = (c, 1);
                    }
                }
                rest[x] = own + best.0;
                way[y * w + x] = best.1;
            }
        }
        let mut order: Vec<usize> = (0..w).collect();
        let end = &sum[(h - 1) * w..];
        order.sort_by(|a, b| end[*a].total_cmp(&end[*b]).then(a.cmp(b)));
        let mut used = vec![false; w * h];
        let mut found = 0;
        let mut path = vec![0usize; h];
        let limit = end[order[0]] * 2.0 + 60.0 * h as f32 / 100.0;
        for start in order {
            // Expensive seams wait for a later pass, when the energy is new.
            if found == count || (found > 0 && end[start] > limit) {
                break;
            }
            let mut x = start;
            let mut free = !used[(h - 1) * w + x];
            let mut cost = end[start];
            path[h - 1] = x;
            for y in (1..h).rev() {
                if !free {
                    break;
                }
                let wanted = (x as isize + way[y * w + x] as isize) as usize;
                // When another seam has the pixel, the path takes the cheapest free neighbor.
                let mut next = None;
                if !used[(y - 1) * w + wanted] {
                    next = Some(wanted);
                } else {
                    for q in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                        if !used[(y - 1) * w + q] && next.is_none_or(|n: usize| sum[(y - 1) * w + q] < sum[(y - 1) * w + n]) {
                            next = Some(q);
                        }
                    }
                }
                match next {
                    Some(q) => {
                        // A way around another seam must not go through details, so it has the same limit.
                        cost += (sum[(y - 1) * w + q] - sum[(y - 1) * w + wanted]).max(0.0);
                        x = q;
                        free = cost <= limit;
                    }
                    None => free = false,
                }
                path[y - 1] = x;
            }
            if free {
                path.iter().enumerate().for_each(|(y, x)| used[y * w + x] = true);
                found += 1;
            }
        }
        (used, found)
    }

    fn remove(&mut self, marks: &[bool], count: usize) {
        fn keep<T: Copy + Send + Sync>(v: &[T], marks: &[bool], w: usize, n: usize) -> Vec<T> {
            let rows: Vec<Vec<T>> = v
                .par_chunks(w)
                .zip(marks.par_chunks(w))
                .map(|(v, m)| {
                    let mut row = Vec::with_capacity(n);
                    row.extend(v.iter().zip(m).filter(|(_, m)| !**m).map(|(v, _)| *v));
                    row
                })
                .collect();
            rows.concat()
        }
        let n = self.w - count;
        self.px = keep(&self.px, marks, self.w, n);
        self.color = keep(&self.color, marks, self.w, n);
        self.extra = keep(&self.extra, marks, self.w, n);
        self.from = keep(&self.from, marks, self.w, n);
        self.w = n;
    }

    /// Removes seams until the width is `target`.
    fn narrow(&mut self, target: usize, step: &Step) -> Result<(), String> {
        let first = self.w;
        while self.w > target {
            step.set((first - self.w) as f32 / (first - target).max(1) as f32)?;
            let count = (self.w - target).min((self.w / 32).max(1));
            let (marks, n) = self.seams(count);
            self.remove(&marks, n);
        }
        Ok(())
    }

    /// Copies the seams that a narrower image would lose first.
    fn widen(&mut self, target: usize, step: &Step) -> Result<(), String> {
        while self.w < target {
            step.set(0.0)?;
            // More than 40 % in one stage would repeat the same place too many times.
            let add = (target - self.w).min((self.w * 2 / 5).max(1)).min(self.w);
            let mut small = Work {
                w: self.w,
                h: self.h,
                px: self.px.clone(),
                color: self.color.clone(),
                extra: self.extra.clone(),
                from: (0..self.w * self.h).map(|i| (i % self.w) as u32).collect(),
            };
            let keep = self.w - add;
            if keep == 0 {
                self.px = self.px.iter().flat_map(|p| [*p, *p]).collect();
                self.extra = self.extra.iter().flat_map(|p| [*p, *p]).collect();
                self.color = self.color.iter().flat_map(|p| [*p, *p]).collect();
                self.w *= 2;
                continue;
            }
            small.narrow(keep, step)?;
            let mut stays = vec![false; self.w * self.h];
            for (i, x) in small.from.iter().enumerate() {
                stays[i / keep * self.w + *x as usize] = true;
            }
            let (mut px, mut extra) = (Vec::with_capacity((self.w + add) * self.h), Vec::with_capacity((self.w + add) * self.h));
            for y in 0..self.h {
                for x in 0..self.w {
                    let i = y * self.w + x;
                    px.push(self.px[i]);
                    extra.push(self.extra[i]);
                    if !stays[i] {
                        // The copy is the mean with the right neighbor, so no step appears.
                        let next = self.px[if x + 1 < self.w { i + 1 } else { i }];
                        let (a, b) = (self.px[i][3] as u32, next[3] as u32);
                        let mut c = self.px[i];
                        if a + b > 0 {
                            (0..3).for_each(|k| c[k] = ((self.px[i][k] as u32 * a + next[k] as u32 * b + (a + b) / 2) / (a + b)) as u8);
                        }
                        c[3] = (a + b).div_ceil(2) as u8;
                        px.push(c);
                        // A second stage prefers other places.
                        extra.push(self.extra[i] + 60.0);
                    }
                }
            }
            self.w += add;
            self.color = px.par_iter().map(|p| over_gray(p).map(|v| v as i16)).collect();
            self.px = px;
            self.extra = extra;
        }
        Ok(())
    }

    fn change(&mut self, target: usize, step: &Step) -> Result<(), String> {
        if target < self.w { self.narrow(target, step) } else { self.widen(target, step) }
    }
}

/// Changes the size of an image and keeps the parts with details. `protect` marks pixels that no
/// seam goes through, as long as other pixels are available.
pub fn scale(s: &Surface, protect: Option<&Mask8>, nw: usize, nh: usize, set: &Settings, step: &Step) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    if w == 0 || h == 0 || nw == 0 || nh == 0 {
        return Err("The size must be 1 pixel or more".into());
    }
    let between = |a: usize, b: usize| (a as f32 + (b as f32 - a as f32) * set.amount.clamp(0.0, 1.0)).round().max(1.0) as usize;
    let mut work = Work::new(s, protect, set);
    work.change(between(w, nw), &step.part(0.0, 0.5))?;
    if nh != h {
        work = work.turned();
        work.change(between(h, nh), &step.part(0.5, 0.95))?;
        work = work.turned();
    }
    let mut out = Surface::blank(work.w as u32, work.h as u32);
    out.data.chunks_exact_mut(4).zip(&work.px).for_each(|(o, p)| o.copy_from_slice(p));
    step.set(1.0)?;
    Ok(resize_surface(&out, nw, nh))
}

#[cfg(test)]
mod tests {
    use super::super::progress::Progress;
    use super::super::testimg::{clouds, compose, coverage};
    use super::*;

    const ALL: Settings = Settings { amount: 1.0, skin: false };

    /// A soft sky with a detailed square at x 60..100.
    fn scene() -> (Surface, Mask8) {
        let (w, h) = (200, 120);
        let square = coverage(w, h, |x, y| (20.0 - (x - 80.0).abs()).min(20.0 - (y - 60.0).abs()));
        let s = compose(
            w,
            h,
            |x, y| [120.0 + 20.0 * clouds(x, y, 90.0, 3), 150.0, 200.0],
            |x, y| if (x as i32 / 4 + y as i32 / 4) % 2 == 0 { [250.0, 60.0, 30.0] } else { [40.0, 20.0, 10.0] },
            &square,
            1.0,
            2,
        );
        (s, square.to_mask())
    }

    /// The number of pixels with the two colors of the square in a row.
    fn width_of_square(s: &Surface, y: u32) -> usize {
        (0..s.w).filter(|x| s.get_pixel(*x, y).b < 80).count()
    }

    #[test]
    fn a_detailed_object_keeps_its_size() {
        let (s, _) = scene();
        for nw in [140usize, 270] {
            let out = scale(&s, None, nw, 120, &ALL, &Progress::default().whole()).unwrap();
            assert_eq!((out.w, out.h), (nw as u32, 120));
            for y in [45, 60, 75] {
                let n = width_of_square(&out, y);
                assert!((38..=42).contains(&n), "width {nw}, row {y}: {n} pixels, 40 expected");
            }
        }
        let tall = scale(&s, None, 200, 90, &ALL, &Progress::default().whole()).unwrap();
        let n = (0..90).filter(|y| tall.get_pixel(80, *y).b < 80).count();
        assert!((38..=42).contains(&n), "{n}");
    }

    #[test]
    fn a_protected_area_without_details_stays_and_normal_scaling_does_not_keep_it() {
        let (w, h) = (160usize, 60usize);
        // The object is flatter than its surroundings, so only the mask can protect it.
        let object = coverage(w, h, |x, _| 15.0 - (x - 80.0).abs());
        let s = compose(w, h, |x, y| [100.0 + 90.0 * clouds(x, y, 12.0, 6), 110.0, 120.0], |_, _| [250.0, 240.0, 20.0], &object, 0.0, 1);
        let count = |s: &Surface| (0..s.w).filter(|x| s.get_pixel(*x, 30).b < 60).count();
        let kept = scale(&s, Some(&object.to_mask()), 110, 60, &ALL, &Progress::default().whole()).unwrap();
        assert_eq!(count(&kept), 30);
        let free = scale(&s, None, 110, 60, &ALL, &Progress::default().whole()).unwrap();
        assert!(count(&free) < 12, "{}", count(&free));
        let plain = scale(&s, None, 110, 60, &Settings { amount: 0.0, skin: false }, &Progress::default().whole()).unwrap();
        assert!((19..=22).contains(&count(&plain)), "{}", count(&plain));
    }

    #[test]
    fn seams_are_connected_and_do_not_share_pixels() {
        let (s, _) = scene();
        let work = Work::new(&s, None, &ALL);
        let (marks, n) = work.seams(6);
        assert!((1..=6).contains(&n));
        assert!(marks.chunks(200).all(|r| r.iter().filter(|m| **m).count() == n));
    }

    #[test]
    fn unusual_sizes_work() {
        let (s, m) = scene();
        for (w, h) in [(1, 1), (200, 120), (600, 1), (3, 400)] {
            let out = scale(&s, Some(&m), w, h, &ALL, &Progress::default().whole()).unwrap();
            assert_eq!((out.w as usize, out.h as usize), (w, h));
        }
        let dot = Surface::blank(1, 1);
        assert_eq!(scale(&dot, None, 5, 3, &ALL, &Progress::default().whole()).unwrap().w, 5);
        assert!(scale(&s, None, 0, 3, &ALL, &Progress::default().whole()).is_err());
    }
}
