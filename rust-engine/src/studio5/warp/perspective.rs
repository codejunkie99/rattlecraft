//! Perspective warp: quads with common edges, and the command `edit.perspectiveWarp`.
//!
//! One quad gives the exact projective map. Two quads with a common edge must agree on this
//! edge, but two independent projective maps agree only at its ends: between the ends the
//! points move at a different speed. The speed depends on the ratio of the weights at the
//! two ends. So the quads get common weights for common corners (least squares), and each
//! quad uses the rational bilinear map with these weights. For one quad the weights do not
//! change, and the rational bilinear map is then the projective map.

use serde_json::{Value, json};

use super::apply::{self, SelectionMode, Target};
use super::geom::{IRect, Mat3, V2, checked_point, point_from_json, v2};
use super::raster::{Mesh, Vertex, grid_triangles, with_border};
use super::sampler::Edge;
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// One quad. The corners have the order top left, top right, bottom right, bottom left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub src: [V2; 4],
    pub dst: [V2; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Straighten {
    None,
    /// The left and right sides become vertical.
    Vertical,
    /// The upper and lower sides become horizontal.
    Horizontal,
    Both,
}

pub const STRAIGHTEN: &[&str] = &["none", "vertical", "horizontal", "both"];
pub const MAX_QUADS: usize = 256;
/// Corners with a smaller distance are one common corner.
const WELD: f64 = 0.5;

/// The projective map from the unit square to a quad. The square has the corners (0, 0),
/// (1, 0), (1, 1) and (0, 1).
pub fn square_to_quad(q: &[V2; 4]) -> Option<Mat3> {
    let s = q[0] - q[1] + q[2] - q[3];
    let (d1, d2) = (q[1] - q[2], q[3] - q[2]);
    let det = d1.cross(d2);
    if det.abs() < 1e-12 || !det.is_finite() {
        return None;
    }
    let (g, h) = (s.cross(d2) / det, d1.cross(s) / det);
    let (a, b) = (q[1] - q[0] + q[1] * g, q[3] - q[0] + q[3] * h);
    Some(Mat3([a.x, b.x, q[0].x, a.y, b.y, q[0].y, g, h, 1.0]))
}

/// The projective map that moves the corners `src` to the corners `dst`.
pub fn homography(src: &[V2; 4], dst: &[V2; 4]) -> Option<Mat3> {
    Some(square_to_quad(dst)?.mul(&square_to_quad(src)?.inverse()?))
}

/// True for a convex quad with the corners in clockwise order on the screen.
fn is_convex(q: &[V2; 4]) -> bool {
    let size = q.iter().map(|p| (*p - q[0]).len()).fold(0.0, f64::max);
    (0..4).all(|i| (q[(i + 1) % 4] - q[i]).cross(q[(i + 2) % 4] - q[(i + 1) % 4]) > 1e-6 * size * size)
}

/// Quads with the numbers of their common corners.
pub struct Layout {
    pub quads: Vec<Quad>,
    /// The number of the corner for each quad corner.
    ids: Vec<[usize; 4]>,
    corners: usize,
}

impl Layout {
    /// Finds common corners and checks the shape of all quads.
    pub fn new(mut quads: Vec<Quad>) -> Result<Layout, String> {
        if quads.is_empty() || quads.len() > MAX_QUADS {
            return Err(format!("The perspective warp needs 1 to {MAX_QUADS} quads"));
        }
        let mut known: Vec<(V2, V2)> = Vec::new();
        let mut ids = Vec::new();
        for (n, q) in quads.iter_mut().enumerate() {
            let mut id = [0; 4];
            for k in 0..4 {
                id[k] = match known.iter().position(|c| (c.0 - q.src[k]).len() < WELD) {
                    Some(i) => {
                        if (known[i].1 - q.dst[k]).len() > WELD {
                            return Err(format!("Quad {} has a common corner with another quad, but `dst` is different there", n + 1));
                        }
                        i
                    }
                    None => {
                        known.push((q.src[k], q.dst[k]));
                        known.len() - 1
                    }
                };
                (q.src[k], q.dst[k]) = known[id[k]];
            }
            ids.push(id);
        }
        let out = Layout { quads, ids, corners: known.len() };
        out.check()?;
        Ok(out)
    }

    fn check(&self) -> Result<(), String> {
        for (n, q) in self.quads.iter().enumerate() {
            for (corners, name) in [(&q.src, "src"), (&q.dst, "dst")] {
                if !is_convex(corners) {
                    return Err(format!(
                        "`{name}` of quad {} must be convex, with the corners in the order top left, top right, bottom right, bottom left",
                        n + 1
                    ));
                }
            }
        }
        Ok(())
    }

    /// Makes sides vertical or horizontal in the result. Sides that are connected in one line
    /// stay connected.
    pub fn straighten(&mut self, mode: Straighten) -> Result<(), String> {
        let sides: &[([usize; 2], bool)] = &[([0, 3], true), ([1, 2], true), ([0, 1], false), ([3, 2], false)];
        for vertical in [true, false] {
            let on = match mode {
                Straighten::None => false,
                Straighten::Both => true,
                Straighten::Vertical => vertical,
                Straighten::Horizontal => !vertical,
            };
            if !on {
                continue;
            }
            // Corners that a chain of such sides connects form one group.
            let mut group: Vec<usize> = (0..self.corners).collect();
            fn root(g: &mut [usize], mut i: usize) -> usize {
                while g[i] != i {
                    g[i] = g[g[i]];
                    i = g[i];
                }
                i
            }
            for id in &self.ids {
                for (s, v) in sides {
                    if *v == vertical {
                        let (a, b) = (root(&mut group, id[s[0]]), root(&mut group, id[s[1]]));
                        group[a] = b;
                    }
                }
            }
            let mut sum = vec![(0.0, 0usize); self.corners];
            let mut seen = vec![false; self.corners];
            for (q, id) in self.quads.iter().zip(&self.ids) {
                for k in 0..4 {
                    if !std::mem::replace(&mut seen[id[k]], true) {
                        let r = root(&mut group, id[k]);
                        sum[r].0 += if vertical { q.dst[k].x } else { q.dst[k].y };
                        sum[r].1 += 1;
                    }
                }
            }
            for (q, id) in self.quads.iter_mut().zip(&self.ids) {
                for k in 0..4 {
                    let (s, n) = sum[root(&mut group, id[k])];
                    let mean = s / n.max(1) as f64;
                    if vertical {
                        q.dst[k].x = mean;
                    } else {
                        q.dst[k].y = mean;
                    }
                }
            }
        }
        self.check()
    }

    /// The maps of all quads, with common weights on common corners.
    pub fn maps(&self) -> Result<Vec<QuadMap>, String> {
        let bad = || "A quad is too small or too narrow for a projective map".to_string();
        let mut parts = Vec::new();
        for q in &self.quads {
            let (s, d) = (square_to_quad(&q.src).ok_or_else(bad)?, square_to_quad(&q.dst).ok_or_else(bad)?);
            let square = [v2(0.0, 0.0), v2(1.0, 0.0), v2(1.0, 1.0), v2(0.0, 1.0)];
            let (ws, wd) = (square.map(|p| s.apply_h(p).2), square.map(|p| d.apply_h(p).2));
            if ws.iter().chain(&wd).any(|w| !(*w > 1e-9)) {
                return Err(bad());
            }
            let log: [f64; 4] = std::array::from_fn(|k| (wd[k] / ws[k]).ln());
            parts.push((s, s.inverse().ok_or_else(bad)?, ws, log));
        }
        // Least squares for one value at each corner and one free constant for each quad.
        // The two steps alternate, and the constant of the first quad has no effect.
        let mut value = vec![0.0; self.corners];
        let mut shift = vec![0.0; parts.len()];
        for _ in 0..400 {
            let mut sum = vec![(0.0, 0.0); self.corners];
            for ((id, part), c) in self.ids.iter().zip(&parts).zip(&shift) {
                for k in 0..4 {
                    sum[id[k]].0 += part.3[k] + c;
                    sum[id[k]].1 += 1.0;
                }
            }
            for (v, (s, n)) in value.iter_mut().zip(&sum) {
                *v = s / f64::max(*n, 1.0);
            }
            let mut change = 0.0f64;
            for ((id, part), c) in self.ids.iter().zip(&parts).zip(shift.iter_mut()) {
                let new = (0..4).map(|k| value[id[k]] - part.3[k]).sum::<f64>() * 0.25;
                change = change.max((new - *c).abs());
                *c = new;
            }
            if change < 1e-13 {
                break;
            }
        }
        Ok(self
            .quads
            .iter()
            .zip(&self.ids)
            .zip(parts)
            .zip(shift)
            .map(|(((q, id), (from_square, to_square, ws, _)), c)| QuadMap {
                quad: *q,
                from_square,
                to_square,
                ws,
                wd: std::array::from_fn(|k| ws[k] * (value[id[k]] - c).exp()),
            })
            .collect())
    }
}

/// The map of one quad.
pub struct QuadMap {
    quad: Quad,
    from_square: Mat3,
    to_square: Mat3,
    ws: [f64; 4],
    wd: [f64; 4],
}

impl QuadMap {
    /// The source position, the destination position and the weight for the renderer, for a
    /// position in the unit square.
    fn at(&self, s: f64, t: f64) -> Vertex {
        let b = [(1.0 - s) * (1.0 - t), s * (1.0 - t), s * t, (1.0 - s) * t];
        let (mut dst, mut w, mut ws) = (v2(0.0, 0.0), 0.0, 0.0);
        for k in 0..4 {
            dst += self.quad.dst[k] * (b[k] * self.wd[k]);
            w += b[k] * self.wd[k];
            ws += b[k] * self.ws[k];
        }
        Vertex { src: self.from_square.apply(v2(s, t)), dst: dst * (1.0 / w), weight: ws / w, depth: 0.0 }
    }

    /// Maps a source position inside the quad.
    pub fn apply(&self, p: V2) -> V2 {
        let q = self.to_square.apply(p);
        self.at(q.x.clamp(0.0, 1.0), q.y.clamp(0.0, 1.0)).dst
    }

    fn contains(&self, p: V2) -> bool {
        let q = &self.quad.src;
        (0..4).all(|i| (q[(i + 1) % 4] - q[i]).cross(p - q[i]) >= 0.0)
    }

    /// The nearest point of the quad to a position outside.
    fn nearest(&self, p: V2) -> V2 {
        let q = &self.quad.src;
        (0..4)
            .map(|i| {
                let (a, d) = (q[i], q[(i + 1) % 4] - q[i]);
                a + d * ((p - a).dot(d) / d.dot(d).max(1e-12)).clamp(0.0, 1.0)
            })
            .min_by(|a, b| (*a - p).len().total_cmp(&(*b - p).len()))
            .unwrap_or(p)
    }
}

/// Makes the mesh for a layer. One quad gives its projective map for the complete layer.
/// For more quads the area outside follows the nearest quads.
pub fn mesh(layout: &Layout, rect: &IRect) -> Result<Mesh, String> {
    let c = rect.corners();
    let size = c[2] - c[0];
    if layout.quads.len() == 1 {
        let q = &layout.quads[0];
        let h = homography(&q.src, &q.dst).ok_or("The quad has no projective map")?;
        const N: usize = 33;
        let v: Vec<Vertex> = (0..N * N)
            .map(|k| {
                let p = c[0] + v2(size.x * (k % N) as f64, size.y * (k / N) as f64) * (1.0 / (N - 1) as f64);
                let w = h.apply_h(p).2;
                // Points at or behind the horizon have no position. The renderer ignores them.
                Vertex { src: p, dst: h.apply(p), weight: if w > 1e-6 { 1.0 / w } else { 0.0 }, depth: 0.0 }
            })
            .collect();
        let (v, nx, ny) = with_border(&v, N, N);
        return Mesh::new(&v, &grid_triangles(nx, ny));
    }
    let maps = layout.maps()?;
    let cells = |s: f64| (s / 8.0).ceil().clamp(16.0, 256.0) as usize + 1;
    let (nx, ny) = (cells(size.x), cells(size.y));
    let v: Vec<Vertex> = (0..nx * ny)
        .map(|k| {
            let p = c[0] + v2(size.x * (k % nx) as f64 / (nx - 1) as f64, size.y * (k / nx) as f64 / (ny - 1) as f64);
            Vertex { depth: -1.0, ..Vertex::new(p, outside(&maps, p)) }
        })
        .collect();
    let (mut v, nx, ny) = with_border(&v, nx, ny);
    let mut triangles = grid_triangles(nx, ny);
    // The exact quads lie above the approximate grid.
    const N: usize = 33;
    for m in &maps {
        let base = v.len() as u32;
        v.extend((0..N * N).map(|k| m.at((k % N) as f64 / (N - 1) as f64, (k / N) as f64 / (N - 1) as f64)));
        triangles.extend(grid_triangles(N, N).iter().map(|t| t.map(|i| i + base)));
    }
    Mesh::new(&v, &triangles)
}

/// The destination of any position for a layout with several quads.
fn outside(maps: &[QuadMap], p: V2) -> V2 {
    if let Some(m) = maps.iter().find(|m| m.contains(p)) {
        return m.apply(p);
    }
    let (mut sum, mut weight) = (v2(0.0, 0.0), 0.0);
    for m in maps {
        let n = m.nearest(p);
        let w = 1.0 / ((n - p).dot(n - p) + 1e-9);
        sum += (m.apply(n) - n) * w;
        weight += w;
    }
    p + sum * (1.0 / weight)
}

fn quad_points(v: Option<&Value>, what: &str) -> Result<[V2; 4], String> {
    let list = v.and_then(Value::as_array).filter(|a| a.len() == 4).ok_or_else(|| format!("{what} must be a list of 4 points [x, y]"))?;
    let mut out = [v2(0.0, 0.0); 4];
    for (o, p) in out.iter_mut().zip(list) {
        *o = point_from_json(p, what)?;
    }
    Ok(out)
}

fn layout_from_params(p: &Params, canvas: &IRect) -> Result<Layout, String> {
    if let Some(v) = p.get("corners") {
        // The old form: the destination of the corners of the document, from 0 to 1.
        let k = quad_points(Some(v), "`corners`")?;
        let size = canvas.corners()[2];
        let mut dst = [v2(0.0, 0.0); 4];
        for (d, k) in dst.iter_mut().zip(k) {
            *d = checked_point(v2(k.x * size.x, k.y * size.y), "`corners`")?;
        }
        return Layout::new(vec![Quad { src: canvas.corners(), dst }]);
    }
    let list = p.array("quads")?.ok_or("Missing `quads`: a list of {src, dst} with 4 points each. `corners` can replace it.")?;
    let mut quads = Vec::new();
    for v in list.iter().take(MAX_QUADS + 1) {
        let src = quad_points(v.get("src"), "`src` of each quad")?;
        let dst = if v.get("dst").is_some() { quad_points(v.get("dst"), "`dst` of each quad")? } else { src };
        quads.push(Quad { src, dst });
    }
    Layout::new(quads)
}

/// The command `edit.perspectiveWarp`.
pub fn command(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    let mode = match p.str_or("straighten", "none")? {
        "none" => Straighten::None,
        "vertical" => Straighten::Vertical,
        "horizontal" => Straighten::Horizontal,
        "both" => Straighten::Both,
        _ => return Err("`straighten` must be none, vertical, horizontal or both".into()),
    };
    let t = Target::find(session, true, p.bool("rasterize", false)?)?;
    let mut layout = layout_from_params(&p, &t.canvas)?;
    layout.straighten(mode)?;
    let mesh = mesh(&layout, &t.rect)?;
    let link = p.bool("linkMask", true)?;
    let mut out = apply::apply(session, "Perspective Warp", &t, &mesh, Edge::Transparent, SelectionMode::Float, link)?;
    let list = |q: &[V2; 4]| q.iter().map(|p| json!([p.x, p.y])).collect::<Vec<_>>();
    out["quads"] = layout.quads.iter().map(|q| json!({"src": list(&q.src), "dst": list(&q.dst)})).collect();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::apply::Warp;
    use super::super::sampler::Rgba8Texture;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::raster::Surface;

    fn q(p: [(f64, f64); 4]) -> [V2; 4] {
        p.map(|p| v2(p.0, p.1))
    }

    /// Two walls of a building with a common edge in the center.
    fn walls() -> Vec<Quad> {
        vec![
            Quad {
                src: q([(20.0, 40.0), (100.0, 10.0), (100.0, 150.0), (20.0, 120.0)]),
                dst: q([(20.0, 20.0), (100.0, 10.0), (104.0, 150.0), (20.0, 140.0)]),
            },
            Quad {
                src: q([(100.0, 10.0), (190.0, 50.0), (190.0, 110.0), (100.0, 150.0)]),
                dst: q([(100.0, 10.0), (190.0, 15.0), (185.0, 145.0), (104.0, 150.0)]),
            },
        ]
    }

    #[test]
    fn a_homography_maps_the_corners() {
        let (a, b) = (q([(3.0, 5.0), (90.0, 0.0), (120.0, 80.0), (-4.0, 70.0)]), q([(0.0, 0.0), (50.0, 9.0), (60.0, 66.0), (4.0, 50.0)]));
        let h = homography(&a, &b).unwrap();
        for k in 0..4 {
            assert!((h.apply(a[k]) - b[k]).len() < 1e-9);
        }
        assert!(square_to_quad(&[v2(1.0, 1.0); 4]).is_none());
    }

    #[test]
    fn one_quad_is_equal_to_the_homography() {
        let quad = Quad {
            src: q([(20.0, 30.0), (160.0, 10.0), (180.0, 130.0), (10.0, 110.0)]),
            dst: q([(40.0, 20.0), (150.0, 35.0), (170.0, 120.0), (5.0, 140.0)]),
        };
        let h = homography(&quad.src, &quad.dst).unwrap();
        let layout = Layout::new(vec![quad]).unwrap();
        let m = &layout.maps().unwrap()[0];
        for p in [v2(60.0, 60.0), v2(100.0, 40.0), v2(150.0, 100.0)] {
            assert!((m.apply(p) - h.apply(p)).len() < 1e-9);
        }
        // The rendered pixels are the pixels of the projective map with the same filter.
        let mut s = Surface::blank(200, 150);
        for y in 0..150 {
            for x in 0..200 {
                s.set_pixel(x, y, Rgba8::new((x + 20) as u8, (y + 60) as u8, 128, 255));
            }
        }
        let rect = IRect::new(0, 0, 200, 150);
        let tex = Rgba8Texture::new(&s, 0, 0, Edge::Transparent);
        let out = mesh(&layout, &rect).unwrap().render(&tex, rect);
        let inv = h.inverse().unwrap();
        let mut checked = 0;
        for y in 0..150 {
            for x in 0..200 {
                let p = inv.apply(v2(x as f64 + 0.5, y as f64 + 0.5));
                if p.x > 3.0 && p.y > 3.0 && p.x < 197.0 && p.y < 147.0 {
                    let c = out.get(x, y);
                    assert!(
                        (c[0] as f64 - (p.x - 0.5 + 20.0)).abs() <= 0.51 && (c[1] as f64 - (p.y - 0.5 + 60.0)).abs() <= 0.51,
                        "{x} {y} {c:?} {p:?}"
                    );
                    assert_eq!(c[3], 255);
                    checked += 1;
                }
            }
        }
        assert!(checked > 15_000, "{checked}");
    }

    #[test]
    fn two_quads_agree_on_the_common_edge() {
        let skewed = vec![
            Quad {
                src: q([(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]),
                dst: q([(20.0, 30.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]),
            },
            Quad {
                src: q([(100.0, 0.0), (200.0, 0.0), (200.0, 100.0), (100.0, 100.0)]),
                dst: q([(100.0, 0.0), (180.0, 20.0), (200.0, 100.0), (100.0, 100.0)]),
            },
        ];
        // Without common weights the two projective maps differ between the corners.
        let p = v2(100.0, 50.0);
        let (a, b) = (homography(&skewed[0].src, &skewed[0].dst).unwrap(), homography(&skewed[1].src, &skewed[1].dst).unwrap());
        assert!((a.apply(p) - b.apply(p)).len() > 0.5);
        for (quads, from, to) in [(walls(), v2(100.0, 10.0), v2(100.0, 150.0)), (skewed, v2(100.0, 0.0), v2(100.0, 100.0))] {
            let m = Layout::new(quads).unwrap().maps().unwrap();
            for i in 0..=20 {
                let p = from.lerp(to, i as f64 / 20.0);
                assert!((m[0].apply(p) - m[1].apply(p)).len() < 1e-9, "{p:?}");
            }
        }
        let layout = Layout::new(walls()).unwrap();
        // The result has no hole and no seam.
        let s = Surface::new(200, 160, Rgba8::new(10, 200, 90, 255));
        let rect = IRect::new(0, 0, 200, 160);
        let out = mesh(&layout, &rect).unwrap().render(&Rgba8Texture::new(&s, 0, 0, Edge::Transparent), rect);
        for y in 22..138 {
            for x in 22..182 {
                assert_eq!(out.get(x, y), [10, 200, 90, 255], "{x} {y}");
            }
        }
    }

    #[test]
    fn straighten_makes_common_sides_vertical_and_horizontal() {
        let tilted = |mode| {
            let mut l = Layout::new(walls()).unwrap();
            l.straighten(mode).unwrap();
            l.quads
        };
        let v = tilted(Straighten::Vertical);
        assert_eq!((v[0].dst[1].x, v[0].dst[2].x, v[1].dst[0].x), (102.0, 102.0, 102.0));
        assert_eq!(v[0].dst[1].y, 10.0);
        let b = tilted(Straighten::Both);
        assert!(b[0].dst[0].y == b[0].dst[1].y && b[0].dst[1].y == b[1].dst[1].y && b[1].dst[1].x == b[1].dst[2].x);
        assert_eq!(tilted(Straighten::None), walls());
        let h = tilted(Straighten::Horizontal);
        assert!(h[0].dst[3].y == h[1].dst[2].y && h[0].dst[2].x == 104.0);
    }

    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 200, 160, Rgba8::white());
        for y in 0..160 {
            for x in 0..200 {
                s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(x as u8, y as u8, 60, 255));
            }
        }
        s
    }

    #[test]
    fn the_command_accepts_the_old_and_the_new_form() {
        let mut s = session();
        let before = s.doc.layers[0].pixels.data.clone();
        s.dispatch("edit.perspectiveWarp", &json!({"corners": [[0, 0], [1, 0], [1, 1], [0, 1]]})).unwrap();
        assert_eq!(s.doc.layers[0].pixels.data, before);
        s.dispatch("edit.perspectiveWarp", &json!({"corners": [[0.1, 0.1], [0.9, 0.0], [1, 1], [0, 0.9]]})).unwrap();
        assert_eq!(s.doc.layers[0].pixels.get_pixel(2, 2).a, 0);
        let quads: Vec<Value> = walls().iter().map(|w| json!({"src": w.src.map(|p| [p.x, p.y]), "dst": w.dst.map(|p| [p.x, p.y])})).collect();
        let out = s.dispatch("edit.perspectiveWarp", &json!({"quads": quads, "straighten": "both"})).unwrap();
        assert_eq!(out["quads"].as_array().unwrap().len(), 2);
        assert_eq!(s.past.len(), 3);
        // A strong perspective with a horizon inside the layer gives no panic.
        let steep = json!({"quads": [{"src": [[90, 80], [110, 80], [130, 150], [70, 150]], "dst": [[70, 80], [130, 80], [130, 150], [70, 150]]}]});
        s.dispatch("edit.perspectiveWarp", &steep).unwrap();
    }

    #[test]
    fn wrong_quads_give_an_error_and_no_change() {
        let mut s = session();
        let ok = json!([[10, 10], [50, 10], [50, 50], [10, 50]]);
        for v in [
            json!({}),
            json!({"quads": []}),
            json!({"quads": [{"dst": ok}]}),
            json!({"quads": [{"src": [[10, 10], [50, 10], [50, 50]]}]}),
            json!({"quads": [{"src": [[10, 10], [50, 50], [50, 10], [10, 50]]}]}),
            json!({"quads": [{"src": ok, "dst": [[10, 10], [10, 10], [10, 10], [10, 10]]}]}),
            json!({"quads": [{"src": ok}, {"src": ok, "dst": [[0, 0], [50, 10], [50, 50], [10, 50]]}]}),
            json!({"quads": [{"src": ok}], "straighten": "all"}),
            json!({"corners": [[0, 0], [1, 0]]}),
            json!({"corners": [[0, 0], [1, 0], [1e9, 1], [0, 1]]}),
        ] {
            assert!(s.dispatch("edit.perspectiveWarp", &v).is_err(), "{v}");
        }
        assert!(s.dispatch("edit.perspectiveWarp", &json!({})).unwrap_err().contains("`quads`"));
        assert!(s.past.is_empty());
    }
}
