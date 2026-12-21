//! Paint on the surface that the camera sees.
//!
//! The brush draws a mask on the canvas. Each texel of the texture finds its place on the
//! canvas and takes the mask from there. Thus the brush has its size on the canvas for each
//! object, and a stroke continues over the border between two parts of the texture.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rayon::prelude::*;

use super::env::EnvKind;
use super::material::{AlphaMode, MapSlot, Material, Projection};
use super::math::{Vec2, Vec3, smoothstep, vec2};
use super::scene::{NodeKind, Scene, View};
use super::stage::{LayerTextures, Resources, SceneHit, Stage};
use super::texture::{Channel, MapRef, MapSource, Texture, Wrap, color_from_srgb8, color_to_srgb8};
use super::unwrap::{overlaps, unwrap};
use crate::rt_core::raster::Surface;

/// The largest number of points of one stroke.
pub const MAX_POINTS: usize = 100_000;
/// The maps that the brush can change.
pub const MAPS: &[&str] = &["baseColor", "roughness", "metallic", "height", "emissive", "opacity"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    /// Diameter in pixels of the canvas.
    pub size: f32,
    /// 0 is soft, 1 is hard.
    pub hardness: f32,
    /// The strongest effect of one stroke, 0 to 1.
    pub opacity: f32,
    /// The effect of one dab, 0 to 1.
    pub flow: f32,
    pub map: MapSlot,
    /// sRGB, for the base color and the emissive color.
    pub color: [u8; 3],
    /// 0 to 1, for the other maps. The height 0.5 is the surface itself.
    pub value: f32,
    /// Shows the material below the paint again.
    pub erase: bool,
    /// Width and height of a new texture.
    pub texture_size: u32,
}

impl Default for Brush {
    fn default() -> Self {
        Brush {
            size: 40.0,
            hardness: 0.5,
            opacity: 1.0,
            flow: 1.0,
            map: MapSlot::BaseColor,
            color: [214, 84, 42],
            value: 0.2,
            erase: false,
            texture_size: 1024,
        }
    }
}

/// The map with a name of [`MAPS`]. The brush changes the shape of the surface as a height.
pub fn map_slot(name: &str) -> Option<MapSlot> {
    Some(match name {
        "baseColor" => MapSlot::BaseColor,
        "roughness" => MapSlot::Roughness,
        "metallic" => MapSlot::Metallic,
        "height" | "bump" | "normal" => MapSlot::Bump,
        "emissive" => MapSlot::Emissive,
        "opacity" => MapSlot::Opacity,
        _ => return None,
    })
}

/// The scene after a stroke.
pub struct Painted {
    pub scene: Scene,
    /// New pixels for the document layers that are textures of the scene.
    pub layers: Vec<(u32, Surface)>,
    /// The objects with new paint.
    pub nodes: Vec<u32>,
    /// The number of texels that changed.
    pub texels: usize,
}

/// The brush on the canvas, with `k` samples for each pixel in both directions.
struct Mask {
    x0: f32,
    y0: f32,
    k: f32,
    w: usize,
    h: usize,
    data: Vec<f32>,
}

impl Mask {
    fn new(b: &Brush, points: &[[f32; 3]], w: u32, h: u32) -> Option<Mask> {
        let r = b.size * 0.5;
        let (mut lo, mut hi) = (vec2(f32::MAX, f32::MAX), vec2(f32::MIN, f32::MIN));
        for p in points {
            lo = lo.min(vec2(p[0], p[1]));
            hi = hi.max(vec2(p[0], p[1]));
        }
        // Paint is possible only where the canvas shows the object.
        let (x0, y0) = ((lo.x - r - 1.0).floor().max(-1.0), (lo.y - r - 1.0).floor().max(-1.0));
        let (x1, y1) = ((hi.x + r + 1.0).ceil().min(w as f32 + 1.0), (hi.y + r + 1.0).ceil().min(h as f32 + 1.0));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let mut k = (64.0 / b.size).ceil().clamp(1.0, 4.0);
        if (x1 - x0) as f64 * (y1 - y0) as f64 * (k * k) as f64 > 64e6 {
            k = 1.0;
        }
        let (mw, mh) = (((x1 - x0) * k) as usize, ((y1 - y0) * k) as usize);
        let mut m = Mask { x0, y0, k, w: mw, h: mh, data: vec![0.0; mw * mh] };
        // A very long stroke gets fewer dabs, so that the time has a limit.
        let length: f32 = points.windows(2).map(|p| vec2(p[1][0] - p[0][0], p[1][1] - p[0][1]).length()).sum();
        let least = (length / 50_000.0).max(0.25);
        let mut last = points[0];
        m.dab(b, last);
        let mut rest = 0.0;
        for p in &points[1..] {
            let d = vec2(p[0] - last[0], p[1] - last[1]).length();
            let step = (r * last[2].min(p[2]) * 0.2).max(least);
            let mut at = (step - rest).max(0.0);
            while d > 0.0 && at <= d {
                let t = at / d;
                m.dab(b, [0, 1, 2].map(|i| last[i] + (p[i] - last[i]) * t));
                at += step;
            }
            rest = (d - (at - step)).max(0.0);
            last = *p;
        }
        Some(m)
    }

    fn dab(&mut self, b: &Brush, p: [f32; 3]) {
        if p[2] <= 0.0 {
            return;
        }
        // A very small brush still reaches the nearest sample.
        let r = (b.size * 0.5 * p[2] * self.k).max(0.75);
        let (cx, cy) = ((p[0] - self.x0) * self.k, (p[1] - self.y0) * self.k);
        // A hard edge still has the width of one sample.
        let inner = r - (r * (1.0 - b.hardness)).max(1.0);
        let range = |c: f32, n: usize| ((c - r - 1.0).max(0.0) as usize, ((c + r + 1.0).max(0.0) as usize).min(n));
        let ((x0, x1), (y0, y1)) = (range(cx, self.w), range(cy, self.h));
        for y in y0..y1 {
            for x in x0..x1 {
                let d = vec2(x as f32 + 0.5 - cx, y as f32 + 0.5 - cy).length();
                if d < r {
                    let a = b.flow * (1.0 - smoothstep(inner, r, d));
                    let v = &mut self.data[y * self.w + x];
                    *v = 1.0 - (1.0 - *v) * (1.0 - a);
                }
            }
        }
    }

    /// The value at a position of the canvas, with a linear filter.
    fn at(&self, p: Vec2) -> f32 {
        let (x, y) = ((p.x - self.x0) * self.k - 0.5, (p.y - self.y0) * self.k - 0.5);
        if !(x >= 0.0 && y >= 0.0 && x < self.w as f32 - 1.0 && y < self.h as f32 - 1.0) {
            return 0.0;
        }
        let (ix, iy) = (x as usize, y as usize);
        let (fx, fy) = (x - ix as f32, y - iy as f32);
        let i = iy * self.w + ix;
        let top = self.data[i] * (1.0 - fx) + self.data[i + 1] * fx;
        let low = self.data[i + self.w] * (1.0 - fx) + self.data[i + self.w + 1] * fx;
        top * (1.0 - fy) + low * fy
    }
}

/// The triangle is visible from its side to the camera.
fn faces_camera(stage: &Stage, view: &View, h: &SceneHit) -> bool {
    let inst = &stage.insts[h.inst as usize];
    if stage.mats[inst.mat_of(h.tri)].m.double_sided {
        return true;
    }
    let c = inst.mesh.corner_positions(h.tri).map(|p| inst.world.point(p));
    let n = (c[1] - c[0]).cross(c[2] - c[0]) * if inst.mirrored { -1.0 } else { 1.0 };
    n.dot(if view.ortho { view.back } else { view.eye - c[0] }) > 0.0
}

/// Paints a stroke. The points are x and y in pixels of the canvas `w` x `h`, and the pressure
/// from 0 to 1. Without `node`, the stroke changes each object that is visible below the brush.
pub fn stroke(
    scene: &Scene,
    layers: &LayerTextures,
    w: u32,
    h: u32,
    node: Option<u32>,
    brush: &Brush,
    points: &[[f32; 3]],
) -> Result<Painted, String> {
    if points.is_empty() || points.len() > MAX_POINTS {
        return Err(format!("A stroke must have 1 to {MAX_POINTS} points"));
    }
    if points.iter().flatten().any(|v| !v.is_finite() || v.abs() > 1e6) || !(brush.size > 0.0 && brush.size <= 10_000.0) {
        return Err("The stroke has a position, a pressure or a size that is not valid".into());
    }
    let part = |v: f32| v.clamp(0.0, 1.0);
    let brush = &Brush { hardness: part(brush.hardness), opacity: part(brush.opacity), flow: part(brush.flow), ..*brush };
    let mut out = Painted { scene: scene.clone(), layers: Vec::new(), nodes: Vec::new(), texels: 0 };
    let points: Vec<[f32; 3]> = points.iter().map(|p| [p[0], p[1], p[2].clamp(0.0, 1.0)]).collect();
    let Some(mask) = Mask::new(brush, &points, w, h) else { return Ok(out) };
    // The search needs only the shapes, so it uses no environment.
    let mut bare = scene.clone();
    bare.environment.source = EnvKind::None;
    let res = Resources::new(&bare, layers);
    let stage = Stage::new(&bare, &res);
    let view = View::new(&scene.camera, w.max(1), h.max(1), &stage.bounds);
    let allowed = node.map(|n| scene.subtree(n));
    let targets = visible_slots(&stage, &view, &mask, allowed.as_ref());
    // Two slots of an object can share a material, and then they also share the texture.
    let mut done: BTreeSet<(u32, u32)> = BTreeSet::new();
    for (inst, slot) in targets {
        let id = stage.insts[inst as usize].node;
        let material = prepare(&mut out.scene, id, slot, brush)?;
        if done.insert((id, material)) {
            let n = paint_object(&mut out, layers, &stage, &view, &mask, inst, material, brush)?;
            if n > 0 && !out.nodes.contains(&id) {
                out.nodes.push(id);
            }
            out.texels += n;
        }
    }
    if out.texels == 0 {
        // A stroke beside the objects makes no texture.
        return Ok(Painted { scene: scene.clone(), layers: Vec::new(), nodes: Vec::new(), texels: 0 });
    }
    out.scene.check()?;
    Ok(out)
}

/// The objects and material slots that are visible below the brush.
fn visible_slots(stage: &Stage, view: &View, mask: &Mask, allowed: Option<&BTreeSet<u32>>) -> BTreeSet<(u32, usize)> {
    let step = ((mask.w * mask.h) as f32 / 20_000.0).sqrt().ceil().max(1.0) as usize;
    let start = if view.ortho { 0.0 } else { view.near };
    (0..mask.h.div_ceil(step))
        .into_par_iter()
        .flat_map_iter(|j| {
            (0..mask.w.div_ceil(step)).filter_map(move |i| {
                let (x, y) = (i * step, j * step);
                if mask.data[y * mask.w + x] <= 0.0 {
                    return None;
                }
                let (px, py) = (mask.x0 + (x as f32 + 0.5) / mask.k, mask.y0 + (y as f32 + 0.5) / mask.k);
                let h = stage.trace(&view.ray(px, py), start, f32::INFINITY, |h| faces_camera(stage, view, h))?;
                let inst = &stage.insts[h.inst as usize];
                allowed.is_none_or(|a| a.contains(&inst.node)).then(|| (h.inst, inst.mesh.slot_of(h.tri)))
            })
        })
        .collect()
}

/// Gives the object UV coordinates, its own material and a texture, if they do not exist.
/// The result is the id of the material.
fn prepare(scene: &mut Scene, node: u32, slot: usize, b: &Brush) -> Result<u32, String> {
    let Some(NodeKind::Mesh { mesh, materials, .. }) = scene.node(node).map(|n| n.kind.clone()) else { return Err("The object has no mesh".into()) };
    let old = materials.get(slot).or(materials.last()).copied().ok_or("The object has no material")?;
    let mut m: Material = scene.materials.get(&old).map(|m| (**m).clone()).ok_or("The object has no material")?;
    if matches!(m.projection, Projection::Box(_)) {
        if !m.maps.is_empty() {
            return Err(format!(
                "The material {} repeats its textures with a box projection, so a stroke would show in many places. Use scene3d.unwrap on the object first.",
                m.name
            ));
        }
        m.projection = Projection::Uv;
    }
    let shape = scene.meshes.get(&mesh).cloned().ok_or("The object has no mesh")?;
    let plain = materials.iter().all(|k| scene.materials.get(k).is_none_or(|m| m.maps.is_empty()));
    // The faces of a box use the same place in an image. Paint needs a place for each face, but
    // the images of a material must stay where they are.
    if !shape.has_uvs() || (plain && overlaps(&shape)) {
        let new = Arc::new(unwrap(&shape, 0, 0.01, 50.0));
        let shared = scene.nodes.iter().any(|n| n.id != node && matches!(&n.kind, NodeKind::Mesh { mesh: k, .. } if *k == mesh));
        let id = if shared { scene.new_id() } else { mesh };
        scene.meshes.insert(id, new);
        if let Some(NodeKind::Mesh { mesh, .. }) = scene.node_mut(node).map(|n| &mut n.kind) {
            *mesh = id;
        }
    }
    if m.maps.get(b.map).is_some() {
        scene.materials.insert(old, Arc::new(m));
        return Ok(old);
    }
    // Transparent pixels show the numbers of the material. Height and light have no such rule.
    let mut r = MapRef { over: true, wrap: [Wrap::Clamp; 2], channel: Channel::R, ..MapRef::default() };
    let fill = match b.map {
        MapSlot::Bump => {
            r.over = false;
            r.channel = Channel::Luminance;
            [128, 128, 128, 255]
        }
        MapSlot::Emissive => {
            r.over = false;
            let c = color_to_srgb8(m.emissive);
            m.emissive = Vec3::ONE;
            [c[0], c[1], c[2], 255]
        }
        MapSlot::BaseColor => {
            let c = color_to_srgb8(m.base_color);
            [c[0], c[1], c[2], 0]
        }
        slot => {
            // The filter at the edge of the paint mixes the numbers of the transparent pixels.
            let k = match slot {
                MapSlot::Roughness => m.roughness,
                MapSlot::Metallic => m.metallic,
                _ => m.opacity,
            };
            let v = (k.clamp(0.0, 1.0) * 255.0).round() as u8;
            [v, v, v, 0]
        }
    };
    if b.map == MapSlot::Opacity && m.alpha_mode == AlphaMode::Opaque {
        m.alpha_mode = AlphaMode::Blend;
    }
    let side = b.texture_size.clamp(16, 8192);
    r.source = MapSource::Texture(scene.add_texture(Texture::filled(format!("{} {}", m.name, b.map.name()), side, side, fill)?));
    m.maps.set(b.map, Some(r));
    // Another object with the same material must not get the paint.
    let shared = scene.nodes.iter().any(|n| n.id != node && matches!(&n.kind, NodeKind::Mesh { materials, .. } if materials.contains(&old)));
    if !shared {
        scene.materials.insert(old, Arc::new(m));
        return Ok(old);
    }
    let new = scene.add_material(m);
    if let Some(NodeKind::Mesh { materials, .. }) = scene.node_mut(node).map(|n| &mut n.kind) {
        materials.iter_mut().filter(|k| **k == old).for_each(|k| *k = new);
    }
    Ok(new)
}

/// The place of a texel in an image, or nothing if the image does not repeat there.
fn wrapped(i: i64, n: i64, w: Wrap) -> Option<i64> {
    match w {
        Wrap::Repeat => Some(i.rem_euclid(n)),
        Wrap::Clamp => (0..n).contains(&i).then_some(i),
        Wrap::Mirror => {
            let k = i.rem_euclid(2 * n);
            Some(if k < n { k } else { 2 * n - 1 - k })
        }
    }
}

/// The weights of the point of a triangle that is nearest to `p`, and the distance. The
/// weights are for the second and the third corner.
fn nearest(p: Vec2, t: &[Vec2; 3]) -> (f32, f32, f32) {
    let (e1, e2, q) = (t[1] - t[0], t[2] - t[0], p - t[0]);
    let area = e1.cross(e2);
    let (u, v) = (q.cross(e2) / area, e1.cross(q) / area);
    if u >= 0.0 && v >= 0.0 && u + v <= 1.0 {
        return (u, v, 0.0);
    }
    let mut best = (0.0, 0.0, f32::MAX);
    for k in 0..3 {
        let (a, b) = (t[k], t[(k + 1) % 3]);
        let d = b - a;
        let s = ((p - a).dot(d) / d.length_squared().max(1e-20)).clamp(0.0, 1.0);
        let far = (a + d * s - p).length();
        if far < best.2 {
            best = match k {
                0 => (s, 0.0, far),
                1 => (1.0 - s, s, far),
                _ => (0.0, 1.0 - s, far),
            };
        }
    }
    best
}

#[allow(clippy::too_many_arguments)]
fn paint_object(
    out: &mut Painted,
    layers: &LayerTextures,
    stage: &Stage,
    view: &View,
    mask: &Mask,
    inst: u32,
    material: u32,
    b: &Brush,
) -> Result<usize, String> {
    let object = &stage.insts[inst as usize];
    let Some(NodeKind::Mesh { mesh, materials, .. }) = out.scene.node(object.node).map(|n| n.kind.clone()) else { return Ok(0) };
    let mesh = out.scene.meshes.get(&mesh).cloned().ok_or("The object has no mesh")?;
    let m = out.scene.materials.get(&material).cloned().ok_or("The object has no material")?;
    let r = m.maps.get(b.map).cloned().ok_or("The material has no map for the paint")?;
    let known = match r.source {
        MapSource::Texture(id) => out.scene.textures.get(&id).cloned(),
        // An earlier object of the same stroke can have changed the layer.
        MapSource::Layer(id) => match out.layers.iter().find(|l| l.0 == id) {
            Some(l) => Some(Arc::new(Texture::from_surface("Layer", &l.1)?)),
            None => layers.get(&id).cloned(),
        },
    };
    let texture = known.ok_or("The texture of the material does not exist")?;
    let (tw, th) = (texture.w() as i64, texture.h() as i64);
    let margin = (tw.max(th) as f32 / 256.0).clamp(2.0, 8.0);
    let uvs = if r.uv_set == 1 && !mesh.uvs1.is_empty() { &mesh.uvs1 } else { &mesh.uvs };
    let xf = r.transform();
    let corners = |t: u32| {
        mesh.triangles[t as usize].map(|i| {
            let p = xf.point(uvs[i as usize]);
            vec2(p.x * tw as f32, p.y * th as f32)
        })
    };
    // Calls `f` with the place, the weights and the distance of each texel near a triangle.
    let texels = |c: &[Vec2; 3], reach: f32, f: &mut dyn FnMut(usize, f32, f32, f32)| {
        let area = (c[1] - c[0]).cross(c[2] - c[0]);
        if !(area.abs() > 1e-9) {
            return;
        }
        let (lo, hi) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        for y in (lo.y - reach).floor() as i64..=(hi.y + reach).ceil() as i64 {
            let Some(ty) = wrapped(y, th, r.wrap[1]) else { continue };
            for x in (lo.x - reach).floor() as i64..=(hi.x + reach).ceil() as i64 {
                let Some(tx) = wrapped(x, tw, r.wrap[0]) else { continue };
                let (u, v, d) = nearest(vec2(x as f32 + 0.5, y as f32 + 0.5), c);
                if d <= reach {
                    f((ty * tw + tx) as usize, u, v, d);
                }
            }
        }
    };
    let own: Vec<u32> =
        (0..mesh.triangles.len() as u32).filter(|t| materials.get(mesh.slot_of(*t)).or(materials.last()) == Some(&material)).collect();
    // A texture that repeats very often would need too much time.
    let work: f64 = own
        .iter()
        .map(|t| {
            let c = corners(*t);
            let s = c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
            (s.x as f64 + 1.0) * (s.y as f64 + 1.0)
        })
        .sum();
    if !(work < 4e9) {
        return Err("The texture repeats too often on the object for paint".into());
    }
    // Texels inside a triangle belong to it. Only free texels can be in the margin.
    let mut used = vec![false; (tw * th) as usize];
    for t in &own {
        texels(&corners(*t), 0.0, &mut |i, _, _, _| used[i] = true);
    }
    let start = if view.ortho { 0.0 } else { view.near };
    let radius = stage.bounds.radius();
    let found: Vec<Vec<(usize, f32)>> = own
        .par_iter()
        .map(|&t| {
            let mut list = Vec::new();
            let hit = SceneHit { t: 0.0, inst, tri: t, u: 0.0, v: 0.0 };
            if !faces_camera(stage, view, &hit) {
                return list;
            }
            let p = mesh.corner_positions(t).map(|p| object.world.point(p));
            // The brush must be near the triangle on the canvas.
            let seen = p.map(|p| view.project(p).map(|q| q.0));
            if let [Some(a), Some(b), Some(c)] = seen {
                let (lo, hi) = (a.min(b).min(c), a.max(b).max(c));
                if hi.x < mask.x0 || hi.y < mask.y0 || lo.x > mask.x0 + mask.w as f32 / mask.k || lo.y > mask.y0 + mask.h as f32 / mask.k {
                    return list;
                }
            }
            texels(&corners(t), margin, &mut |i, u, v, d| {
                if d > 0.0 && used[i] {
                    return;
                }
                let at = p[0] * (1.0 - u - v) + p[1] * u + p[2] * v;
                let Some((q, depth)) = view.project(at) else { return };
                let a = mask.at(q);
                if a <= 0.0 {
                    return;
                }
                // Something in front of the point hides it. One pixel of tolerance keeps the
                // neighbors of the triangle out of this test.
                let ray = view.ray(q.x, q.y);
                let far = if view.ortho { depth - view.near } else { depth };
                let near = (radius * 1e-3).max(view.pixel_size(at) * 1.5);
                if stage.trace(&ray, start, far - near, |h| (h.inst, h.tri) != (inst, t) && faces_camera(stage, view, h)).is_none() {
                    list.push((i, a));
                }
            });
            list
        })
        .collect();
    let mut cover: BTreeMap<usize, f32> = BTreeMap::new();
    for (i, a) in found.into_iter().flatten() {
        let v = cover.entry(i).or_insert(0.0);
        *v = v.max(a);
    }
    let target = target(b, &m, &r);
    let put = |data: &mut [u8]| cover.iter().for_each(|(i, a)| blend(&mut data[i * 4..i * 4 + 4], b, &r, target, a * b.opacity));
    if cover.is_empty() {
        return Ok(0);
    }
    match r.source {
        MapSource::Texture(id) => {
            let (mut x0, mut x1) = (u32::MAX, 0);
            for i in cover.keys() {
                let x = (*i as i64 % tw) as u32;
                (x0, x1) = (x0.min(x), x1.max(x + 1));
            }
            let row = |i: Option<&usize>| i.map_or(0, |i| (*i as i64 / tw) as u32);
            let (y0, y1) = (row(cover.keys().next()), row(cover.keys().next_back()) + 1);
            let mut t = (*texture).clone();
            t.edit(x0, y0, x1, y1, |data, _| put(data));
            out.scene.textures.insert(id, Arc::new(t));
        }
        MapSource::Layer(id) => {
            let mut s = texture.to_surface();
            put(&mut s.data);
            out.layers.retain(|l| l.0 != id);
            out.layers.push((id, s));
        }
    }
    Ok(cover.len())
}

/// The color for the image that gives the wanted color on the material.
fn target(b: &Brush, m: &Material, r: &MapRef) -> [u8; 3] {
    // Without `over`, the material multiplies the image, so the image needs the quotient.
    let part = |v: f32, k: f32| if r.over || k <= 0.0 { v } else { (v / k).min(1.0) };
    let color = |k: Vec3| {
        let c = color_from_srgb8(b.color);
        color_to_srgb8(Vec3 { x: part(c.x, k.x), y: part(c.y, k.y), z: part(c.z, k.z) })
    };
    let number = |k: f32| [(part(b.value.clamp(0.0, 1.0), k) * 255.0).round() as u8; 3];
    match b.map {
        MapSlot::BaseColor => color(m.base_color),
        MapSlot::Emissive => color(m.emissive),
        MapSlot::Roughness => number(m.roughness),
        MapSlot::Metallic => number(m.metallic),
        MapSlot::Opacity => number(m.opacity),
        _ => number(1.0),
    }
}

/// Puts paint on one texel, or removes it.
fn blend(p: &mut [u8], b: &Brush, r: &MapRef, target: [u8; 3], a: f32) {
    let mix = |old: u8, new: u8, a: f32| (old as f32 + (new as f32 - old as f32) * a).round() as u8;
    if r.over {
        let under = p[3] as f32 / 255.0;
        if b.erase {
            p[3] = (under * (1.0 - a) * 255.0).round() as u8;
            return;
        }
        let all = a + under * (1.0 - a);
        if all > 0.0 {
            for k in 0..3 {
                p[k] = mix(p[k], target[k], a / all);
            }
        }
        p[3] = (all * 255.0).round() as u8;
        return;
    }
    // White shows the number of the material, because the material multiplies the image.
    let new = match (b.erase, b.map) {
        (false, _) => target,
        (true, MapSlot::Bump) => [128; 3],
        (true, MapSlot::Emissive) => [0; 3],
        (true, _) => [255; 3],
    };
    let color = matches!(b.map, MapSlot::BaseColor | MapSlot::Emissive);
    let only = if color {
        None
    } else {
        match r.channel {
            Channel::R => Some(0),
            Channel::G => Some(1),
            Channel::B => Some(2),
            Channel::A => Some(3),
            Channel::Luminance => None,
        }
    };
    let flip = |v: u8| if r.invert && !b.erase { 255 - v } else { v };
    match only {
        Some(k) => p[k] = mix(p[k], flip(new[0]), a),
        None => {
            for k in 0..3 {
                p[k] = mix(p[k], flip(new[k]), a);
            }
        }
    }
}
