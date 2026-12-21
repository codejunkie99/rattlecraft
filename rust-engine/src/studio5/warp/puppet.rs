//! Puppet warp: pins move a triangle mesh that covers the visible pixels.
//!
//! The deformation is as-rigid-as-possible (local and global steps). The local step finds the
//! best rotation for each triangle. The global step solves one sparse linear system with
//! conjugate gradients. The first estimate comes from moving least squares, which is exact
//! for a rigid motion of all pins.
//!
//! The mesh is a regular grid of cells, so the renderer can use a bicubic interpolation
//! between the nodes. A cell belongs to the mesh when it is near a visible pixel.

use serde_json::{Value, json};

use super::apply::{self, SelectionMode, Target};
use super::geom::{IRect, V2, checked_point, v2};
use super::raster::{Mesh, Vertex};
use super::sampler::Edge;
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// A pin with its position in the image and its new position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pin {
    pub from: V2,
    pub to: V2,
    /// A fixed rotation in degrees, clockwise. `None` lets the mesh choose the rotation.
    pub rotate: Option<f64>,
    /// Parts with a larger depth lie above parts with a smaller depth.
    pub depth: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The triangles keep their size.
    Rigid,
    /// The triangles can change their size a little.
    Normal,
    /// The triangles keep only their shape and can become larger or smaller.
    Distort,
}

pub const MODES: &[&str] = &["rigid", "normal", "distort"];
pub const DENSITIES: &[&str] = &["fewer", "normal", "more"];
pub const MAX_PINS: usize = 500;
/// The strength of a pin relative to one edge of the mesh.
const PIN: f64 = 1e4;

/// The mesh before the deformation.
pub struct PuppetMesh {
    /// The distance between two nodes in pixels.
    step: f64,
    origin: V2,
    nx: usize,
    ny: usize,
    /// The number of the node for each grid position, or `NONE`.
    index: Vec<u32>,
    /// The grid position of each node.
    nodes: Vec<(u32, u32)>,
    /// The grid position of the first node of each cell.
    cells: Vec<(u32, u32)>,
    /// The connected part of each node.
    part: Vec<u32>,
    /// The edges with their weights.
    edges: Vec<(u32, u32, f64)>,
}

const NONE: u32 = u32::MAX;

impl PuppetMesh {
    /// Makes a mesh for the pixels where `visible` is true. `rect` is the area of the
    /// pixels, `target` is the number of nodes that the mesh gets approximately, and
    /// `expansion` is the smallest distance from a visible pixel to the edge of the mesh.
    pub fn new(rect: &IRect, visible: impl Fn(i32, i32) -> bool, target: usize, expansion: f64) -> Result<Self, String> {
        let (w, h) = (rect.w() as usize, rect.h() as usize);
        // The sum of all visible pixels above and to the left gives the count for any box.
        let mut sums = vec![0u32; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut line = 0u32;
            for x in 0..w {
                line += visible(rect.x0 + x as i32, rect.y0 + y as i32) as u32;
                sums[(y + 1) * (w + 1) + x + 1] = sums[y * (w + 1) + x + 1] + line;
            }
        }
        let area = sums[sums.len() - 1] as f64;
        if area == 0.0 {
            return Err("The area for the puppet warp contains no visible pixels".into());
        }
        let count = |x0: f64, y0: f64, x1: f64, y1: f64| {
            let c = |v: f64, n: usize| v.clamp(0.0, n as f64) as usize;
            let (x0, y0, x1, y1) = (c(x0.floor(), w), c(y0.floor(), h), c(x1.ceil(), w), c(y1.ceil(), h));
            let s = |x: usize, y: usize| sums[y * (w + 1) + x] as u64;
            s(x1, y1) + s(x0, y0) - s(x0, y1) - s(x1, y0)
        };
        let border = expansion.clamp(2.0, 500.0);
        let step = (area / target.max(16) as f64).sqrt().clamp(4.0, 4096.0);
        let cx = ((w as f64 + 2.0 * border) / step).ceil() as usize + 1;
        let cy = ((h as f64 + 2.0 * border) / step).ceil() as usize + 1;
        if cx as u64 * cy as u64 > 4_000_000 {
            return Err("The visible pixels are too far apart for one puppet mesh".into());
        }
        let origin = v2(rect.x0 as f64 - border - 0.5, rect.y0 as f64 - border - 0.5);
        let (nx, ny) = (cx + 1, cy + 1);
        let mut m = PuppetMesh {
            step,
            origin,
            nx,
            ny,
            index: vec![NONE; nx * ny],
            nodes: Vec::new(),
            cells: Vec::new(),
            part: Vec::new(),
            edges: Vec::new(),
        };
        for j in 0..cy {
            for i in 0..cx {
                let (x, y) = (i as f64 * step - border - 0.5, j as f64 * step - border - 0.5);
                if count(x - border, y - border, x + step + border, y + step + border) > 0 {
                    m.cells.push((i as u32, j as u32));
                    for k in [j * nx + i, j * nx + i + 1, (j + 1) * nx + i, (j + 1) * nx + i + 1] {
                        if m.index[k] == NONE {
                            m.index[k] = m.nodes.len() as u32;
                            m.nodes.push(((k % nx) as u32, (k / nx) as u32));
                        }
                    }
                }
            }
        }
        // Each side of a cell has half of the weight of an inner edge. This is the
        // cotangent weight for two triangles with a right angle.
        let mut sides: Vec<(u32, u32)> = Vec::with_capacity(m.cells.len() * 4);
        for &(i, j) in &m.cells {
            let c = m.corners(i as usize, j as usize);
            sides.extend([(c[0], c[1]), (c[3], c[2]), (c[0], c[3]), (c[1], c[2])]);
        }
        sides.sort_unstable();
        for s in sides {
            match m.edges.last_mut() {
                Some(e) if (e.0, e.1) == s => e.2 += 0.5,
                _ => m.edges.push((s.0, s.1, 0.5)),
            }
        }
        m.part = (0..m.nodes.len() as u32).collect();
        fn root(p: &mut [u32], mut i: u32) -> u32 {
            while p[i as usize] != i {
                p[i as usize] = p[p[i as usize] as usize];
                i = p[i as usize];
            }
            i
        }
        for e in 0..m.edges.len() {
            let (a, b, _) = m.edges[e];
            let (a, b) = (root(&mut m.part, a), root(&mut m.part, b));
            m.part[a as usize] = b;
        }
        for i in 0..m.nodes.len() as u32 {
            m.part[i as usize] = root(&mut m.part, i);
        }
        Ok(m)
    }

    /// The nodes of a cell: top left, top right, bottom right, bottom left.
    fn corners(&self, i: usize, j: usize) -> [u32; 4] {
        let k = j * self.nx + i;
        [self.index[k], self.index[k + 1], self.index[k + self.nx + 1], self.index[k + self.nx]]
    }

    /// The position of a node before the deformation.
    fn rest(&self, n: usize) -> V2 {
        let (i, j) = self.nodes[n];
        self.origin + v2(i as f64, j as f64) * self.step
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// The triangles before the deformation, for the display.
    pub fn outline(&self) -> Vec<(V2, V2)> {
        self.edges.iter().map(|e| (self.rest(e.0 as usize), self.rest(e.1 as usize))).collect()
    }

    /// The cell that contains a position, with the weights of its four nodes.
    fn locate(&self, p: V2) -> Option<[(u32, f64); 4]> {
        let q = (p - self.origin) * (1.0 / self.step);
        if !(q.x >= 0.0 && q.y >= 0.0 && q.x < (self.nx - 1) as f64 && q.y < (self.ny - 1) as f64) {
            return None;
        }
        let (i, j) = (q.x as usize, q.y as usize);
        self.cells.binary_search_by_key(&(j as u32, i as u32), |c| (c.1, c.0)).ok()?;
        let (s, t) = (q.x - i as f64, q.y - j as f64);
        let c = self.corners(i, j);
        Some([(c[0], (1.0 - s) * (1.0 - t)), (c[1], s * (1.0 - t)), (c[2], s * t), (c[3], (1.0 - s) * t)])
    }
}

/// One equation: a weighted sum of nodes has a given position.
struct Constraint {
    nodes: [(u32, f64); 4],
    at: V2,
    pin: usize,
}

/// The mesh with its pins and the current deformation.
pub struct Puppet {
    mesh: PuppetMesh,
    constraints: Vec<Constraint>,
    pins: Vec<Pin>,
    /// Neighbors of each node with the weight of the edge.
    links: Vec<Vec<(u32, f64)>>,
    positions: Vec<V2>,
    depth: Vec<f64>,
    /// Nodes of a part without a pin do not move.
    fixed: Vec<bool>,
}

impl Puppet {
    pub fn new(mesh: PuppetMesh, pins: &[Pin]) -> Result<Puppet, String> {
        if pins.is_empty() || pins.len() > MAX_PINS {
            return Err(format!("The puppet warp needs 1 to {MAX_PINS} pins"));
        }
        let mut constraints = Vec::new();
        let mut held = vec![false; mesh.node_count()];
        for (n, p) in pins.iter().enumerate() {
            let nodes = mesh.locate(p.from).ok_or_else(|| format!("Pin {} is outside the mesh. Set it on a visible pixel.", n + 1))?;
            if pins[..n].iter().any(|o| (o.from - p.from).len() < 1e-3) {
                return Err(format!("Pin {} is at the position of another pin", n + 1));
            }
            for (k, _) in nodes {
                held[mesh.part[k as usize] as usize] = true;
            }
            constraints.push(Constraint { nodes, at: p.to, pin: n });
            if let Some(a) = p.rotate {
                // A fixed rotation also holds the nodes around the pin.
                let turn = V2::polar(a.to_radians());
                for (k, _) in nodes {
                    let at = p.to + (mesh.rest(k as usize) - p.from).cmul(turn);
                    constraints.push(Constraint { nodes: [(k, 1.0), (k, 0.0), (k, 0.0), (k, 0.0)], at, pin: n });
                }
            }
        }
        let fixed = (0..mesh.node_count()).map(|i| !held[mesh.part[i] as usize]).collect();
        let mut links = vec![Vec::new(); mesh.node_count()];
        for &(a, b, w) in &mesh.edges {
            links[a as usize].push((b, w));
            links[b as usize].push((a, w));
        }
        let positions = (0..mesh.node_count()).map(|i| mesh.rest(i)).collect();
        let depth = vec![0.0; mesh.node_count()];
        let mut out = Puppet { mesh, constraints, pins: pins.to_vec(), links, positions, depth, fixed };
        out.first_estimate();
        let heights: Vec<V2> = out.constraints.iter().map(|c| v2(out.pins[c.pin].depth, 0.0)).collect();
        let start: Vec<V2> = (0..out.positions.len()).map(|_| v2(pins[0].depth, 0.0)).collect();
        let zero = vec![v2(0.0, 0.0); out.positions.len()];
        let depth = out.solve(&zero, &heights, start, 1e-9);
        out.depth = depth.iter().map(|d| d.x).collect();
        Ok(out)
    }

    /// Moving least squares with rotations. It is exact when all pins move as one rigid body.
    fn first_estimate(&mut self) {
        for i in 0..self.positions.len() {
            if self.fixed[i] {
                continue;
            }
            let x = self.mesh.rest(i);
            let weight = |p: &Pin| 1.0 / ((p.from - x).dot(p.from - x) + 1e-6);
            let (mut a, mut b, mut sum) = (v2(0.0, 0.0), v2(0.0, 0.0), 0.0);
            for p in &self.pins {
                let w = weight(p);
                a += p.from * w;
                b += p.to * w;
                sum += w;
            }
            let (a, b) = (a * (1.0 / sum), b * (1.0 / sum));
            let mut turn = v2(0.0, 0.0);
            for p in &self.pins {
                let w = weight(p);
                turn += (p.from - a).conj().cmul(p.to - b) * w;
                if let Some(r) = p.rotate {
                    turn += V2::polar(r.to_radians()) * (w * self.mesh.step * self.mesh.step);
                }
            }
            // With one pin the sum contains only rounding errors, and they have no direction.
            let turn = if turn.len() > 1e-12 * sum { turn.normalized_or(v2(1.0, 0.0)) } else { v2(1.0, 0.0) };
            self.positions[i] = b + (x - a).cmul(turn);
        }
    }

    /// Multiplies the matrix of the global step with a vector.
    fn multiply(&self, x: &[V2], out: &mut [V2]) {
        for (i, o) in out.iter_mut().enumerate() {
            *o = if self.fixed[i] {
                v2(0.0, 0.0)
            } else {
                self.links[i].iter().fold(v2(0.0, 0.0), |s, (n, w)| s + (x[i] - x[*n as usize]) * *w)
            };
        }
        for c in &self.constraints {
            let v = c.nodes.iter().fold(v2(0.0, 0.0), |s, (n, w)| s + x[*n as usize] * *w) * PIN;
            for (n, w) in c.nodes {
                out[n as usize] += v * w;
            }
        }
    }

    /// Solves the global step with conjugate gradients. `right` is the right side without
    /// the pins, `at` has one value for each constraint, and `x` is the start value.
    fn solve(&self, right: &[V2], at: &[V2], mut x: Vec<V2>, tolerance: f64) -> Vec<V2> {
        let n = x.len();
        let mut b = right.to_vec();
        let mut diagonal: Vec<f64> = self.links.iter().map(|l| l.iter().map(|e| e.1).sum::<f64>().max(1e-9)).collect();
        for (c, at) in self.constraints.iter().zip(at) {
            for (k, w) in c.nodes {
                b[k as usize] += *at * (w * PIN);
                diagonal[k as usize] += w * w * PIN;
            }
        }
        let dot = |a: &[V2], b: &[V2]| a.iter().zip(b).map(|(a, b)| a.dot(*b)).sum::<f64>();
        let mut ax = vec![v2(0.0, 0.0); n];
        self.multiply(&x, &mut ax);
        let mut r: Vec<V2> = (0..n).map(|i| if self.fixed[i] { v2(0.0, 0.0) } else { b[i] - ax[i] }).collect();
        let precondition = |r: &[V2]| -> Vec<V2> { r.iter().zip(&diagonal).map(|(r, d)| *r * (1.0 / d)).collect() };
        let mut z = precondition(&r);
        let mut p = z.clone();
        let mut rz = dot(&r, &z);
        // The error of the solution in pixels is near the size of the preconditioned residual.
        let stop = tolerance * tolerance * n as f64;
        for _ in 0..(4 * n).clamp(200, 4000) {
            if !(rz > stop) {
                break;
            }
            self.multiply(&p, &mut ax);
            let pap = dot(&p, &ax);
            if !(pap > 0.0) {
                break;
            }
            let k = rz / pap;
            for i in 0..n {
                x[i] += p[i] * k;
                r[i] += ax[i] * -k;
            }
            z = precondition(&r);
            let next = dot(&r, &z);
            let beta = next / rz;
            rz = next;
            for i in 0..n {
                p[i] = z[i] + p[i] * beta;
            }
        }
        x
    }

    /// Runs up to `steps` local and global steps. The result is the largest movement of a
    /// node in the last step, in pixels.
    pub fn relax(&mut self, mode: Mode, steps: usize) -> f64 {
        let at: Vec<V2> = self.constraints.iter().map(|c| c.at).collect();
        let rest: Vec<V2> = (0..self.positions.len()).map(|i| self.mesh.rest(i)).collect();
        let mut change = 0.0;
        for _ in 0..steps {
            let mut right = vec![v2(0.0, 0.0); rest.len()];
            for &(i, j) in &self.mesh.cells {
                let c = self.mesh.corners(i as usize, j as usize).map(|k| k as usize);
                // Both ways to divide the cell have the same weight, so the mesh has no
                // direction. Each triangle has two short sides with a cotangent weight.
                for t in [[0, 1, 3], [2, 3, 1], [1, 2, 0], [3, 0, 2]] {
                    let sides = [(c[t[0]], c[t[1]]), (c[t[0]], c[t[2]])];
                    let (mut s, mut size) = (v2(0.0, 0.0), 0.0);
                    for (a, b) in sides {
                        let e = rest[a] - rest[b];
                        s += e.conj().cmul(self.positions[a] - self.positions[b]);
                        size += e.dot(e);
                    }
                    let scale = s.len() / size;
                    let turn = s.normalized_or(v2(1.0, 0.0));
                    let k = match mode {
                        Mode::Rigid => 1.0,
                        Mode::Normal => 1.0 + 0.5 * (scale.clamp(0.25, 4.0) - 1.0),
                        Mode::Distort => scale.clamp(0.05, 20.0),
                    };
                    for (a, b) in sides {
                        let e = (rest[a] - rest[b]).cmul(turn) * (k * 0.25);
                        right[a] += e;
                        right[b] += -e;
                    }
                }
            }
            for (r, f) in right.iter_mut().zip(&self.fixed) {
                if *f {
                    *r = v2(0.0, 0.0);
                }
            }
            let new = self.solve(&right, &at, self.positions.clone(), 1e-6);
            change = new.iter().zip(&self.positions).map(|(a, b)| (*a - *b).len()).fold(0.0, f64::max);
            self.positions = new;
            if change < 1e-3 {
                break;
            }
        }
        change
    }

    /// The new positions of the ends of all edges, for the display.
    pub fn lines(&self) -> Vec<(V2, V2)> {
        self.mesh.edges.iter().map(|e| (self.positions[e.0 as usize], self.positions[e.1 as usize])).collect()
    }

    /// The new position of a point of the image.
    pub fn apply(&self, p: V2) -> Option<V2> {
        Some(self.mesh.locate(p)?.iter().fold(v2(0.0, 0.0), |s, (n, w)| s + self.positions[*n as usize] * *w))
    }

    /// Node values on the complete grid. Two rings around the mesh continue the values in a
    /// straight line, so all cells use the same values for the bicubic interpolation.
    fn full_grid(&self) -> Vec<Option<(V2, f64)>> {
        let (nx, ny) = (self.mesh.nx + 4, self.mesh.ny + 4);
        let mut grid: Vec<Option<(V2, f64)>> = vec![None; nx * ny];
        for (n, (i, j)) in self.mesh.nodes.iter().enumerate() {
            grid[(*j as usize + 2) * nx + *i as usize + 2] = Some((self.positions[n], self.depth[n]));
        }
        for _ in 0..2 {
            let old = grid.clone();
            for j in 0..ny {
                for i in 0..nx {
                    if old[j * nx + i].is_some() {
                        continue;
                    }
                    let get = |di: isize, dj: isize| {
                        let (x, y) = (i as isize + di, j as isize + dj);
                        (x >= 0 && y >= 0 && x < nx as isize && y < ny as isize).then(|| old[y as usize * nx + x as usize]).flatten()
                    };
                    let (mut sum, mut depth, mut count) = (v2(0.0, 0.0), 0.0, 0.0);
                    for axis in [&[(1, 0), (-1, 0), (0, 1), (0, -1)], &[(1, 1), (-1, 1), (1, -1), (-1, -1)]] {
                        for (di, dj) in axis {
                            if let (Some(a), Some(b)) = (get(*di, *dj), get(2 * di, 2 * dj)) {
                                sum += a.0 * 2.0 - b.0;
                                depth += a.1;
                                count += 1.0;
                            }
                        }
                        if count > 0.0 {
                            grid[j * nx + i] = Some((sum * (1.0 / count), depth / count));
                            break;
                        }
                    }
                }
            }
        }
        grid
    }

    /// The fine mesh for the renderer.
    pub fn render_mesh(&self) -> Result<Mesh, String> {
        let grid = self.full_grid();
        let gx = self.mesh.nx + 4;
        // The nodes of the fine mesh have a distance of about 5 pixels.
        let most = (super::raster::MAX_TRIANGLES / 2 / self.mesh.cells.len().max(1)) as f64;
        let k = (self.mesh.step / 5.0).ceil().clamp(1.0, most.sqrt().floor().clamp(1.0, 64.0)) as usize;
        let weights: Vec<[f64; 4]> =
            (0..=k).map(|i| super::sampler::cubic_weights(i as f32 / k as f32).map(|w| w as f64)).collect();
        let width = (self.mesh.nx - 1) * k + 1;
        let mut number = std::collections::HashMap::new();
        let mut vertices: Vec<Vertex> = Vec::new();
        let mut triangles = Vec::with_capacity(self.mesh.cells.len() * k * k * 2);
        for &(i, j) in &self.mesh.cells {
            let (i, j) = (i as usize, j as usize);
            let corner = |c: usize, r: usize| grid[(j + r + 1) * gx + i + c + 1];
            let inner = corner(1, 1).map_or(v2(0.0, 0.0), |c| c.0);
            // All 16 values exist, because the rings are two nodes wide. The fallback only
            // prevents a panic.
            let node: [[V2; 4]; 4] = std::array::from_fn(|r| std::array::from_fn(|c| corner(c, r).map_or(inner, |v| v.0)));
            let depth: [[f64; 2]; 2] = std::array::from_fn(|r| std::array::from_fn(|c| corner(c + 1, r + 1).map_or(0.0, |v| v.1)));
            let mut vertex = |a: usize, b: usize| -> u32 {
                *number.entry((j * k + b) * width + i * k + a).or_insert_with(|| {
                    let (wa, wb) = (&weights[a], &weights[b]);
                    let mut p = v2(0.0, 0.0);
                    for (r, wb) in wb.iter().enumerate() {
                        for (c, wa) in wa.iter().enumerate() {
                            p += node[r][c] * (wa * wb);
                        }
                    }
                    let (s, t) = (a as f64 / k as f64, b as f64 / k as f64);
                    let d = (depth[0][0] * (1.0 - s) + depth[0][1] * s) * (1.0 - t) + (depth[1][0] * (1.0 - s) + depth[1][1] * s) * t;
                    let src = self.mesh.origin + v2(i as f64 + s, j as f64 + t) * self.mesh.step;
                    vertices.push(Vertex { src, dst: p, weight: 1.0, depth: d });
                    vertices.len() as u32 - 1
                })
            };
            for b in 0..k {
                for a in 0..k {
                    let c = [vertex(a, b), vertex(a + 1, b), vertex(a + 1, b + 1), vertex(a, b + 1)];
                    if (i * k + a + j * k + b) % 2 == 0 {
                        triangles.extend([[c[0], c[1], c[2]], [c[0], c[2], c[3]]]);
                    } else {
                        triangles.extend([[c[0], c[1], c[3]], [c[1], c[2], c[3]]]);
                    }
                }
            }
        }
        Mesh::new(&vertices, &triangles)
    }
}

/// The approximate number of nodes for the parameter `density`.
fn density(name: &str) -> Result<usize, String> {
    match name {
        "fewer" => Ok(400),
        "normal" => Ok(1500),
        "more" => Ok(5000),
        _ => Err("`density` must be fewer, normal or more".into()),
    }
}

/// Makes the mesh for the active layer, or for its selected pixels.
pub fn mesh_for_layer(session: &StudioSession, t: &Target, target: usize, expansion: f64) -> Result<PuppetMesh, String> {
    let l = &session.doc.layers[t.index];
    let sel: Option<&Mask8> = Some(&session.doc.selection).filter(|_| session.doc.has_selection);
    let w = t.rect.w() as usize;
    let visible = |x: i32, y: i32| {
        let i = (y - t.rect.y0) as usize * w + (x - t.rect.x0) as usize;
        l.pixels.data[i * 4 + 3] > 0
            && sel.is_none_or(|m| x >= 0 && y >= 0 && (x as u32) < m.w && (y as u32) < m.h && m.get(x as u32, y as u32) > 0)
    };
    PuppetMesh::new(&t.rect, visible, target, expansion)
}

fn pins_from_json(list: &[Value]) -> Result<Vec<Pin>, String> {
    if list.is_empty() || list.len() > MAX_PINS {
        return Err(format!("`pins` must contain 1 to {MAX_PINS} pins"));
    }
    list.iter()
        .map(|v| {
            let number = |k: &str| match v.get(k).filter(|v| !v.is_null()) {
                None => Ok(None),
                Some(n) => n.as_f64().filter(|n| n.is_finite()).map(Some).ok_or_else(|| format!("`{k}` of a pin must be a number")),
            };
            let need = |k: &str| number(k)?.ok_or_else(|| format!("Each pin needs `{k}`"));
            let from = checked_point(v2(need("x")?, need("y")?), "A pin")?;
            let to = checked_point(v2(number("toX")?.unwrap_or(from.x), number("toY")?.unwrap_or(from.y)), "A pin")?;
            let rotate = match v.get("rotate") {
                Some(Value::String(s)) if s == "auto" => None,
                _ => number("rotate")?,
            };
            let depth = number("depth")?.unwrap_or(0.0);
            if depth.abs() > 1e6 || rotate.is_some_and(|r| r.abs() > 1e6) {
                return Err("`depth` and `rotate` of a pin must be between -1000000 and 1000000".into());
            }
            Ok(Pin { from, to, rotate, depth })
        })
        .collect()
}

/// The command `edit.puppetWarp`.
pub fn command(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    let list = p.array("pins")?.ok_or("Missing `pins`: a list of {x, y, toX, toY, rotate, depth}")?;
    let pins = pins_from_json(list)?;
    let mode = match p.str_or("mode", "normal")? {
        "rigid" => Mode::Rigid,
        "normal" => Mode::Normal,
        "distort" => Mode::Distort,
        _ => return Err("`mode` must be rigid, normal or distort".into()),
    };
    let target = density(p.str_or("density", "normal")?)?;
    let expansion = p.f32("expansion", 2.0, 0.0..=500.0)?;
    let t = Target::find(session, true, p.bool("rasterize", false)?)?;
    let mut puppet = Puppet::new(mesh_for_layer(session, &t, target, expansion as f64)?, &pins)?;
    let change = puppet.relax(mode, 100);
    let mesh = puppet.render_mesh()?;
    let link = p.bool("linkMask", true)?;
    let mut out = apply::apply(session, "Puppet Warp", &t, &mesh, Edge::Transparent, SelectionMode::Float, link)?;
    let worst = pins.iter().filter_map(|p| Some((puppet.apply(p.from)? - p.to).len())).fold(0.0, f64::max);
    out["nodes"] = json!(puppet.mesh.node_count());
    out["pins"] = json!(pins.len());
    out["pinError"] = json!(worst);
    out["lastChange"] = json!(change);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::apply::Warp;
    use super::super::sampler::Rgba8Texture;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::raster::Surface;

    fn pin(x: f64, y: f64, tx: f64, ty: f64) -> Pin {
        Pin { from: v2(x, y), to: v2(tx, ty), rotate: None, depth: 0.0 }
    }

    /// A bar with a length of 200 and a height of 40 pixels.
    fn bar(target: usize) -> PuppetMesh {
        PuppetMesh::new(&IRect::new(0, 0, 240, 120), |x, y| (20..220).contains(&x) && (40..80).contains(&y), target, 2.0).unwrap()
    }

    #[test]
    fn a_rigid_motion_of_all_pins_gives_this_rigid_motion() {
        let turn = V2::polar(0.7);
        let to = |p: V2| (p - v2(100.0, 60.0)).cmul(turn) + v2(130.0, 90.0);
        let from = [v2(30.0, 50.0), v2(120.0, 70.0), v2(210.0, 45.0)];
        let pins: Vec<Pin> = from.iter().map(|p| Pin { from: *p, to: to(*p), rotate: None, depth: 0.0 }).collect();
        for mode in [Mode::Rigid, Mode::Normal, Mode::Distort] {
            let mut p = Puppet::new(bar(800), &pins).unwrap();
            p.relax(mode, 30);
            let mut worst = 0.0f64;
            for i in 0..p.positions.len() {
                worst = worst.max((p.positions[i] - to(p.mesh.rest(i))).len());
            }
            assert!(worst < 1e-3, "{mode:?}: the largest error is {worst} pixels");
        }
    }

    #[test]
    fn pins_reach_their_positions_and_the_mesh_stays_rigid() {
        // Both ends stay, and the center goes up.
        let pins = [pin(30.0, 60.0, 30.0, 60.0), pin(120.0, 60.0, 120.0, 20.0), pin(210.0, 60.0, 210.0, 60.0)];
        let stretch = |mode| {
            let mut p = Puppet::new(bar(800), &pins).unwrap();
            p.relax(mode, 200);
            for q in &pins {
                assert!((p.apply(q.from).unwrap() - q.to).len() < 0.1, "{mode:?}");
            }
            // The mean change of the edge length.
            let sum: f64 = p.mesh.edges.iter().map(|e| ((p.positions[e.0 as usize] - p.positions[e.1 as usize]).len() / p.mesh.step - 1.0).abs()).sum();
            sum / p.mesh.edges.len() as f64
        };
        let (rigid, normal, distort) = (stretch(Mode::Rigid), stretch(Mode::Normal), stretch(Mode::Distort));
        assert!(rigid < 0.12, "{rigid}");
        assert!(rigid <= normal + 1e-6 && normal <= distort + 1e-6, "{rigid} {normal} {distort}");
    }

    #[test]
    fn a_fixed_rotation_turns_the_image_around_the_pin() {
        let pins = [Pin { rotate: Some(90.0), ..pin(120.0, 60.0, 120.0, 60.0) }];
        let mut p = Puppet::new(bar(800), &pins).unwrap();
        p.relax(Mode::Rigid, 50);
        let q = p.apply(v2(180.0, 60.0)).unwrap();
        assert!((q - v2(120.0, 120.0)).len() < 0.01, "{q:?}");
        // One pin with a free rotation only moves the image.
        let mut p = Puppet::new(bar(400), &[pin(120.0, 60.0, 135.0, 70.0)]).unwrap();
        p.relax(Mode::Rigid, 50);
        assert!((p.apply(v2(40.0, 50.0)).unwrap() - v2(55.0, 60.0)).len() < 1e-3);
    }

    #[test]
    fn parts_without_a_pin_do_not_move() {
        let m = PuppetMesh::new(&IRect::new(0, 0, 200, 60), |x, y| y >= 10 && y < 50 && (x < 60 || x >= 140), 300, 2.0).unwrap();
        let mut p = Puppet::new(m, &[pin(20.0, 30.0, 30.0, 45.0)]).unwrap();
        p.relax(Mode::Normal, 20);
        assert!((p.apply(v2(170.0, 30.0)).unwrap() - v2(170.0, 30.0)).len() < 1e-9);
        assert!((p.apply(v2(40.0, 30.0)).unwrap() - v2(50.0, 45.0)).len() < 1e-3);
    }

    #[test]
    fn the_deformed_image_has_no_holes_and_the_depth_gives_the_order() {
        let s = Surface::new(240, 120, Rgba8::new(20, 90, 200, 255));
        let mesh = PuppetMesh::new(&IRect::new(0, 0, 240, 120), |_, _| true, 800, 2.0).unwrap();
        let mut p = Puppet::new(mesh, &[pin(20.0, 60.0, 20.0, 60.0), pin(120.0, 60.0, 120.0, 40.0), pin(220.0, 60.0, 200.0, 90.0)]).unwrap();
        p.relax(Mode::Normal, 50);
        let out = p.render_mesh().unwrap().render(&Rgba8Texture::new(&s, 0, 0, Edge::Transparent), IRect::new(-60, -80, 320, 240));
        // The image has the shape of an arch, so each column goes through it one time. Each
        // pixel between the first and the last opaque pixel of a column is opaque.
        let mut full = 0;
        for x in 0..380 {
            let column: Vec<[u8; 4]> = (0..320).map(|y| out.px[y * 380 + x]).collect();
            let (a, b) = (column.iter().position(|p| p[3] == 255), column.iter().rposition(|p| p[3] == 255));
            if let (Some(a), Some(b)) = (a, b) {
                assert!(column[a..=b].iter().all(|p| *p == [20, 90, 200, 255]), "column {x}");
                full += b - a + 1;
            }
        }
        assert!(full > 20_000, "{full}");

        // The right half of a bar folds over the left half.
        let mut s = Surface::blank(240, 120);
        for y in 40..80 {
            for x in 20..220 {
                s.set_pixel(x, y, if x < 120 { Rgba8::new(255, 0, 0, 255) } else { Rgba8::new(0, 255, 0, 255) });
            }
        }
        for (depth, green) in [(5.0, true), (-5.0, false)] {
            let pins = [
                pin(30.0, 60.0, 30.0, 60.0),
                pin(100.0, 60.0, 100.0, 60.0),
                Pin { depth, ..pin(150.0, 60.0, 90.0, 62.0) },
                Pin { depth, ..pin(210.0, 60.0, 30.0, 62.0) },
            ];
            let mut p = Puppet::new(bar(800), &pins).unwrap();
            p.relax(Mode::Normal, 50);
            let out = p.render_mesh().unwrap().render(&Rgba8Texture::new(&s, 0, 0, Edge::Transparent), IRect::new(0, 0, 240, 120));
            let c = out.get(45, 61);
            assert_eq!((c[1] == 255, c[0] == 0, c[3]), (green, green, 255), "{c:?}");
        }
    }

    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 240, 120, Rgba8::white());
        let mut l = crate::rt_core::doc::Layer::new_raster(0, b"x", 200, 40, Rgba8::new(10, 80, 160, 255));
        (l.offset_x, l.offset_y) = (20, 40);
        s.doc.add_layer(l);
        s
    }

    #[test]
    fn the_command_warps_the_layer_and_reports_the_error_of_the_pins() {
        let mut s = session();
        let pins = json!([{"x": 30, "y": 60}, {"x": 120, "y": 60, "toX": 120, "toY": 30, "rotate": "auto"}, {"x": 210, "y": 60, "rotate": 0, "depth": 1}]);
        for mode in MODES {
            for d in DENSITIES {
                let out = s.dispatch("edit.puppetWarp", &json!({"pins": pins, "mode": mode, "density": d})).unwrap();
                assert!(out["pinError"].as_f64().unwrap() < 0.2, "{mode} {d} {out}");
                s.undo();
            }
        }
        // Pins without a movement change nothing.
        let before = s.doc.layers[1].pixels.data.clone();
        s.dispatch("edit.puppetWarp", &json!({"pins": [{"x": 30, "y": 60}, {"x": 200, "y": 60}]})).unwrap();
        let worst = s.doc.layers[1].pixels.data.iter().zip(&before).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst <= Some(1), "{worst:?}");
        assert_eq!(s.past.len(), 1);
    }

    #[test]
    fn wrong_values_give_an_error_and_no_change() {
        let mut s = session();
        for v in [
            json!({}),
            json!({"pins": []}),
            json!({"pins": [{"x": 5}]}),
            json!({"pins": [{"x": 5, "y": 5}]}),
            json!({"pins": [{"x": "a", "y": 5}]}),
            json!({"pins": [{"x": 1e12, "y": 5}]}),
            json!({"pins": [{"x": 50, "y": 60, "rotate": "left"}]}),
            json!({"pins": [{"x": 50, "y": 60}, {"x": 50, "y": 60, "toX": 9}]}),
            json!({"pins": [{"x": 50, "y": 60}], "mode": "soft"}),
            json!({"pins": [{"x": 50, "y": 60}], "density": "most"}),
            json!({"pins": [{"x": 50, "y": 60}], "expansion": -1}),
        ] {
            assert!(s.dispatch("edit.puppetWarp", &v).is_err(), "{v}");
        }
        assert!(s.dispatch("edit.puppetWarp", &json!({})).unwrap_err().contains("`pins`"));
        s.doc.layers[1].pixels.data.fill(0);
        assert!(s.dispatch("edit.puppetWarp", &json!({"pins": [{"x": 50, "y": 60}]})).unwrap_err().contains("no visible pixels"));
        assert!(s.past.is_empty());
    }
}
