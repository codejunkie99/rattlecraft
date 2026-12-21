//! The scene in the form that both renderers use: a flat list of objects, materials with their
//! textures, lights with world positions, and the function that evaluates a surface point.

use std::collections::{BTreeMap, HashMap};
use std::f32::consts::PI;
use std::sync::{Arc, OnceLock};

use super::brdf::{Lobes, MIN_ROUGHNESS, Reflection, Table, d_ggx, schlick_weight, v_smith};
use super::bvh::{BoxTree, Bvh};
use super::env::{EnvKind, EnvMap, EnvRotation, horizon_fade, maps};
use super::material::{AlphaMode, MAP_COUNT, MapSlot, Material, Projection};
use super::math::{Aabb, Mat3, Mat4, Ray, Vec2, Vec3, Vec4, mix, vec2, vec3};
use super::mesh::Mesh;
use super::scene::{Light, LightKind, NodeKind, Scene, tight_bounds};
use super::texture::{Channel, HdrImage, MapSource, Sampler, Texture, UvTransform, hash_bytes};
use crate::studio5::once::once;

/// Textures from layers of the document, by layer id.
pub type LayerTextures = BTreeMap<u32, Arc<Texture>>;

/// The textures of a scene. [`Stage`] borrows them.
pub struct Resources {
    textures: Vec<Arc<Texture>>,
    index: HashMap<MapSource, usize>,
    materials: BTreeMap<u32, Arc<Material>>,
    env: Arc<EnvMap>,
}

impl Resources {
    pub fn new(scene: &Scene, layers: &LayerTextures) -> Resources {
        let mut textures = Vec::new();
        let mut index = HashMap::new();
        for m in scene.materials.values() {
            for (_, r) in m.maps.iter() {
                let t = match r.source {
                    MapSource::Texture(id) => scene.textures.get(&id),
                    MapSource::Layer(id) => layers.get(&id),
                };
                if let Some(t) = t {
                    index.entry(r.source).or_insert_with(|| {
                        textures.push(t.clone());
                        textures.len() - 1
                    });
                }
            }
        }
        let env = match &scene.environment.source {
            EnvKind::Image { hdr, source } => {
                let hdr = hdr.and_then(|id| scene.panoramas.get(&id));
                let tex = source.and_then(|s| match s {
                    MapSource::Texture(id) => scene.textures.get(&id),
                    MapSource::Layer(id) => layers.get(&id),
                });
                if let Some(h) = hdr {
                    // A sample of the pixels is enough to see if two panoramas differ.
                    let step = (h.data.len() / 4096).max(1);
                    let bytes: Vec<u8> = h.data.iter().step_by(step).flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes())).collect();
                    let key = hash_bytes(&bytes) ^ ((h.w as u64) << 32 | h.h as u64);
                    maps(&scene.environment.source, Some((key, &|| (**h).clone())))
                } else if let Some(t) = tex {
                    let key = hash_bytes(t.data()) ^ ((t.w() as u64) << 32 | t.h() as u64);
                    maps(&scene.environment.source, Some((key, &|| HdrImage::from_surface(&t.to_surface()))))
                } else {
                    maps(&EnvKind::None, None)
                }
            }
            k => maps(k, None),
        };
        Resources { textures, index, materials: scene.materials.clone(), env }
    }
}

/// A map of a material with its texture.
#[derive(Clone, Copy)]
pub struct BoundMap<'a> {
    pub sampler: Sampler<'a>,
    xf: UvTransform,
    plain: bool,
    uv_set: u8,
    channel: Channel,
    invert: bool,
    over: bool,
    /// Directions of the image axes in the UV space of the mesh. Normal maps need them.
    axes: Option<[Vec2; 2]>,
}

/// A material with its textures.
pub struct Mat<'a> {
    pub m: Arc<Material>,
    pub maps: [Option<BoundMap<'a>>; MAP_COUNT],
    has_maps: bool,
    /// The surface needs tangents.
    pub bumpy: bool,
    pub boxed: Option<f32>,
}

/// How a triangle takes part in the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Opaque,
    /// Cutouts, transparent colors and glass.
    Layered,
}

impl Mat<'_> {
    pub fn class(&self) -> Class {
        if self.m.is_see_through() || self.m.alpha_mode == AlphaMode::Mask { Class::Layered } else { Class::Opaque }
    }

    fn map(&self, s: MapSlot) -> Option<&BoundMap<'_>> {
        self.maps[s as usize].as_ref()
    }
}

/// A visible mesh object.
pub struct Inst {
    pub node: u32,
    pub mesh: Arc<Mesh>,
    bvh: OnceLock<Arc<Bvh>>,
    pub world: Mat4,
    pub inverse: Mat4,
    pub normal: Mat3,
    pub mirrored: bool,
    /// Indices in [`Stage::mats`], one for each slot.
    pub mats: Vec<usize>,
    pub bounds: Aabb,
    pub cast_shadow: bool,
}

impl Inst {
    pub fn bvh(&self) -> &Bvh {
        &**once(&self.bvh, || self.mesh.bvh())
    }

    #[inline(always)]
    pub fn mat_of(&self, tri: u32) -> usize {
        if self.mats.len() == 1 { self.mats[0] } else { self.mats[self.mesh.slot_of(tri)] }
    }
}

/// A light in world coordinates.
#[derive(Clone, Copy, Debug)]
pub struct Lamp {
    pub node: u32,
    pub kind: LightKind,
    pub pos: Vec3,
    /// The direction of the light axis, from the light to the scene.
    pub axis: Vec3,
    /// Half of the size of an area light, with its direction.
    pub u: Vec3,
    pub v: Vec3,
    /// Irradiance (directional), radiant intensity (point, spot) or radiance (area).
    pub color: Vec3,
    cos_inner: f32,
    cos_outer: f32,
    range: f32,
    pub shadow: bool,
    /// Tangent of half of the angle (directional) or the radius.
    pub size: f32,
}

/// Light that arrives at a point from a lamp without a surface.
#[derive(Clone, Copy, Debug)]
pub struct Arrival {
    /// Direction to the light.
    pub l: Vec3,
    pub dist: f32,
    /// Irradiance on a surface that faces the light.
    pub e: Vec3,
}

impl Lamp {
    fn new(node: u32, light: &Light, m: &Mat4) -> Option<Lamp> {
        let color = light.color * light.intensity;
        if color == Vec3::ZERO || !color.is_finite() {
            return None;
        }
        let axis = m.vector(-Vec3::Z).normalized_or(-Vec3::Z);
        let mut out = Lamp {
            node,
            kind: light.kind,
            pos: m.point(Vec3::ZERO),
            axis,
            u: Vec3::ZERO,
            v: Vec3::ZERO,
            color: color * PI,
            cos_inner: 1.0,
            cos_outer: 0.0,
            range: light.range,
            shadow: light.shadow,
            size: light.softness,
        };
        match light.kind {
            LightKind::Directional => out.size = (light.softness * 0.5).to_radians().clamp(0.0, 1.0).tan(),
            LightKind::Spot { inner, outer } => {
                out.cos_outer = outer.to_radians().cos();
                out.cos_inner = inner.min(outer).to_radians().cos().max(out.cos_outer + 1e-4);
            }
            LightKind::Area { width, height } => {
                out.u = m.vector(Vec3::X * (width * 0.5));
                out.v = m.vector(Vec3::Y * (height * 0.5));
                out.color = color;
                if out.u.cross(out.v).length_squared() == 0.0 {
                    return None;
                }
                // The sides of a scaled light stay at right angles to the axis.
                out.axis = -out.u.cross(out.v).normalized();
                if out.axis.dot(axis) < 0.0 {
                    out.axis = -out.axis;
                }
                out.size = (out.u.length() * out.v.length()).sqrt();
            }
            LightKind::Point | LightKind::Ambient => {}
        }
        Some(out)
    }

    /// The factor for the distance and the cone.
    #[inline]
    pub fn falloff(&self, l: Vec3, d2: f32) -> f32 {
        let mut k = 1.0 / d2.max(1e-8);
        if self.range > 0.0 {
            // The window of `KHR_lights_punctual`.
            let x = d2 / (self.range * self.range);
            let w = (1.0 - x * x).clamp(0.0, 1.0);
            k *= w * w;
        }
        if let LightKind::Spot { .. } = self.kind {
            let c = ((-l).dot(self.axis) - self.cos_outer) / (self.cos_inner - self.cos_outer);
            let c = c.clamp(0.0, 1.0);
            k *= c * c;
        }
        k
    }

    /// Light at a point from a lamp without a surface. `None` for area and ambient lights.
    #[inline]
    pub fn arrive(&self, p: Vec3) -> Option<Arrival> {
        match self.kind {
            LightKind::Directional => Some(Arrival { l: -self.axis, dist: f32::INFINITY, e: self.color }),
            LightKind::Point | LightKind::Spot { .. } => {
                let d = self.pos - p;
                let d2 = d.length_squared();
                let dist = d2.sqrt();
                if dist == 0.0 {
                    return None;
                }
                let l = d / dist;
                Some(Arrival { l, dist, e: self.color * self.falloff(l, d2) })
            }
            _ => None,
        }
    }

    pub fn area(&self) -> f32 {
        4.0 * self.u.cross(self.v).length()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GroundPlane {
    pub y: f32,
    pub shadow: f32,
    pub reflection: f32,
    pub roughness: f32,
}

pub struct Stage<'a> {
    pub insts: Vec<Inst>,
    pub mats: Vec<Mat<'a>>,
    pub lamps: Vec<Lamp>,
    pub ambient: Vec3,
    pub env: &'a EnvMap,
    pub env_rotation: EnvRotation,
    pub env_scale: f32,
    pub ground: Option<GroundPlane>,
    /// The box around all visible objects.
    pub bounds: Aabb,
    tree: OnceLock<BoxTree>,
    pub table: &'static Table,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneHit {
    pub t: f32,
    pub inst: u32,
    pub tri: u32,
    /// Weights of the second and the third corner.
    pub u: f32,
    pub v: f32,
}

/// The position on a triangle that a pixel sees. Changes are for one pixel to the right and
/// one pixel down.
#[derive(Clone, Copy, Debug)]
pub struct Weights {
    pub b: Vec3,
    pub dx: Vec3,
    pub dy: Vec3,
}

impl Weights {
    pub fn point(u: f32, v: f32) -> Weights {
        Weights { b: vec3(1.0 - u - v, u, v), dx: Vec3::ZERO, dy: Vec3::ZERO }
    }
}

/// Values of the mesh at one point, in world coordinates.
#[derive(Clone, Copy, Debug)]
pub struct Frag {
    pub p: Vec3,
    /// The normal of the triangle, to the side of the viewer.
    pub ng: Vec3,
    /// The interpolated normal, to the side of the viewer.
    pub n: Vec3,
    /// The direction of U, and the direction of -V.
    pub t: Vec3,
    pub b: Vec3,
    pub uv: [Vec2; 2],
    pub dx: [Vec2; 2],
    pub dy: [Vec2; 2],
    pub color: Vec4,
    /// Position and normal in the coordinates of the object, for the box projection.
    pub local: Vec3,
    pub local_n: Vec3,
    /// Size of the pixel in the coordinates of the object.
    pub footprint: f32,
    /// Change of the normal over one pixel, squared.
    pub bend: f32,
    pub back: bool,
}

/// A surface point after all maps.
#[derive(Clone, Copy, Debug)]
pub struct Surf {
    pub r: Reflection,
    pub p: Vec3,
    pub ng: Vec3,
    pub emissive: Vec3,
    pub alpha: f32,
    pub occlusion: f32,
    pub transmission: f32,
    pub unlit: bool,
    pub back: bool,
    pub ior: f32,
    pub thin: bool,
}

impl<'a> Stage<'a> {
    pub fn new(scene: &Scene, res: &'a Resources) -> Stage<'a> {
        let world = scene.world();
        let mut mats: Vec<Mat<'a>> = Vec::new();
        let mut mat_index: HashMap<u32, usize> = HashMap::new();
        let mut insts = Vec::new();
        let (mut lamps, mut ambient) = (Vec::new(), Vec3::ZERO);
        let mut bounds = Aabb::EMPTY;
        for n in &scene.nodes {
            let Some(&(m, true)) = world.get(&n.id) else { continue };
            match &n.kind {
                NodeKind::Mesh { mesh, materials, cast_shadow } => {
                    let Some(mesh) = scene.meshes.get(mesh) else { continue };
                    let Some(inverse) = m.inverse() else { continue };
                    if mesh.triangles.is_empty() {
                        continue;
                    }
                    let b = tight_bounds(mesh, &m);
                    if !(b.min.is_finite() && b.max.is_finite()) {
                        continue;
                    }
                    bounds = bounds.union(&b);
                    let slots = (0..mesh.slots.len().max(1))
                        .map(|k| {
                            let id = materials.get(k).or(materials.last()).copied().unwrap_or(0);
                            *mat_index.entry(id).or_insert_with(|| {
                                mats.push(bind(res, id));
                                mats.len() - 1
                            })
                        })
                        .collect();
                    insts.push(Inst {
                        node: n.id,
                        mesh: mesh.clone(),
                        bvh: OnceLock::new(),
                        world: m,
                        inverse,
                        normal: m.normal_matrix(),
                        mirrored: m.upper3().determinant() < 0.0,
                        mats: slots,
                        bounds: b,
                        cast_shadow: *cast_shadow,
                    });
                }
                NodeKind::Light { light } if light.kind == LightKind::Ambient => ambient += light.color * light.intensity,
                NodeKind::Light { light } => lamps.extend(Lamp::new(n.id, light, &m)),
                _ => {}
            }
        }
        let e = &scene.environment;
        let rotation = EnvRotation::new(e.rotation);
        if let Some(sun) = res.env.sun {
            let d = rotation.to_scene(sun.dir);
            // The sun has an angle of 0.53 degrees.
            let light = Light { kind: LightKind::Directional, color: Vec3::ONE, intensity: 1.0, shadow: true, softness: 0.53, range: 0.0 };
            if let Some(mut l) = Lamp::new(0, &light, &Mat4::IDENTITY)
                && e.intensity > 0.0
            {
                l.axis = -d;
                l.color = sun.color * e.intensity;
                lamps.push(l);
            }
        }
        let g = &scene.ground;
        let ground = (g.visible && (g.shadow > 0.0 || g.reflection > 0.0)).then(|| GroundPlane {
            y: scene.ground_height(&bounds),
            shadow: g.shadow,
            reflection: g.reflection,
            roughness: g.roughness,
        });
        Stage {
            insts,
            mats,
            lamps,
            ambient,
            env: &res.env,
            env_rotation: rotation,
            env_scale: e.intensity,
            ground,
            bounds,
            tree: OnceLock::new(),
            table: Table::get(),
        }
    }

    pub fn tree(&self) -> &BoxTree {
        once(&self.tree, || BoxTree::build(&self.insts.iter().map(|i| i.bounds).collect::<Vec<_>>()))
    }

    /// The nearest triangle on a ray. `accept` can reject a triangle.
    pub fn trace(&self, ray: &Ray, t_min: f32, t_max: f32, mut accept: impl FnMut(&SceneHit) -> bool) -> Option<SceneHit> {
        let mut best = None;
        self.tree().visit(ray, t_min, t_max, |i, limit| {
            let inst = &self.insts[i as usize];
            let local = Ray { origin: inst.inverse.point(ray.origin), dir: inst.inverse.vector(ray.dir) };
            let hit = |h: &super::bvh::Hit| SceneHit { t: h.t, inst: i, tri: h.tri, u: h.u, v: h.v };
            match inst.bvh().closest(&local, t_min, limit, |h| accept(&hit(h))) {
                Some(h) => {
                    best = Some(hit(&h));
                    h.t
                }
                None => limit,
            }
        });
        best
    }

    /// The part of the light that goes through the objects on a ray: 1 without an object.
    pub fn shadow_ray(&self, ray: &Ray, t_min: f32, t_max: f32) -> Vec3 {
        let mut light = Vec3::ONE;
        self.tree().visit(ray, t_min, t_max, |i, limit| {
            let inst = &self.insts[i as usize];
            if !inst.cast_shadow {
                return limit;
            }
            let local = Ray { origin: inst.inverse.point(ray.origin), dir: inst.inverse.vector(ray.dir) };
            let blocked = inst.bvh().any(&local, t_min, t_max, |h| {
                let mat = &self.mats[inst.mat_of(h.tri)];
                if mat.class() == Class::Opaque {
                    return true;
                }
                light = light * self.pass(inst, mat, h.tri, Weights::point(h.u, h.v), ray.dir);
                light.max_component() < 0.004
            });
            if blocked {
                light = Vec3::ZERO;
                return t_min;
            }
            limit
        });
        light
    }

    /// The light that a layered triangle lets through, without a change of the direction.
    pub fn pass(&self, inst: &Inst, mat: &Mat, tri: u32, w: Weights, dir: Vec3) -> Vec3 {
        let f = self.frag(inst, mat, tri, &w, -dir);
        let alpha = mat.opacity(&f);
        match mat.m.alpha_mode {
            AlphaMode::Mask => return if alpha >= mat.m.alpha_cutoff { Vec3::ZERO } else { Vec3::ONE },
            AlphaMode::Opaque if mat.m.transmission == 0.0 => return Vec3::ZERO,
            _ => {}
        }
        let alpha = if mat.m.alpha_mode == AlphaMode::Blend { alpha } else { 1.0 };
        let mut through = 1.0 - alpha;
        let mut color = Vec3::splat(through);
        if mat.m.transmission > 0.0 {
            let t = mat.scalar(MapSlot::Transmission, &f, mat.m.transmission, Channel::R);
            let c = f.n.dot(-dir).abs();
            let f0 = mat.m.dielectric_f0();
            through = alpha * t * (1.0 - f0 - (1.0 - f0) * schlick_weight(c)) * (1.0 - mat.m.metallic);
            // The light goes through two surfaces of a solid object, so each one takes the
            // square root of the color.
            let tint = mat.base_color(&f).xyz();
            let tint = if mat.m.thin { tint } else { vec3(tint.x.sqrt(), tint.y.sqrt(), tint.z.sqrt()) };
            color += tint * through;
        }
        color
    }

    /// Interpolates the values of the mesh.
    #[inline]
    pub fn frag(&self, inst: &Inst, mat: &Mat, tri: u32, w: &Weights, to_eye: Vec3) -> Frag {
        let m = &*inst.mesh;
        let i = m.triangles[tri as usize].map(|i| i as usize);
        let c = [m.positions[i[0]], m.positions[i[1]], m.positions[i[2]]];
        let ns = [m.normals[i[0]], m.normals[i[1]], m.normals[i[2]]];
        let mix3 = |v: &[Vec3; 3], w: &Vec3| v[0] * w.x + v[1] * w.y + v[2] * w.z;
        let local = mix3(&c, &w.b);
        let local_n = mix3(&ns, &w.b);
        let p = inst.world.point(local);
        let face = (c[1] - c[0]).cross(c[2] - c[0]);
        let mut ng = inst.normal.mul_vec(face).normalized_or(Vec3::Y);
        let mut n = inst.normal.mul_vec(local_n).normalized_or(ng);
        // `normal_matrix` keeps the side of a mirrored object, so both normals point outside.
        let back = ng.dot(to_eye) < 0.0;
        if back {
            ng = -ng;
            n = -n;
        }
        if n.dot(ng) < 0.0 {
            // Damaged normals. The triangle knows better.
            n = ng;
        }
        let mut out = Frag {
            p,
            ng,
            n,
            t: Vec3::ZERO,
            b: Vec3::ZERO,
            uv: [Vec2::ZERO; 2],
            dx: [Vec2::ZERO; 2],
            dy: [Vec2::ZERO; 2],
            color: Vec4::ONE,
            local,
            local_n,
            footprint: 0.0,
            bend: 0.0,
            back,
        };
        if mat.has_maps {
            let mix2 = |a: &[Vec2], w: &Vec3| a[i[0]] * w.x + a[i[1]] * w.y + a[i[2]] * w.z;
            for (k, a) in [&m.uvs, &m.uvs1].into_iter().enumerate() {
                if !a.is_empty() {
                    out.uv[k] = mix2(a, &w.b);
                    out.dx[k] = mix2(a, &w.dx);
                    out.dy[k] = mix2(a, &w.dy);
                }
            }
            if m.uvs1.is_empty() {
                (out.uv[1], out.dx[1], out.dy[1]) = (out.uv[0], out.dx[0], out.dy[0]);
            }
            if mat.boxed.is_some() {
                out.footprint = mix3(&c, &w.dx).length().max(mix3(&c, &w.dy).length());
            } else if mat.bumpy && m.has_uvs() {
                let f = m.tangent_frames();
                let t = f[i[0]] * w.b.x + f[i[1]] * w.b.y + f[i[2]] * w.b.z;
                let t3 = inst.world.vector(t.xyz());
                let t3 = (t3 - n * n.dot(t3)).normalized();
                let side = if (t.w < 0.0) != inst.mirrored { -1.0 } else { 1.0 };
                let outer = if back { -n } else { n };
                out.b = outer.cross(t3) * side;
                out.t = t3;
            }
        }
        if !m.colors.is_empty() {
            out.color = m.colors[i[0]] * w.b.x + m.colors[i[1]] * w.b.y + m.colors[i[2]] * w.b.z;
        }
        let bend = |d: &Vec3| mix3(&ns, d).length_squared();
        out.bend = bend(&w.dx) + bend(&w.dy);
        out
    }

    /// Applies the material to the values of the mesh.
    #[inline]
    pub fn surface(&self, mat: &Mat, f: &Frag, v: Vec3) -> Surf {
        let m = &*mat.m;
        let base = mat.base_color(f);
        let mut alpha = m.opacity * base.w;
        let mut s = Surf {
            r: Reflection {
                n: f.n,
                v,
                base: base.xyz(),
                metallic: m.metallic,
                roughness: m.roughness,
                f0: m.specular_color,
                f90: m.specular,
                coat: m.clearcoat,
                coat_roughness: m.clearcoat_roughness,
                coat_n: f.n,
                sheen: m.sheen_color * m.sheen,
                sheen_roughness: m.sheen_roughness.max(0.07),
            },
            p: f.p,
            ng: f.ng,
            emissive: m.emissive * m.emissive_strength,
            alpha: 1.0,
            occlusion: 1.0,
            transmission: m.transmission,
            unlit: m.unlit,
            back: f.back,
            ior: m.ior,
            thin: m.thin,
        };
        if mat.has_maps {
            let r = &mut s.r;
            alpha *= mat.scalar(MapSlot::Opacity, f, 1.0, Channel::Luminance);
            r.metallic = mat.scalar(MapSlot::Metallic, f, r.metallic, Channel::B);
            r.roughness = mat.scalar(MapSlot::Roughness, f, r.roughness, Channel::G);
            r.f90 = mat.scalar(MapSlot::Specular, f, r.f90, Channel::A);
            r.coat = mat.scalar(MapSlot::Clearcoat, f, r.coat, Channel::R);
            r.coat_roughness = mat.scalar(MapSlot::ClearcoatRoughness, f, r.coat_roughness, Channel::G);
            s.transmission = mat.scalar(MapSlot::Transmission, f, s.transmission, Channel::R);
            if mat.map(MapSlot::SpecularColor).is_some() {
                r.f0 = r.f0 * mat.color(MapSlot::SpecularColor, f).xyz();
            }
            if mat.map(MapSlot::Emissive).is_some() {
                s.emissive = s.emissive * mat.color(MapSlot::Emissive, f).xyz();
            }
            if mat.map(MapSlot::Occlusion).is_some() {
                s.occlusion = 1.0 + m.occlusion_strength * (mat.scalar(MapSlot::Occlusion, f, 1.0, Channel::R) - 1.0);
            }
            if mat.bumpy {
                let (n, spread) = mat.bump(f, v);
                r.n = n;
                // Small bumps that one pixel cannot show make the surface rougher.
                if spread > 0.0 {
                    let a = r.roughness * r.roughness;
                    r.roughness = (a * a + spread).min(1.0).sqrt().sqrt();
                }
            }
        }
        s.r.f0 = (s.r.f0 * m.dielectric_f0()).min(Vec3::ONE) * s.r.f90;
        if f.bend > 0.0 {
            // The same for the bend of the mesh in one pixel (Tokuyoshi and Kaplanyan 2019).
            let k = (f.bend * 0.5).min(0.18);
            let a = s.r.roughness * s.r.roughness;
            s.r.roughness = (a * a + k).min(1.0).sqrt().sqrt();
            let a = s.r.coat_roughness * s.r.coat_roughness;
            s.r.coat_roughness = (a * a + k).min(1.0).sqrt().sqrt();
        }
        s.alpha = match m.alpha_mode {
            AlphaMode::Opaque => 1.0,
            AlphaMode::Blend => alpha.clamp(0.0, 1.0),
            AlphaMode::Mask => {
                if alpha >= m.alpha_cutoff {
                    1.0
                } else {
                    0.0
                }
            }
        };
        s
    }

    /// Light from the environment and the ambient light on the diffuse and the specular part.
    /// `ao` is the open part of the half sphere.
    #[inline]
    pub fn ambient_light(&self, s: &Surf, lobes: &Lobes, ao: f32) -> Vec3 {
        let n = lobes.n;
        let mut e = self.ambient;
        let mut out = Vec3::ZERO;
        // A smooth surface needs less occlusion in the direction of the reflection
        // (Lagarde and de Rousiers 2014).
        let open = if ao < 1.0 { ((lobes.nv + ao).powf((-16.0 * lobes.roughness - 1.0).exp2()) - 1.0 + ao).clamp(0.0, 1.0) } else { 1.0 };
        let r = n * (2.0 * lobes.nv) - lobes.v;
        let mut spec = self.ambient;
        if !self.env.black && self.env_scale > 0.0 {
            e += self.env.diffuse(self.env_rotation.to_env(n)) * self.env_scale;
            // Rough surfaces reflect more light from the direction of the normal.
            let a = lobes.alpha;
            let r = r.lerp(n, a * a).normalized_or(n);
            spec += self.env.specular(self.env_rotation.to_env(r), lobes.roughness) * self.env_scale;
        }
        // Light that bounces between bright surfaces makes the occlusion weaker
        // (Jimenez et al. 2016).
        let base = s.r.base;
        let bounce = |c: f32| {
            if ao < 1.0 { (((ao * (2.0404 * c - 0.3324) + (0.6417 - 4.7951 * c)) * ao + (0.6903 + 2.7552 * c)) * ao).max(ao).min(1.0) } else { 1.0 }
        };
        let diffuse_ao = vec3(bounce(base.x), bounce(base.y), bounce(base.z));
        out += lobes.diffuse * e * diffuse_ao * (1.0 - s.transmission);
        out += lobes.spec_albedo * spec * (open * horizon_fade(r, s.ng));
        if lobes.sheen != Vec3::ZERO {
            out += lobes.sheen * e * (lobes.sheen_albedo * ao) / lobes.base_weight.max(0.01);
        }
        out = out * lobes.base_weight;
        if lobes.coat > 0.0 {
            let r = lobes.coat_n * (2.0 * lobes.coat_nv) - lobes.v;
            let mut c = self.ambient;
            if !self.env.black {
                c += self.env.specular(self.env_rotation.to_env(r), lobes.coat_roughness) * self.env_scale;
            }
            out += c * (lobes.coat_albedo * open);
        }
        out
    }

    /// Direct light of all lamps. `visible` returns the part of the light that arrives.
    #[inline]
    pub fn direct_light(&self, s: &Surf, lobes: &Lobes, mut visible: impl FnMut(usize, &Lamp, Vec3) -> Vec3) -> Vec3 {
        let mut out = Vec3::ZERO;
        let min_alpha = MIN_ROUGHNESS * MIN_ROUGHNESS;
        let mut lobes = *lobes;
        lobes.diffuse = lobes.diffuse * (1.0 - s.transmission);
        for (i, lamp) in self.lamps.iter().enumerate() {
            if let LightKind::Area { .. } = lamp.kind {
                let c = area_light(lamp, s, &lobes);
                if c.max_component() > 1e-5 {
                    out += c * visible(i, lamp, (lamp.pos - s.p).normalized());
                }
                continue;
            }
            let Some(a) = lamp.arrive(s.p) else { continue };
            if a.l.dot(s.ng) <= 0.0 || a.e.max_component() < 1e-6 {
                continue;
            }
            let c = lobes.eval(a.l, min_alpha) * a.e;
            if c.max_component() > 1e-6 {
                out += c * visible(i, lamp, a.l);
            }
        }
        out
    }
}

fn bind<'a>(res: &'a Resources, id: u32) -> Mat<'a> {
    let m = res.materials.get(&id).cloned().unwrap_or_default();
    let mut maps = [None; MAP_COUNT];
    for (slot, r) in m.maps.iter() {
        let Some(&t) = res.index.get(&r.source) else { continue };
        let xf = r.transform();
        let axes = if matches!(slot, MapSlot::Normal | MapSlot::Bump) && xf != UvTransform::IDENTITY {
            xf.inverse().map(|i| [i.x.normalized(), i.y.normalized()]).filter(|a| *a != [vec2(1.0, 0.0), vec2(0.0, 1.0)])
        } else {
            None
        };
        maps[slot as usize] = Some(BoundMap {
            sampler: Sampler::new(&res.textures[t], slot.is_color(), r.wrap, r.nearest),
            xf,
            plain: xf == UvTransform::IDENTITY,
            uv_set: r.uv_set,
            channel: r.channel,
            invert: r.invert,
            over: r.over,
            axes,
        });
    }
    let has = |s: MapSlot| maps[s as usize].is_some();
    Mat {
        has_maps: maps.iter().any(Option::is_some),
        bumpy: (has(MapSlot::Normal) && m.normal_scale != 0.0) || (has(MapSlot::Bump) && m.bump_scale != 0.0),
        boxed: if let Projection::Box(s) = m.projection { Some(s) } else { None },
        maps,
        m,
    }
}

/// How many samples a texture filter takes along the longer direction of a pixel.
const PROBES: u32 = 6;

impl Mat<'_> {
    /// The UV position of a map for one of the three sides of the box projection. The images
    /// stand upright on the walls.
    fn side(f: &Frag, k: usize, size: f32) -> Vec2 {
        let p = f.local / size;
        let s = if f.local_n.axis(k) < 0.0 { -1.0 } else { 1.0 };
        match k {
            0 => vec2(-p.z * s, -p.y),
            1 => vec2(p.x, p.z * s),
            _ => vec2(p.x * s, -p.y),
        }
    }

    fn side_weights(f: &Frag) -> [f32; 3] {
        let n = f.local_n;
        // A high power gives a narrow mix between two sides.
        let w = [n.x, n.y, n.z].map(|v| {
            let v2 = v * v;
            v2 * v2 * v2
        });
        let s = w[0] + w[1] + w[2];
        if s > 0.0 { w.map(|v| v / s) } else { [0.0, 1.0, 0.0] }
    }

    #[inline]
    fn sample(&self, b: &BoundMap, f: &Frag) -> Vec4 {
        if let Some(size) = self.boxed {
            let w = Self::side_weights(f);
            let mut sum = Vec4::ZERO;
            for (k, w) in w.into_iter().enumerate() {
                if w > 0.01 {
                    let uv = Self::side(f, k, size);
                    let d = f.footprint / size;
                    sum += b.sampler.sample(b.xf.point(uv), b.xf.vector(vec2(d, 0.0)), b.xf.vector(vec2(0.0, d)), 1).extend_mul(w);
                }
            }
            return sum;
        }
        let k = (b.uv_set & 1) as usize;
        if b.plain {
            b.sampler.sample(f.uv[k], f.dx[k], f.dy[k], PROBES)
        } else {
            b.sampler.sample(b.xf.point(f.uv[k]), b.xf.vector(f.dx[k]), b.xf.vector(f.dy[k]), PROBES)
        }
    }

    /// The factor times the map, or the factor alone without a map.
    #[inline]
    pub fn scalar(&self, slot: MapSlot, f: &Frag, factor: f32, _default: Channel) -> f32 {
        match &self.maps[slot as usize] {
            None => factor,
            Some(b) => {
                let t = self.sample(b, f);
                let v = b.channel.of(t);
                let v = if b.invert { 1.0 - v } else { v };
                // Paint lies on the material: a transparent part shows the factor.
                if b.over { factor + (v - factor) * t.w } else { factor * v }
            }
        }
    }

    pub fn color(&self, slot: MapSlot, f: &Frag) -> Vec4 {
        self.maps[slot as usize].as_ref().map_or(Vec4::ONE, |b| self.sample(b, f))
    }

    #[inline]
    pub fn base_color(&self, f: &Frag) -> Vec4 {
        let c = self.m.base_color * f.color.xyz();
        match &self.maps[MapSlot::BaseColor as usize] {
            None => c.extend(f.color.w),
            Some(b) => {
                let t = self.sample(b, f);
                if b.over {
                    // The image lies on the material as paint, with its own colors.
                    c.lerp(t.xyz(), t.w).extend(f.color.w)
                } else {
                    (c * t.xyz()).extend(f.color.w * t.w)
                }
            }
        }
    }

    pub fn opacity(&self, f: &Frag) -> f32 {
        let mut a = self.m.opacity * f.color.w;
        if let Some(b) = &self.maps[MapSlot::BaseColor as usize]
            && !b.over
        {
            a *= self.sample(b, f).w;
        }
        self.scalar(MapSlot::Opacity, f, a, Channel::Luminance)
    }

    /// The normal after the normal map and the height map, and the part of the bumps that is
    /// smaller than a pixel (as a change of alpha squared).
    fn bump(&self, f: &Frag, v: Vec3) -> (Vec3, f32) {
        let mut spread = 0.0;
        if let Some(size) = self.boxed {
            return self.box_bump(f, size);
        }
        if f.t == Vec3::ZERO {
            return (f.n, 0.0);
        }
        let mut n = Vec3::ZERO;
        let to_world = |t: Vec3, axes: &Option<[Vec2; 2]>| match axes {
            None => f.t * t.x + f.b * t.y,
            // The image axes in UV space. V points down in the image, and `b` points up.
            Some([x, y]) => (f.t * x.x - f.b * x.y) * t.x + (f.b * y.y - f.t * y.x) * t.y,
        };
        let mut z = 1.0;
        if let Some(b) = &self.maps[MapSlot::Normal as usize] {
            let (t, s) = decode_normal(self.sample(b, f), self.m.normal_scale);
            n += to_world(t, &b.axes);
            z = t.z;
            spread = s;
        }
        if let Some(b) = &self.maps[MapSlot::Bump as usize] {
            let k = (b.uv_set & 1) as usize;
            let (uv, dx, dy) = (b.xf.point(f.uv[k]), b.xf.vector(f.dx[k]), b.xf.vector(f.dy[k]));
            let s = self.slope(b, uv, dx, dy);
            n += to_world(vec3(-s.x, s.y, 0.0), &b.axes) * z.max(0.05);
        }
        // Both tangents belong to the front side. Seen from the back, a bump is a hole.
        let tilt = if f.back { -n } else { n };
        let mut n = (tilt + f.n * z.max(0.02)).normalized_or(f.n);
        // A bump can turn the normal away from the viewer. Move it to the visible side.
        let c = n.dot(v);
        if c < 0.02 {
            n = (n + v * (0.02 - c)).normalized_or(f.n);
        }
        (n, spread)
    }

    /// The slope of the height map along U and V. The height is a part of one repeat.
    #[inline]
    fn slope(&self, b: &BoundMap, uv: Vec2, dx: Vec2, dy: Vec2) -> Vec2 {
        let (w, h) = b.sampler.size();
        // The distance is at least one texel, and at least half of a pixel of the picture.
        let e = vec2((dx.x.abs().max(dy.x.abs()) * 0.5).max(1.0 / w as f32), (dx.y.abs().max(dy.y.abs()) * 0.5).max(1.0 / h as f32));
        let at = |u: f32, v: f32| b.channel.of(b.sampler.sample(uv + vec2(u, v), dx, dy, 2));
        let k = self.m.bump_scale / 100.0 * if b.invert { -1.0 } else { 1.0 };
        vec2((at(e.x, 0.0) - at(-e.x, 0.0)) / (2.0 * e.x), (at(0.0, e.y) - at(0.0, -e.y)) / (2.0 * e.y)) * k
    }

    /// Normal and height maps with the box projection. Each side adds its slopes to the normal.
    fn box_bump(&self, f: &Frag, size: f32) -> (Vec3, f32) {
        let w = Self::side_weights(f);
        let base = f.local_n.normalized_or(Vec3::Y);
        let mut sum = Vec3::ZERO;
        let mut spread = 0.0;
        for (k, w) in w.into_iter().enumerate() {
            if w <= 0.01 {
                continue;
            }
            let uv = Self::side(f, k, size);
            let d = f.footprint / size;
            let (dx, dy) = (vec2(d, 0.0), vec2(0.0, d));
            let mut slope = Vec2::ZERO;
            if let Some(b) = &self.maps[MapSlot::Normal as usize] {
                let (t, s) = decode_normal(b.sampler.sample(b.xf.point(uv), b.xf.vector(dx), b.xf.vector(dy), 1), self.m.normal_scale);
                slope += vec2(t.x, t.y) / t.z.max(0.05);
                spread += s * w;
            }
            if let Some(b) = &self.maps[MapSlot::Bump as usize] {
                let s = self.slope(b, b.xf.point(uv), b.xf.vector(dx), b.xf.vector(dy));
                slope += vec2(-s.x, s.y);
            }
            let s = if base.axis(k) < 0.0 { -1.0 } else { 1.0 };
            // The directions of U and -V on this side, as in `side`.
            let (u, up) = match k {
                0 => (vec3(0.0, 0.0, -s), Vec3::Y),
                1 => (Vec3::X, vec3(0.0, 0.0, -s)),
                _ => (vec3(s, 0.0, 0.0), Vec3::Y),
            };
            sum += (u * slope.x + up * slope.y) * w;
        }
        // Local directions are enough here, because the slopes are small numbers.
        let bent = (base + sum).normalized_or(base);
        let turned = f.n + (bent - base * base.dot(bent)).rotate_like(base, f.n);
        (turned.normalized_or(f.n), spread)
    }
}

/// The tangent space normal of a pixel. Mip levels shorten the vector where the normals differ.
/// The length gives the roughness that is lost (Toksvig 2005).
#[inline]
fn decode_normal(p: Vec4, scale: f32) -> (Vec3, f32) {
    let t = vec3(p.x * 2.0 - 1.0, p.y * 2.0 - 1.0, p.z * 2.0 - 1.0);
    let len = t.length();
    let mut t = if len > 1e-3 { t / len } else { Vec3::Z };
    let spread = if len < 0.995 && len > 1e-3 { ((1.0 - len) / len * 2.0).min(0.5) } else { 0.0 };
    t.x *= scale;
    t.y *= scale;
    (t, spread * scale * scale)
}

trait Extra {
    fn extend_mul(self, k: f32) -> Self;
}

impl Extra for Vec4 {
    #[inline(always)]
    fn extend_mul(self, k: f32) -> Vec4 {
        self * k
    }
}

trait Turn {
    fn rotate_like(self, from: Vec3, to: Vec3) -> Vec3;
}

impl Turn for Vec3 {
    /// Applies the shortest rotation that moves `from` to `to`.
    fn rotate_like(self, from: Vec3, to: Vec3) -> Vec3 {
        let c = from.dot(to);
        if c < -0.999 {
            return -self;
        }
        let axis = from.cross(to);
        self * c + axis.cross(self) + axis * (axis.dot(self) / (1.0 + c))
    }
}

/// Diffuse and specular light of a rectangle. The diffuse part is the exact sum over the
/// rectangle with an approximation for the part below the horizon. The specular part uses the
/// point of the rectangle that is nearest to the reflection.
fn area_light(lamp: &Lamp, s: &Surf, lobes: &Lobes) -> Vec3 {
    let to = lamp.pos - s.p;
    // The light shines to one side only.
    if to.dot(lamp.axis) >= 0.0 {
        return Vec3::ZERO;
    }
    let c = [to - lamp.u - lamp.v, to + lamp.u - lamp.v, to + lamp.u + lamp.v, to - lamp.u + lamp.v].map(|v| v.normalized());
    let mut sum = Vec3::ZERO;
    for i in 0..4 {
        let (a, b) = (c[i], c[(i + 1) % 4]);
        let x = a.cross(b);
        let s = x.length();
        if s > 1e-7 {
            sum += x * (s.atan2(a.dot(b)) / s);
        }
    }
    sum = sum / (2.0 * PI);
    if sum.dot(to) < 0.0 {
        sum = -sum;
    }
    let len = sum.length();
    let form = ((len * len + sum.dot(lobes.n)) / (len + 1.0)).max(0.0);
    let mut out = lobes.diffuse * form;
    // The solid angle of the rectangle.
    let d2 = to.length_squared();
    let solid = (lamp.area() * -to.dot(lamp.axis) / (d2 * d2.sqrt())).min(2.0 * PI);
    let reflect = |n: Vec3, nv: f32, alpha: f32| -> Option<(f32, f32)> {
        let r = n * (2.0 * nv) - lobes.v;
        let k = r.dot(lamp.axis);
        let (lu, lv) = (lamp.u.length(), lamp.v.length());
        let (du, dv) = (lamp.u / lu, lamp.v / lv);
        let t = if k < -1e-4 { (to.dot(lamp.axis) / k).min(1e6) } else { 1e6 };
        let q = r * t - to;
        let q = to + du * q.dot(du).clamp(-lu, lu) + dv * q.dot(dv).clamp(-lv, lv);
        let l = q.normalized();
        let nl = n.dot(l);
        if nl <= 0.0 {
            return None;
        }
        let h = (l + lobes.v).normalized();
        let a = alpha.max(MIN_ROUGHNESS * MIN_ROUGHNESS);
        let lobe = 4.0 * PI * a * a * nv.max(0.05);
        let d = d_ggx(n.dot(h).max(0.0), n.cross(h).length_squared(), a) * v_smith(nl, nv, a) * nl;
        Some((d * solid * lobe / (solid + lobe), schlick_weight(lobes.v.dot(h).max(0.0))))
    };
    if let Some((d, f)) = reflect(lobes.n, lobes.nv, lobes.alpha) {
        out += (lobes.f0 + (Vec3::splat(lobes.f90) - lobes.f0) * f) * lobes.gain * d;
    }
    out = out * lobes.base_weight;
    if lobes.coat > 0.0
        && let Some((d, f)) = reflect(lobes.coat_n, lobes.coat_nv, lobes.coat_alpha)
    {
        out += Vec3::splat(lobes.coat * mix(0.04, 1.0, f) * d);
    }
    out * lamp.color
}
