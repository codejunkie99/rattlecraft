//! The scene of a 3D layer: a tree of objects, materials, textures, lights and a camera.
//!
//! The scene is right-handed, Y points up, and the default camera looks along -Z. All parts
//! have stable ids. Large parts are in `Arc`, so a copy for undo is cheap.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::env::{EnvKind, Environment};
use super::material::Material;
use super::math::{Aabb, Mat4, Quat, Ray, Vec2, Vec3, Vec4, vec2, vec3};
use super::mesh::{MAX_TRIANGLES, MAX_VERTICES, Mesh};
use super::texture::{HdrImage, MAX_TEXTURE_BYTES, MapSource, Texture};

pub const MAX_NODES: usize = 20_000;
pub const MAX_MATERIALS: usize = 10_000;
pub const MAX_TEXTURES: usize = 4_000;
pub const MAX_LIGHTS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum LightKind {
    Directional,
    Point,
    /// Angles from the axis in degrees.
    Spot {
        inner: f32,
        outer: f32,
    },
    /// A rectangle that shines along -Z of the node.
    Area {
        width: f32,
        height: f32,
    },
    /// The same light from all directions, without shadow.
    Ambient,
}

impl LightKind {
    pub const NAMES: &'static [&'static str] = &["directional", "point", "spot", "area", "ambient"];

    pub fn name(&self) -> &'static str {
        match self {
            LightKind::Directional => "directional",
            LightKind::Point => "point",
            LightKind::Spot { .. } => "spot",
            LightKind::Area { .. } => "area",
            LightKind::Ambient => "ambient",
        }
    }
}

/// A light shines along -Z of its node.
///
/// Intensity 1 makes a white matte surface white, if the surface faces the light: at any
/// distance for directional and ambient light, at the distance 1 for point and spot lights.
/// For an area light, the intensity is the brightness of the rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Light {
    #[serde(flatten)]
    pub kind: LightKind,
    /// Linear light.
    pub color: Vec3,
    pub intensity: f32,
    pub shadow: bool,
    /// The size of the light for soft shadows: an angle in degrees for a directional light, a
    /// radius for point and spot lights. An area light uses its own size.
    pub softness: f32,
    /// The light ends at this distance. 0 means no limit.
    #[serde(default)]
    pub range: f32,
}

impl Default for Light {
    fn default() -> Self {
        Light { kind: LightKind::Directional, color: Vec3::ONE, intensity: 1.0, shadow: true, softness: 2.0, range: 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum NodeKind {
    Group,
    Mesh {
        mesh: u32,
        /// One material id for each slot of the mesh.
        materials: Vec<u32>,
        #[serde(default = "yes", rename = "castShadow")]
        cast_shadow: bool,
    },
    Light {
        light: Light,
    },
    /// A saved view. [`Scene::camera`] is the active view.
    Camera {
        camera: Camera,
    },
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub parent: Option<u32>,
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(flatten)]
    pub kind: NodeKind,
}

impl Node {
    pub fn matrix(&self) -> Mat4 {
        Mat4::trs(self.translation, self.rotation, self.scale)
    }

    pub fn set_matrix(&mut self, m: &Mat4) {
        (self.translation, self.rotation, self.scale) = m.decompose();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Projection {
    #[default]
    Perspective,
    Orthographic,
}

/// A camera that turns around a target. Angles are in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Camera {
    pub target: Vec3,
    /// 0 looks along -Z. Positive values move the camera to +X.
    pub yaw: f32,
    /// Positive values move the camera up.
    pub pitch: f32,
    pub roll: f32,
    pub distance: f32,
    pub projection: Projection,
    /// Vertical field of view. An orthographic view shows the height that a perspective view
    /// shows at the target, so a change of the projection keeps the size of the object.
    pub fov: f32,
    /// Diameter of the lens in percent of the focus distance. 0 makes all objects sharp.
    pub aperture: f32,
    /// The distance of the sharp plane. 0 is the distance of the target.
    pub focus: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            target: Vec3::ZERO,
            yaw: 25.0,
            pitch: 18.0,
            roll: 0.0,
            distance: 5.0,
            projection: Projection::Perspective,
            fov: 35.0,
            aperture: 0.0,
            focus: 0.0,
        }
    }
}

pub const FOV_RANGE: (f32, f32) = (1.0, 170.0);

impl Camera {
    /// The axes of the camera: right, up, and back (away from the scene).
    pub fn axes(&self) -> (Vec3, Vec3, Vec3) {
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        let back = vec3(cp * sy, sp, cp * cy);
        let right = vec3(cy, 0.0, -sy);
        let up = back.cross(right);
        if self.roll == 0.0 {
            return (right, up, back);
        }
        let (sr, cr) = self.roll.to_radians().sin_cos();
        (right * cr + up * sr, up * cr - right * sr, back)
    }

    pub fn eye(&self) -> Vec3 {
        self.target + self.axes().2 * self.distance
    }

    /// The distance of the sharp plane from the camera.
    pub fn focus_distance(&self) -> f32 {
        if self.focus > 0.0 { self.focus } else { self.distance }
    }

    pub fn tan_half_fov(&self) -> f32 {
        (self.fov.clamp(FOV_RANGE.0, FOV_RANGE.1).to_radians() * 0.5).tan()
    }

    /// Turns around the target. The camera cannot go over the pole.
    pub fn orbit(&mut self, yaw: f32, pitch: f32) {
        self.yaw = (self.yaw + yaw + 180.0).rem_euclid(360.0) - 180.0;
        self.pitch = (self.pitch + pitch).clamp(-90.0, 90.0);
    }

    /// Moves the camera and the target. `dx` and `dy` are parts of the image height. A
    /// positive `dx` moves the picture to the right, a positive `dy` moves it down.
    pub fn pan(&mut self, dx: f32, dy: f32) {
        let (r, u, _) = self.axes();
        let height = 2.0 * self.distance * self.tan_half_fov();
        self.target += (u * dy - r * dx) * height;
    }

    /// Changes the distance. A factor below 1 goes nearer to the target.
    pub fn dolly(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(1e-4, 1e7);
    }

    /// Moves values into their range. `false` means that a number is not finite.
    pub fn check(&mut self) -> bool {
        let ok = self.target.is_finite()
            && [self.yaw, self.pitch, self.roll, self.distance, self.fov, self.aperture, self.focus].iter().all(|v| v.is_finite());
        if !ok {
            *self = Camera::default();
        }
        self.target = self.target.clamp(-1e7, 1e7);
        self.pitch = self.pitch.clamp(-90.0, 90.0);
        self.distance = self.distance.clamp(1e-4, 1e7);
        self.fov = self.fov.clamp(FOV_RANGE.0, FOV_RANGE.1);
        self.aperture = self.aperture.clamp(0.0, 50.0);
        self.focus = self.focus.clamp(0.0, 1e7);
        ok
    }

    /// The camera of a view matrix, as in a glTF file. `focus` is a point that the camera
    /// should turn around.
    pub fn from_matrix(m: &Mat4, focus: Vec3, fov: f32, projection: Projection) -> Camera {
        let eye = m.point(Vec3::ZERO);
        let back = m.vector(Vec3::Z).normalized_or(Vec3::Z);
        let up = m.vector(Vec3::Y).normalized_or(Vec3::Y);
        let distance = (eye - focus).dot(back).max(1e-3);
        let pitch = back.y.clamp(-1.0, 1.0).asin().to_degrees();
        let yaw = if back.x.abs() + back.z.abs() > 1e-6 {
            back.x.atan2(back.z)
        } else {
            // The camera looks straight down or up. The up direction gives the angle.
            let u = up * -back.y.signum();
            u.x.atan2(u.z)
        }
        .to_degrees();
        let mut c = Camera { target: eye - back * distance, yaw, pitch, roll: 0.0, distance, projection, fov, aperture: 0.0, focus: 0.0 };
        let (r0, u0, _) = c.axes();
        c.roll = (-up.dot(r0)).atan2(up.dot(u0)).to_degrees();
        c
    }
}

/// A camera for an image size, with matrices.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub w: u32,
    pub h: u32,
    pub eye: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub back: Vec3,
    pub ortho: bool,
    /// Half of the visible size at the distance 1 (perspective), or in the scene (orthographic).
    pub half: Vec2,
    pub near: f32,
    pub far: f32,
    pub view_proj: Mat4,
    pub distance: f32,
    /// Moves the picture for a point of the lens that is not in the middle.
    pub shift: Vec2,
}

impl View {
    pub fn new(c: &Camera, w: u32, h: u32, scene: &Aabb) -> View {
        let (right, up, back) = c.axes();
        let eye = c.target + back * c.distance;
        let t = c.tan_half_fov();
        let aspect = w.max(1) as f32 / h.max(1) as f32;
        let ortho = c.projection == Projection::Orthographic;
        let half = if ortho { vec2(t * c.distance * aspect, t * c.distance) } else { vec2(t * aspect, t) };
        // An orthographic view has no position, so objects behind `eye` are visible too.
        let reach = scene.radius() + (scene.center() - eye).length() + c.distance;
        let (near, far) = if ortho { (-reach, reach) } else { (c.distance * 1e-3, f32::INFINITY) };
        let proj = if ortho { Mat4::orthographic_reversed(half.x, half.y, near, far) } else { Mat4::perspective_reversed(t, aspect, near) };
        let view_proj = proj.mul(&Mat4::view(eye, right, up, back));
        View { w, h, eye, right, up, back, ortho, half, near, far, view_proj, distance: c.distance, shift: Vec2::ZERO }
    }

    /// The view from another point of the lens. Objects at the distance `focus` stay at their
    /// place in the picture. `jitter` moves the picture by a part of a pixel.
    pub fn through_lens(&self, lens: Vec2, focus: f32, jitter: Vec2) -> View {
        let mut v = *self;
        v.eye = self.eye + self.right * lens.x + self.up * lens.y;
        let pixel = vec2(2.0 * self.half.x / self.w as f32, 2.0 * self.half.y / self.h as f32);
        v.shift = vec2(lens.x / focus + jitter.x * pixel.x, lens.y / focus + jitter.y * pixel.y);
        let axis = |x: f32, y: f32, z: f32, w: f32| Vec4 { x, y, z, w };
        let shear =
            Mat4 { cols: [axis(1.0, 0.0, 0.0, 0.0), axis(0.0, 1.0, 0.0, 0.0), axis(-v.shift.x, -v.shift.y, 1.0, 0.0), axis(0.0, 0.0, 0.0, 1.0)] };
        let proj = Mat4::perspective_reversed(self.half.y, self.half.x / self.half.y, self.near);
        v.view_proj = proj.mul(&shear.mul(&Mat4::view(v.eye, v.right, v.up, v.back)));
        v
    }

    /// The ray through a position of the image in pixels. The length of the direction is 1
    /// along the view axis, so `t` is the depth.
    #[inline]
    pub fn ray(&self, x: f32, y: f32) -> Ray {
        let nx = (x / self.w as f32 * 2.0 - 1.0) * self.half.x - self.shift.x;
        let ny = (1.0 - y / self.h as f32 * 2.0) * self.half.y - self.shift.y;
        if self.ortho {
            Ray { origin: self.eye + self.right * nx + self.up * ny - self.back * self.near, dir: -self.back }
        } else {
            Ray { origin: self.eye, dir: self.right * nx + self.up * ny - self.back }
        }
    }

    /// The matrix from the scene to homogeneous pixel coordinates: x and y in pixels times w.
    pub fn to_pixels(&self) -> Mat4 {
        let (w, h) = (self.w as f32, self.h as f32);
        let m = Mat4 {
            cols: [
                Vec4 { x: w * 0.5, y: 0.0, z: 0.0, w: 0.0 },
                Vec4 { x: 0.0, y: -h * 0.5, z: 0.0, w: 0.0 },
                Vec4 { x: 0.0, y: 0.0, z: 1.0, w: 0.0 },
                Vec4 { x: w * 0.5, y: h * 0.5, z: 0.0, w: 1.0 },
            ],
        };
        m.mul(&self.view_proj)
    }

    /// The pixel position and the depth of a point. `None` if it is behind the camera.
    pub fn project(&self, p: Vec3) -> Option<(Vec2, f32)> {
        let d = (self.eye - p).dot(self.back);
        let v = p - self.eye;
        let k = if self.ortho { 1.0 } else { d };
        if !self.ortho && d <= self.near {
            return None;
        }
        let x = (v.dot(self.right) + d * self.shift.x) / (k * self.half.x);
        let y = (v.dot(self.up) + d * self.shift.y) / (k * self.half.y);
        Some((vec2((x * 0.5 + 0.5) * self.w as f32, (0.5 - y * 0.5) * self.h as f32), d))
    }

    /// Size of one pixel at a point of the scene.
    pub fn pixel_size(&self, p: Vec3) -> f32 {
        let k = if self.ortho { 1.0 } else { (self.eye - p).dot(self.back).max(self.near) };
        2.0 * self.half.y * k / self.h as f32
    }

    /// The direction from a point to the camera.
    #[inline(always)]
    pub fn to_eye(&self, p: Vec3) -> Vec3 {
        if self.ortho { self.back } else { (self.eye - p).normalized_or(self.back) }
    }
}

/// An invisible floor that shows the shadow and the reflection of the objects.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Ground {
    pub visible: bool,
    /// Uses the lowest point of the scene as the height.
    pub auto_height: bool,
    pub height: f32,
    /// 0 to 1.
    pub shadow: f32,
    /// 0 to 1.
    pub reflection: f32,
    /// Roughness of the reflection, 0 to 1.
    pub roughness: f32,
}

impl Default for Ground {
    fn default() -> Self {
        Ground { visible: true, auto_height: true, height: 0.0, shadow: 0.8, reflection: 0.0, roughness: 0.15 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ViewMode {
    #[default]
    Shaded,
    /// All edges, also the hidden edges.
    Wireframe,
    ShadedWireframe,
    Normals,
    Uv,
    Depth,
}

impl ViewMode {
    pub const NAMES: &'static [&'static str] = &["shaded", "wireframe", "shadedWireframe", "normals", "uv", "depth"];
    pub const ALL: [ViewMode; 6] =
        [ViewMode::Shaded, ViewMode::Wireframe, ViewMode::ShadedWireframe, ViewMode::Normals, ViewMode::Uv, ViewMode::Depth];

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToneMap {
    None,
    /// Keeps the colors of materials and compresses only highlights (Khronos PBR Neutral).
    #[default]
    Neutral,
    Filmic,
    Aces,
}

impl ToneMap {
    pub const NAMES: &'static [&'static str] = &["none", "neutral", "filmic", "aces"];
    pub const ALL: [ToneMap; 4] = [ToneMap::None, ToneMap::Neutral, ToneMap::Filmic, ToneMap::Aces];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShadowMode {
    Off,
    /// Depth maps from the lights, with a filter.
    #[default]
    Map,
    /// Rays to the lights. Slower, and soft shadows depend on the distance.
    Ray,
}

impl ShadowMode {
    pub const NAMES: &'static [&'static str] = &["off", "map", "ray"];
    pub const ALL: [ShadowMode; 3] = [ShadowMode::Off, ShadowMode::Map, ShadowMode::Ray];
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RenderSettings {
    pub mode: ViewMode,
    /// Samples for each pixel at edges: 1, 4 or 8.
    pub samples: u32,
    /// Exposure in stops.
    pub exposure: f32,
    pub tone: ToneMap,
    pub shadows: ShadowMode,
    /// Strength of the ambient occlusion, 0 to 1.
    pub occlusion: f32,
    /// Radius of the ambient occlusion in percent of the size of the scene.
    pub occlusion_radius: f32,
    /// Adds less than one 8-bit step of a fixed pattern, so that soft gradients show no steps.
    pub dither: bool,
    /// The number of points on the lens for a camera with an aperture.
    pub lens_samples: u32,
}

impl Default for RenderSettings {
    fn default() -> Self {
        RenderSettings {
            mode: ViewMode::Shaded,
            samples: 4,
            exposure: 0.0,
            tone: ToneMap::Neutral,
            shadows: ShadowMode::Map,
            occlusion: 0.7,
            occlusion_radius: 8.0,
            dither: true,
            lens_samples: 32,
        }
    }
}

impl RenderSettings {
    pub fn sanitize(&mut self) {
        let d = RenderSettings::default();
        let fix = |v: &mut f32, lo: f32, hi: f32, def: f32| *v = if v.is_finite() { v.clamp(lo, hi) } else { def };
        fix(&mut self.exposure, -16.0, 16.0, d.exposure);
        fix(&mut self.occlusion, 0.0, 1.0, d.occlusion);
        fix(&mut self.occlusion_radius, 0.1, 100.0, d.occlusion_radius);
        self.lens_samples = self.lens_samples.clamp(4, 256);
        self.samples = match self.samples {
            0..=1 => 1,
            2..=4 => 4,
            _ => 8,
        };
    }
}

#[derive(Clone, Debug)]
pub struct Scene {
    pub name: String,
    pub nodes: Vec<Node>,
    pub meshes: BTreeMap<u32, Arc<Mesh>>,
    pub materials: BTreeMap<u32, Arc<Material>>,
    pub textures: BTreeMap<u32, Arc<Texture>>,
    /// Panorama images for the environment.
    pub panoramas: BTreeMap<u32, Arc<HdrImage>>,
    pub camera: Camera,
    pub environment: Environment,
    pub ground: Ground,
    pub settings: RenderSettings,
    pub next_id: u32,
}

impl Default for Scene {
    fn default() -> Self {
        Scene {
            name: "Scene".into(),
            nodes: Vec::new(),
            meshes: BTreeMap::new(),
            materials: BTreeMap::new(),
            textures: BTreeMap::new(),
            panoramas: BTreeMap::new(),
            camera: Camera::default(),
            environment: Environment::default(),
            ground: Ground::default(),
            settings: RenderSettings::default(),
            next_id: 1,
        }
    }
}

impl Scene {
    /// An empty scene with one light that makes a shadow.
    pub fn with_light() -> Scene {
        let mut s = Scene::default();
        let light = Light { intensity: 1.6, ..Light::default() };
        s.add_node("Key Light", None, NodeKind::Light { light });
        s.nodes[0].rotation = light_rotation(-40.0, 50.0);
        s.nodes[0].translation = vec3(-2.0, 3.0, 2.0);
        s
    }

    pub fn new_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: u32) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn add_node(&mut self, name: impl Into<String>, parent: Option<u32>, kind: NodeKind) -> u32 {
        let id = self.new_id();
        self.nodes.push(Node {
            id,
            name: name.into(),
            parent,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            visible: true,
            kind,
        });
        id
    }

    pub fn add_material(&mut self, m: Material) -> u32 {
        let id = self.new_id();
        self.materials.insert(id, Arc::new(m));
        id
    }

    pub fn add_texture(&mut self, t: Texture) -> u32 {
        let id = self.new_id();
        self.textures.insert(id, Arc::new(t));
        id
    }

    /// Adds a mesh with one node. Missing materials become a copy of the last material.
    pub fn add_mesh(&mut self, name: impl Into<String>, parent: Option<u32>, mut mesh: Mesh, materials: Vec<u32>) -> u32 {
        mesh.ensure_slots();
        let slots = mesh.slots.len();
        let id = self.new_id();
        self.meshes.insert(id, Arc::new(mesh));
        let mut materials = materials;
        if materials.is_empty() {
            materials.push(self.add_material(Material::default()));
        }
        let last = materials[materials.len() - 1];
        materials.resize(slots, last);
        self.add_node(name, parent, NodeKind::Mesh { mesh: id, materials, cast_shadow: true })
    }

    pub fn children(&self, id: u32) -> impl Iterator<Item = &Node> {
        self.nodes.iter().filter(move |n| n.parent == Some(id))
    }

    /// The node and all nodes below it.
    pub fn subtree(&self, id: u32) -> BTreeSet<u32> {
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        for n in &self.nodes {
            if let Some(p) = n.parent {
                children.entry(p).or_default().push(n.id);
            }
        }
        let mut out = BTreeSet::from([id]);
        let mut stack = vec![id];
        while let Some(i) = stack.pop() {
            for &c in children.get(&i).into_iter().flatten() {
                if out.insert(c) {
                    stack.push(c);
                }
            }
        }
        out
    }

    pub fn remove_node(&mut self, id: u32) -> usize {
        let gone = self.subtree(id);
        let before = self.nodes.len();
        self.nodes.retain(|n| !gone.contains(&n.id));
        self.prune();
        before - self.nodes.len()
    }

    /// Removes meshes, materials and textures that nothing uses.
    pub fn prune(&mut self) {
        let (mut meshes, mut mats) = (BTreeSet::new(), BTreeSet::new());
        for n in &self.nodes {
            if let NodeKind::Mesh { mesh, materials, .. } = &n.kind {
                meshes.insert(*mesh);
                mats.extend(materials.iter().copied());
            }
        }
        self.meshes.retain(|id, _| meshes.contains(id));
        self.materials.retain(|id, _| mats.contains(id));
        let used: BTreeSet<u32> = self
            .materials
            .values()
            .flat_map(|m| m.maps.iter())
            .filter_map(|(_, m)| if let MapSource::Texture(id) = m.source { Some(id) } else { None })
            .collect();
        self.textures.retain(|id, _| used.contains(id));
        let hdr = if let EnvKind::Image { hdr, .. } = self.environment.source { hdr } else { None };
        self.panoramas.retain(|id, _| Some(*id) == hdr);
    }

    /// The matrix and the visibility of each node, with all parents.
    pub fn world(&self) -> HashMap<u32, (Mat4, bool)> {
        let index: HashMap<u32, usize> = self.nodes.iter().enumerate().map(|(i, n)| (n.id, i)).collect();
        let mut out: HashMap<u32, (Mat4, bool)> = HashMap::with_capacity(self.nodes.len());
        let mut chain = Vec::new();
        for n in &self.nodes {
            // Go up to a node with a known matrix, then come back. A loop in a damaged file
            // ends the way up.
            let mut at = Some(n.id);
            chain.clear();
            while let Some(id) = at {
                if out.contains_key(&id) || chain.len() > self.nodes.len() {
                    break;
                }
                let Some(&i) = index.get(&id) else {
                    at = None;
                    break;
                };
                chain.push(i);
                at = self.nodes[i].parent;
            }
            let mut m = at.and_then(|id| out.get(&id).copied()).unwrap_or((Mat4::IDENTITY, true));
            for &i in chain.iter().rev() {
                let n = &self.nodes[i];
                m = (m.0.mul(&n.matrix()), m.1 && n.visible);
                out.insert(n.id, m);
            }
        }
        out
    }

    /// The matrix of one node, with all parents.
    pub fn world_of(&self, id: u32) -> Mat4 {
        let mut m = Mat4::IDENTITY;
        let mut at = self.node(id);
        let mut steps = 0;
        while let Some(n) = at {
            m = n.matrix().mul(&m);
            steps += 1;
            at = n.parent.filter(|_| steps <= self.nodes.len()).and_then(|p| self.node(p));
        }
        m
    }

    /// The box around all visible meshes.
    pub fn bounds(&self) -> Aabb {
        let world = self.world();
        let mut b = Aabb::EMPTY;
        for n in &self.nodes {
            if let (NodeKind::Mesh { mesh, .. }, Some((m, true))) = (&n.kind, world.get(&n.id))
                && let Some(mesh) = self.meshes.get(mesh)
            {
                b = b.union(&tight_bounds(mesh, m));
            }
        }
        b
    }

    /// The box around one node with everything below it.
    pub fn bounds_of(&self, id: u32) -> Aabb {
        let (set, world) = (self.subtree(id), self.world());
        let mut b = Aabb::EMPTY;
        for n in self.nodes.iter().filter(|n| set.contains(&n.id)) {
            if let (NodeKind::Mesh { mesh, .. }, Some((m, _))) = (&n.kind, world.get(&n.id))
                && let Some(mesh) = self.meshes.get(mesh)
            {
                b = b.union(&tight_bounds(mesh, m));
            }
        }
        b
    }

    pub fn ground_height(&self, bounds: &Aabb) -> f32 {
        if self.ground.auto_height && !bounds.is_empty() { bounds.min.y } else { self.ground.height }
    }

    /// Moves the camera so that the box fits in the image, and keeps the direction.
    pub fn frame(&mut self, b: &Aabb, aspect: f32) {
        if b.is_empty() {
            return;
        }
        let c = &mut self.camera;
        let (right, up, back) = c.axes();
        let t = c.tan_half_fov();
        let center = b.center();
        // The smallest distance at which each corner is inside the image.
        let mut d = 1e-4f32;
        for p in b.corners() {
            let v = p - center;
            let (x, y, z) = (v.dot(right).abs(), v.dot(up).abs(), v.dot(back));
            let k = (x / (t * aspect.max(1e-3))).max(y / t);
            d = d.max(if c.projection == Projection::Perspective { k + z } else { k });
        }
        c.target = center;
        c.distance = (d * 1.15).clamp(1e-4, 1e7);
    }

    pub fn triangle_count(&self) -> usize {
        self.nodes
            .iter()
            .filter_map(|n| if let NodeKind::Mesh { mesh, .. } = &n.kind { self.meshes.get(mesh) } else { None })
            .map(|m| m.triangles.len())
            .sum()
    }

    /// Checks the limits and the references of a scene from a file.
    pub fn check(&mut self) -> Result<(), String> {
        if self.nodes.len() > MAX_NODES || self.materials.len() > MAX_MATERIALS || self.textures.len() > MAX_TEXTURES {
            return Err(format!(
                "The scene is too large. The limits are {MAX_NODES} objects, {MAX_MATERIALS} materials and {MAX_TEXTURES} textures."
            ));
        }
        let ids: BTreeSet<u32> = self.nodes.iter().map(|n| n.id).collect();
        if ids.len() != self.nodes.len() {
            return Err("Two objects of the scene have the same id".into());
        }
        let vertices: usize = self.meshes.values().map(|m| m.positions.len()).sum();
        if vertices > MAX_VERTICES || self.meshes.values().map(|m| m.triangles.len()).sum::<usize>() > MAX_TRIANGLES {
            return Err(format!("The scene has more than {MAX_VERTICES} vertices or {MAX_TRIANGLES} triangles"));
        }
        if self.triangle_count() > MAX_TRIANGLES * 4 {
            return Err("The scene repeats its meshes too many times".into());
        }
        if self.textures.values().map(|t| t.memory()).sum::<u64>() > MAX_TEXTURE_BYTES {
            return Err("The textures of the scene need too much memory".into());
        }
        if self.nodes.iter().filter(|n| matches!(n.kind, NodeKind::Light { .. })).count() > MAX_LIGHTS {
            return Err(format!("The scene has more than {MAX_LIGHTS} lights"));
        }
        for m in self.meshes.values() {
            m.check()?;
        }
        let mut fallback = None;
        for i in 0..self.nodes.len() {
            let n = &mut self.nodes[i];
            if !(n.translation.is_finite()
                && n.scale.is_finite()
                && [n.rotation.x, n.rotation.y, n.rotation.z, n.rotation.w].iter().all(|v| v.is_finite()))
            {
                return Err(format!("The object {} has a position that is not finite", n.name));
            }
            n.translation = n.translation.clamp(-1e9, 1e9);
            n.scale = n.scale.clamp(-1e6, 1e6);
            n.rotation = n.rotation.normalized();
            if n.parent.is_some_and(|p| !ids.contains(&p) || p == n.id) {
                n.parent = None;
            }
            match &mut n.kind {
                NodeKind::Mesh { mesh, materials, .. } => {
                    let Some(m) = self.meshes.get(mesh) else { return Err(format!("The object {} has no mesh", n.name)) };
                    let slots = m.slots.len();
                    materials.truncate(slots);
                    let missing = materials.len() < slots || materials.iter().any(|k| !self.materials.contains_key(k));
                    if missing {
                        let id = *fallback.get_or_insert_with(|| {
                            let id = self.next_id;
                            self.next_id = self.next_id.wrapping_add(1).max(1);
                            self.materials.insert(id, Arc::new(Material::default()));
                            id
                        });
                        for k in materials.iter_mut() {
                            if !self.materials.contains_key(k) {
                                *k = id;
                            }
                        }
                        materials.resize(slots, id);
                    }
                }
                NodeKind::Light { light } => sanitize_light(light),
                NodeKind::Camera { camera } => {
                    camera.check();
                }
                NodeKind::Group => {}
            }
        }
        self.break_loops();
        for m in self.materials.values_mut() {
            Arc::make_mut(m).sanitize();
        }
        self.camera.check();
        self.settings.sanitize();
        let g = &mut self.ground;
        for (v, lo, hi) in [(&mut g.height, -1e7, 1e7), (&mut g.shadow, 0.0, 1.0), (&mut g.reflection, 0.0, 1.0), (&mut g.roughness, 0.0, 1.0)] {
            *v = if v.is_finite() { v.clamp(lo, hi) } else { 0.0 };
        }
        sanitize_environment(&mut self.environment);
        Ok(())
    }

    /// A node must not be its own parent, also not over several steps. The first node of a loop
    /// in the list loses its parent, because a group normally comes before its children.
    fn break_loops(&mut self) {
        let index: HashMap<u32, usize> = self.nodes.iter().enumerate().map(|(i, n)| (n.id, i)).collect();
        // 0: not seen, 1: on the current way up, 2: done.
        let mut state = vec![0u8; self.nodes.len()];
        for start in 0..self.nodes.len() {
            let mut way = Vec::new();
            let mut at = start;
            loop {
                if state[at] == 2 {
                    break;
                }
                state[at] = 1;
                way.push(at);
                match self.nodes[at].parent.and_then(|p| index.get(&p).copied()) {
                    Some(p) if state[p] == 1 => {
                        let first = way.iter().skip_while(|i| **i != p).min().copied().unwrap_or(at);
                        self.nodes[first].parent = None;
                        break;
                    }
                    Some(p) => at = p,
                    None => break,
                }
            }
            way.iter().for_each(|&i| state[i] = 2);
        }
    }
}

/// The box around a transformed mesh. For a rotated mesh, the box around the box is too large,
/// so this function reads the vertices when there are not too many.
pub fn tight_bounds(mesh: &Mesh, m: &Mat4) -> Aabb {
    let u = m.upper3();
    let aligned = [u.cols[0], u.cols[1], u.cols[2]].iter().all(|c| [c.x, c.y, c.z].iter().filter(|v| v.abs() > 1e-6).count() <= 1);
    if aligned || mesh.positions.len() > 200_000 {
        mesh.bounds().transformed(m)
    } else {
        Aabb::from_points(mesh.positions.iter().map(|p| m.point(*p)))
    }
}

pub fn sanitize_light(l: &mut Light) {
    let fix = |v: &mut f32, lo: f32, hi: f32, def: f32| *v = if v.is_finite() { v.clamp(lo, hi) } else { def };
    if !l.color.is_finite() {
        l.color = Vec3::ONE;
    }
    l.color = l.color.clamp(0.0, 1.0);
    fix(&mut l.intensity, 0.0, 1e6, 1.0);
    fix(&mut l.softness, 0.0, 1e4, 0.0);
    fix(&mut l.range, 0.0, 1e7, 0.0);
    match &mut l.kind {
        LightKind::Spot { inner, outer } => {
            fix(outer, 0.1, 89.0, 45.0);
            fix(inner, 0.0, *outer, 0.0);
        }
        LightKind::Area { width, height } => {
            fix(width, 1e-4, 1e5, 1.0);
            fix(height, 1e-4, 1e5, 1.0);
        }
        _ => {}
    }
}

fn sanitize_environment(e: &mut Environment) {
    let fix = |v: &mut f32, lo: f32, hi: f32, def: f32| *v = if v.is_finite() { v.clamp(lo, hi) } else { def };
    let color = |c: &mut Vec3| *c = if c.is_finite() { c.clamp(0.0, 1e4) } else { Vec3::ZERO };
    fix(&mut e.intensity, 0.0, 1e4, 1.0);
    fix(&mut e.rotation, -3600.0, 3600.0, 0.0);
    match &mut e.source {
        EnvKind::Color { color: c } => color(c),
        EnvKind::Gradient { top, horizon, bottom } => [top, horizon, bottom].into_iter().for_each(color),
        EnvKind::Studio { preset } => *preset = (*preset).min(super::env::STUDIOS.len() - 1),
        EnvKind::Sky { elevation, azimuth, haze, sun, ground } => {
            fix(elevation, -90.0, 90.0, 45.0);
            fix(azimuth, -3600.0, 3600.0, 0.0);
            fix(haze, 0.0, 1.0, 0.1);
            fix(sun, 0.0, 10.0, 1.0);
            *ground = if ground.is_finite() { ground.clamp(0.0, 1.0) } else { Vec3::splat(0.2) };
        }
        EnvKind::None | EnvKind::Image { .. } => {}
    }
    match &mut e.backdrop {
        super::env::Backdrop::Color(c) => color(c),
        super::env::Backdrop::Environment(b) => fix(b, 0.0, 1.0, 0.0),
        super::env::Backdrop::Transparent => {}
    }
}

/// The rotation of a light that comes from a direction. Azimuth 0 is the +Z side.
pub fn light_rotation(azimuth: f32, elevation: f32) -> Quat {
    // The light shines along -Z of the node, so +Z of the node points to the light.
    Quat::from_axis_angle(Vec3::Y, azimuth.to_radians()).mul(Quat::from_axis_angle(Vec3::X, -elevation.to_radians()))
}

/// The azimuth and the elevation of a light from its direction to the light.
pub fn light_angles(to_light: Vec3) -> (f32, f32) {
    let d = to_light.normalized_or(Vec3::Z);
    (d.x.atan2(d.z).to_degrees(), d.y.clamp(-1.0, 1.0).asin().to_degrees())
}

#[cfg(test)]
mod tests {
    use super::super::primitives;
    use super::*;

    fn close(a: Vec3, b: Vec3, tol: f32) -> bool {
        (a - b).max_abs() <= tol
    }

    #[test]
    fn rays_and_projection_agree() {
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let c = Camera {
                target: vec3(0.5, 1.0, -2.0),
                yaw: 33.0,
                pitch: -21.0,
                roll: 12.0,
                distance: 7.0,
                projection,
                fov: 50.0,
                ..Camera::default()
            };
            let v = View::new(&c, 320, 200, &Aabb { min: Vec3::splat(-3.0), max: Vec3::splat(3.0) });
            let m = v.to_pixels();
            for (x, y, t) in [(10.0, 20.0, 5.0), (160.0, 100.0, 7.0), (319.0, 5.0, 11.0)] {
                let r = v.ray(x, y);
                let p = r.at(t);
                let (q, d) = v.project(p).unwrap();
                assert!((q - vec2(x, y)).length() < 0.01, "{q:?}");
                let h = m.mul_vec4(p.extend(1.0));
                assert!((h.x / h.w - x).abs() < 0.02 && (h.y / h.w - y).abs() < 0.02, "{h:?}");
                if projection == Projection::Perspective {
                    assert!((d - t).abs() < 1e-3 && (h.w - t).abs() < 1e-3);
                }
            }
            // The target is in the center of the image.
            assert!((v.project(c.target).unwrap().0 - vec2(160.0, 100.0)).length() < 1e-3);
        }
    }

    #[test]
    fn the_camera_moves_as_the_pointer_expects() {
        let mut c = Camera { yaw: 0.0, pitch: 0.0, ..Camera::default() };
        assert!(close(c.eye(), vec3(0.0, 0.0, 5.0), 1e-5));
        let box3 = Aabb { min: Vec3::splat(-1.0), max: Vec3::ONE };
        let before = View::new(&c, 100, 100, &box3).project(vec3(0.0, 0.0, 0.0)).unwrap().0;
        c.pan(0.1, 0.2);
        let after = View::new(&c, 100, 100, &box3).project(vec3(0.0, 0.0, 0.0)).unwrap().0;
        assert!((after - before - vec2(10.0, 20.0)).length() < 1e-3, "{after:?}");
        c.orbit(90.0, 0.0);
        assert!(c.axes().2.x > 0.999);
        c.orbit(0.0, 500.0);
        assert_eq!(c.pitch, 90.0);
        let (r, u, b) = c.axes();
        assert!(r.is_finite() && (r.cross(u) - b).max_abs() < 1e-5);
        c.dolly(0.0);
        assert!(c.distance > 0.0);
    }

    #[test]
    fn a_camera_from_a_matrix_has_the_same_axes() {
        for (yaw, pitch, roll) in [(20.0, 30.0, 0.0), (-130.0, -60.0, 25.0), (45.0, 90.0, 0.0), (10.0, -90.0, 0.0)] {
            let c = Camera { yaw, pitch, roll, target: vec3(1.0, 2.0, 3.0), ..Camera::default() };
            let (r, u, b) = c.axes();
            let e = c.eye();
            let m = Mat4 { cols: [r.extend(0.0), u.extend(0.0), b.extend(0.0), e.extend(1.0)] };
            let k = Camera::from_matrix(&m, c.target, c.fov, c.projection);
            let (r2, u2, b2) = k.axes();
            assert!(close(r, r2, 1e-3) && close(u, u2, 1e-3) && close(b, b2, 1e-3), "{yaw} {pitch} {roll}: {k:?}");
            assert!(close(k.eye(), e, 1e-3) && (k.distance - 5.0).abs() < 1e-3);
        }
    }

    #[test]
    fn parents_move_their_children_and_loops_are_removed() {
        let mut s = Scene::default();
        let g = s.add_node("Group", None, NodeKind::Group);
        let m = s.add_mesh("Box", Some(g), primitives::rounded_box(Vec3::ONE, 0.0, 1), vec![]);
        s.node_mut(g).unwrap().translation = vec3(5.0, 0.0, 0.0);
        s.node_mut(m).unwrap().translation = vec3(0.0, 1.0, 0.0);
        assert!(close(s.world_of(m).point(Vec3::ZERO), vec3(5.0, 1.0, 0.0), 1e-6));
        assert!(close(s.world()[&m].0.point(Vec3::ZERO), vec3(5.0, 1.0, 0.0), 1e-6));
        assert!(close(s.bounds().center(), vec3(5.0, 1.0, 0.0), 1e-6));
        s.node_mut(g).unwrap().visible = false;
        assert!(s.bounds().is_empty() && !s.world()[&m].1);
        s.node_mut(g).unwrap().parent = Some(m);
        // A loop does not hang, and the check removes it.
        let _ = (s.world(), s.world_of(m), s.subtree(g));
        s.check().unwrap();
        assert_eq!(s.nodes.iter().filter(|n| n.parent.is_none()).count(), 1);
        assert_eq!(s.remove_node(g), 2);
        assert!(s.meshes.is_empty() && s.materials.is_empty());
        // A node outside the loop keeps its parent, and only the first node of the loop is a root.
        let ids: Vec<u32> = (0..4).map(|i| s.add_node(format!("N{i}"), None, NodeKind::Group)).collect();
        for (child, parent) in [(0, 2), (1, 3), (2, 3), (3, 1)] {
            s.node_mut(ids[child]).unwrap().parent = Some(ids[parent]);
        }
        s.check().unwrap();
        let parents: Vec<Option<u32>> = ids.iter().map(|id| s.node(*id).unwrap().parent).collect();
        assert_eq!(parents, [Some(ids[2]), None, Some(ids[3]), Some(ids[1])]);
    }

    #[test]
    fn framing_shows_the_complete_box() {
        for projection in [Projection::Perspective, Projection::Orthographic] {
            for aspect in [0.4, 1.0, 2.5] {
                let mut s = Scene::default();
                s.camera.projection = projection;
                let b = Aabb { min: vec3(-3.0, 0.0, -1.0), max: vec3(4.0, 0.5, 9.0) };
                s.frame(&b, aspect);
                let v = View::new(&s.camera, (1000.0 * aspect) as u32, 1000, &b);
                let mut extent = 0.0f32;
                for p in b.corners() {
                    let q = v.project(p).unwrap().0;
                    let (x, y) = (q.x / v.w as f32 * 2.0 - 1.0, q.y / 500.0 - 1.0);
                    assert!(x.abs() < 1.0 && y.abs() < 1.0, "{x} {y}");
                    extent = extent.max(x.abs()).max(y.abs());
                }
                assert!(extent > 0.6, "{extent}");
            }
        }
    }

    #[test]
    fn damaged_scenes_are_repaired_or_rejected() {
        let mut s = Scene::default();
        let m = s.add_mesh("Box", None, primitives::rounded_box(Vec3::ONE, 0.0, 1), vec![]);
        if let NodeKind::Mesh { materials, .. } = &mut s.node_mut(m).unwrap().kind {
            *materials = vec![999];
        }
        s.check().unwrap();
        let NodeKind::Mesh { materials, .. } = &s.node(m).unwrap().kind else { panic!() };
        assert!(materials.len() == 6 && materials.iter().all(|i| s.materials.contains_key(i)));
        s.node_mut(m).unwrap().scale.x = f32::NAN;
        assert!(s.check().is_err());
        s.node_mut(m).unwrap().scale.x = 1.0;
        s.meshes.clear();
        assert!(s.check().is_err());
    }

    #[test]
    fn light_angles_and_rotation_are_inverse() {
        for (a, e) in [(0.0, 0.0), (-40.0, 50.0), (120.0, -30.0)] {
            let d = light_rotation(a, e).rotate(Vec3::Z);
            let (a2, e2) = light_angles(d);
            assert!((a - a2).abs() < 1e-3 && (e - e2).abs() < 1e-3, "{a2} {e2}");
        }
        assert!(light_rotation(0.0, 90.0).rotate(Vec3::Z).y > 0.999);
    }
}
