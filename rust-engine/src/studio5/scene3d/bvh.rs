//! Bounding volume hierarchies for rays.
//!
//! The builder uses the surface area heuristic with bins. Nodes have four children, so that the
//! compiler can test four boxes with vector instructions. The triangle test is watertight
//! (Woop, Benthin, Wald 2013): a ray cannot pass between two triangles with a common edge.

use super::math::{Aabb, Ray, Vec3, vec3};

const EMPTY: u32 = u32::MAX;
const BINS: usize = 16;
const LEAF: usize = 4;
/// Below this depth the builder divides at the median. This limits the stack of a traversal.
const SAH_DEPTH: usize = 40;
const STACK: usize = 256;

#[derive(Clone, Copy, Debug)]
#[repr(align(64))]
struct Node4 {
    lo: [[f32; 4]; 3],
    hi: [[f32; 4]; 3],
    /// Index of a node, or the first primitive of a leaf.
    child: [u32; 4],
    /// Number of primitives in a leaf. 0 is an inner node.
    count: [u32; 4],
}

impl Node4 {
    const NEW: Node4 = Node4 { lo: [[f32::INFINITY; 4]; 3], hi: [[f32::NEG_INFINITY; 4]; 3], child: [EMPTY; 4], count: [0; 4] };

    fn set(&mut self, i: usize, b: &Aabb) {
        for (k, (lo, hi)) in [(b.min.x, b.max.x), (b.min.y, b.max.y), (b.min.z, b.max.z)].into_iter().enumerate() {
            self.lo[k][i] = lo;
            self.hi[k][i] = hi;
        }
    }
}

#[derive(Clone, Copy)]
struct Prim {
    b: Aabb,
    id: u32,
}

impl Prim {
    fn center(&self) -> Vec3 {
        (self.b.min + self.b.max) * 0.5
    }
}

enum Build {
    Leaf { b: Aabb, start: u32, count: u32 },
    Inner { b: Aabb, kids: Box<[Build; 2]> },
}

impl Build {
    fn bounds(&self) -> &Aabb {
        match self {
            Build::Leaf { b, .. } | Build::Inner { b, .. } => b,
        }
    }
}

fn build_range(prims: &mut [Prim], start: u32, depth: usize) -> Build {
    let mut b = Aabb::EMPTY;
    let mut cb = Aabb::EMPTY;
    for p in prims.iter() {
        b = b.union(&p.b);
        cb.grow(p.center());
    }
    let n = prims.len();
    let leaf = Build::Leaf { b, start, count: n as u32 };
    if n <= 1 {
        return leaf;
    }
    let size = cb.size();
    let axis = if size.x >= size.y && size.x >= size.z {
        0
    } else if size.y >= size.z {
        1
    } else {
        2
    };
    let extent = size.axis(axis);
    let mut mid = 0;
    if depth < SAH_DEPTH && extent > 0.0 {
        // Costs of all bin borders on all three axes.
        let mut best = (f32::INFINITY, 0usize, 0usize);
        let mut bins = [[(Aabb::EMPTY, 0u32); BINS]; 3];
        let scale = [0, 1, 2].map(|k| if size.axis(k) > 0.0 { BINS as f32 / size.axis(k) } else { 0.0 });
        for p in prims.iter() {
            let c = p.center();
            for k in 0..3 {
                let i = (((c.axis(k) - cb.min.axis(k)) * scale[k]) as usize).min(BINS - 1);
                bins[k][i].0 = bins[k][i].0.union(&p.b);
                bins[k][i].1 += 1;
            }
        }
        for k in 0..3 {
            if scale[k] == 0.0 {
                continue;
            }
            let mut right = [0.0f32; BINS];
            let (mut rb, mut rn) = (Aabb::EMPTY, 0u32);
            for i in (1..BINS).rev() {
                rb = rb.union(&bins[k][i].0);
                rn += bins[k][i].1;
                right[i] = if rn > 0 { rb.half_area() * rn as f32 } else { 0.0 };
            }
            let (mut lb, mut ln) = (Aabb::EMPTY, 0u32);
            for i in 0..BINS - 1 {
                lb = lb.union(&bins[k][i].0);
                ln += bins[k][i].1;
                if ln > 0 && ln < n as u32 {
                    let cost = lb.half_area() * ln as f32 + right[i + 1];
                    if cost < best.0 {
                        best = (cost, k, i + 1);
                    }
                }
            }
        }
        // A step through a node costs about as much as the test of one triangle.
        let split_cost = b.half_area() + best.0;
        if n <= LEAF && split_cost >= b.half_area() * n as f32 {
            return leaf;
        }
        if best.0.is_finite() {
            let (_, k, cut) = best;
            let (lo, s) = (cb.min.axis(k), scale[k]);
            mid = partition(prims, |p| (((p.center().axis(k) - lo) * s) as usize).min(BINS - 1) < cut);
        }
    }
    if mid == 0 || mid == n {
        if n <= LEAF {
            return leaf;
        }
        mid = n / 2;
        prims.select_nth_unstable_by(mid, |a, b| a.center().axis(axis).total_cmp(&b.center().axis(axis)).then(a.id.cmp(&b.id)));
    }
    let (l, r) = prims.split_at_mut(mid);
    let (a, b2) = if n > 8192 {
        rayon::join(|| build_range(l, start, depth + 1), || build_range(r, start + mid as u32, depth + 1))
    } else {
        (build_range(l, start, depth + 1), build_range(r, start + mid as u32, depth + 1))
    };
    Build::Inner { b, kids: Box::new([a, b2]) }
}

/// Moves the items that satisfy `f` to the front. Returns their number.
fn partition(prims: &mut [Prim], f: impl Fn(&Prim) -> bool) -> usize {
    let mut n = 0;
    for i in 0..prims.len() {
        if f(&prims[i]) {
            prims.swap(i, n);
            n += 1;
        }
    }
    n
}

fn collapse(b: Build, nodes: &mut Vec<Node4>) -> u32 {
    let index = nodes.len() as u32;
    nodes.push(Node4::NEW);
    let mut kids: Vec<Build> = Vec::with_capacity(4);
    match b {
        Build::Inner { kids: k, .. } => kids.extend(*k),
        leaf => kids.push(leaf),
    }
    // Open the child with the largest area until there are four children.
    while kids.len() < 4 {
        let pick = (0..kids.len())
            .filter(|&i| matches!(kids[i], Build::Inner { .. }))
            .max_by(|&a, &b| kids[a].bounds().half_area().total_cmp(&kids[b].bounds().half_area()).then(b.cmp(&a)));
        let Some(i) = pick else { break };
        if let Build::Inner { kids: k, .. } = kids.swap_remove(i) {
            kids.extend(*k);
        }
    }
    let mut node = Node4::NEW;
    for (i, k) in kids.into_iter().enumerate() {
        node.set(i, k.bounds());
        match k {
            Build::Leaf { start, count, .. } => {
                node.child[i] = start;
                node.count[i] = count;
            }
            inner => node.child[i] = collapse(inner, nodes),
        }
    }
    nodes[index as usize] = node;
    index
}

fn build_tree(mut prims: Vec<Prim>) -> (Vec<Node4>, Vec<u32>) {
    if prims.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let root = build_range(&mut prims, 0, 0);
    let mut nodes = Vec::with_capacity(prims.len() / 2 + 1);
    collapse(root, &mut nodes);
    (nodes, prims.iter().map(|p| p.id).collect())
}

/// Constants of a ray for the box test and for the watertight triangle test.
struct Prepared {
    o: [f32; 3],
    inv: [f32; 3],
    neg: [bool; 3],
    kx: usize,
    ky: usize,
    kz: usize,
    sx: f32,
    sy: f32,
    sz: f32,
}

impl Prepared {
    fn new(r: &Ray) -> Prepared {
        let d: [f32; 3] = r.dir.into();
        let a = d.map(f32::abs);
        let kz = if a[0] > a[1] && a[0] > a[2] {
            0
        } else if a[1] > a[2] {
            1
        } else {
            2
        };
        let (mut kx, mut ky) = ((kz + 1) % 3, (kz + 2) % 3);
        if d[kz] < 0.0 {
            std::mem::swap(&mut kx, &mut ky);
        }
        // A finite inverse prevents 0 * infinity in the box test.
        let inv = d.map(|v| {
            if v.abs() > 1e-25 {
                1.0 / v
            } else if v.is_sign_negative() {
                -1e25
            } else {
                1e25
            }
        });
        Prepared { o: r.origin.into(), inv, neg: inv.map(|v| v < 0.0), kx, ky, kz, sx: d[kx] / d[kz], sy: d[ky] / d[kz], sz: 1.0 / d[kz] }
    }

    /// Tests four boxes. Returns the entry distances, and infinity for a box that is not hit.
    #[inline(always)]
    fn boxes(&self, n: &Node4, t_min: f32, t_max: f32) -> [f32; 4] {
        let side = |k: usize| if self.neg[k] { (&n.hi[k], &n.lo[k]) } else { (&n.lo[k], &n.hi[k]) };
        let ((nx, fx), (ny, fy), (nz, fz)) = (side(0), side(1), side(2));
        let mut out = [0.0f32; 4];
        #[inline(always)]
        fn max(a: f32, b: f32) -> f32 {
            if a > b { a } else { b }
        }
        #[inline(always)]
        fn min(a: f32, b: f32) -> f32 {
            if a < b { a } else { b }
        }
        for i in 0..4 {
            let (x0, x1) = ((nx[i] - self.o[0]) * self.inv[0], (fx[i] - self.o[0]) * self.inv[0]);
            let (y0, y1) = ((ny[i] - self.o[1]) * self.inv[1], (fy[i] - self.o[1]) * self.inv[1]);
            let (z0, z1) = ((nz[i] - self.o[2]) * self.inv[2], (fz[i] - self.o[2]) * self.inv[2]);
            let near = max(max(x0, y0), max(z0, t_min));
            // The factor covers the rounding of the three operations above.
            let far = min(min(x1, y1), min(z1, t_max)) * 1.000_000_4;
            out[i] = if near <= far { near } else { f32::INFINITY };
        }
        out
    }
}

/// Corners of one triangle. The fourth value fills the vector register.
#[derive(Clone, Copy, Debug)]
#[repr(align(16))]
struct Tri([[f32; 4]; 3]);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub t: f32,
    /// Weights of the second and the third corner.
    pub u: f32,
    pub v: f32,
    pub tri: u32,
}

/// A hierarchy over the triangles of one mesh.
#[derive(Debug)]
pub struct Bvh {
    nodes: Vec<Node4>,
    tris: Vec<Tri>,
    ids: Vec<u32>,
}

impl Bvh {
    pub fn build(positions: &[Vec3], triangles: &[[u32; 3]]) -> Bvh {
        let prims: Vec<Prim> =
            triangles.iter().enumerate().map(|(i, t)| Prim { b: Aabb::from_points(t.map(|k| positions[k as usize])), id: i as u32 }).collect();
        let (nodes, ids) = build_tree(prims);
        let pad = |p: Vec3| [p.x, p.y, p.z, 0.0];
        let tris = ids.iter().map(|&i| Tri(triangles[i as usize].map(|k| pad(positions[k as usize])))).collect();
        Bvh { nodes, tris, ids }
    }

    #[inline(always)]
    fn test(&self, p: &Prepared, i: u32, t_min: f32, t_max: f32) -> Option<Hit> {
        let t = &self.tris[i as usize].0;
        // `& 3` shows the compiler that the index is inside the array.
        let (kx, ky, kz) = (p.kx & 3, p.ky & 3, p.kz & 3);
        let o = [p.o[0], p.o[1], p.o[2], 0.0];
        let (a, b, c) = (&t[0], &t[1], &t[2]);
        let (az, bz, cz) = (a[kz] - o[kz], b[kz] - o[kz], c[kz] - o[kz]);
        let (ax, ay) = (a[kx] - o[kx] - p.sx * az, a[ky] - o[ky] - p.sy * az);
        let (bx, by) = (b[kx] - o[kx] - p.sx * bz, b[ky] - o[ky] - p.sy * bz);
        let (cx, cy) = (c[kx] - o[kx] - p.sx * cz, c[ky] - o[ky] - p.sy * cz);
        let mut u = cx * by - cy * bx;
        let mut v = ax * cy - ay * cx;
        let mut w = bx * ay - by * ax;
        if u == 0.0 || v == 0.0 || w == 0.0 {
            // The ray goes through an edge in 32 bits. Decide with 64 bits.
            u = (cx as f64 * by as f64 - cy as f64 * bx as f64) as f32;
            v = (ax as f64 * cy as f64 - ay as f64 * cx as f64) as f32;
            w = (bx as f64 * ay as f64 - by as f64 * ax as f64) as f32;
        }
        if (u < 0.0 || v < 0.0 || w < 0.0) && (u > 0.0 || v > 0.0 || w > 0.0) {
            return None;
        }
        let det = u + v + w;
        if det == 0.0 {
            return None;
        }
        let k = 1.0 / det;
        let dist = (u * az + v * bz + w * cz) * p.sz * k;
        // The comparison is false for NaN.
        if dist > t_min && dist < t_max { Some(Hit { t: dist, u: v * k, v: w * k, tri: i }) } else { None }
    }

    /// The nearest hit with `t_min < t < t_max`. `accept` can reject a hit, for example where a
    /// texture is transparent.
    pub fn closest(&self, ray: &Ray, t_min: f32, t_max: f32, mut accept: impl FnMut(&Hit) -> bool) -> Option<Hit> {
        if self.nodes.is_empty() {
            return None;
        }
        let p = Prepared::new(ray);
        let mut best: Option<Hit> = None;
        let mut limit = t_max;
        let mut stack = [(0u32, 0.0f32); STACK];
        let mut top = 1;
        stack[0] = (0, t_min);
        while top > 0 {
            top -= 1;
            let (index, near) = stack[top];
            if near >= limit {
                continue;
            }
            let node = &self.nodes[index as usize];
            let d = p.boxes(node, t_min, limit);
            // Leaves first: a hit removes other boxes. Then the inner nodes from far to near.
            let mut inner = [(f32::INFINITY, 0u32); 4];
            let mut n = 0;
            for i in 0..4 {
                if d[i] == f32::INFINITY {
                    continue;
                }
                if node.count[i] == 0 {
                    let mut k = n;
                    while k > 0 && inner[k - 1].0 < d[i] {
                        inner[k] = inner[k - 1];
                        k -= 1;
                    }
                    inner[k] = (d[i], node.child[i]);
                    n += 1;
                    continue;
                }
                for k in node.child[i]..node.child[i] + node.count[i] {
                    if let Some(mut h) = self.test(&p, k, t_min, limit) {
                        h.tri = self.ids[k as usize];
                        if accept(&h) {
                            limit = h.t;
                            best = Some(h);
                        }
                    }
                }
            }
            for &(t, c) in &inner[..n] {
                if t < limit && top < STACK {
                    stack[top] = (c, t);
                    top += 1;
                }
            }
        }
        best
    }

    /// True if a triangle with `t_min < t < t_max` exists that `accept` does not reject.
    pub fn any(&self, ray: &Ray, t_min: f32, t_max: f32, mut accept: impl FnMut(&Hit) -> bool) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        let p = Prepared::new(ray);
        let mut stack = [0u32; STACK];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let node = &self.nodes[stack[top] as usize];
            let d = p.boxes(node, t_min, t_max);
            for i in 0..4 {
                if d[i] == f32::INFINITY {
                    continue;
                }
                if node.count[i] == 0 {
                    if top < STACK {
                        stack[top] = node.child[i];
                        top += 1;
                    }
                    continue;
                }
                for k in node.child[i]..node.child[i] + node.count[i] {
                    if let Some(mut h) = self.test(&p, k, t_min, t_max) {
                        h.tri = self.ids[k as usize];
                        if accept(&h) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    /// The point on the mesh that is nearest to `p`, if it is nearer than `max_dist`.
    /// Returns the triangle, the weights of its second and third corner, and the distance.
    pub fn nearest(&self, p: Vec3, max_dist: f32) -> Option<Hit> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best: Option<Hit> = None;
        let mut limit = max_dist * max_dist;
        let mut stack = [(0u32, 0.0f32); STACK];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let (index, near) = stack[top];
            if near >= limit {
                continue;
            }
            let node = &self.nodes[index as usize];
            let mut inner: Vec<(f32, u32)> = Vec::with_capacity(4);
            for i in 0..4 {
                if node.child[i] == EMPTY {
                    continue;
                }
                let lo = vec3(node.lo[0][i], node.lo[1][i], node.lo[2][i]);
                let hi = vec3(node.hi[0][i], node.hi[1][i], node.hi[2][i]);
                let d = (p - p.max(lo).min(hi)).length_squared();
                if d >= limit {
                    continue;
                }
                if node.count[i] == 0 {
                    inner.push((d, node.child[i]));
                    continue;
                }
                for k in node.child[i]..node.child[i] + node.count[i] {
                    let c = self.tris[k as usize].0.map(|a| vec3(a[0], a[1], a[2]));
                    let (u, v) = closest_on_triangle(p, c[0], c[1], c[2]);
                    let q = c[0] * (1.0 - u - v) + c[1] * u + c[2] * v;
                    let d = (q - p).length_squared();
                    if d < limit {
                        limit = d;
                        best = Some(Hit { t: d.sqrt(), u, v, tri: self.ids[k as usize] });
                    }
                }
            }
            inner.sort_by(|a, b| b.0.total_cmp(&a.0));
            for (d, c) in inner {
                if top < STACK {
                    stack[top] = (c, d);
                    top += 1;
                }
            }
        }
        best
    }
}

/// Weights of `b` and `c` for the point of a triangle that is nearest to `p`
/// (Ericson, "Real-Time Collision Detection").
pub fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (f32, f32) {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (0.0, 0.0);
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return (1.0, 0.0);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return (d1 / (d1 - d3), 0.0);
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return (0.0, 1.0);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return (0.0, d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (1.0 - w, w);
    }
    let k = 1.0 / (va + vb + vc);
    (vb * k, vc * k)
}

/// A hierarchy over boxes. The scene uses it for its objects.
#[derive(Debug, Default)]
pub struct BoxTree {
    nodes: Vec<Node4>,
    ids: Vec<u32>,
}

impl BoxTree {
    pub fn build(boxes: &[Aabb]) -> BoxTree {
        let prims = boxes.iter().enumerate().filter(|(_, b)| !b.is_empty()).map(|(i, b)| Prim { b: *b, id: i as u32 }).collect();
        let (nodes, ids) = build_tree(prims);
        BoxTree { nodes, ids }
    }

    /// Calls `f` for each box that the ray enters before the limit. `f` returns the new limit.
    /// A limit below `t_min` stops the search.
    pub fn visit(&self, ray: &Ray, t_min: f32, t_max: f32, mut f: impl FnMut(u32, f32) -> f32) {
        if self.nodes.is_empty() {
            return;
        }
        let p = Prepared::new(ray);
        let mut limit = t_max;
        let mut stack = [(0u32, 0.0f32); STACK];
        let mut top = 1;
        stack[0] = (0, t_min);
        while top > 0 {
            top -= 1;
            let (index, near) = stack[top];
            if near >= limit {
                continue;
            }
            let node = &self.nodes[index as usize];
            let d = p.boxes(node, t_min, limit);
            let mut order = [0usize, 1, 2, 3];
            order.sort_unstable_by(|&a, &b| d[a].total_cmp(&d[b]));
            for &i in &order {
                if d[i] < limit && node.count[i] > 0 {
                    for k in node.child[i]..node.child[i] + node.count[i] {
                        limit = f(self.ids[k as usize], limit);
                        if limit <= t_min {
                            return;
                        }
                    }
                }
            }
            for &i in order.iter().rev() {
                if d[i] < limit && node.count[i] == 0 && node.child[i] != EMPTY && top < STACK {
                    stack[top] = (node.child[i], d[i]);
                    top += 1;
                }
            }
        }
    }
}

/// Moves a ray origin away from a surface, so that the ray does not hit the same surface.
/// The distance follows the precision of the coordinates (Waechter and Binder 2019).
#[inline]
pub fn offset_origin(p: Vec3, n: Vec3) -> Vec3 {
    let f = |p: f32, n: f32| {
        if p.abs() < 1.0 / 32.0 {
            p + n / 65536.0
        } else {
            let i = (256.0 * n) as i32;
            f32::from_bits((p.to_bits() as i32).wrapping_add(if p < 0.0 { -i } else { i }) as u32)
        }
    };
    vec3(f(p.x, n.x), f(p.y, n.y), f(p.z, n.z))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn rng(seed: &mut u64) -> f32 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 40) as f32) / (1u64 << 24) as f32
    }

    fn random_mesh(n: usize, size: f32, seed: &mut u64) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let mut p = Vec::new();
        for _ in 0..n {
            let c = vec3(rng(seed), rng(seed), rng(seed)) * 10.0;
            for _ in 0..3 {
                p.push(c + (vec3(rng(seed), rng(seed), rng(seed)) - Vec3::splat(0.5)) * size);
            }
        }
        (p, (0..n as u32).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect())
    }

    #[test]
    fn the_tree_finds_the_same_hits_as_a_search_of_all_triangles() {
        let mut seed = 5;
        for (n, size) in [(1, 5.0), (3, 5.0), (700, 1.0), (300, 9.0)] {
            let (p, t) = random_mesh(n, size, &mut seed);
            let bvh = Bvh::build(&p, &t);
            // One leaf with all triangles is the reference.
            let all = Bvh {
                nodes: Vec::new(),
                tris: t
                    .iter()
                    .map(|t| {
                        Tri(t.map(|k| {
                            let q = p[k as usize];
                            [q.x, q.y, q.z, 0.0]
                        }))
                    })
                    .collect(),
                ids: Vec::new(),
            };
            let mut hits = 0;
            for _ in 0..400 {
                let o = vec3(rng(&mut seed), rng(&mut seed), rng(&mut seed)) * 14.0 - Vec3::splat(2.0);
                let target = vec3(rng(&mut seed), rng(&mut seed), rng(&mut seed)) * 10.0;
                let ray = Ray { origin: o, dir: target - o };
                let pre = Prepared::new(&ray);
                let expected = (0..n as u32).filter_map(|i| all.test(&pre, i, 0.0, f32::INFINITY)).min_by(|a, b| a.t.total_cmp(&b.t));
                let found = bvh.closest(&ray, 0.0, f32::INFINITY, |_| true);
                assert_eq!(found.map(|h| (h.t, h.tri)), expected.map(|h| (h.t, h.tri)));
                assert_eq!(bvh.any(&ray, 0.0, f32::INFINITY, |_| true), expected.is_some());
                if let Some(h) = found {
                    hits += 1;
                    let c = t[h.tri as usize].map(|k| p[k as usize]);
                    let q = c[0] * (1.0 - h.u - h.v) + c[1] * h.u + c[2] * h.v;
                    assert!((q - ray.at(h.t)).max_abs() < 2e-3, "the weights give the hit point");
                    assert!(!bvh.any(&ray, 0.0, h.t * 0.999, |_| true));
                }
            }
            assert!(n < 10 || hits > 50);
        }
    }

    #[test]
    fn rays_do_not_pass_between_triangles_of_a_closed_mesh() {
        // A fan with a center: rays from inside to the vertices and the edge centers must hit.
        let mut seed = 9;
        let n = 17u32;
        let mut p = vec![vec3(0.0, 1.0, 0.0), vec3(0.0, -1.0, 0.0)];
        for i in 0..n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            p.push(vec3(a.cos(), 0.1 * rng(&mut seed), a.sin()));
        }
        let mut t = Vec::new();
        for i in 0..n {
            let (a, b) = (2 + i, 2 + (i + 1) % n);
            t.extend([[0, b, a], [1, a, b]]);
        }
        let bvh = Bvh::build(&p, &t);
        for _ in 0..3000 {
            let o = vec3(rng(&mut seed), rng(&mut seed), rng(&mut seed)) * 0.2;
            let k = (rng(&mut seed) * t.len() as f32) as usize % t.len();
            let (a, b) = (p[t[k][0] as usize], p[t[k][1] as usize]);
            let q = a.lerp(b, if rng(&mut seed) < 0.3 { 0.0 } else { rng(&mut seed) });
            assert!(bvh.any(&Ray { origin: o, dir: q - o }, 0.0, f32::INFINITY, |_| true));
        }
    }

    #[test]
    fn rays_parallel_to_the_axes_and_flat_boxes_work() {
        let p = vec![vec3(-1.0, 2.0, -1.0), vec3(1.0, 2.0, -1.0), vec3(0.0, 2.0, 1.0)];
        let bvh = Bvh::build(&p, &[[0, 1, 2]]);
        let up = Ray { origin: Vec3::ZERO, dir: Vec3::Y };
        assert_eq!(bvh.closest(&up, 0.0, 10.0, |_| true).unwrap().t, 2.0);
        assert!(bvh.closest(&up, 0.0, 1.9, |_| true).is_none());
        assert!(bvh.closest(&up, 0.0, 10.0, |_| false).is_none());
        assert!(bvh.closest(&Ray { origin: Vec3::ZERO, dir: Vec3::X }, 0.0, 10.0, |_| true).is_none());
        assert!(bvh.closest(&Ray { origin: Vec3::ZERO, dir: Vec3::ZERO }, 0.0, 10.0, |_| true).is_none());
        assert!(Bvh::build(&[], &[]).closest(&up, 0.0, 10.0, |_| true).is_none());
    }

    #[test]
    fn many_equal_triangles_do_not_overflow_the_stack() {
        let p = vec![vec3(-1.0, 1.0, -1.0), vec3(1.0, 1.0, -1.0), vec3(0.0, 1.0, 1.0)];
        let t = vec![[0u32, 1, 2]; 20_000];
        let bvh = Bvh::build(&p, &t);
        assert!(bvh.closest(&Ray { origin: Vec3::ZERO, dir: Vec3::Y }, 0.0, 10.0, |_| true).is_some());
        // Distances that grow by a factor give an unbalanced tree.
        let mut p = Vec::new();
        for i in 0..1200 {
            let x = 1.05f32.powi(i % 600) * if i < 600 { 1.0 } else { -1.0 };
            p.extend([vec3(x, 0.0, 0.0), vec3(x * 1.01, 0.0, 0.0), vec3(x, 1.0, 1.0)]);
        }
        let t: Vec<[u32; 3]> = (0..1200).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect();
        let bvh = Bvh::build(&p, &t);
        let c = (p[300] + p[301] + p[302]) / 3.0;
        assert!(bvh.any(&Ray { origin: c - vec3(0.0, 1.0, -1.0), dir: vec3(0.0, 1.0, -1.0) }, 0.0, 2.0, |_| true));
    }

    #[test]
    fn the_nearest_point_agrees_with_a_search_of_all_triangles() {
        let mut seed = 21;
        let (p, t) = random_mesh(400, 2.0, &mut seed);
        let bvh = Bvh::build(&p, &t);
        for _ in 0..200 {
            let q = vec3(rng(&mut seed), rng(&mut seed), rng(&mut seed)) * 12.0;
            let expected = t
                .iter()
                .map(|t| {
                    let c = t.map(|k| p[k as usize]);
                    let (u, v) = closest_on_triangle(q, c[0], c[1], c[2]);
                    assert!(u >= 0.0 && v >= 0.0 && u + v <= 1.0 + 1e-6);
                    (c[0] * (1.0 - u - v) + c[1] * u + c[2] * v - q).length()
                })
                .fold(f32::INFINITY, f32::min);
            let found = bvh.nearest(q, 100.0).unwrap();
            assert!((found.t - expected).abs() < 1e-5);
            assert!(bvh.nearest(q, expected * 0.99).is_none());
        }
    }

    #[test]
    fn a_box_tree_visits_every_box_on_the_ray() {
        let boxes: Vec<Aabb> = (0..50).map(|i| Aabb { min: vec3(i as f32, 0.0, 0.0), max: vec3(i as f32 + 0.5, 1.0, 1.0) }).collect();
        let tree = BoxTree::build(&boxes);
        let mut seen = Vec::new();
        tree.visit(&Ray { origin: vec3(-1.0, 0.5, 0.5), dir: Vec3::X }, 0.0, f32::INFINITY, |i, limit| {
            seen.push(i);
            limit
        });
        assert_eq!(seen.len(), 50);
        // A new limit stops the search behind it.
        let mut n = 0;
        tree.visit(&Ray { origin: vec3(-1.0, 0.5, 0.5), dir: Vec3::X }, 0.0, f32::INFINITY, |i, limit| {
            n += 1;
            limit.min(i as f32 + 1.5)
        });
        assert!(n < 12, "{n}");
        BoxTree::build(&[]).visit(&Ray { origin: Vec3::ZERO, dir: Vec3::X }, 0.0, 1.0, |_, l| l);
    }
}
