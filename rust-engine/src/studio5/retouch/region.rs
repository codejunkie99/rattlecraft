//! Sets of pixels: connected groups, distances, polygons, and small image filters on them.

use rayon::prelude::*;

use crate::studio5::outline::{FillRule, fill_polygons};

use super::brush::Sample;
use super::canvas::{BYTE, Bounds, CLEAR, Px, Target};

/// The largest number of pixels of an area that a healing tool solves in one step.
pub const MAX_REGION: usize = 16_000_000;

/// A connected group of cells in a grid.
#[derive(Clone, Debug)]
pub struct Component {
    /// The smallest rectangle around the group, in grid coordinates.
    pub bounds: Bounds,
    /// The cells in ascending order.
    pub cells: Vec<usize>,
}

/// Finds the groups of cells that are connected through their sides.
pub fn components(inside: &[bool], w: usize) -> Vec<Component> {
    let mut seen = vec![false; inside.len()];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..inside.len() {
        if !inside[start] || seen[start] {
            continue;
        }
        let mut cells = Vec::new();
        let mut bounds = Bounds::EMPTY;
        seen[start] = true;
        stack.push(start);
        while let Some(i) = stack.pop() {
            cells.push(i);
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            bounds = bounds.union(Bounds::new(x, y, x + 1, y + 1));
            let mut visit = |j: usize| {
                if inside[j] && !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x as usize + 1 < w {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - w);
            }
            if i + w < inside.len() {
                visit(i + w);
            }
        }
        cells.sort_unstable();
        out.push(Component { bounds, cells });
    }
    out
}

/// The distance from each cell to the nearest cell with `from` = true, in pixels. The two
/// passes of this method give an error below 4 %.
pub fn distance_to(from: &[bool], w: usize) -> Vec<f32> {
    let h = from.len() / w.max(1);
    let mut d: Vec<f32> = from.iter().map(|f| if *f { 0.0 } else { f32::MAX / 4.0 }).collect();
    let (a, b) = (0.961_94f32, 1.360_39f32);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut m = d[i];
            if x > 0 {
                m = m.min(d[i - 1] + a);
            }
            if y > 0 {
                m = m.min(d[i - w] + a);
                if x > 0 {
                    m = m.min(d[i - w - 1] + b);
                }
                if x + 1 < w {
                    m = m.min(d[i - w + 1] + b);
                }
            }
            d[i] = m;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            let mut m = d[i];
            if x + 1 < w {
                m = m.min(d[i + 1] + a);
            }
            if y + 1 < h {
                m = m.min(d[i + w] + a);
                if x + 1 < w {
                    m = m.min(d[i + w + 1] + b);
                }
                if x > 0 {
                    m = m.min(d[i + w - 1] + b);
                }
            }
            d[i] = m;
        }
    }
    d
}

/// Coverage of a closed polygon on `area`, from 0 to 1.
pub fn polygon(points: &[Sample], area: Bounds) -> Result<Vec<f32>, String> {
    if points.len() < 3 {
        return Err("`region` must have 3 or more points".into());
    }
    if area.is_empty() {
        return Ok(Vec::new());
    }
    let line: Vec<(f32, f32)> = points.iter().map(|p| ((p.x - area.x0 as f64) as f32, (p.y - area.y0 as f64) as f32)).collect();
    let m = fill_polygons(&[line], area.w() as u32, area.h() as u32, FillRule::NonZero);
    Ok(m.data.iter().map(|v| BYTE[*v as usize]).collect())
}

/// The bounds of a list of points on the canvas, with one pixel more on each side.
pub fn point_bounds(points: &[Sample], canvas: Bounds) -> Bounds {
    points
        .iter()
        .fold(Bounds::EMPTY, |b, p| {
            b.union(Bounds::new(p.x.floor() as i32 - 1, p.y.floor() as i32 - 1, p.x.ceil() as i32 + 1, p.y.ceil() as i32 + 1))
        })
        .intersect(canvas)
}

/// The weight of the selection on `area`, and the smallest rectangle around the selection.
pub fn selection_on(target: &Target, area: Bounds) -> (Vec<f32>, Bounds) {
    let mut out = vec![0.0; area.area()];
    let w = area.w().max(1);
    let found = out
        .par_chunks_mut(w)
        .enumerate()
        .map(|(j, row)| {
            let y = area.y0 + j as i32;
            target.selection_row(y, area.x0, row);
            let first = row.iter().position(|v| *v > 0.0);
            let last = row.iter().rposition(|v| *v > 0.0);
            match (first, last) {
                (Some(a), Some(b)) => Bounds::new(area.x0 + a as i32, y, area.x0 + b as i32 + 1, y + 1),
                _ => Bounds::EMPTY,
            }
        })
        .reduce(|| Bounds::EMPTY, Bounds::union);
    (out, found)
}

/// Copies a part of a grid. Cells outside the grid get `none`.
pub fn crop<T: Copy>(data: &[T], from: Bounds, to: Bounds, none: T) -> Vec<T> {
    let mut out = vec![none; to.area()];
    let part = from.intersect(to);
    for y in part.y0..part.y1 {
        let a = (y - from.y0) as usize * from.w() + (part.x0 - from.x0) as usize;
        let b = (y - to.y0) as usize * to.w() + (part.x0 - to.x0) as usize;
        out[b..b + part.w()].copy_from_slice(&data[a..a + part.w()]);
    }
    out
}

/// The weights of a Gauss curve up to three times `sigma`.
pub fn gauss_kernel(sigma: f32) -> Vec<f32> {
    let r = (sigma * 3.0).ceil().max(1.0) as i32;
    let k: Vec<f32> = (-r..=r).map(|i| (-0.5 * (i as f32 / sigma.max(1e-3)).powi(2)).exp()).collect();
    let sum: f32 = k.iter().sum();
    k.iter().map(|v| v / sum).collect()
}

/// A Gauss blur that uses only the cells with a weight. Each result is the mean of the known
/// colors around it. The fourth value is 1 where the filter found a color, and 0 elsewhere.
pub fn masked_blur(px: &[Px], weight: impl Fn(usize) -> f32 + Sync, w: usize, sigma: f32) -> Vec<Px> {
    if px.is_empty() || w == 0 {
        return Vec::new();
    }
    let h = px.len() / w;
    let k = gauss_kernel(sigma);
    let r = k.len() / 2;
    let mut across = vec![CLEAR; px.len()];
    across.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let line: Vec<Px> = (0..w)
            .map(|x| {
                let (p, m) = (px[y * w + x], weight(y * w + x));
                [p[0] * m, p[1] * m, p[2] * m, m]
            })
            .collect();
        for (x, o) in row.iter_mut().enumerate() {
            let (a, b) = (x.saturating_sub(r), (x + r).min(w - 1));
            for (p, k) in line[a..=b].iter().zip(&k[r + a - x..]) {
                for c in 0..4 {
                    o[c] += p[c] * k;
                }
            }
        }
    });
    let mut out = vec![CLEAR; px.len()];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
        for v in a..=b {
            let k = k[r + v - y];
            for (o, p) in row.iter_mut().zip(&across[v * w..(v + 1) * w]) {
                for c in 0..4 {
                    o[c] += p[c] * k;
                }
            }
        }
        for o in row.iter_mut() {
            *o = if o[3] > 1e-6 { [o[0] / o[3], o[1] / o[3], o[2] / o[3], 1.0] } else { CLEAR };
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_connect_through_sides_only() {
        let m = ["##.#", "#...", "...#", ".##."].concat();
        let inside: Vec<bool> = m.chars().map(|c| c == '#').collect();
        let c = components(&inside, 4);
        let cells: Vec<Vec<usize>> = c.iter().map(|c| c.cells.clone()).collect();
        assert_eq!(cells, [vec![0, 1, 4], vec![3], vec![11], vec![13, 14]]);
        assert_eq!(c[0].bounds, Bounds::new(0, 0, 2, 2));
        assert!(components(&[], 4).is_empty());
    }

    #[test]
    fn distances_have_a_small_error() {
        let (w, h) = (60usize, 50usize);
        let from: Vec<bool> = (0..w * h).map(|i| i == 20 * w + 30).collect();
        let d = distance_to(&from, w);
        for i in 0..w * h {
            let e = ((i % w) as f32 - 30.0).hypot((i / w) as f32 - 20.0);
            assert!((d[i] - e).abs() <= 0.045 * e + 1e-4, "{i}: {} {e}", d[i]);
        }
    }

    #[test]
    fn a_blur_with_weights_ignores_unknown_cells() {
        let w = 40;
        let px: Vec<Px> = (0..1600).map(|i| if i % w < 20 { [0.25, 0.5, 0.75, 1.0] } else { [9.0; 4] }).collect();
        let b = masked_blur(&px, |i| if i % w < 20 { 1.0 } else { 0.0 }, w, 2.0);
        for (i, p) in b.iter().enumerate() {
            if i % w < 24 {
                assert!((p[0] - 0.25).abs() < 1e-5 && (p[2] - 0.75).abs() < 1e-5, "{i} {p:?}");
            }
            if i % w > 27 {
                assert_eq!(*p, CLEAR);
            }
        }
    }

    #[test]
    fn a_crop_can_go_beyond_the_grid() {
        let d: Vec<i32> = (0..12).collect();
        let from = Bounds::new(10, 20, 14, 23);
        assert_eq!(crop(&d, from, Bounds::new(12, 19, 15, 21), -1), [-1, -1, -1, 2, 3, -1]);
    }
}
