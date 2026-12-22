//! Writers for GLB, OBJ with MTL and textures, and STL.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::material::{AlphaMode, MapSlot, Material, Projection};
use super::math::{Mat4, Vec2, Vec3, vec3, vec4};
use super::mesh::Mesh;
use super::scene::{LightKind, NodeKind, Scene};
use super::stage::LayerTextures;
use super::texture::{Channel, MapRef, MapSource, Texture, Wrap, color_from_srgb8, color_to_srgb8, linear_to_srgb};
use crate::rt_core::raster::Surface;

pub struct Files {
    /// Names and contents. The first file is the model.
    pub files: Vec<(String, Vec<u8>)>,
    /// Parts of the scene that the format cannot store.
    pub notes: Vec<String>,
}

/// Writes the visible part of a scene. `ext` is glb, obj or stl.
pub fn write(scene: &Scene, layers: &LayerTextures, ext: &str, stem: &str) -> Result<Files, String> {
    if scene.triangle_count() == 0 {
        return Err("The scene has no triangles to export".into());
    }
    let mut out = match ext {
        "glb" => glb(scene, layers, stem)?,
        "obj" => obj(scene, layers, stem)?,
        "stl" => stl(scene, stem)?,
        _ => return Err(format!("The 3D export writes GLB, OBJ and STL, not \"{ext}\"")),
    };
    out.notes.sort();
    out.notes.dedup();
    Ok(out)
}

fn encode(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(rgba, w, h, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("Cannot write the PNG image: {e}"))?;
    Ok(out)
}

pub fn png(s: &Surface) -> Result<Vec<u8>, String> {
    encode(s.w, s.h, &s.data)
}

/// The file of a texture with its MIME type: the original bytes if they exist.
pub fn texture_file(t: &Texture) -> Result<(String, Vec<u8>), String> {
    match &t.source {
        Some(s) => Ok((s.mime.clone(), s.bytes.clone())),
        None => Ok(("image/png".into(), encode(t.w(), t.h(), t.data())?)),
    }
}

fn find<'a>(scene: &'a Scene, layers: &'a LayerTextures, m: &MapRef) -> Option<&'a Arc<Texture>> {
    match m.source {
        MapSource::Texture(id) => scene.textures.get(&id),
        MapSource::Layer(id) => layers.get(&id),
    }
}

/// The pixel of a texture for a pixel of an image with the size `w` x `h`.
fn texel(t: &Texture, x: u32, y: u32, w: u32, h: u32) -> [u8; 4] {
    t.pixel((x as u64 * t.w() as u64 / w as u64) as u32, (y as u64 * t.h() as u64 / h as u64) as u32)
}

/// The channel of a map for a pixel of an image with the size `w` x `h`.
fn value(t: &Texture, m: &MapRef, x: u32, y: u32, w: u32, h: u32) -> u8 {
    let p = texel(t, x, y, w, h).map(|v| v as f32 / 255.0);
    let v = (m.channel.of(vec4(p[0], p[1], p[2], p[3])) * 255.0).round() as u8;
    if m.invert { 255 - v } else { v }
}

fn combine(name: &str, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Result<Arc<Texture>, String> {
    let mut data = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h {
        for x in 0..w {
            data.extend_from_slice(&f(x, y));
        }
    }
    Ok(Arc::new(Texture::new(name, w, h, data)?))
}

fn same_place(a: &MapRef, b: &MapRef) -> bool {
    a.offset == b.offset && a.scale == b.scale && a.rotation == b.rotation && a.uv_set == b.uv_set && a.wrap == b.wrap
}

/// A normal map from a height map. `bump` is the height of white in percent of one repeat.
pub fn normal_from_height(t: &Texture, m: &MapRef, bump: f32) -> Result<Arc<Texture>, String> {
    let (w, h) = (t.w(), t.h());
    let at = |x: i64, y: i64| -> f32 { value(t, m, x.rem_euclid(w as i64) as u32, y.rem_euclid(h as i64) as u32, w, h) as f32 / 255.0 };
    let k = bump / 100.0 * 0.5;
    combine(&format!("{} normal", t.name), w, h, |x, y| {
        let (x, y) = (x as i64, y as i64);
        let dx = (at(x + 1, y) - at(x - 1, y)) * k * w as f32;
        let dy = (at(x, y + 1) - at(x, y - 1)) * k * h as f32;
        // Green points up and V points down.
        let n = vec3(-dx, dy, 1.0).normalized();
        let c = |v: f32| ((v * 0.5 + 0.5) * 255.0).round() as u8;
        [c(n.x), c(n.y), c(n.z), 255]
    })
}

type Found = Option<(MapRef, Arc<Texture>)>;

/// The larger width and height of two images.
fn common_size(a: &Found, b: &Found) -> (u32, u32) {
    let size = |k: &Found| k.as_ref().map_or((1u32, 1u32), |(_, t)| (t.w(), t.h()));
    let (a, b) = (size(a), size(b));
    (a.0.max(b.0), a.1.max(b.1))
}

/// A material with maps in the form that the files can store.
struct Baked {
    m: Material,
    maps: Vec<(MapSlot, MapRef, Arc<Texture>)>,
}

/// Paint shows the number of the material where it is transparent. The files have no such
/// rule, so the number goes into the image.
fn flatten(found: Found, factor: &mut f32) -> Result<Found, String> {
    let Some((r, t)) = found else { return Ok(None) };
    if !r.over {
        return Ok(Some((r, t)));
    }
    let (w, h) = (t.w(), t.h());
    let under = *factor * 255.0;
    let image = combine(&t.name, w, h, |x, y| {
        let a = t.pixel(x, y)[3] as f32 / 255.0;
        let v = (under * (1.0 - a) + value(&t, &r, x, y, w, h) as f32 * a).round() as u8;
        [v, v, v, 255]
    })?;
    *factor = 1.0;
    Ok(Some((MapRef { over: false, invert: false, channel: Channel::R, ..r }, image)))
}

/// `packed` puts the roughness and the metal into one image, as glTF needs it.
fn bake(scene: &Scene, layers: &LayerTextures, source: &Material, packed: bool, notes: &mut Vec<String>) -> Result<Baked, String> {
    let mut m = source.clone();
    let mut maps: Vec<(MapSlot, MapRef, Arc<Texture>)> = Vec::new();
    if matches!(m.projection, Projection::Box(_)) && !m.maps.is_empty() {
        notes.push(format!("The material {} uses a box projection. The file has no textures for it.", m.name));
        return Ok(Baked { m, maps });
    }
    let get = |s: MapSlot| -> Found {
        let r = source.maps.get(s)?;
        Some((r.clone(), find(scene, layers, r)?.clone()))
    };
    let (base, mut opacity) = (get(MapSlot::BaseColor), flatten(get(MapSlot::Opacity), &mut m.opacity)?);
    if let (Some((a, _)), Some((b, _))) = (&base, &opacity)
        && !same_place(a, b)
    {
        notes.push(format!("The opacity map of the material {} has another position than the color map and is not in the file", m.name));
        opacity = None;
    }
    let direct = opacity.is_none() && base.as_ref().is_some_and(|(r, _)| !r.over && !r.invert);
    if direct {
        maps.extend(base.map(|(r, t)| (MapSlot::BaseColor, r, t)));
    } else if base.is_some() || opacity.is_some() {
        let (w, h) = common_size(&base, &opacity);
        let under = m.base_color;
        let image = combine(&format!("{} color", m.name), w, h, |x, y| {
            let mut p = [255u8; 4];
            if let Some((r, t)) = &base {
                p = texel(t, x, y, w, h);
                if r.invert {
                    p = [255 - p[0], 255 - p[1], 255 - p[2], p[3]];
                }
                if r.over {
                    let c = color_to_srgb8(under.lerp(color_from_srgb8([p[0], p[1], p[2]]), p[3] as f32 / 255.0));
                    p = [c[0], c[1], c[2], 255];
                }
            }
            if let Some((r, t)) = &opacity {
                p[3] = (p[3] as u32 * value(t, r, x, y, w, h) as u32 / 255) as u8;
            }
            p
        })?;
        if base.as_ref().is_some_and(|(r, _)| r.over) {
            m.base_color = Vec3::ONE;
        }
        if let Some((r, _)) = base.or(opacity) {
            maps.push((MapSlot::BaseColor, MapRef { over: false, invert: false, ..r }, image));
        }
    }
    let rough = flatten(get(MapSlot::Roughness), &mut m.roughness)?;
    let mut metal = flatten(get(MapSlot::Metallic), &mut m.metallic)?;
    if !packed {
        maps.extend(rough.map(|(r, t)| (MapSlot::Roughness, r, t)));
        maps.extend(metal.map(|(r, t)| (MapSlot::Metallic, r, t)));
    } else if rough.is_some() || metal.is_some() {
        let mut ready = false;
        if let (Some((a, _)), Some((b, _))) = (&rough, &metal) {
            if same_place(a, b) {
                ready = a.source == b.source && a.channel == Channel::G && b.channel == Channel::B && !a.invert && !b.invert;
            } else {
                notes.push(format!("The metal map of the material {} has another position than the roughness map and is not in the file", m.name));
                metal = None;
            }
        }
        if ready {
            maps.extend(rough.map(|(r, t)| (MapSlot::Roughness, r, t)));
        } else {
            // Green is the roughness and blue is the metal.
            let (w, h) = common_size(&rough, &metal);
            let part = |k: &Found, x: u32, y: u32| -> u8 { k.as_ref().map_or(255, |(r, t)| value(t, r, x, y, w, h)) };
            let image = combine(&format!("{} roughness metal", m.name), w, h, |x, y| [255, part(&rough, x, y), part(&metal, x, y), 255])?;
            if let Some((r, _)) = rough.or(metal) {
                maps.push((MapSlot::Roughness, MapRef { invert: false, ..r }, image));
            }
        }
    }
    let bump = get(MapSlot::Bump);
    if let Some((r, t)) = get(MapSlot::Normal) {
        if bump.is_some() {
            notes.push(format!("The bump map of the material {} is not in the file, because the material also has a normal map", m.name));
        }
        maps.push((MapSlot::Normal, r, t));
    } else if let Some((r, t)) = bump {
        let image = normal_from_height(&t, &r, m.bump_scale)?;
        maps.push((MapSlot::Normal, MapRef { invert: false, ..r }, image));
    }
    if let Some((r, t)) = get(MapSlot::Occlusion) {
        let image = if r.channel == Channel::R && !r.invert {
            t
        } else {
            let (w, h) = (t.w(), t.h());
            combine(&format!("{} occlusion", m.name), w, h, |x, y| {
                let v = value(&t, &r, x, y, w, h);
                [v, v, v, 255]
            })?
        };
        maps.push((MapSlot::Occlusion, MapRef { invert: false, ..r }, image));
    }
    maps.extend(get(MapSlot::Emissive).map(|(r, t)| (MapSlot::Emissive, r, t)));
    for s in [MapSlot::Clearcoat, MapSlot::ClearcoatRoughness, MapSlot::Specular, MapSlot::SpecularColor, MapSlot::Transmission] {
        if source.maps.get(s).is_some() {
            notes.push(format!("The map {} of the material {} is not in the file", s.name(), m.name));
        }
    }
    Ok(Baked { m, maps })
}

// ---- GLB ----------------------------------------------------------------------------------

#[derive(Default)]
struct Bin {
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Bin {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        while self.data.len() % 4 != 0 {
            self.data.push(0);
        }
        let mut v = json!({"buffer": 0, "byteOffset": self.data.len(), "byteLength": bytes.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.data.extend_from_slice(bytes);
        self.views.push(v);
        self.views.len() - 1
    }

    /// An accessor with `width` numbers for each element.
    fn floats(&mut self, data: &[f32], width: usize, bounds: bool) -> usize {
        let mut bytes = Vec::with_capacity(data.len() * 4);
        data.iter().for_each(|v| bytes.extend_from_slice(&v.to_le_bytes()));
        let view = self.view(&bytes, Some(34962));
        let kind = ["SCALAR", "SCALAR", "VEC2", "VEC3", "VEC4"][width.min(4)];
        let mut a = json!({"bufferView": view, "componentType": 5126, "count": data.len() / width.max(1), "type": kind});
        if bounds {
            let (mut lo, mut hi) = (vec![f32::MAX; width], vec![f32::MIN; width]);
            for e in data.chunks_exact(width) {
                for (k, v) in e.iter().enumerate() {
                    lo[k] = lo[k].min(*v);
                    hi[k] = hi[k].max(*v);
                }
            }
            a["min"] = json!(lo);
            a["max"] = json!(hi);
        }
        self.accessors.push(a);
        self.accessors.len() - 1
    }

    fn indices(&mut self, t: &[[u32; 3]], small: bool) -> usize {
        let mut bytes = Vec::new();
        for i in t.iter().flatten() {
            if small {
                bytes.extend_from_slice(&(*i as u16).to_le_bytes());
            } else {
                bytes.extend_from_slice(&i.to_le_bytes());
            }
        }
        let view = self.view(&bytes, Some(34963));
        self.accessors.push(json!({"bufferView": view, "componentType": if small { 5123 } else { 5125 }, "count": t.len() * 3, "type": "SCALAR"}));
        self.accessors.len() - 1
    }
}

fn unit(c: Vec3) -> Value {
    json!([c.x.clamp(0.0, 1.0), c.y.clamp(0.0, 1.0), c.z.clamp(0.0, 1.0)])
}

/// Adds a value to a list if the list does not have it, and gives its position.
fn intern(list: &mut Vec<Value>, v: Value) -> usize {
    if let Some(i) = list.iter().position(|x| *x == v) {
        return i;
    }
    list.push(v);
    list.len() - 1
}

/// The attributes of a mesh and one index accessor for each slot.
fn mesh_data(bin: &mut Bin, m: &Mesh) -> (Value, Vec<Option<usize>>) {
    let mut a = Map::new();
    let p: Vec<f32> = m.positions.iter().flat_map(|p| [p.x, p.y, p.z]).collect();
    a.insert("POSITION".into(), json!(bin.floats(&p, 3, true)));
    let n: Vec<f32> = m.normals.iter().map(|n| n.normalized_or(Vec3::Y)).flat_map(|n| [n.x, n.y, n.z]).collect();
    a.insert("NORMAL".into(), json!(bin.floats(&n, 3, false)));
    for (name, uvs) in [("TEXCOORD_0", &m.uvs), ("TEXCOORD_1", &m.uvs1)] {
        if !uvs.is_empty() {
            let t: Vec<f32> = uvs.iter().flat_map(|t| [t.x, t.y]).collect();
            a.insert(name.into(), json!(bin.floats(&t, 2, false)));
        }
    }
    if !m.colors.is_empty() {
        let c: Vec<f32> = m.colors.iter().flat_map(|c| [c.x, c.y, c.z, c.w]).collect();
        a.insert("COLOR_0".into(), json!(bin.floats(&c, 4, false)));
    }
    // 65535 has a special meaning in some programs.
    let small = m.positions.len() < 65_535;
    let mut parts = Vec::new();
    for s in &m.slots {
        let t = &m.triangles[s.start as usize..(s.start + s.count) as usize];
        parts.push(if t.is_empty() { None } else { Some(bin.indices(t, small)) });
    }
    (Value::Object(a), parts)
}

fn glb(scene: &Scene, layers: &LayerTextures, stem: &str) -> Result<Files, String> {
    let mut notes = Vec::new();
    let mut bin = Bin::default();
    let mut used: BTreeSet<&str> = BTreeSet::new();
    let (mut images, mut samplers, mut textures, mut materials): (Vec<Value>, Vec<Value>, Vec<Value>, Vec<Value>) = Default::default();
    let mut image_of: HashMap<usize, usize> = HashMap::new();
    // The addresses of the images are keys, so all images stay alive.
    let mut kept: Vec<Arc<Texture>> = Vec::new();
    let mut mat_index: HashMap<u32, usize> = HashMap::new();
    for (id, m) in &scene.materials {
        let b = bake(scene, layers, m, true, &mut notes)?;
        let mut refs: BTreeMap<&str, Value> = BTreeMap::new();
        for (slot, r, t) in &b.maps {
            let key = Arc::as_ptr(t) as usize;
            let known = image_of.get(&key).copied();
            let image = match known {
                Some(i) => i,
                None => {
                    let (mime, bytes) = texture_file(t)?;
                    let view = bin.view(&bytes, None);
                    images.push(json!({"name": t.name, "mimeType": mime, "bufferView": view}));
                    kept.push(t.clone());
                    image_of.insert(key, images.len() - 1);
                    images.len() - 1
                }
            };
            let wrap = |w: Wrap| match w {
                Wrap::Repeat => 10497,
                Wrap::Clamp => 33071,
                Wrap::Mirror => 33648,
            };
            let (mag, min) = if r.nearest { (9728, 9984) } else { (9729, 9987) };
            let sampler = intern(&mut samplers, json!({"wrapS": wrap(r.wrap[0]), "wrapT": wrap(r.wrap[1]), "magFilter": mag, "minFilter": min}));
            let index = intern(&mut textures, json!({"source": image, "sampler": sampler}));
            let mut info = json!({"index": index, "texCoord": r.uv_set});
            if r.offset != Vec2::ZERO || r.scale != Vec2::ONE || r.rotation != 0.0 {
                used.insert("KHR_texture_transform");
                info["extensions"] =
                    json!({"KHR_texture_transform": {"offset": [r.offset.x, r.offset.y], "scale": [r.scale.x, r.scale.y], "rotation": r.rotation}});
            }
            let name = match slot {
                MapSlot::BaseColor => "baseColorTexture",
                MapSlot::Roughness => "metallicRoughnessTexture",
                MapSlot::Normal => "normalTexture",
                MapSlot::Occlusion => "occlusionTexture",
                _ => "emissiveTexture",
            };
            refs.insert(name, info);
        }
        let m = &b.m;
        let c = m.base_color.clamp(0.0, 1.0);
        let mut pbr = json!({"baseColorFactor": [c.x, c.y, c.z, m.opacity], "metallicFactor": m.metallic, "roughnessFactor": m.roughness});
        for k in ["baseColorTexture", "metallicRoughnessTexture"] {
            if let Some(v) = refs.remove(k) {
                pbr[k] = v;
            }
        }
        let mut v = json!({"name": m.name, "pbrMetallicRoughness": pbr, "emissiveFactor": unit(m.emissive), "doubleSided": m.double_sided});
        if let Some(mut n) = refs.remove("normalTexture") {
            n["scale"] = json!(m.normal_scale);
            v["normalTexture"] = n;
        }
        if let Some(mut o) = refs.remove("occlusionTexture") {
            o["strength"] = json!(m.occlusion_strength);
            v["occlusionTexture"] = o;
        }
        if let Some(e) = refs.remove("emissiveTexture") {
            v["emissiveTexture"] = e;
        }
        match m.alpha_mode {
            AlphaMode::Opaque => {}
            AlphaMode::Mask => {
                v["alphaMode"] = json!("MASK");
                v["alphaCutoff"] = json!(m.alpha_cutoff);
            }
            AlphaMode::Blend => v["alphaMode"] = json!("BLEND"),
        }
        let mut x: Vec<(&'static str, Value)> = Vec::new();
        if m.emissive_strength != 1.0 && m.emissive != Vec3::ZERO {
            x.push(("KHR_materials_emissive_strength", json!({"emissiveStrength": m.emissive_strength})));
        }
        if m.unlit {
            x.push(("KHR_materials_unlit", json!({})));
        }
        if m.clearcoat > 0.0 {
            x.push(("KHR_materials_clearcoat", json!({"clearcoatFactor": m.clearcoat, "clearcoatRoughnessFactor": m.clearcoat_roughness})));
        }
        if m.transmission > 0.0 {
            x.push(("KHR_materials_transmission", json!({"transmissionFactor": m.transmission})));
            if !m.thin {
                let mut vol = json!({"thicknessFactor": 1.0, "attenuationColor": unit(m.attenuation_color)});
                if m.attenuation_distance > 0.0 {
                    vol["attenuationDistance"] = json!(m.attenuation_distance);
                }
                x.push(("KHR_materials_volume", vol));
            }
        }
        if m.ior != 1.5 {
            x.push(("KHR_materials_ior", json!({"ior": m.ior})));
        }
        if m.specular != 1.0 || m.specular_color != Vec3::ONE {
            x.push(("KHR_materials_specular", json!({"specularFactor": m.specular, "specularColorFactor": unit(m.specular_color)})));
        }
        if m.sheen > 0.0 {
            x.push(("KHR_materials_sheen", json!({"sheenColorFactor": unit(m.sheen_color * m.sheen), "sheenRoughnessFactor": m.sheen_roughness})));
        }
        if !x.is_empty() {
            let mut all = Map::new();
            for (k, e) in x {
                used.insert(k);
                all.insert(k.to_string(), e);
            }
            v["extensions"] = Value::Object(all);
        }
        mat_index.insert(*id, materials.len());
        materials.push(v);
    }
    let world = scene.world();
    let index: HashMap<u32, usize> = scene.nodes.iter().enumerate().map(|(i, n)| (n.id, i)).collect();
    // The data of a mesh is in the file one time, also when nodes use other materials.
    let mut data: HashMap<u32, (Value, Vec<Option<usize>>)> = HashMap::new();
    let mut mesh_of: HashMap<(u32, Vec<u32>), usize> = HashMap::new();
    let (mut meshes, mut lights, mut nodes): (Vec<Value>, Vec<Value>, Vec<Value>) = Default::default();
    for n in &scene.nodes {
        let (t, r, s) = (n.translation, n.rotation, n.scale);
        let mut v = json!({"name": n.name, "translation": [t.x, t.y, t.z], "rotation": [r.x, r.y, r.z, r.w], "scale": [s.x, s.y, s.z]});
        let children: Vec<usize> = scene.children(n.id).filter_map(|c| index.get(&c.id).copied()).collect();
        if !children.is_empty() {
            v["children"] = json!(children);
        }
        let visible = world.get(&n.id).is_none_or(|w| w.1);
        match &n.kind {
            NodeKind::Group | NodeKind::Camera { .. } => {}
            _ if !visible => notes.push(format!("The hidden object {} is empty in the file", n.name)),
            NodeKind::Mesh { mesh, materials: mats, .. } => {
                let m = scene.meshes.get(mesh).ok_or("An object of the scene has no mesh")?;
                if !data.contains_key(mesh) {
                    let d = mesh_data(&mut bin, m);
                    data.insert(*mesh, d);
                }
                let key = (*mesh, mats.clone());
                if !mesh_of.contains_key(&key) {
                    let mut primitives = Vec::new();
                    if let Some((attributes, parts)) = data.get(mesh) {
                        for (part, mat) in parts.iter().zip(mats) {
                            let Some(i) = part else { continue };
                            let mut p = json!({"attributes": attributes, "indices": i, "mode": 4});
                            if let Some(k) = mat_index.get(mat) {
                                p["material"] = json!(k);
                            }
                            primitives.push(p);
                        }
                    }
                    meshes.push(json!({"name": m.name, "primitives": primitives}));
                    mesh_of.insert(key.clone(), meshes.len() - 1);
                }
                v["mesh"] = json!(mesh_of.get(&key));
            }
            NodeKind::Light { light: l } => {
                let mut x = json!({"name": n.name, "color": unit(l.color), "intensity": l.intensity * std::f32::consts::PI});
                let kind = match l.kind {
                    LightKind::Directional => "directional",
                    LightKind::Point => "point",
                    LightKind::Spot { .. } => "spot",
                    _ => "",
                };
                if let LightKind::Spot { inner, outer } = l.kind {
                    let outer = outer.to_radians().clamp(1e-3, std::f32::consts::FRAC_PI_2);
                    x["spot"] = json!({"innerConeAngle": inner.to_radians().clamp(0.0, outer * 0.999), "outerConeAngle": outer});
                }
                if kind.is_empty() {
                    notes.push(format!("The light {} has the type {}, which glTF cannot store", n.name, l.kind.name()));
                } else {
                    x["type"] = json!(kind);
                    if l.range > 0.0 && kind != "directional" {
                        x["range"] = json!(l.range);
                    }
                    used.insert("KHR_lights_punctual");
                    v["extensions"] = json!({"KHR_lights_punctual": {"light": lights.len()}});
                    lights.push(x);
                }
            }
        }
        nodes.push(v);
    }
    let roots: Vec<usize> =
        scene.nodes.iter().enumerate().filter(|(_, n)| n.parent.is_none_or(|p| !index.contains_key(&p))).map(|(i, _)| i).collect();
    while bin.data.len() % 4 != 0 {
        bin.data.push(0);
    }
    let mut doc = json!({
        "asset": {"version": "2.0", "generator": "RattleCraft Studio"},
        "scene": 0,
        "scenes": [{"name": scene.name, "nodes": roots}],
        "nodes": nodes,
        "meshes": meshes,
        "materials": materials,
        "accessors": bin.accessors,
        "bufferViews": bin.views,
        "buffers": [{"byteLength": bin.data.len()}],
    });
    for (k, v) in [("images", images), ("samplers", samplers), ("textures", textures)] {
        if !v.is_empty() {
            doc[k] = Value::Array(v);
        }
    }
    if !lights.is_empty() {
        doc["extensions"] = json!({"KHR_lights_punctual": {"lights": lights}});
    }
    if !used.is_empty() {
        doc["extensionsUsed"] = json!(used);
    }
    let mut text = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    while text.len() % 4 != 0 {
        text.push(b' ');
    }
    let len = |n: usize| -> Result<[u8; 4], String> {
        u32::try_from(n).map(|n| n.to_le_bytes()).map_err(|_| "The scene is too large for a GLB file".to_string())
    };
    let total = 28 + text.len() + bin.data.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&len(total)?);
    out.extend_from_slice(&len(text.len())?);
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(&len(bin.data.len())?);
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin.data);
    Ok(Files { files: vec![(format!("{stem}.glb"), out)], notes })
}

// ---- OBJ and STL --------------------------------------------------------------------------

struct Shown<'a> {
    name: &'a str,
    mesh: &'a Mesh,
    materials: &'a [u32],
    world: Mat4,
    /// The matrix changes the direction of the corners.
    mirrored: bool,
}

fn shown(scene: &Scene) -> Vec<Shown<'_>> {
    let world = scene.world();
    let mut out = Vec::new();
    for n in &scene.nodes {
        if let NodeKind::Mesh { mesh, materials, .. } = &n.kind
            && let Some((m, true)) = world.get(&n.id).copied()
            && let Some(mesh) = scene.meshes.get(mesh)
        {
            out.push(Shown { name: &n.name, mesh: &**mesh, materials, world: m, mirrored: m.upper3().determinant() < 0.0 });
        }
    }
    out
}

/// A name without spaces, for formats that separate words with spaces.
fn word(s: &str) -> String {
    let w: String = s.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).take(100).collect();
    if w.is_empty() { "unnamed".into() } else { w }
}

fn unique(taken: &mut HashSet<String>, base: &str) -> String {
    let mut n = base.to_string();
    let mut k = 2;
    while !taken.insert(n.to_lowercase()) {
        n = format!("{base}_{k}");
        k += 1;
    }
    n
}

fn obj(scene: &Scene, layers: &LayerTextures, stem: &str) -> Result<Files, String> {
    let fail = |e: std::fmt::Error| e.to_string();
    let mut notes = Vec::new();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut mtl = String::from("# RattleCraft Studio\n");
    let mut names: HashMap<u32, String> = HashMap::new();
    let mut taken: HashSet<String> = HashSet::new();
    let mut image_of: HashMap<usize, String> = HashMap::new();
    let mut kept: Vec<Arc<Texture>> = Vec::new();
    for (id, source) in &scene.materials {
        let b = bake(scene, layers, source, false, &mut notes)?;
        let m = &b.m;
        let name = unique(&mut taken, &word(&m.name));
        let kd = [m.base_color.x, m.base_color.y, m.base_color.z].map(|v| linear_to_srgb(v.clamp(0.0, 1.0)));
        let ks = if m.metallic > 0.5 { kd } else { [m.specular * 0.5; 3] };
        let e = m.emissive * m.emissive_strength;
        // The exponent that gives a highlight with the same width as the roughness.
        let ns = (2.0 / m.roughness.max(0.05).powi(4) - 2.0).clamp(0.0, 1000.0);
        write!(mtl, "\nnewmtl {name}\nKd {} {} {}\nKs {} {} {}\nKe {} {} {}\n", kd[0], kd[1], kd[2], ks[0], ks[1], ks[2], e.x, e.y, e.z)
            .map_err(fail)?;
        write!(mtl, "Ns {ns}\nNi {}\nd {}\nPr {}\nPm {}\nillum 2\n", m.ior, m.opacity, m.roughness, m.metallic).map_err(fail)?;
        if m.clearcoat > 0.0 {
            write!(mtl, "Pc {}\nPcr {}\n", m.clearcoat, m.clearcoat_roughness).map_err(fail)?;
        }
        if m.transmission > 0.0 {
            notes.push(format!("OBJ cannot store the transmission of the material {}", m.name));
        }
        for (slot, r, t) in &b.maps {
            let key = match slot {
                MapSlot::BaseColor => "map_Kd",
                MapSlot::Roughness => "map_Pr",
                MapSlot::Metallic => "map_Pm",
                MapSlot::Normal => "norm",
                MapSlot::Emissive => "map_Ke",
                _ => {
                    notes.push(format!("OBJ cannot store the map {} of the material {}", slot.name(), m.name));
                    continue;
                }
            };
            if r.rotation != 0.0 {
                notes.push(format!("OBJ cannot store the rotation of a texture of the material {}", m.name));
            }
            let ptr = Arc::as_ptr(t) as usize;
            let known = image_of.get(&ptr).cloned();
            let file = match known {
                Some(f) => f,
                None => {
                    let (mime, bytes) = texture_file(t)?;
                    let base = std::path::Path::new(&t.name).file_stem().map_or_else(|| "texture".to_string(), |s| s.to_string_lossy().into_owned());
                    let ext = if mime == "image/jpeg" { "jpg" } else { "png" };
                    let f = format!("{}.{ext}", unique(&mut taken, &format!("{}_{}", word(stem), word(&base))));
                    files.push((f.clone(), bytes));
                    kept.push(t.clone());
                    image_of.insert(ptr, f.clone());
                    f
                }
            };
            mtl.push_str(key);
            if r.scale != Vec2::ONE {
                write!(mtl, " -s {} {} 1", r.scale.x, r.scale.y).map_err(fail)?;
            }
            // V points up in the file, so the offset starts at the other side.
            let v = 1.0 - r.scale.y - r.offset.y;
            if r.offset.x != 0.0 || v != 0.0 {
                write!(mtl, " -o {} {v} 0", r.offset.x).map_err(fail)?;
            }
            if r.wrap[0] == Wrap::Clamp {
                mtl.push_str(" -clamp on");
            }
            writeln!(mtl, " {file}").map_err(fail)?;
        }
        names.insert(*id, name);
    }
    let mut out = format!("# RattleCraft Studio\nmtllib {}.mtl\n", word(stem));
    let (mut v0, mut t0) = (1usize, 1usize);
    for o in shown(scene) {
        let mesh = o.mesh;
        writeln!(out, "o {}", word(o.name)).map_err(fail)?;
        for (i, p) in mesh.positions.iter().enumerate() {
            let p = o.world.point(*p);
            write!(out, "v {} {} {}", p.x, p.y, p.z).map_err(fail)?;
            if let Some(c) = mesh.colors.get(i) {
                let c = [c.x, c.y, c.z].map(|v| linear_to_srgb(v.clamp(0.0, 1.0)));
                write!(out, " {} {} {}", c[0], c[1], c[2]).map_err(fail)?;
            }
            out.push('\n');
        }
        for t in &mesh.uvs {
            writeln!(out, "vt {} {}", t.x, 1.0 - t.y).map_err(fail)?;
        }
        let nm = o.world.normal_matrix();
        for n in &mesh.normals {
            let n = nm.mul_vec(*n).normalized_or(Vec3::Y);
            writeln!(out, "vn {} {} {}", n.x, n.y, n.z).map_err(fail)?;
        }
        for (s, mat) in mesh.slots.iter().zip(o.materials) {
            writeln!(out, "usemtl {}", names.get(mat).map_or("unnamed", |s| s.as_str())).map_err(fail)?;
            for t in &mesh.triangles[s.start as usize..(s.start + s.count) as usize] {
                let t = if o.mirrored { [t[0], t[2], t[1]] } else { *t };
                out.push('f');
                for i in t {
                    let i = i as usize;
                    if mesh.has_uvs() {
                        write!(out, " {}/{}/{}", v0 + i, t0 + i, v0 + i).map_err(fail)?;
                    } else {
                        write!(out, " {}//{}", v0 + i, v0 + i).map_err(fail)?;
                    }
                }
                out.push('\n');
            }
        }
        v0 += mesh.positions.len();
        t0 += mesh.uvs.len();
    }
    if scene.nodes.iter().any(|n| matches!(n.kind, NodeKind::Light { .. })) {
        notes.push("OBJ cannot store lights".into());
    }
    let mut all = vec![(format!("{stem}.obj"), out.into_bytes()), (format!("{}.mtl", word(stem)), mtl.into_bytes())];
    all.extend(files);
    Ok(Files { files: all, notes })
}

fn stl(scene: &Scene, stem: &str) -> Result<Files, String> {
    let mut out = vec![0u8; 84];
    let head = b"RattleCraft Studio binary STL";
    out[..head.len()].copy_from_slice(head);
    let mut n = 0u32;
    for o in shown(scene) {
        for t in &o.mesh.triangles {
            // Z points up in the STL files of most programs.
            let [a, mut b, mut c] = t.map(|i| {
                let p = o.world.point(o.mesh.positions[i as usize]);
                vec3(p.x, -p.z, p.y)
            });
            if o.mirrored {
                std::mem::swap(&mut b, &mut c);
            }
            let f = (b - a).cross(c - a).normalized();
            for v in [f, a, b, c] {
                for k in [v.x, v.y, v.z] {
                    out.extend_from_slice(&k.to_le_bytes());
                }
            }
            out.extend_from_slice(&[0, 0]);
            n = n.checked_add(1).ok_or("The scene is too large for an STL file")?;
        }
    }
    out[80..84].copy_from_slice(&n.to_le_bytes());
    Ok(Files { files: vec![(format!("{stem}.stl"), out)], notes: vec!["STL has no materials".into()] })
}
