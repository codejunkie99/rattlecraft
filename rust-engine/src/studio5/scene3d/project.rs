//! The scenes of a document in the project file.
//!
//! One JSON chunk has the structure. Each mesh, texture and panorama has its own chunk. The
//! numbers of meshes and panoramas are little-endian `f32` and `u32` with zlib compression.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::sync::Arc;

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::{Deserialize, Serialize};

use super::env::Environment;
use super::export::texture_file;
use super::material::Material;
use super::math::{Vec2, Vec3, Vec4};
use super::mesh::{MAX_TRIANGLES, MAX_VERTICES, Mesh, Slot};
use super::scene::{Camera, Ground, MAX_TEXTURES, Node, RenderSettings, Scene};
use super::texture::{HdrImage, Texture};
use crate::studio5::Chunk;

const INDEX: &str = "scenes.json";
/// The largest panorama in pixels.
const MAX_PANORAMA: u64 = 16_384 * 8_192;

#[derive(Serialize, Deserialize)]
struct SlotInfo {
    name: String,
    start: u32,
    count: u32,
}

#[derive(Serialize, Deserialize)]
struct MeshInfo {
    id: u32,
    name: String,
    vertices: usize,
    triangles: usize,
    /// Which optional arrays exist: UV, second UV, colors, tangents.
    arrays: [bool; 4],
    slots: Vec<SlotInfo>,
}

#[derive(Serialize, Deserialize)]
struct ImageInfo {
    id: u32,
    name: String,
    w: u32,
    h: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SceneInfo {
    layer: u32,
    name: String,
    nodes: Vec<Node>,
    materials: BTreeMap<u32, Material>,
    meshes: Vec<MeshInfo>,
    textures: Vec<ImageInfo>,
    panoramas: Vec<ImageInfo>,
    camera: Camera,
    environment: Environment,
    ground: Ground,
    settings: RenderSettings,
    next_id: u32,
}

#[derive(Serialize, Deserialize)]
struct Index {
    version: u32,
    scenes: Vec<SceneInfo>,
}

fn pack(data: &[u8]) -> Vec<u8> {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
    // Writing into a `Vec` cannot fail.
    let _ = z.write_all(data);
    z.finish().unwrap_or_default()
}

/// Decompresses data that must have the length `len`. A wrong file cannot use more memory.
fn unpack(data: &[u8], len: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    ZlibDecoder::new(data).take(len as u64 + 1).read_to_end(&mut out).map_err(|e| format!("The 3D data of the project is damaged: {e}"))?;
    if out.len() != len {
        return Err("The 3D data of the project is damaged: wrong length".into());
    }
    Ok(out)
}

fn put(out: &mut Vec<u8>, v: &[f32]) {
    v.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
}

pub fn save(scenes: &BTreeMap<u32, Arc<Scene>>) -> Vec<Chunk> {
    if scenes.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut index = Index { version: 1, scenes: Vec::new() };
    for (layer, s) in scenes {
        let mut info = SceneInfo {
            layer: *layer,
            name: s.name.clone(),
            nodes: s.nodes.clone(),
            materials: s.materials.iter().map(|(k, v)| (*k, (**v).clone())).collect(),
            meshes: Vec::new(),
            textures: Vec::new(),
            panoramas: Vec::new(),
            camera: s.camera,
            environment: s.environment.clone(),
            ground: s.ground,
            settings: s.settings,
            next_id: s.next_id,
        };
        for (id, m) in &s.meshes {
            let mut b = Vec::new();
            m.positions.iter().for_each(|p| put(&mut b, &[p.x, p.y, p.z]));
            m.normals.iter().for_each(|p| put(&mut b, &[p.x, p.y, p.z]));
            m.uvs.iter().for_each(|p| put(&mut b, &[p.x, p.y]));
            m.uvs1.iter().for_each(|p| put(&mut b, &[p.x, p.y]));
            m.colors.iter().for_each(|p| put(&mut b, &[p.x, p.y, p.z, p.w]));
            m.tangents.iter().for_each(|p| put(&mut b, &[p.x, p.y, p.z, p.w]));
            m.triangles.iter().flatten().for_each(|i| b.extend_from_slice(&i.to_le_bytes()));
            chunks.push(Chunk::new(format!("{layer}/mesh/{id}"), pack(&b)));
            info.meshes.push(MeshInfo {
                id: *id,
                name: m.name.clone(),
                vertices: m.positions.len(),
                triangles: m.triangles.len(),
                arrays: [!m.uvs.is_empty(), !m.uvs1.is_empty(), !m.colors.is_empty(), !m.tangents.is_empty()],
                slots: m.slots.iter().map(|s| SlotInfo { name: s.name.clone(), start: s.start, count: s.count }).collect(),
            });
        }
        for (id, t) in &s.textures {
            if let Ok((_, bytes)) = texture_file(t) {
                chunks.push(Chunk::new(format!("{layer}/texture/{id}"), bytes));
                info.textures.push(ImageInfo { id: *id, name: t.name.clone(), w: t.w(), h: t.h() });
            }
        }
        for (id, p) in &s.panoramas {
            let mut b = Vec::with_capacity(p.data.len() * 12);
            p.data.iter().for_each(|c| put(&mut b, c));
            chunks.push(Chunk::new(format!("{layer}/panorama/{id}"), pack(&b)));
            info.panoramas.push(ImageInfo { id: *id, name: String::new(), w: p.w, h: p.h });
        }
        index.scenes.push(info);
    }
    if let Ok(json) = serde_json::to_vec(&index) {
        chunks.insert(0, Chunk::new(INDEX, json));
    }
    chunks
}

/// Reads numbers from the start of the data.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn floats<const N: usize>(&mut self, count: usize) -> Vec<[f32; N]> {
        let (now, rest) = self.0.split_at((count * N * 4).min(self.0.len()));
        self.0 = rest;
        now.chunks_exact(N * 4)
            .map(|e| {
                let mut v = [0.0; N];
                for (v, b) in v.iter_mut().zip(e.chunks_exact(4)) {
                    *v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                }
                v
            })
            .collect()
    }
}

fn load_mesh(i: MeshInfo, data: &[u8]) -> Result<Mesh, String> {
    if i.vertices > MAX_VERTICES || i.triangles > MAX_TRIANGLES {
        return Err("A mesh of the project is too large".into());
    }
    let width = 24 + i.arrays[0] as usize * 8 + i.arrays[1] as usize * 8 + i.arrays[2] as usize * 16 + i.arrays[3] as usize * 16;
    let data = unpack(data, i.vertices * width + i.triangles * 12)?;
    let mut r = Reader(&data);
    let mut m = Mesh::new(i.name);
    let count = |on: bool| if on { i.vertices } else { 0 };
    m.positions = r.floats::<3>(i.vertices).into_iter().map(Vec3::from).collect();
    m.normals = r.floats::<3>(i.vertices).into_iter().map(Vec3::from).collect();
    m.uvs = r.floats::<2>(count(i.arrays[0])).into_iter().map(Vec2::from).collect();
    m.uvs1 = r.floats::<2>(count(i.arrays[1])).into_iter().map(Vec2::from).collect();
    m.colors = r.floats::<4>(count(i.arrays[2])).into_iter().map(Vec4::from).collect();
    m.tangents = r.floats::<4>(count(i.arrays[3])).into_iter().map(Vec4::from).collect();
    m.triangles = r.0.chunks_exact(12).map(|t| [0, 4, 8].map(|k| u32::from_le_bytes([t[k], t[k + 1], t[k + 2], t[k + 3]]))).collect();
    m.slots = i.slots.into_iter().map(|s| Slot { name: s.name, start: s.start, count: s.count }).collect();
    m.check()?;
    Ok(m)
}

pub fn load(chunks: &[Chunk]) -> Result<BTreeMap<u32, Arc<Scene>>, String> {
    let mut out = BTreeMap::new();
    let Some(index) = chunks.iter().find(|c| c.name == INDEX) else { return Ok(out) };
    let index: Index = serde_json::from_slice(&index.data).map_err(|e| format!("The 3D data of the project is damaged: {e}"))?;
    if index.version != 1 {
        return Err(format!("The 3D data of the project has the version {}. This program reads version 1.", index.version));
    }
    let find =
        |name: String| chunks.iter().find(|c| c.name == name).map(|c| c.data.as_slice()).ok_or_else(|| format!("The project has no data for {name}"));
    for i in index.scenes {
        if i.textures.len() > MAX_TEXTURES || i.panoramas.len() > MAX_TEXTURES {
            return Err("The project has too many textures".into());
        }
        let mut s = Scene {
            name: i.name,
            nodes: i.nodes,
            materials: i.materials.into_iter().map(|(k, m)| (k, Arc::new(m))).collect(),
            camera: i.camera,
            environment: i.environment,
            ground: i.ground,
            settings: i.settings,
            next_id: i.next_id,
            ..Scene::default()
        };
        for m in i.meshes {
            let id = m.id;
            let data = find(format!("{}/mesh/{id}", i.layer))?;
            s.meshes.insert(id, Arc::new(load_mesh(m, data)?));
        }
        for t in i.textures {
            let image = Texture::decode(&t.name, find(format!("{}/texture/{}", i.layer, t.id))?)?;
            s.textures.insert(t.id, Arc::new(image));
        }
        for p in i.panoramas {
            let n = p.w as u64 * p.h as u64;
            if n == 0 || n > MAX_PANORAMA {
                return Err("A panorama of the project has an invalid size".into());
            }
            let data = unpack(find(format!("{}/panorama/{}", i.layer, p.id))?, n as usize * 12)?;
            let mut pixels = Reader(&data).floats::<3>(n as usize);
            for v in pixels.iter_mut().flatten() {
                *v = if *v > 0.0 { v.min(1e6) } else { 0.0 };
            }
            s.panoramas.insert(p.id, Arc::new(HdrImage { w: p.w, h: p.h, data: Arc::new(pixels) }));
        }
        // New objects must get ids that nothing uses.
        let ids = s
            .nodes
            .iter()
            .map(|n| n.id)
            .chain(s.meshes.keys().copied())
            .chain(s.materials.keys().copied())
            .chain(s.textures.keys().copied())
            .chain(s.panoramas.keys().copied());
        let top = ids.max().unwrap_or(0);
        s.next_id = s.next_id.max(top.checked_add(1).ok_or("The project has an invalid id")?);
        s.check()?;
        out.insert(i.layer, Arc::new(s));
    }
    Ok(out)
}
