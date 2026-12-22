//! The raster renderer: triangles in tiles, 1, 4 or 8 samples for each pixel, shadow maps,
//! ambient occlusion from the depth, exact order for transparent surfaces, and tone mapping.
//!
//! Coordinates on the screen are whole numbers with 1/256 pixel. Neighbor triangles use the
//! same edge equation with opposite signs, so there is no gap and no double pixel between them.

use std::f32::consts::PI;

use rayon::prelude::*;

use super::brdf::{Lobes, hammersley};
use super::env::Backdrop;
use super::material::AlphaMode;
use super::math::{Aabb, Mat4, Ray, Vec2, Vec3, Vec4, vec2, vec3};
use super::scene::{LightKind, RenderSettings, Scene, ShadowMode, ToneMap, View, ViewMode};
use super::stage::{Class, GroundPlane, Inst, Lamp, LayerTextures, Mat, Resources, SceneHit, Stage, Surf, Weights};
use super::texture::{Encoder, floor};
use crate::rt_core::raster::Surface;

const TILE: i32 = 64;
const NONE: u32 = u32::MAX;

/// Sample positions in 1/256 pixel.
const ONE: [[i32; 2]; 1] = [[128, 128]];
const FOUR: [[i32; 2]; 4] = [[96, 32], [224, 96], [32, 160], [160, 224]];
const EIGHT: [[i32; 2]; 8] = [[144, 80], [112, 176], [208, 144], [80, 48], [48, 208], [16, 112], [176, 240], [240, 16]];

/// A triangle on the screen.
#[derive(Clone, Copy)]
struct Tri {
    x: [i32; 3],
    y: [i32; 3],
    /// Depth at the first corner, and its change for one pixel.
    z0: f32,
    zx: f32,
    zy: f32,
    zmin: f32,
    zmax: f32,
    id: u32,
}

/// All objects in homogeneous pixel coordinates.
struct Clip {
    verts: Vec<Vec<Vec4>>,
    /// The number of the first triangle of each object.
    first: Vec<u32>,
    near: f32,
}

impl Clip {
    fn new(stage: &Stage, view: &View) -> Clip {
        let m = view.to_pixels();
        let verts = stage
            .insts
            .iter()
            .map(|i| {
                let k = m.mul(&i.world);
                i.mesh.positions.par_iter().with_min_len(4096).map(|p| k.mul_vec4(p.extend(1.0))).collect()
            })
            .collect();
        let mut first = Vec::with_capacity(stage.insts.len());
        let mut n = 0u32;
        for i in &stage.insts {
            first.push(n);
            n = n.saturating_add(i.mesh.triangles.len() as u32);
        }
        Clip { verts, first, near: if view.ortho { 0.5 } else { view.near } }
    }

    fn find(&self, id: u32) -> (usize, u32) {
        let i = self.first.partition_point(|f| *f <= id) - 1;
        (i, id - self.first[i])
    }
}

/// Triangles in the order of the scene, and the triangles of each tile.
struct Bins {
    tris: Vec<Tri>,
    start: Vec<u32>,
    items: Vec<u32>,
    cols: usize,
}

impl Bins {
    fn tile(&self, i: usize) -> &[u32] {
        &self.items[self.start[i] as usize..self.start[i + 1] as usize]
    }
}

const GUARD: f32 = 16_000.0;

fn bin(stage: &Stage, clip: &Clip, w: i32, h: i32, pattern: &[[i32; 2]], shadow: bool, want: impl Fn(&Inst, &Mat) -> bool + Sync) -> Bins {
    let mut pieces = Vec::new();
    for (i, inst) in stage.insts.iter().enumerate() {
        for (k, s) in inst.mesh.slots.iter().enumerate() {
            let mat = &stage.mats[inst.mats[k.min(inst.mats.len() - 1)]];
            if !want(inst, mat) {
                continue;
            }
            // Both sides of glass are visible, and both sides of a thin object make a shadow.
            let cull = !shadow && !mat.m.double_sided && mat.m.transmission == 0.0;
            let mut a = s.start;
            while a < s.start + s.count {
                let b = (a + 4096).min(s.start + s.count);
                pieces.push((i, a, b, cull));
                a = b;
            }
        }
    }
    let lo = pattern.iter().flatten().copied().min().unwrap_or(0);
    let hi = pattern.iter().flatten().copied().max().unwrap_or(255);
    let cols = (w + TILE - 1) / TILE;
    let rows = (h + TILE - 1) / TILE;
    let parts: Vec<(Vec<Tri>, Vec<(u32, u32)>)> = pieces
        .par_iter()
        .map(|&(i, a, b, cull)| {
            let inst = &stage.insts[i];
            let v = &clip.verts[i];
            let (mut tris, mut lists) = (Vec::with_capacity((b - a) as usize), Vec::new());
            for t in a..b {
                let c = inst.mesh.triangles[t as usize].map(|k| v[k as usize]);
                let (fw, fh) = (w as f32, h as f32);
                if c.iter().all(|p| p.x < 0.0)
                    || c.iter().all(|p| p.x > fw * p.w)
                    || c.iter().all(|p| p.y < 0.0)
                    || c.iter().all(|p| p.y > fh * p.w)
                    || c.iter().all(|p| p.w < clip.near)
                {
                    continue;
                }
                let id = clip.first[i] + t;
                let mut add = |c: [Vec4; 3]| {
                    let Some((tri, [x0, y0, x1, y1])) = setup(c, id, cull, inst.mirrored, w, h, lo, hi) else { return };
                    tris.push(tri);
                    for y in y0 / TILE..=y1 / TILE {
                        for x in x0 / TILE..=x1 / TILE {
                            lists.push(((y * cols + x) as u32, tris.len() as u32 - 1));
                        }
                    }
                };
                if c.iter().all(|p| p.w >= clip.near && p.x.abs() <= GUARD * p.w && p.y.abs() <= GUARD * p.w) {
                    add(c);
                } else {
                    let poly = clip_polygon(c, clip.near);
                    for k in 2..poly.len() {
                        add([poly[0], poly[k - 1], poly[k]]);
                    }
                }
            }
            (tris, lists)
        })
        .collect();
    let mut start = vec![0u32; (cols * rows) as usize + 1];
    for (_, l) in &parts {
        l.iter().for_each(|(t, _)| start[*t as usize + 1] += 1);
    }
    for i in 1..start.len() {
        start[i] += start[i - 1];
    }
    let mut items = vec![0u32; start[start.len() - 1] as usize];
    let mut fill = start.clone();
    let mut tris = Vec::with_capacity(parts.iter().map(|p| p.0.len()).sum());
    for (t, l) in parts {
        let base = tris.len() as u32;
        for (tile, k) in l {
            let f = &mut fill[tile as usize];
            items[*f as usize] = base + k;
            *f += 1;
        }
        tris.extend(t);
    }
    Bins { tris, start, items, cols: cols as usize }
}

/// Cuts a triangle at the near plane and far outside of the image.
fn clip_polygon(c: [Vec4; 3], near: f32) -> Vec<Vec4> {
    let mut poly = c.to_vec();
    let planes: [&dyn Fn(Vec4) -> f32; 5] =
        [&|p| p.w - near, &|p| p.x + GUARD * p.w, &|p| GUARD * p.w - p.x, &|p| p.y + GUARD * p.w, &|p| GUARD * p.w - p.y];
    for d in planes {
        let mut out = Vec::with_capacity(poly.len() + 1);
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            let (da, db) = (d(a), d(b));
            if da >= 0.0 {
                out.push(a);
            }
            if (da >= 0.0) != (db >= 0.0) {
                out.push(a.lerp(b, da / (da - db)));
            }
        }
        poly = out;
        if poly.len() < 3 {
            return Vec::new();
        }
    }
    poly
}

#[allow(clippy::too_many_arguments)]
fn setup(c: [Vec4; 3], id: u32, cull: bool, flip: bool, w: i32, h: i32, lo: i32, hi: i32) -> Option<(Tri, [i32; 4])> {
    let p = c.map(|c| vec3(c.x, c.y, c.z) / c.w);
    if p.iter().any(|p| !p.is_finite()) {
        return None;
    }
    let mut x = p.map(|p| floor(p.x * 256.0 + 0.5) as i32);
    let mut y = p.map(|p| floor(p.y * 256.0 + 0.5) as i32);
    let mut z = p.map(|p| p.z);
    let area = (x[1] - x[0]) as i64 * (y[2] - y[0]) as i64 - (x[2] - x[0]) as i64 * (y[1] - y[0]) as i64;
    // Y points down on the screen, so a counterclockwise triangle has a negative area.
    if area == 0 || (cull && (area < 0) == flip) {
        return None;
    }
    if area < 0 {
        x.swap(1, 2);
        y.swap(1, 2);
        z.swap(1, 2);
    }
    let min = |v: &[i32; 3]| v[0].min(v[1]).min(v[2]);
    let max = |v: &[i32; 3]| v[0].max(v[1]).max(v[2]);
    // Pixels with a sample inside the box of the triangle.
    let x0 = ((min(&x) - hi + 255) >> 8).max(0);
    let y0 = ((min(&y) - hi + 255) >> 8).max(0);
    let x1 = ((max(&x) - lo) >> 8).min(w - 1);
    let y1 = ((max(&y) - lo) >> 8).min(h - 1);
    if x0 > x1 || y0 > y1 {
        return None;
    }
    let k = 256.0 / area.unsigned_abs() as f32;
    let (dx1, dy1, dx2, dy2) = ((x[1] - x[0]) as f32, (y[1] - y[0]) as f32, (x[2] - x[0]) as f32, (y[2] - y[0]) as f32);
    let (dz1, dz2) = (z[1] - z[0], z[2] - z[0]);
    let tri = Tri {
        x,
        y,
        z0: z[0],
        zx: (dz1 * dy2 - dz2 * dy1) * k,
        zy: (dz2 * dx1 - dz1 * dx2) * k,
        zmin: z[0].min(z[1]).min(z[2]),
        zmax: z[0].max(z[1]).max(z[2]),
        id,
    };
    Some((tri, [x0, y0, x1, y1]))
}

/// Calls `f(pixel index, sample depths, inside bits)` for each pixel of a tile that the
/// triangle can touch.
#[inline(always)]
fn walk<const S: usize>(t: &Tri, tx: i32, ty: i32, pattern: &[[i32; 2]; S], mut f: impl FnMut(usize, &[f32; S], &[bool; S])) {
    let (ox, oy) = (tx * TILE * 256, ty * TILE * 256);
    let (x, y) = (t.x.map(|v| v - ox), t.y.map(|v| v - oy));
    let min = |v: &[i32; 3]| v[0].min(v[1]).min(v[2]);
    let max = |v: &[i32; 3]| v[0].max(v[1]).max(v[2]);
    let (px0, px1) = ((min(&x) >> 8).max(0), (max(&x) >> 8).min(TILE - 1));
    let (py0, py1) = ((min(&y) >> 8).max(0), (max(&y) >> 8).min(TILE - 1));
    let (mut a, mut b, mut c) = ([0i64; 3], [0i64; 3], [0i64; 3]);
    for i in 0..3 {
        let j = (i + 1) % 3;
        a[i] = (y[i] - y[j]) as i64;
        b[i] = (x[j] - x[i]) as i64;
        // A sample exactly on an edge belongs to only one of the two triangles.
        let own = a[i] > 0 || (a[i] == 0 && b[i] > 0);
        c[i] = -(a[i] * x[i] as i64 + b[i] * y[i] as i64) - !own as i64;
    }
    let small = (0..3).all(|i| a[i].abs() + b[i].abs() < 1 << 19);
    let zs: [f32; S] = std::array::from_fn(|s| (pattern[s][0] as f32 * t.zx + pattern[s][1] as f32 * t.zy) / 256.0);
    let (vx, vy) = (x[0] as f32 / 256.0, y[0] as f32 / 256.0);
    for by in (py0 >> 3)..=(py1 >> 3) {
        'block: for bx in (px0 >> 3)..=(px1 >> 3) {
            let (cx, cy) = ((bx * 2048) as i64, (by * 2048) as i64);
            let (mut ea, mut eb, mut e0) = ([0i64; 3], [0i64; 3], [0i64; 3]);
            for i in 0..3 {
                let e = a[i] * cx + b[i] * cy + c[i];
                if e + (a[i].max(0) + b[i].max(0)) * 2048 < 0 {
                    continue 'block;
                }
                // An edge that does not cross the block needs no test in the block.
                if e + (a[i].min(0) + b[i].min(0)) * 2048 < 0 {
                    (ea[i], eb[i], e0[i]) = (a[i], b[i], e);
                }
            }
            let (x0, x1) = (px0.max(bx * 8), px1.min(bx * 8 + 7));
            for py in py0.max(by * 8)..=py1.min(by * 8 + 7) {
                let (lx, ly) = ((x0 - bx * 8) as i64 * 256, (py - by * 8) as i64 * 256);
                let row = (py * TILE) as usize;
                let zr = t.z0 + (py as f32 - vy) * t.zy;
                if small {
                    let offs: [[i32; S]; 3] =
                        std::array::from_fn(|i| std::array::from_fn(|s| (ea[i] * pattern[s][0] as i64 + eb[i] * pattern[s][1] as i64) as i32));
                    let mut e: [i32; 3] = std::array::from_fn(|i| (e0[i] + ea[i] * lx + eb[i] * ly) as i32);
                    let step: [i32; 3] = std::array::from_fn(|i| (ea[i] * 256) as i32);
                    for px in x0..=x1 {
                        let zc = zr + (px as f32 - vx) * t.zx;
                        let mut inside = [false; S];
                        let mut z = [0.0f32; S];
                        for s in 0..S {
                            inside[s] = ((e[0] + offs[0][s]) | (e[1] + offs[1][s]) | (e[2] + offs[2][s])) >= 0;
                            let v = zc + zs[s];
                            let v = if v > t.zmin { v } else { t.zmin };
                            z[s] = if v < t.zmax { v } else { t.zmax };
                        }
                        f(row + px as usize, &z, &inside);
                        for i in 0..3 {
                            e[i] = e[i].wrapping_add(step[i]);
                        }
                    }
                } else {
                    for px in x0..=x1 {
                        let zc = zr + (px as f32 - vx) * t.zx;
                        let mut inside = [false; S];
                        let mut z = [0.0f32; S];
                        for s in 0..S {
                            let (sx, sy) = ((px - bx * 8) as i64 * 256 + pattern[s][0] as i64, ly + pattern[s][1] as i64);
                            inside[s] = (0..3).all(|i| e0[i] + ea[i] * sx + eb[i] * sy >= 0);
                            z[s] = (zc + zs[s]).max(t.zmin).min(t.zmax);
                        }
                        f(row + px as usize, &z, &inside);
                    }
                }
            }
        }
    }
}

fn draw<const S: usize>(t: &Tri, tx: i32, ty: i32, pattern: &[[i32; 2]; S], z: &mut [[f32; S]], id: &mut [[u32; S]]) {
    walk(t, tx, ty, pattern, |i, zs, inside| {
        let (zb, ib) = (&mut z[i], &mut id[i]);
        for s in 0..S {
            let pass = inside[s] & (zs[s] > zb[s]);
            zb[s] = if pass { zs[s] } else { zb[s] };
            ib[s] = if pass { t.id } else { ib[s] };
        }
    });
}

/// The distance along the view axis for each pixel, with one sample. Empty pixels are infinite.
pub fn depth_image(stage: &Stage, view: &View, shadow: bool) -> Vec<f32> {
    let clip = Clip::new(stage, view);
    let (w, h) = (view.w as i32, view.h as i32);
    let bins = bin(stage, &clip, w, h, &ONE, shadow, |i, m| if shadow { i.cast_shadow && !m.m.is_see_through() } else { m.class() == Class::Opaque });
    let tiles: Vec<Vec<f32>> = (0..bins.start.len() - 1)
        .into_par_iter()
        .map(|i| {
            if bins.tile(i).is_empty() {
                return Vec::new();
            }
            let (tx, ty) = ((i % bins.cols) as i32, (i / bins.cols) as i32);
            let mut z = vec![[0.0f32; 1]; (TILE * TILE) as usize];
            for &t in bins.tile(i) {
                walk(&bins.tris[t as usize], tx, ty, &ONE, |k, zs, inside| {
                    if inside[0] && zs[0] > z[k][0] {
                        z[k][0] = zs[0];
                    }
                });
            }
            z.into_iter().map(|z| view_depth(view, z[0])).collect()
        })
        .collect();
    let mut out = vec![f32::INFINITY; (w * h) as usize];
    out.par_chunks_mut((w * TILE) as usize).enumerate().for_each(|(ty, rows)| {
        for (k, row) in rows.chunks_mut(w as usize).enumerate() {
            for tx in 0..bins.cols {
                let t = &tiles[ty * bins.cols + tx];
                if !t.is_empty() {
                    let x0 = tx * TILE as usize;
                    let n = (w as usize - x0).min(TILE as usize);
                    row[x0..x0 + n].copy_from_slice(&t[k * TILE as usize..k * TILE as usize + n]);
                }
            }
        }
    });
    out
}

#[inline(always)]
fn view_depth(view: &View, z: f32) -> f32 {
    if z <= 0.0 {
        f32::INFINITY
    } else if view.ortho {
        view.far - z * (view.far - view.near)
    } else {
        view.near / z
    }
}

#[inline(always)]
fn depth_z(view: &View, d: f32) -> f32 {
    if view.ortho { (view.far - d) / (view.far - view.near) } else { view.near / d.max(view.near) }
}

// ---- Shadows ------------------------------------------------------------------------------

/// Depth from a light, with the smallest and the largest value of each 8 by 8 block.
struct ShadowMap {
    view: View,
    z: Vec<f32>,
    blocks: Vec<[f32; 2]>,
    /// Filter radius in pixels of the map.
    radius: f32,
}

impl ShadowMap {
    fn new(stage: &Stage, view: View, radius: f32) -> ShadowMap {
        let z = depth_image(stage, &view, true);
        let (n, b) = (view.w as usize, (view.w as usize).div_ceil(8));
        let blocks = (0..b * b)
            .into_par_iter()
            .map(|i| {
                let (bx, by) = (i % b * 8, i / b * 8);
                let mut r = [f32::INFINITY, 0.0f32];
                for y in by..(by + 8).min(n) {
                    for v in &z[y * n + bx..y * n + (bx + 8).min(n)] {
                        r = [r[0].min(*v), r[1].max(*v)];
                    }
                }
                r
            })
            .collect();
        ShadowMap { view, z, blocks, radius }
    }

    /// The lit part at a point. `None` if the map does not cover the point.
    fn lit(&self, p: Vec3, n: Vec3, l: Vec3) -> Option<f32> {
        let texel = self.view.pixel_size(p);
        let slope = (1.0 - n.dot(l).powi(2)).max(0.0).sqrt();
        // The filter reads neighbor pixels, which are nearer to the light on a slope.
        let p = p + n * (texel * (0.5 + (self.radius + 1.0) * slope));
        let (q, d) = self.view.project(p)?;
        let size = self.view.w as f32;
        if !(q.x >= 0.0 && q.y >= 0.0 && q.x < size && q.y < size) {
            return None;
        }
        let d = d - texel * 0.5;
        let r = self.radius;
        let last = self.view.w as i32 - 1;
        let x0 = (floor(q.x - 0.5 - r) as i32 + 1).max(0);
        let x1 = (floor(q.x - 0.5 + r) as i32).min(last);
        let y0 = (floor(q.y - 0.5 - r) as i32 + 1).max(0);
        let y1 = (floor(q.y - 0.5 + r) as i32).min(last);
        let b = (self.view.w as usize).div_ceil(8);
        let (mut near, mut far) = (f32::INFINITY, 0.0f32);
        for y in y0 / 8..=y1 / 8 {
            for x in x0 / 8..=x1 / 8 {
                let v = self.blocks[y as usize * b + x as usize];
                near = near.min(v[0]);
                far = far.max(v[1]);
            }
        }
        if d <= near {
            return Some(1.0);
        }
        if d > far {
            return Some(0.0);
        }
        let (mut sum, mut lit) = (0.0f32, 0.0f32);
        for y in y0..=y1 {
            let wy = r - (y as f32 + 0.5 - q.y).abs();
            let row = &self.z[y as usize * self.view.w as usize + x0 as usize..=y as usize * self.view.w as usize + x1 as usize];
            for (k, z) in row.iter().enumerate() {
                let w = (r - ((x0 + k as i32) as f32 + 0.5 - q.x).abs()) * wy;
                sum += w;
                lit += if d <= *z { w } else { 0.0 };
            }
        }
        Some(if sum > 0.0 { lit / sum } else { 1.0 })
    }
}

/// Shadow maps of one lamp: one map, or six for a point light.
struct LampShadow {
    maps: Vec<ShadowMap>,
    /// Smooth lets glass and other layered objects make a weaker shadow by rays.
    layered: bool,
}

fn light_view(eye: Vec3, back: Vec3, size: u32, half: Vec2, near: f32, far: f32, ortho: bool) -> View {
    let (right, up) = back.basis();
    // `basis` returns two axes at right angles. The third axis needs the correct side.
    let up = if right.cross(up).dot(back) < 0.0 { -up } else { up };
    let proj = if ortho { Mat4::orthographic_reversed(half.x, half.y, near, far) } else { Mat4::perspective_reversed(half.y, half.x / half.y, near) };
    View {
        w: size,
        h: size,
        eye,
        right,
        up,
        back,
        ortho,
        half,
        near,
        far,
        view_proj: proj.mul(&Mat4::view(eye, right, up, back)),
        distance: 1.0,
        shift: Vec2::ZERO,
    }
}

/// The size of a map for a soft shadow: the filter keeps its radius, so a softer shadow needs
/// larger pixels.
fn map_size(extent: f32, blur: f32) -> (u32, f32) {
    let sharp = extent / 2048.0;
    let texel = (blur / 5.0).max(sharp);
    let n = ((extent / texel) as u32).next_multiple_of(8).clamp(96, 2048);
    (n, if blur > sharp * 2.0 { 3.0 } else { 1.6 })
}

fn lamp_shadow(stage: &Stage, lamp: &Lamp) -> LampShadow {
    let b = &stage.bounds;
    let layered = stage.insts.iter().any(|i| i.cast_shadow && i.mats.iter().any(|m| stage.mats[*m].m.is_see_through()));
    let center = b.center();
    let radius = b.radius().max(1e-6);
    let maps = match lamp.kind {
        LightKind::Directional => {
            let back = -lamp.axis;
            let (r, u) = back.basis();
            let mut e = Aabb::EMPTY;
            for c in b.corners() {
                let v = c - center;
                e.grow(vec3(v.dot(r), v.dot(u), v.dot(back)));
            }
            // A light from the side makes shadows with the length of the scene.
            let half = vec2(e.max.x.max(-e.min.x), e.max.y.max(-e.min.y)) * 1.02 + vec2(radius * 0.02, radius * 0.02);
            let half = Vec2::ONE * half.x.max(half.y);
            let (n, f) = map_size(half.x * 2.0, 2.0 * lamp.size * b.size().max_component() * 0.6);
            vec![ShadowMap::new(stage, light_view(center, back, n, half, -radius * 1.1, radius * 1.1, true), f)]
        }
        LightKind::Spot { outer, .. } => {
            let t = (outer.min(80.0) + 2.0).to_radians().tan();
            let d = (center - lamp.pos).length().max(radius * 0.1);
            let (n, f) = map_size(2.0 * t, 2.0 * lamp.size / d * 0.4);
            vec![ShadowMap::new(stage, light_view(lamp.pos, -lamp.axis, n, vec2(t, t), radius * 1e-3, f32::INFINITY, false), f)]
        }
        LightKind::Area { .. } => {
            let t = 75f32.to_radians().tan();
            let d = (center - lamp.pos).length().max(radius * 0.1);
            let (n, f) = map_size(2.0 * t, 2.0 * lamp.size / d * 0.4);
            vec![ShadowMap::new(stage, light_view(lamp.pos, -lamp.axis, n, vec2(t, t), radius * 1e-3, f32::INFINITY, false), f)]
        }
        LightKind::Point => {
            let d = (center - lamp.pos).length().max(radius * 0.1);
            let (n, f) = map_size(2.0, 2.0 * lamp.size / d * 0.4);
            let n = n.min(1024);
            [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z]
                .into_iter()
                .map(|back| ShadowMap::new(stage, light_view(lamp.pos, back, n, vec2(1.03, 1.03), radius * 1e-3, f32::INFINITY, false), f))
                .collect()
        }
        LightKind::Ambient => Vec::new(),
    };
    LampShadow { maps, layered }
}

struct Shadows {
    mode: ShadowMode,
    maps: Vec<Option<LampShadow>>,
}

impl Shadows {
    fn new(stage: &Stage, mode: ShadowMode) -> Shadows {
        let maps =
            stage.lamps.iter().map(|l| (mode == ShadowMode::Map && l.shadow && !stage.bounds.is_empty()).then(|| lamp_shadow(stage, l))).collect();
        Shadows { mode, maps }
    }

    /// The part of the light of a lamp that arrives. `seed` turns the pattern of soft rays.
    fn visible(&self, stage: &Stage, i: usize, p: Vec3, n: Vec3, l: Vec3, seed: u32) -> Vec3 {
        let lamp = &stage.lamps[i];
        if !lamp.shadow {
            return Vec3::ONE;
        }
        let start = p + n * (stage.bounds.radius() * 2e-5 + p.max_abs() * 2e-6);
        match self.mode {
            ShadowMode::Off => Vec3::ONE,
            ShadowMode::Map => {
                let Some(s) = &self.maps[i] else { return Vec3::ONE };
                let map = match s.maps.len() {
                    6 => {
                        let d = p - lamp.pos;
                        let (x, y, z) = (d.x.abs(), d.y.abs(), d.z.abs());
                        let k = if x >= y && x >= z {
                            if d.x > 0.0 { 1 } else { 0 }
                        } else if y >= z {
                            if d.y > 0.0 { 3 } else { 2 }
                        } else if d.z > 0.0 {
                            5
                        } else {
                            4
                        };
                        &s.maps[k]
                    }
                    0 => return Vec3::ONE,
                    _ => &s.maps[0],
                };
                let mut v = Vec3::splat(map.lit(p, n, l).unwrap_or(1.0));
                if s.layered && v.x > 0.0 {
                    v = v * self.layered(stage, lamp, start, l);
                }
                v
            }
            ShadowMode::Ray => {
                let count = if lamp.size > 0.0 { 16 } else { 1 };
                let (t, b) = l.basis();
                let turn = hash(seed) * 2.0 * PI;
                let mut sum = Vec3::ZERO;
                for k in 0..count {
                    let (u1, u2) = hammersley(k, count);
                    let (s, c) = (u2 * 2.0 * PI + turn).sin_cos();
                    let r = u1.sqrt();
                    let (dir, far) = match lamp.kind {
                        LightKind::Directional => (l + (t * c + b * s) * (r * lamp.size), f32::INFINITY),
                        LightKind::Area { .. } => (lamp.pos + lamp.u * (u1 * 2.0 - 1.0) + lamp.v * (u2 * 2.0 - 1.0) - start, 0.9999),
                        _ => (lamp.pos + (t * c + b * s) * (r * lamp.size) - start, 0.9999),
                    };
                    sum += stage.shadow_ray(&Ray { origin: start, dir }, 0.0, far);
                }
                sum / count as f32
            }
        }
    }

    /// The light that glass and other layered objects let through.
    fn layered(&self, stage: &Stage, lamp: &Lamp, p: Vec3, l: Vec3) -> Vec3 {
        let (dir, far) = if lamp.kind == LightKind::Directional { (l, f32::INFINITY) } else { (lamp.pos - p, 0.9999) };
        let ray = Ray { origin: p, dir };
        let mut light = Vec3::ONE;
        stage.trace(&ray, 0.0, far, |h| {
            let inst = &stage.insts[h.inst as usize];
            let mat = &stage.mats[inst.mat_of(h.tri)];
            if inst.cast_shadow && mat.m.is_see_through() {
                light = light * stage.pass(inst, mat, h.tri, Weights::point(h.u, h.v), dir);
            }
            false
        });
        light
    }
}

/// An even random number for a number, from 0 to 1.
#[inline(always)]
pub fn hash(mut x: u32) -> f32 {
    x = (x ^ 61) ^ (x >> 16);
    x = x.wrapping_mul(9);
    x ^= x >> 4;
    x = x.wrapping_mul(0x27d4_eb2d);
    x ^= x >> 15;
    x as f32 * (1.0 / 4_294_967_296.0)
}

// ---- Ambient occlusion --------------------------------------------------------------------

/// The open part of the half sphere, at half of the image size.
struct Occlusion {
    w: i32,
    h: i32,
    ao: Vec<f32>,
    depth: Vec<f32>,
}

impl Occlusion {
    /// Searches the horizon in the depth image (Jimenez et al. 2016).
    fn new(stage: &Stage, view: &View, radius: f32) -> Occlusion {
        let mut half = *view;
        half.w = view.w.div_ceil(2);
        half.h = view.h.div_ceil(2);
        let mut depth = depth_image(stage, &half, false);
        let (w, h) = (half.w as i32, half.h as i32);
        if let Some(g) = &stage.ground {
            depth.par_chunks_mut(w as usize).enumerate().for_each(|(y, row)| {
                for (x, d) in row.iter_mut().enumerate() {
                    if let Some((_, t)) = ground_point(g, &half, x as f32 + 0.5, y as f32 + 0.5) {
                        *d = d.min(t);
                    }
                }
            });
        }
        let at = |x: i32, y: i32, d: f32| {
            let r = half.ray(x as f32 + 0.5, y as f32 + 0.5);
            r.at(if half.ortho { d - half.near } else { d })
        };
        // The open part of each pixel, and the direction of its surface.
        let raw: Vec<(f32, Vec3)> = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let d = depth[i as usize];
                if d == f32::INFINITY {
                    return (1.0, Vec3::ZERO);
                }
                let p = at(x, y, d);
                let flat = stage.ground.as_ref().and_then(|g| ground_point(g, &half, x as f32 + 0.5, y as f32 + 0.5)).is_some_and(|(_, t)| t <= d);
                let (low, high) = (stage.bounds.min, stage.bounds.max);
                let nearest = vec3(p.x.clamp(low.x, high.x), p.y.clamp(low.y, high.y), p.z.clamp(low.z, high.z));
                if flat && (p - nearest).length() >= radius {
                    // Nothing can hide the sky above this part of the ground.
                    return (1.0, Vec3::Y);
                }
                let get = |x: i32, y: i32| if x < 0 || y < 0 || x >= w || y >= h { f32::INFINITY } else { depth[(y * w + x) as usize] };
                // The difference to the nearer neighbor stays on the same surface.
                let edge = |dx: i32, dy: i32| {
                    let (a, b) = (get(x - dx, y - dy), get(x + dx, y + dy));
                    if (a - d).abs() < (b - d).abs() {
                        p - at(x - dx, y - dy, a)
                    } else if b < f32::INFINITY {
                        at(x + dx, y + dy, b) - p
                    } else {
                        Vec3::ZERO
                    }
                };
                let (ex, ey) = (edge(1, 0), edge(0, 1));
                let v = view.to_eye(p);
                let n = if flat { Vec3::Y } else { ey.cross(ex).normalized_or(v) };
                let n = if n.dot(v) < 0.0 { -n } else { n };
                let reach = (radius / half.pixel_size(p)).min(w.max(h) as f32 * 0.25);
                if reach < 1.5 {
                    return (1.0, n);
                }
                let noise = ((x & 3) * 4 + ((y & 3) ^ (x & 3))) as f32 / 16.0;
                let shift = (((x & 1) * 2 + (y & 1)) as f32 + 0.5) / 4.0;
                // The open part, and the same sum for a surface without anything above it. Four directions are not enough for
                // the exact sum, but the ratio is exactly 1 on a free surface.
                let (mut open, mut free) = (0.0, 0.0);
                const SLICES: i32 = 4;
                const STEPS: i32 = 6;
                for s in 0..SLICES {
                    let phi = (s as f32 + noise) / SLICES as f32 * PI;
                    let (sin, cos) = phi.sin_cos();
                    // The direction on the screen, and the same direction in the scene.
                    let dir = view.right * cos - view.up * sin;
                    let ortho = dir - v * dir.dot(v);
                    let axis = ortho.cross(v).normalized();
                    let proj = n - axis * n.dot(axis);
                    let len = proj.length();
                    if len < 1e-4 {
                        continue;
                    }
                    let gamma = (proj.dot(v) / len).clamp(-1.0, 1.0).acos() * if proj.dot(ortho) < 0.0 { -1.0 } else { 1.0 };
                    let mut part = 0.0;
                    for side in [-1.0f32, 1.0] {
                        let low = (gamma + side * PI * 0.5).cos();
                        let mut horizon = low;
                        for k in 0..STEPS {
                            let f = (k as f32 + shift) / STEPS as f32;
                            let q = f * f * reach + 1.0;
                            let (sx, sy) = (x as f32 + 0.5 + cos * q * side, y as f32 + 0.5 + sin * q * side);
                            let (sx, sy) = (floor(sx) as i32, floor(sy) as i32);
                            let sd = get(sx, sy);
                            if sd == f32::INFINITY {
                                continue;
                            }
                            let to = at(sx, sy, sd) - p;
                            let l2 = to.length_squared();
                            // A pixel is not exactly in the direction of the search. So a point of the same flat surface
                            // can seem to hide a part of the sky. Only points above the surface count.
                            if to.dot(n) <= 0.02 * l2.sqrt() {
                                continue;
                            }
                            let fade = (1.0 - l2 / (radius * radius)).clamp(0.0, 1.0);
                            let c = to.dot(v) / l2.sqrt();
                            horizon = horizon.max(low + (c - low) * fade);
                        }
                        let a = side * horizon.clamp(-1.0, 1.0).acos();
                        let a = gamma + (a - gamma).clamp(-PI * 0.5, PI * 0.5);
                        part += (gamma.cos() + 2.0 * a * gamma.sin() - (2.0 * a - gamma).cos()) * 0.25;
                    }
                    open += part * len;
                    free += (gamma.cos() + gamma * gamma.sin()) * len;
                }
                (if free > 1e-4 { (open / free).clamp(0.0, 1.0) } else { 1.0 }, n)
            })
            .collect();
        let (raw, normals): (Vec<f32>, Vec<Vec3>) = raw.into_iter().unzip();
        // Remove the pattern of 4 by 4 pixels, but not over an edge. Points near the plane of a surface belong to it, also
        // if the plane goes away from the viewer and the depth changes fast.
        let blur = |src: &[f32], dx: i32, dy: i32| -> Vec<f32> {
            (0..w * h)
                .into_par_iter()
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    let d = depth[i as usize];
                    if d == f32::INFINITY {
                        return 1.0;
                    }
                    let (p, n) = (at(x, y, d), normals[i as usize]);
                    let (mut s, mut k) = (0.0, 0.0);
                    for o in -2..=2 {
                        let (a, b) = (x + dx * o, y + dy * o);
                        if a < 0 || b < 0 || a >= w || b >= h {
                            continue;
                        }
                        let j = (b * w + a) as usize;
                        if depth[j] == f32::INFINITY {
                            continue;
                        }
                        let g = if o.abs() == 2 { 0.5 } else { 1.0 };
                        let e = g * (1.0 - (at(a, b, depth[j]) - p).dot(n).abs() / (d.abs() * 0.002 + radius * 0.3)).max(0.0);
                        if e > 0.0 {
                            s += src[j] * e;
                            k += e;
                        }
                    }
                    if k > 0.0 { s / k } else { src[i as usize] }
                })
                .collect()
        };
        let ao = [(1, 0), (0, 1), (2, 0), (0, 2)].into_iter().fold(raw, |ao, (dx, dy)| blur(&ao, dx, dy));
        Occlusion { w, h, ao, depth }
    }

    #[inline]
    fn at(&self, x: f32, y: f32, d: f32) -> f32 {
        let (x, y) = (x * 0.5 - 0.5, y * 0.5 - 0.5);
        let (fx, fy) = (floor(x), floor(y));
        let (tx, ty) = (x - fx, y - fy);
        let (mut s, mut k) = (0.0, 0.0);
        for (dx, dy, w) in [(0, 0, (1.0 - tx) * (1.0 - ty)), (1, 0, tx * (1.0 - ty)), (0, 1, (1.0 - tx) * ty), (1, 1, tx * ty)] {
            let i = ((fy as i32 + dy).clamp(0, self.h - 1) * self.w + (fx as i32 + dx).clamp(0, self.w - 1)) as usize;
            let e = (w + 0.01) / (0.001 * d + (self.depth[i] - d).abs());
            if e > 0.0 {
                s += self.ao[i] * e;
                k += e;
            }
        }
        if k > 0.0 { s / k } else { 1.0 }
    }
}

/// The point of the ground that a pixel sees, and its depth.
fn ground_point(g: &GroundPlane, view: &View, x: f32, y: f32) -> Option<(Vec3, f32)> {
    let r = view.ray(x, y);
    // From below, the ground is not visible.
    if r.dir.y >= -1e-6 || r.origin.y <= g.y {
        return None;
    }
    let t = (g.y - r.origin.y) / r.dir.y;
    (t.is_finite() && t > 0.0).then(|| (r.at(t), if view.ortho { t + view.near } else { t }))
}

// ---- Tone mapping -------------------------------------------------------------------------

/// Moves linear light into the range from 0 to 1.
pub fn tone_map(c: Vec3, mode: ToneMap) -> Vec3 {
    match mode {
        ToneMap::None => c,
        ToneMap::Neutral => {
            let x = c.min_component();
            let c = c - Vec3::splat(if x < 0.08 { x - 6.25 * x * x } else { 0.04 });
            let peak = c.max_component();
            let start = 0.8 - 0.04;
            if peak < start {
                return c;
            }
            let d = 1.0 - start;
            let new = 1.0 - d * d / (peak + d - start);
            let g = 1.0 - 1.0 / (0.15 * (peak - new) + 1.0);
            (c * (new / peak)).lerp(Vec3::splat(new), g)
        }
        ToneMap::Filmic => {
            let f = |x: f32| ((x * (0.15 * x + 0.05) + 0.004) / (x * (0.15 * x + 0.5) + 0.06)) - 0.02 / 0.3;
            let w = 1.0 / f(11.2);
            vec3(f(c.x * 2.0) * w, f(c.y * 2.0) * w, f(c.z * 2.0) * w)
        }
        ToneMap::Aces => {
            let c = c / 0.6;
            let a = vec3(
                0.59719 * c.x + 0.35458 * c.y + 0.04823 * c.z,
                0.076 * c.x + 0.90834 * c.y + 0.01566 * c.z,
                0.0284 * c.x + 0.13383 * c.y + 0.83777 * c.z,
            );
            let f = |v: f32| (v * (v + 0.024_578_6) - 0.000_090_537) / (v * (0.983_729 * v + 0.432_951) + 0.238_081);
            let a = vec3(f(a.x), f(a.y), f(a.z));
            vec3(
                1.60475 * a.x - 0.53108 * a.y - 0.07367 * a.z,
                -0.10208 * a.x + 1.10813 * a.y - 0.00605 * a.z,
                -0.00327 * a.x - 0.07276 * a.y + 1.07602 * a.z,
            )
        }
    }
}

// ---- Picture ------------------------------------------------------------------------------

/// A part of a transparent surface in one pixel.
#[derive(Clone, Copy)]
struct Piece {
    pixel: u16,
    mask: u8,
    z: f32,
    id: u32,
}

/// The weights of the corners at a pixel position, exact for perspective, also for triangles
/// that cross the near plane.
#[inline]
fn weights(c: [Vec4; 3], x: f32, y: f32) -> Weights {
    let p = c.map(|v| (v.x - x * v.w, v.y - y * v.w, v.w));
    let l = |a: (f32, f32, f32), b: (f32, f32, f32)| (a.0 * b.1 - a.1 * b.0, a.1 * b.2 - a.2 * b.1, a.2 * b.0 - a.0 * b.2);
    let (e0, e1, e2) = (l(p[1], p[2]), l(p[2], p[0]), l(p[0], p[1]));
    let s = e0.0 + e1.0 + e2.0;
    let k = if s != 0.0 { 1.0 / s } else { 0.0 };
    let b = vec3(e0.0, e1.0, e2.0) * k;
    let (dx, dy) = (vec3(e0.1, e1.1, e2.1), vec3(e0.2, e1.2, e2.2));
    let (sx, sy) = (dx.x + dx.y + dx.z, dy.x + dy.y + dy.z);
    Weights { b, dx: (dx - b * sx) * k, dy: (dy - b * sy) * k }
}

struct Renderer<'a> {
    stage: Stage<'a>,
    view: View,
    clip: Clip,
    shadows: Shadows,
    occlusion: Option<Occlusion>,
    set: RenderSettings,
    exposure: f32,
    backdrop: Backdrop,
}

impl Renderer<'_> {
    /// Light from a surface point to the viewer, and the light that goes through.
    fn shade(&self, inst: &Inst, tri: u32, w: &Weights, to_eye: Vec3, ao: f32, seed: u32) -> (Vec3, Vec3) {
        let mat = &self.stage.mats[inst.mat_of(tri)];
        let f = self.stage.frag(inst, mat, tri, w, to_eye);
        let s = self.stage.surface(mat, &f, to_eye);
        self.light(&s, ao, seed)
    }

    fn light(&self, s: &Surf, ao: f32, seed: u32) -> (Vec3, Vec3) {
        if s.alpha <= 0.0 {
            return (Vec3::ZERO, Vec3::ONE);
        }
        if s.unlit {
            return (s.r.base * s.alpha, Vec3::splat(1.0 - s.alpha));
        }
        let lobes = Lobes::new(&s.r, self.stage.table);
        let mut c = self.stage.direct_light(s, &lobes, |i, _, l| self.shadows.visible(&self.stage, i, s.p, s.ng, l, seed));
        c += self.stage.ambient_light(s, &lobes, ao * s.occlusion);
        c += s.emissive;
        let mut through = Vec3::splat(1.0 - s.alpha);
        if s.transmission > 0.0 {
            let b = s.r.base;
            let tint = if s.thin { b } else { vec3(b.x.sqrt(), b.y.sqrt(), b.z.sqrt()) };
            through += tint * (s.alpha * s.transmission * lobes.below * lobes.base_weight);
        }
        (c * s.alpha, through)
    }

    /// The light of the object that a ray hits, for reflections.
    fn shade_ray(&self, ray: &Ray, seed: u32) -> Option<(Vec3, Vec3)> {
        let h: SceneHit = self.stage.trace(ray, 0.0, f32::INFINITY, |_| true)?;
        let inst = &self.stage.insts[h.inst as usize];
        Some(self.shade(inst, h.tri, &Weights::point(h.u, h.v), -ray.dir.normalized(), 1.0, seed))
    }

    /// Shadow and reflection on the ground: color with alpha applied, and the light through it.
    fn ground(&self, g: &GroundPlane, x: f32, y: f32, seed: u32) -> Option<(f32, Vec3, Vec3)> {
        let (p, d) = ground_point(g, &self.view, x, y)?;
        let n = Vec3::Y;
        let (mut all, mut lit) = (0.0f32, 0.0f32);
        if g.shadow > 0.0 {
            for (i, lamp) in self.stage.lamps.iter().enumerate() {
                let (l, e) = match lamp.kind {
                    LightKind::Area { .. } => {
                        let to = lamp.pos - p;
                        let d2 = to.length_squared();
                        let l = to.normalized();
                        (l, lamp.color.luminance() * lamp.area() * (-l.dot(lamp.axis)).max(0.0) / d2.max(1e-6))
                    }
                    _ => match lamp.arrive(p) {
                        Some(a) => (a.l, a.e.luminance()),
                        None => continue,
                    },
                };
                let e = e * l.y.max(0.0);
                if e > 0.0 {
                    all += e;
                    lit += e * self.shadows.visible(&self.stage, i, p, n, l, seed).luminance();
                }
            }
            let mut e = self.stage.ambient.luminance();
            if !self.stage.env.black {
                e += self.stage.env.diffuse(self.stage.env_rotation.to_env(n)).luminance() * self.stage.env_scale;
            }
            let ao = self.occlusion.as_ref().map_or(1.0, |o| 1.0 + (o.at(x, y, d) - 1.0) * self.set.occlusion);
            all += e * PI;
            lit += e * PI * ao;
        }
        let dark = if all > 1e-6 { ((1.0 - lit / all) * g.shadow).clamp(0.0, 1.0) } else { 0.0 };
        let mut color = Vec3::ZERO;
        let mut through = 1.0 - dark;
        if g.reflection > 0.0 {
            let v = self.view.to_eye(p);
            let start = p + n * (self.stage.bounds.radius() * 1e-5);
            let count = if g.roughness > 0.01 { 8 } else { 1 };
            let turn = hash(seed ^ 0x55aa) * 2.0 * PI;
            let (mut sum, mut cover) = (Vec3::ZERO, 0.0);
            for k in 0..count {
                let (u1, u2) = hammersley(k, count);
                let a = g.roughness * g.roughness;
                let t = a * (u1 / (1.0 - u1).max(1e-3)).sqrt();
                let (s, c) = (u2 * 2.0 * PI + turn).sin_cos();
                let h = if count == 1 { n } else { vec3(t * c, 1.0, t * s).normalized() };
                let dir = h * (2.0 * v.dot(h)) - v;
                if dir.y > 1e-4
                    && let Some((c, thr)) = self.shade_ray(&Ray { origin: start, dir }, seed)
                {
                    sum += c;
                    cover += 1.0 - thr.average();
                }
            }
            let k = g.reflection / count as f32;
            color = sum * k;
            through *= 1.0 - (cover * k).min(1.0);
        }
        (dark > 0.001 || color != Vec3::ZERO).then(|| (depth_z(&self.view, d), color, Vec3::splat(through)))
    }

    fn tile<const S: usize>(&self, opaque: &Bins, layered: &Bins, i: usize, pattern: &[[i32; 2]; S]) -> Vec<[f32; 4]> {
        let (tx, ty) = ((i % opaque.cols) as i32, (i / opaque.cols) as i32);
        let count = (TILE * TILE) as usize;
        let (x0, y0) = (tx * TILE, ty * TILE);
        let (tw, th) = ((self.view.w as i32 - x0).min(TILE), (self.view.h as i32 - y0).min(TILE));
        let mut out = vec![[0.0f32; 4]; count];
        let mut z = vec![[0.0f32; S]; count];
        let mut id = vec![[NONE; S]; count];
        for &t in opaque.tile(i) {
            draw(&opaque.tris[t as usize], tx, ty, pattern, &mut z, &mut id);
        }
        let mut pieces: Vec<Piece> = Vec::new();
        for &t in layered.tile(i) {
            let t = &layered.tris[t as usize];
            walk(t, tx, ty, pattern, |k, zs, inside| {
                let mut mask = 0u8;
                for s in 0..S {
                    mask |= ((inside[s] & (zs[s] > z[k][s])) as u8) << s;
                }
                // Many layers of glass need memory. The limit is 256 layers on each pixel.
                if mask != 0 && pieces.len() < count * 256 {
                    pieces.push(Piece { pixel: k as u16, mask, z: zs[mask.trailing_zeros() as usize], id: t.id });
                }
            });
        }
        // The nearest surface first. The number of the triangle decides for equal depths.
        pieces.sort_unstable_by(|a, b| a.pixel.cmp(&b.pixel).then(b.z.total_cmp(&a.z)).then(a.id.cmp(&b.id)));
        let empty = opaque.tile(i).is_empty() && pieces.is_empty();
        if empty && self.stage.ground.is_none() && self.backdrop == Backdrop::Transparent {
            return out;
        }
        let exposed = |c: Vec3| tone_map(c * self.exposure, self.set.tone);
        let plain = !matches!(self.set.mode, ViewMode::Shaded | ViewMode::ShadedWireframe);
        let mut next = 0;
        for py in 0..th {
            for px in 0..tw {
                let k = (py * TILE + px) as usize;
                let first = next;
                while next < pieces.len() && pieces[next].pixel as usize == k {
                    next += 1;
                }
                let here = &pieces[first..next];
                let (x, y) = ((x0 + px) as f32, (y0 + py) as f32);
                let seed = (y as u32).wrapping_mul(0x9e37_79b1) ^ (x as u32).wrapping_mul(0x85eb_ca6b);
                let mut color = [Vec3::ZERO; S];
                let mut through = [Vec3::ONE; S];
                // Layers from front to back, then the opaque surface, then the backdrop.
                for p in here {
                    if (0..S).all(|s| p.mask >> s & 1 == 0 || through[s].max_component() < 0.003) {
                        continue;
                    }
                    let (c, t, mask) = self.piece(p, x, y, pattern, seed);
                    for s in 0..S {
                        if mask >> s & 1 == 1 {
                            color[s] += through[s] * c;
                            through[s] = through[s] * t;
                        }
                    }
                }
                let ids = id[k];
                let mut done = [false; S];
                for s in 0..S {
                    if done[s] || ids[s] == NONE {
                        continue;
                    }
                    let (mut mask, best) = (0u32, ids[s]);
                    for (j, d) in done.iter_mut().enumerate().skip(s) {
                        if ids[j] != NONE && !*d && (ids[j] == best || self.same_surface(best, ids[j])) {
                            mask |= 1 << j;
                            *d = true;
                        }
                    }
                    let (sx, sy) = middle(pattern, mask);
                    let c = self.pixel(best, x + sx, y + sy, z[k][s], seed);
                    for j in 0..S {
                        if mask >> j & 1 == 1 {
                            color[j] += through[j] * c;
                            through[j] = Vec3::ZERO;
                        }
                    }
                }
                // The ground is in front of objects below it, and behind all other objects.
                if !plain
                    && let Some(g) = &self.stage.ground
                    && (ids.contains(&NONE))
                    && let Some((gz, c, t)) = self.ground(g, x + 0.5, y + 0.5, seed)
                {
                    for s in 0..S {
                        if ids[s] == NONE && gz > 0.0 {
                            color[s] += through[s] * c;
                            through[s] = through[s] * t;
                        }
                    }
                }
                if self.backdrop != Backdrop::Transparent && through.iter().any(|t| *t != Vec3::ZERO) {
                    let b = match self.backdrop {
                        Backdrop::Color(c) => c / self.exposure,
                        Backdrop::Environment(blur) => {
                            let d = self.view.ray(x + 0.5, y + 0.5).dir.normalized();
                            self.stage.env.background(self.stage.env_rotation.to_env(d), blur) * self.stage.env_scale
                        }
                        Backdrop::Transparent => Vec3::ZERO,
                    };
                    for s in 0..S {
                        color[s] += through[s] * b;
                        through[s] = Vec3::ZERO;
                    }
                }
                let mut sum = [0.0f32; 4];
                for s in 0..S {
                    // Colored glass has a different transparency for each channel, but a layer
                    // has only one alpha. The result is exact in front of white.
                    let t = through[s].min_component();
                    let a = 1.0 - t;
                    if a <= 0.0 {
                        continue;
                    }
                    let c = color[s] + (through[s] - Vec3::splat(t)) / self.exposure;
                    let c = if plain { c } else { exposed(c / a) * a };
                    sum[0] += c.x;
                    sum[1] += c.y;
                    sum[2] += c.z;
                    sum[3] += a;
                }
                out[k] = sum.map(|v| v / S as f32);
            }
        }
        out
    }

    /// True if two triangles belong to the same smooth surface, so one color is enough.
    fn same_surface(&self, a: u32, b: u32) -> bool {
        let ((ia, ta), (ib, tb)) = (self.clip.find(a), self.clip.find(b));
        if ia != ib || self.set.mode != ViewMode::Shaded {
            return false;
        }
        let inst = &self.stage.insts[ia];
        let (va, vb) = (inst.mesh.triangles[ta as usize], inst.mesh.triangles[tb as usize]);
        // Shared vertices mean shared normals and UV coordinates.
        va.iter().any(|i| vb.contains(i)) && inst.mat_of(ta) == inst.mat_of(tb)
    }

    fn corners(&self, id: u32) -> (usize, u32, [Vec4; 3]) {
        let (i, t) = self.clip.find(id);
        (i, t, self.stage.insts[i].mesh.triangles[t as usize].map(|k| self.clip.verts[i][k as usize]))
    }

    fn pixel(&self, id: u32, x: f32, y: f32, z: f32, seed: u32) -> Vec3 {
        let (i, tri, c) = self.corners(id);
        let inst = &self.stage.insts[i];
        let w = weights(c, x, y);
        let p = inst.world.point(inst.mesh.corner_positions(tri).iter().zip([w.b.x, w.b.y, w.b.z]).fold(Vec3::ZERO, |s, (p, k)| s + *p * k));
        let eye = self.view.to_eye(p);
        match self.set.mode {
            ViewMode::Shaded | ViewMode::ShadedWireframe => {
                let ao = self.occlusion.as_ref().map_or(1.0, |o| 1.0 + (o.at(x, y, view_depth(&self.view, z)) - 1.0) * self.set.occlusion);
                let c = self.shade(inst, tri, &w, eye, ao, seed).0;
                if self.set.mode == ViewMode::ShadedWireframe { c.lerp(Vec3::splat(0.02), line(&w) * 0.85) } else { c }
            }
            _ => self.inspect(inst, tri, &w, eye, p),
        }
    }

    /// Colors of the view modes without light. The values are linear, and the output encodes
    /// them, so numbers go through the inverse curve first.
    fn inspect(&self, inst: &Inst, tri: u32, w: &Weights, eye: Vec3, p: Vec3) -> Vec3 {
        let mat = &self.stage.mats[inst.mat_of(tri)];
        let f = self.stage.frag(inst, mat, tri, w, eye);
        let plain = |v: Vec3| vec3(v.x, v.y, v.z).clamp(0.0, 1.0).to_linear();
        match self.set.mode {
            ViewMode::Normals => {
                let n = self.stage.surface(mat, &f, eye).r.n;
                plain(vec3(n.dot(self.view.right), n.dot(self.view.up), n.dot(self.view.back)) * 0.5 + Vec3::splat(0.5))
            }
            ViewMode::Uv => {
                let m = &inst.mesh;
                if !m.has_uvs() {
                    return plain(vec3(0.5, 0.0, 0.5));
                }
                let t = m.triangles[tri as usize];
                let uv = m.uvs[t[0] as usize] * w.b.x + m.uvs[t[1] as usize] * w.b.y + m.uvs[t[2] as usize] * w.b.z;
                let (u, v) = (uv.x - floor(uv.x), uv.y - floor(uv.y));
                let dark = ((floor(uv.x * 16.0) + floor(uv.y * 16.0)) as i64).rem_euclid(2) == 0;
                plain(vec3(u, v, 0.25) * if dark { 0.75 } else { 1.0 })
            }
            _ => {
                let d = (self.view.eye - p).dot(self.view.back);
                let c = (self.view.eye - self.stage.bounds.center()).dot(self.view.back);
                let r = self.stage.bounds.radius().max(1e-6);
                plain(Vec3::splat(1.0 - (d - (c - r)) / (2.0 * r)))
            }
        }
    }

    fn piece<const S: usize>(&self, p: &Piece, x: f32, y: f32, pattern: &[[i32; 2]; S], seed: u32) -> (Vec3, Vec3, u8) {
        let (i, tri, c) = self.corners(p.id);
        let inst = &self.stage.insts[i];
        let mat = &self.stage.mats[inst.mat_of(tri)];
        let (sx, sy) = middle(pattern, p.mask as u32);
        let w = weights(c, x + sx, y + sy);
        let pos = inst.world.point(inst.mesh.corner_positions(tri).iter().zip([w.b.x, w.b.y, w.b.z]).fold(Vec3::ZERO, |s, (p, k)| s + *p * k));
        let eye = self.view.to_eye(pos);
        if self.set.mode == ViewMode::Wireframe {
            let k = line(&w);
            return (Vec3::splat(0.01) * k, Vec3::splat(1.0 - k), p.mask);
        }
        let mut mask = p.mask;
        if mat.m.alpha_mode == AlphaMode::Mask {
            // The test at each sample gives a smooth edge.
            for (s, o) in pattern.iter().enumerate() {
                if mask >> s & 1 == 1 {
                    let w = weights(c, x + o[0] as f32 / 256.0, y + o[1] as f32 / 256.0);
                    if mat.opacity(&self.stage.frag(inst, mat, tri, &w, eye)) < mat.m.alpha_cutoff {
                        mask &= !(1 << s);
                    }
                }
            }
            if mask == 0 {
                return (Vec3::ZERO, Vec3::ONE, 0);
            }
        }
        if !matches!(self.set.mode, ViewMode::Shaded | ViewMode::ShadedWireframe) {
            return (self.inspect(inst, tri, &w, eye, pos), Vec3::ZERO, mask);
        }
        if mat.m.alpha_mode == AlphaMode::Mask {
            let f = self.stage.frag(inst, mat, tri, &w, eye);
            let mut s = self.stage.surface(mat, &f, eye);
            s.alpha = 1.0;
            let (c, t) = self.light(&s, 1.0, seed);
            return (c, t, mask);
        }
        let (mut c, t) = self.shade(inst, tri, &w, eye, 1.0, seed);
        if self.set.mode == ViewMode::ShadedWireframe {
            c = c.lerp(Vec3::splat(0.02), line(&w) * 0.85);
        }
        (c, t, mask)
    }
}

trait Linear {
    fn to_linear(self) -> Vec3;
}

impl Linear for Vec3 {
    fn to_linear(self) -> Vec3 {
        vec3(super::texture::srgb_to_linear(self.x), super::texture::srgb_to_linear(self.y), super::texture::srgb_to_linear(self.z))
    }
}

/// The mean position of the covered samples.
#[inline]
fn middle<const S: usize>(pattern: &[[i32; 2]; S], mask: u32) -> (f32, f32) {
    let all = (1u32 << S) - 1;
    if mask & all == all {
        return (0.5, 0.5);
    }
    let (mut x, mut y, mut n) = (0, 0, 0);
    for (s, o) in pattern.iter().enumerate() {
        if mask >> s & 1 == 1 {
            x += o[0];
            y += o[1];
            n += 1;
        }
    }
    let k = 1.0 / (256.0 * n.max(1) as f32);
    (x as f32 * k, y as f32 * k)
}

/// How much an edge line covers a pixel. Each triangle draws one half of the line.
fn line(w: &Weights) -> f32 {
    let mut d = f32::INFINITY;
    for i in 0..3 {
        let g = vec2(w.dx.axis(i), w.dy.axis(i)).length();
        if g > 0.0 {
            d = d.min(w.b.axis(i) / g);
        }
    }
    (1.1 - d).clamp(0.0, 1.0)
}

/// Renders the scene with a transparent background, or with its backdrop.
pub fn render(scene: &Scene, layers: &LayerTextures, w: u32, h: u32) -> Surface {
    let res = Resources::new(scene, layers);
    let stage = Stage::new(scene, &res);
    let set = scene.settings;
    let view = View::new(&scene.camera, w.max(1), h.max(1), &stage.bounds);
    let shaded = matches!(set.mode, ViewMode::Shaded | ViewMode::ShadedWireframe);
    let shadows = Shadows::new(&stage, if shaded { set.shadows } else { ShadowMode::Off });
    let occlusion = (shaded && set.occlusion > 0.0 && !stage.bounds.is_empty())
        .then(|| Occlusion::new(&stage, &view, stage.bounds.radius() * 2.0 * set.occlusion_radius / 100.0));
    let clip = Clip::new(&stage, &view);
    let backdrop = if shaded { scene.environment.backdrop } else { Backdrop::Transparent };
    let r = Renderer { stage, view, clip, shadows, occlusion, set, exposure: set.exposure.exp2(), backdrop };
    let c = &scene.camera;
    if shaded && c.aperture > 0.0 && !view.ortho {
        let focus = c.focus_distance().max(1e-4);
        return depth_of_field(r, focus * c.aperture / 200.0, focus, set.lens_samples.max(1));
    }
    match set.samples {
        0..=1 => picture(&r, &ONE),
        2..=4 => picture(&r, &FOUR),
        _ => picture(&r, &EIGHT),
    }
}

/// Depth of field: the mean of pictures from many points of the lens. An object that is not in
/// the sharp plane has another place in each picture, so it becomes soft.
fn depth_of_field(mut r: Renderer, radius: f32, focus: f32, count: u32) -> Surface {
    let center = r.view;
    let (w, h) = (center.w as usize, center.h as usize);
    let reach = r.stage.bounds.radius() * 2.0 * r.set.occlusion_radius / 100.0;
    let mut sum = vec![[0.0f32; 4]; w * h];
    for i in 0..count {
        // A sunflower spiral puts the points evenly on the lens.
        let d = radius * ((i as f32 + 0.5) / count as f32).sqrt();
        let (s, c) = (i as f32 * 2.399_963).sin_cos();
        // Each picture uses another place in the pixel. This makes smooth edges.
        let jitter = vec2((i as f32 * 0.754_877_7 + 0.5).fract() - 0.5, (i as f32 * 0.569_840_3 + 0.5).fract() - 0.5);
        r.view = center.through_lens(vec2(c * d, s * d), focus, jitter);
        r.clip = Clip::new(&r.stage, &r.view);
        if r.occlusion.is_some() {
            r.occlusion = Some(Occlusion::new(&r.stage, &r.view, reach));
        }
        add_picture(&r, &mut sum);
    }
    let e = Encoder::get();
    let mut out = Surface::blank(center.w, center.h);
    out.data.par_chunks_exact_mut(4).zip(&sum).for_each(|(o, p)| {
        if p[3] > 0.0 {
            for c in 0..3 {
                o[c] = (e.encode(p[c] / p[3]) * 255.0 + 0.5) as u8;
            }
            o[3] = ((p[3] / count as f32).min(1.0) * 255.0 + 0.5) as u8;
        }
    });
    out
}

/// Adds a picture with one sample for each pixel.
fn add_picture(r: &Renderer, sum: &mut [[f32; 4]]) {
    let (w, h) = (r.view.w as i32, r.view.h as i32);
    let opaque = bin(&r.stage, &r.clip, w, h, &ONE, false, |_, m| m.class() == Class::Opaque);
    let layered = bin(&r.stage, &r.clip, w, h, &ONE, false, |_, m| m.class() == Class::Layered);
    let row = w as usize;
    sum.par_chunks_mut(row * TILE as usize).enumerate().for_each(|(ty, rows)| {
        let tiles: Vec<Vec<[f32; 4]>> = (0..opaque.cols).into_par_iter().map(|tx| r.tile(&opaque, &layered, ty * opaque.cols + tx, &ONE)).collect();
        for (i, o) in rows.iter_mut().enumerate() {
            let (x, y) = (i % row, i / row);
            let p = &tiles[x / TILE as usize][y * TILE as usize + x % TILE as usize];
            for k in 0..4 {
                o[k] += p[k];
            }
        }
    });
}

fn picture<const S: usize>(r: &Renderer, pattern: &[[i32; 2]; S]) -> Surface {
    let (w, h) = (r.view.w as i32, r.view.h as i32);
    let wire = r.set.mode == ViewMode::Wireframe;
    let opaque = bin(&r.stage, &r.clip, w, h, pattern, false, |_, m| !wire && m.class() == Class::Opaque);
    let layered = bin(&r.stage, &r.clip, w, h, pattern, wire, |_, m| wire || m.class() == Class::Layered);
    let mut out = Surface::blank(r.view.w, r.view.h);
    let e = Encoder::get();
    let row = w as usize * 4;
    let dither = r.set.dither && matches!(r.set.mode, ViewMode::Shaded | ViewMode::ShadedWireframe);
    out.data.par_chunks_mut(row * TILE as usize).enumerate().for_each(|(ty, rows)| {
        let n = rows.len() / row;
        let tiles: Vec<Vec<[f32; 4]>> =
            (0..opaque.cols).into_par_iter().map(|tx| r.tile(&opaque, &layered, ty * opaque.cols + tx, pattern)).collect();
        for y in 0..n {
            for x in 0..w as usize {
                let p = &tiles[x / TILE as usize][y * TILE as usize + x % TILE as usize];
                if p[3] <= 0.0 {
                    continue;
                }
                let o = &mut rows[y * row + x * 4..y * row + x * 4 + 4];
                let gy = y + ty * TILE as usize;
                // Interleaved gradient noise (Jimenez 2014): a fixed pattern below one step.
                let d = if dither {
                    let v = 0.067_110_56 * x as f32 + 0.005_837_15 * gy as f32;
                    let v = 52.982_92 * (v - floor(v));
                    v - floor(v)
                } else {
                    0.5
                };
                for c in 0..3 {
                    o[c] = (e.encode(p[c] / p[3]) * 255.0 + d) as u8;
                }
                o[3] = (p[3].min(1.0) * 255.0 + 0.5) as u8;
            }
        }
    });
    out
}
