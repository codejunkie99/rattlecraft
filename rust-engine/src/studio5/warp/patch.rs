//! Warp grids: connected bicubic Bezier patches, and the command `edit.warpCage`.
//!
//! A grid with `c` columns and `r` rows has `3c + 1` by `3r + 1` control points. The points
//! with both indexes divisible by 3 are on the surface. Each patch interpolates its corners,
//! and its edges are the cubic curves of the control points of the edge.

use serde_json::{Value, json};

use super::apply::{self, SelectionMode, Target};
use super::geom::{IRect, V2, point_from_json, v2};
use super::raster::{Mesh, Vertex, grid_triangles, with_border};
use super::sampler::Edge;
use super::styles::{STYLE_NAMES, StyleKind, WarpStyle};
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// The largest number of columns and of rows.
pub const MAX_SPLIT: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub struct WarpGrid {
    /// The corners of the box that the grid covers without a warp.
    pub lo: V2,
    pub hi: V2,
    /// The positions of the grid lines from 0 to 1, with both ends.
    us: Vec<f64>,
    vs: Vec<f64>,
    points: Vec<V2>,
}

fn bernstein(t: f64) -> [f64; 4] {
    let s = 1.0 - t;
    [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t]
}

fn check_lines(lines: &[f64], what: &str) -> Result<(), String> {
    let ok = lines.len() >= 2
        && lines.len() <= MAX_SPLIT + 1
        && lines[0] == 0.0
        && lines[lines.len() - 1] == 1.0
        && lines.windows(2).all(|w| w[1] - w[0] >= 1e-4);
    if ok { Ok(()) } else { Err(format!("`{what}` must contain up to {} rising values between 0 and 1", MAX_SPLIT - 1)) }
}

impl WarpGrid {
    /// A grid without a warp. `us` and `vs` are the positions of the lines, from 0 to 1.
    pub fn new(lo: V2, hi: V2, us: Vec<f64>, vs: Vec<f64>) -> Result<Self, String> {
        check_lines(&us, "splitsX")?;
        check_lines(&vs, "splitsY")?;
        if !(hi.x - lo.x > 0.0 && hi.y - lo.y > 0.0) || !lo.is_finite() || !hi.is_finite() {
            return Err("The warp grid needs an area with at least one pixel".into());
        }
        let line = |l: &[f64]| -> Vec<f64> {
            let mut out = vec![0.0];
            for w in l.windows(2) {
                out.extend([w[0] + (w[1] - w[0]) / 3.0, w[0] + (w[1] - w[0]) * 2.0 / 3.0, w[1]]);
            }
            out
        };
        let (x, y) = (line(&us), line(&vs));
        let points = y.iter().flat_map(|v| x.iter().map(move |u| v2(lo.x + (hi.x - lo.x) * u, lo.y + (hi.y - lo.y) * v))).collect();
        Ok(Self { lo, hi, us, vs, points })
    }

    pub fn uniform(lo: V2, hi: V2, columns: usize, rows: usize) -> Result<Self, String> {
        let line = |n: usize| (0..=n).map(|i| i as f64 / n.max(1) as f64).collect();
        Self::new(lo, hi, line(columns), line(rows))
    }

    /// The number of control points in one row and in one column.
    pub fn size(&self) -> (usize, usize) {
        ((self.us.len() - 1) * 3 + 1, (self.vs.len() - 1) * 3 + 1)
    }

    pub fn points(&self) -> &[V2] {
        &self.points
    }

    pub fn set_points(&mut self, points: Vec<V2>) -> Result<(), String> {
        let (nx, ny) = self.size();
        if points.len() != nx * ny {
            return Err(format!("This grid needs {} control points ({nx} x {ny}), but {} exist", nx * ny, points.len()));
        }
        self.points = points;
        Ok(())
    }

    /// Moves one control point. The handles around a point on the surface move with it.
    pub fn move_point(&mut self, column: usize, row: usize, to: V2) -> Result<(), String> {
        let (nx, ny) = self.size();
        if column >= nx || row >= ny {
            return Err(format!("The control point ({column}, {row}) does not exist"));
        }
        let d = to - self.points[row * nx + column];
        let near = |i: usize, n: usize| if column % 3 == 0 && row % 3 == 0 { (i.saturating_sub(1), (i + 1).min(n - 1)) } else { (i, i) };
        let ((x0, x1), (y0, y1)) = (near(column, nx), near(row, ny));
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.points[y * nx + x] += d;
            }
        }
        Ok(())
    }

    fn cell(lines: &[f64], t: f64) -> (usize, f64) {
        let i = lines[1..lines.len() - 1].partition_point(|l| *l <= t);
        (i, (t - lines[i]) / (lines[i + 1] - lines[i]))
    }

    /// The position for the parameters `u` and `v`, from 0 to 1.
    pub fn eval(&self, u: f64, v: f64) -> V2 {
        let ((i, s), (j, t)) = (Self::cell(&self.us, u), Self::cell(&self.vs, v));
        let (bu, bv) = (bernstein(s), bernstein(t));
        let nx = self.size().0;
        let mut p = v2(0.0, 0.0);
        for (r, bv) in bv.iter().enumerate() {
            for (c, bu) in bu.iter().enumerate() {
                p += self.points[(j * 3 + r) * nx + i * 3 + c] * (bu * bv);
            }
        }
        p
    }

    /// Adds a vertical grid line at `u`. The shape of the surface does not change.
    pub fn split_column(&mut self, u: f64) -> Result<(), String> {
        let mut us = self.us.clone();
        let (i, t) = Self::cell(&us, u);
        us.insert(i + 1, u);
        check_lines(&us, "splitsX")?;
        let nx = self.size().0;
        let mut points = Vec::with_capacity(self.points.len() / nx * (nx + 3));
        for row in self.points.chunks(nx) {
            let k = i * 3;
            points.extend_from_slice(&row[..=k]);
            points.extend(split_curve([row[k], row[k + 1], row[k + 2], row[k + 3]], t));
            points.extend_from_slice(&row[k + 3..]);
        }
        (self.us, self.points) = (us, points);
        Ok(())
    }

    /// Adds a horizontal grid line at `v`. The shape of the surface does not change.
    pub fn split_row(&mut self, v: f64) -> Result<(), String> {
        self.transpose();
        let out = self.split_column(v);
        self.transpose();
        out.map_err(|e| e.replace("splitsX", "splitsY"))
    }

    fn transpose(&mut self) {
        let (nx, ny) = self.size();
        self.points = (0..nx * ny).map(|k| self.points[(k % ny) * nx + k / ny]).collect();
        std::mem::swap(&mut self.us, &mut self.vs);
    }

    /// The grid that has the shape of a named style. Its handles can then be moved.
    pub fn from_style(lo: V2, hi: V2, style: &WarpStyle, columns: usize, rows: usize) -> Result<Self, String> {
        let mut g = Self::uniform(lo, hi, columns, rows)?;
        let size = hi - lo;
        let f = |u: f64, v: f64| style.map(lo, hi, v2(lo.x + size.x * u, lo.y + size.y * v));
        // The slope of a style can change at the edge of the box, so the derivative at an
        // edge uses only points inside.
        fn slope(f: &dyn Fn(f64) -> V2, t: f64) -> V2 {
            let e = 1e-3;
            if t < e {
                (f(t + e) * 4.0 - f(t) * 3.0 - f(t + 2.0 * e)) * (0.5 / e)
            } else if t > 1.0 - e {
                (f(t) * 3.0 - f(t - e) * 4.0 + f(t - 2.0 * e)) * (0.5 / e)
            } else {
                (f(t + e) - f(t - e)) * (0.5 / e)
            }
        }
        let du = |u: f64, v: f64| slope(&|u| f(u, v), u);
        let dv = |u: f64, v: f64| slope(&|v| f(u, v), v);
        let duv = |u: f64, v: f64| slope(&|v| du(u, v), v);
        let (nx, ny) = g.size();
        for y in 0..ny {
            for x in 0..nx {
                // Each control point belongs to the nearest corner and to the derivatives there.
                let near = |i: usize, n: usize| ((i + 1) / 3) as f64 / n as f64;
                let (u, v) = (near(x, columns), near(y, rows));
                let side = |i: usize, n: usize| [0.0, 1.0, -1.0][i % 3] / (3.0 * n as f64);
                let (a, b) = (side(x, columns), side(y, rows));
                g.points[y * nx + x] = f(u, v) + du(u, v) * a + dv(u, v) * b + duv(u, v) * (a * b);
            }
        }
        Ok(g)
    }

    /// The triangle mesh for the renderer.
    pub fn mesh(&self) -> Result<Mesh, String> {
        // Whole cells of the mesh for each patch, so that the grid lines stay exact.
        let lines = |l: &[f64], size: f64| -> Vec<f64> {
            let mut out = vec![0.0];
            for w in l.windows(2) {
                let n = ((w[1] - w[0]) * size / 8.0).ceil().clamp(12.0, 512.0) as usize;
                out.extend((1..=n).map(|i| w[0] + (w[1] - w[0]) * i as f64 / n as f64));
            }
            out
        };
        let (us, vs) = (lines(&self.us, self.hi.x - self.lo.x), lines(&self.vs, self.hi.y - self.lo.y));
        mesh_of(self.lo, self.hi, &us, &vs, |u, v| self.eval(u, v))
    }
}

/// Divides a cubic curve at `t`. The result has the five points between the two ends.
fn split_curve(p: [V2; 4], t: f64) -> [V2; 5] {
    let (a, b, c) = (p[0].lerp(p[1], t), p[1].lerp(p[2], t), p[2].lerp(p[3], t));
    let (d, e) = (a.lerp(b, t), b.lerp(c, t));
    [a, d, d.lerp(e, t), e, c]
}

fn mesh_of(lo: V2, hi: V2, us: &[f64], vs: &[f64], f: impl Fn(f64, f64) -> V2) -> Result<Mesh, String> {
    let size = hi - lo;
    let v: Vec<Vertex> =
        vs.iter().flat_map(|v| us.iter().map(|u| Vertex::new(v2(lo.x + size.x * u, lo.y + size.y * v), f(*u, *v))).collect::<Vec<_>>()).collect();
    let (v, nx, ny) = with_border(&v, us.len(), vs.len());
    Mesh::new(&v, &grid_triangles(nx, ny))
}

/// The mesh for a named style. It uses the exact function and no patches.
pub fn style_mesh(lo: V2, hi: V2, style: &WarpStyle) -> Result<Mesh, String> {
    let line = |s: f64| -> Vec<f64> {
        let n = (s / 6.0).ceil().clamp(48.0, 512.0) as usize;
        (0..=n).map(|i| i as f64 / n as f64).collect()
    };
    let size = hi - lo;
    mesh_of(lo, hi, &line(size.x), &line(size.y), |u, v| style.map(lo, hi, v2(lo.x + size.x * u, lo.y + size.y * v)))
}

/// The box around the visible pixels of the layer. With a selection it contains only the
/// selected pixels.
pub fn content_box(session: &StudioSession, t: &Target) -> Result<IRect, String> {
    let l = &session.doc.layers[t.index];
    let sel = Some(&session.doc.selection).filter(|_| session.doc.has_selection);
    let mut b = IRect::EMPTY;
    let w = t.rect.w() as usize;
    for (y, row) in l.pixels.data.chunks(w * 4).enumerate() {
        let dy = t.rect.y0 + y as i32;
        let seen = |x: &usize| {
            let dx = t.rect.x0 + *x as i32;
            row[*x * 4 + 3] > 0 && sel.is_none_or(|m| dx >= 0 && dy >= 0 && (dx as u32) < m.w && (dy as u32) < m.h && m.get(dx as u32, dy as u32) > 0)
        };
        if let (Some(a), Some(z)) = ((0..w).find(seen), (0..w).rev().find(seen)) {
            b = b.union(&IRect::new(t.rect.x0 + a as i32, dy, t.rect.x0 + z as i32 + 1, dy + 1));
        }
    }
    if b.is_empty() { Err("The area for the warp contains no visible pixels".into()) } else { Ok(b) }
}

/// The names of the choice `style` of `edit.warpCage`.
pub const STYLE_CHOICES: &[&str] = &[
    "arc",
    "arcLower",
    "arcUpper",
    "arch",
    "bulge",
    "shellLower",
    "shellUpper",
    "flag",
    "wave",
    "fish",
    "rise",
    "fisheye",
    "inflate",
    "squeeze",
    "twist",
    "custom",
];

/// Reads the style settings from JSON.
pub fn style_from_params(p: &Params, kind: StyleKind) -> Result<WarpStyle, String> {
    Ok(WarpStyle {
        kind,
        bend: p.f32("bend", 50.0, -100.0..=100.0)?,
        horizontal: p.f32("horizontal", 0.0, -100.0..=100.0)?,
        vertical: p.f32("vertical", 0.0, -100.0..=100.0)?,
        upright: match p.str_or("orientation", "horizontal")? {
            "horizontal" => false,
            "vertical" => true,
            _ => return Err("`orientation` must be horizontal or vertical".into()),
        },
    })
}

fn grid_from_params(p: &Params, lo: V2, hi: V2) -> Result<WarpGrid, String> {
    let lines = |key: &str, count: &str| -> Result<Vec<f64>, String> {
        let n = p.u32(count, 1, 1..=MAX_SPLIT as u32)?;
        let Some(list) = p.array(key)? else {
            return Ok((0..=n).map(|i| i as f64 / n as f64).collect());
        };
        let mut out = vec![0.0];
        for v in list {
            out.push(v.as_f64().ok_or_else(|| format!("`{key}` must contain numbers"))?);
        }
        out.push(1.0);
        Ok(out)
    };
    let mut g = WarpGrid::new(lo, hi, lines("splitsX", "columns")?, lines("splitsY", "rows")?)?;
    if let Some(list) = p.array("points")? {
        let mut points = Vec::with_capacity(list.len().min(20_000));
        for v in list {
            points.push(point_from_json(v, "Each value of `points`")?);
        }
        g.set_points(points)?;
    }
    for m in p.array("moves")?.unwrap_or(&[]) {
        let q = Params(m);
        let at = |k: &str| m.get(k).and_then(Value::as_f64).ok_or_else(|| format!("Each value of `moves` needs the number `{k}`"));
        let to = super::geom::checked_point(v2(at("x")?, at("y")?), "Each value of `moves`")?;
        if !q.has("column") || !q.has("row") {
            return Err("Each value of `moves` needs `column` and `row`".into());
        }
        g.move_point(q.u32("column", 0, 0..=100)? as usize, q.u32("row", 0, 0..=100)? as usize, to)?;
    }
    Ok(g)
}

/// The command `edit.warpCage`.
pub fn command(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    let custom = p.has("points") || p.has("moves");
    let name = p.str_or("style", if custom { "custom" } else { "arc" })?;
    let kind = StyleKind::from_name(name);
    if kind.is_none() && name != "custom" {
        return Err(format!("Unknown warp style `{name}`. Use custom or one of: {}", STYLE_NAMES.join(", ")));
    }
    if name == "custom" && !custom {
        return Err("Missing `points` or `moves`: the style custom needs control points".into());
    }
    if kind.is_some() && custom {
        return Err("Use `points` and `moves` only with the style custom".into());
    }
    let t = Target::find(session, true, p.bool("rasterize", false)?)?;
    let b = content_box(session, &t)?;
    let (lo, hi) = (b.corners()[0], b.corners()[2]);
    let mesh = match kind {
        Some(kind) => style_mesh(lo, hi, &style_from_params(&p, kind)?)?,
        None => grid_from_params(&p, lo, hi)?.mesh()?,
    };
    let link = p.bool("linkMask", true)?;
    let mut out = apply::apply(session, "Warp", &t, &mesh, Edge::Transparent, SelectionMode::Float, link)?;
    out["style"] = json!(name);
    out["bounds"] = json!([b.x0, b.y0, b.w(), b.h()]);
    out["triangles"] = json!(mesh.len());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    const LO: V2 = v2(10.0, 20.0);
    const HI: V2 = v2(110.0, 80.0);

    fn bent(columns: usize, rows: usize) -> WarpGrid {
        let mut g = WarpGrid::uniform(LO, HI, columns, rows).unwrap();
        let p = g.points().iter().enumerate().map(|(i, p)| *p + v2((i * 37 % 11) as f64 - 5.0, (i * 53 % 13) as f64 - 6.0)).collect();
        g.set_points(p).unwrap();
        g
    }

    #[test]
    fn patches_interpolate_the_corners_and_the_edges() {
        for (c, r) in [(1, 1), (3, 3), (4, 4), (5, 5), (2, 4)] {
            let g = bent(c, r);
            let nx = g.size().0;
            assert_eq!(g.size(), (3 * c + 1, 3 * r + 1));
            for j in 0..=r {
                for i in 0..=c {
                    let p = g.eval(i as f64 / c as f64, j as f64 / r as f64);
                    assert!((p - g.points()[j * 3 * nx + i * 3]).len() < 1e-9);
                }
            }
            // The upper edge is the cubic curve of its four points.
            let q = &g.points()[..4];
            for k in 0..=10 {
                let t = k as f64 / 10.0;
                let b = bernstein(t);
                let want = q[0] * b[0] + q[1] * b[1] + q[2] * b[2] + q[3] * b[3];
                assert!((g.eval(t / c as f64, 0.0) - want).len() < 1e-9);
            }
        }
    }

    #[test]
    fn a_split_keeps_the_shape() {
        let g = bent(2, 1);
        let mut s = g.clone();
        s.split_column(0.3).unwrap();
        s.split_row(0.77).unwrap();
        s.split_column(0.5 + 1e-3).unwrap();
        assert_eq!(s.size(), (13, 7));
        for i in 0..=20 {
            for j in 0..=20 {
                let (u, v) = (i as f64 / 20.0, j as f64 / 20.0);
                assert!((g.eval(u, v) - s.eval(u, v)).len() < 1e-9, "{u} {v}");
            }
        }
        assert!(s.split_column(0.3).is_err() && s.split_row(1.5).is_err() && s.split_column(f64::NAN).is_err());
        assert_eq!(s.size(), (13, 7), "a split with an error changes nothing");
    }

    #[test]
    fn a_grid_can_start_from_a_style() {
        for kind in StyleKind::ALL {
            let style = WarpStyle { horizontal: 10.0, ..WarpStyle::new(kind, 40.0) };
            let g = WarpGrid::from_style(LO, HI, &style, 5, 5).unwrap();
            let mut worst = 0.0f64;
            for i in 0..=30 {
                for j in 0..=30 {
                    let (u, v) = (i as f64 / 30.0, j as f64 / 30.0);
                    let want = style.map(LO, HI, v2(LO.x + 100.0 * u, LO.y + 60.0 * v));
                    worst = worst.max((g.eval(u, v) - want).len());
                }
            }
            assert!(worst < 0.8, "{}: {worst}", kind.name());
        }
    }

    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 200, 140, Rgba8::white());
        let mut l = crate::rt_core::doc::Layer::new_raster(0, b"x", 80, 50, Rgba8::new(200, 40, 10, 255));
        (l.offset_x, l.offset_y) = (60, 45);
        for y in 0..50 {
            for x in 0..80 {
                l.pixels.set_pixel(x, y, Rgba8::new((x * 3) as u8, (y * 5) as u8, 90, 255));
            }
        }
        s.doc.add_layer(l);
        s
    }

    #[test]
    fn the_command_bends_the_layer_and_grows_it() {
        for name in STYLE_NAMES {
            let mut s = session();
            let out = s.dispatch("edit.warpCage", &json!({"style": name, "bend": 60})).unwrap();
            let l = &s.doc.layers[1];
            assert_eq!(out["bounds"], json!([60, 45, 80, 50]));
            let (w, h) = (l.pixels.w, l.pixels.h);
            assert!(w >= 80 && h >= 50 && w < 260 && h < 260, "{name} {w} {h}");
            let opaque = l.pixels.data.chunks(4).filter(|p| p[3] == 255).count();
            assert!(opaque > 1500, "{name} {opaque}");
            assert_eq!(s.past.len(), 1);
            s.undo();
            assert_eq!((s.doc.layers[1].pixels.w, s.doc.layers[1].offset_x), (80, 60));
        }
        // No parameters: the default is an arc with a bend of 50.
        assert_eq!(session().dispatch("edit.warpCage", &json!({})).unwrap()["style"], json!("arc"));
    }

    #[test]
    fn a_grid_without_a_change_keeps_all_pixels() {
        let mut s = session();
        let before = s.doc.layers[1].pixels.data.clone();
        let grid = WarpGrid::uniform(v2(60.0, 45.0), v2(140.0, 95.0), 3, 3).unwrap();
        let points: Vec<Value> = grid.points().iter().map(|p| json!([p.x, p.y])).collect();
        s.dispatch("edit.warpCage", &json!({"columns": 3, "rows": 3, "points": points})).unwrap();
        assert_eq!(s.doc.layers[1].pixels.data, before);
        // The same grid moved by whole pixels moves the pixels without a loss.
        let points: Vec<Value> = grid.points().iter().map(|p| json!([p.x + 7.0, p.y - 3.0])).collect();
        s.dispatch("edit.warpCage", &json!({"columns": 3, "rows": 3, "points": points})).unwrap();
        let l = &s.doc.layers[1];
        assert_eq!((l.offset_x, l.offset_y, l.pixels.w, l.pixels.h), (60, 42, 87, 53));
        for y in 0..50 {
            for x in 0..80 {
                let p = l.pixels.get_pixel(x + 7, y);
                assert_eq!([p.r, p.g, p.b, p.a], before[(y * 80 + x) as usize * 4..][..4], "{x} {y}");
            }
        }
    }

    #[test]
    fn a_selection_floats_without_a_seam() {
        let mut s = session();
        s.dispatch("select.rect", &json!({"x": 80, "y": 50, "w": 30, "h": 30})).unwrap();
        for v in s.doc.selection.data.iter_mut().skip(200 * 60) {
            *v /= 2;
        }
        let before = s.doc.layers[1].pixels.data.clone();
        s.dispatch("edit.warpCage", &json!({"style": "arc", "bend": 0})).unwrap();
        let worst = s.doc.layers[1].pixels.data.iter().zip(&before).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst <= Some(2), "{worst:?}");
        s.dispatch("edit.warpCage", &json!({"moves": [{"column": 0, "row": 0, "x": 70, "y": 40}]})).unwrap();
        assert!(s.doc.selection.get(74, 45) > 200, "the selection moves with the pixels");
    }

    #[test]
    fn wrong_values_give_an_error_and_no_change() {
        let mut s = session();
        for v in [
            json!({"style": "ellipse"}),
            json!({"style": "custom"}),
            json!({"style": "arc", "points": []}),
            json!({"bend": 101}),
            json!({"orientation": "diagonal"}),
            json!({"points": [[1, 2]]}),
            json!({"moves": [{"column": 9, "row": 0, "x": 1, "y": 1}]}),
            json!({"moves": [{"column": 0, "x": 1, "y": 1}]}),
            json!({"moves": [{"column": 0, "row": 0, "x": 1e9, "y": 1}]}),
            json!({"splitsX": [0.6, 0.4], "moves": []}),
            json!({"columns": 0, "moves": []}),
        ] {
            assert!(s.dispatch("edit.warpCage", &v).is_err(), "{v}");
        }
        s.doc.layers[1].flags.locked_position = true;
        assert!(s.dispatch("edit.warpCage", &json!({})).is_err());
        s.doc.layers[1].flags.locked_position = false;
        s.doc.layers[1].pixels.data.fill(0);
        assert!(s.dispatch("edit.warpCage", &json!({})).unwrap_err().contains("no visible pixels"));
        assert!(s.past.is_empty());
    }
}
