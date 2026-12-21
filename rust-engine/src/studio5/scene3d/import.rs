//! Readers for OBJ with MTL, STL, PLY, and glTF 2.0 (also GLB).
//!
//! Each reader checks all counts and offsets before it uses them. A damaged file gives an
//! error or fewer triangles, never a panic.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

use super::material::{AlphaMode, MapSlot, Material};
use super::math::{Mat4, Quat, Vec2, Vec3, Vec4, vec2, vec3, vec4};
use super::mesh::{Corner, FaceSet, MAX_TRIANGLES, MAX_VERTICES, Mesh, NO_INDEX, SMOOTH_BY_ANGLE, Slot};
use super::scene::{Light, LightKind, MAX_LIGHTS, MAX_MATERIALS, MAX_NODES, MAX_TEXTURES, NodeKind, Scene};
use super::texture::{Channel, MapRef, MapSource, Texture, Wrap, srgb_to_linear};
use super::triangulate::triangulate_face;

pub const UP_AXES: &[&str] = &["auto", "y", "z"];

/// Reads a file that is next to the model.
pub type Loader<'a> = &'a dyn Fn(&str) -> Result<Vec<u8>, String>;

/// The contents of a model file. The scene of the model has its own ids.
pub struct Model {
    pub scene: Scene,
    /// Messages about parts of the file that are not in the scene.
    pub notes: Vec<String>,
    z_up: bool,
}

pub fn is_model(name: &str) -> bool {
    let n = name.to_lowercase();
    [".obj", ".stl", ".ply", ".gltf", ".glb"].iter().any(|e| n.ends_with(e))
}

/// Reads a model. The contents decide about the format if the extension is not clear.
pub fn read(name: &str, bytes: &[u8], load: Loader) -> Result<Model, String> {
    let lower = name.to_lowercase();
    let mut m = if bytes.starts_with(b"glTF") {
        gltf(bytes, load)?
    } else if lower.ends_with(".gltf") || lower.ends_with(".glb") {
        gltf(bytes, load)?
    } else if bytes.starts_with(b"ply\n") || bytes.starts_with(b"ply\r") || lower.ends_with(".ply") {
        ply(bytes)?
    } else if lower.ends_with(".stl") {
        stl(bytes)?
    } else if lower.ends_with(".obj") {
        obj(bytes, load)?
    } else {
        return Err("Unknown 3D format. The formats are OBJ, STL, PLY, glTF and GLB.".into());
    };
    if m.scene.triangle_count() == 0 {
        return Err("The file has no triangles".into());
    }
    m.scene.check()?;
    m.notes.sort();
    m.notes.dedup();
    m.notes.truncate(50);
    Ok(m)
}

impl Model {
    /// Adds the model to a scene as one group. `up` is an index in [`UP_AXES`].
    pub fn add_to(self, scene: &mut Scene, name: &str, up: usize, fit: bool) -> Result<u32, String> {
        let old = scene.bounds();
        let group = scene.add_node(name, None, NodeKind::Group);
        let z_up = match up {
            1 => false,
            2 => true,
            _ => self.z_up,
        };
        let base = scene.next_id;
        let shift = |id: u32| base.checked_add(id).ok_or("The scene has too many objects");
        let mut s = self.scene;
        base.checked_add(s.next_id).ok_or("The scene has too many objects")?;
        scene.next_id = base + s.next_id;
        for (id, t) in std::mem::take(&mut s.textures) {
            scene.textures.insert(shift(id)?, t);
        }
        for (id, m) in std::mem::take(&mut s.materials) {
            let mut m = (*m).clone();
            for (_, r) in m.maps.iter_mut() {
                if let MapSource::Texture(t) = &mut r.source {
                    *t = shift(*t)?;
                }
            }
            scene.materials.insert(shift(id)?, Arc::new(m));
        }
        for (id, m) in std::mem::take(&mut s.meshes) {
            scene.meshes.insert(shift(id)?, m);
        }
        for mut n in std::mem::take(&mut s.nodes) {
            n.id = shift(n.id)?;
            n.parent = Some(match n.parent {
                Some(p) => shift(p)?,
                None => group,
            });
            if let NodeKind::Mesh { mesh, materials, .. } = &mut n.kind {
                *mesh = shift(*mesh)?;
                for m in materials {
                    *m = shift(*m)?;
                }
            }
            scene.nodes.push(n);
        }
        let rotation = if z_up { Quat::from_axis_angle(Vec3::X, -std::f32::consts::FRAC_PI_2) } else { Quat::IDENTITY };
        if let Some(n) = scene.node_mut(group) {
            n.rotation = rotation;
        }
        let b = scene.bounds_of(group);
        let size = b.size().max_component();
        let scale = if fit && size > 0.0 { (2.0 / size).clamp(1e-6, 1e6) } else { 1.0 };
        let center = b.center() * scale;
        // The model stands on the ground, in the middle or beside the other objects.
        let low = b.min.y * scale;
        let place = if old.is_empty() {
            vec3(-center.x, -low - if fit { b.size().y * scale * 0.5 } else { 0.0 }, -center.z)
        } else {
            vec3(old.max.x + b.size().x * scale * 0.1 - b.min.x * scale, old.min.y - low, -center.z)
        };
        if let Some(n) = scene.node_mut(group) {
            n.scale = Vec3::splat(scale);
            if fit || !old.is_empty() {
                n.translation = place;
            }
        }
        Ok(group)
    }
}

fn single(name: &str, mesh: Mesh, material: Material, z_up: bool, notes: Vec<String>) -> Model {
    let mut scene = Scene::default();
    let m = scene.add_material(material);
    scene.add_mesh(name, None, mesh, vec![m]);
    Model { scene, notes, z_up }
}

// ---- OBJ ----------------------------------------------------------------------------------

fn numbers<'a>(it: impl Iterator<Item = &'a str>) -> Vec<f32> {
    it.map_while(|t| t.parse::<f32>().ok()).take(16).collect()
}

fn obj(bytes: &[u8], load: Loader) -> Result<Model, String> {
    let text = String::from_utf8_lossy(bytes);
    let (mut pos, mut colors, mut uvs, mut normals) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    /// Faces of one object or group.
    #[derive(Default)]
    struct Part {
        name: String,
        corners: Vec<Corner>,
        slot: Vec<u32>,
        smooth: Vec<u32>,
    }
    let mut parts = vec![Part::default()];
    let mut mats: Vec<String> = Vec::new();
    let mut mat_index: HashMap<String, u32> = HashMap::new();
    let mut libs: Vec<String> = Vec::new();
    let (mut mat, mut smooth, mut triangles, mut skipped) = (0u32, SMOOTH_BY_ANGLE, 0usize, 0usize);
    let mut use_mat = |name: &str, mats: &mut Vec<String>| {
        *mat_index.entry(name.to_string()).or_insert_with(|| {
            mats.push(name.to_string());
            mats.len() as u32 - 1
        })
    };
    let mut notes = Vec::new();
    // A backslash at the end of a line continues the line.
    let joined;
    let text: &str = if text.contains("\\\n") || text.contains("\\\r\n") {
        joined = text.replace("\\\r\n", " ").replace("\\\n", " ");
        &joined
    } else {
        &text
    };
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let (key, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        match key {
            "v" => {
                let n = numbers(rest.split_whitespace());
                if n.len() < 3 {
                    return Err("The OBJ file has a vertex with less than three numbers".into());
                }
                if pos.len() >= MAX_VERTICES {
                    return Err(format!("The OBJ file has more than {MAX_VERTICES} vertices"));
                }
                pos.push(vec3(n[0], n[1], n[2]));
                // Many programs write a color after the position.
                if n.len() >= 6 {
                    colors.resize(pos.len() - 1, Vec4::ONE);
                    let c = [n[3], n[4], n[5]].map(|v| srgb_to_linear(v.clamp(0.0, 1.0)));
                    colors.push(vec4(c[0], c[1], c[2], 1.0));
                }
            }
            "vt" => {
                let n = numbers(rest.split_whitespace());
                if uvs.len() >= MAX_VERTICES {
                    return Err("The OBJ file has too many texture coordinates".into());
                }
                // V points up in OBJ files and down in the scene.
                uvs.push(vec2(n.first().copied().unwrap_or(0.0), 1.0 - n.get(1).copied().unwrap_or(0.0)));
            }
            "vn" => {
                let n = numbers(rest.split_whitespace());
                if normals.len() >= MAX_VERTICES {
                    return Err("The OBJ file has too many normals".into());
                }
                normals.push(if n.len() >= 3 { vec3(n[0], n[1], n[2]) } else { Vec3::ZERO });
            }
            "f" => {
                let index = |t: &str, len: usize| -> Option<u32> {
                    let i: i64 = t.parse().ok()?;
                    // Negative numbers count from the end.
                    let i = if i < 0 { len as i64 + i } else { i - 1 };
                    (i >= 0 && i < len as i64).then_some(i as u32)
                };
                let mut face = Vec::new();
                let mut ok = true;
                for t in rest.split_whitespace() {
                    let mut it = t.split('/');
                    let Some(p) = it.next().and_then(|t| index(t, pos.len())) else {
                        ok = false;
                        break;
                    };
                    let uv = it.next().and_then(|t| index(t, uvs.len())).unwrap_or(NO_INDEX);
                    let normal = it.next().and_then(|t| index(t, normals.len())).unwrap_or(NO_INDEX);
                    face.push(Corner { pos: p, uv, normal });
                }
                if !ok || face.len() < 3 {
                    skipped += 1;
                    continue;
                }
                if mats.is_empty() {
                    mat = use_mat("", &mut mats);
                }
                let mut tris = Vec::new();
                if face.len() == 3 {
                    tris.push([0, 1, 2]);
                } else {
                    let p: Vec<Vec3> = face.iter().map(|c| pos[c.pos as usize]).collect();
                    triangulate_face(&p, &mut tris);
                }
                triangles += tris.len();
                if triangles > MAX_TRIANGLES {
                    return Err(format!("The OBJ file has more than {MAX_TRIANGLES} triangles"));
                }
                let last = parts.len() - 1;
                let part = &mut parts[last];
                for t in tris {
                    part.corners.extend(t.map(|i| face[i as usize]));
                    part.slot.push(mat);
                    part.smooth.push(smooth);
                }
            }
            "o" | "g" => {
                let last = parts.len() - 1;
                if parts[last].corners.is_empty() {
                    parts[last].name = rest.to_string();
                } else if parts.len() < MAX_NODES - 1 {
                    parts.push(Part { name: rest.to_string(), ..Part::default() });
                }
            }
            "s" => smooth = if rest == "off" { 0 } else { rest.parse::<u32>().unwrap_or(0).min(u32::MAX - 1) },
            "usemtl" => {
                if mats.len() < MAX_MATERIALS {
                    mat = use_mat(rest, &mut mats);
                }
            }
            "mtllib" => libs.push(rest.to_string()),
            "l" | "p" => notes.push("Lines and points are not imported".to_string()),
            "curv" | "curv2" | "surf" | "vp" => notes.push("Free-form curves and surfaces are not imported".to_string()),
            _ => {}
        }
    }
    if skipped > 0 {
        notes.push(format!("{skipped} faces have invalid vertices and are not imported"));
    }
    if !colors.is_empty() {
        colors.resize(pos.len(), Vec4::ONE);
    }
    let mut scene = Scene::default();
    let mut found: HashMap<String, Material> = HashMap::new();
    for lib in &libs {
        // A name with spaces is one file, and without such a file it is a list.
        let files: Vec<&str> = if load(lib).is_ok() { vec![lib.as_str()] } else { lib.split_whitespace().collect() };
        for f in files.into_iter().take(64) {
            match load(&f.replace('\\', "/")) {
                Ok(b) => mtl(&b, f, load, &mut scene, &mut found, &mut notes),
                Err(_) => notes.push(format!("The material file {f} is missing")),
            }
        }
    }
    let has_color = !colors.is_empty();
    let ids: Vec<u32> = mats
        .iter()
        .map(|n| {
            // OBJ has no rule for the side of a face, so both sides are visible.
            let mut m = found.get(n).cloned().unwrap_or_else(|| Material::named(if n.is_empty() { "Material" } else { n }));
            if has_color && m.maps.is_empty() {
                m.base_color = Vec3::ONE;
            }
            m.double_sided = true;
            scene.add_material(m)
        })
        .collect();
    for (k, p) in parts.into_iter().enumerate() {
        if p.corners.is_empty() {
            continue;
        }
        let name = if p.name.is_empty() { format!("Object {}", k + 1) } else { p.name.chars().take(200).collect() };
        // Each part gets only its own vertices.
        let mut f = FaceSet { tri_smooth: p.smooth, slots: mats.clone(), tri_slot: p.slot, ..FaceSet::default() };
        let (mut mp, mut mu, mut mn) = (HashMap::new(), HashMap::new(), HashMap::new());
        for c in p.corners {
            let pi = *mp.entry(c.pos).or_insert_with(|| {
                f.positions.push(pos[c.pos as usize]);
                if has_color {
                    f.colors.push(colors[c.pos as usize]);
                }
                f.positions.len() as u32 - 1
            });
            let ui = if c.uv == NO_INDEX {
                NO_INDEX
            } else {
                *mu.entry(c.uv).or_insert_with(|| {
                    f.uvs.push(uvs[c.uv as usize]);
                    f.uvs.len() as u32 - 1
                })
            };
            let ni = if c.normal == NO_INDEX {
                NO_INDEX
            } else {
                *mn.entry(c.normal).or_insert_with(|| {
                    f.normals.push(normals[c.normal as usize]);
                    f.normals.len() as u32 - 1
                })
            };
            f.corners.push(Corner { pos: pi, uv: ui, normal: ni });
        }
        let mesh = f.build(&name, 40.0);
        let own = mesh
            .slots
            .iter()
            .map(|s| mats.iter().position(|m| *m == s.name || (m.is_empty() && s.name == name)).map_or(ids[0], |i| ids[i]))
            .collect();
        if !mesh.triangles.is_empty() {
            scene.add_mesh(name, None, mesh, own);
        }
    }
    scene.prune();
    Ok(Model { scene, notes, z_up: false })
}

fn mtl(bytes: &[u8], file: &str, load: Loader, scene: &mut Scene, out: &mut HashMap<String, Material>, notes: &mut Vec<String>) {
    let text = String::from_utf8_lossy(bytes);
    let mut m = Material::default();
    let mut name: Option<String> = None;
    let (mut shiny, mut rough, mut ks, mut kd) = (None, None, Vec3::ZERO, None);
    let mut images: HashMap<String, Option<u32>> = HashMap::new();
    let mut done =
        |name: &mut Option<String>, m: &mut Material, shiny: &mut Option<f32>, rough: &mut Option<f32>, ks: &mut Vec3, kd: &mut Option<Vec3>| {
            if let Some(n) = name.take() {
                // The Blinn-Phong exponent as a roughness with the same width of the highlight.
                m.roughness = rough.unwrap_or_else(|| shiny.map_or(0.7, |n: f32| (2.0 / (n.max(0.0) + 2.0)).sqrt().sqrt()));
                if rough.is_none()
                    && kd.is_some_and(|k: Vec3| k.max_component() < 0.02)
                    && ks.max_component() > 0.4
                    && m.maps.get(MapSlot::BaseColor).is_none()
                {
                    // A black surface with a strong colored highlight is a metal.
                    m.base_color = *ks;
                    m.metallic = 1.0;
                }
                m.name = n.clone();
                m.sanitize();
                out.insert(n, std::mem::take(m));
            }
            *m = Material::default();
            (*shiny, *rough, *ks, *kd) = (None, None, Vec3::ZERO, None);
        };
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let (key, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        let n = numbers(rest.split_whitespace());
        // One number stands for all three channels. MTL colors are sRGB in most programs.
        let color =
            || n.first().map(|r| [*r, *n.get(1).unwrap_or(r), *n.get(2).unwrap_or(r)].map(|v| srgb_to_linear(v.clamp(0.0, 1.0)))).map(Vec3::from);
        match key {
            "newmtl" => {
                done(&mut name, &mut m, &mut shiny, &mut rough, &mut ks, &mut kd);
                name = Some(rest.to_string());
            }
            "Kd" => {
                kd = color();
                m.base_color = kd.unwrap_or(m.base_color);
            }
            "Ks" => ks = color().unwrap_or(ks),
            "Ke" => {
                // Emissive light can be brighter than 1.
                if let Some(r) = n.first() {
                    let c = vec3(*r, *n.get(1).unwrap_or(r), *n.get(2).unwrap_or(r));
                    let k = c.max_component().max(1.0);
                    m.emissive = c / k;
                    m.emissive_strength = k;
                }
            }
            "Ns" => shiny = n.first().copied(),
            "Ni" => m.ior = n.first().copied().unwrap_or(1.5),
            "Pr" => rough = n.first().copied(),
            "Pm" => m.metallic = n.first().copied().unwrap_or(0.0),
            "Pc" => m.clearcoat = n.first().copied().unwrap_or(0.0),
            "Pcr" => m.clearcoat_roughness = n.first().copied().unwrap_or(0.03),
            "Ps" => m.sheen = n.first().copied().unwrap_or(0.0),
            "d" | "Tr" => {
                if let Some(v) = numbers(rest.trim_start_matches("-halo").split_whitespace()).first() {
                    m.opacity = if key == "d" { *v } else { 1.0 - *v };
                    if m.opacity < 1.0 {
                        m.alpha_mode = AlphaMode::Blend;
                    }
                }
            }
            _ => {
                let slot = match key.to_ascii_lowercase().as_str() {
                    "map_kd" => MapSlot::BaseColor,
                    "map_ks" => MapSlot::Specular,
                    "map_ke" => MapSlot::Emissive,
                    "map_d" => MapSlot::Opacity,
                    "map_bump" | "bump" => MapSlot::Bump,
                    "norm" | "map_kn" => MapSlot::Normal,
                    "map_pr" => MapSlot::Roughness,
                    "map_pm" => MapSlot::Metallic,
                    _ => continue,
                };
                // Options come before the file name, which can have spaces.
                let mut map = MapRef { over: false, ..MapRef::default() };
                let mut rest = rest;
                while let Some(o) = rest.strip_prefix('-') {
                    let (opt, tail) = o.split_once(char::is_whitespace).unwrap_or((o, ""));
                    let mut tail = tail.trim_start();
                    let mut values = Vec::new();
                    let limit = match opt {
                        "o" | "s" | "t" => 3,
                        "mm" => 2,
                        _ => 1,
                    };
                    while values.len() < limit {
                        let (w, t) = tail.split_once(char::is_whitespace).unwrap_or((tail, ""));
                        if values.is_empty() && matches!(opt, "clamp" | "blendu" | "blendv" | "imfchan" | "type" | "cc") {
                            values.push((w, 0.0));
                            tail = t.trim_start();
                            break;
                        }
                        let Ok(v) = w.parse::<f32>() else { break };
                        values.push((w, v));
                        tail = t.trim_start();
                    }
                    let v = |i: usize, d: f32| values.get(i).map_or(d, |v| v.1);
                    match opt {
                        "s" => map.scale = vec2(v(0, 1.0), v(1, 1.0)),
                        // V points down here, so the offset and the scale move from the top.
                        "o" => map.offset = vec2(v(0, 0.0), -v(1, 0.0)),
                        "bm" => m.bump_scale = v(0, 1.0) * 2.0,
                        "clamp" if values.first().is_some_and(|v| v.0 == "on") => map.wrap = [Wrap::Clamp; 2],
                        "imfchan" => {
                            map.channel = match values.first().map(|v| v.0) {
                                Some("r") => Channel::R,
                                Some("g") => Channel::G,
                                Some("b") => Channel::B,
                                Some("m") => Channel::A,
                                _ => Channel::Luminance,
                            }
                        }
                        _ => {}
                    }
                    if values.is_empty() && tail == rest {
                        break;
                    }
                    rest = tail;
                }
                map.offset.y += 1.0 - map.scale.y;
                let file_name = rest.replace('\\', "/");
                if file_name.is_empty() || scene.textures.len() >= MAX_TEXTURES {
                    continue;
                }
                let id = *images.entry(file_name.clone()).or_insert_with(|| match load(&file_name).and_then(|b| Texture::decode(&file_name, &b)) {
                    Ok(t) => Some(scene.add_texture(t)),
                    Err(e) => {
                        notes.push(format!("{file}: {e}"));
                        None
                    }
                });
                if let Some(id) = id {
                    map.source = MapSource::Texture(id);
                    match slot {
                        MapSlot::BaseColor if m.base_color.max_component() < 0.01 => m.base_color = Vec3::ONE,
                        MapSlot::Emissive if m.emissive == Vec3::ZERO => m.emissive = Vec3::ONE,
                        MapSlot::Metallic => m.metallic = 1.0,
                        MapSlot::Roughness => rough = Some(1.0),
                        MapSlot::Opacity => m.alpha_mode = AlphaMode::Blend,
                        _ => {}
                    }
                    m.maps.set(slot, Some(map));
                }
            }
        }
    }
    done(&mut name, &mut m, &mut shiny, &mut rough, &mut ks, &mut kd);
}

// ---- STL ----------------------------------------------------------------------------------

fn le_f32(b: &[u8], at: usize) -> Option<f32> {
    Some(f32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn stl(bytes: &[u8]) -> Result<Model, String> {
    let mut f = FaceSet { slots: vec!["STL".into()], ..FaceSet::default() };
    let mut index: HashMap<[u32; 3], u32> = HashMap::new();
    let mut add = |f: &mut FaceSet, p: [Vec3; 3]| {
        if p.iter().any(|p| !p.is_finite()) {
            return;
        }
        // STL repeats each vertex. Equal positions become one vertex for smooth normals.
        let c = p.map(|p| {
            let pos = *index.entry(super::mesh::position_key(p)).or_insert_with(|| {
                f.positions.push(p);
                f.positions.len() as u32 - 1
            });
            Corner { pos, uv: NO_INDEX, normal: NO_INDEX }
        });
        f.push_triangle(c, 0, SMOOTH_BY_ANGLE);
    };
    let count = bytes.get(80..84).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let binary = count.is_some_and(|n| {
        n.checked_mul(50).and_then(|n| n.checked_add(84)).is_some_and(|n| n <= bytes.len() && (n == bytes.len() || !bytes.starts_with(b"solid")))
    });
    if binary {
        let n = count.unwrap_or(0);
        if n > MAX_TRIANGLES {
            return Err(format!("The STL file has more than {MAX_TRIANGLES} triangles"));
        }
        for t in bytes[84..].chunks_exact(50).take(n) {
            let v = |k: usize| vec3(le_f32(t, k).unwrap_or(0.0), le_f32(t, k + 4).unwrap_or(0.0), le_f32(t, k + 8).unwrap_or(0.0));
            add(&mut f, [v(12), v(24), v(36)]);
        }
    } else {
        let text = String::from_utf8_lossy(bytes);
        if !text.trim_start().to_ascii_lowercase().starts_with("solid") {
            return Err("The STL file is not complete".into());
        }
        let mut corners = Vec::new();
        for line in text.lines() {
            let mut it = line.split_whitespace();
            match it.next().map(|w| w.to_ascii_lowercase()).as_deref() {
                Some("vertex") => {
                    let n = numbers(it);
                    if n.len() < 3 {
                        return Err("The STL file has a vertex with less than three numbers".into());
                    }
                    corners.push(vec3(n[0], n[1], n[2]));
                }
                Some("endloop") => {
                    for k in 2..corners.len() {
                        add(&mut f, [corners[0], corners[k - 1], corners[k]]);
                    }
                    corners.clear();
                    if f.tri_slot.len() > MAX_TRIANGLES {
                        return Err(format!("The STL file has more than {MAX_TRIANGLES} triangles"));
                    }
                }
                _ => {}
            }
        }
    }
    let mesh = f.build("STL", 30.0);
    let m = Material { double_sided: true, roughness: 0.45, ..Material::named("STL") };
    Ok(single("STL", mesh, m, true, Vec::new()))
}

// ---- PLY ----------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Num {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Num {
    fn parse(s: &str) -> Option<Num> {
        Some(match s {
            "char" | "int8" => Num::I8,
            "uchar" | "uint8" => Num::U8,
            "short" | "int16" => Num::I16,
            "ushort" | "uint16" => Num::U16,
            "int" | "int32" => Num::I32,
            "uint" | "uint32" => Num::U32,
            "float" | "float32" => Num::F32,
            "double" | "float64" => Num::F64,
            _ => return None,
        })
    }

    fn size(self) -> usize {
        match self {
            Num::I8 | Num::U8 => 1,
            Num::I16 | Num::U16 => 2,
            Num::I32 | Num::U32 | Num::F32 => 4,
            Num::F64 => 8,
        }
    }

    fn read(self, b: &[u8], big: bool) -> f64 {
        let mut a = [0u8; 8];
        let n = self.size();
        a[..n].copy_from_slice(&b[..n]);
        if big {
            a[..n].reverse();
        }
        match self {
            Num::I8 => a[0] as i8 as f64,
            Num::U8 => a[0] as f64,
            Num::I16 => i16::from_le_bytes([a[0], a[1]]) as f64,
            Num::U16 => u16::from_le_bytes([a[0], a[1]]) as f64,
            Num::I32 => i32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
            Num::U32 => u32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
            Num::F32 => f32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
            Num::F64 => f64::from_le_bytes(a),
        }
    }

    /// The largest value of a color with this type.
    fn full(self) -> f64 {
        match self {
            Num::U8 | Num::I8 => 255.0,
            Num::U16 | Num::I16 => 65535.0,
            _ => 1.0,
        }
    }
}

struct Property {
    name: String,
    /// The type of the count for a list.
    list: Option<Num>,
    kind: Num,
}

fn ply(bytes: &[u8]) -> Result<Model, String> {
    let short = || "The PLY file is not complete".to_string();
    let end = bytes.windows(10).take(1 << 20).position(|w| w == b"end_header").ok_or_else(short)?;
    let mut at = end + 10;
    // The header ends with one line break of one or two bytes.
    if bytes.get(at) == Some(&b'\r') {
        at += 1;
    }
    if bytes.get(at) == Some(&b'\n') {
        at += 1;
    }
    let header = String::from_utf8_lossy(&bytes[..end]);
    let (mut format, mut elements) = (0, Vec::<(String, usize, Vec<Property>)>::new());
    for line in header.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w.as_slice() {
            ["format", f, ..] => {
                format = match *f {
                    "ascii" => 1,
                    "binary_little_endian" => 2,
                    "binary_big_endian" => 3,
                    _ => return Err("The PLY file has an unknown format".into()),
                }
            }
            ["element", name, n] => {
                let n: usize = n.parse().map_err(|_| "The PLY file has an invalid element count")?;
                if n > MAX_VERTICES.max(MAX_TRIANGLES) {
                    return Err(format!("The PLY file has more than {MAX_VERTICES} elements"));
                }
                elements.push((name.to_string(), n, Vec::new()));
            }
            ["property", "list", c, k, name] => {
                let (c, k) = (Num::parse(c).ok_or("The PLY file has an unknown type")?, Num::parse(k).ok_or("The PLY file has an unknown type")?);
                elements.last_mut().ok_or("The PLY file has a property without an element")?.2.push(Property {
                    name: name.to_string(),
                    list: Some(c),
                    kind: k,
                });
            }
            ["property", k, name] => {
                let k = Num::parse(k).ok_or("The PLY file has an unknown type")?;
                elements.last_mut().ok_or("The PLY file has a property without an element")?.2.push(Property {
                    name: name.to_string(),
                    list: None,
                    kind: k,
                });
            }
            _ => {}
        }
    }
    if format == 0 {
        return Err("The PLY file has no format".into());
    }
    let text = if format == 1 { String::from_utf8_lossy(&bytes[at..]) } else { "".into() };
    let mut words = text.split_ascii_whitespace();
    let mut data = &bytes[at.min(bytes.len())..];
    let mut next = |k: Num| -> Option<f64> {
        if format == 1 {
            return words.next()?.parse().ok();
        }
        let b = data.get(..k.size())?;
        data = &data[k.size()..];
        Some(k.read(b, format == 3))
    };
    let mut f = FaceSet { slots: vec!["PLY".into()], ..FaceSet::default() };
    let (mut skipped, mut tris) = (0usize, Vec::new());
    for (name, count, props) in &elements {
        let find = |names: &[&str]| props.iter().position(|p| p.list.is_none() && names.contains(&p.name.as_str()));
        let (x, y, z) = (find(&["x"]), find(&["y"]), find(&["z"]));
        let normal = [find(&["nx"]), find(&["ny"]), find(&["nz"])];
        let uv = [find(&["s", "u", "texture_u", "s0"]), find(&["t", "v", "texture_v", "t0"])];
        let color = [find(&["red", "r", "diffuse_red"]), find(&["green", "g", "diffuse_green"]), find(&["blue", "b", "diffuse_blue"])];
        let alpha = find(&["alpha", "a"]);
        let vertex = name == "vertex";
        if vertex && (x.is_none() || y.is_none() || z.is_none()) {
            return Err("The PLY file has vertices without a position".into());
        }
        let mut row = vec![0.0f64; props.len()];
        for _ in 0..*count {
            let mut list = Vec::new();
            for (i, p) in props.iter().enumerate() {
                match p.list {
                    None => row[i] = next(p.kind).ok_or_else(short)?,
                    Some(c) => {
                        let n = next(c).ok_or_else(short)?;
                        if !(0.0..=1e6).contains(&n) {
                            return Err("The PLY file has an invalid list".into());
                        }
                        let indices = name == "face" && (p.name == "vertex_indices" || p.name == "vertex_index");
                        for _ in 0..n as usize {
                            let v = next(p.kind).ok_or_else(short)?;
                            if indices {
                                list.push(v);
                            }
                        }
                    }
                }
            }
            if vertex {
                let g = |i: Option<usize>| i.map_or(0.0, |i| row[i] as f32);
                f.positions.push(vec3(g(x), g(y), g(z)));
                if normal.iter().all(Option::is_some) {
                    f.normals.push(vec3(g(normal[0]), g(normal[1]), g(normal[2])));
                }
                if uv.iter().all(Option::is_some) {
                    f.uvs.push(vec2(g(uv[0]), 1.0 - g(uv[1])));
                }
                if color.iter().all(Option::is_some) {
                    let c = color.map(|i| i.map_or(1.0, |i| srgb_to_linear((row[i] / props[i].kind.full()).clamp(0.0, 1.0) as f32)));
                    let a = alpha.map_or(1.0, |i| (row[i] / props[i].kind.full()).clamp(0.0, 1.0) as f32);
                    f.colors.push(vec4(c[0], c[1], c[2], a));
                }
            } else if name == "face" {
                let face: Vec<u32> = list.iter().filter(|v| **v >= 0.0 && **v < f.positions.len() as f64).map(|v| *v as u32).collect();
                if face.len() < 3 || face.len() != list.len() {
                    skipped += 1;
                    continue;
                }
                tris.clear();
                if face.len() == 3 {
                    tris.push([0, 1, 2]);
                } else {
                    triangulate_face(&face.iter().map(|i| f.positions[*i as usize]).collect::<Vec<_>>(), &mut tris);
                }
                for t in &tris {
                    let c = t.map(|i| {
                        let i = face[i as usize];
                        Corner { pos: i, uv: if f.uvs.is_empty() { NO_INDEX } else { i }, normal: if f.normals.is_empty() { NO_INDEX } else { i } }
                    });
                    f.push_triangle(c, 0, SMOOTH_BY_ANGLE);
                }
                if f.tri_slot.len() > MAX_TRIANGLES {
                    return Err(format!("The PLY file has more than {MAX_TRIANGLES} triangles"));
                }
            }
        }
    }
    let mut notes = Vec::new();
    if skipped > 0 {
        notes.push(format!("{skipped} faces have invalid vertices and are not imported"));
    }
    if f.tri_slot.is_empty() && !f.positions.is_empty() {
        return Err("The PLY file has only points. The import needs faces.".into());
    }
    if f.positions.iter().any(|p| !p.is_finite()) {
        return Err("The PLY file has a position that is not finite".into());
    }
    let colored = !f.colors.is_empty();
    let mesh = f.build("PLY", 40.0);
    let m = Material { double_sided: true, base_color: if colored { Vec3::ONE } else { Material::default().base_color }, ..Material::named("PLY") };
    Ok(single("PLY", mesh, m, false, notes))
}

// ---- glTF ---------------------------------------------------------------------------------

fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b'\r' | b'\n' => continue,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: Option<&u8>| c.and_then(|c| (*c as char).to_digit(16));
        if b[i] == b'%'
            && let (Some(h), Some(l)) = (hex(b.get(i + 1)), hex(b.get(i + 2)))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The bytes of a URI: embedded data or a file next to the document.
fn uri_bytes(uri: &str, load: Loader) -> Result<Vec<u8>, String> {
    if let Some(d) = uri.strip_prefix("data:") {
        let (head, body) = d.split_once(',').ok_or("The glTF file has an invalid data URI")?;
        return if head.ends_with(";base64") {
            base64(body).ok_or_else(|| "The glTF file has invalid base64 data".into())
        } else {
            Ok(percent_decode(body).into_bytes())
        };
    }
    if uri.contains("://") {
        return Err(format!("The glTF file needs a file from the network ({uri}). Put the file next to the model."));
    }
    load(&percent_decode(uri))
}

struct Gltf<'a> {
    json: Value,
    buffers: Vec<Vec<u8>>,
    /// Accessors can share data, so the sum of all values has a limit.
    budget: std::cell::Cell<usize>,
    load: Loader<'a>,
}

impl Gltf<'_> {
    fn list(&self, key: &str) -> &[Value] {
        self.json[key].as_array().map_or(&[], |a| a.as_slice())
    }

    fn view(&self, i: usize) -> Option<(&[u8], usize)> {
        let v = self.list("bufferViews").get(i)?;
        let b = self.buffers.get(v["buffer"].as_u64()? as usize)?;
        let start = v["byteOffset"].as_u64().unwrap_or(0) as usize;
        let len = v["byteLength"].as_u64()? as usize;
        Some((b.get(start..start.checked_add(len)?)?, v["byteStride"].as_u64().unwrap_or(0) as usize))
    }

    /// The values of an accessor as numbers, `width` numbers for each element.
    fn accessor(&self, i: usize, width: usize, whole: bool) -> Result<Vec<f32>, String> {
        let bad = || format!("The glTF file has an invalid accessor {i}");
        let a = self.list("accessors").get(i).ok_or_else(bad)?;
        let count = a["count"].as_u64().ok_or_else(bad)? as usize;
        let n = match a["type"].as_str() {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            _ => return Err(bad()),
        };
        let left = self.budget.get().checked_sub(count.checked_mul(n).ok_or_else(bad)?).ok_or("The glTF file has too much data")?;
        self.budget.set(left);
        let normalized = a["normalized"].as_bool().unwrap_or(false);
        let kind = |c: Option<u64>| {
            Some(match c? {
                5120 => (Num::I8, 127.0),
                5121 => (Num::U8, 255.0),
                5122 => (Num::I16, 32767.0),
                5123 => (Num::U16, 65535.0),
                5125 => (Num::U32, 1.0),
                5126 => (Num::F32, 1.0),
                _ => return None,
            })
        };
        let (num, full) = kind(a["componentType"].as_u64()).ok_or_else(bad)?;
        let read = |data: &[u8], stride: usize, offset: usize, count: usize, num: Num, n: usize| -> Option<Vec<f64>> {
            let size = num.size() * n;
            let stride = if stride == 0 { size } else { stride };
            if count == 0 {
                return Some(Vec::new());
            }
            let end = (count - 1).checked_mul(stride)?.checked_add(offset)?.checked_add(size)?;
            if end > data.len() {
                return None;
            }
            let mut out = Vec::with_capacity(count * n);
            for k in 0..count {
                for c in 0..n {
                    out.push(num.read(&data[offset + k * stride + c * num.size()..], false));
                }
            }
            Some(out)
        };
        let mut v = match a["bufferView"].as_u64() {
            Some(b) => {
                let (d, s) = self.view(b as usize).ok_or_else(bad)?;
                read(d, s, a["byteOffset"].as_u64().unwrap_or(0) as usize, count, num, n).ok_or_else(bad)?
            }
            None => vec![0.0; count * n],
        };
        // Sparse data replaces single elements.
        if let Some(s) = a.get("sparse") {
            let m = s["count"].as_u64().ok_or_else(bad)? as usize;
            if m > count {
                return Err(bad());
            }
            let (ix, vals) = (&s["indices"], &s["values"]);
            let (ik, _) = kind(ix["componentType"].as_u64()).ok_or_else(bad)?;
            let (d, _) = ix["bufferView"].as_u64().and_then(|b| self.view(b as usize)).ok_or_else(bad)?;
            let ids = read(d, 0, ix["byteOffset"].as_u64().unwrap_or(0) as usize, m, ik, 1).ok_or_else(bad)?;
            let (d, _) = vals["bufferView"].as_u64().and_then(|b| self.view(b as usize)).ok_or_else(bad)?;
            let new = read(d, 0, vals["byteOffset"].as_u64().unwrap_or(0) as usize, m, num, n).ok_or_else(bad)?;
            for (k, id) in ids.iter().enumerate() {
                let id = *id as usize;
                if id >= count {
                    return Err(bad());
                }
                v[id * n..id * n + n].copy_from_slice(&new[k * n..k * n + n]);
            }
        }
        let k = if normalized && !whole { 1.0 / full } else { 1.0 };
        // Colors can have three or four numbers. Missing numbers are 1.
        let mut out = Vec::with_capacity(count * width);
        for e in v.chunks_exact(n) {
            for c in 0..width {
                out.push(e.get(c).map_or(1.0, |v| (v * k).max(if normalized { -1.0 } else { f64::MIN }) as f32));
            }
        }
        Ok(out)
    }
}

fn gltf(bytes: &[u8], load: Loader) -> Result<Model, String> {
    let (json, mut glb): (&[u8], Option<Vec<u8>>) = if bytes.starts_with(b"glTF") {
        let word =
            |i: usize| bytes.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or("The GLB file is not complete");
        if word(4)? != 2 {
            return Err("The import reads version 2 of the GLB format only".into());
        }
        let len = word(8)?;
        if len > bytes.len() || len < 20 {
            return Err("The GLB file is not complete".into());
        }
        let (mut at, mut json, mut bin) = (12usize, None, None);
        while at + 8 <= len {
            let (n, kind) = (word(at)?, word(at + 4)?);
            let data = at.checked_add(8 + n).filter(|e| *e <= len).and_then(|e| bytes.get(at + 8..e)).ok_or("The GLB file has an invalid block")?;
            match kind {
                0x4E4F_534A if json.is_none() => json = Some(data),
                0x004E_4942 if bin.is_none() => bin = Some(data.to_vec()),
                _ => {}
            }
            at += 8 + n.next_multiple_of(4);
        }
        (json.ok_or("The GLB file has no JSON block")?, bin)
    } else {
        (bytes, None)
    };
    let json: Value = serde_json::from_slice(json).map_err(|e| format!("The glTF file has invalid JSON: {e}"))?;
    if !json["asset"]["version"].as_str().unwrap_or("").starts_with('2') {
        return Err("The import reads version 2 of the glTF format only".into());
    }
    let mut notes = Vec::new();
    for e in json["extensionsRequired"].as_array().into_iter().flatten().filter_map(|e| e.as_str()) {
        if !matches!(
            e,
            "KHR_texture_transform"
                | "KHR_materials_emissive_strength"
                | "KHR_materials_unlit"
                | "KHR_materials_clearcoat"
                | "KHR_materials_transmission"
                | "KHR_materials_ior"
                | "KHR_materials_specular"
                | "KHR_materials_sheen"
                | "KHR_materials_volume"
                | "KHR_lights_punctual"
                | "KHR_mesh_quantization"
        ) {
            return Err(format!("The glTF file needs the extension {e}, which the import does not support"));
        }
    }
    let mut buffers = Vec::new();
    for (i, b) in json["buffers"].as_array().into_iter().flatten().enumerate() {
        let data = match b["uri"].as_str() {
            Some(u) => uri_bytes(u, load)?,
            None if i == 0 => glb.take().ok_or("The glTF file has a buffer without data")?,
            None => return Err("The glTF file has a buffer without data".into()),
        };
        if (data.len() as u64) < b["byteLength"].as_u64().unwrap_or(0) {
            return Err("A buffer of the glTF file is not complete".into());
        }
        buffers.push(data);
    }
    let g = Gltf { json, buffers, budget: std::cell::Cell::new(MAX_VERTICES * 16), load };
    let mut scene = Scene::default();
    if g.list("nodes").len() > MAX_NODES || g.list("materials").len() > MAX_MATERIALS || g.list("textures").len() > MAX_TEXTURES {
        return Err("The glTF file has too many objects".into());
    }
    // The same image can be in several textures.
    let mut images: HashMap<usize, Option<u32>> = HashMap::new();
    let mut materials = Vec::new();
    for (i, m) in g.list("materials").iter().enumerate() {
        let m = gltf_material(&g, m, i, &mut scene, &mut images, &mut notes);
        materials.push(scene.add_material(m));
    }
    let mut fallback = None;
    let mut meshes: Vec<Option<(u32, Vec<u32>)>> = Vec::new();
    for (i, m) in g.list("meshes").iter().enumerate() {
        let name = m["name"].as_str().map_or_else(|| format!("Mesh {}", i + 1), |n| n.chars().take(200).collect());
        let mut mesh = Mesh::new(&name);
        let mut own = Vec::new();
        for p in m["primitives"].as_array().into_iter().flatten() {
            let Some(part) = gltf_primitive(&g, p, &mut notes)? else { continue };
            if mesh.triangles.len() + part.triangles.len() > MAX_TRIANGLES || mesh.positions.len() + part.positions.len() > MAX_VERTICES {
                return Err("The glTF file has too many triangles".into());
            }
            join(&mut mesh, part);
            own.push(match p["material"].as_u64().and_then(|m| materials.get(m as usize)) {
                Some(id) => *id,
                // The default material of the specification is a white metal.
                None => *fallback.get_or_insert_with(|| {
                    scene.add_material(Material { base_color: Vec3::ONE, metallic: 0.0, roughness: 0.6, ..Material::named("Default") })
                }),
            });
        }
        if mesh.triangles.is_empty() {
            meshes.push(None);
            continue;
        }
        let id = scene.new_id();
        scene.meshes.insert(id, Arc::new(mesh));
        meshes.push(Some((id, own)));
    }
    if !g.list("animations").is_empty() {
        notes.push("Animations are not imported".into());
    }
    if !g.list("skins").is_empty() {
        notes.push("Skins are not imported. The model has its rest position.".into());
    }
    // Node ids: the number in the file plus a base.
    let base = scene.next_id;
    let count = g.list("nodes").len() as u32;
    scene.next_id = base.checked_add(count).ok_or("The glTF file has too many objects")?;
    let mut parent: HashMap<u32, u32> = HashMap::new();
    for (i, n) in g.list("nodes").iter().enumerate() {
        for c in n["children"].as_array().into_iter().flatten().filter_map(|c| c.as_u64()) {
            if c < count as u64 && c != i as u64 {
                parent.entry(c as u32).or_insert(i as u32);
            }
        }
    }
    // Only the nodes of the shown scene.
    let mut shown = vec![false; count as usize];
    let roots: Vec<u64> = match g.list("scenes").get(g.json["scene"].as_u64().unwrap_or(0) as usize) {
        Some(s) => s["nodes"].as_array().into_iter().flatten().filter_map(|v| v.as_u64()).collect(),
        None => (0..count as u64).filter(|i| !parent.contains_key(&(*i as u32))).collect(),
    };
    let mut stack = roots;
    while let Some(i) = stack.pop() {
        if let Some(s) = shown.get_mut(i as usize)
            && !*s
        {
            *s = true;
            stack.extend(g.list("nodes")[i as usize]["children"].as_array().into_iter().flatten().filter_map(|c| c.as_u64()));
        }
    }
    let lights = g.json["extensions"]["KHR_lights_punctual"]["lights"].as_array();
    let mut light_count = 0;
    for (i, n) in g.list("nodes").iter().enumerate() {
        if !shown[i] {
            continue;
        }
        let name = n["name"].as_str().map_or_else(|| format!("Node {}", i + 1), |n| n.chars().take(200).collect::<String>());
        let mut kind = NodeKind::Group;
        if let Some(Some((mesh, mats))) = n["mesh"].as_u64().and_then(|m| meshes.get(m as usize)) {
            kind = NodeKind::Mesh { mesh: *mesh, materials: mats.clone(), cast_shadow: true };
        } else if let Some(l) = n["extensions"]["KHR_lights_punctual"]["light"].as_u64().and_then(|l| lights?.get(l as usize))
            && light_count < MAX_LIGHTS
        {
            light_count += 1;
            kind = NodeKind::Light { light: gltf_light(l) };
        }
        let mut node = super::scene::Node {
            id: base + i as u32,
            name,
            parent: parent.get(&(i as u32)).map(|p| base + p),
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            visible: true,
            kind,
        };
        let nums = |v: &Value, n: usize| -> Option<Vec<f32>> {
            v.as_array().filter(|a| a.len() == n)?.iter().map(|v| v.as_f64().map(|v| v as f32)).collect()
        };
        if let Some(m) = nums(&n["matrix"], 16) {
            let mut a = [0.0; 16];
            a.copy_from_slice(&m);
            node.set_matrix(&Mat4::from_array(a));
        } else {
            if let Some(t) = nums(&n["translation"], 3) {
                node.translation = vec3(t[0], t[1], t[2]);
            }
            if let Some(r) = nums(&n["rotation"], 4) {
                node.rotation = Quat { x: r[0], y: r[1], z: r[2], w: r[3] }.normalized();
            }
            if let Some(s) = nums(&n["scale"], 3) {
                node.scale = vec3(s[0], s[1], s[2]);
            }
        }
        scene.nodes.push(node);
    }
    scene.prune();
    Ok(Model { scene, notes, z_up: false })
}

fn gltf_light(l: &Value) -> Light {
    let c = |i: usize| l["color"][i].as_f64().unwrap_or(1.0) as f32;
    let kind = match l["type"].as_str() {
        Some("point") => LightKind::Point,
        Some("spot") => LightKind::Spot {
            inner: (l["spot"]["innerConeAngle"].as_f64().unwrap_or(0.0) as f32).to_degrees(),
            outer: (l["spot"]["outerConeAngle"].as_f64().unwrap_or(std::f64::consts::FRAC_PI_4) as f32).to_degrees(),
        },
        _ => LightKind::Directional,
    };
    let mut out = Light {
        kind,
        color: vec3(c(0), c(1), c(2)),
        // The unit of the scene makes a white surface white. The file has physical units.
        intensity: l["intensity"].as_f64().unwrap_or(1.0) as f32 / std::f32::consts::PI,
        range: l["range"].as_f64().unwrap_or(0.0) as f32,
        softness: if kind == LightKind::Directional { 1.0 } else { 0.0 },
        shadow: true,
    };
    super::scene::sanitize_light(&mut out);
    out
}

/// Adds the vertices and triangles of a part as a new slot.
fn join(m: &mut Mesh, p: Mesh) {
    let base = m.positions.len();
    let fill = |a: &mut Vec<Vec2>, b: &[Vec2], n: usize| {
        if !a.is_empty() || !b.is_empty() {
            a.resize(base, Vec2::ZERO);
            a.extend_from_slice(b);
            a.resize(base + n, Vec2::ZERO);
        }
    };
    let n = p.positions.len();
    fill(&mut m.uvs, &p.uvs, n);
    fill(&mut m.uvs1, &p.uvs1, n);
    if !m.colors.is_empty() || !p.colors.is_empty() {
        m.colors.resize(base, Vec4::ONE);
        m.colors.extend_from_slice(&p.colors);
        m.colors.resize(base + n, Vec4::ONE);
    }
    // Tangents need all parts. Without them, the renderer computes tangents.
    if (base == 0 || !m.tangents.is_empty()) && !p.tangents.is_empty() {
        m.tangents.extend_from_slice(&p.tangents);
    } else {
        m.tangents.clear();
    }
    m.positions.extend(p.positions);
    m.normals.extend(p.normals);
    let start = m.triangles.len() as u32;
    let count = p.triangles.len() as u32;
    m.triangles.extend(p.triangles.into_iter().map(|t| t.map(|i| i + base as u32)));
    m.slots.push(Slot { name: format!("Part {}", m.slots.len() + 1), start, count });
}

fn gltf_primitive(g: &Gltf, p: &Value, notes: &mut Vec<String>) -> Result<Option<Mesh>, String> {
    let mode = p["mode"].as_u64().unwrap_or(4);
    if !(4..=6).contains(&mode) {
        notes.push("Points and lines are not imported".into());
        return Ok(None);
    }
    if p["extensions"]["KHR_draco_mesh_compression"].is_object() {
        return Err("The glTF file uses Draco compression, which the import does not support".into());
    }
    if p.get("targets").is_some() {
        notes.push("Morph targets are not imported".into());
    }
    let a = &p["attributes"];
    let get = |key: &str, width: usize| a[key].as_u64().map(|i| g.accessor(i as usize, width, false)).transpose();
    let Some(pos) = get("POSITION", 3)? else { return Ok(None) };
    let n = pos.len() / 3;
    let v3 = |v: Vec<f32>| v.chunks_exact(3).map(|c| vec3(c[0], c[1], c[2])).collect::<Vec<_>>();
    let v2 = |v: Vec<f32>| v.chunks_exact(2).map(|c| vec2(c[0], c[1])).collect::<Vec<_>>();
    let v4 = |v: Vec<f32>| v.chunks_exact(4).map(|c| vec4(c[0], c[1], c[2], c[3])).collect::<Vec<_>>();
    let mut m = Mesh::new("");
    m.positions = v3(pos);
    if m.positions.iter().any(|p| !p.is_finite()) {
        return Err("The glTF file has a position that is not finite".into());
    }
    let index: Vec<u32> = match p["indices"].as_u64() {
        Some(i) => g.accessor_indices(i as usize)?,
        None => (0..n as u32).collect(),
    };
    if index.iter().any(|i| *i as usize >= n) {
        return Err("The glTF file has an index to a vertex that does not exist".into());
    }
    m.triangles = match mode {
        4 => index.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect(),
        5 => index.windows(3).enumerate().map(|(i, t)| if i % 2 == 0 { [t[0], t[1], t[2]] } else { [t[1], t[0], t[2]] }).collect(),
        _ => index.windows(2).skip(1).map(|t| [index[0], t[0], t[1]]).collect(),
    };
    m.triangles.retain(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0]);
    let fits = |len: usize| len == n;
    m.uvs = get("TEXCOORD_0", 2)?.map(v2).filter(|v| fits(v.len()) && v.iter().all(|v| v.is_finite())).unwrap_or_default();
    m.uvs1 = get("TEXCOORD_1", 2)?.map(v2).filter(|v| fits(v.len()) && v.iter().all(|v| v.is_finite())).unwrap_or_default();
    m.colors = get("COLOR_0", 4)?.map(v4).filter(|v| fits(v.len()) && v.iter().all(|v| v.is_finite())).unwrap_or_default();
    m.normals = get("NORMAL", 3)?.map(v3).filter(|v| fits(v.len()) && v.iter().all(|v| v.is_finite())).unwrap_or_default();
    if m.normals.is_empty() {
        // The specification asks for flat normals if the file has none.
        m.normals = vec![Vec3::ZERO; n];
        m.ensure_slots();
        let (uvs1, colors) = (std::mem::take(&mut m.uvs1), std::mem::take(&mut m.colors));
        if uvs1.is_empty() && colors.is_empty() {
            return Ok(Some(m.with_new_normals(0.0)));
        }
        // Keep the vertices when they have more data, and use the mean of the face normals.
        for t in &m.triangles {
            let [a, b, c] = t.map(|i| m.positions[i as usize]);
            let f = (b - a).cross(c - a);
            t.iter().for_each(|i| m.normals[*i as usize] += f);
        }
        m.normals.iter_mut().for_each(|n| *n = n.normalized_or(Vec3::Y));
        (m.uvs1, m.colors) = (uvs1, colors);
    } else {
        m.normals.iter_mut().for_each(|n| *n = n.normalized_or(Vec3::Y));
        m.tangents = get("TANGENT", 4)?.map(v4).filter(|v| fits(v.len()) && v.iter().all(|v| v.is_finite())).unwrap_or_default();
    }
    Ok(Some(m))
}

impl Gltf<'_> {
    fn accessor_indices(&self, i: usize) -> Result<Vec<u32>, String> {
        // `f32` keeps whole numbers up to 2^24, which is above the limit for vertices.
        let v = self.accessor(i, 1, true)?;
        v.into_iter()
            .map(|v| if v >= 0.0 && v < MAX_VERTICES as f32 { Ok(v as u32) } else { Err("The glTF file has an invalid index".to_string()) })
            .collect()
    }
}

fn gltf_material(g: &Gltf, v: &Value, i: usize, scene: &mut Scene, images: &mut HashMap<usize, Option<u32>>, notes: &mut Vec<String>) -> Material {
    let num = |v: &Value, d: f32| v.as_f64().map_or(d, |v| v as f32);
    let rgb = |v: &Value, d: Vec3| if v.is_array() { vec3(num(&v[0], 1.0), num(&v[1], 1.0), num(&v[2], 1.0)) } else { d };
    let pbr = &v["pbrMetallicRoughness"];
    let x = &v["extensions"];
    let mut m = Material::named(v["name"].as_str().map_or_else(|| format!("Material {}", i + 1), |n| n.chars().take(200).collect()));
    m.base_color = rgb(&pbr["baseColorFactor"], Vec3::ONE);
    m.opacity = num(&pbr["baseColorFactor"][3], 1.0);
    m.metallic = num(&pbr["metallicFactor"], 1.0);
    m.roughness = num(&pbr["roughnessFactor"], 1.0);
    m.emissive = rgb(&v["emissiveFactor"], Vec3::ZERO);
    m.emissive_strength = num(&x["KHR_materials_emissive_strength"]["emissiveStrength"], 1.0);
    m.double_sided = v["doubleSided"].as_bool().unwrap_or(false);
    m.alpha_cutoff = num(&v["alphaCutoff"], 0.5);
    m.alpha_mode = match v["alphaMode"].as_str() {
        Some("BLEND") => AlphaMode::Blend,
        Some("MASK") => AlphaMode::Mask,
        _ => AlphaMode::Opaque,
    };
    m.normal_scale = num(&v["normalTexture"]["scale"], 1.0);
    m.occlusion_strength = num(&v["occlusionTexture"]["strength"], 1.0);
    m.unlit = x["KHR_materials_unlit"].is_object();
    m.ior = num(&x["KHR_materials_ior"]["ior"], 1.5);
    let (coat, spec, trans, sheen, vol) = (
        &x["KHR_materials_clearcoat"],
        &x["KHR_materials_specular"],
        &x["KHR_materials_transmission"],
        &x["KHR_materials_sheen"],
        &x["KHR_materials_volume"],
    );
    m.clearcoat = num(&coat["clearcoatFactor"], 0.0);
    m.clearcoat_roughness = num(&coat["clearcoatRoughnessFactor"], 0.0);
    m.specular = num(&spec["specularFactor"], 1.0);
    m.specular_color = rgb(&spec["specularColorFactor"], Vec3::ONE);
    m.transmission = num(&trans["transmissionFactor"], 0.0);
    m.thin = num(&vol["thicknessFactor"], 0.0) == 0.0;
    m.attenuation_color = rgb(&vol["attenuationColor"], Vec3::ONE);
    m.attenuation_distance = num(&vol["attenuationDistance"], 0.0);
    if sheen.is_object() {
        let c = rgb(&sheen["sheenColorFactor"], Vec3::ZERO);
        m.sheen = c.max_component();
        m.sheen_color = if m.sheen > 0.0 { c / m.sheen } else { Vec3::ONE };
        m.sheen_roughness = num(&sheen["sheenRoughnessFactor"], 0.0);
    }
    let maps = [
        (MapSlot::BaseColor, &pbr["baseColorTexture"]),
        (MapSlot::Metallic, &pbr["metallicRoughnessTexture"]),
        (MapSlot::Roughness, &pbr["metallicRoughnessTexture"]),
        (MapSlot::Normal, &v["normalTexture"]),
        (MapSlot::Occlusion, &v["occlusionTexture"]),
        (MapSlot::Emissive, &v["emissiveTexture"]),
        (MapSlot::Clearcoat, &coat["clearcoatTexture"]),
        (MapSlot::ClearcoatRoughness, &coat["clearcoatRoughnessTexture"]),
        (MapSlot::Specular, &spec["specularTexture"]),
        (MapSlot::SpecularColor, &spec["specularColorTexture"]),
        (MapSlot::Transmission, &trans["transmissionTexture"]),
    ];
    for (slot, t) in maps {
        let Some(index) = t["index"].as_u64() else { continue };
        let Some(tex) = g.list("textures").get(index as usize) else { continue };
        let Some(source) = tex["source"].as_u64().or(tex["extensions"]["EXT_texture_webp"]["source"].as_u64()) else {
            notes.push("A texture has a format that is not supported".into());
            continue;
        };
        let id = *images.entry(source as usize).or_insert_with(|| match gltf_image(g, source as usize) {
            Ok(t) => Some(scene.add_texture(t)),
            Err(e) => {
                notes.push(e);
                None
            }
        });
        let Some(id) = id else { continue };
        let s = tex["sampler"].as_u64().and_then(|i| g.list("samplers").get(i as usize));
        let wrap = |key: &str| match s.and_then(|s| s[key].as_u64()) {
            Some(33071) => Wrap::Clamp,
            Some(33648) => Wrap::Mirror,
            _ => Wrap::Repeat,
        };
        let xf = &t["extensions"]["KHR_texture_transform"];
        let set = xf["texCoord"].as_u64().or(t["texCoord"].as_u64()).unwrap_or(0);
        let pair = |v: &Value, d: f32| vec2(num(&v[0], d), num(&v[1], d));
        m.maps.set(
            slot,
            Some(MapRef {
                source: MapSource::Texture(id),
                channel: slot.gltf_channel(),
                uv_set: (set == 1) as u8,
                offset: pair(&xf["offset"], 0.0),
                scale: pair(&xf["scale"], 1.0),
                rotation: num(&xf["rotation"], 0.0),
                wrap: [wrap("wrapS"), wrap("wrapT")],
                nearest: s.and_then(|s| s["magFilter"].as_u64()) == Some(9728),
                invert: false,
                over: false,
            }),
        );
    }
    m.sanitize();
    m
}

fn gltf_image(g: &Gltf, i: usize) -> Result<Texture, String> {
    let v = g.list("images").get(i).ok_or("The glTF file has a texture without an image")?;
    let name = v["name"]
        .as_str()
        .or(v["uri"].as_str().filter(|u| !u.starts_with("data:")))
        .map_or_else(|| format!("Image {}", i + 1), |n| n.chars().take(200).collect());
    let data;
    let bytes: &[u8] = match (v["uri"].as_str(), v["bufferView"].as_u64()) {
        (Some(u), _) => {
            data = uri_bytes(u, g.load)?;
            &data
        }
        (None, Some(b)) => g.view(b as usize).ok_or("The glTF file has an invalid image")?.0,
        _ => return Err("The glTF file has an image without data".into()),
    };
    Texture::decode(&name, bytes)
}
