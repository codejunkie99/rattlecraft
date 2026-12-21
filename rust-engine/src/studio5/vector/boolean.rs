//! Exact Boolean operations on areas with curved boundaries.
//!
//! The method makes one planar arrangement of all boundaries:
//! 1. Cut each curve into pieces that only rise or only fall and have no inflection.
//! 2. Find all points where two pieces cross.
//! 3. Points that are nearer than the tolerance become one vertex. Pieces that pass a vertex
//!    within the tolerance are cut there. This handles touching points and shared corners.
//! 4. Edges with the same position become one edge with the sum of their winding changes. This
//!    handles shared boundaries.
//! 5. A ray from each edge gives the winding number of each area on both sides. An edge with
//!    the result area on exactly one side is on the boundary of the result.
//! 6. The boundary edges make closed contours. Neighbour edges of one source curve join again,
//!    so the result has the original curves, not many small ones.
//!
//! A consistent result has the same number of incoming and outgoing edges at each vertex. If
//! rounding errors break this rule, the calculation starts again in a turned coordinate system.

use std::collections::HashMap;

use rayon::prelude::*;

use super::contact::{Contact, Graph, Slope, contact, solve_monotone};
use super::geom::{Bounds, Cubic, Matrix, Pt, pt};
use super::path::{FillRule, Path, PathOp, Subpath};

/// The tolerance relative to the size of the drawing: 0.0001 pixel for 1000 pixels.
const TOLERANCE: f64 = 1e-7;
/// The rounding error relative to the size of the drawing.
const NOISE: f64 = 4e-14;
/// Limit for the curves of one calculation.
const MAX_CURVES: usize = 400_000;

/// Turning angles in degrees and factors for the tolerance of the attempts.
const ATTEMPTS: [(f64, f64); 7] = [(0.0, 1.0), (17.3, 1.0), (41.9, 0.1), (63.7, 10.0), (28.1, 0.01), (5.3, 100.0), (77.7, 3.0)];

struct Source {
    c: Cubic,
    operand: u32,
}

/// The part of a source curve between the parameters `t0` and `t1`.
struct Piece {
    c: Cubic,
    source: u32,
    t0: f64,
    t1: f64,
    start: u32,
    end: u32,
    slope: Slope,
    line: bool,
    bounds: Bounds,
}

struct Node {
    p: Pt,
    /// The position in the coordinates of the caller.
    original: Pt,
    /// An anchor point of the input. Its position stays exact.
    anchor: bool,
}

/// The part of one or more source curves between two vertices.
struct Edge {
    a: u32,
    b: u32,
    /// The curve with its ends exactly on the vertices.
    c: Cubic,
    /// The change of the winding number from the right side to the left side for each operand.
    delta: Vec<(u32, i32)>,
    /// All source curves at this position: curve, start and end parameter from `a` to `b`.
    sources: Vec<(u32, f64, f64)>,
}

struct Arrangement {
    sources: Vec<Source>,
    /// The vertices in the coordinates of the caller.
    vertices: Vec<Pt>,
    edges: Vec<Edge>,
    rules: Vec<FillRule>,
    tolerance: f64,
}

/// One closed area of a division.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub path: Path,
    /// The indices of the paths that contain this area.
    pub inside: Vec<usize>,
}

/// Combines areas from first to last. The result has no overlaps, and its holes run in the
/// opposite direction.
pub fn combine(paths: &[(&Path, PathOp)]) -> Result<Path, String> {
    let (operands, groups) = operands(paths.iter().map(|p| p.0));
    let inside = |flags: &[bool]| {
        paths.iter().zip(&groups).fold(false, |area, ((_, op), group)| op.apply(area, group.inside(flags)))
    };
    let contours = attempt(&operands, |a| a.region(&inside))?;
    Ok(to_path(contours))
}

/// Combines two areas.
pub fn boolean(a: &Path, b: &Path, op: PathOp) -> Result<Path, String> {
    combine(&[(a, PathOp::Combine), (b, op)])
}

/// Applies the operations of a path and removes all overlaps.
pub fn unite(path: &Path) -> Result<Path, String> {
    combine(&[(path, PathOp::Combine)])
}

/// Divides the areas along all boundaries into separate faces. Each face knows the paths that
/// contain it.
pub fn divide(paths: &[&Path]) -> Result<Vec<Face>, String> {
    let (operands, groups) = operands(paths.iter().copied());
    let member = |flags: &[bool]| groups.iter().map(|g| g.inside(flags)).collect::<Vec<bool>>();
    let regions = attempt(&operands, |a| a.regions(&member))?;
    let mut out = Vec::new();
    for (flags, contours) in regions {
        let inside: Vec<usize> = flags.iter().enumerate().filter(|f| *f.1).map(|f| f.0).collect();
        for path in split_faces(contours) {
            out.push(Face { path, inside: inside.clone() });
        }
    }
    Ok(out)
}

/// The components of one path in the list of operands.
struct Group {
    components: Vec<(PathOp, usize)>,
}

impl Group {
    fn inside(&self, flags: &[bool]) -> bool {
        self.components.iter().fold(false, |area, &(op, i)| op.apply(area, flags[i]))
    }
}

struct Operand<'a> {
    subpaths: &'a [Subpath],
    rule: FillRule,
}

fn operands<'a>(paths: impl Iterator<Item = &'a Path>) -> (Vec<Operand<'a>>, Vec<Group>) {
    let (mut list, mut groups) = (Vec::new(), Vec::new());
    for p in paths {
        let mut components = Vec::new();
        for (op, range) in p.components() {
            components.push((op, list.len()));
            list.push(Operand { subpaths: &p.subpaths[range], rule: p.rule });
        }
        groups.push(Group { components });
    }
    (list, groups)
}

fn to_path(contours: Vec<Vec<Cubic>>) -> Path {
    let mut subpaths: Vec<Subpath> = contours.iter().map(|c| Subpath::from_curves(c, true)).collect();
    if let Some(s) = subpaths.first_mut() {
        s.op = Some(PathOp::Combine);
    }
    Path { subpaths, rule: FillRule::NonZero }
}

fn attempt<T>(operands: &[Operand], work: impl Fn(&Arrangement) -> Option<T>) -> Result<T, String> {
    let count: usize = operands.iter().flat_map(|o| o.subpaths).map(|s| s.anchors.len()).sum();
    if count > MAX_CURVES {
        return Err(format!("The shapes have {count} points. The limit for this operation is {MAX_CURVES}"));
    }
    if !operands.iter().flat_map(|o| o.subpaths).flat_map(|s| &s.anchors).all(|a| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite()) {
        return Err("A shape has a coordinate that is not a number".into());
    }
    for (angle, factor) in ATTEMPTS {
        if let Some(result) = work(&Arrangement::new(operands, angle, factor)) {
            return Ok(result);
        }
    }
    Err("The shapes could not be combined, because their boundaries are not consistent".into())
}

impl Arrangement {
    fn new(operands: &[Operand], angle: f64, factor: f64) -> Arrangement {
        let rules = operands.iter().map(|o| o.rule).collect();
        let bounds = operands.iter().flat_map(|o| o.subpaths).fold(Bounds::EMPTY, |b, s| b.union(s.bounds()));
        if bounds.is_empty() {
            return Arrangement { sources: Vec::new(), vertices: Vec::new(), edges: Vec::new(), rules, tolerance: 0.0 };
        }
        let size = bounds.w().max(bounds.h()).max(1e-6);
        // The coordinates of the caller have rounding errors too.
        let reach = bounds.corners().iter().fold(size, |m, p| m.max(p.x.abs()).max(p.y.abs()));
        let tolerance = (size * TOLERANCE * factor).max(reach * 1e-14);
        let noise = (size * NOISE).max(reach * 1e-15);
        let center = bounds.center();
        let turn = Matrix::translate(-center.x, -center.y).then(Matrix::rotate(angle));

        let mut sources = Vec::new();
        let mut nodes = Vec::new();
        let mut pieces = Vec::new();
        for (oi, o) in operands.iter().enumerate() {
            for s in o.subpaths {
                let curves: Vec<Cubic> = s.closed_curves().into_iter().filter(|c| c.extent() > 0.0).collect();
                let first = nodes.len() as u32;
                for (i, c) in curves.iter().enumerate() {
                    nodes.push(Node { p: turn.apply(c.p0), original: c.p0, anchor: true });
                    let source = sources.len() as u32;
                    // A line with even parameters gives exact divisions.
                    let c = if c.is_line() { Cubic::line(c.p0, c.p3) } else { *c };
                    sources.push(Source { c, operand: oi as u32 });
                    let next = first + ((i + 1) % curves.len()) as u32;
                    pieces.push((source, first + i as u32, next));
                }
            }
        }
        let mut list: Vec<Piece> = Vec::with_capacity(pieces.len() * 2);
        for (source, start, end) in pieces {
            cut(&sources, source, start, end, turn, &mut nodes, &mut list);
        }
        let (edges, vertices) = build_edges(&sources, list, nodes, tolerance, noise, turn);
        Arrangement { sources, vertices, edges, rules, tolerance }
    }

    /// The winding numbers on the left and on the right of each edge, as flags for each operand.
    fn sides<T: Send>(&self, f: impl Fn(&[bool], &[bool]) -> T + Sync) -> Vec<T> {
        let rows = Spans::new(self.edges.iter().map(|e| (e.c.p0.y, e.c.p3.y)));
        let columns = Spans::new(self.edges.iter().map(|e| (e.c.p0.x, e.c.p3.x)));
        let n = self.rules.len();
        let work = |(w, flags): &mut (Vec<i32>, [Vec<bool>; 2]), i: usize| {
            let e = &self.edges[i];
            w.fill(0);
            let (m, d) = (e.c.eval(0.5), e.c.d1(0.5));
            let steep = d.y.abs() >= d.x.abs();
            // A steep edge gets a ray in the direction of x, a flat edge in the direction of y.
            // So a ray never runs along its own edge.
            let (spans, at) = if steep { (&rows, m.y) } else { (&columns, m.x) };
            spans.visit(at, |k| {
                if k == i {
                    return;
                }
                let o = &self.edges[k];
                let (along, across) = coordinates(&o.c, steep);
                let up = along[0] <= at && at < along[3];
                let down = along[3] <= at && at < along[0];
                if !up && !down {
                    return;
                }
                let own = if steep { m.x } else { m.y };
                let low = across.iter().copied().fold(f64::INFINITY, f64::min);
                let high = across.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let beyond = low > own || (high > own && eval_at(&across, solve_monotone(&along, at)) > own);
                if beyond {
                    // On a ray along x the winding number grows where the edge goes up. On a
                    // ray along y it grows where the edge goes to smaller x.
                    let sign = if up == steep { 1 } else { -1 };
                    for &(op, delta) in &o.delta {
                        w[op as usize] += sign * delta;
                    }
                }
            });
            let ahead_is_left = if steep { d.y < 0.0 } else { d.x > 0.0 };
            for (op, rule) in self.rules.iter().enumerate() {
                let delta = e.delta.iter().find(|x| x.0 as usize == op).map_or(0, |x| x.1);
                let (left, right) = if ahead_is_left { (w[op], w[op] - delta) } else { (w[op] + delta, w[op]) };
                let inside = |v: i32| if *rule == FillRule::NonZero { v != 0 } else { v & 1 != 0 };
                flags[0][op] = inside(left);
                flags[1][op] = inside(right);
            }
            f(&flags[0], &flags[1])
        };
        let empty = || (vec![0i32; n], [vec![false; n], vec![false; n]]);
        (0..self.edges.len()).into_par_iter().with_min_len(64).map_init(empty, work).collect()
    }

    /// The contours around the area where `inside` is true. `None`: the edges are not consistent.
    fn region(&self, inside: &(dyn Fn(&[bool]) -> bool + Sync)) -> Option<Vec<Vec<Cubic>>> {
        let sides = self.sides(|l, r| (inside(l), inside(r)));
        self.contours(&sides)
    }

    /// The contours for each combination of operands, without the outside.
    #[allow(clippy::type_complexity)]
    fn regions(&self, member: &(dyn Fn(&[bool]) -> Vec<bool> + Sync)) -> Option<Vec<(Vec<bool>, Vec<Vec<Cubic>>)>> {
        let sides = self.sides(|l, r| (member(l), member(r)));
        let mut keys: Vec<&Vec<bool>> = sides.iter().flat_map(|s| [&s.0, &s.1]).filter(|k| k.contains(&true)).collect();
        // The first path is the lowest one, so its own area comes first.
        keys.sort_by(|a, b| a.iter().rev().cmp(b.iter().rev()));
        keys.dedup();
        let mut out = Vec::new();
        for key in keys {
            let flags: Vec<(bool, bool)> = sides.iter().map(|s| (s.0 == *key, s.1 == *key)).collect();
            out.push((key.clone(), self.contours(&flags)?));
        }
        Some(out)
    }

    fn contours(&self, sides: &[(bool, bool)]) -> Option<Vec<Vec<Cubic>>> {
        // Direct each boundary edge so that the area is on its left side.
        let steps: Vec<Step> = sides
            .iter()
            .enumerate()
            .filter(|(_, s)| s.0 != s.1)
            .map(|(i, s)| {
                let e = &self.edges[i];
                let (from, to) = if s.0 { (e.a, e.b) } else { (e.b, e.a) };
                Step { edge: i as u32, back: !s.0, from, to }
            })
            .collect();
        let mut first = vec![0u32; self.vertices.len() + 1];
        let mut balance = vec![0i32; self.vertices.len()];
        for s in &steps {
            first[s.from as usize + 1] += 1;
            balance[s.from as usize] += 1;
            balance[s.to as usize] -= 1;
        }
        if balance.iter().any(|&b| b != 0) {
            return None;
        }
        for i in 1..first.len() {
            first[i] += first[i - 1];
        }
        let mut next = first.clone();
        let mut outgoing = vec![0u32; steps.len()];
        for (i, s) in steps.iter().enumerate() {
            outgoing[next[s.from as usize] as usize] = i as u32;
            next[s.from as usize] += 1;
        }
        let mut used = vec![false; steps.len()];
        let mut place: Vec<u32> = vec![u32::MAX; self.vertices.len()];
        let mut out = Vec::new();
        for start in 0..steps.len() {
            if used[start] {
                continue;
            }
            used[start] = true;
            let mut chain = vec![start];
            place[steps[start].from as usize] = 0;
            while let Some(&last) = chain.last() {
                let v = steps[last].to as usize;
                if place[v] != u32::MAX {
                    // The chain is back at one of its vertices: this part is a closed contour.
                    let closed = chain.split_off(place[v] as usize);
                    for &s in &closed {
                        place[steps[s].from as usize] = u32::MAX;
                    }
                    let contour = self.join(closed.iter().map(|&s| &steps[s]).collect());
                    let area: f64 = contour.iter().map(Cubic::area).sum();
                    let length: f64 = contour.iter().map(Cubic::extent).sum();
                    if area.abs() > self.tolerance * length {
                        out.push(contour);
                    }
                    continue;
                }
                place[v] = chain.len() as u32;
                let free: Vec<usize> = outgoing[first[v] as usize..first[v + 1] as usize]
                    .iter()
                    .map(|&s| s as usize)
                    .filter(|&s| !used[s])
                    .collect();
                let step = match free[..] {
                    [] => return None,
                    [one] => one,
                    _ => self.leftmost(&steps[last], free, &steps),
                };
                used[step] = true;
                chain.push(step);
            }
        }
        Some(out)
    }

    /// The outgoing step that keeps the same part of the area on the left side.
    fn leftmost(&self, incoming: &Step, free: Vec<usize>, steps: &[Step]) -> usize {
        let curve = |s: &Step| {
            let c = &self.edges[s.edge as usize].c;
            if s.back { c.reversed() } else { *c }
        };
        let back = curve(incoming).reversed();
        let curves: Vec<Cubic> = free.iter().map(|&s| curve(&steps[s])).collect();
        // All directions use the same distance from the vertex, so curves with a common
        // tangent have the correct order.
        let reach = curves.iter().chain([&back]).map(|c| c.p0.dist(c.p3)).fold(f64::INFINITY, f64::min) * 0.5;
        let direction = |c: &Cubic| {
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..40 {
                let t = (lo + hi) * 0.5;
                if c.eval(t).dist(c.p0) < reach { lo = t } else { hi = t }
            }
            c.eval(hi) - c.p0
        };
        let base = direction(&back);
        let turn = |c: &Cubic| {
            let d = direction(c);
            // The angle from the way back, against the direction from x to y.
            let a = (-base.cross(d)).atan2(base.dot(d));
            if a <= 0.0 { a + std::f64::consts::TAU } else { a }
        };
        let turns: Vec<f64> = curves.iter().map(turn).collect();
        let best = (0..free.len()).min_by(|&a, &b| turns[a].total_cmp(&turns[b])).unwrap_or(0);
        free[best]
    }

    /// Joins neighbour edges of the same source curve and lines in the same direction.
    fn join(&self, mut steps: Vec<&Step>) -> Vec<Cubic> {
        let sources = |s: &Step| -> Vec<(u32, f64, f64)> {
            let e = &self.edges[s.edge as usize];
            if s.back { e.sources.iter().map(|&(c, a, b)| (c, b, a)).collect() } else { e.sources.clone() }
        };
        let follows = |a: &(u32, f64, f64), b: &(u32, f64, f64)| {
            let size = self.sources[a.0 as usize].c.extent().max(1e-300);
            a.0 == b.0 && (a.1 < a.2) == (b.1 < b.2) && (a.2 - b.1).abs() * size <= self.tolerance * 16.0
        };
        // Start at a point that must stay.
        let n = steps.len();
        let start = (0..n).find(|&i| {
            let (a, b) = (sources(steps[(i + n - 1) % n]), sources(steps[i]));
            !a.iter().any(|x| b.iter().any(|y| follows(x, y)))
        });
        steps.rotate_left(start.unwrap_or(0));
        let mut curves: Vec<Cubic> = Vec::new();
        let mut i = 0;
        while i < n {
            let mut run = sources(steps[i]);
            let from = steps[i].from;
            let mut to = steps[i].to;
            let mut k = i + 1;
            while k < n {
                let next = sources(steps[k]);
                let longer: Vec<(u32, f64, f64)> =
                    run.iter().filter_map(|a| next.iter().find(|b| follows(a, b)).map(|b| (a.0, a.1, b.2))).collect();
                if longer.is_empty() {
                    break;
                }
                run = longer;
                to = steps[k].to;
                k += 1;
            }
            let (a, b) = (self.vertices[from as usize], self.vertices[to as usize]);
            let (source, t0, t1) = run[0];
            let c = &self.sources[source as usize].c;
            curves.push(if c.is_line() { Cubic::line(a, b) } else { attach(c.sub(t0, t1), a, b) });
            i = k;
        }
        join_lines(curves, self.tolerance)
    }
}

/// A boundary edge in the direction of its contour.
struct Step {
    edge: u32,
    back: bool,
    from: u32,
    to: u32,
}

/// Moves the ends of a curve. The handles move with the ends.
fn attach(c: Cubic, a: Pt, b: Pt) -> Cubic {
    Cubic::new(a, c.p1 + (a - c.p0), c.p2 + (b - c.p3), b)
}

/// Removes points between lines that have the same direction.
fn join_lines(mut curves: Vec<Cubic>, tolerance: f64) -> Vec<Cubic> {
    let n = curves.len();
    let lines: Vec<bool> = curves.iter().map(Cubic::is_line).collect();
    let straight = |a: Pt, m: Pt, b: Pt| match (b - a).unit() {
        Some(u) => (m - a).cross(u).abs() <= tolerance && (m - a).dot(u) > 0.0 && (b - m).dot(u) > 0.0,
        None => false,
    };
    let Some(start) = (0..n).find(|&i| {
        let before = (i + n - 1) % n;
        !(lines[i] && lines[before] && straight(curves[before].p0, curves[i].p0, curves[i].p3))
    }) else {
        return curves;
    };
    curves.rotate_left(start);
    let mut out: Vec<Cubic> = Vec::with_capacity(n);
    // The points that the last line of `out` leaves out.
    let mut skipped: Vec<Pt> = Vec::new();
    for c in curves {
        if let Some(last) = out.last_mut() {
            if c.is_line() && last.is_line() && straight(last.p0, c.p0, c.p3) && skipped.iter().all(|&m| straight(last.p0, m, c.p3)) {
                skipped.push(c.p0);
                *last = Cubic::line(last.p0, c.p3);
                continue;
            }
        }
        skipped.clear();
        out.push(c);
    }
    out
}

/// Puts each hole into the contour around it. Each outer contour is one face.
fn split_faces(contours: Vec<Vec<Cubic>>) -> Vec<Path> {
    let area = |c: &Vec<Cubic>| c.iter().map(Cubic::area).sum::<f64>();
    let (outer, holes): (Vec<_>, Vec<_>) = contours.into_iter().partition(|c| area(c) > 0.0);
    let mut faces: Vec<(f64, Path)> = outer.into_iter().map(|c| (area(&c), to_path(vec![c]))).collect();
    for hole in holes {
        let curves = &hole[..];
        let inside = |p: &Path| {
            // A vertex of the hole can touch the outer contour, so more points vote.
            let votes = curves.iter().take(9).filter(|c| p.contains(c.eval(0.5))).count();
            votes * 2 > curves.len().min(9)
        };
        let best = (0..faces.len()).filter(|&i| inside(&faces[i].1)).min_by(|&a, &b| faces[a].0.total_cmp(&faces[b].0));
        if let Some(i) = best {
            faces[i].1.subpaths.push(Subpath::from_curves(&hole, true));
        }
    }
    faces.into_iter().map(|f| f.1).collect()
}

fn coordinates(c: &Cubic, steep: bool) -> ([f64; 4], [f64; 4]) {
    let (x, y) = (c.points().map(|p| p.x), c.points().map(|p| p.y));
    if steep { (y, x) } else { (x, y) }
}

fn eval_at(c: &[f64; 4], t: f64) -> f64 {
    let s = 1.0 - t;
    c[0] * (s * s * s) + 3.0 * t * s * (c[1] * s + c[2] * t) + c[3] * (t * t * t)
}

/// Cuts a source curve at its extrema and inflections.
fn cut(sources: &[Source], source: u32, start: u32, end: u32, turn: Matrix, nodes: &mut Vec<Node>, out: &mut Vec<Piece>) {
    let original = sources[source as usize].c;
    let c = original.map(|p| turn.apply(p));
    let mut add = |c: Cubic, t0: f64, t1: f64, start: u32, end: u32| {
        let line = c.is_line();
        out.push(Piece { slope: Slope::of(&c), bounds: Bounds::of([c.p0, c.p3]), c, source, t0, t1, start, end, line });
    };
    if original.is_line() {
        add(c, 0.0, 1.0, start, end);
        return;
    }
    let mut cuts: Vec<f64> = c.extrema().into_iter().chain(c.inflections()).filter(|t| *t > 1e-9 && *t < 1.0 - 1e-9).collect();
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|b, a| *b - *a < 1e-9);
    cuts.push(1.0);
    let (mut t0, mut from) = (0.0, start);
    for t1 in cuts {
        let to = if t1 == 1.0 {
            end
        } else {
            nodes.push(Node { p: c.eval(t1), original: original.eval(t1), anchor: false });
            nodes.len() as u32 - 1
        };
        let mut part = c.sub(t0, t1);
        // The ends are the same numbers as in the neighbour pieces.
        part.p0 = nodes[from as usize].p;
        part.p3 = nodes[to as usize].p;
        add(part, t0, t1, from, to);
        t0 = t1;
        from = to;
    }
}

/// Finds all common points, makes the vertices, and cuts the pieces there.
fn build_edges(sources: &[Source], pieces: Vec<Piece>, mut nodes: Vec<Node>, tolerance: f64, noise: f64, turn: Matrix) -> (Vec<Edge>, Vec<Pt>) {
    // Pairs with overlapping boxes, from a sweep along x.
    let mut order: Vec<u32> = (0..pieces.len() as u32).collect();
    order.sort_by(|&a, &b| pieces[a as usize].bounds.x0.total_cmp(&pieces[b as usize].bounds.x0).then(a.cmp(&b)));
    let hits: Vec<(u32, u32, Contact)> = (0..order.len())
        .into_par_iter()
        .with_min_len(16)
        .flat_map_iter(|i| {
            let a = &pieces[order[i] as usize];
            let (pieces, order) = (&pieces, &order);
            order[i + 1..].iter().take_while(move |&&k| pieces[k as usize].bounds.x0 <= a.bounds.x1 + tolerance).filter_map(move |&k| {
                let b = &pieces[k as usize];
                if a.bounds.y0 > b.bounds.y1 + tolerance || b.bounds.y0 > a.bounds.y1 + tolerance {
                    return None;
                }
                match contact((&a.c, a.line, a.slope), (&b.c, b.line, b.slope), tolerance, noise) {
                    Contact::Points(p) if p.is_empty() => None,
                    c => Some((order[i], k, c)),
                }
            })
        })
        .collect();

    // Each piece gets the points where it must be cut: its parameter and the node.
    let mut cuts: Vec<Vec<(f64, u32)>> = pieces.iter().map(|p| vec![(0.0, p.start), (1.0, p.end)]).collect();
    let mut same = Vec::new();
    for (i, k, c) in hits {
        let (a, b) = (&pieces[i as usize], &pieces[k as usize]);
        match c {
            Contact::Same => same.push((i, k)),
            Contact::Points(points) => {
                for (s, t) in points {
                    let node = nodes.len() as u32;
                    let original = sources[a.source as usize].c.eval(a.t0 + (a.t1 - a.t0) * s);
                    nodes.push(Node { p: a.c.eval(s).lerp(b.c.eval(t), 0.5), original, anchor: false });
                    cuts[i as usize].push((s, node));
                    cuts[k as usize].push((t, node));
                }
            }
        }
    }

    let vertex = cluster(&nodes, tolerance);
    for c in cuts.iter_mut().flatten() {
        c.1 = vertex[c.1 as usize];
    }

    // Cut the pieces that pass a node within the tolerance.
    let mut by_x: Vec<u32> = (0..nodes.len() as u32).collect();
    by_x.sort_by(|&a, &b| nodes[a as usize].p.x.total_cmp(&nodes[b as usize].p.x).then(a.cmp(&b)));
    let near: Vec<Vec<(f64, u32)>> = pieces
        .par_iter()
        .zip(&cuts)
        .with_min_len(16)
        .map(|(piece, own)| {
            let b = piece.bounds.grow(tolerance);
            let mut out: Vec<(f64, u32)> = Vec::new();
            let mut graph = None;
            let first = by_x.partition_point(|&n| nodes[n as usize].p.x < b.x0);
            for &n in &by_x[first..] {
                let p = nodes[n as usize].p;
                if p.x > b.x1 {
                    break;
                }
                let v = vertex[n as usize];
                if !b.contains(p) || own.iter().any(|c| c.1 == v) || out.iter().any(|c| c.1 == v) {
                    continue;
                }
                let graph = graph.get_or_insert_with(|| Graph::new(&piece.c, piece.line, piece.slope));
                if let Some(t) = graph.passes(p, tolerance) {
                    out.push((t, v));
                }
            }
            out
        })
        .collect();
    for (c, n) in cuts.iter_mut().zip(near) {
        c.extend(n);
    }
    // Pieces with the same position must have the same vertices.
    for _ in 0..8 {
        let mut changed = false;
        for &(i, k) in &same {
            for (from, to) in [(i as usize, k as usize), (k as usize, i as usize)] {
                let target = Graph::new(&pieces[to].c, pieces[to].line, frame_of(&pieces[to], &pieces[from]));
                for n in 0..cuts[from].len() {
                    let (t, v) = cuts[from][n];
                    if cuts[to].iter().any(|c| c.1 == v) {
                        continue;
                    }
                    if let Some(t) = target.passes(pieces[from].c.eval(t), tolerance * 4.0) {
                        cuts[to].push((t, v));
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    // The position of a vertex is the first anchor point in it, or else the first node.
    let mut representative: HashMap<u32, u32> = HashMap::new();
    for (i, n) in nodes.iter().enumerate() {
        let r = representative.entry(vertex[i]).or_insert(i as u32);
        if n.anchor && !nodes[*r as usize].anchor {
            *r = i as u32;
        }
    }
    let position = |v: u32| &nodes[representative[&v] as usize];

    let mut edges = Vec::new();
    for (piece, mut list) in pieces.iter().zip(cuts) {
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
        for w in list.windows(2) {
            let ((t0, a), (t1, b)) = (w[0], w[1]);
            if a == b {
                continue;
            }
            let s = &sources[piece.source as usize];
            let at = |t: f64| if t == 0.0 { piece.t0 } else if t == 1.0 { piece.t1 } else { piece.t0 + (piece.t1 - piece.t0) * t };
            let (pa, pb) = (position(a).p, position(b).p);
            let c = if piece.line { Cubic::line(pa, pb) } else { attach(piece.c.sub(t0, t1), pa, pb) };
            edges.push(Edge { a, b, c, delta: vec![(s.operand, 1)], sources: vec![(piece.source, at(t0), at(t1))] });
        }
    }
    let edges = merge(edges, tolerance);
    // Clean coordinates such as 10 instead of 9.999999999999998. The step is far below the
    // tolerance.
    let step = 2f64.powi((tolerance * 0.05).log2().floor() as i32);
    let round = |v: f64| if v.abs() < step * 9e15 { (v / step).round() * step } else { v };
    let mut vertices = vec![pt(0.0, 0.0); nodes.len()];
    for (&v, &r) in &representative {
        let n = &nodes[r as usize];
        vertices[v as usize] = if n.anchor { n.original } else { pt(round(n.original.x), round(n.original.y)) };
    }
    let _ = turn;
    (edges, vertices)
}

/// Pieces that are the same curve can have different types only when one of them is an axis line.
fn frame_of(piece: &Piece, other: &Piece) -> Slope {
    if piece.slope == Slope::Axis { other.slope } else { piece.slope }
}

/// Gives each node the number of the first node in its group. Nodes within the tolerance are
/// in the same group.
fn cluster(nodes: &[Node], tolerance: f64) -> Vec<u32> {
    let mut root: Vec<u32> = (0..nodes.len() as u32).collect();
    fn find(root: &mut [u32], mut i: u32) -> u32 {
        while root[i as usize] != i {
            root[i as usize] = root[root[i as usize] as usize];
            i = root[i as usize];
        }
        i
    }
    let cell = |p: Pt| ((p.x / tolerance).floor() as i64, (p.y / tolerance).floor() as i64);
    let mut grid: HashMap<(i64, i64), Vec<u32>> = HashMap::with_capacity(nodes.len());
    for (i, n) in nodes.iter().enumerate() {
        let (cx, cy) = cell(n.p);
        for x in cx.saturating_sub(1)..=cx.saturating_add(1) {
            for y in cy.saturating_sub(1)..=cy.saturating_add(1) {
                for &k in grid.get(&(x, y)).into_iter().flatten() {
                    if nodes[k as usize].p.dist(n.p) <= tolerance {
                        let (a, b) = (find(&mut root, i as u32), find(&mut root, k));
                        root[a.max(b) as usize] = a.min(b);
                    }
                }
            }
        }
        grid.entry((cx, cy)).or_default().push(i as u32);
    }
    (0..nodes.len() as u32).map(|i| find(&mut root, i)).collect()
}

/// Edges between the same vertices with the same position become one edge.
fn merge(edges: Vec<Edge>, tolerance: f64) -> Vec<Edge> {
    let mut order: Vec<usize> = (0..edges.len()).collect();
    let key = |e: &Edge| (e.a.min(e.b), e.a.max(e.b));
    order.sort_by_key(|&i| (key(&edges[i]), i));
    let mut slots: Vec<Option<Edge>> = edges.into_iter().map(Some).collect();
    let mut out: Vec<(usize, Edge)> = Vec::with_capacity(slots.len());
    let mut i = 0;
    while i < order.len() {
        let Some(first) = slots[order[i]].take() else { break };
        let k = key(&first);
        let mut group = vec![(order[i], first)];
        i += 1;
        while i < order.len() && slots[order[i]].as_ref().is_some_and(|e| key(e) == k) {
            let Some(e) = slots[order[i]].take() else { break };
            let near = |a: &Cubic, b: &Cubic| [0.5, 0.25, 0.75].iter().all(|&t| b.nearest(a.eval(t)).1 <= tolerance * 2.0);
            match group.iter_mut().find(|g| near(&g.1.c, &e.c) && near(&e.c, &g.1.c)) {
                Some((_, g)) => {
                    let back = g.a != e.a;
                    for (op, d) in e.delta {
                        let d = if back { -d } else { d };
                        match g.delta.iter_mut().find(|x| x.0 == op) {
                            Some(x) => x.1 += d,
                            None => g.delta.push((op, d)),
                        }
                    }
                    g.sources.extend(e.sources.iter().map(|&(s, a, b)| if back { (s, b, a) } else { (s, a, b) }));
                }
                None => group.push((order[i], e)),
            }
            i += 1;
        }
        // An edge that changes nothing is not a boundary.
        for (_, e) in &mut group {
            e.delta.retain(|d| d.1 != 0);
        }
        out.extend(group.into_iter().filter(|g| !g.1.delta.is_empty()));
    }
    // The original order gives contours that start at the first shape.
    out.sort_by_key(|e| e.0);
    out.into_iter().map(|e| e.1).collect()
}

/// Finds the intervals that contain a value. An interval is in the level where it covers at
/// most two cells.
struct Spans {
    low: f64,
    scale: f64,
    levels: Vec<Vec<Vec<u32>>>,
}

impl Spans {
    fn new(items: impl Iterator<Item = (f64, f64)>) -> Spans {
        let items: Vec<(f64, f64)> = items.map(|(a, b)| (a.min(b), a.max(b))).collect();
        let low = items.iter().fold(f64::INFINITY, |m, i| m.min(i.0));
        let high = items.iter().fold(f64::NEG_INFINITY, |m, i| m.max(i.1));
        let depth = (items.len().max(1).ilog2() as usize).min(14);
        let scale = if high > low { 1.0 / (high - low) } else { 0.0 };
        let mut s = Spans { low, scale, levels: (0..=depth).map(|k| vec![Vec::new(); 1 << k]).collect() };
        for (i, &(a, b)) in items.iter().enumerate() {
            for level in (0..=depth).rev() {
                let (x, y) = (s.cell(a, level), s.cell(b, level));
                if y - x <= 1 {
                    s.levels[level][x].push(i as u32);
                    if y != x {
                        s.levels[level][y].push(i as u32);
                    }
                    break;
                }
            }
        }
        s
    }

    fn cell(&self, v: f64, level: usize) -> usize {
        let n = 1usize << level;
        (((v - self.low) * self.scale * n as f64) as usize).min(n - 1)
    }

    fn visit(&self, v: f64, mut f: impl FnMut(usize)) {
        for (level, cells) in self.levels.iter().enumerate() {
            for &i in &cells[self.cell(v, level)] {
                f(i as usize);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::geom::testing::Rng;
    use super::super::path::Anchor;
    use super::*;
    use crate::studio5::outline::Window;

    /// Flatness for comparisons. The error of the lines must be far below the limit of a test.
    const FINE: f64 = 2e-4;
    const OPS: [PathOp; 4] = [PathOp::Combine, PathOp::Subtract, PathOp::Intersect, PathOp::Exclude];

    fn area(p: &Path) -> f64 {
        p.subpaths.iter().map(Subpath::area).sum()
    }

    /// Compares a result with the direct rasterization of the inputs.
    fn check(a: &Path, b: &Path, op: PathOp, note: &str) -> Path {
        let r = boolean(a, b, op).unwrap_or_else(|e| panic!("{note} {op:?}: {e}\n{}\n{}", a.to_svg(9, false), b.to_svg(9, false)));
        let window = Window { x: 0, y: 0, w: 48, h: 48 };
        // One component with the inputs as operands, so compound inputs work too.
        let draw = |p: &Path| crate::studio5::outline::coverage(&p.parts(Matrix::IDENTITY, FINE), window, p.rule);
        let (ca, cb, cr) = (draw(a), draw(b), draw(&r));
        let direct = {
            let mut parts = a.parts(Matrix::IDENTITY, FINE);
            if parts.len() == 1 && b.components().len() == 1 && a.rule == b.rule {
                let mut second = b.parts(Matrix::IDENTITY, FINE).remove(0);
                second.op = op;
                parts.push(second);
                Some(crate::studio5::outline::coverage(&parts, window, a.rule))
            } else {
                None
            }
        };
        for i in 0..cr.len() {
            let (x, y, z) = (ca[i], cb[i], cr[i]);
            match &direct {
                Some(d) => assert!((d[i] - z).abs() < 0.002, "{note} {op:?} pixel {},{}: {} instead of {}\n{}\n{}\n= {}", i % 48, i / 48, z, d[i], a.to_svg(9, false), b.to_svg(9, false), r.to_svg(9, false)),
                None => {
                    // Limits for the covered part of a pixel.
                    let (low, high) = match op {
                        PathOp::Combine => (x.max(y), (x + y).min(1.0)),
                        PathOp::Subtract => ((x - y).max(0.0), x.min(1.0 - y)),
                        PathOp::Intersect => ((x + y - 1.0).max(0.0), x.min(y)),
                        PathOp::Exclude => ((x - y).abs(), (x + y).min(2.0 - x - y)),
                    };
                    assert!(z >= low - 0.002 && z <= high + 0.002, "{note} {op:?} pixel {},{}: {z} not in {low}..{high}", i % 48, i / 48);
                }
            }
        }
        r
    }

    fn check_all(a: &Path, b: &Path, note: &str) -> [Path; 4] {
        let r = OPS.map(|op| check(a, b, op, note));
        // |A or B| + |A and B| = |A| + |B| and so on.
        let (ua, ub) = (area(&unite(a).unwrap()), area(&unite(b).unwrap()));
        let [union, minus, both, xor] = [0, 1, 2, 3].map(|i| area(&r[i]));
        let limit = 1e-3 * (1.0 + ua + ub);
        assert!((union + both - ua - ub).abs() < limit, "{note}: {union} + {both} != {ua} + {ub}");
        assert!((minus + both - ua).abs() < limit, "{note}: {minus} + {both} != {ua}");
        assert!((union - both - xor).abs() < limit, "{note}: {union} - {both} != {xor}");
        r
    }

    #[test]
    fn two_squares() {
        let (a, b) = (Path::rect(0.0, 0.0, 20.0, 20.0), Path::rect(10.0, 10.0, 20.0, 20.0));
        let [union, minus, both, xor] = check_all(&a, &b, "squares");
        assert_eq!(union.anchor_count(), 8);
        assert_eq!(area(&union), 700.0);
        assert_eq!((minus.anchor_count(), area(&minus)), (6, 300.0));
        assert_eq!(both.bounds(), Path::rect(10.0, 10.0, 10.0, 10.0).bounds());
        assert_eq!((both.anchor_count(), area(&both)), (4, 100.0));
        assert_eq!((xor.subpaths.len(), area(&xor)), (2, 600.0));
        assert_eq!(both.to_svg(3, false), "M20 10 V20 H10 V10 Z");
    }

    #[test]
    fn shared_boundaries_disappear() {
        // Two squares side by side make one rectangle with four points.
        let (a, b) = (Path::rect(0.0, 0.0, 20.0, 20.0), Path::rect(20.0, 0.0, 20.0, 20.0));
        let [union, minus, both, _] = check_all(&a, &b, "neighbours");
        assert_eq!((union.subpaths.len(), union.anchor_count(), area(&union)), (1, 4, 800.0));
        assert_eq!((minus.anchor_count(), area(&minus)), (4, 400.0));
        assert!(both.subpaths.is_empty());
        // A shared part of an edge, and the opposite direction.
        let mut c = Path::rect(20.0, 5.0, 10.0, 10.0);
        c.reverse();
        let [union, ..] = check_all(&a, &c, "partial edge");
        assert_eq!((union.subpaths.len(), union.anchor_count(), area(&union)), (1, 8, 500.0));
    }

    #[test]
    fn a_shape_with_itself() {
        let shapes = [
            Path::rect(3.0, 4.0, 30.0, 25.0),
            Path::ellipse(pt(24.0, 24.0), 20.0, 14.0),
            Path::from_svg("M5 5 C30 0 12 30 40 40 C50 44 45 10 30 8 Z").unwrap(),
        ];
        for (i, s) in shapes.iter().enumerate() {
            for m in [Matrix::IDENTITY, Matrix::rotate(33.0).about(pt(24.0, 24.0))] {
                let s = s.transform(m);
                let mut back = s.clone();
                back.reverse();
                for other in [&s, &back] {
                    let [union, minus, both, xor] = check_all(&s, other, &format!("same shape {i}"));
                    assert_eq!(union.anchor_count(), s.anchor_count(), "shape {i}: {}", union.to_svg(3, false));
                    assert_eq!(both.anchor_count(), s.anchor_count());
                    assert!(minus.subpaths.is_empty() && xor.subpaths.is_empty());
                }
            }
        }
    }

    #[test]
    fn results_keep_the_original_curves() {
        let (a, b) = (Path::ellipse(pt(16.0, 24.0), 14.0, 14.0), Path::ellipse(pt(30.0, 24.0), 14.0, 14.0));
        let [union, minus, both, _] = check_all(&a, &b, "circles");
        // Two crossing points. The other points are anchors of the circles.
        assert_eq!(union.anchor_count(), 2 + 6);
        assert_eq!(both.anchor_count(), 2 + 2);
        assert_eq!(minus.anchor_count(), 2 + 4);
        // The intersection of two circles is known.
        let (r, d) = (14.0f64, 14.0f64);
        let exact = 2.0 * r * r * (d / (2.0 * r)).acos() - d * 0.5 * (4.0 * r * r - d * d).sqrt();
        assert!((area(&both) - exact).abs() < 0.2, "{} {exact}", area(&both));
    }

    #[test]
    fn touching_shapes() {
        // Two circles that touch in one point, two squares with a common corner, a circle in a square.
        let c = |x: f64, y: f64, r: f64| Path::ellipse(pt(x, y), r, r);
        let [union, _, both, _] = check_all(&c(12.0, 24.0, 10.0), &c(32.0, 24.0, 10.0), "touching circles");
        assert!(both.subpaths.is_empty());
        assert!((area(&union) - 2.0 * area(&c(0.0, 0.0, 10.0))).abs() < 1e-3);
        let [union, _, both, _] = check_all(&Path::rect(4.0, 4.0, 10.0, 10.0), &Path::rect(14.0, 14.0, 10.0, 10.0), "corner");
        assert_eq!((union.subpaths.len(), both.subpaths.len()), (2, 0));
        let [union, minus, both, _] = check_all(&Path::rect(4.0, 4.0, 40.0, 40.0), &c(24.0, 24.0, 20.0), "circle in a square");
        assert_eq!(union.anchor_count(), 4);
        assert_eq!((minus.subpaths.len(), both.subpaths.len()), (4, 1));
        assert_eq!(both.anchor_count(), 4);
        // The inner circle touches the outer circle.
        let [_, minus, ..] = check_all(&c(24.0, 24.0, 20.0), &c(34.0, 24.0, 10.0), "inner touch");
        assert!((area(&minus) - 0.75 * area(&c(0.0, 0.0, 20.0))).abs() < 0.01);
        // Nearly touching: the gap and the overlap are below the tolerance or just above it.
        for k in -8..=8 {
            let d = if k == 0 { 0.0 } else { (k as f64).signum() * 10f64.powi(-(k as i32).abs() - 1) };
            check_all(&c(12.0, 24.0, 10.0), &c(32.0 + d, 24.0, 10.0), &format!("gap {d}"));
            check_all(&c(24.0, 24.0, 20.0), &c(34.0 + d, 24.0, 10.0), &format!("inner gap {d}"));
            check_all(&Path::rect(4.0, 4.0, 10.0, 10.0), &Path::rect(14.0 + d, 6.0, 10.0, 10.0), &format!("side gap {d}"));
        }
    }

    #[test]
    fn fill_rules_and_self_crossings() {
        let star = "M24 2 L37 44 L3 17 L45 17 L11 44 Z";
        let nonzero = Path::from_svg(star).unwrap();
        let mut evenodd = nonzero.clone();
        evenodd.rule = FillRule::EvenOdd;
        let (a, b) = (unite(&nonzero).unwrap(), unite(&evenodd).unwrap());
        assert_eq!((a.subpaths.len(), a.anchor_count()), (1, 10));
        assert_eq!((b.subpaths.len(), b.anchor_count()), (5, 15), "the star points touch at the corners of the pentagon");
        assert!(area(&a) > area(&b));
        let window = Window { x: 0, y: 0, w: 48, h: 48 };
        for (p, q) in [(&nonzero, &a), (&evenodd, &b)] {
            let (x, y) = (p.coverage(Matrix::IDENTITY, window), q.coverage(Matrix::IDENTITY, window));
            assert!(x.iter().zip(&y).all(|(x, y)| (x - y).abs() < 1e-3));
        }
        // A curve with a loop, and a figure eight.
        for text in ["M5 40 C60 -20 -15 -20 40 40 Z", "M10 10 C60 60 60 -10 10 40 C-10 60 -10 -10 10 10 Z", "M4 4 H40 V40 H4 V4 H40 V40 H4 Z"] {
            let p = Path::from_svg(text).unwrap();
            check_all(&p, &Path::rect(20.0, 0.0, 9.0, 60.0), text);
        }
        // A line without an area gives nothing.
        assert!(unite(&Path::from_svg("M0 0 L10 10").unwrap()).unwrap().subpaths.is_empty());
        assert!(unite(&Path::new()).unwrap().subpaths.is_empty());
    }

    #[test]
    fn compound_paths_apply_their_operations() {
        let mut p = Path::rect(4.0, 4.0, 30.0, 30.0);
        p.append(&Path::ellipse(pt(20.0, 20.0), 10.0, 10.0), PathOp::Subtract);
        p.append(&Path::rect(18.0, 18.0, 26.0, 26.0), PathOp::Exclude);
        let r = unite(&p).unwrap();
        let window = Window { x: 0, y: 0, w: 48, h: 48 };
        let (x, y) = (p.coverage(Matrix::IDENTITY, window), r.coverage(Matrix::IDENTITY, window));
        assert!(x.iter().zip(&y).all(|(x, y)| (x - y).abs() < 1e-3));
        assert_eq!(r.components().len(), 1);
    }

    fn random_path(r: &mut Rng, kind: usize) -> Path {
        let n = 3 + r.index(5);
        let mut q = |grid: bool| {
            let p = pt(r.range(2.0, 46.0), r.range(2.0, 46.0));
            if grid { pt((p.x / 6.0).round() * 6.0, (p.y / 6.0).round() * 6.0) } else { p }
        };
        let mut p: Path = match kind {
            0 => Subpath::polygon((0..n).map(|_| q(false)), true).into(),
            // Points on a coarse grid give many shared corners and edges.
            1 => Subpath::polygon((0..n).map(|_| q(true)), true).into(),
            2 => Subpath::new((0..n).map(|_| Anchor::with_handles(q(false), q(false), q(false))).collect(), true).into(),
            3 => Subpath::new((0..n).map(|_| { let a = q(true); Anchor::smooth(a, q(true)) }).collect(), true).into(),
            _ => {
                let (c, s) = (q(true), q(false));
                Path::ellipse(c, 6.0 + (s.x / 6.0).floor() * 2.0, 6.0 + (s.y / 6.0).floor() * 2.0)
            }
        };
        if n % 2 == 0 {
            p.rule = FillRule::EvenOdd;
        }
        p
    }

    const ROUNDS: usize = 20000;

    #[test]
    fn random_shapes_agree_with_the_rasterizer() {
        let mut r = Rng(20_240_607);
        for round in 0..ROUNDS {
            let (ka, kb) = (r.index(5), r.index(5));
            let (a, mut b) = (random_path(&mut r, ka), random_path(&mut r, kb));
            b.rule = a.rule;
            check_all(&a, &b, &format!("round {round}, types {ka} {kb}"));
        }
    }
}
#[cfg(test)]
mod debug {
    use super::*;
    #[test]
    fn debug_case() {
        let a = Path::from_svg("M30.418828452 39.338403064 L42.13509866 10.447143687 L13.998983104 27.638678056 L29.512432094 32.587013614 L44.793779838 13.564012982 L37.990611489 12.358040424 L26.566751107 3.752959847 Z").unwrap();
        let b = Path::from_svg("M42 6 C30 36 24 18 24 18 C24 18 48 -30 30 6 C12 42 0 78 18 42 C36 6 0 30 6 36 C12 42 -12 12 18 24 C48 36 54 30 42 24 C30 18 54 -24 42 6 Z").unwrap();
        println!("rules {:?} {:?}", a.rule, b.rule);
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let (mut a, mut b) = (a.clone(), b.clone());
            a.rule = rule;
            b.rule = rule;
            let r = boolean(&a, &b, PathOp::Combine).unwrap();
            for s in &r.subpaths {
                println!("{:?} area {:.4}: {}", rule, s.area(), Path::from(s.clone()).to_svg(5, false));
            }
        }
        let b2 = &b.subpaths[0].curves()[1];
        for i in 0..=10 {
            println!("{i} {:?}", b2.eval(i as f64 / 10.0));
        }
    }
}
