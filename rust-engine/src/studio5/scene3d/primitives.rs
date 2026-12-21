//! Basic shapes, surfaces of revolution, and meshes from a depth map.
//!
//! Shapes stand around the origin. The front of a shape looks along +Z, and the texture seam of
//! a round shape is at the back.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::rt_core::raster::Surface;

use super::math::{Vec2, Vec3, mix, vec2, vec3};
use super::mesh::{Mesh, Slot};

pub const SHAPES: &[&str] = &["plane", "box", "sphere", "cylinder", "cone", "torus", "capsule", "bottle", "can", "vase", "bowl", "goblet"];

/// Sizes of a basic shape. Each shape uses the fields that it needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeSize {
    pub width: f32,
    pub height: f32,
    pub depth: f32,
    /// Radius of the tube of a torus, and of the rounded edges of a box or a cylinder.
    pub edge: f32,
    pub segments: u32,
}

impl Default for ShapeSize {
    fn default() -> Self {
        ShapeSize { width: 2.0, height: 2.0, depth: 2.0, edge: 0.0, segments: 64 }
    }
}

pub fn shape(kind: &str, s: &ShapeSize) -> Result<Mesh, String> {
    let ok = |v: f32| v.is_finite() && (1e-6..=1e6).contains(&v);
    if !ok(s.width) || !ok(s.height) || !ok(s.depth) || !(0.0..=1e6).contains(&s.edge) {
        return Err("The size of a shape must be between 0.000001 and 1000000".into());
    }
    let seg = s.segments.clamp(3, 512);
    let r = s.width * 0.5;
    Ok(match kind {
        "plane" => plane(s.width, s.depth, 1),
        "box" => rounded_box(vec3(s.width, s.height, s.depth), s.edge, (seg / 8).clamp(1, 32)),
        "sphere" => sphere(vec3(r, s.height * 0.5, s.depth * 0.5), seg),
        "cylinder" => cylinder(r, r, s.height, s.edge, seg),
        "cone" => cylinder(r, 0.0, s.height, 0.0, seg),
        "torus" => {
            let tube = if s.edge > 0.0 { s.edge } else { r * 0.3 };
            if tube >= r {
                return Err("The tube of a torus must be thinner than half of its width".into());
            }
            torus(r - tube, tube, seg)
        }
        "capsule" => capsule(r, s.height, seg),
        "bottle" => bottle(s.height, seg),
        "can" => can(s.height, seg),
        "vase" => solid_of(&VASE, "Vase", s.height, 0.05, seg),
        "bowl" => solid_of(&BOWL, "Bowl", s.height, 0.06, seg),
        "goblet" => goblet(s.height, seg),
        other => return Err(format!("Unknown shape `{other}`. The shapes are: {}", SHAPES.join(", "))),
    })
}

/// A horizontal plane that faces up.
pub fn plane(w: f32, d: f32, cells: u32) -> Mesh {
    let mut m = Mesh::new("Plane");
    let n = cells.clamp(1, 1000);
    for j in 0..=n {
        for i in 0..=n {
            let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
            m.positions.push(vec3((u - 0.5) * w, 0.0, (v - 0.5) * d));
            m.normals.push(Vec3::Y);
            m.uvs.push(vec2(u, v));
        }
    }
    grid_triangles(&mut m.triangles, 0, n, n);
    m.slots = vec![Slot { name: "Plane".into(), start: 0, count: m.triangles.len() as u32 }];
    m
}

/// Triangles for a grid whose rows go down and whose columns go to the right, seen from the front.
fn grid_triangles(out: &mut Vec<[u32; 3]>, first: u32, cols: u32, rows: u32) {
    for j in 0..rows {
        for i in 0..cols {
            let a = first + j * (cols + 1) + i;
            let c = a + cols + 1;
            out.extend([[a, c, c + 1], [a, c + 1, a + 1]]);
        }
    }
}

/// A box with one slot for each side. Each side shows the complete texture.
pub fn rounded_box(size: Vec3, edge: f32, steps: u32) -> Mesh {
    let mut m = Mesh::new("Box");
    let h = size * 0.5;
    let r = edge.min(h.min_component());
    let inner = h - Vec3::splat(r);
    // Name, right, up and front direction of each side.
    let sides = [
        ("Front", Vec3::X, Vec3::Y, Vec3::Z),
        ("Right", -Vec3::Z, Vec3::Y, Vec3::X),
        ("Back", -Vec3::X, Vec3::Y, -Vec3::Z),
        ("Left", Vec3::Z, Vec3::Y, -Vec3::X),
        ("Top", Vec3::X, -Vec3::Z, Vec3::Y),
        ("Bottom", Vec3::X, Vec3::Z, -Vec3::Y),
    ];
    // Coordinates along one side. The rounded part covers 45 degrees at each end, and the
    // points have equal angles.
    let line = |half: f32| -> Vec<f32> {
        if r <= 0.0 {
            return vec![-half, half];
        }
        let arc = |k: u32| (k as f32 / steps as f32 * PI / 4.0).tan() * r;
        let mut v: Vec<f32> = (0..=steps).rev().map(|k| -(half - r) - arc(k)).collect();
        v.extend((0..=steps).map(|k| half - r + arc(k)));
        v
    };
    for (name, right, up, front) in sides {
        let extent = |d: Vec3| (d * h).x.abs() + (d * h).y.abs() + (d * h).z.abs();
        let (xs, ys) = (line(extent(right)), line(extent(up)));
        let first = m.positions.len() as u32;
        let start = m.triangles.len() as u32;
        for y in ys.iter().rev() {
            for x in &xs {
                let p = right * *x + up * *y + front * extent(front);
                let core = p.max(-inner).min(inner);
                let n = if r > 0.0 { (p - core).normalized_or(front) } else { front };
                let q = if r > 0.0 { core + n * r } else { p };
                m.positions.push(q);
                m.normals.push(n);
                m.uvs.push(vec2(0.5 + q.dot(right) / (2.0 * extent(right)), 0.5 - q.dot(up) / (2.0 * extent(up))));
            }
        }
        grid_triangles(&mut m.triangles, first, xs.len() as u32 - 1, ys.len() as u32 - 1);
        m.slots.push(Slot { name: name.into(), start, count: m.triangles.len() as u32 - start });
    }
    // With a rounding of half the size, the flat part has no area.
    drop_flat_triangles(&mut m);
    m
}

/// Removes triangles without area and corrects the slots.
fn drop_flat_triangles(m: &mut Mesh) {
    let p = &m.positions;
    let flat = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| p[i as usize]);
        a == b || b == c || a == c
    };
    let mut kept = Vec::with_capacity(m.triangles.len());
    for s in &mut m.slots {
        let start = kept.len() as u32;
        kept.extend(m.triangles[s.start as usize..(s.start + s.count) as usize].iter().filter(|t| !flat(t)).copied());
        *s = Slot { name: std::mem::take(&mut s.name), start, count: kept.len() as u32 - start };
    }
    m.triangles = kept;
    m.slots.retain(|s| s.count > 0);
}

/// How a strip of a surface of revolution uses the texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StripUv {
    /// Around the axis. The first point has `v0` and the last point has `v1`.
    Wrap { v0: f32, v1: f32 },
    /// A flat image from above or from below, for caps.
    Disc { radius: f32 },
}

/// A smooth part of a profile. `x` is the distance from the axis and `y` is the height. The
/// outside is on the right of the direction of the points.
#[derive(Clone, Debug, PartialEq)]
pub struct Strip {
    pub points: Vec<Vec2>,
    /// Normals in the plane of the profile. An empty list means: from the points.
    pub normals: Vec<Vec2>,
    pub slot: String,
    pub uv: StripUv,
}

impl Strip {
    fn wrap(points: Vec<Vec2>, slot: &str) -> Strip {
        Strip { points, normals: Vec::new(), slot: slot.into(), uv: StripUv::Wrap { v0: 1.0, v1: 0.0 } }
    }

    fn cap(from: Vec2, to: Vec2, slot: &str) -> Strip {
        Strip { points: vec![from, to], normals: Vec::new(), slot: slot.into(), uv: StripUv::Disc { radius: from.x.max(to.x) } }
    }
}

/// Turns a profile around the Y axis. `sweep` is the angle in radians, with the center at the front.
pub fn lathe(name: &str, strips: &[Strip], segments: u32, sweep: f32) -> Mesh {
    let mut m = Mesh::new(name);
    let seg = segments.clamp(3, 2048);
    for s in strips {
        let pts = &s.points;
        if pts.len() < 2 {
            continue;
        }
        let first = m.positions.len() as u32;
        let start = m.triangles.len() as u32;
        let mut along = vec![0.0f32];
        for w in pts.windows(2) {
            along.push(along[along.len() - 1] + (w[1] - w[0]).length());
        }
        let total = along[along.len() - 1].max(1e-20);
        let side = |i: usize| {
            let d = pts[i + 1] - pts[i];
            vec2(d.y, -d.x).normalized()
        };
        for (i, p) in pts.iter().enumerate() {
            let n = match s.normals.get(i) {
                Some(n) => *n,
                None if i == 0 => side(0),
                None if i == pts.len() - 1 => side(i - 1),
                None => (side(i - 1) + side(i)).normalized(),
            };
            for j in 0..=seg {
                // A vertex on the axis belongs to one triangle and lies at the middle of its edge.
                let k = if p.x == 0.0 { (j as f32 + 0.5).min(seg as f32) } else { j as f32 };
                let u = k / seg as f32;
                // The first and the last column get the same position, so that the seam is closed.
                let a = if j == seg && p.x != 0.0 && sweep >= TAU { -0.5 * sweep } else { (u - 0.5) * sweep };
                let (sin, cos) = a.sin_cos();
                let q = vec3(p.x * sin, p.y, p.x * cos);
                m.positions.push(q);
                m.normals.push(vec3(n.x * sin, n.y, n.x * cos).normalized_or(Vec3::Y));
                m.uvs.push(match s.uv {
                    StripUv::Wrap { v0, v1 } => vec2(u, mix(v0, v1, along[i] / total)),
                    StripUv::Disc { radius } => vec2(0.5 + 0.5 * q.x / radius, 0.5 + 0.5 * q.z / radius * if n.y >= 0.0 { 1.0 } else { -1.0 }),
                });
            }
        }
        for i in 0..pts.len() as u32 - 1 {
            let (low, high) = (pts[i as usize].x == 0.0, pts[i as usize + 1].x == 0.0);
            for j in 0..seg {
                let a = first + i * (seg + 1) + j;
                let d = a + seg + 1;
                if !low {
                    m.triangles.push([a, a + 1, if high { d } else { d + 1 }]);
                }
                if !high {
                    m.triangles.push([a, d + 1, d]);
                }
            }
        }
        let count = m.triangles.len() as u32 - start;
        match m.slots.last_mut() {
            Some(l) if l.name == s.slot => l.count += count,
            _ => m.slots.push(Slot { name: s.slot.clone(), start, count }),
        }
    }
    drop_flat_triangles(&mut m);
    m
}

fn arc(center: Vec2, r: f32, from: f32, to: f32, steps: u32, points: &mut Vec<Vec2>, normals: &mut Vec<Vec2>) {
    for k in 0..=steps {
        let (s, c) = mix(from, to, k as f32 / steps as f32).sin_cos();
        // Exact zeros at the poles keep the axis free of thin triangles.
        let c = if c.abs() < 1e-6 { 0.0 } else { c };
        points.push(center + vec2(c, s) * r);
        normals.push(vec2(c, s));
    }
}

pub fn sphere(radii: Vec3, segments: u32) -> Mesh {
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    arc(Vec2::ZERO, 1.0, -FRAC_PI_2, FRAC_PI_2, (segments / 2).max(2), &mut points, &mut normals);
    let mut strip = Strip::wrap(points, "Sphere");
    strip.normals = normals;
    let n = strip.points.len();
    strip.points[0].x = 0.0;
    strip.points[n - 1].x = 0.0;
    let mut m = lathe("Sphere", &[strip], segments, TAU);
    for (p, n) in m.positions.iter_mut().zip(&mut m.normals) {
        *p = *p * radii;
        *n = vec3(n.x / radii.x, n.y / radii.y, n.z / radii.z).normalized_or(Vec3::Y);
    }
    m
}

/// A cylinder, or a cone if one radius is 0. `edge` rounds the edges at the caps.
pub fn cylinder(bottom: f32, top: f32, height: f32, edge: f32, segments: u32) -> Mesh {
    let h = height * 0.5;
    let e = if bottom == top { edge.min(bottom).min(h) } else { 0.0 };
    let mut strips = Vec::new();
    if bottom - e > 0.0 {
        strips.push(Strip::cap(vec2(0.0, -h), vec2(bottom - e, -h), "Bottom"));
    }
    let mut side = Strip::wrap(vec![vec2(bottom, -h), vec2(top, h)], "Side");
    if e > 0.0 {
        let steps = (segments / 8).clamp(2, 24);
        side.points.clear();
        arc(vec2(bottom - e, -h + e), e, -FRAC_PI_2, 0.0, steps, &mut side.points, &mut side.normals);
        arc(vec2(top - e, h - e), e, 0.0, FRAC_PI_2, steps, &mut side.points, &mut side.normals);
    }
    strips.push(side);
    if top - e > 0.0 {
        strips.push(Strip::cap(vec2(top - e, h), vec2(0.0, h), "Top"));
    }
    lathe(if top == 0.0 { "Cone" } else { "Cylinder" }, &strips, segments, TAU)
}

pub fn torus(ring: f32, tube: f32, segments: u32) -> Mesh {
    let mut strip = Strip::wrap(Vec::new(), "Torus");
    let steps = (segments / 2).max(6);
    for k in 0..=steps {
        let (s, c) = mix(-PI, PI, (k % steps) as f32 / steps as f32).sin_cos();
        strip.points.push(vec2(ring + tube * c, tube * s));
        strip.normals.push(vec2(c, s));
    }
    lathe("Torus", &[strip], segments, TAU)
}

/// A cylinder with half spheres at both ends. `height` is the complete height.
pub fn capsule(radius: f32, height: f32, segments: u32) -> Mesh {
    let h = (height * 0.5 - radius).max(0.0);
    let mut strip = Strip::wrap(Vec::new(), "Capsule");
    let steps = (segments / 4).max(2);
    arc(vec2(0.0, -h), radius, -FRAC_PI_2, 0.0, steps, &mut strip.points, &mut strip.normals);
    arc(vec2(0.0, h), radius, 0.0, FRAC_PI_2, steps, &mut strip.points, &mut strip.normals);
    lathe("Capsule", &[strip], segments, TAU)
}

/// A smooth curve through the points (centripetal Catmull-Rom).
pub fn smooth_curve(points: &[Vec2], steps: u32) -> Vec<Vec2> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let n = points.len();
    let mut out = vec![points[0]];
    for i in 0..n - 1 {
        let (p1, p2) = (points[i], points[i + 1]);
        let p0 = if i > 0 { points[i - 1] } else { p1 * 2.0 - p2 };
        let p3 = if i + 2 < n { points[i + 2] } else { p2 * 2.0 - p1 };
        let knot = |a: Vec2, b: Vec2| (b - a).length().sqrt().max(1e-6);
        let (d1, d2, d3) = (knot(p0, p1), knot(p1, p2), knot(p2, p3));
        // Tangents at p1 and p2 for a parameter from 0 to 1.
        let t1 = ((p1 - p0) / d1 - (p2 - p0) / (d1 + d2) + (p2 - p1) / d2) * d2;
        let t2 = ((p2 - p1) / d2 - (p3 - p1) / (d2 + d3) + (p3 - p2) / d3) * d2;
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            let (a, b) = (t * t * (3.0 - 2.0 * t), t * t * (t - 1.0));
            let c = t * (t - 1.0) * (t - 1.0);
            let q = p1 * (1.0 - a) + p2 * a + t1 * c + t2 * b;
            out.push(vec2(q.x.max(0.0), q.y));
        }
    }
    out
}

fn scaled(points: &[(f32, f32)], k: f32, center: f32) -> Vec<Vec2> {
    points.iter().map(|p| vec2(p.0 * k, (p.1 - center) * k)).collect()
}

/// A wine bottle in the proportions of a 300 mm bottle, with label, capsule and wine.
pub fn bottle(height: f32, segments: u32) -> Mesh {
    let k = height / 300.0;
    let c = 150.0;
    let steps = (segments / 10).clamp(2, 10);
    let body = [
        (37.5, 6.0),
        (37.5, 60.0),
        (37.5, 120.0),
        (37.5, 178.0),
        (36.2, 194.0),
        (30.0, 212.0),
        (21.0, 227.0),
        (15.6, 242.0),
        (14.2, 258.0),
        (14.0, 284.0),
    ];
    let curve = |p: &[(f32, f32)]| smooth_curve(&scaled(p, k, c), steps);
    let glass = "Glass";
    let mut strips = vec![
        // The foot with the hollow in its center.
        Strip::wrap(curve(&[(0.0, 24.0), (9.0, 22.0), (20.0, 10.0), (28.0, 1.5), (31.5, 0.0)]), glass),
        Strip::wrap(curve(&[(31.5, 0.0), (35.5, 1.6), (37.5, 6.0)]), glass),
        Strip::wrap(curve(&body), glass),
        Strip::wrap(curve(&[(14.0, 284.0), (15.4, 286.0), (15.4, 295.0), (14.0, 298.0)]), glass),
        Strip::wrap(curve(&[(14.0, 298.0), (12.0, 299.0), (9.8, 297.5)]), glass),
        // The inner wall, from the mouth to the bottom.
        Strip::wrap(
            curve(&[
                (9.8, 297.5),
                (9.6, 258.0),
                (11.6, 242.0),
                (17.6, 226.0),
                (27.0, 210.0),
                (33.4, 193.0),
                (34.6, 178.0),
                (34.6, 120.0),
                (34.6, 60.0),
                (34.6, 12.0),
            ]),
            glass,
        ),
        Strip::wrap(curve(&[(34.6, 12.0), (30.0, 7.0), (22.0, 14.0), (10.0, 26.0), (0.0, 28.0)]), glass),
    ];
    strips.iter_mut().for_each(|s| s.uv = StripUv::Wrap { v0: 1.0, v1: 0.0 });
    let mut m = lathe("Wine Bottle", &strips, segments, TAU);
    // The wine touches the inner wall with a small gap, so that the surfaces do not mix.
    let wine = [
        Strip::wrap(curve(&[(0.0, 28.3), (10.0, 26.3), (22.0, 14.3), (30.0, 7.4), (34.3, 12.2)]), "Wine"),
        Strip::wrap(
            curve(&[(34.3, 12.2), (34.3, 60.0), (34.3, 120.0), (34.3, 178.0), (33.1, 193.0), (26.7, 210.0), (17.3, 226.0), (11.4, 242.0)]),
            "Wine",
        ),
        Strip::cap(vec2(11.4 * k, (242.0 - c) * k), vec2(0.0, (242.0 - c) * k), "Wine"),
    ];
    append(&mut m, &lathe("Wine", &wine, segments, TAU));
    let capsule = [
        Strip::wrap(curve(&[(16.4, 240.0), (14.7, 252.0), (14.3, 262.0), (14.3, 283.5)]), "Capsule"),
        Strip::wrap(curve(&[(14.3, 283.5), (15.8, 285.5), (15.8, 295.5), (14.6, 299.0)]), "Capsule"),
        Strip::wrap(curve(&[(14.6, 299.0), (13.6, 299.8), (0.0, 299.8)]), "Capsule"),
    ];
    append(&mut m, &lathe("Capsule", &capsule, segments, TAU));
    let label = [Strip::wrap(vec![vec2(37.75 * k, (52.0 - c) * k), vec2(37.75 * k, (142.0 - c) * k)], "Label")];
    append(&mut m, &lathe("Label", &label, segments, 150.0f32.to_radians()));
    m
}

/// A beverage can in the proportions of a 0.33 l can.
pub fn can(height: f32, segments: u32) -> Mesh {
    let k = height / 115.0;
    let c = 57.5;
    let steps = (segments / 12).clamp(2, 8);
    let curve = |p: &[(f32, f32)]| smooth_curve(&scaled(p, k, c), steps);
    let strips = [
        Strip::wrap(curve(&[(0.0, 11.0), (12.0, 9.5), (20.0, 4.5), (23.5, 0.6)]), "Lid"),
        Strip::wrap(curve(&[(23.5, 0.6), (24.5, 0.0), (25.8, 0.8)]), "Lid"),
        Strip::wrap(curve(&[(25.8, 0.8), (28.5, 4.0), (32.0, 7.5), (33.0, 12.0)]), "Can"),
        Strip::wrap(curve(&[(33.0, 12.0), (33.0, 50.0), (33.0, 98.0)]), "Can"),
        Strip::wrap(curve(&[(33.0, 98.0), (32.2, 103.0), (28.5, 109.0), (27.0, 111.0)]), "Can"),
        Strip::wrap(curve(&[(27.0, 111.0), (28.4, 113.2), (27.6, 115.0), (26.4, 113.6)]), "Lid"),
        Strip::wrap(curve(&[(26.4, 113.6), (25.2, 108.8), (23.8, 107.6), (22.4, 109.0)]), "Lid"),
        Strip::wrap(curve(&[(22.4, 109.0), (21.6, 109.6), (10.0, 109.7), (0.0, 109.7)]), "Lid"),
    ];
    let mut m = lathe("Can", &strips, segments, TAU);
    // One continuous image around the body: V follows the height.
    let body: Vec<(u32, u32)> = m.slots.iter().filter(|s| s.name == "Can").map(|s| (s.start, s.count)).collect();
    for (start, count) in body {
        for t in &m.triangles[start as usize..(start + count) as usize] {
            for &i in t {
                let y = m.positions[i as usize].y / k + c;
                m.uvs[i as usize].y = 1.0 - (y - 0.8) / (111.0 - 0.8);
            }
        }
    }
    m
}

const VASE: [(f32, f32); 9] =
    [(16.0, 0.0), (22.0, 4.0), (32.0, 26.0), (34.0, 46.0), (27.0, 68.0), (15.0, 86.0), (13.5, 95.0), (17.0, 105.0), (22.0, 112.0)];
const BOWL: [(f32, f32); 7] = [(18.0, 0.0), (24.0, 2.0), (40.0, 9.0), (52.0, 20.0), (58.0, 33.0), (60.0, 44.0), (60.5, 50.0)];

/// A vessel with a wall. `wall` is a part of the height.
fn solid_of(profile: &[(f32, f32)], name: &str, height: f32, wall: f32, segments: u32) -> Mesh {
    let (Some(first), Some(last)) = (profile.first(), profile.last()) else { return Mesh::new(name) };
    let k = height / last.1;
    let c = last.1 * 0.5;
    let steps = (segments / 10).clamp(2, 10);
    let outer = smooth_curve(&scaled(profile, k, c), steps);
    let t = wall * height;
    // The inner wall is the outer wall moved along its normals, up to the floor.
    let floor = -c * k + t;
    let mut inner: Vec<Vec2> = Vec::new();
    for i in (0..outer.len()).rev() {
        let d = outer[(i + 1).min(outer.len() - 1)] - outer[i.saturating_sub(1)];
        let n = vec2(d.y, -d.x).normalized();
        let q = outer[i] - n * t;
        if q.y > floor && q.x > 0.0 && inner.last().is_none_or(|l| q.y < l.y) {
            inner.push(q);
        }
    }
    let top = outer[outer.len() - 1];
    if let Some(q) = inner.first_mut() {
        q.y = top.y;
    }
    let edge = inner.last().map_or(first.0 * k * 0.8, |p| p.x);
    inner.push(vec2(edge * 0.8, floor));
    inner.push(vec2(0.0, floor));
    let rim_in = inner[0];
    let mid = (top + rim_in) * 0.5 + vec2(0.0, (top - rim_in).length() * 0.5);
    let strips = [
        Strip::cap(vec2(0.0, -c * k), vec2(first.0 * k, -c * k), name),
        Strip::wrap(outer, name),
        Strip::wrap(smooth_curve(&[top, mid, rim_in], 4), name),
        Strip::wrap(inner, "Inside"),
    ];
    lathe(name, &strips, segments, TAU)
}

/// A wine glass with a thin wall.
pub fn goblet(height: f32, segments: u32) -> Mesh {
    let k = height / 200.0;
    let c = 100.0;
    let steps = (segments / 10).clamp(2, 10);
    let curve = |p: &[(f32, f32)]| smooth_curve(&scaled(p, k, c), steps);
    let strips = [
        Strip::cap(vec2(0.0, -c * k), vec2(36.0 * k, -c * k), "Glass"),
        Strip::wrap(curve(&[(36.0, 0.0), (37.0, 0.8), (36.0, 1.6)]), "Glass"),
        Strip::wrap(
            curve(&[
                (36.0, 1.6),
                (18.0, 4.0),
                (7.0, 9.0),
                (4.0, 20.0),
                (3.6, 50.0),
                (4.4, 82.0),
                (12.0, 92.0),
                (30.0, 108.0),
                (39.0, 132.0),
                (38.0, 160.0),
                (32.0, 199.4),
            ]),
            "Glass",
        ),
        Strip::wrap(curve(&[(32.0, 199.4), (31.5, 200.0), (31.0, 199.4)]), "Glass"),
        Strip::wrap(curve(&[(31.0, 199.4), (36.8, 160.0), (37.8, 132.0), (29.0, 109.6), (12.0, 96.0), (0.0, 92.5)]), "Glass"),
    ];
    lathe("Goblet", &strips, segments, TAU)
}

/// Adds the triangles of another mesh as new slots.
pub fn append(m: &mut Mesh, o: &Mesh) {
    let (base, start) = (m.positions.len() as u32, m.triangles.len() as u32);
    m.positions.extend(&o.positions);
    m.normals.extend(&o.normals);
    if m.uvs.len() == base as usize && o.uvs.len() == o.positions.len() {
        m.uvs.extend(&o.uvs);
    } else {
        m.uvs.resize(m.positions.len(), Vec2::ZERO);
    }
    m.triangles.extend(o.triangles.iter().map(|t| t.map(|i| i + base)));
    m.slots.extend(o.slots.iter().map(|s| Slot { name: s.name.clone(), start: s.start + start, count: s.count }));
}

/// A flat card with the image on the front. `thickness` can be 0.
pub fn card(w: f32, h: f32, thickness: f32) -> Mesh {
    if thickness > 0.0 {
        let mut m = rounded_box(vec3(w, h, thickness), 0.0, 1);
        m.name = "Card".into();
        // Front and back show an image. The four edges share one slot.
        let order = [0usize, 2, 1, 3, 4, 5];
        let old = std::mem::take(&mut m.slots);
        let tris = std::mem::take(&mut m.triangles);
        for (n, &i) in order.iter().enumerate() {
            let s = &old[i];
            let start = m.triangles.len() as u32;
            m.triangles.extend(&tris[s.start as usize..(s.start + s.count) as usize]);
            if n < 3 {
                m.slots.push(Slot { name: ["Front", "Back", "Edge"][n].into(), start, count: s.count });
            } else if let Some(l) = m.slots.last_mut() {
                l.count += s.count;
            }
        }
        return m;
    }
    let mut m = Mesh::new("Card");
    for (front, name) in [(1.0f32, "Front"), (-1.0, "Back")] {
        let first = m.positions.len() as u32;
        let start = m.triangles.len() as u32;
        for v in [0.0, 1.0] {
            for u in [0.0, 1.0] {
                m.positions.push(vec3((u - 0.5) * w * front, (0.5 - v) * h, 0.0));
                m.normals.push(Vec3::Z * front);
                m.uvs.push(vec2(u, v));
            }
        }
        grid_triangles(&mut m.triangles, first, 1, 1);
        m.slots.push(Slot { name: name.into(), start, count: 2 });
    }
    m
}

pub const DEPTH_SHAPES: &[&str] = &["plane", "twoSided", "solid", "cylinder", "sphere"];

/// A mesh from an image: light pixels are high. Transparent pixels leave holes in a plane.
///
/// `resolution` is the number of cells along the longer side, and `depth` is the height of white.
pub fn from_depth_map(image: &Surface, shape: &str, width: f32, depth: f32, resolution: u32, invert: bool) -> Result<Mesh, String> {
    let (iw, ih) = (image.w.max(1), image.h.max(1));
    let res = resolution.clamp(2, 1024) as f32;
    let long = iw.max(ih) as f32;
    let cols = ((iw as f32 / long * res).round() as u32).max(1);
    let rows = ((ih as f32 / long * res).round() as u32).max(1);
    let wraps = matches!(shape, "cylinder" | "sphere");
    if !DEPTH_SHAPES.contains(&shape) {
        return Err(format!("Unknown shape `{shape}`. The shapes are: {}", DEPTH_SHAPES.join(", ")));
    }
    // Each grid point gets the mean of the pixels around it.
    let at = |i: u32, j: u32| -> (f32, f32) {
        let span = |k: u32, n: u32, size: u32| {
            let c = k as f32 / n as f32 * size as f32;
            let half = (size as f32 / n as f32 * 0.5).max(0.5);
            (((c - half).max(0.0) as u32).min(size - 1), ((c + half).ceil() as u32).clamp(1, size))
        };
        let ((x0, x1), (y0, y1)) = (span(i, cols, iw), span(j, rows, ih));
        let (mut sum, mut alpha, mut n) = (0.0f32, 0.0f32, 0.0f32);
        for y in y0..y1.max(y0 + 1) {
            for x in x0..x1.max(x0 + 1) {
                let p = image.get_pixel(x, y);
                let a = p.a as f32 / 255.0;
                sum += (0.299 * p.r as f32 + 0.587 * p.g as f32 + 0.114 * p.b as f32) / 255.0 * a;
                alpha += a;
                n += 1.0;
            }
        }
        (if alpha > 0.0 { sum / alpha } else { 0.0 }, alpha / n)
    };
    let mut grid: Vec<(f32, f32)> = Vec::with_capacity(((cols + 1) * (rows + 1)) as usize);
    for j in 0..=rows {
        for i in 0..=cols {
            let (h, a) = at(i, j);
            grid.push((if invert { 1.0 - h } else { h }, a));
        }
    }
    if wraps {
        // The first and the last column are the same line on the shape.
        for j in 0..=rows {
            let (a, b) = ((j * (cols + 1)) as usize, (j * (cols + 1) + cols) as usize);
            let m = (grid[a].0 + grid[b].0) * 0.5;
            grid[a].0 = m;
            grid[b].0 = m;
        }
    }
    let height = width * ih as f32 / iw as f32;
    let place = |u: f32, v: f32, h: f32| -> Vec3 {
        let h = h * depth;
        match shape {
            "cylinder" => {
                let (s, c) = ((u - 0.5) * TAU).sin_cos();
                let r = width / TAU + h;
                vec3(r * s, (0.5 - v) * height, r * c)
            }
            "sphere" => {
                let (s, c) = ((u - 0.5) * TAU).sin_cos();
                let (sv, cv) = ((0.5 - v) * PI).sin_cos();
                let r = width * 0.5 + h;
                vec3(r * cv * s, r * sv, r * cv * c)
            }
            _ => vec3((u - 0.5) * width, (0.5 - v) * height, h),
        }
    };
    let mut m = Mesh::new("Depth Map");
    let side = |m: &mut Mesh, sign: f32, base: Option<f32>, name: &str| {
        let first = m.positions.len() as u32;
        let start = m.triangles.len() as u32;
        for j in 0..=rows {
            for i in 0..=cols {
                // Rounding would leave a gap at the seam and at the poles of a sphere.
                let u = if wraps && i == cols { 0.0 } else { i as f32 / cols as f32 };
                let v = j as f32 / rows as f32;
                let mut h = grid[(j * (cols + 1) + i) as usize].0;
                if shape == "sphere" && (j == 0 || j == rows) {
                    let row = &grid[(j * (cols + 1)) as usize..((j + 1) * (cols + 1)) as usize];
                    h = row.iter().map(|g| g.0).sum::<f32>() / row.len() as f32;
                }
                let mut p = place(u, v, h);
                if shape == "sphere" && (j == 0 || j == rows) {
                    p = vec3(0.0, p.y, 0.0);
                }
                p.z = match base {
                    Some(b) => b,
                    None => p.z * sign,
                };
                m.positions.push(p);
                m.uvs.push(vec2(i as f32 / cols as f32, v));
                m.normals.push(Vec3::Z * sign);
            }
        }
        for j in 0..rows {
            for i in 0..cols {
                let a = j * (cols + 1) + i;
                let c = a + cols + 1;
                if !wraps && [a, a + 1, c, c + 1].iter().all(|&k| grid[k as usize].1 < 0.5) {
                    continue;
                }
                let (a, c) = (a + first, c + first);
                if sign > 0.0 {
                    m.triangles.extend([[a, c, c + 1], [a, c + 1, a + 1]]);
                } else {
                    m.triangles.extend([[a, c + 1, c], [a, a + 1, c + 1]]);
                }
            }
        }
        m.slots.push(Slot { name: name.into(), start, count: m.triangles.len() as u32 - start });
    };
    side(&mut m, 1.0, None, "Front");
    match shape {
        "twoSided" => side(&mut m, -1.0, None, "Back"),
        "solid" => side(&mut m, -1.0, Some(-0.05 * width.max(depth)), "Back"),
        _ => {}
    }
    if matches!(shape, "twoSided" | "solid") {
        close_border(&mut m);
    }
    if m.triangles.is_empty() {
        return Err("The image is transparent, so the mesh has no triangle".into());
    }
    m.slots.retain(|s| s.count > 0);
    drop_flat_triangles(&mut m);
    let mut out = m.with_new_normals(60.0);
    out.name = "Depth Map".into();
    Ok(out)
}

/// Connects the borders of the front and the back of a mesh whose two halves have the same grid.
fn close_border(m: &mut Mesh) {
    use std::collections::HashMap;
    let half = (m.positions.len() / 2) as u32;
    let start = m.triangles.len() as u32;
    let front = m.slots[0].count as usize;
    let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
    for t in &m.triangles[..front] {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            *edges.entry((a, b)).or_default() += 1;
            *edges.entry((b, a)).or_default() -= 1;
        }
    }
    let mut border: Vec<(u32, u32)> = edges.into_iter().filter(|(_, n)| *n > 0).map(|(e, _)| e).collect();
    border.sort_unstable();
    for (a, b) in border {
        m.triangles.extend([[a, a + half, b + half], [a, b + half, b]]);
    }
    m.slots.push(Slot { name: "Edge".into(), start, count: m.triangles.len() as u32 - start });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use std::collections::HashMap;

    /// Checks a mesh: valid data, normals on the side of the faces, and closed edges.
    fn check(m: &Mesh, closed: bool) {
        m.check().unwrap();
        let mut index: HashMap<[i64; 3], u32> = HashMap::new();
        let scale = 1e5 / m.bounds().radius() as f64;
        let ids: Vec<u32> = m
            .positions
            .iter()
            .map(|p| {
                let key = [p.x, p.y, p.z].map(|v| (v as f64 * scale).round() as i64);
                let n = index.len() as u32;
                *index.entry(key).or_insert(n)
            })
            .collect();
        let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
        for (i, t) in m.triangles.iter().enumerate() {
            let [a, b, c] = m.corner_positions(i as u32);
            let n = (b - a).cross(c - a).normalized();
            for &k in t {
                assert!((m.normals[k as usize].length() - 1.0).abs() < 1e-4);
                assert!(m.normals[k as usize].dot(n) > -0.01, "{}: a normal points to the wrong side: {n:?} {:?}", m.name, m.normals[k as usize]);
            }
            for k in 0..3 {
                let (p, q) = (ids[t[k] as usize], ids[t[(k + 1) % 3] as usize]);
                *edges.entry((p, q)).or_default() += 1;
                *edges.entry((q, p)).or_default() -= 1;
            }
        }
        if closed {
            let open = edges.values().filter(|&&n| n != 0).count();
            assert_eq!(open, 0, "{} has {open} open edges of {}", m.name, edges.len());
        }
    }

    fn volume(m: &Mesh) -> f64 {
        (0..m.triangles.len() as u32)
            .map(|i| {
                let [a, b, c] = m.corner_positions(i);
                a.dot(b.cross(c)) as f64 / 6.0
            })
            .sum()
    }

    #[test]
    fn shapes_are_closed_and_have_the_correct_volume() {
        let pi = std::f64::consts::PI;
        let s = |w: f32, h: f32, d: f32, e: f32| ShapeSize { width: w, height: h, depth: d, edge: e, segments: 128 };
        // A box with rounded edges: core, slabs, quarter cylinders and one sphere.
        let r = 0.2f64;
        let (a, b, c) = (2.0 - 2.0 * r, 3.0 - 2.0 * r, 4.0 - 2.0 * r);
        let rounded = a * b * c + 2.0 * r * (a * b + b * c + a * c) + pi * r * r * (a + b + c) + 4.0 / 3.0 * pi * r * r * r;
        for (kind, size, expected) in [
            ("box", s(2.0, 3.0, 4.0, 0.0), 24.0),
            ("box", s(2.0, 3.0, 4.0, 0.2), rounded),
            ("sphere", s(2.0, 2.0, 2.0, 0.0), 4.0 / 3.0 * pi),
            ("sphere", s(2.0, 4.0, 6.0, 0.0), 8.0 * pi),
            ("cylinder", s(2.0, 3.0, 2.0, 0.0), 3.0 * pi),
            ("cone", s(2.0, 3.0, 2.0, 0.0), pi),
            ("torus", s(4.0, 1.0, 1.0, 0.5), 2.0 * pi * pi * 1.5 * 0.25),
            ("capsule", s(2.0, 5.0, 2.0, 0.0), 3.0 * pi + 4.0 / 3.0 * pi),
        ] {
            let m = shape(kind, &size).unwrap();
            check(&m, true);
            let v = volume(&m);
            assert!((v - expected).abs() < 0.004 * expected, "{kind}: {v}, expected {expected}");
        }
        let m = shape("cylinder", &s(2.0, 2.0, 2.0, 0.3)).unwrap();
        check(&m, true);
        assert!(volume(&m) < 2.0 * pi);
        check(&shape("plane", &ShapeSize::default()).unwrap(), false);
        assert!(shape("teapot", &ShapeSize::default()).is_err());
        assert!(shape("box", &ShapeSize { width: f32::NAN, ..Default::default() }).is_err());
        assert!(shape("torus", &s(2.0, 1.0, 1.0, 1.5)).is_err());
    }

    #[test]
    fn vessels_have_a_wall_and_named_slots() {
        for kind in ["can", "vase", "bowl", "goblet"] {
            let m = shape(kind, &ShapeSize { height: 3.0, ..Default::default() }).unwrap();
            check(&m, true);
            assert!(volume(&m) > 0.0, "{kind}");
            assert!((m.bounds().size().y - 3.0).abs() < 0.1, "{kind}: {:?}", m.bounds().size());
        }
        let b = shape("bottle", &ShapeSize { height: 3.0, ..Default::default() }).unwrap();
        check(&b, false);
        let names: Vec<&str> = b.slots.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Glass", "Wine", "Capsule", "Label"]);
    }

    #[test]
    fn the_texture_is_not_mirrored_and_the_front_is_the_middle() {
        for kind in ["sphere", "cylinder", "box"] {
            let m = shape(kind, &ShapeSize::default()).unwrap();
            // At the front, U goes to the right (+X) and V goes down (-Y).
            let mut found = false;
            for t in &m.triangles {
                let p = t.map(|i| m.positions[i as usize]);
                let uv = t.map(|i| m.uvs[i as usize]);
                let c = (p[0] + p[1] + p[2]) / 3.0;
                if c.z < 0.95 || c.x.abs() > 0.4 || c.y.abs() > 0.4 {
                    continue;
                }
                found = true;
                let (d1, d2) = (uv[1] - uv[0], uv[2] - uv[0]);
                let r = d1.cross(d2);
                let du = ((p[1] - p[0]) * d2.y - (p[2] - p[0]) * d1.y) / r;
                let dv = ((p[2] - p[0]) * d1.x - (p[1] - p[0]) * d2.x) / r;
                assert!(du.normalized().x > 0.95 && dv.normalized().y < -0.95, "{kind}");
                let mid = (uv[0] + uv[1] + uv[2]) / 3.0;
                assert!((mid.x - 0.5).abs() < 0.25 && (mid.y - 0.5).abs() < 0.25, "{kind}: {mid:?}");
            }
            assert!(found || kind == "cylinder", "{kind}");
        }
    }

    #[test]
    fn a_depth_map_gives_heights_and_holes() {
        let mut img = Surface::new(40, 20, Rgba8::new(0, 0, 0, 255));
        for y in 0..20 {
            for x in 20..40 {
                img.set_pixel(x, y, Rgba8::white());
            }
        }
        let m = from_depth_map(&img, "plane", 4.0, 0.5, 40, false).unwrap();
        check(&m, false);
        let b = m.bounds();
        assert!((b.size() - vec3(4.0, 2.0, 0.5)).max_abs() < 1e-5, "{b:?}");
        for p in &m.positions {
            assert!((p.x < -0.1 && p.z == 0.0) || (p.x > 0.1 && (p.z - 0.5).abs() < 1e-6) || p.x.abs() <= 0.1);
        }
        for kind in ["twoSided", "solid"] {
            let m = from_depth_map(&img, kind, 4.0, 0.5, 40, true).unwrap();
            check(&m, kind == "solid");
            assert!(m.slots.len() >= 2);
        }
        for kind in ["cylinder", "sphere"] {
            let m = from_depth_map(&img, kind, 4.0, 0.2, 40, false).unwrap();
            check(&m, kind == "sphere");
        }
        // The left half is transparent.
        for y in 0..20 {
            for x in 0..20 {
                img.set_pixel(x, y, Rgba8::transparent());
            }
        }
        let m = from_depth_map(&img, "solid", 4.0, 0.5, 40, false).unwrap();
        check(&m, true);
        assert!(m.bounds().min.x > -0.2);
        assert!(from_depth_map(&Surface::blank(8, 8), "plane", 1.0, 1.0, 8, false).is_err());
        assert!(from_depth_map(&img, "cube", 1.0, 1.0, 8, false).is_err());
    }

    #[test]
    fn a_card_has_separate_slots_for_front_back_and_edge() {
        let m = card(3.0, 2.0, 0.0);
        check(&m, false);
        assert_eq!(m.slots.len(), 2);
        let m = card(3.0, 2.0, 0.1);
        check(&m, true);
        assert_eq!(m.slots.iter().map(|s| (s.name.as_str(), s.count)).collect::<Vec<_>>(), [("Front", 2), ("Back", 2), ("Edge", 8)]);
        assert!(m.slots[1].start == 2 && m.normals[m.triangles[2][0] as usize].z < -0.9);
    }
}
