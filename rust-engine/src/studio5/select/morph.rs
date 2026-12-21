//! Changes of the selection edge: expand, contract, border, smooth and feather.

use rayon::prelude::*;

use super::blur::{Border, gaussian_mask};
use super::distance::{expand_edge, half_plane_area, has_sharp_edges, outside};
use super::mask;
use crate::rt_core::raster::Mask8;

/// Largest radius of the commands in pixels.
pub const MAX_RADIUS: f32 = 500.0;

/// Moves the edge outward by `r` pixels.
///
/// A sharp edge uses the exact Euclidean distance and stays anti-aliased. A soft edge moves
/// each level of the selection: each pixel gets the largest value inside a disc.
pub fn expand(m: &Mask8, r: f32) -> Mask8 {
    if r <= 0.0 {
        m.clone_mask()
    } else if has_sharp_edges(m) {
        expand_edge(m, r)
    } else {
        largest_in_disc(m, r)
    }
}

/// Moves the edge inward by `r` pixels. With `at_bounds`, the edge of the canvas is an edge of
/// the selection too.
pub fn contract(m: &Mask8, r: f32, at_bounds: bool) -> Mask8 {
    let mut out = mask::inverse(&expand(&mask::inverse(m), r));
    if at_bounds && r > 0.0 {
        let (w, h) = (out.w as usize, out.h as usize);
        // The part of the pixel at distance `i` from the canvas edge that stays selected.
        let part = |i: usize, n: usize| half_plane_area(1.0, 0.0, i.min(n - 1 - i) as f32 + 0.5 - r);
        let columns: Vec<f32> = (0..w).map(|x| part(x, w)).collect();
        out.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let p = part(y, h);
            for (v, c) in row.iter_mut().zip(&columns) {
                *v = (*v as f32).min(p * c * 255.0 + 0.5) as u8;
            }
        });
    }
    out
}

/// Selects a band of `width` pixels with the old edge in the middle. With `soft`, the value
/// decreases from the old edge to the two sides of the band.
pub fn border(m: &Mask8, width: f32, soft: bool, at_bounds: bool) -> Mask8 {
    let half = width / 2.0;
    if soft && has_sharp_edges(m) {
        let tent = |d: f32, _: f32, _: f32| ((1.0 - d.abs() / half).max(0.0) * 255.0 + 0.5) as u8;
        let inv = mask::inverse(m);
        let (out, inside) = (outside(m, half, tent), outside(&inv, half, tent));
        let mut band = Mask8::new(m.w, m.h, 0);
        let w = m.w as usize;
        band.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, v) in row.iter_mut().enumerate() {
                let i = y * w + x;
                *v = match m.data[i] {
                    // `outside` does not change pixels that are far from the edge.
                    255 => {
                        if inside.data[i] == 0 {
                            0
                        } else {
                            inside.data[i]
                        }
                    }
                    0 => out.data[i],
                    a if a < 128 => out.data[i],
                    _ => inside.data[i],
                };
            }
        });
        if at_bounds {
            add_canvas_edge(&mut band, m, half);
        }
        return band;
    }
    let (outer, inner) = (expand(m, half), contract(m, half, at_bounds));
    let band = mask::zip_map(&outer, &inner, |a, b| a.saturating_sub(b));
    if soft { gaussian_mask(&band, half / 2.0, Border::Repeat) } else { band }
}

/// Adds the soft band along the edge of the canvas where the selection touches it.
fn add_canvas_edge(band: &mut Mask8, m: &Mask8, half: f32) {
    let (w, h) = (band.w as usize, band.h as usize);
    band.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            let d = x.min(w - 1 - x).min(y).min(h - 1 - y) as f32 + 0.5;
            if d < half {
                let t = (1.0 - d / half) * m.data[y * w + x] as f32;
                *v = (*v).max((t + 0.5) as u8);
            }
        }
    });
}

/// Blurs the edge. `radius` is the standard deviation of the Gaussian in pixels.
pub fn feather(m: &Mask8, radius: f32, at_bounds: bool) -> Mask8 {
    gaussian_mask(m, radius, if at_bounds { Border::Zero } else { Border::Repeat })
}

/// The half width of a disc of radius `r` at a distance of `dy` rows from its center.
fn half_width(r: f32, dy: i64) -> i64 {
    let v = r as f64 * r as f64 - (dy * dy) as f64;
    if v < 0.0 { -1 } else { (v + 1e-6).sqrt().floor() as i64 }
}

/// For each pixel, the largest value inside a disc of radius `r`.
pub fn largest_in_disc(m: &Mask8, r: f32) -> Mask8 {
    let (w, h) = (m.w as usize, m.h as usize);
    let reach = r.floor() as i64;
    if reach <= 0 {
        return m.clone_mask();
    }
    // Half widths of the disc rows, from the outer row to the center row.
    let widths: Vec<i64> = (0..=reach).map(|i| half_width(r, reach - i)).collect();
    let band = (h.div_ceil(rayon::current_num_threads() * 2)).max(16);
    let mut out = Mask8::new(m.w, m.h, 0);
    out.data.par_chunks_mut(band * w).enumerate().for_each(|(b, chunk)| {
        let y0 = (b * band) as i64;
        let y1 = y0 + (chunk.len() / w) as i64;
        let (mut cur, mut next) = (vec![0u8; w], vec![0u8; w]);
        for sy in (y0 - reach).max(0)..(y1 + reach).min(h as i64) {
            let src = &m.data[sy as usize * w..(sy as usize + 1) * w];
            if src.iter().all(|&v| v == 0) {
                continue;
            }
            // The row grows by one pixel for each step, because the largest value in a range is
            // the larger one of the largest values of the two ranges that are one pixel shorter.
            cur.copy_from_slice(src);
            let mut grown = 0i64;
            for (i, &hw) in widths.iter().enumerate() {
                while grown < hw && (grown as usize) < w {
                    widen(&cur, &mut next);
                    std::mem::swap(&mut cur, &mut next);
                    grown += 1;
                }
                let dy = reach - i as i64;
                for y in if dy == 0 { [sy, -1] } else { [sy - dy, sy + dy] } {
                    if y >= y0 && y < y1 {
                        let row = &mut chunk[(y - y0) as usize * w..][..w];
                        row.iter_mut().zip(&cur).for_each(|(o, &c)| *o = (*o).max(c));
                    }
                }
            }
        }
    });
    out
}

/// The largest value of each pixel and its two neighbours.
fn widen(src: &[u8], dst: &mut [u8]) {
    let n = src.len();
    if n < 2 {
        dst.copy_from_slice(src);
        return;
    }
    dst[0] = src[0].max(src[1]);
    dst[n - 1] = src[n - 1].max(src[n - 2]);
    for ((d, a), (b, c)) in dst[1..n - 1].iter_mut().zip(src).zip(src[1..].iter().zip(&src[2..])) {
        *d = (*a).max(*b).max(*c);
    }
}

/// Selects a pixel if most of the pixels inside a disc of radius `r` are selected.
///
/// This removes single pixels, holes and notches that are smaller than the disc. The result
/// has an anti-aliased edge: along a straight edge, the selected part of the disc changes by
/// one row for each pixel.
pub fn smooth(m: &Mask8, r: f32, at_bounds: bool) -> Mask8 {
    let (w, h) = (m.w as usize, m.h as usize);
    let reach = r.floor() as i64;
    if reach <= 0 {
        return m.clone_mask();
    }
    // `sums[y][x]` is the sum of the values before column `x`, in a row with repeated edges.
    let wide = w + 2 * reach as usize + 1;
    let mut sums = vec![0u32; wide * h];
    sums.par_chunks_mut(wide).zip(m.data.par_chunks(w)).for_each(|(s, row)| {
        let pad = |v: u8| if at_bounds { 0 } else { v as u32 };
        let mut run = 0u32;
        for (i, s) in s.iter_mut().enumerate() {
            *s = run;
            let x = i as i64 - reach;
            run += if x < 0 {
                pad(row[0])
            } else if x >= w as i64 {
                pad(row[w - 1])
            } else {
                row[x as usize] as u32
            };
        }
    });
    let widths: Vec<(i64, i64)> = (-reach..=reach).map(|dy| (dy, half_width(r, dy))).collect();
    let pixels: i64 = widths.iter().map(|(_, hw)| 2 * hw + 1).sum();
    let full = pixels as f32 * 255.0;
    // The number of pixels that a straight edge crosses when it moves by one pixel.
    let slope = pixels as f32 / (2.0 * half_width(r, 0) as f32 + 1.0);
    let mut out = Mask8::new(m.w, m.h, 0);
    out.data.par_chunks_mut(w).enumerate().for_each_init(
        || vec![0u32; w],
        |acc, (y, row)| {
            acc.fill(0);
            for &(dy, hw) in &widths {
                let sy = y as i64 + dy;
                if at_bounds && (sy < 0 || sy >= h as i64) {
                    continue;
                }
                let s = &sums[sy.clamp(0, h as i64 - 1) as usize * wide..][..wide];
                let (lo, hi) = (&s[(reach - hw) as usize..], &s[(reach + hw + 1) as usize..]);
                for ((a, &l), &h) in acc.iter_mut().zip(lo).zip(hi) {
                    *a += h - l;
                }
            }
            for (v, &a) in row.iter_mut().zip(acc.iter()) {
                let t = (a as f32 / full - 0.5) * slope + 0.5;
                *v = (t.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        },
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::select::mask::stats;
    use crate::studio5::select::shapes::{Frame, ellipse, rectangle};

    fn frame(x0: f64, y0: f64, x1: f64, y1: f64) -> Frame {
        Frame { x0, y0, x1, y1 }
    }

    #[test]
    fn contract_is_the_inverse_of_expand_for_a_circle() {
        let c = ellipse(200, 200, frame(50.0, 50.0, 150.0, 150.0));
        let small = contract(&c, 12.0, false);
        let want = ellipse(200, 200, frame(62.0, 62.0, 138.0, 138.0));
        let worst = small.data.iter().zip(&want.data).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst <= Some(14), "{worst:?}");
        let back = expand(&small, 12.0);
        assert!((stats(&back).area() - stats(&c).area()).abs() / stats(&c).area() < 0.005);
        assert_eq!(stats(&contract(&c, 60.0, false)).bounds, None, "nothing stays");
    }

    #[test]
    fn the_canvas_edge_is_an_option() {
        let all = Mask8::new(40, 30, 255);
        assert_eq!(contract(&all, 5.0, false).data, all.data);
        let inner = contract(&all, 5.0, true);
        assert_eq!(inner.data, rectangle(40, 30, frame(5.0, 5.0, 35.0, 25.0)).data);
        assert_eq!(feather(&all, 3.0, false).data, all.data);
        let faded = feather(&all, 3.0, true);
        assert!(faded.get(0, 15) < 145 && faded.get(20, 15) > 250);
        assert_eq!(smooth(&all, 4.0, false).data, all.data);
        assert!(smooth(&all, 4.0, true).get(0, 0) == 0);
        assert_eq!(stats(&border(&all, 6.0, false, false)).bounds, None);
        assert_eq!(stats(&border(&all, 6.0, false, true)).area(), (40 * 30 - 34 * 24) as f64);
        assert!(border(&all, 6.0, true, true).get(0, 15) > 200);
    }

    #[test]
    fn a_border_has_the_exact_width() {
        let c = ellipse(200, 200, frame(50.0, 50.0, 150.0, 150.0));
        let ring = border(&c, 8.0, false, false);
        let want = std::f64::consts::PI * (54.0f64.powi(2) - 46.0f64.powi(2));
        assert!((stats(&ring).area() - want).abs() / want < 0.01, "{} and {want}", stats(&ring).area());
        assert_eq!(ring.get(100, 100), 0);
        assert_eq!(ring.get(50, 100), 255);
        // The soft border has half of the area: the value decreases to both sides.
        let soft = border(&c, 8.0, true, false);
        assert!((stats(&soft).area() - want / 2.0).abs() / want < 0.02, "{}", stats(&soft).area());
        assert!(soft.get(50, 100) > 200 && soft.get(47, 100) < 100 && soft.get(100, 100) == 0);
        // One pixel: one half on each side of a straight edge.
        let line = border(&rectangle(20, 20, frame(5.0, 0.0, 20.0, 20.0)), 1.0, false, false);
        assert_eq!((line.get(3, 9), line.get(4, 9), line.get(5, 9), line.get(6, 9)), (0, 128, 128, 0));
    }

    #[test]
    fn a_soft_edge_moves_without_a_change_of_its_profile() {
        let soft = feather(&rectangle(200, 60, frame(100.0, -90.0, 300.0, 200.0)), 5.0, false);
        let grown = expand(&soft, 20.0);
        for x in 40..150 {
            assert_eq!(grown.get(x, 30), soft.get(x + 20, 30), "column {x}");
        }
        let shrunk = contract(&soft, 20.0, false);
        for x in 40..150 {
            assert_eq!(shrunk.get(x + 20, 30), soft.get(x, 30), "column {x}");
        }
    }

    #[test]
    fn the_disc_filter_is_equal_to_a_direct_search() {
        let mut m = Mask8::new(41, 33, 0);
        for (i, v) in [(5usize, 200u8), (300, 90), (777, 255), (1200, 14), (1352, 130)] {
            m.data[i] = v;
        }
        for r in [1.0f32, 2.5, 7.0, 60.0] {
            let got = largest_in_disc(&m, r);
            for y in 0..33i32 {
                for x in 0..41i32 {
                    let mut want = 0;
                    for sy in 0..33i32 {
                        for sx in 0..41i32 {
                            if ((sx - x).pow(2) + (sy - y).pow(2)) as f32 <= r * r + 1e-4 {
                                want = want.max(m.get(sx as u32, sy as u32));
                            }
                        }
                    }
                    assert_eq!(got.get(x as u32, y as u32), want, "radius {r} at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn smooth_removes_small_parts_and_keeps_straight_edges() {
        let mut m = rectangle(80, 80, frame(20.0, 20.0, 60.0, 60.0));
        m.set(5, 5, 255);
        m.set(40, 40, 0);
        m.set(41, 40, 0);
        let s = smooth(&m, 3.0, false);
        assert_eq!((s.get(5, 5), s.get(40, 40)), (0, 255));
        // In the middle of a straight side, the edge does not move.
        assert_eq!((s.get(19, 40), s.get(20, 40)), (0, 255));
        assert!(s.get(20, 20) < 128, "the corner is round");
        // An anti-aliased edge stays at its place.
        let half = rectangle(80, 80, frame(20.5, -50.0, 200.0, 200.0));
        let s = smooth(&half, 5.0, false);
        assert!(s.get(20, 40).abs_diff(128) <= 3, "{}", s.get(20, 40));
    }

    #[test]
    fn feather_is_symmetric_at_the_old_edge() {
        let m = feather(&rectangle(200, 20, frame(100.0, -50.0, 400.0, 90.0)), 8.0, false);
        let (a, b) = (m.get(99, 10) as i32, m.get(100, 10) as i32);
        assert!((a + b - 255).abs() <= 1, "{a} {b}");
        // One standard deviation outside of the edge, the value is 15.9 % of the full value.
        let v = (m.get(91, 10) as f64 + m.get(92, 10) as f64) / 2.0 / 255.0;
        assert!((v - 0.1587).abs() < 0.005, "{v}");
    }

    #[test]
    fn small_sizes_and_large_radii_are_safe() {
        for (w, h) in [(1u32, 1u32), (1, 9), (9, 1), (3, 2)] {
            for v in [0u8, 77, 255] {
                let m = Mask8::new(w, h, v);
                for r in [0.0f32, 0.3, 1.0, 500.0] {
                    for b in [false, true] {
                        assert_eq!(expand(&m, r).data.len(), (w * h) as usize);
                        let _ = (contract(&m, r, b), smooth(&m, r, b), feather(&m, r, b), border(&m, r.max(1.0), b, b));
                    }
                }
            }
        }
    }
}
