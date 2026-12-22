//! Triangle meshes: normals, tangents, bounds and the conversion from separate face data.
//!
//! Texture coordinates use the glTF convention: (0, 0) is the top left corner of the image.
//! Front faces are counterclockwise.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;

use super::bvh::Bvh;
use super::math::{Aabb, Mat4, Vec2, Vec3, Vec4};
use crate::studio5::once::once;

/// Limits for one mesh and for the complete scene. A file cannot ask for more memory.
pub const MAX_VERTICES: usize = 12_000_000;
pub const MAX_TRIANGLES: usize = 12_000_000;

/// A range of triangles that uses one material of the node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub name: String,
    pub start: u32,
    pub count: u32,
}

#[derive(Debug, Default)]
struct Cache {
    bvh: OnceLock<Arc<Bvh>>,
    tangents: OnceLock<Vec<Vec4>>,
    bounds: OnceLock<Aabb>,
}

/// A mesh with one entry in each array per vertex. An empty array means "no data".
#[derive(Debug, Default)]
pub struct Mesh {
    pub name: String,
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    /// The second UV set.
    pub uvs1: Vec<Vec2>,
    /// Linear RGBA factors for the base color.
    pub colors: Vec<Vec4>,
    /// Tangents from the file. `w` is the direction of the bitangent.
    pub tangents: Vec<Vec4>,
    pub triangles: Vec<[u32; 3]>,
    /// The slots cover all triangles in order.
    pub slots: Vec<Slot>,
    cache: Cache,
}

impl Clone for Mesh {
    /// The copy has an empty cache, because the caller changes the copy.
    fn clone(&self) -> Self {
        Mesh {
            name: self.name.clone(),
            positions: self.positions.clone(),
            normals: self.normals.clone(),
            uvs: self.uvs.clone(),
            uvs1: self.uvs1.clone(),
            colors: self.colors.clone(),
            tangents: self.tangents.clone(),
            triangles: self.triangles.clone(),
            slots: self.slots.clone(),
            cache: Cache::default(),
        }
    }
}

impl Mesh {
    pub fn new(name: impl Into<String>) -> Self {
        Mesh { name: name.into(), ..Mesh::default() }
    }

    pub fn has_uvs(&self) -> bool {
        !self.uvs.is_empty()
    }

    pub fn bounds(&self) -> Aabb {
        *self.cache.bounds.get_or_init(|| Aabb::from_points(self.positions.iter().copied()))
    }

    /// The ray acceleration structure. The first call builds it.
    pub fn bvh(&self) -> Arc<Bvh> {
        once(&self.cache.bvh, || Arc::new(Bvh::build(&self.positions, &self.triangles))).clone()
    }

    /// The tangents of the file, or tangents from the UV coordinates.
    pub fn tangent_frames(&self) -> &[Vec4] {
        if self.tangents.is_empty() { self.cache.tangents.get_or_init(|| compute_tangents(self)) } else { &self.tangents }
    }

    /// The slot of a triangle.
    #[inline]
    pub fn slot_of(&self, triangle: u32) -> usize {
        self.slots.partition_point(|s| s.start + s.count <= triangle).min(self.slots.len().saturating_sub(1))
    }

    pub fn corner_positions(&self, triangle: u32) -> [Vec3; 3] {
        self.triangles[triangle as usize].map(|i| self.positions[i as usize])
    }

    pub fn area(&self) -> f64 {
        self.triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| self.positions[i as usize]);
                (b - a).cross(c - a).length() as f64 * 0.5
            })
            .sum()
    }

    /// Checks all indices, array lengths and coordinates. Call it for data from a file.
    pub fn check(&self) -> Result<(), String> {
        let n = self.positions.len();
        if n > MAX_VERTICES || self.triangles.len() > MAX_TRIANGLES {
            return Err(format!("The mesh has {n} vertices and {} triangles. The limit is {MAX_VERTICES} each.", self.triangles.len()));
        }
        if self.normals.len() != n {
            return Err("The mesh has a wrong number of normals".into());
        }
        for (len, what) in [
            (self.uvs.len(), "UV coordinates"),
            (self.uvs1.len(), "second UV coordinates"),
            (self.colors.len(), "colors"),
            (self.tangents.len(), "tangents"),
        ] {
            if len != 0 && len != n {
                return Err(format!("The mesh has a wrong number of {what}"));
            }
        }
        if self.triangles.par_iter().any(|t| t.iter().any(|&i| i as usize >= n)) {
            return Err("The mesh has a triangle with a vertex that does not exist".into());
        }
        if self.positions.par_iter().any(|p| !p.is_finite() || p.max_abs() > 1e15)
            || self.normals.par_iter().any(|p| !p.is_finite())
            || self.uvs.par_iter().chain(&self.uvs1).any(|p| !p.is_finite())
            || self.colors.par_iter().chain(&self.tangents).any(|p| !p.is_finite())
        {
            return Err("The mesh has a number that is not finite".into());
        }
        let mut next = 0u32;
        for s in &self.slots {
            if s.start != next || s.start.checked_add(s.count).is_none_or(|e| e as usize > self.triangles.len()) {
                return Err("The mesh has invalid material ranges".into());
            }
            next += s.count;
        }
        if next as usize != self.triangles.len() {
            return Err("The material ranges do not cover all triangles".into());
        }
        Ok(())
    }

    /// Adds one slot for all triangles if the mesh has no slot.
    pub fn ensure_slots(&mut self) {
        if self.slots.is_empty() {
            self.slots.push(Slot { name: self.name.clone(), start: 0, count: self.triangles.len() as u32 });
        }
    }

    /// Prepares a mesh with UV coordinates for tangents: a vertex on the border between normal
    /// and mirrored UV areas becomes two vertices, because the tangents on both sides differ.
    pub fn split_mirrored_uvs(&mut self) {
        if self.uvs.is_empty() || !self.tangents.is_empty() {
            return;
        }
        // Bit 0: used by a triangle with positive UV area, bit 1: with negative UV area.
        let mut used = vec![0u8; self.positions.len()];
        let sign: Vec<u8> = self
            .triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| self.uvs[i as usize]);
                let r = (b - a).cross(c - a);
                if r > 0.0 {
                    1
                } else if r < 0.0 {
                    2
                } else {
                    0
                }
            })
            .collect();
        for (t, &s) in self.triangles.iter().zip(&sign) {
            t.iter().for_each(|&i| used[i as usize] |= s);
        }
        let mut copy: HashMap<u32, u32> = HashMap::new();
        for (t, &s) in self.triangles.iter_mut().zip(&sign) {
            if s != 2 {
                continue;
            }
            for i in t.iter_mut() {
                if used[*i as usize] != 3 {
                    continue;
                }
                let k = *i as usize;
                *i = *copy.entry(*i).or_insert_with(|| {
                    self.positions.push(self.positions[k]);
                    self.normals.push(self.normals[k]);
                    self.uvs.push(self.uvs[k]);
                    if !self.uvs1.is_empty() {
                        self.uvs1.push(self.uvs1[k]);
                    }
                    if !self.colors.is_empty() {
                        self.colors.push(self.colors[k]);
                    }
                    self.positions.len() as u32 - 1
                });
            }
        }
        self.cache = Cache::default();
    }

    /// The mesh in the coordinates of a parent. Mirroring changes the vertex order, so that
    /// front faces stay front faces.
    pub fn transformed(&self, m: &Mat4) -> Mesh {
        let mut out = self.clone();
        let nm = m.normal_matrix();
        let mirrored = m.upper3().determinant() < 0.0;
        out.positions.par_iter_mut().for_each(|p| *p = m.point(*p));
        out.normals.par_iter_mut().for_each(|n| *n = nm.mul_vec(*n).normalized_or(Vec3::Y));
        out.tangents.par_iter_mut().for_each(|t| {
            let v = m.vector(t.xyz()).normalized_or(Vec3::X);
            *t = v.extend(if mirrored { -t.w } else { t.w });
        });
        if mirrored {
            out.triangles.par_iter_mut().for_each(|t| t.swap(1, 2));
        }
        out
    }

    /// Bytes in memory, for limits and for the information command.
    pub fn memory(&self) -> usize {
        self.positions.len() * 12
            + self.normals.len() * 12
            + (self.uvs.len() + self.uvs1.len()) * 8
            + (self.colors.len() + self.tangents.len()) * 16
            + self.triangles.len() * 12
    }

    /// Computes new normals. An edge stays sharp if its faces differ by more than the angle.
    pub fn with_new_normals(&self, crease_deg: f32) -> Mesh {
        let mut f = FaceSet::default();
        // Vertices at the same position belong together, even if their UV coordinates differ.
        let mut index: HashMap<[u32; 3], u32> = HashMap::new();
        let ids: Vec<u32> = self
            .positions
            .iter()
            .map(|p| {
                *index.entry(position_key(*p)).or_insert_with(|| {
                    f.positions.push(*p);
                    f.positions.len() as u32 - 1
                })
            })
            .collect();
        f.uvs = self.uvs.clone();
        f.slots = self.slots.iter().map(|s| s.name.clone()).collect();
        for (s, slot) in self.slots.iter().enumerate() {
            for t in &self.triangles[slot.start as usize..(slot.start + slot.count) as usize] {
                f.corners.extend(t.iter().map(|&i| Corner {
                    pos: ids[i as usize],
                    uv: if self.uvs.is_empty() { NO_INDEX } else { i },
                    normal: NO_INDEX,
                }));
                f.tri_slot.push(s as u32);
                f.tri_smooth.push(SMOOTH_BY_ANGLE);
            }
        }
        f.build(&self.name, crease_deg)
    }
}

/// The bits of a position, with one value for both zeros.
pub fn position_key(p: Vec3) -> [u32; 3] {
    [p.x + 0.0, p.y + 0.0, p.z + 0.0].map(f32::to_bits)
}

/// The angle at `a` in the triangle `a`, `b`, `c`.
fn corner_angle(a: Vec3, b: Vec3, c: Vec3) -> f32 {
    let (u, v) = ((b - a).normalized(), (c - a).normalized());
    u.cross(v).length().atan2(u.dot(v))
}

fn compute_tangents(m: &Mesh) -> Vec<Vec4> {
    let mut sum = vec![Vec3::ZERO; m.positions.len()];
    let mut side = vec![0.0f32; m.positions.len()];
    if m.has_uvs() {
        for t in &m.triangles {
            let p = t.map(|i| m.positions[i as usize]);
            let uv = t.map(|i| m.uvs[i as usize]);
            let (e1, e2) = (p[1] - p[0], p[2] - p[0]);
            let (d1, d2) = (uv[1] - uv[0], uv[2] - uv[0]);
            let r = d1.cross(d2);
            let dir = (e1 * d2.y - e2 * d1.y) * r.signum();
            if r == 0.0 || dir == Vec3::ZERO || !dir.is_finite() {
                continue;
            }
            for k in 0..3 {
                let i = t[k] as usize;
                let n = m.normals[i];
                let on_plane = (dir - n * n.dot(dir)).normalized();
                let w = corner_angle(p[k], p[(k + 1) % 3], p[(k + 2) % 3]);
                sum[i] += on_plane * w;
                // V goes down in the image and the normal map goes up, so the sign changes.
                side[i] -= r.signum() * w;
            }
        }
    }
    sum.iter()
        .zip(&side)
        .zip(&m.normals)
        .map(|((s, w), n)| {
            let t = (*s - *n * n.dot(*s)).normalized();
            let t = if t == Vec3::ZERO { n.normalized_or(Vec3::Y).basis().0 } else { t };
            t.extend(if *w < 0.0 { -1.0 } else { 1.0 })
        })
        .collect()
}

pub const NO_INDEX: u32 = u32::MAX;
/// A smoothing group value: the crease angle decides which edges are smooth.
pub const SMOOTH_BY_ANGLE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Corner {
    pub pos: u32,
    pub uv: u32,
    pub normal: u32,
}

/// Faces with separate indices for positions, UV coordinates and normals, as in OBJ files.
#[derive(Clone, Debug, Default)]
pub struct FaceSet {
    pub positions: Vec<Vec3>,
    /// One color for each position, or empty.
    pub colors: Vec<Vec4>,
    pub uvs: Vec<Vec2>,
    pub normals: Vec<Vec3>,
    /// Three corners for each triangle.
    pub corners: Vec<Corner>,
    pub tri_slot: Vec<u32>,
    /// The smoothing group: 0 is flat, [`SMOOTH_BY_ANGLE`] uses the crease angle.
    pub tri_smooth: Vec<u32>,
    pub slots: Vec<String>,
}

impl FaceSet {
    pub fn push_triangle(&mut self, c: [Corner; 3], slot: u32, smooth: u32) {
        self.corners.extend(c);
        self.tri_slot.push(slot);
        self.tri_smooth.push(smooth);
    }

    /// Builds a mesh with one vertex for each different combination of the corner data.
    /// Corners without a normal get one from the smoothing group or the crease angle.
    pub fn build(self, name: &str, crease_deg: f32) -> Mesh {
        let FaceSet { positions, colors, uvs, normals, corners, tri_slot, tri_smooth, slots } = self;
        let valid = |c: &Corner| (c.pos as usize) < positions.len();
        // Triangles without area are not visible, and they disturb normals.
        let keep: Vec<usize> = (0..tri_slot.len())
            .filter(|&t| {
                let c = &corners[t * 3..t * 3 + 3];
                c.iter().all(valid) && c[0].pos != c[1].pos && c[1].pos != c[2].pos && c[2].pos != c[0].pos
            })
            .collect();
        let corner_normals = smooth_normals(&positions, &normals, &corners, &tri_smooth, &keep, crease_deg);
        // Put the triangles of each slot together.
        let slot_count = slots.len().max(1);
        let slot_of = |t: usize| (tri_slot[t] as usize).min(slot_count - 1);
        let mut order: Vec<usize> = (0..keep.len()).collect();
        order.sort_by_key(|&k| slot_of(keep[k]));
        let mut mesh = Mesh::new(name);
        let has_uv = !uvs.is_empty() && corners.iter().any(|c| (c.uv as usize) < uvs.len());
        let has_color = colors.len() == positions.len() && !colors.is_empty();
        let mut index: HashMap<(u32, u32, [u32; 3]), u32> = HashMap::with_capacity(positions.len());
        let mut counts = vec![0u32; slot_count];
        for &k in &order {
            let t = keep[k];
            counts[slot_of(t)] += 1;
            let tri = [0, 1, 2].map(|j| {
                let c = corners[t * 3 + j];
                let n = corner_normals[k * 3 + j];
                let uv = if (c.uv as usize) < uvs.len() { c.uv } else { NO_INDEX };
                *index.entry((c.pos, uv, position_key(n))).or_insert_with(|| {
                    mesh.positions.push(positions[c.pos as usize]);
                    mesh.normals.push(n);
                    if has_uv {
                        mesh.uvs.push(uvs.get(uv as usize).copied().unwrap_or(Vec2::ZERO));
                    }
                    if has_color {
                        mesh.colors.push(colors[c.pos as usize]);
                    }
                    mesh.positions.len() as u32 - 1
                })
            });
            mesh.triangles.push(tri);
        }
        let mut start = 0;
        for (i, &count) in counts.iter().enumerate() {
            if count > 0 {
                mesh.slots.push(Slot { name: slots.get(i).cloned().unwrap_or_else(|| name.to_string()), start, count });
                start += count;
            }
        }
        mesh.split_mirrored_uvs();
        mesh
    }
}

/// One normal for each corner of the triangles in `keep`.
fn smooth_normals(positions: &[Vec3], normals: &[Vec3], corners: &[Corner], smooth: &[u32], keep: &[usize], crease_deg: f32) -> Vec<Vec3> {
    let given = |c: &Corner| normals.get(c.normal as usize).map(|n| n.normalized()).filter(|n| *n != Vec3::ZERO && n.is_finite());
    if keep.par_iter().all(|&t| corners[t * 3..t * 3 + 3].iter().all(|c| given(c).is_some())) {
        return keep.iter().flat_map(|&t| corners[t * 3..t * 3 + 3].iter().map(|c| given(c).unwrap_or(Vec3::Y))).collect();
    }
    let faces: Vec<(Vec3, [f32; 3])> = keep
        .par_iter()
        .map(|&t| {
            let p = [0, 1, 2].map(|k| positions[corners[t * 3 + k].pos as usize]);
            let n = (p[1] - p[0]).cross(p[2] - p[0]).normalized();
            (n, [0, 1, 2].map(|k| if n == Vec3::ZERO { 0.0 } else { corner_angle(p[k], p[(k + 1) % 3], p[(k + 2) % 3]) }))
        })
        .collect();
    // The corners at each position, as ranges in one list.
    let mut start = vec![0u32; positions.len() + 1];
    for &t in keep {
        for c in &corners[t * 3..t * 3 + 3] {
            start[c.pos as usize + 1] += 1;
        }
    }
    for i in 0..positions.len() {
        start[i + 1] += start[i];
    }
    let mut fill = start.clone();
    let mut list = vec![0u32; keep.len() * 3];
    for (k, &t) in keep.iter().enumerate() {
        for j in 0..3 {
            let p = corners[t * 3 + j].pos as usize;
            list[fill[p] as usize] = (k * 3 + j) as u32;
            fill[p] += 1;
        }
    }
    let cos = crease_deg.clamp(0.0, 180.0).to_radians().cos() - 1e-5;
    (0..keep.len() * 3)
        .into_par_iter()
        .map(|i| {
            let (k, j) = (i / 3, i % 3);
            let c = corners[keep[k] * 3 + j];
            if let Some(n) = given(&c) {
                return n;
            }
            let own = faces[k].0;
            let group = smooth[keep[k]];
            if group == 0 {
                return own.normalized_or(Vec3::Y);
            }
            let around = &list[start[c.pos as usize] as usize..start[c.pos as usize + 1] as usize];
            // The tip of a fan with thousands of triangles is smooth. Do not compare all pairs.
            let compare = around.len() <= 512;
            let mut sum = Vec3::ZERO;
            for &o in around {
                let (ok, oj) = (o as usize / 3, o as usize % 3);
                let (n, a) = (faces[ok].0, faces[ok].1[oj]);
                let other = smooth[keep[ok]];
                let joined = if group == SMOOTH_BY_ANGLE || other == SMOOTH_BY_ANGLE { !compare || n.dot(own) >= cos } else { group == other };
                if joined {
                    sum += n * a;
                }
            }
            sum.normalized_or(own.normalized_or(Vec3::Y))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::math::{Quat, vec2, vec3};
    use super::*;

    fn cube_faces(smooth: u32) -> FaceSet {
        let mut f = FaceSet { slots: vec!["a".into(), "b".into()], ..FaceSet::default() };
        for i in 0..8 {
            f.positions.push(vec3((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2 & 1) as f32) * 2.0 - Vec3::ONE);
        }
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        for (q, v) in quads.iter().enumerate() {
            for t in [[v[0], v[1], v[2]], [v[0], v[2], v[3]]] {
                f.push_triangle(t.map(|p| Corner { pos: p, uv: NO_INDEX, normal: NO_INDEX }), (q % 2) as u32, smooth);
            }
        }
        f
    }

    #[test]
    fn the_crease_angle_and_the_smoothing_group_control_the_normals() {
        // Sharp edges: 4 vertices for each of 6 faces.
        let sharp = cube_faces(SMOOTH_BY_ANGLE).build("cube", 40.0);
        assert_eq!((sharp.positions.len(), sharp.triangles.len()), (24, 12));
        sharp.check().unwrap();
        for (p, n) in sharp.positions.iter().zip(&sharp.normals) {
            assert!((n.max_abs() - 1.0).abs() < 1e-6 && p.dot(*n) > 0.99, "the normal points out of the cube");
        }
        // The angle between the faces is 90 degrees, so 91 degrees makes one smooth surface.
        for f in [cube_faces(SMOOTH_BY_ANGLE).build("cube", 91.0), cube_faces(3).build("cube", 0.0)] {
            assert_eq!(f.positions.len(), 8);
            for (p, n) in f.positions.iter().zip(&f.normals) {
                assert!((p.normalized() - *n).max_abs() < 1e-5, "angle weights give the diagonal");
            }
        }
        assert_eq!(cube_faces(0).build("cube", 180.0).positions.len(), 24);
        assert!((sharp.area() - 24.0).abs() < 1e-5);
    }

    #[test]
    fn slots_are_ranges_of_sorted_triangles() {
        let m = cube_faces(0).build("cube", 0.0);
        assert_eq!(m.slots, vec![Slot { name: "a".into(), start: 0, count: 6 }, Slot { name: "b".into(), start: 6, count: 6 }]);
        assert_eq!((m.slot_of(0), m.slot_of(5), m.slot_of(6), m.slot_of(11)), (0, 0, 1, 1));
    }

    #[test]
    fn invalid_meshes_are_rejected() {
        let good = cube_faces(0).build("cube", 0.0);
        let mut m = good.clone();
        m.triangles[3][1] = 1000;
        assert!(m.check().is_err());
        let mut m = good.clone();
        m.uvs.push(Vec2::ZERO);
        assert!(m.check().is_err());
        let mut m = good.clone();
        m.positions[0].x = f32::NAN;
        assert!(m.check().is_err());
        let mut m = good.clone();
        m.slots[1].count += 1;
        assert!(m.check().is_err());
        // A face with an index outside the range or without area is skipped.
        let mut f = cube_faces(0);
        f.corners[0].pos = 99;
        f.corners[4].pos = f.corners[3].pos;
        assert_eq!(f.build("cube", 0.0).triangles.len(), 10);
    }

    #[test]
    fn tangents_follow_the_u_direction_also_on_mirrored_areas() {
        let mut m = Mesh::new("quads");
        // Two quads with a common edge at x = 0. The left quad has mirrored UV coordinates.
        m.positions =
            vec![vec3(-1.0, 0.0, 0.0), vec3(0.0, 0.0, 0.0), vec3(1.0, 0.0, 0.0), vec3(-1.0, 1.0, 0.0), vec3(0.0, 1.0, 0.0), vec3(1.0, 1.0, 0.0)];
        m.normals = vec![Vec3::Z; 6];
        m.uvs = vec![vec2(1.0, 1.0), vec2(0.0, 1.0), vec2(1.0, 1.0), vec2(1.0, 0.0), vec2(0.0, 0.0), vec2(1.0, 0.0)];
        m.triangles = vec![[0, 1, 4], [0, 4, 3], [1, 2, 5], [1, 5, 4]];
        m.ensure_slots();
        m.split_mirrored_uvs();
        assert_eq!(m.positions.len(), 8, "the two vertices of the common edge are split");
        m.check().unwrap();
        let t = m.tangent_frames();
        for (tri, x) in m.triangles.iter().zip([-1.0, -1.0, 1.0, 1.0]) {
            for &i in tri {
                let (tan, n) = (t[i as usize], m.normals[i as usize]);
                assert!((tan.xyz() - vec3(x, 0.0, 0.0)).max_abs() < 1e-6);
                // The bitangent points up in the image on both sides.
                assert!((n.cross(tan.xyz()) * tan.w - Vec3::Y).max_abs() < 1e-6);
            }
        }
    }

    #[test]
    fn a_mirrored_copy_keeps_its_front_faces_outside() {
        let m = cube_faces(0).build("cube", 0.0);
        for s in [vec3(2.0, 1.0, 1.0), vec3(-2.0, 1.0, 1.0)] {
            let t = m.transformed(&Mat4::trs(vec3(5.0, 0.0, 0.0), Quat::from_euler_deg(vec3(0.0, 30.0, 0.0)), s));
            t.check().unwrap();
            for (i, tri) in t.triangles.iter().enumerate() {
                let [a, b, c] = t.corner_positions(i as u32);
                let n = (b - a).cross(c - a).normalized();
                assert!(n.dot(t.normals[tri[0] as usize]) > 0.999);
                assert!(n.dot((a + b + c) / 3.0 - vec3(5.0, 0.0, 0.0)) > 0.0);
            }
            assert!((t.area() - 40.0).abs() < 1e-4);
        }
    }

    #[test]
    fn new_normals_join_vertices_that_differ_only_in_uv() {
        let mut m = cube_faces(0).build("cube", 0.0);
        m.uvs = m.positions.iter().map(|p| vec2(p.x, p.y + p.z)).collect();
        let s = m.with_new_normals(120.0);
        s.check().unwrap();
        for (p, n) in s.positions.iter().zip(&s.normals) {
            assert!((p.normalized() - *n).max_abs() < 1e-5);
        }
        assert_eq!(s.triangles.len(), 12);
    }
}
