//! Triangulation of polygons with holes, and clean-up of contours that overlap.
//!
//! [`triangulate`] clips ears. Holes are connected to the outer ring first. The method always
//! ends: input that is not a simple polygon gives triangles, but they can overlap.
//!
//! [`clean_regions`] turns any set of closed contours into simple rings. It splits all edges at
//! their intersections on an integer grid, computes the winding number on both sides of each
//! edge, and keeps the edges between inside and outside.

use std::collections::HashMap;

use crate::studio5::outline::FillRule;

use super::math::{Vec3, vec3};

pub type P2 = [f64; 2];

const NONE: u32 = u32::MAX;

/// Twice the signed area of the triangle. A counterclockwise triangle is positive.
#[inline(always)]
fn orient(a: P2, b: P2, c: P2) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

/// The signed area of a ring. A counterclockwise ring is positive.
pub fn ring_area(ring: &[P2]) -> f64 {
    let Some(&o) = ring.first() else { return 0.0 };
    let mut sum = 0.0;
    for w in ring.windows(2) {
        sum += orient(o, w[0], w[1]);
    }
    sum * 0.5
}

struct Node {
    v: u32,
    p: P2,
    prev: u32,
    next: u32,
    alive: bool,
}

struct Clipper {
    n: Vec<Node>,
    out: Vec<[u32; 3]>,
    grid: Option<Grid>,
}

/// Vertices by cell, so that the ear test looks only at vertices near the triangle.
struct Grid {
    min: P2,
    inv: P2,
    nx: usize,
    ny: usize,
    start: Vec<u32>,
    items: Vec<u32>,
}

impl Grid {
    fn build(nodes: &[Node]) -> Grid {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for n in nodes {
            for k in 0..2 {
                lo[k] = lo[k].min(n.p[k]);
                hi[k] = hi[k].max(n.p[k]);
            }
        }
        let side = ((nodes.len() as f64).sqrt().ceil() as usize).clamp(1, 512);
        let inv = [0, 1].map(|k| if hi[k] > lo[k] { side as f64 / (hi[k] - lo[k]) } else { 0.0 });
        let mut g = Grid { min: lo, inv, nx: side, ny: side, start: vec![0; side * side + 1], items: vec![0; nodes.len()] };
        let cells: Vec<usize> = nodes.iter().map(|n| g.cell(n.p[0], 0) + g.cell(n.p[1], 1) * side).collect();
        for &c in &cells {
            g.start[c + 1] += 1;
        }
        for i in 0..side * side {
            g.start[i + 1] += g.start[i];
        }
        let mut fill = g.start.clone();
        for (i, &c) in cells.iter().enumerate() {
            g.items[fill[c] as usize] = i as u32;
            fill[c] += 1;
        }
        g
    }

    fn cell(&self, v: f64, axis: usize) -> usize {
        // A cast from a negative or not finite value gives 0.
        (((v - self.min[axis]) * self.inv[axis]) as usize).min(self.nx - 1)
    }
}

impl Clipper {
    fn at(&self, i: u32) -> P2 {
        self.n[i as usize].p
    }
    fn prev(&self, i: u32) -> u32 {
        self.n[i as usize].prev
    }
    fn next(&self, i: u32) -> u32 {
        self.n[i as usize].next
    }

    /// Adds a ring with the given direction and returns one of its nodes.
    fn add_ring(&mut self, ring: &[P2], first_index: u32, ccw: bool) -> Option<u32> {
        if ring.len() < 3 {
            return None;
        }
        let base = self.n.len() as u32;
        let count = ring.len() as u32;
        let forward = (ring_area(ring) >= 0.0) == ccw;
        for k in 0..count {
            let i = if forward { k } else { count - 1 - k };
            self.n.push(Node {
                v: first_index + i,
                p: ring[i as usize],
                prev: base + (k + count - 1) % count,
                next: base + (k + 1) % count,
                alive: true,
            });
        }
        Some(base)
    }

    fn remove(&mut self, i: u32) {
        let (p, q) = (self.prev(i), self.next(i));
        self.n[p as usize].next = q;
        self.n[q as usize].prev = p;
        self.n[i as usize].alive = false;
    }

    /// The angle at `i`: positive for a convex corner.
    fn corner(&self, i: u32) -> f64 {
        orient(self.at(self.prev(i)), self.at(i), self.at(self.next(i)))
    }

    /// True if the direction from `a` to `b` starts inside the polygon.
    fn locally_inside(&self, a: u32, b: P2) -> bool {
        let (pa, pp, pn) = (self.at(a), self.at(self.prev(a)), self.at(self.next(a)));
        if orient(pp, pa, pn) > 0.0 {
            orient(pa, b, pn) <= 0.0 && orient(pa, pp, b) <= 0.0
        } else {
            orient(pa, b, pp) > 0.0 || orient(pa, pn, b) > 0.0
        }
    }

    /// Connects `a` and `b` with two coincident edges. This joins two rings, or splits one ring
    /// into two. Returns the copy of `b`.
    fn split(&mut self, a: u32, b: u32) -> u32 {
        let (a2, b2) = (self.n.len() as u32, self.n.len() as u32 + 1);
        let (an, bp) = (self.next(a), self.prev(b));
        self.n.push(Node { v: self.n[a as usize].v, p: self.at(a), prev: b2, next: an, alive: true });
        self.n.push(Node { v: self.n[b as usize].v, p: self.at(b), prev: bp, next: a2, alive: true });
        self.n[a as usize].next = b;
        self.n[b as usize].prev = a;
        self.n[an as usize].prev = a2;
        self.n[bp as usize].next = b2;
        b2
    }

    /// Finds a vertex of the outer ring that the leftmost vertex of a hole can see.
    fn bridge(&self, hole: u32, outer: u32) -> Option<u32> {
        let h = self.at(hole);
        let mut best: Option<u32> = None;
        let mut qx = f64::NEG_INFINITY;
        let mut p = outer;
        // The nearest edge to the left of the hole. Its end with the smaller x is a candidate.
        loop {
            let q = self.next(p);
            let (a, b) = (self.at(p), self.at(q));
            if a == h && self.locally_inside(p, self.at(self.next(hole))) {
                return Some(p);
            }
            if h[1] <= a[1] && h[1] >= b[1] && a[1] != b[1] {
                let x = a[0] + (h[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                if x <= h[0] && x > qx {
                    qx = x;
                    best = Some(if a[0] < b[0] { p } else { q });
                }
            }
            p = q;
            if p == outer {
                break;
            }
        }
        let mut m = best?;
        // Vertices inside the triangle of the hole vertex, the intersection and the candidate
        // hide the candidate. Take the one with the smallest angle to the ray.
        let c = self.at(m);
        let stop = m;
        let mut tan_min = f64::INFINITY;
        p = m;
        loop {
            let v = self.at(p);
            if h[0] >= v[0] && v[0] >= c[0] && h[0] != v[0] {
                let (left, right) = if h[1] < c[1] { ([h[0], h[1]], [qx, h[1]]) } else { ([qx, h[1]], [h[0], h[1]]) };
                if in_triangle(left, c, right, v) || in_triangle(right, c, left, v) {
                    let tan = (h[1] - v[1]).abs() / (h[0] - v[0]);
                    let mv = self.at(m);
                    if self.locally_inside(p, h)
                        && (tan < tan_min || (tan == tan_min && (v[0] > mv[0] || (v[0] == mv[0] && self.sector_contains(m, p)))))
                    {
                        m = p;
                        tan_min = tan;
                    }
                }
            }
            p = self.next(p);
            if p == stop {
                break;
            }
        }
        Some(m)
    }

    /// True if the angle at `m` contains the angle at `p`. Both nodes have the same position.
    fn sector_contains(&self, m: u32, p: u32) -> bool {
        let c = self.at(m);
        orient(self.at(self.prev(m)), c, self.at(self.prev(p))) > 0.0 && orient(self.at(self.next(p)), c, self.at(self.next(m))) > 0.0
    }

    fn is_ear(&self, b: u32) -> bool {
        let (ia, ic) = (self.prev(b), self.next(b));
        let (pa, pb, pc) = (self.at(ia), self.at(b), self.at(ic));
        // Not `<= 0.0`, so that NaN is not an ear.
        if !(orient(pa, pb, pc) > 0.0) {
            return false;
        }
        let blocks = |i: u32| {
            let n = &self.n[i as usize];
            n.alive
                && i != ia
                && i != b
                && i != ic
                && n.p != pa
                && n.p != pb
                && n.p != pc
                && in_triangle(pa, pb, pc, n.p)
                && self.corner(i) <= 0.0
        };
        if let Some(g) = &self.grid {
            let (x0, x1) = (pa[0].min(pb[0]).min(pc[0]), pa[0].max(pb[0]).max(pc[0]));
            let (y0, y1) = (pa[1].min(pb[1]).min(pc[1]), pa[1].max(pb[1]).max(pc[1]));
            for cy in g.cell(y0, 1)..=g.cell(y1, 1).min(g.ny - 1) {
                let (s, e) = (g.start[cy * g.nx + g.cell(x0, 0)], g.start[cy * g.nx + g.cell(x1, 0) + 1]);
                if g.items[s as usize..e as usize].iter().any(|&i| blocks(i)) {
                    return false;
                }
            }
            true
        } else {
            let mut p = self.next(ic);
            while p != ia {
                if blocks(p) {
                    return false;
                }
                p = self.next(p);
            }
            true
        }
    }

    fn clip(&mut self, b: u32) {
        let (a, c) = (self.prev(b), self.next(b));
        self.out.push([self.n[a as usize].v, self.n[b as usize].v, self.n[c as usize].v]);
        self.remove(b);
    }

    fn run(&mut self, start: u32, depth: usize) {
        let mut ear = start;
        let mut stop = start;
        let mut filtered = false;
        while self.prev(ear) != self.next(ear) {
            let next = self.next(ear);
            if self.is_ear(ear) {
                self.clip(ear);
                // Skip one vertex. This gives fewer thin triangles.
                ear = self.next(next);
                stop = ear;
                filtered = false;
                continue;
            }
            ear = next;
            if ear != stop {
                continue;
            }
            // No ear is left. This occurs only for input that is not a simple polygon.
            if !filtered {
                filtered = true;
                match self.filter(ear) {
                    Some(e) => {
                        ear = e;
                        stop = e;
                        continue;
                    }
                    None => return,
                }
            }
            if depth < 32 {
                if let Some((a, b)) = self.find_diagonal(ear) {
                    let c = self.split(a, b);
                    self.grid = None;
                    self.run(a, depth + 1);
                    self.run(c, depth + 1);
                    return;
                }
            }
            // Last resort: cut the corner with the largest area.
            let mut best = (ear, f64::NEG_INFINITY);
            let mut p = ear;
            loop {
                let a = self.corner(p);
                if a > best.1 {
                    best = (p, a);
                }
                p = self.next(p);
                if p == ear {
                    break;
                }
            }
            let after = self.next(best.0);
            if best.1 > 0.0 {
                self.clip(best.0);
            } else {
                self.remove(best.0);
            }
            ear = after;
            stop = after;
            filtered = false;
        }
    }

    /// Removes vertices that have no area. Returns a node of the ring, or `None` if nothing is left.
    fn filter(&mut self, start: u32) -> Option<u32> {
        let mut p = start;
        let mut end = start;
        loop {
            let q = self.next(p);
            if self.prev(p) == q {
                return None;
            }
            if self.at(p) == self.at(q) || self.corner(p) == 0.0 {
                // Look at the previous vertex again, because its corner changes.
                let before = self.prev(p);
                self.remove(p);
                p = before;
                end = before;
            } else {
                p = q;
                if p == end {
                    return Some(end);
                }
            }
        }
    }

    fn find_diagonal(&self, start: u32) -> Option<(u32, u32)> {
        let mut ring = Vec::new();
        let mut p = start;
        loop {
            ring.push(p);
            p = self.next(p);
            if p == start {
                break;
            }
            // The search is cubic, so large rings use the last resort in `run`.
            if ring.len() > 100 {
                return None;
            }
        }
        let n = ring.len();
        for i in 0..n {
            for j in i + 2..n {
                if i == 0 && j == n - 1 {
                    continue;
                }
                let (a, b) = (ring[i], ring[j]);
                let (pa, pb) = (self.at(a), self.at(b));
                if pa == pb || !self.locally_inside(a, pb) || !self.locally_inside(b, pa) {
                    continue;
                }
                let crosses = (0..n).any(|k| {
                    let (u, v) = (ring[k], ring[(k + 1) % n]);
                    if u == a || v == a || u == b || v == b {
                        return false;
                    }
                    let (pu, pv) = (self.at(u), self.at(v));
                    let (d1, d2) = (orient(pa, pb, pu), orient(pa, pb, pv));
                    let (d3, d4) = (orient(pu, pv, pa), orient(pu, pv, pb));
                    (d1 > 0.0) != (d2 > 0.0) && (d3 > 0.0) != (d4 > 0.0)
                });
                if !crosses {
                    return Some((a, b));
                }
            }
        }
        None
    }
}

/// True if `p` is inside the counterclockwise triangle or on its border.
#[inline(always)]
fn in_triangle(a: P2, b: P2, c: P2, p: P2) -> bool {
    orient(a, b, p) >= 0.0 && orient(b, c, p) >= 0.0 && orient(c, a, p) >= 0.0
}

/// Triangulates one polygon. The first ring is the outer border and the other rings are holes.
/// The direction of the rings has no meaning. The indices count the points of all rings in
/// order. The triangles are counterclockwise.
pub fn triangulate(rings: &[Vec<P2>]) -> Vec<[u32; 3]> {
    let total: usize = rings.iter().map(|r| r.len()).sum();
    let Some(first) = rings.first() else { return Vec::new() };
    if first.len() < 3 || total >= (NONE / 4) as usize || rings.iter().flatten().any(|p| !p[0].is_finite() || !p[1].is_finite()) {
        return Vec::new();
    }
    let mut c = Clipper { n: Vec::with_capacity(total + rings.len() * 2), out: Vec::with_capacity(total), grid: None };
    let Some(mut outer) = c.add_ring(first, 0, true) else { return Vec::new() };
    let mut offset = first.len() as u32;
    let mut holes: Vec<u32> = Vec::new();
    for ring in &rings[1..] {
        if let Some(start) = c.add_ring(ring, offset, false) {
            // The leftmost vertex, and the lowest of these.
            let mut best = start;
            for i in start..start + ring.len() as u32 {
                if c.at(i) < c.at(best) {
                    best = i;
                }
            }
            holes.push(best);
        }
        offset += ring.len() as u32;
    }
    holes.sort_by(|&a, &b| c.at(a).partial_cmp(&c.at(b)).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b)));
    for h in holes {
        if let Some(m) = c.bridge(h, outer) {
            outer = c.split(m, h);
        }
    }
    if c.n.len() > 80 {
        c.grid = Some(Grid::build(&c.n));
    }
    c.run(outer, 0);
    c.out
}

/// The normal of a polygon with the length of twice its area (Newell's method).
pub fn newell_normal(points: &[Vec3]) -> Vec3 {
    let Some(&o) = points.first() else { return Vec3::ZERO };
    let mut n = [0.0f64; 3];
    for i in 0..points.len() {
        let (a, b) = (points[i] - o, points[(i + 1) % points.len()] - o);
        let (a, b) = ([a.x as f64, a.y as f64, a.z as f64], [b.x as f64, b.y as f64, b.z as f64]);
        n[0] += (a[1] - b[1]) * (a[2] + b[2]);
        n[1] += (a[2] - b[2]) * (a[0] + b[0]);
        n[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    vec3(n[0] as f32, n[1] as f32, n[2] as f32)
}

/// Triangulates a face of a 3D model. The triangles have the direction of the face.
pub fn triangulate_face(points: &[Vec3], out: &mut Vec<[u32; 3]>) {
    match points.len() {
        0..=2 => return,
        3 => return out.push([0, 1, 2]),
        4 => {
            // Both triangles must point to the same side. A concave quad allows one diagonal only.
            let e = |a: usize, b: usize, c: usize| (points[b] - points[a]).cross(points[c] - points[a]);
            if e(0, 1, 2).dot(e(0, 2, 3)) > 0.0 {
                return out.extend([[0, 1, 2], [0, 2, 3]]);
            }
            if e(1, 2, 3).dot(e(1, 3, 0)) > 0.0 {
                return out.extend([[1, 2, 3], [1, 3, 0]]);
            }
        }
        _ => {}
    }
    let n = newell_normal(points).normalized();
    let fan = |out: &mut Vec<[u32; 3]>| out.extend((1..points.len() as u32 - 1).map(|i| [0, i, i + 1]));
    if n == Vec3::ZERO || !n.is_finite() {
        return fan(out);
    }
    let (u, v) = n.basis();
    let o = points[0];
    let ring: Vec<P2> = points
        .iter()
        .map(|&p| {
            let d = p - o;
            [d.dot(u) as f64, d.dot(v) as f64]
        })
        .collect();
    let tris = triangulate(&[ring]);
    if tris.is_empty() { fan(out) } else { out.extend(tris) }
}

/// One connected area: a counterclockwise outer ring and clockwise holes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Region {
    pub outer: Vec<P2>,
    pub holes: Vec<Vec<P2>>,
}

impl Region {
    pub fn area(&self) -> f64 {
        ring_area(&self.outer) + self.holes.iter().map(|h| ring_area(h)).sum::<f64>()
    }

    pub fn rings(&self) -> impl Iterator<Item = &Vec<P2>> {
        std::iter::once(&self.outer).chain(&self.holes)
    }

    pub fn triangulate(&self) -> Vec<[u32; 3]> {
        triangulate(&self.rings().cloned().collect::<Vec<_>>())
    }
}

type I2 = (i64, i64);

/// Largest number of edges for [`clean_regions`].
pub const MAX_EDGES: usize = 40_000;
/// The grid has this number of steps along the longer side. Products of two differences are
/// exact in `f64` and in `i64`.
const GRID: f64 = (1u64 << 25) as f64;

fn cross_i(a: I2, b: I2, c: I2) -> i64 {
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}

/// Splits edges at all points where they meet. Returns false if edges still cross at the end.
fn split_edges(edges: &mut Vec<(I2, I2)>) -> bool {
    for _ in 0..12 {
        // Sort by the left end. Then only edges with overlapping x ranges are compared.
        edges.sort_unstable_by_key(|(a, b)| (a.0.min(b.0), a.1.min(b.1), *a, *b));
        let mut cuts: HashMap<usize, Vec<I2>> = HashMap::new();
        for i in 0..edges.len() {
            let (a, b) = edges[i];
            let (max_x, min_y, max_y) = (a.0.max(b.0), a.1.min(b.1), a.1.max(b.1));
            for (j, &(c, d)) in edges.iter().enumerate().skip(i + 1) {
                if c.0.min(d.0) > max_x {
                    break;
                }
                if c.1.min(d.1) > max_y || c.1.max(d.1) < min_y {
                    continue;
                }
                let (d1, d2) = (cross_i(a, b, c), cross_i(a, b, d));
                let (d3, d4) = (cross_i(c, d, a), cross_i(c, d, b));
                let mut cut = |k: usize, p: I2| {
                    let (u, v) = edges[k];
                    if p != u && p != v {
                        cuts.entry(k).or_default().push(p);
                    }
                };
                // An end of one edge that lies on the other edge.
                let on = |u: I2, v: I2, p: I2| p.0 >= u.0.min(v.0) && p.0 <= u.0.max(v.0) && p.1 >= u.1.min(v.1) && p.1 <= u.1.max(v.1);
                if d1 == 0 && on(a, b, c) {
                    cut(i, c);
                }
                if d2 == 0 && on(a, b, d) {
                    cut(i, d);
                }
                if d3 == 0 && on(c, d, a) {
                    cut(j, a);
                }
                if d4 == 0 && on(c, d, b) {
                    cut(j, b);
                }
                if (d1 > 0) != (d2 > 0) && d1 != 0 && d2 != 0 && (d3 > 0) != (d4 > 0) && d3 != 0 && d4 != 0 {
                    let t = d3 as f64 / (d3 as f64 - d4 as f64);
                    let p = (a.0 + ((b.0 - a.0) as f64 * t).round() as i64, a.1 + ((b.1 - a.1) as f64 * t).round() as i64);
                    cut(i, p);
                    cut(j, p);
                }
            }
        }
        if cuts.is_empty() {
            return true;
        }
        let mut next = Vec::with_capacity(edges.len() + cuts.len() * 2);
        for (i, &(a, b)) in edges.iter().enumerate() {
            match cuts.get_mut(&i) {
                None => next.push((a, b)),
                Some(points) => {
                    let key = |p: &I2| (p.0 - a.0) as i128 * (b.0 - a.0) as i128 + (p.1 - a.1) as i128 * (b.1 - a.1) as i128;
                    points.sort_by_key(key);
                    points.dedup();
                    let mut from = a;
                    for &p in points.iter().chain([&b]) {
                        if p != from {
                            next.push((from, p));
                            from = p;
                        }
                    }
                }
            }
        }
        if next.len() > MAX_EDGES * 4 {
            return false;
        }
        *edges = next;
    }
    false
}

/// Converts closed contours into simple regions without overlaps. The outer rings are
/// counterclockwise. Vertices on a straight line are removed.
pub fn clean_regions(contours: &[Vec<P2>], rule: FillRule) -> Result<Vec<Region>, String> {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    let mut count = 0usize;
    for p in contours.iter().flatten() {
        if !p[0].is_finite() || !p[1].is_finite() {
            return Err("The outline has a coordinate that is not finite".into());
        }
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
        count += 1;
    }
    let size = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    if count < 3 || !(size > 0.0) {
        return Ok(Vec::new());
    }
    if count > MAX_EDGES {
        return Err(format!("The outline has {count} points. The limit is {MAX_EDGES}."));
    }
    let scale = GRID / size;
    let snap = |p: P2| -> I2 { (((p[0] - lo[0]) * scale).round() as i64, ((p[1] - lo[1]) * scale).round() as i64) };
    let mut edges: Vec<(I2, I2)> = Vec::with_capacity(count);
    for c in contours {
        for i in 0..c.len() {
            let (a, b) = (snap(c[i]), snap(c[(i + 1) % c.len()]));
            if a != b {
                edges.push((a, b));
            }
        }
    }
    if !split_edges(&mut edges) {
        return Err("The outline is too complex".into());
    }
    // Edges between the same points form one edge with a sum of directions.
    let mut sums: HashMap<(I2, I2), (i32, u32)> = HashMap::new();
    for &(a, b) in &edges {
        let (key, dir) = if a < b { ((a, b), 1) } else { ((b, a), -1) };
        let e = sums.entry(key).or_default();
        e.0 += dir;
        e.1 += 1;
    }
    let mut unique: Vec<(I2, I2, i32, bool)> = sums.into_iter().map(|((a, b), (s, n))| (a, b, s, n % 2 == 1)).collect();
    unique.sort_unstable();
    let inside = |winding: i32, odd: bool| match rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => odd,
    };
    // For each edge, count the edges to the right of its center (or above, for a horizontal edge).
    use rayon::prelude::*;
    let border: Vec<(I2, I2)> = unique
        .par_iter()
        .enumerate()
        .filter_map(|(i, &(a, b, sum, odd))| {
            let horizontal = a.1 == b.1;
            // Twice the center, so that it stays on the grid.
            let m = (a.0 + b.0, a.1 + b.1);
            let (mut w, mut parity) = (0i32, false);
            for (j, &(c, d, s, o)) in unique.iter().enumerate() {
                if i == j {
                    continue;
                }
                // Swap the axes for a horizontal edge. The ray then goes to the right in both cases.
                let t = |p: I2| if horizontal { (2 * p.1, 2 * p.0) } else { (2 * p.0, 2 * p.1) };
                let (c, d, q) = (t(c), t(d), if horizontal { (m.1, m.0) } else { m });
                if (c.1 <= q.1) == (d.1 <= q.1) {
                    continue;
                }
                let up = d.1 > c.1;
                let side = (d.0 - c.0) * (q.1 - c.1) - (d.1 - c.1) * (q.0 - c.0);
                // The crossing is on the right if the point is on the left of the upward edge.
                if (side > 0) == up {
                    w += if up { s } else { -s };
                    parity ^= o;
                }
            }
            if horizontal {
                // The exchange of the axes mirrors the plane, so the direction changes.
                w = -w;
            }
            // `w` is the winding number on the side of the ray: right of an edge that goes up,
            // or above a horizontal edge.
            let (ray_side, other_side) = ((w, parity), if horizontal { (w - sum, parity ^ odd) } else { (w + if b.1 > a.1 { sum } else { -sum }, parity ^ odd) });
            let (r, o) = (inside(ray_side.0, ray_side.1), inside(other_side.0, other_side.1));
            if r == o {
                return None;
            }
            // `a < b`, so a horizontal edge goes to the right, and the ray side is on its left.
            let ray_is_left = horizontal || b.1 < a.1;
            Some(if r == ray_is_left { (a, b) } else { (b, a) })
        })
        .collect();
    // Connect the edges. At a point with several edges, turn clockwise from the incoming edge,
    // so that areas that touch at a point stay separate.
    let mut out_edges: HashMap<I2, Vec<usize>> = HashMap::new();
    for (i, e) in border.iter().enumerate() {
        out_edges.entry(e.0).or_default().push(i);
    }
    let mut used = vec![false; border.len()];
    let mut rings: Vec<Vec<I2>> = Vec::new();
    for start in 0..border.len() {
        if used[start] {
            continue;
        }
        let mut ring = Vec::new();
        let mut e = start;
        loop {
            used[e] = true;
            let (u, v) = border[e];
            ring.push(u);
            let back = (u.0 - v.0, u.1 - v.1);
            let next = out_edges
                .get(&v)
                .into_iter()
                .flatten()
                .copied()
                .filter(|&k| k == start || !used[k])
                .min_by(|&x, &y| clockwise_order(back, sub(border[x].1, v), sub(border[y].1, v)));
            match next {
                Some(k) if k != start => e = k,
                _ => break,
            }
        }
        let ring = simplify_ring(&ring);
        if ring.len() >= 3 {
            rings.push(ring);
        }
    }
    let to_f = |r: &[I2]| -> Vec<P2> { r.iter().map(|p| [p.0 as f64, p.1 as f64]).collect() };
    let mut outers: Vec<(f64, Region)> = Vec::new();
    let mut holes: Vec<Vec<P2>> = Vec::new();
    for r in &rings {
        let ring = to_f(r);
        let area = ring_area(&ring);
        if area > 0.0 {
            outers.push((area, Region { outer: ring, holes: Vec::new() }));
        } else if area < 0.0 {
            holes.push(ring);
        }
    }
    outers.sort_by(|a, b| a.0.total_cmp(&b.0));
    for h in holes {
        let mid = [(h[0][0] + h[1][0]) * 0.5, (h[0][1] + h[1][1]) * 0.5];
        if let Some((_, r)) = outers.iter_mut().find(|(_, r)| point_in_ring(&r.outer, mid)) {
            r.holes.push(h);
        }
    }
    let back = |p: &mut P2| *p = [p[0] / scale + lo[0], p[1] / scale + lo[1]];
    let mut out: Vec<Region> = outers.into_iter().map(|(_, r)| r).collect();
    for r in &mut out {
        r.outer.iter_mut().for_each(back);
        r.holes.iter_mut().flatten().for_each(back);
    }
    // A stable order: from left to right, then from bottom to top.
    out.sort_by(|a, b| {
        let k = |r: &Region| r.outer.iter().fold([f64::INFINITY; 2], |m, p| [m[0].min(p[0]), m[1].min(p[1])]);
        k(a).partial_cmp(&k(b)).unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(out)
}

fn sub(a: I2, b: I2) -> I2 {
    (a.0 - b.0, a.1 - b.1)
}

/// Orders two directions by the clockwise angle from `from`.
fn clockwise_order(from: I2, a: I2, b: I2) -> std::cmp::Ordering {
    let half = |d: I2| {
        let c = from.0 as i128 * d.1 as i128 - from.1 as i128 * d.0 as i128;
        let dot = from.0 as i128 * d.0 as i128 + from.1 as i128 * d.1 as i128;
        // 0: right side of `from` (clockwise angle below 180 degrees), 1: the opposite direction
        // or the left side, 2: the same direction.
        if c < 0 {
            0
        } else if c > 0 || dot < 0 {
            1
        } else {
            2
        }
    };
    half(a).cmp(&half(b)).then_with(|| {
        let c = a.0 as i128 * b.1 as i128 - a.1 as i128 * b.0 as i128;
        // `b` is clockwise from `a` if the cross product is negative. Then `a` comes first.
        c.cmp(&0)
    })
}

/// Removes vertices on a straight line between their neighbors.
fn simplify_ring(ring: &[I2]) -> Vec<I2> {
    let mut r: Vec<I2> = ring.to_vec();
    loop {
        let n = r.len();
        if n < 3 {
            return Vec::new();
        }
        let keep: Vec<I2> = (0..n).filter(|&i| cross_i(r[(i + n - 1) % n], r[i], r[(i + 1) % n]) != 0).map(|i| r[i]).collect();
        if keep.len() == n {
            return r;
        }
        r = keep;
    }
}

pub fn point_in_ring(ring: &[P2], p: P2) -> bool {
    let mut inside = false;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        if (a[1] <= p[1]) != (b[1] <= p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
            inside = !inside;
        }
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tri_sum(rings: &[Vec<P2>], tris: &[[u32; 3]]) -> f64 {
        let pts: Vec<P2> = rings.iter().flatten().copied().collect();
        tris.iter()
            .map(|t| {
                let a = orient(pts[t[0] as usize], pts[t[1] as usize], pts[t[2] as usize]) * 0.5;
                assert!(a >= 0.0, "a triangle has the wrong direction");
                a
            })
            .sum()
    }

    fn area_of(rings: &[Vec<P2>]) -> f64 {
        ring_area(&rings[0]).abs() - rings[1..].iter().map(|r| ring_area(r).abs()).sum::<f64>()
    }

    fn circle(cx: f64, cy: f64, r: f64, n: usize, ccw: bool) -> Vec<P2> {
        (0..n)
            .map(|i| {
                let a = i as f64 / n as f64 * std::f64::consts::TAU * if ccw { 1.0 } else { -1.0 };
                [cx + r * a.cos(), cy + r * a.sin()]
            })
            .collect()
    }

    /// Small deterministic random numbers for tests.
    fn rng(seed: &mut u64) -> f64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 33) as f64) / (1u64 << 31) as f64
    }

    #[test]
    fn a_concave_polygon_keeps_its_area() {
        let l = vec![[0.0, 0.0], [4.0, 0.0], [4.0, 1.0], [1.0, 1.0], [1.0, 3.0], [0.0, 3.0]];
        let t = triangulate(&[l.clone()]);
        assert_eq!(t.len(), 4);
        assert!((tri_sum(&[l], &t) - 6.0).abs() < 1e-12);
        // Clockwise input gives counterclockwise triangles too.
        let cw: Vec<P2> = vec![[0.0, 3.0], [1.0, 3.0], [1.0, 1.0], [4.0, 1.0], [4.0, 0.0], [0.0, 0.0]];
        let t = triangulate(&[cw.clone()]);
        assert!((tri_sum(&[cw], &t) - 6.0).abs() < 1e-12);
    }

    #[test]
    fn polygons_with_holes_keep_their_area_and_vertex_count() {
        let rings = vec![
            circle(0.0, 0.0, 10.0, 64, true),
            circle(-4.0, 0.0, 2.0, 24, true),
            circle(4.0, 1.0, 3.0, 40, false),
            circle(0.0, -6.0, 1.5, 16, true),
            circle(0.0, 6.0, 1.5, 16, false),
        ];
        let n: usize = rings.iter().map(|r| r.len()).sum();
        let t = triangulate(&rings);
        // Euler: a polygon with n vertices and h holes has n + 2h - 2 triangles.
        assert_eq!(t.len(), n + 2 * 4 - 2);
        let (a, b) = (tri_sum(&rings, &t), area_of(&rings));
        assert!((a - b).abs() < 1e-9 * b, "{a} {b}");
    }

    #[test]
    fn random_star_polygons_keep_their_area() {
        let mut seed = 7;
        for k in 0..200 {
            let n = 5 + k * 3 % 300;
            let ring: Vec<P2> = (0..n)
                .map(|i| {
                    let a = i as f64 / n as f64 * std::f64::consts::TAU;
                    let r = 1.0 + 9.0 * rng(&mut seed);
                    [r * a.cos(), r * a.sin()]
                })
                .collect();
            let rings = [ring];
            let t = triangulate(&rings);
            assert_eq!(t.len(), n - 2, "polygon {k}");
            let (a, b) = (tri_sum(&rings, &t), area_of(&rings));
            assert!((a - b).abs() < 1e-9 * b, "polygon {k}: {a} {b}");
        }
    }

    #[test]
    fn a_large_comb_is_fast_and_exact() {
        let n = 5000;
        let mut ring: Vec<P2> = vec![[0.0, 0.0], [n as f64, 0.0]];
        for i in (0..n).rev() {
            ring.push([i as f64 + 0.9, 10.0]);
            ring.push([i as f64 + 0.5, 1.0]);
        }
        let rings = [ring];
        let t = triangulate(&rings);
        assert_eq!(t.len(), rings[0].len() - 2);
        let (a, b) = (tri_sum(&rings, &t), area_of(&rings));
        assert!((a - b).abs() < 1e-9 * b);
    }

    #[test]
    fn invalid_polygons_end_without_panic() {
        let nan = vec![[0.0, 0.0], [f64::NAN, 1.0], [1.0, 1.0]];
        assert!(triangulate(&[nan]).is_empty());
        assert!(triangulate(&[]).is_empty());
        assert!(triangulate(&[vec![[0.0, 0.0], [1.0, 0.0]]]).is_empty());
        // All points on one line, all points equal, a bow tie, and random points.
        let _ = triangulate(&[(0..50).map(|i| [i as f64, 2.0 * i as f64]).collect()]);
        let _ = triangulate(&[vec![[1.0, 1.0]; 40]]);
        let _ = triangulate(&[vec![[0.0, 0.0], [2.0, 2.0], [2.0, 0.0], [0.0, 2.0]]]);
        let mut seed = 3;
        for _ in 0..60 {
            let ring: Vec<P2> = (0..90).map(|_| [(rng(&mut seed) * 8.0).round(), (rng(&mut seed) * 8.0).round()]).collect();
            let hole: Vec<P2> = (0..9).map(|_| [(rng(&mut seed) * 8.0).round(), (rng(&mut seed) * 8.0).round()]).collect();
            let t = triangulate(&[ring, hole]);
            assert!(t.iter().flatten().all(|&i| i < 99));
        }
    }

    #[test]
    fn faces_of_a_model_keep_their_direction() {
        // A concave quad on a tilted plane. Only one diagonal is valid.
        let p = [vec3(0.0, 0.0, 0.0), vec3(4.0, 0.0, 4.0), vec3(1.0, 1.0, 1.0), vec3(0.0, 4.0, 0.0)];
        let n = newell_normal(&p);
        for shift in 0..4 {
            let q: Vec<Vec3> = (0..4).map(|i| p[(i + shift) % 4]).collect();
            let mut t = Vec::new();
            triangulate_face(&q, &mut t);
            assert_eq!(t.len(), 2);
            let mut sum = 0.0;
            for f in &t {
                let c = (q[f[1] as usize] - q[f[0] as usize]).cross(q[f[2] as usize] - q[f[0] as usize]);
                assert!(c.dot(n) > 0.0);
                sum += c.length();
            }
            assert!((sum - n.length()).abs() < 1e-5);
        }
        let mut t = Vec::new();
        triangulate_face(&[Vec3::ZERO; 6], &mut t);
        assert_eq!(t.len(), 4);
    }

    #[test]
    fn overlapping_contours_become_simple_regions() {
        let sq = |x: f64, y: f64, s: f64| vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]];
        // Two squares with the same direction: the union has 7 square units.
        let r = clean_regions(&[sq(0.0, 0.0, 2.0), sq(1.0, 1.0, 2.0)], FillRule::NonZero).unwrap();
        assert_eq!(r.len(), 1);
        assert!((r[0].area() - 7.0).abs() < 1e-5);
        assert_eq!(r[0].outer.len(), 8);
        // Even-odd removes the common part, and the two parts touch at two points.
        let r = clean_regions(&[sq(0.0, 0.0, 2.0), sq(1.0, 1.0, 2.0)], FillRule::EvenOdd).unwrap();
        assert_eq!(r.len(), 2);
        assert!((r.iter().map(Region::area).sum::<f64>() - 6.0).abs() < 1e-5);
        // A hole with the opposite direction, and an island in the hole.
        let mut hole = sq(1.0, 1.0, 4.0);
        hole.reverse();
        let r = clean_regions(&[sq(0.0, 0.0, 6.0), hole, sq(2.0, 2.0, 1.0)], FillRule::NonZero).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].holes.len(), 1);
        assert!((r[0].area() - 20.0).abs() < 1e-5 && (r[1].area() - 1.0).abs() < 1e-5);
        // A bow tie has two triangles.
        let r = clean_regions(&[vec![[0.0, 0.0], [2.0, 2.0], [2.0, 0.0], [0.0, 2.0]]], FillRule::NonZero).unwrap();
        assert_eq!(r.len(), 2);
        assert!((r.iter().map(Region::area).sum::<f64>() - 2.0).abs() < 1e-6);
        // A square inside a square with the same direction disappears for the nonzero rule.
        let r = clean_regions(&[sq(0.0, 0.0, 6.0), sq(1.0, 1.0, 2.0)], FillRule::NonZero).unwrap();
        assert_eq!((r.len(), r[0].holes.len()), (1, 0));
    }

    #[test]
    fn clean_regions_agree_with_the_rasterizer() {
        use crate::studio5::outline::fill_polygons;
        let mut seed = 11;
        for k in 0..40 {
            let contours: Vec<Vec<P2>> = (0..3)
                .map(|_| (0..(4 + k % 9)).map(|_| [rng(&mut seed) * 60.0 + 2.0, rng(&mut seed) * 60.0 + 2.0]).collect())
                .collect();
            for rule in [FillRule::NonZero, FillRule::EvenOdd] {
                let regions = clean_regions(&contours, rule).unwrap();
                let area: f64 = regions.iter().map(Region::area).sum();
                let polys: Vec<Vec<(f32, f32)>> = contours.iter().map(|c| c.iter().map(|p| (p[0] as f32, p[1] as f32)).collect()).collect();
                let mask = fill_polygons(&polys, 64, 64, rule);
                let raster: f64 = mask.data.iter().map(|&v| v as f64 / 255.0).sum();
                assert!((area - raster).abs() < 0.01 * raster + 2.0, "case {k} {rule:?}: {area} {raster}");
                // The triangles cover exactly this area.
                let mut sum = 0.0;
                for r in &regions {
                    let rings: Vec<Vec<P2>> = r.rings().cloned().collect();
                    let t = r.triangulate();
                    sum += tri_sum(&rings, &t);
                }
                assert!((sum - area).abs() < 1e-6 * area.max(1.0), "case {k} {rule:?}: {sum} {area}");
            }
        }
    }
}
