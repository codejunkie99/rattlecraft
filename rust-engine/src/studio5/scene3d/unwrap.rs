//! UV coordinates for meshes that have none.
//!
//! The automatic method cuts the mesh into charts with similar normals, puts each chart flat
//! on a plane, and packs all charts into the image without overlap.

use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

use super::math::{Vec2, Vec3, vec2, vec3};
use super::mesh::{Mesh, position_key};

pub const METHODS: &[&str] = &["auto", "box", "planar", "spherical", "cylindrical"];

/// Makes new UV coordinates. `method` is an index in [`METHODS`]. `margin` is the space around
/// a chart as a part of the image. `angle` is the largest angle in degrees between the normals
/// of a chart. The order of the triangles does not change.
pub fn unwrap(m: &Mesh, method: usize, margin: f32, angle: f32) -> Mesh {
    let corners = match method {
        0 | 1 => atlas(m, method == 1, margin.clamp(0.0, 0.1), angle.clamp(1.0, 85.0)),
        _ => project(m, method),
    };
    with_corner_uvs(m, &corners)
}

/// Two triangles use the same place in the image, or a triangle is outside the image.
pub fn overlaps(m: &Mesh) -> bool {
    const SIDE: usize = 256;
    if !m.has_uvs() {
        return true;
    }
    let mut used = vec![false; SIDE * SIDE];
    let (mut all, mut twice) = (0usize, 0usize);
    for t in &m.triangles {
        let c = t.map(|i| m.uvs[i as usize]);
        if c.iter().any(|p| !(p.x >= -1e-3 && p.y >= -1e-3 && p.x <= 1.001 && p.y <= 1.001)) {
            return true;
        }
        let c = c.map(|p| p * SIDE as f32);
        let area = (c[1] - c[0]).cross(c[2] - c[0]);
        if area == 0.0 {
            continue;
        }
        let (lo, hi) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        for y in lo.y as usize..(hi.y as usize + 1).min(SIDE) {
            for x in lo.x as usize..(hi.x as usize + 1).min(SIDE) {
                let p = vec2(x as f32 + 0.5, y as f32 + 0.5);
                // Only the inside counts, because neighbors share their edges.
                if (0..3).all(|k| (c[(k + 1) % 3] - c[k]).cross(p - c[k]) / area > 1e-3) {
                    let u = &mut used[y * SIDE + x];
                    all += 1;
                    twice += *u as usize;
                    *u = true;
                }
            }
        }
    }
    twice * 50 > all
}

/// A mesh with one UV position for each corner. Corners with an equal position share a vertex.
fn with_corner_uvs(m: &Mesh, uvs: &[[Vec2; 3]]) -> Mesh {
    let mut out = Mesh::new(m.name.clone());
    out.slots = m.slots.clone();
    let mut known: HashMap<(u32, u32, u32), u32> = HashMap::new();
    for (t, uv) in m.triangles.iter().zip(uvs) {
        let mut tri = [0u32; 3];
        for k in 0..3 {
            let (i, p) = (t[k] as usize, uv[k]);
            tri[k] = *known.entry((t[k], p.x.to_bits(), p.y.to_bits())).or_insert_with(|| {
                out.positions.push(m.positions[i]);
                out.normals.push(m.normals[i]);
                out.uvs.push(p);
                if !m.uvs1.is_empty() {
                    out.uvs1.push(m.uvs1[i]);
                }
                if !m.colors.is_empty() {
                    out.colors.push(m.colors[i]);
                }
                out.positions.len() as u32 - 1
            });
        }
        out.triangles.push(tri);
    }
    out
}

/// One simple projection for the complete mesh.
fn project(m: &Mesh, method: usize) -> Vec<[Vec2; 3]> {
    let b = m.bounds();
    let (center, size) = (b.center(), b.size());
    let part = |v: f32, lo: f32, size: f32| if size > 0.0 { (v - lo) / size } else { 0.5 };
    // The plane looks along the shortest side of the box.
    let flat = if size.y <= size.x && size.y <= size.z {
        1
    } else if size.z <= size.x {
        2
    } else {
        0
    };
    m.triangles
        .iter()
        .map(|t| {
            let mut uv = t.map(|i| {
                let p = m.positions[i as usize];
                let d = p - center;
                match method {
                    2 => match flat {
                        1 => vec2(part(p.x, b.min.x, size.x), part(p.z, b.min.z, size.z)),
                        2 => vec2(part(p.x, b.min.x, size.x), 1.0 - part(p.y, b.min.y, size.y)),
                        _ => vec2(1.0 - part(p.z, b.min.z, size.z), 1.0 - part(p.y, b.min.y, size.y)),
                    },
                    3 => vec2(d.x.atan2(d.z) / TAU + 0.5, d.normalized_or(Vec3::Y).y.clamp(-1.0, 1.0).acos() / PI),
                    _ => vec2(d.x.atan2(d.z) / TAU + 0.5, 1.0 - part(p.y, b.min.y, size.y)),
                }
            });
            if method >= 3 {
                // A corner on the axis has no angle. It takes the angle of the other corners.
                for k in 0..3 {
                    let d = m.positions[t[k] as usize] - center;
                    if d.x.abs() + d.z.abs() < 1e-6 * size.max_component() {
                        uv[k].x = (uv[(k + 1) % 3].x + uv[(k + 2) % 3].x) * 0.5;
                    }
                }
                // A triangle over the seam continues to the right of the image.
                let high = uv.iter().fold(f32::MIN, |a, v| a.max(v.x));
                for v in &mut uv {
                    if high - v.x > 0.5 {
                        v.x += 1.0;
                    }
                }
            }
            uv
        })
        .collect()
}

struct Chart {
    /// Corners of the box after the best rotation.
    min: Vec2,
    size: Vec2,
    axes: [Vec3; 2],
    /// The place in the atlas.
    at: Vec2,
}

fn atlas(m: &Mesh, by_axis: bool, margin: f32, angle: f32) -> Vec<[Vec2; 3]> {
    let n = m.triangles.len();
    let mut weld: HashMap<[u32; 3], u32> = HashMap::new();
    let ids: Vec<u32> = m
        .positions
        .iter()
        .map(|p| {
            let next = weld.len() as u32;
            *weld.entry(position_key(*p)).or_insert(next)
        })
        .collect();
    let mut edges: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
    let mut normals = Vec::with_capacity(n);
    for (i, t) in m.triangles.iter().enumerate() {
        let [a, b, c] = t.map(|k| m.positions[k as usize]);
        normals.push((b - a).cross(c - a));
        for k in 0..3 {
            let (a, b) = (ids[t[k] as usize], ids[t[(k + 1) % 3] as usize]);
            edges.entry((a.min(b), a.max(b))).or_default().push(i as u32);
        }
    }
    let axis = |v: Vec3| -> usize {
        let a = [v.x.abs(), v.y.abs(), v.z.abs()];
        let k = if a[0] >= a[1] && a[0] >= a[2] {
            0
        } else if a[1] >= a[2] {
            1
        } else {
            2
        };
        k * 2 + (v.axis(k) < 0.0) as usize
    };
    // Large triangles start the charts.
    let mut order: Vec<u32> = (0..n as u32).collect();
    order.sort_by(|a, b| normals[*b as usize].length_squared().total_cmp(&normals[*a as usize].length_squared()).then(a.cmp(b)));
    let limit = angle.to_radians().cos();
    let mut chart_of = vec![u32::MAX; n];
    let mut charts: Vec<Chart> = Vec::new();
    for seed in order {
        if chart_of[seed as usize] != u32::MAX {
            continue;
        }
        let id = charts.len() as u32;
        let first = normals[seed as usize].normalized_or(Vec3::Y);
        chart_of[seed as usize] = id;
        let (mut stack, mut members, mut sum) = (vec![seed], Vec::new(), Vec3::ZERO);
        while let Some(i) = stack.pop() {
            members.push(i);
            sum += normals[i as usize];
            let t = m.triangles[i as usize];
            for k in 0..3 {
                let (a, b) = (ids[t[k] as usize], ids[t[(k + 1) % 3] as usize]);
                for &j in edges.get(&(a.min(b), a.max(b))).into_iter().flatten() {
                    if chart_of[j as usize] != u32::MAX {
                        continue;
                    }
                    let d = normals[j as usize];
                    let fits = d == Vec3::ZERO || if by_axis { axis(d) == axis(first) } else { d.normalized_or(first).dot(first) >= limit };
                    if fits {
                        chart_of[j as usize] = id;
                        stack.push(j);
                    }
                }
            }
        }
        let normal = if by_axis {
            let k = axis(first);
            let s = if k % 2 == 1 { -1.0 } else { 1.0 };
            [vec3(s, 0.0, 0.0), vec3(0.0, s, 0.0), vec3(0.0, 0.0, s)][k / 2]
        } else {
            let mean = sum.normalized_or(first);
            // The mean must see each triangle from its front, or the chart has a fold.
            if members.iter().all(|i| normals[*i as usize].normalized_or(mean).dot(mean) > 0.17) { mean } else { first }
        };
        charts.push(flatten(m, &members, normal, !by_axis));
    }
    let side = pack(&mut charts, margin);
    m.triangles
        .iter()
        .zip(&chart_of)
        .map(|(t, c)| {
            let c = &charts[*c as usize];
            t.map(|i| {
                let p = m.positions[i as usize];
                (vec2(p.dot(c.axes[0]), p.dot(c.axes[1])) - c.min + c.at) / side
            })
        })
        .collect()
}

/// Puts the triangles on a plane, with the rotation that needs the smallest box.
fn flatten(m: &Mesh, members: &[u32], normal: Vec3, rotate: bool) -> Chart {
    let t = normal.basis().0;
    let b = normal.cross(t);
    let mut best: Option<(f32, Chart)> = None;
    let steps = if rotate { 18 } else { 1 };
    for step in 0..steps {
        let (s, c) = (step as f32 * 5.0).to_radians().sin_cos();
        // V points down in the image, so the second axis is negative.
        let axes = [t * c + b * s, t * s - b * c];
        let (mut lo, mut hi) = (vec2(f32::MAX, f32::MAX), vec2(f32::MIN, f32::MIN));
        for i in members {
            for k in m.triangles[*i as usize] {
                let p = m.positions[k as usize];
                let q = vec2(p.dot(axes[0]), p.dot(axes[1]));
                (lo, hi) = (lo.min(q), hi.max(q));
            }
        }
        let size = hi - lo;
        let area = size.x * size.y;
        if best.as_ref().is_none_or(|b| area < b.0 * 0.999) {
            best = Some((area, Chart { min: lo, size, axes, at: Vec2::ZERO }));
        }
    }
    best.map_or(Chart { min: Vec2::ZERO, size: Vec2::ZERO, axes: [t, -b], at: Vec2::ZERO }, |b| b.1)
}

/// Finds a place for each chart in rows. The result is the side of the square.
fn pack(charts: &mut [Chart], margin: f32) -> f32 {
    let area: f32 = charts.iter().map(|c| c.size.x * c.size.y).sum();
    let longest = charts.iter().fold(0.0f32, |a, c| a.max(c.size.x).max(c.size.y));
    // Many small charts cannot all have a large margin.
    let margin = margin.min(0.2 / (charts.len().max(1) as f32).sqrt());
    let mut order: Vec<usize> = (0..charts.len()).collect();
    order.sort_by(|a, b| charts[*b].size.y.total_cmp(&charts[*a].size.y).then(a.cmp(b)));
    let mut side = area.sqrt().max(longest).max(1e-12);
    for _ in 0..400 {
        let gap = margin * side;
        let (mut x, mut y, mut row, mut ok) = (0.0f32, 0.0f32, 0.0f32, true);
        for &i in &order {
            let s = charts[i].size + vec2(gap * 2.0, gap * 2.0);
            if x + s.x > side && x > 0.0 {
                (x, y, row) = (0.0, y + row, 0.0);
            }
            if x + s.x > side || y + s.y > side {
                ok = false;
                break;
            }
            charts[i].at = vec2(x + gap, y + gap);
            x += s.x;
            row = row.max(s.y);
        }
        if ok {
            break;
        }
        side *= 1.03;
    }
    side
}
