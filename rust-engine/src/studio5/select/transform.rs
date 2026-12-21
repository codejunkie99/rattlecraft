//! Moves, scales, rotates and distorts a selection without a change of the pixels.

use rayon::prelude::*;

use super::{mask, shapes};
use crate::rt_core::raster::Mask8;
use crate::studio5::params::Params;

/// A projective map of the plane. Row-major 3 x 3 matrix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projection(pub [f64; 9]);

impl Projection {
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);

    /// `[a, b, c, d, e, f]` as in SVG: `x' = a x + c y + e` and `y' = b x + d y + f`.
    pub fn affine(m: [f64; 6]) -> Self {
        Self([m[0], m[2], m[4], m[1], m[3], m[5], 0.0, 0.0, 1.0])
    }

    /// The map of the unit square to a quad with the corners in the order top left, top right,
    /// bottom right, bottom left. `None` if three corners are on one line.
    pub fn square_to_quad(q: [(f64, f64); 4]) -> Option<Self> {
        let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = q;
        let (sx, sy) = (x0 - x1 + x2 - x3, y0 - y1 + y2 - y3);
        let (dx1, dx2, dy1, dy2) = (x1 - x2, x3 - x2, y1 - y2, y3 - y2);
        let den = dx1 * dy2 - dx2 * dy1;
        if den.abs() < 1e-9 {
            return None;
        }
        let g = (sx * dy2 - dx2 * sy) / den;
        let h = (dx1 * sy - sx * dy1) / den;
        let m = Self([x1 - x0 + g * x1, x3 - x0 + h * x3, x0, y1 - y0 + g * y1, y3 - y0 + h * y3, y0, g, h, 1.0]);
        m.inverse().map(|_| m)
    }

    pub fn then(&self, next: &Self) -> Self {
        let (a, b) = (&next.0, &self.0);
        Self(std::array::from_fn(|i| (0..3).map(|k| a[i / 3 * 3 + k] * b[k * 3 + i % 3]).sum()))
    }

    pub fn inverse(&self) -> Option<Self> {
        let m = &self.0;
        let c = |a: usize, b: usize, c: usize, d: usize| m[a] * m[d] - m[b] * m[c];
        let adj = [
            c(4, 5, 7, 8), c(2, 1, 8, 7), c(1, 2, 4, 5),
            c(5, 3, 8, 6), c(0, 2, 6, 8), c(2, 0, 5, 3),
            c(3, 4, 6, 7), c(1, 0, 7, 6), c(0, 1, 3, 4),
        ];
        let det = m[0] * adj[0] + m[1] * adj[3] + m[2] * adj[6];
        let size = m.iter().fold(0.0f64, |a, v| a.max(v.abs()));
        if !det.is_finite() || det.abs() < 1e-12 * size.powi(2).max(1e-6) {
            return None;
        }
        Some(Self(adj.map(|v| v / det)))
    }

    /// The image of a point. `None` if the point is behind the horizon.
    pub fn apply(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let m = &self.0;
        let w = m[6] * x + m[7] * y + m[8];
        (w > 1e-9).then(|| ((m[0] * x + m[1] * y + m[2]) / w, (m[3] * x + m[4] * y + m[5]) / w))
    }
}

/// Reads the transform of the command. `bounds` is the box of the selection.
///
/// `matrix` or `quad` give the transform directly. Without them the command uses `scaleX`,
/// `scaleY`, `skewX`, `skewY`, `rotate`, `dx` and `dy` around the point (`originX`, `originY`).
pub fn from_params(p: &Params, bounds: (u32, u32, u32, u32)) -> Result<Projection, String> {
    let (bx, by, bw, bh) = (bounds.0 as f64, bounds.1 as f64, bounds.2 as f64, bounds.3 as f64);
    if let Some(list) = p.array("matrix")? {
        let v: Vec<f64> = list.iter().filter_map(|v| v.as_f64()).filter(|v| v.is_finite() && v.abs() <= 1e6).collect();
        let m: [f64; 6] = v.try_into().ok().filter(|_| list.len() == 6).ok_or("`matrix` must be 6 numbers: [a, b, c, d, e, f]")?;
        return Ok(Projection::affine(m));
    }
    if let Some(list) = p.array("quad")? {
        let q = shapes::parse_points(list, "quad", 4)?;
        let q: [(f32, f32); 4] = q.try_into().map_err(|_| "`quad` must have 4 points")?;
        let q = q.map(|(x, y)| (x as f64, y as f64));
        let to_square = Projection::affine([1.0 / bw, 0.0, 0.0, 1.0 / bh, -bx / bw, -by / bh]);
        let map = Projection::square_to_quad(q).ok_or("`quad` must have 4 corners that are not on one line")?;
        return Ok(to_square.then(&map));
    }
    let deg = |key: &str, limit: f32| p.f32(key, 0.0, -limit..=limit).map(|v| (v as f64).to_radians());
    let sx = p.f32("scaleX", 100.0, -10000.0..=10000.0)? as f64 / 100.0;
    let sy = p.f32("scaleY", 100.0, -10000.0..=10000.0)? as f64 / 100.0;
    let (kx, ky) = (deg("skewX", 85.0)?.tan(), deg("skewY", 85.0)?.tan());
    let (sin, cos) = deg("rotate", 3600.0)?.sin_cos();
    let dx = p.f32("dx", 0.0, -32768.0..=32768.0)? as f64;
    let dy = p.f32("dy", 0.0, -32768.0..=32768.0)? as f64;
    let ox = p.f32("originX", (bx + bw / 2.0) as f32, -32768.0..=32768.0)? as f64;
    let oy = p.f32("originY", (by + bh / 2.0) as f32, -32768.0..=32768.0)? as f64;
    Ok(Projection::affine([1.0, 0.0, 0.0, 1.0, -ox, -oy])
        .then(&Projection::affine([sx, 0.0, 0.0, sy, 0.0, 0.0]))
        .then(&Projection::affine([1.0, ky, kx, 1.0, 0.0, 0.0]))
        .then(&Projection::affine([cos, sin, -sin, cos, ox + dx, oy + dy])))
}

/// Applies a transform to a selection. The part outside of the canvas is lost.
pub fn transform(m: &Mask8, t: &Projection) -> Result<Mask8, String> {
    let k = &t.0;
    // A move by whole pixels keeps each value.
    if k[..2] == [1.0, 0.0] && k[3..5] == [0.0, 1.0] && k[6..] == [0.0, 0.0, 1.0] && k[2].fract() == 0.0 && k[5].fract() == 0.0 {
        return Ok(mask::shift(m, k[2] as i64, k[5] as i64, m.w, m.h));
    }
    let back = t.inverse().ok_or("The transform makes the selection flat. Use a scale that is not 0.")?;
    // The transform of the box gives the part of the canvas that can change.
    let Some((bx, by, bw, bh)) = mask::stats(m).bounds else { return Ok(m.clone_mask()) };
    let w = m.w as usize;
    let mut out = Mask8::new(m.w, m.h, 0);
    let (x0, y0) = (bx as f64 - 1.0, by as f64 - 1.0);
    let (x1, y1) = (x0 + bw as f64 + 2.0, y0 + bh as f64 + 2.0);
    out.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
            let Some((u, s)) = back.apply(px, py) else { continue };
            // The size of the pixel in the old selection gives the number of samples.
            let (Some(a), Some(b)) = (back.apply(px + 1.0, py), back.apply(px, py + 1.0)) else { continue };
            let size = (a.0 - u).hypot(a.1 - s).max((b.0 - u).hypot(b.1 - s));
            if u < x0 - size || s < y0 - size || u > x1 + size || s > y1 + size {
                continue;
            }
            let n = (size - 0.01).ceil().clamp(1.0, 16.0) as i32;
            let mut sum = 0.0;
            for j in 0..n {
                for i in 0..n {
                    let at = |i: i32| (i as f64 + 0.5) / n as f64 - 0.5;
                    if let Some((u, s)) = back.apply(px + at(i), py + at(j)) {
                        sum += cubic(m, u - 0.5, s - 0.5);
                    }
                }
            }
            *v = (sum / (n * n) as f64 + 0.5).clamp(0.0, 255.0) as u8;
        }
    });
    Ok(out)
}

/// Interpolates a value with the cubic kernel of Catmull and Rom. Pixels outside are 0.
fn cubic(m: &Mask8, x: f64, y: f64) -> f64 {
    let (ix, iy) = (x.floor(), y.floor());
    let weights = |t: f64| {
        let (t2, t3) = (t * t, t * t * t);
        [(-t3 + 2.0 * t2 - t) / 2.0, (3.0 * t3 - 5.0 * t2 + 2.0) / 2.0, (-3.0 * t3 + 4.0 * t2 + t) / 2.0, (t3 - t2) / 2.0]
    };
    let (wx, wy) = (weights(x - ix), weights(y - iy));
    let mut sum = 0.0;
    for (j, wy) in wy.iter().enumerate() {
        for (i, wx) in wx.iter().enumerate() {
            let (px, py) = (ix + i as f64 - 1.0, iy + j as f64 - 1.0);
            if px >= 0.0 && py >= 0.0 && px < m.w as f64 && py < m.h as f64 {
                sum += wx * wy * m.data[py as usize * m.w as usize + px as usize] as f64;
            }
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::outline::FillRule;
    use crate::studio5::select::shapes::{Frame, ellipse, polygon, rectangle};
    use serde_json::json;

    fn read(v: serde_json::Value, bounds: (u32, u32, u32, u32)) -> Result<Projection, String> {
        from_params(&Params(&v), bounds)
    }

    #[test]
    fn a_matrix_and_its_inverse_cancel() {
        let m = Projection([1.2, 0.3, 40.0, -0.2, 0.9, 7.0, 0.001, 0.002, 1.0]);
        let i = m.then(&m.inverse().expect("the matrix has an inverse"));
        for (a, b) in i.0.iter().zip(&Projection::IDENTITY.0) {
            assert!((a / i.0[8] - b).abs() < 1e-9);
        }
        assert!(Projection::affine([1.0, 2.0, 2.0, 4.0, 0.0, 0.0]).inverse().is_none());
    }

    #[test]
    fn a_quarter_turn_and_a_mirror_are_exact() {
        let m = rectangle(60, 60, Frame { x0: 10.0, y0: 20.0, x1: 40.0, y1: 30.0 });
        let t = read(json!({"rotate": 90, "originX": 30, "originY": 30}), (10, 20, 30, 10)).expect("valid");
        let turned = transform(&m, &t).expect("valid");
        assert_eq!(turned.data, rectangle(60, 60, Frame { x0: 30.0, y0: 10.0, x1: 40.0, y1: 40.0 }).data);
        let t = read(json!({"scaleX": -100, "originX": 30}), (10, 20, 30, 10)).expect("valid");
        let mirrored = transform(&m, &t).expect("valid");
        assert_eq!(mirrored.data, rectangle(60, 60, Frame { x0: 20.0, y0: 20.0, x1: 50.0, y1: 30.0 }).data);
    }

    #[test]
    fn scale_and_rotation_give_the_exact_area() {
        let m = ellipse(200, 200, Frame { x0: 60.0, y0: 60.0, x1: 140.0, y1: 140.0 });
        let area = mask::stats(&m).area();
        for (v, factor) in [
            (json!({"rotate": 33}), 1.0),
            (json!({"scaleX": 50, "scaleY": 50}), 0.25),
            (json!({"scaleX": 200, "scaleY": 75}), 1.5),
            (json!({"skewX": 20}), 1.0),
        ] {
            let t = read(v.clone(), (60, 60, 80, 80)).expect("valid");
            let got = mask::stats(&transform(&m, &t).expect("valid")).area();
            assert!((got - area * factor).abs() / (area * factor) < 0.01, "{v}: {got}");
        }
    }

    #[test]
    fn a_quad_maps_the_corners_of_the_bounds() {
        let m = rectangle(120, 120, Frame { x0: 30.0, y0: 30.0, x1: 90.0, y1: 90.0 });
        let quad = [[40, 20], [100, 35], [80, 100], [25, 75]];
        let t = read(json!({"quad": quad}), (30, 30, 60, 60)).expect("valid");
        let got = transform(&m, &t).expect("valid");
        let want = polygon(120, 120, &[quad.map(|p| (p[0] as f32, p[1] as f32)).to_vec()], FillRule::NonZero);
        let diff: f64 = got.data.iter().zip(&want.data).map(|(a, b)| a.abs_diff(*b) as f64 / 255.0).sum();
        assert!(diff < 45.0, "sum of the differences: {diff} pixels at an edge of 260 pixels");
        assert!(read(json!({"quad": [[0, 0], [1, 1], [2, 2], [3, 3]]}), (0, 0, 9, 9)).is_err());
        assert!(read(json!({"quad": [[0, 0], [1, 1], [2, 2]]}), (0, 0, 9, 9)).is_err());
        assert!(read(json!({"matrix": [1, 2, 3]}), (0, 0, 9, 9)).is_err());
        assert!(transform(&m, &read(json!({"scaleX": 0}), (30, 30, 60, 60)).expect("valid")).is_err());
    }
}
