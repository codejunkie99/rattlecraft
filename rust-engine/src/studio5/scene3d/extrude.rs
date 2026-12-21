//! Extrusion of outlines to solids, with a bevel on the front and the back.
//!
//! The outline is cleaned first, so overlapping contours form one solid. The bevel moves the
//! contour inward. Neighbors that meet on the way become one point (the "edge events" of a
//! straight skeleton). If two distant parts of the contour would meet, the bevel stops there.

use std::collections::HashMap;

use crate::rt_core::color::Rgba8;
use crate::studio5::outline::{FillRule, Outline};
use crate::text_engine::{TextAlign, TypeFont, TypeLayerSpec};

use super::math::{Vec2, Vec3, vec2, vec3};
use super::mesh::{Corner, FaceSet, Mesh};
use super::triangulate::{P2, Region, clean_regions, point_in_ring, ring_area};

pub const BEVEL_SHAPES: &[&str] = &["round", "chamfer", "cove", "step"];
/// The slots of an extruded mesh, in order.
pub const SLOTS: [&str; 5] = ["Front", "Front Bevel", "Side", "Back Bevel", "Back"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtrudeParams {
    /// Complete thickness, in units of the outline.
    pub depth: f32,
    /// Width of the bevel, in units of the outline.
    pub bevel: f32,
    /// Length of the bevel along the depth.
    pub bevel_depth: f32,
    pub bevel_shape: usize,
    pub bevel_steps: u32,
    pub back_bevel: bool,
    /// Contour corners with a larger angle stay sharp.
    pub crease_deg: f32,
}

impl Default for ExtrudeParams {
    fn default() -> Self {
        ExtrudeParams { depth: 1.0, bevel: 0.0, bevel_depth: 0.0, bevel_shape: 0, bevel_steps: 6, back_bevel: true, crease_deg: 35.0 }
    }
}

pub struct Extruded {
    pub mesh: Mesh,
    /// The bevel width that the outline allows. It is at most the requested width.
    pub bevel: f32,
}

/// Height profile of a bevel: `(inset, rise, inset part of the normal, rise part of the normal)`.
/// Inset and rise go from 0 at the side wall to 1 at the cap.
fn bevel_profile(shape: usize, steps: u32) -> Vec<(f64, f64)> {
    let n = steps.clamp(1, 32);
    let quarter = |k: u32| (k as f64 / n as f64 * std::f64::consts::FRAC_PI_2).sin_cos();
    match shape {
        0 => (0..=n)
            .map(|k| {
                let (s, c) = quarter(k);
                (1.0 - c, s)
            })
            .collect(),
        2 => (0..=n)
            .map(|k| {
                let (s, c) = quarter(k);
                (s, 1.0 - c)
            })
            .collect(),
        3 => vec![(0.0, 0.0), (0.0, 0.5), (0.5, 0.5), (0.5, 1.0), (1.0, 1.0)],
        _ => vec![(0.0, 0.0), (1.0, 1.0)],
    }
    .into_iter()
    .map(|(i, r)| (round9(i), round9(r)))
    .collect()
}

/// Removes the rounding noise of the sine, so that the ends of the profile are exact.
fn round9(v: f64) -> f64 {
    (v * 1e9).round() / 1e9
}

/// A contour that moves inward. All original points keep their index.
struct Wave {
    p: Vec<P2>,
    prev: Vec<usize>,
    next: Vec<usize>,
    alive: Vec<bool>,
    /// The point that an original point became a part of.
    rep: Vec<usize>,
    count: usize,
}

impl Wave {
    fn new(ring: &[P2]) -> Wave {
        let n = ring.len();
        Wave {
            p: ring.to_vec(),
            prev: (0..n).map(|i| (i + n - 1) % n).collect(),
            next: (0..n).map(|i| (i + 1) % n).collect(),
            alive: vec![true; n],
            rep: (0..n).collect(),
            count: n,
        }
    }

    fn dir(&self, i: usize) -> P2 {
        let (a, b) = (self.p[i], self.p[self.next[i]]);
        let l = (b[0] - a[0]).hypot(b[1] - a[1]);
        if l > 0.0 { [(b[0] - a[0]) / l, (b[1] - a[1]) / l] } else { [0.0, 0.0] }
    }

    /// Moves the contour by `dist`. Returns false if the contour disappears.
    fn advance(&mut self, dist: f64, edge_dirs: &mut [P2]) -> bool {
        let mut left = dist;
        while left > 0.0 {
            if self.count < 3 {
                return false;
            }
            // The speed of a point for one unit of inset, from its two edges.
            let mut speed = vec![[0.0f64; 2]; self.p.len()];
            for i in 0..self.p.len() {
                if !self.alive[i] {
                    continue;
                }
                let (d1, d2) = (edge_dirs[self.prev[i]], edge_dirs[i]);
                let (n1, n2) = ([-d1[1], d1[0]], [-d2[1], d2[0]]);
                let k = 1.0 / (1.0 + n1[0] * n2[0] + n1[1] * n2[1]).max(0.02);
                speed[i] = [(n1[0] + n2[0]) * k, (n1[1] + n2[1]) * k];
            }
            // The first edge whose length becomes zero.
            let mut step = left;
            let mut events: Vec<(f64, usize)> = Vec::new();
            for i in 0..self.p.len() {
                if !self.alive[i] {
                    continue;
                }
                let j = self.next[i];
                let d = edge_dirs[i];
                let len = (self.p[j][0] - self.p[i][0]) * d[0] + (self.p[j][1] - self.p[i][1]) * d[1];
                let rate = (speed[j][0] - speed[i][0]) * d[0] + (speed[j][1] - speed[i][1]) * d[1];
                if rate < -1e-12 {
                    let t = (len / -rate).max(0.0);
                    events.push((t, i));
                    step = step.min(t);
                }
            }
            for i in 0..self.p.len() {
                if self.alive[i] {
                    self.p[i][0] += speed[i][0] * step;
                    self.p[i][1] += speed[i][1] * step;
                }
            }
            left -= step;
            let limit = step + 1e-9 * (dist + 1e-9);
            for (t, i) in events {
                if t > limit || !self.alive[i] || self.count <= 2 {
                    continue;
                }
                // The end of the edge joins its start. The start keeps its place in the ring.
                let j = self.next[i];
                if j == i {
                    continue;
                }
                self.rep[j] = i;
                self.alive[j] = false;
                let k = self.next[j];
                self.next[i] = k;
                self.prev[k] = i;
                edge_dirs[i] = edge_dirs[j];
                self.count -= 1;
            }
        }
        self.count >= 3
    }

    fn find(&self, mut i: usize) -> usize {
        while self.rep[i] != i {
            i = self.rep[i];
        }
        i
    }

    /// The ring with the points that still exist.
    fn ring(&self) -> Vec<P2> {
        (0..self.p.len()).filter(|&i| self.alive[i]).map(|i| self.p[i]).collect()
    }
}

/// The positions of all contour points of a region for a list of insets that grow. `None` means
/// that the contour disappears or crosses itself.
fn inset(region: &Region, dists: &[f64]) -> Option<Vec<Vec<Vec<P2>>>> {
    let mut waves: Vec<Wave> = region.rings().map(|r| Wave::new(r)).collect();
    let mut dirs: Vec<Vec<P2>> = waves.iter().map(|w| (0..w.p.len()).map(|i| w.dir(i)).collect()).collect();
    let signs: Vec<f64> = region.rings().map(|r| ring_area(r)).collect();
    let full = region.area();
    let mut out = Vec::with_capacity(dists.len());
    let mut done = 0.0;
    for &d in dists {
        if d > done {
            for (w, dir) in waves.iter_mut().zip(&mut dirs) {
                if !w.advance(d - done, dir) {
                    return None;
                }
            }
            done = d;
            let rings: Vec<Vec<P2>> = waves.iter().map(Wave::ring).collect();
            for (r, s) in rings.iter().zip(&signs) {
                let a = ring_area(r);
                // The outer ring keeps a small area, so that the cap is not a line.
                if a.signum() != s.signum() || (*s > 0.0 && a < s * 1e-5) {
                    return None;
                }
            }
            // A large step can move a hole completely outside the outer ring. Then no edges
            // cross, but the cap has a negative area.
            let total: f64 = rings.iter().map(|r| ring_area(r)).sum();
            if total < full * 1e-5 || rings[1..].iter().any(|h| !point_in_ring(&rings[0], h[0])) || rings_cross(&rings) {
                return None;
            }
        }
        out.push(waves.iter().map(|w| (0..w.p.len()).map(|i| w.p[w.find(i)]).collect()).collect());
    }
    Some(out)
}

/// True if two edges of the rings cross or touch, other than neighbors at their common point.
fn rings_cross(rings: &[Vec<P2>]) -> bool {
    let mut edges: Vec<(P2, P2, usize, usize)> = Vec::new();
    for (k, r) in rings.iter().enumerate() {
        for i in 0..r.len() {
            edges.push((r[i], r[(i + 1) % r.len()], k, i));
        }
    }
    edges.sort_by(|a, b| a.0[0].min(a.1[0]).total_cmp(&b.0[0].min(b.1[0])));
    let o = |a: P2, b: P2, c: P2| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    for i in 0..edges.len() {
        let (a, b, ka, ia) = edges[i];
        let max_x = a[0].max(b[0]);
        for &(c, d, kb, ib) in &edges[i + 1..] {
            if c[0].min(d[0]) > max_x {
                break;
            }
            if c[1].min(d[1]) > a[1].max(b[1]) || c[1].max(d[1]) < a[1].min(b[1]) {
                continue;
            }
            if ka == kb {
                let n = rings[ka].len();
                if (ia + 1) % n == ib || (ib + 1) % n == ia {
                    continue;
                }
            }
            let (d1, d2, d3, d4) = (o(a, b, c), o(a, b, d), o(c, d, a), o(c, d, b));
            if ((d1 >= 0.0) != (d2 >= 0.0) || d1 == 0.0 || d2 == 0.0)
                && ((d3 >= 0.0) != (d4 >= 0.0) || d3 == 0.0 || d4 == 0.0)
                && (d1, d2) != (0.0, 0.0)
            {
                return true;
            }
        }
    }
    false
}

/// Places wall quads in the unit square: rows from left to right, with one scale for all rows.
struct RowPacker {
    width: f64,
    x: f64,
    row: usize,
    rows: usize,
}

impl RowPacker {
    fn new(length: f64, height: f64) -> RowPacker {
        // Rows of the same length as their number times the height give a square.
        let height = height.max(length * 1e-4).max(1e-12);
        let rows = ((length / height).sqrt().round() as usize).clamp(1, 512);
        RowPacker { width: length / rows as f64, x: 0.0, row: 0, rows }
    }

    /// Returns the range of U and V for a quad with the given length.
    fn place(&mut self, len: f64) -> (f64, f64, f64, f64) {
        if self.x + len * 0.5 > self.width && self.row + 1 < self.rows {
            self.row += 1;
            self.x = 0.0;
        }
        let x0 = self.x;
        self.x += len;
        // Leave space between the rows, so that paint does not reach the next row.
        let pad = 0.04;
        let (r, n) = (self.row as f64, self.rows as f64);
        (x0, self.x, (r + pad) / n, (r + 1.0 - pad) / n)
    }
}

/// Makes a solid from an outline. The Y axis of the outline points down, as in a document. The
/// center of the outline goes to the origin, and the front looks along +Z.
pub fn extrude(name: &str, outline: &Outline, rule: FillRule, p: &ExtrudeParams) -> Result<Extruded, String> {
    let contours: Vec<Vec<P2>> = outline.flatten().into_iter().map(|c| c.into_iter().map(|(x, y)| [x as f64, -y as f64]).collect()).collect();
    extrude_contours(name, &contours, rule, p)
}

/// The same as [`extrude`] for closed polygons with the Y axis up.
pub fn extrude_contours(name: &str, contours: &[Vec<P2>], rule: FillRule, p: &ExtrudeParams) -> Result<Extruded, String> {
    if !(p.depth > 0.0 && p.depth.is_finite() && p.bevel >= 0.0 && p.bevel.is_finite() && p.bevel_depth >= 0.0 && p.bevel_depth.is_finite()) {
        return Err("The depth must be positive, and the bevel must not be negative".into());
    }
    let regions = clean_regions(contours, rule)?;
    if regions.is_empty() {
        return Err("The outline has no area".into());
    }
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for q in regions.iter().flat_map(|r| &r.outer) {
        for k in 0..2 {
            lo[k] = lo[k].min(q[k]);
            hi[k] = hi[k].max(q[k]);
        }
    }
    let (cx, cy) = ((lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5);
    let (w, h) = ((hi[0] - lo[0]).max(1e-9), (hi[1] - lo[1]).max(1e-9));
    let profile = bevel_profile(p.bevel_shape, p.bevel_steps);
    let sides = if p.back_bevel { 2.0 } else { 1.0 };
    let rise =
        if p.bevel > 0.0 { (if p.bevel_depth > 0.0 { p.bevel_depth } else { p.bevel } as f64).min(p.depth as f64 / sides * 0.499) } else { 0.0 };
    let levels = |b: f64| -> Vec<f64> { profile.iter().map(|q| q.0 * b).collect() };
    // Find the largest bevel that all regions allow.
    let fits = |b: f64| regions.iter().all(|r| inset(r, &levels(b)).is_some());
    let mut bevel = p.bevel as f64;
    if bevel > 0.0 && !fits(bevel) {
        let (mut ok, mut bad) = (0.0, bevel);
        for _ in 0..14 {
            let mid = (ok + bad) * 0.5;
            if fits(mid) { ok = mid } else { bad = mid }
        }
        bevel = ok * 0.96;
    }
    if bevel <= 0.0 || rise <= 0.0 {
        bevel = 0.0;
    }
    let half = p.depth as f64 * 0.5;
    let front_z = if bevel > 0.0 { half - rise } else { half };
    let back_z = if bevel > 0.0 && p.back_bevel { -half + rise } else { -half };

    let mut f = FaceSet { slots: SLOTS.map(String::from).to_vec(), ..FaceSet::default() };
    let mut index: HashMap<[u32; 3], u32> = HashMap::new();
    let mut pos = |f: &mut FaceSet, q: P2, z: f64| -> u32 {
        let v = vec3((q[0] - cx) as f32, (q[1] - cy) as f32, z as f32);
        *index.entry(super::mesh::position_key(v)).or_insert_with(|| {
            f.positions.push(v);
            f.positions.len() as u32 - 1
        })
    };
    // The lengths of all walls give the scale of the wall textures.
    let perimeter: f64 = regions.iter().flat_map(|r| r.rings()).map(|r| (0..r.len()).map(|i| dist(r[i], r[(i + 1) % r.len()])).sum::<f64>()).sum();
    let slope: Vec<f64> = profile.windows(2).map(|q| ((q[1].0 - q[0].0) * bevel).hypot((q[1].1 - q[0].1) * rise)).collect();
    let bevel_len: f64 = slope.iter().sum();
    let mut side_uv = RowPacker::new(perimeter, front_z - back_z);
    let mut front_uv = RowPacker::new(perimeter, bevel_len);
    let mut back_uv = RowPacker::new(perimeter, bevel_len);
    let cos_crease = p.crease_deg.clamp(0.0, 180.0).to_radians().cos() as f64;

    for r in &regions {
        let shape =
            if bevel > 0.0 { inset(r, &levels(bevel)).ok_or("The bevel is too large for this outline")? } else { vec![r.rings().cloned().collect()] };
        let last = shape.len() - 1;
        for (ri, ring) in r.rings().enumerate() {
            let n = ring.len();
            // The outside is on the right of each edge.
            let out: Vec<Vec2> = (0..n)
                .map(|i| {
                    let (a, b) = (ring[i], ring[(i + 1) % n]);
                    vec2((b[1] - a[1]) as f32, (a[0] - b[0]) as f32).normalized()
                })
                .collect();
            // The normal of a corner for the edge before it and for the edge after it.
            let corner = |i: usize, after: bool| -> Vec2 {
                let (a, b) = (out[(i + n - 1) % n], out[i]);
                if a.dot(b) as f64 >= cos_crease {
                    (a + b).normalized()
                } else if after {
                    b
                } else {
                    a
                }
            };
            for i in 0..n {
                let j = (i + 1) % n;
                let len = dist(ring[i], ring[j]);
                let (na, nb) = (corner(i, true), corner(j, false));
                let mut quad = |f: &mut FaceSet, c: [(P2, f64, Vec3); 4], uv: [(f64, f64); 4], slot: u32| {
                    let corners: Vec<Corner> = (0..4)
                        .map(|k| {
                            f.normals.push(c[k].2);
                            f.uvs.push(vec2(uv[k].0 as f32, uv[k].1 as f32));
                            Corner { pos: pos(f, c[k].0, c[k].1), uv: f.uvs.len() as u32 - 1, normal: f.normals.len() as u32 - 1 }
                        })
                        .collect();
                    f.push_triangle([corners[0], corners[1], corners[2]], slot, 1);
                    f.push_triangle([corners[0], corners[2], corners[3]], slot, 1);
                };
                // Seen from the outside, the wall goes from `i` on the left to `j` on the right
                // when the back is at the bottom.
                let (x0, x1, v0, v1) = side_uv.place(len);
                let (u0, u1) = (x0 / side_uv.width.max(x1), x1 / side_uv.width.max(x1));
                quad(
                    &mut f,
                    [
                        (ring[i], back_z, na.extend3(0.0)),
                        (ring[j], back_z, nb.extend3(0.0)),
                        (ring[j], front_z, nb.extend3(0.0)),
                        (ring[i], front_z, na.extend3(0.0)),
                    ],
                    [(u0, v1), (u1, v1), (u1, v0), (u0, v0)],
                    2,
                );
                if bevel <= 0.0 {
                    continue;
                }
                for front in [true, false] {
                    if !front && !p.back_bevel {
                        continue;
                    }
                    let packer = if front { &mut front_uv } else { &mut back_uv };
                    let (x0, x1, v0, v1) = packer.place(len);
                    let (u0, u1) = (x0 / packer.width.max(x1), x1 / packer.width.max(x1));
                    let mut along = 0.0;
                    for k in 0..last {
                        let (z0, z1) = (profile[k].1 * rise, profile[k + 1].1 * rise);
                        // Normals of the two ends of this step in the plane (outside, up).
                        let (n0, n1) = match p.bevel_shape {
                            0 => (round_normal(profile[k], bevel, rise), round_normal(profile[k + 1], bevel, rise)),
                            2 => (cove_normal(profile[k], bevel, rise), cove_normal(profile[k + 1], bevel, rise)),
                            _ => {
                                let (di, dz) = ((profile[k + 1].0 - profile[k].0) * bevel, z1 - z0);
                                let v = vec2(dz as f32, di as f32).normalized();
                                (v, v)
                            }
                        };
                        let s = if front { 1.0f32 } else { -1.0 };
                        let nrm = |o: Vec2, q: Vec2| vec3(o.x * q.x, o.y * q.x, q.y * s).normalized_or(vec3(o.x, o.y, 0.0));
                        let (za, zb) = if front { (front_z + z0, front_z + z1) } else { (back_z - z0, back_z - z1) };
                        let (lower, upper) = (&shape[k][ri], &shape[k + 1][ri]);
                        let (va, vb) = (along / bevel_len, (along + slope[k]) / bevel_len);
                        along += slope[k];
                        let (va, vb) = (v1 + (v0 - v1) * va, v1 + (v0 - v1) * vb);
                        let (a, b, c, d) =
                            ((lower[i], za, nrm(na, n0)), (lower[j], za, nrm(nb, n0)), (upper[j], zb, nrm(nb, n1)), (upper[i], zb, nrm(na, n1)));
                        if front {
                            quad(&mut f, [a, b, c, d], [(u0, va), (u1, va), (u1, vb), (u0, vb)], 1);
                        } else {
                            quad(&mut f, [b, a, d, c], [(u0, va), (u1, va), (u1, vb), (u0, vb)], 3);
                        }
                    }
                }
            }
        }
        // The caps. Equal points of the contour become one point.
        for front in [true, false] {
            let beveled = bevel > 0.0 && (front || p.back_bevel);
            let rings: Vec<Vec<P2>> = shape[if beveled { last } else { 0 }]
                .iter()
                .map(|r| {
                    let mut v: Vec<P2> = Vec::with_capacity(r.len());
                    for q in r {
                        if v.last() != Some(q) {
                            v.push(*q);
                        }
                    }
                    while v.len() > 1 && v.first() == v.last() {
                        v.pop();
                    }
                    v
                })
                .collect();
            let z = if front { half } else { -half };
            let points: Vec<P2> = rings.iter().flatten().copied().collect();
            f.normals.push(if front { Vec3::Z } else { -Vec3::Z });
            let normal = f.normals.len() as u32 - 1;
            let first_uv = f.uvs.len() as u32;
            let mut ids = Vec::with_capacity(points.len());
            for q in &points {
                // The texture is not mirrored on the back.
                let u = (q[0] - lo[0]) / w;
                f.uvs.push(vec2(if front { u } else { 1.0 - u } as f32, (1.0 - (q[1] - lo[1]) / h) as f32));
                ids.push(pos(&mut f, *q, z));
            }
            for t in super::triangulate::triangulate(&rings) {
                let t = if front { t } else { [t[0], t[2], t[1]] };
                f.push_triangle(t.map(|i| Corner { pos: ids[i as usize], uv: first_uv + i, normal }), if front { 0 } else { 4 }, 0);
            }
        }
    }
    let mesh = f.build(name, p.crease_deg);
    mesh.check()?;
    Ok(Extruded { mesh, bevel: bevel as f32 })
}

fn dist(a: P2, b: P2) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Normal of the round profile in the plane (outside, up). The curve is a part of an ellipse.
fn round_normal(q: (f64, f64), bevel: f64, rise: f64) -> Vec2 {
    vec2(((1.0 - q.0) / bevel) as f32, (q.1 / rise) as f32).normalized()
}

fn cove_normal(q: (f64, f64), bevel: f64, rise: f64) -> Vec2 {
    vec2((q.0 / bevel) as f32, ((1.0 - q.1) / rise) as f32).normalized()
}

trait Extend3 {
    fn extend3(self, z: f32) -> Vec3;
}

impl Extend3 for Vec2 {
    fn extend3(self, z: f32) -> Vec3 {
        vec3(self.x, self.y, z)
    }
}

struct GlyphPen {
    out: Outline,
    x: f32,
    y: f32,
    k: f32,
}

impl ttf_parser::OutlineBuilder for GlyphPen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.out.move_to(self.x + x * self.k, self.y - y * self.k);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.out.line_to(self.x + x * self.k, self.y - y * self.k);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.out.quad_to(self.x + x1 * self.k, self.y - y1 * self.k, self.x + x * self.k, self.y - y * self.k);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.out.cubic_to(
            self.x + x1 * self.k,
            self.y - y1 * self.k,
            self.x + x2 * self.k,
            self.y - y2 * self.k,
            self.x + x * self.k,
            self.y - y * self.k,
        );
    }
    fn close(&mut self) {
        self.out.close();
    }
}

/// Glyph limit for one text object.
pub const MAX_GLYPHS: usize = 2000;

/// The outline of a text with several lines. The baseline of the first line has Y = 0. The font
/// is a TrueType or OpenType file. A character without a glyph uses the "missing" glyph.
pub fn text_outline(font: &[u8], text: &str, size: f32, tracking: f32, line_height: f32, align: TextAlign) -> Result<Outline, String> {
    let face = ttf_parser::Face::parse(font, 0).map_err(|e| format!("The font file is damaged: {e}"))?;
    if text.chars().filter(|c| !c.is_whitespace()).count() == 0 {
        return Err("The text is empty".into());
    }
    if text.chars().count() > MAX_GLYPHS {
        return Err(format!("The text has more than {MAX_GLYPHS} characters"));
    }
    let k = size / (face.units_per_em() as f32).max(1.0);
    let mut out = Outline::new();
    for (row, line) in text.split('\n').enumerate() {
        let mut glyphs: Vec<(ttf_parser::GlyphId, f32)> = Vec::new();
        let mut x = 0.0f32;
        let mut before: Option<ttf_parser::GlyphId> = None;
        for c in line.chars().filter(|c| !c.is_control()) {
            let g = face.glyph_index(c).unwrap_or(ttf_parser::GlyphId(0));
            if let (Some(p), Some(t)) = (before, face.tables().kern) {
                let kern = t.subtables.into_iter().filter(|s| s.horizontal && !s.variable).find_map(|s| s.glyphs_kerning(p, g));
                x += kern.unwrap_or(0) as f32 * k;
            }
            glyphs.push((g, x));
            x += face.glyph_hor_advance(g).unwrap_or(0) as f32 * k + tracking;
            before = Some(g);
        }
        let width = if glyphs.is_empty() { 0.0 } else { x - tracking };
        let shift = match align {
            TextAlign::Left => 0.0,
            TextAlign::Center => -width * 0.5,
            TextAlign::Right => -width,
        };
        for (g, x) in glyphs {
            let mut pen = GlyphPen { out: Outline::new(), x: x + shift, y: row as f32 * size * line_height, k };
            face.outline_glyph(g, &mut pen);
            out.append(&pen.out);
        }
    }
    if out.is_empty() {
        return Err("The font has no outline for this text".into());
    }
    Ok(out)
}

/// The outline of a type layer.
pub fn type_outline(spec: &TypeLayerSpec, size: f32) -> Result<Outline, String> {
    let k = size / spec.size_px.max(1e-3);
    text_outline(spec.font.font_bytes(), &spec.text, size, spec.tracking * k, spec.line_height, spec.align)
}

pub const FONTS: &[&str] = &["Inter Regular", "Inter Medium", "Inter SemiBold", "JetBrains Mono"];

pub fn font_by_name(name: &str) -> TypeFont {
    TypeFont::from_key(name)
}

/// The default type settings of a new 3D text.
pub fn default_type() -> TypeLayerSpec {
    TypeLayerSpec { color: Rgba8::white(), ..TypeLayerSpec::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(s: f64, ccw: bool) -> Vec<P2> {
        let mut v = vec![[-s, -s], [s, -s], [s, s], [-s, s]];
        if !ccw {
            v.reverse();
        }
        v
    }

    fn volume(m: &Mesh) -> f64 {
        (0..m.triangles.len() as u32)
            .map(|i| {
                let [a, b, c] = m.corner_positions(i);
                a.dot(b.cross(c)) as f64 / 6.0
            })
            .sum()
    }

    fn check_closed(m: &Mesh) {
        let mut edges: HashMap<([u32; 3], [u32; 3]), i32> = HashMap::new();
        for (i, t) in m.triangles.iter().enumerate() {
            let p = m.corner_positions(i as u32);
            let n = (p[1] - p[0]).cross(p[2] - p[0]).normalized();
            for k in 0..3 {
                assert!(m.normals[t[k] as usize].dot(n) > -0.05, "normal on the wrong side");
                let (a, b) = (super::super::mesh::position_key(p[k]), super::super::mesh::position_key(p[(k + 1) % 3]));
                *edges.entry((a, b)).or_default() += 1;
                *edges.entry((b, a)).or_default() -= 1;
            }
        }
        assert!(edges.values().all(|&n| n == 0), "the solid is not closed");
    }

    #[test]
    fn a_plain_extrusion_has_the_volume_of_a_prism() {
        let p = ExtrudeParams { depth: 3.0, ..Default::default() };
        let e = extrude_contours("Prism", &[square(2.0, true), square(1.0, false)], FillRule::NonZero, &p).unwrap();
        check_closed(&e.mesh);
        assert!((volume(&e.mesh) - 36.0).abs() < 1e-4);
        assert_eq!(e.mesh.slots.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Front", "Side", "Back"]);
        let b = e.mesh.bounds();
        assert!((b.min - vec3(-2.0, -2.0, -1.5)).max_abs() < 1e-6 && (b.max - vec3(2.0, 2.0, 1.5)).max_abs() < 1e-6);
    }

    #[test]
    fn a_chamfer_removes_the_exact_volume() {
        // A square frustum on both sides: V = h/3 * (A1 + A2 + sqrt(A1*A2)).
        let p = ExtrudeParams { depth: 3.0, bevel: 0.5, bevel_depth: 0.25, bevel_shape: 1, ..Default::default() };
        let e = extrude_contours("Block", &[square(2.0, true)], FillRule::NonZero, &p).unwrap();
        check_closed(&e.mesh);
        assert_eq!(e.bevel, 0.5);
        let frustum = 0.25 / 3.0 * (16.0 + 9.0 + 12.0);
        assert!((volume(&e.mesh) - (16.0 * 2.5 + 2.0 * frustum)).abs() < 1e-4);
        for (shape, name) in BEVEL_SHAPES.iter().enumerate() {
            for back in [true, false] {
                let e = extrude_contours(
                    name,
                    &[square(2.0, true), square(1.0, false)],
                    FillRule::NonZero,
                    &ExtrudeParams { bevel_shape: shape, back_bevel: back, ..p },
                )
                .unwrap();
                check_closed(&e.mesh);
            }
        }
    }

    #[test]
    fn the_bevel_stops_before_the_outline_crosses_itself() {
        // The ring is 1 unit wide, so the largest bevel is 0.5.
        let p = ExtrudeParams { depth: 5.0, bevel: 2.0, ..Default::default() };
        let e = extrude_contours("Ring", &[square(2.0, true), square(1.0, false)], FillRule::NonZero, &p).unwrap();
        check_closed(&e.mesh);
        assert!(e.bevel > 0.45 && e.bevel < 0.5, "{}", e.bevel);
    }

    #[test]
    fn small_edges_disappear_on_the_way_of_a_bevel() {
        // A square with small rounded corners. The bevel is larger than the corner radius.
        let (s, r) = (2.0, 0.2);
        let mut ring: Vec<P2> = Vec::new();
        for (q, (cx, cy)) in [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)].into_iter().enumerate() {
            for k in 0..=8 {
                let a = (q as f64 + k as f64 / 8.0) * std::f64::consts::FRAC_PI_2;
                ring.push([cx * (s - r) + r * a.cos(), cy * (s - r) + r * a.sin()]);
            }
        }
        let p = ExtrudeParams { depth: 3.0, bevel: 0.6, bevel_shape: 1, ..Default::default() };
        let e = extrude_contours("Soft", &[ring], FillRule::NonZero, &p).unwrap();
        check_closed(&e.mesh);
        assert_eq!(e.bevel, 0.6);
        let front: Vec<Vec3> = e.mesh.positions.iter().copied().filter(|p| p.z == 1.5).collect();
        for q in &front {
            assert!((q.x.abs() - 1.4).abs() < 1e-3 && (q.y.abs() - 1.4).abs() < 1e-3, "the cap is a square: {q:?}");
        }
    }

    #[test]
    fn text_becomes_closed_solids() {
        for (text, font) in [("Ag8&@", TypeFont::InterSemiBold), ("ß é\nöx%", TypeFont::JetBrainsMono), ("RattleCraft", TypeFont::InterRegular)] {
            let o = text_outline(font.font_bytes(), text, 32.0, 0.0, 1.2, TextAlign::Center).unwrap();
            let flat = Region::default();
            assert_eq!(flat.area(), 0.0);
            let area: f64 = {
                let c: Vec<Vec<P2>> = o.flatten().iter().map(|c| c.iter().map(|q| [q.0 as f64, q.1 as f64]).collect()).collect();
                clean_regions(&c, FillRule::NonZero).unwrap().iter().map(Region::area).sum()
            };
            let e = extrude("Text", &o, FillRule::NonZero, &ExtrudeParams { depth: 8.0, ..Default::default() }).unwrap();
            check_closed(&e.mesh);
            assert!((volume(&e.mesh) - area * 8.0).abs() < 1e-3 * area * 8.0);
            let e = extrude("Text", &o, FillRule::NonZero, &ExtrudeParams { depth: 8.0, bevel: 0.6, bevel_steps: 4, ..Default::default() }).unwrap();
            check_closed(&e.mesh);
            assert!(e.bevel > 0.3, "{text}: {}", e.bevel);
            assert!(volume(&e.mesh) < area * 8.0 && volume(&e.mesh) > area * 6.0);
            // UV coordinates stay in the image.
            assert!(e.mesh.uvs.iter().all(|u| u.x >= -1e-4 && u.x <= 1.0001 && u.y >= -1e-4 && u.y <= 1.0001));
        }
        assert!(text_outline(TypeFont::InterRegular.font_bytes(), " \n ", 32.0, 0.0, 1.2, TextAlign::Left).is_err());
        assert!(text_outline(b"not a font", "a", 32.0, 0.0, 1.2, TextAlign::Left).is_err());
    }

    #[test]
    fn invalid_outlines_give_errors() {
        let p = ExtrudeParams::default();
        assert!(extrude_contours("x", &[], FillRule::NonZero, &p).is_err());
        assert!(extrude_contours("x", &[vec![[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]]], FillRule::NonZero, &p).is_err());
        assert!(extrude_contours("x", &[vec![[0.0, 0.0], [f64::NAN, 1.0], [2.0, 0.0]]], FillRule::NonZero, &p).is_err());
        assert!(extrude_contours("x", &[square(1.0, true)], FillRule::NonZero, &ExtrudeParams { depth: 0.0, ..p }).is_err());
    }
}
