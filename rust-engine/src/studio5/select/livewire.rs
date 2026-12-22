//! Magnetic Lasso: a line that follows the edges of the image near the pointer.
//!
//! The method is the live wire of Mortensen and Barrett, "Intelligent scissors for image
//! composition" (1995): the line is the path with the lowest cost between two points, and
//! the cost is low on strong edges. The path uses the corners between pixels, so a hard edge
//! gives an exact line. A last step moves each point to the position of the strongest
//! gradient inside the pixel.
//!
//! The UI makes an [`EdgeMap`] when the tool starts. Then it calls [`LiveWire::start`],
//! [`LiveWire::move_to`] for each pointer event, [`LiveWire::click`] for a manual anchor and
//! [`LiveWire::close`] at the end.

use std::sync::Arc;

use rayon::prelude::*;

use super::contour::simplify;
use crate::rt_core::raster::Surface;

/// The gradient of the image at each corner between pixels.
pub struct EdgeMap {
    /// Number of corners in one row: image width + 1.
    w: i32,
    h: i32,
    /// Horizontal and vertical difference. A step from black to white has the length 1.
    grad: Vec<[f32; 2]>,
}

impl EdgeMap {
    pub fn new(img: &Surface) -> Self {
        let (iw, ih) = (img.w as usize, img.h as usize);
        let (w, h) = (iw + 1, ih + 1);
        // Transparent pixels count as black, so the edge of a layer is an edge.
        let value = |x: i32, y: i32, c: usize| -> f32 {
            let (x, y) = (x.clamp(0, iw as i32 - 1) as usize, y.clamp(0, ih as i32 - 1) as usize);
            let p = &img.data[(y * iw + x) * 4..][..4];
            if c == 3 { p[3] as f32 } else { p[c] as f32 * p[3] as f32 / 255.0 }
        };
        let mut grad = vec![[0.0f32; 2]; w * h];
        grad.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, g) in row.iter_mut().enumerate() {
                let (x, y) = (x as i32, y as i32);
                let mut best = 0.0;
                // The channel with the largest difference decides.
                for c in 0..4 {
                    // Weights of a 2 x 2 difference after a small blur with 1, 2, 1.
                    const SIDE: [f32; 4] = [-1.0, -1.0, 1.0, 1.0];
                    const ALONG: [f32; 4] = [0.125, 0.375, 0.375, 0.125];
                    const ACROSS: [f32; 4] = [0.25, 0.75, 0.75, 0.25];
                    let (mut gx, mut gy) = (0.0, 0.0);
                    for j in 0..4 {
                        for i in 0..4 {
                            let v = value(x + i as i32 - 2, y + j as i32 - 2, c);
                            gx += v * SIDE[i] * ACROSS[i] * ALONG[j];
                            gy += v * SIDE[j] * ACROSS[j] * ALONG[i];
                        }
                    }
                    let m = gx * gx + gy * gy;
                    if m > best {
                        best = m;
                        *g = [gx / 255.0, gy / 255.0];
                    }
                }
            }
        });
        Self { w: w as i32, h: h as i32, grad }
    }

    #[inline(always)]
    fn at(&self, x: i32, y: i32) -> [f32; 2] {
        self.grad[(y * self.w + x) as usize]
    }

    /// Length of the gradient. Positions outside of the image have no gradient.
    #[inline(always)]
    fn strength(&self, x: i32, y: i32) -> f32 {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return 0.0;
        }
        let g = self.at(x, y);
        (g[0] * g[0] + g[1] * g[1]).sqrt()
    }

    /// The strength at a position between corners.
    fn strength_at(&self, x: f32, y: f32) -> f32 {
        let (ix, iy) = (x.floor(), y.floor());
        let (tx, ty) = (x - ix, y - iy);
        let (ix, iy) = (ix as i32, iy as i32);
        let a = self.strength(ix, iy) * (1.0 - tx) + self.strength(ix + 1, iy) * tx;
        let b = self.strength(ix, iy + 1) * (1.0 - tx) + self.strength(ix + 1, iy + 1) * tx;
        a * (1.0 - ty) + b * ty
    }

    /// Moves a corner to the largest gradient across the edge, by at most 0.75 pixels.
    fn refine(&self, x: i32, y: i32, threshold: f32) -> (f32, f32) {
        let (px, py) = (x as f32, y as f32);
        let g = self.strength(x, y);
        if g < threshold || g < 1e-4 {
            return (px, py);
        }
        let d = self.at(x, y);
        let (nx, ny) = (d[0] / g, d[1] / g);
        let (a, b) = (self.strength_at(px - nx, py - ny), self.strength_at(px + nx, py + ny));
        let curve = a - 2.0 * g + b;
        if curve >= -1e-6 {
            return (px, py);
        }
        // The top of the parabola through the three values.
        let t = (0.5 * (a - b) / curve).clamp(-0.75, 0.75);
        ((px + t * nx).clamp(0.0, self.w as f32 - 1.0), (py + t * ny).clamp(0.0, self.h as f32 - 1.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Largest distance in pixels between the pointer and the line, 1 to 256.
    pub width: f32,
    /// The smallest step of an edge in percent of the step from black to white, 1 to 100.
    pub contrast: f32,
    /// 0 to 100. A larger value sets the automatic anchors at a smaller distance.
    pub frequency: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self { width: 10.0, contrast: 10.0, frequency: 57.0 }
    }
}

impl Options {
    /// Distance in pixels between two automatic anchors.
    pub fn spacing(&self) -> f32 {
        8.0 + (100.0 - self.frequency.clamp(0.0, 100.0)) * 1.2
    }
}

type Node = (i32, i32);

/// The state of one lasso line. All positions are in document pixels.
#[derive(Clone)]
pub struct LiveWire {
    edges: Arc<EdgeMap>,
    options: Options,
    /// Corners of the line up to the last anchor.
    fixed: Vec<Node>,
    /// The position of each anchor in `fixed`, and whether the user set it.
    anchors: Vec<(usize, bool)>,
    /// Corners from the last anchor to the pointer. The first one is the anchor.
    live: Vec<Node>,
    /// Pointer positions since the last anchor.
    trail: Vec<(f32, f32)>,
    zone: Zone,
}

/// The corners near the pointer trail, where the line can go.
#[derive(Clone)]
struct Zone {
    /// High byte: number of the current zone. Low byte: 255 on the trail, 0 at the border.
    marks: Vec<u16>,
    id: u16,
    /// Box of the marked corners: min x, min y, max x, max y.
    bounds: [i32; 4],
    /// The strongest gradient in the zone.
    peak: f32,
}

impl LiveWire {
    pub fn new(edges: Arc<EdgeMap>, options: Options) -> Self {
        let n = edges.grad.len();
        let options = Options {
            width: options.width.clamp(1.0, 256.0),
            contrast: options.contrast.clamp(1.0, 100.0),
            frequency: options.frequency.clamp(0.0, 100.0),
        };
        Self {
            edges,
            options,
            fixed: Vec::new(),
            anchors: Vec::new(),
            live: Vec::new(),
            trail: Vec::new(),
            zone: Zone { marks: vec![0; n], id: 0, bounds: [i32::MAX, i32::MAX, i32::MIN, i32::MIN], peak: 0.0 },
        }
    }

    fn threshold(&self) -> f32 {
        self.options.contrast / 100.0
    }

    fn node(&self, x: f32, y: f32) -> Node {
        let c = |v: f32, n: i32| if v.is_finite() { v.round().clamp(0.0, n as f32 - 1.0) as i32 } else { 0 };
        (c(x, self.edges.w), c(y, self.edges.h))
    }

    /// The strongest edge near a position. An edge that is far from the position must be
    /// stronger. Without an edge in the width, the result is the position.
    pub fn snap(&self, x: f32, y: f32) -> (i32, i32) {
        let (cx, cy) = self.node(x, y);
        let r = self.options.width.ceil() as i32;
        let mut best = (0.0f32, (cx, cy));
        for ny in (cy - r).max(0)..=(cy + r).min(self.edges.h - 1) {
            for nx in (cx - r).max(0)..=(cx + r).min(self.edges.w - 1) {
                let d2 = ((nx - cx).pow(2) + (ny - cy).pow(2)) as f32 / (self.options.width * self.options.width);
                if d2 > 1.0 {
                    continue;
                }
                let s = self.edges.strength(nx, ny);
                if s >= self.threshold() && s * (1.0 - 0.6 * d2) > best.0 {
                    best = (s * (1.0 - 0.6 * d2), (nx, ny));
                }
            }
        }
        best.1
    }

    /// Starts a new line at the edge near the position.
    pub fn start(&mut self, x: f32, y: f32) {
        let first = self.snap(x, y);
        self.fixed = vec![first];
        self.anchors = vec![(0, true)];
        self.live = vec![first];
        self.reset_zone(vec![(first.0 as f32, first.1 as f32)]);
    }

    pub fn is_active(&self) -> bool {
        !self.fixed.is_empty()
    }

    /// Moves the end of the line to the edge near the position. The function sets an
    /// automatic anchor when the free part of the line is long.
    pub fn move_to(&mut self, x: f32, y: f32) {
        if !self.is_active() {
            return self.start(x, y);
        }
        let Some(&last) = self.trail.last() else { return };
        let (x, y) = (x.clamp(0.0, self.edges.w as f32 - 1.0), y.clamp(0.0, self.edges.h as f32 - 1.0));
        if !(x.is_finite() && y.is_finite()) {
            return;
        }
        // A long move gets the same anchors as many short moves.
        let step = self.options.spacing();
        let n = ((x - last.0).hypot(y - last.1) / step).ceil().clamp(1.0, 4096.0) as i32;
        for i in 1..=n {
            let t = i as f32 / n as f32;
            self.extend((last.0 + (x - last.0) * t, last.1 + (y - last.1) * t));
        }
    }

    fn extend(&mut self, to: (f32, f32)) {
        self.mark(to);
        self.trail.push(to);
        let target = self.snap(to.0, to.1);
        self.live = self.search(target);
        let spacing = self.options.spacing();
        while length(&self.live) > 2.0 * spacing {
            // The part of the line that is far from the pointer does not change any more.
            let mut walked = 0.0;
            let at = (1..self.live.len())
                .find(|&i| {
                    walked += dist(self.live[i - 1], self.live[i]);
                    walked >= spacing
                })
                .unwrap_or(self.live.len() - 1);
            self.set_anchor(at, false);
        }
    }

    /// Sets an anchor exactly at the position. Use it where the line does not follow the edge.
    pub fn click(&mut self, x: f32, y: f32) {
        if !self.is_active() {
            return self.start(x, y);
        }
        self.move_to(x, y);
        let target = self.node(x, y);
        self.live = self.search(target);
        self.set_anchor(self.live.len() - 1, true);
    }

    /// Removes the last anchor. The free part of the line then starts at the anchor before it.
    /// The result is false if only the start is left.
    pub fn delete_anchor(&mut self) -> bool {
        if self.anchors.len() < 2 {
            return false;
        }
        self.anchors.pop();
        let (at, _) = self.anchors[self.anchors.len() - 1];
        let removed = self.fixed.split_off(at + 1);
        let end = self.live.last().or(removed.last()).copied().unwrap_or(self.fixed[at]);
        let first = self.fixed[at];
        // The removed line is the best guess for the path of the pointer.
        let mut trail = vec![(first.0 as f32, first.1 as f32)];
        trail.extend(removed.iter().step_by(4).map(|p| (p.0 as f32, p.1 as f32)));
        trail.push((end.0 as f32, end.1 as f32));
        self.reset_zone(trail);
        self.live = self.search(end);
        true
    }

    /// Makes the corner `at` of the free line the next anchor.
    fn set_anchor(&mut self, at: usize, manual: bool) {
        let rest = self.live.split_off(at.min(self.live.len() - 1));
        self.fixed.extend_from_slice(self.live.get(1..).unwrap_or(&[]));
        let anchor = rest[0];
        if self.fixed.last() != Some(&anchor) {
            self.fixed.push(anchor);
        }
        self.anchors.push((self.fixed.len() - 1, manual));
        self.live = rest;
        // Keep the part of the trail after the point that is nearest to the anchor.
        let d = |p: &(f32, f32)| (p.0 - anchor.0 as f32).hypot(p.1 - anchor.1 as f32);
        let from = (0..self.trail.len()).min_by(|&a, &b| d(&self.trail[a]).total_cmp(&d(&self.trail[b]))).unwrap_or(0);
        let mut trail = vec![(anchor.0 as f32, anchor.1 as f32)];
        if !manual {
            trail.extend_from_slice(&self.trail[from..]);
        }
        self.reset_zone(trail);
    }

    fn reset_zone(&mut self, trail: Vec<(f32, f32)>) {
        self.zone.id += 1;
        if self.zone.id > 255 {
            self.zone.marks.fill(0);
            self.zone.id = 1;
        }
        self.zone.bounds = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
        self.zone.peak = 0.0;
        self.trail.clear();
        for p in trail {
            self.mark(p);
            self.trail.push(p);
        }
    }

    /// Adds the corners near the line from the last trail position to `to`.
    fn mark(&mut self, to: (f32, f32)) {
        let from = self.trail.last().copied().unwrap_or(to);
        let r = self.options.width + 1.0;
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let len2 = dx * dx + dy * dy;
        let lo = |a: f32, b: f32| ((a.min(b) - r).floor() as i32).max(0);
        let hi = |a: f32, b: f32, n: i32| ((a.max(b) + r).ceil() as i32).min(n - 1);
        let (x0, x1) = (lo(from.0, to.0), hi(from.0, to.0, self.edges.w));
        let (y0, y1) = (lo(from.1, to.1), hi(from.1, to.1, self.edges.h));
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (ex, ey) = (x as f32 - from.0, y as f32 - from.1);
                let t = if len2 > 0.0 { ((ex * dx + ey * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let d = (ex - t * dx).hypot(ey - t * dy);
                if d > r {
                    continue;
                }
                let mark = self.zone.id << 8 | ((1.0 - d / r) * 255.0) as u16;
                let m = &mut self.zone.marks[(y * self.edges.w + x) as usize];
                // A mark of an earlier zone has a different number. The larger value is nearer.
                if *m >> 8 != self.zone.id || *m < mark {
                    *m = mark;
                }
                self.zone.peak = self.zone.peak.max(self.edges.strength(x, y));
            }
        }
        let b = &mut self.zone.bounds;
        *b = [b[0].min(x0), b[1].min(y0), b[2].max(x1), b[3].max(y1)];
    }

    /// The path with the lowest cost from the last anchor to `target` inside of the zone.
    fn search(&self, target: Node) -> Vec<Node> {
        let from = self.fixed.last().copied().unwrap_or(target);
        let [x0, y0, x1, y1] = self.zone.bounds;
        // A manual anchor can be outside of the zone, for example after a jump.
        let inside = |p: Node| p.0 >= x0 && p.1 >= y0 && p.0 <= x1 && p.1 <= y1;
        if from == target || !inside(from) || !inside(target) {
            return straight(from, target);
        }
        let (w, h) = ((x1 - x0 + 1) as usize, (y1 - y0 + 1) as usize);
        let index = |p: Node| (p.1 - y0) as usize * w + (p.0 - x0) as usize;
        let threshold = self.threshold();
        let scale = 1.0 / self.zone.peak.max(threshold);
        // The cost of a corner, from 1 to 64. 0 is outside of the zone.
        let cost = |x: i32, y: i32| -> u32 {
            let m = self.zone.marks[(y * self.edges.w + x) as usize];
            if m >> 8 != self.zone.id {
                return 0;
            }
            let away = 1.0 - (m & 255) as f32 / 255.0;
            let mut c = 0.85 + 0.15 * away * away;
            let g = self.edges.strength(x, y);
            if g >= threshold {
                let d = self.edges.at(x, y);
                let s = (g * scale).min(1.0);
                // On the ridge of an edge, the gradient is smaller on both sides.
                let (nx, ny) = (d[0] / g, d[1] / g);
                let (px, py) = (x as f32, y as f32);
                let ridge = g >= self.edges.strength_at(px - nx, py - ny) && g >= self.edges.strength_at(px + nx, py + ny);
                c -= s * if ridge { 0.8 } else { 0.4 };
            }
            (c * 64.0).clamp(1.0, 64.0) as u32
        };
        // The algorithm of Dijkstra with one list for each distance. The largest step costs
        // 64 x 14, so 1024 lists are enough.
        const LISTS: usize = 1024;
        let mut dist = vec![u32::MAX; w * h];
        let mut parent = vec![u8::MAX; w * h];
        let mut costs = vec![u32::MAX; w * h];
        let mut lists: Vec<Vec<u32>> = vec![Vec::new(); LISTS];
        dist[index(from)] = 0;
        lists[0].push(index(from) as u32);
        let (mut now, mut open) = (0u32, 1usize);
        let goal = index(target);
        while open > 0 {
            let Some(i) = lists[now as usize % LISTS].pop() else {
                now += 1;
                continue;
            };
            open -= 1;
            let i = i as usize;
            if dist[i] != now {
                continue;
            }
            if i == goal {
                break;
            }
            let (x, y) = (x0 + (i % w) as i32, y0 + (i / w) as i32);
            for (k, &(dx, dy)) in NEIGHBOURS.iter().enumerate() {
                let (nx, ny) = (x + dx, y + dy);
                if !inside((nx, ny)) {
                    continue;
                }
                let n = index((nx, ny));
                if costs[n] == u32::MAX {
                    costs[n] = cost(nx, ny);
                }
                if costs[n] == 0 {
                    continue;
                }
                let next = now + costs[n] * if dx != 0 && dy != 0 { 14 } else { 10 };
                if next < dist[n] {
                    dist[n] = next;
                    parent[n] = k as u8;
                    lists[next as usize % LISTS].push(n as u32);
                    open += 1;
                }
            }
        }
        if dist[goal] == u32::MAX {
            return straight(from, target);
        }
        let mut path = vec![target];
        let mut p = target;
        while p != from {
            let Some(&(dx, dy)) = NEIGHBOURS.get(parent[index(p)] as usize) else { break };
            p = (p.0 - dx, p.1 - dy);
            path.push(p);
        }
        path.reverse();
        path
    }

    /// The complete line up to the pointer, for the display.
    pub fn path(&self) -> Vec<(f32, f32)> {
        let nodes: Vec<Node> = self.fixed.iter().chain(self.live.iter().skip(1)).copied().collect();
        self.refined(&nodes)
    }

    /// The positions of the anchors, for the display. The flag is true for a manual anchor.
    pub fn anchors(&self) -> Vec<(f32, f32, bool)> {
        self.anchors.iter().map(|&(i, manual)| (self.fixed[i].0 as f32, self.fixed[i].1 as f32, manual)).collect()
    }

    /// Connects the end with the start along the edges and returns the closed line.
    pub fn close(&mut self) -> Vec<(f32, f32)> {
        if !self.is_active() {
            return Vec::new();
        }
        self.set_anchor(self.live.len() - 1, true);
        let first = self.fixed[0];
        self.mark((first.0 as f32, first.1 as f32));
        let mut nodes = self.fixed.clone();
        nodes.extend(self.search(first).into_iter().skip(1));
        if nodes.len() > 1 && nodes.last() == nodes.first() {
            nodes.pop();
        }
        let line = self.refined(&nodes);
        self.fixed.clear();
        self.anchors.clear();
        self.live.clear();
        self.trail.clear();
        simplify(line, 0.2)
    }

    fn refined(&self, nodes: &[Node]) -> Vec<(f32, f32)> {
        nodes.iter().map(|&(x, y)| self.edges.refine(x, y, self.threshold())).collect()
    }
}

const NEIGHBOURS: [(i32, i32); 8] = [(1, 0), (0, 1), (-1, 0), (0, -1), (1, 1), (-1, 1), (-1, -1), (1, -1)];

fn dist(a: Node, b: Node) -> f32 {
    ((a.0 - b.0) as f32).hypot((a.1 - b.1) as f32)
}

fn length(path: &[Node]) -> f32 {
    path.windows(2).map(|p| dist(p[0], p[1])).sum()
}

fn straight(a: Node, b: Node) -> Vec<Node> {
    let n = (b.0 - a.0).abs().max((b.1 - a.1).abs()).max(1);
    let mut out: Vec<Node> = (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            (a.0 + ((b.0 - a.0) as f32 * t).round() as i32, a.1 + ((b.1 - a.1) as f32 * t).round() as i32)
        })
        .collect();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::raster::Mask8;
    use crate::studio5::outline::{FillRule, fill_polygons};
    use crate::studio5::select::distance::test_noise;
    use crate::studio5::select::shapes::{Frame, ellipse, rectangle};

    /// Two colors with noise. The mask gives the part of the first color.
    fn image(m: &Mask8, a: [f32; 3], b: [f32; 3], noise: f32) -> Surface {
        let mut s = Surface::blank(m.w, m.h);
        let n = test_noise(m.data.len() * 3, 7);
        for (i, &v) in m.data.iter().enumerate() {
            let t = v as f32 / 255.0;
            let c: [u8; 3] = std::array::from_fn(|k| {
                let r = (n[i * 3 + k] % 1000) as f32 / 500.0 - 1.0;
                (a[k] * t + b[k] * (1.0 - t) + r * noise).clamp(0.0, 255.0) as u8
            });
            s.set_pixel(i as u32 % m.w, i as u32 / m.w, Rgba8::new(c[0], c[1], c[2], 255));
        }
        s
    }

    fn trace(img: &Surface, points: &[(f32, f32)], o: Options) -> Vec<(f32, f32)> {
        let mut wire = LiveWire::new(Arc::new(EdgeMap::new(img)), o);
        wire.start(points[0].0, points[0].1);
        for p in &points[1..] {
            wire.move_to(p.0, p.1);
        }
        wire.close()
    }

    #[test]
    fn the_wire_follows_a_circle_from_rough_points() {
        let m = ellipse(240, 240, Frame { x0: 40.0, y0: 40.0, x1: 200.0, y1: 200.0 });
        for noise in [0.0f32, 12.0] {
            let img = image(&m, [190.0, 120.0, 60.0], [60.0, 90.0, 140.0], noise);
            // 24 pointer positions that are up to 6 pixels from the circle.
            let points: Vec<(f32, f32)> = (0..24)
                .map(|i| {
                    let a = i as f32 * std::f32::consts::TAU / 24.0;
                    let r = 80.0 + 6.0 * (i as f32 * 2.4).sin();
                    (120.0 + r * a.cos(), 120.0 + r * a.sin())
                })
                .collect();
            let line = trace(&img, &points, Options::default());
            let errors: Vec<f32> = line.iter().map(|p| ((p.0 - 120.0).hypot(p.1 - 120.0) - 80.0).abs()).collect();
            let mean = errors.iter().sum::<f32>() / errors.len() as f32;
            let worst = errors.iter().copied().fold(0.0, f32::max);
            println!("noise {noise}: {} points, mean error {mean}, largest error {worst}", line.len());
            assert!(mean < 0.25 && worst < 1.3, "noise {noise}: mean {mean}, largest {worst}");
            let got = fill_polygons(&[line], 240, 240, FillRule::NonZero);
            let diff: f64 = got.data.iter().zip(&m.data).map(|(a, b)| a.abs_diff(*b) as f64 / 255.0).sum();
            assert!(diff < 150.0, "different area: {diff} pixels of 20106");
        }
    }

    #[test]
    fn a_hard_rectangle_is_exact() {
        let m = rectangle(100, 80, Frame { x0: 20.0, y0: 15.0, x1: 70.0, y1: 60.0 });
        let img = image(&m, [255.0; 3], [0.0; 3], 0.0);
        let mut wire = LiveWire::new(Arc::new(EdgeMap::new(&img)), Options { width: 5.0, ..Options::default() });
        wire.start(21.0, 14.0);
        for p in [(70.0, 15.0), (70.0, 60.0), (20.0, 60.0)] {
            wire.click(p.0, p.1);
        }
        let line = wire.close();
        assert!(!wire.is_active());
        let got = fill_polygons(&[line], 100, 80, FillRule::NonZero);
        let wrong = got.data.iter().zip(&m.data).filter(|(a, b)| a.abs_diff(**b) > 40).count();
        assert!(wrong <= 8, "{wrong} pixels differ, at the four corners");
    }

    #[test]
    fn the_contrast_removes_weak_edges() {
        // A weak edge at x = 40 and a strong edge at x = 50.
        let mut s = Surface::blank(100, 60);
        for y in 0..60 {
            for x in 0..100 {
                let v = if x < 40 {
                    100
                } else if x < 50 {
                    130
                } else {
                    255
                };
                s.set_pixel(x, y, Rgba8::new(v, v, v, 255));
            }
        }
        let edges = Arc::new(EdgeMap::new(&s));
        let wire = |contrast: f32, width: f32| LiveWire::new(edges.clone(), Options { width, contrast, frequency: 50.0 });
        assert_eq!(wire(5.0, 4.0).snap(38.0, 30.0).0, 40);
        assert_eq!(wire(30.0, 4.0).snap(38.0, 30.0).0, 38, "no edge is strong enough");
        assert_eq!(wire(30.0, 20.0).snap(38.0, 30.0).0, 50);
        assert!((edges.strength(50, 30) - 125.0 / 255.0).abs() < 0.01, "{}", edges.strength(50, 30));
    }

    #[test]
    fn the_line_grows_point_by_point_and_anchors_can_be_removed() {
        let m = rectangle(300, 60, Frame { x0: 0.0, y0: 30.0, x1: 300.0, y1: 60.0 });
        let img = image(&m, [200.0; 3], [40.0; 3], 0.0);
        let mut wire = LiveWire::new(Arc::new(EdgeMap::new(&img)), Options { width: 8.0, contrast: 10.0, frequency: 80.0 });
        wire.start(10.0, 27.0);
        let mut last = 0;
        for x in (15..290).step_by(5) {
            wire.move_to(x as f32, 30.0 + ((x / 5) % 9) as f32 - 4.0);
            let path = wire.path();
            assert!(path.len() >= last, "the line gets longer");
            last = path.len();
            assert!(path.iter().all(|p| (p.1 - 30.0).abs() < 0.1), "the line stays on the edge");
        }
        let anchors = wire.anchors();
        assert!(anchors.len() > 5, "{} automatic anchors", anchors.len());
        assert!(anchors[1..].iter().all(|a| !a.2));
        let end = wire.path().last().copied();
        assert!(wire.delete_anchor());
        assert_eq!(wire.anchors().len(), anchors.len() - 1);
        assert_eq!(wire.path().last().copied(), end, "the free part still ends at the pointer");
        while wire.delete_anchor() {}
        assert_eq!(wire.anchors().len(), 1);
        // A manual anchor is exactly at the position.
        wire.click(100.0, 50.0);
        assert_eq!(wire.anchors().last().copied(), Some((100.0, 50.0, true)));
    }

    #[test]
    fn small_images_and_strange_positions_are_safe() {
        let mut wire = LiveWire::new(Arc::new(EdgeMap::new(&Surface::blank(1, 1))), Options { width: 1e9, contrast: -4.0, frequency: 900.0 });
        assert!(wire.close().is_empty());
        assert!(!wire.delete_anchor());
        for p in [(0.0, 0.0), (f32::NAN, 1.0), (-1e9, 1e9), (0.4, 0.6), (f32::INFINITY, 0.0)] {
            wire.move_to(p.0, p.1);
            wire.click(p.0, p.1);
        }
        assert!(wire.path().iter().all(|p| p.0.is_finite() && p.1.is_finite()));
        let _ = wire.close();
        // More than 255 anchors use the zone numbers again.
        let mut wire = LiveWire::new(Arc::new(EdgeMap::new(&Surface::blank(600, 20))), Options { frequency: 100.0, ..Options::default() });
        for i in 0..600 {
            wire.click((i % 600) as f32, (i % 7) as f32 + 5.0);
        }
        assert_eq!(wire.anchors().len(), 600);
    }
}
