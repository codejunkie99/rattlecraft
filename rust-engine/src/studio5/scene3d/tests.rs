//! Tests that use several modules together.

use serde_json::json;

use super::commands::{dispatch, pick_scene};
use super::env::EnvKind;
use super::material::{MapSlot, Material};
use super::math::{Vec3, vec2, vec3};
use super::mesh::Mesh;
use super::paint::{self, Brush};
use super::scene::{Light, NodeKind, Projection, Scene, ShadowMode, ToneMap, View, light_angles, light_rotation};
use super::stage::LayerTextures;
use super::texture::{MapRef, Texture, srgb_to_linear};
use super::{COMMANDS, State, export, import, presets, primitives, raster, unwrap};
use crate::rt_core::color::Rgba8;
use crate::session::StudioSession;
use crate::studio5::AreaState;

fn no_file(name: &str) -> Result<Vec<u8>, String> {
    Err(format!("no file {name}"))
}

/// One object without environment, ground, shadow, occlusion and tone mapping.
fn bare(mesh: Mesh, m: Material) -> Scene {
    let mut s = Scene::default();
    s.environment.source = EnvKind::None;
    s.ground.visible = false;
    s.settings.tone = ToneMap::None;
    s.settings.shadows = ShadowMode::Off;
    s.settings.occlusion = 0.0;
    s.settings.dither = false;
    let id = s.add_material(m);
    s.add_mesh("Object", None, mesh, vec![id]);
    s
}

#[test]
fn a_matte_sphere_has_the_cosine_profile_of_its_light() {
    let gray = Material { base_color: Vec3::splat(0.5), specular: 0.0, roughness: 1.0, ..Material::default() };
    let mut s = bare(primitives::sphere(Vec3::ONE, 128), gray);
    let to_light = vec3(1.0, 0.0, 1.0).normalized();
    let (azimuth, elevation) = light_angles(to_light);
    let id = s.add_node("Light", None, NodeKind::Light { light: Light::default() });
    if let Some(n) = s.node_mut(id) {
        n.rotation = light_rotation(azimuth, elevation);
    }
    s.camera.yaw = 0.0;
    s.camera.pitch = 0.0;
    s.camera.distance = 5.0;
    s.camera.projection = Projection::Orthographic;
    // The image shows 2.5 units from the bottom to the top.
    s.camera.fov = 2.0 * 0.25f32.atan().to_degrees();
    let picture = raster::render(&s, &LayerTextures::new(), 200, 200);
    for x in [20u32, 40, 60, 80, 100, 120, 140, 160, 175] {
        let (px, py) = ((x as f32 + 0.5 - 100.0) * 0.0125, -0.5 * 0.0125);
        let n = vec3(px, py, (1.0 - px * px - py * py).sqrt());
        let expected = 0.5 * n.dot(to_light).max(0.0);
        let i = (100 * 200 + x as usize) * 4;
        let got = srgb_to_linear(picture.data[i] as f32 / 255.0);
        assert!((got - expected).abs() < 0.02, "x {x}: {got} instead of {expected}");
        assert_eq!(picture.data[i + 3], 255);
    }
    assert_eq!(picture.data[3], 0, "the corner is transparent");
}

#[test]
fn only_the_ground_near_an_object_is_dark() {
    let mut s = bare(primitives::sphere(Vec3::ONE, 64), Material::default());
    s.environment = Scene::default().environment;
    s.ground.visible = true;
    s.settings.occlusion = 1.0;
    let (w, h) = (320, 240);
    // From above, the sphere hides the place where it touches the ground.
    for (pitch, contact) in [(4.0, 40), (18.0, 4), (60.0, 0)] {
        s.camera.pitch = pitch;
        let p = raster::render(&s, &LayerTextures::new(), w, h);
        let alpha = |x: u32, y: u32| p.data[((y * w + x) * 4 + 3) as usize];
        let free = (0..h).flat_map(|y| (0..60).map(move |x| (x, y))).map(|(x, y)| alpha(x, y)).max();
        assert_eq!(free, Some(0), "the ground without objects at {pitch} degrees");
        let edge = (0..h).rev().find(|y| alpha(w / 2, *y) == 255).expect("the sphere is visible");
        let dark = (edge + 2..h.min(edge + 16)).map(|y| alpha(w / 2, y)).max().unwrap_or(0);
        assert!(dark >= contact, "the darkest ground below the sphere at {pitch} degrees has {dark}");
    }
}

#[test]
fn the_picked_uv_and_the_visible_texel_are_correct_in_perspective() {
    let mut data = Vec::new();
    for y in 0..256u32 {
        for x in 0..256u32 {
            data.extend_from_slice(&[x as u8, y as u8, 40, 255]);
        }
    }
    let mut s = bare(primitives::plane(2.0, 2.0, 1), Material { base_color: Vec3::ONE, unlit: true, ..Material::default() });
    let t = s.add_texture(Texture::new("ramp", 256, 256, data).unwrap());
    let id = *s.materials.keys().next().unwrap();
    let mut m = (*s.materials[&id]).clone();
    m.maps.set(MapSlot::BaseColor, Some(MapRef::texture(t)));
    s.materials.insert(id, std::sync::Arc::new(m));
    s.camera.yaw = 20.0;
    s.camera.pitch = 35.0;
    s.camera.distance = 4.0;
    s.camera.fov = 45.0;
    let (w, h) = (320, 240);
    let view = View::new(&s.camera, w, h, &s.bounds());
    let picture = raster::render(&s, &LayerTextures::new(), w, h);
    for (u, v) in [(0.3f32, 0.7f32), (0.1, 0.1), (0.5, 0.5), (0.85, 0.2), (0.6, 0.9)] {
        let (p, _) = view.project(vec3((u - 0.5) * 2.0, 0.0, (v - 0.5) * 2.0)).unwrap();
        let hit = pick_scene(&s, w, h, p.x, p.y).unwrap();
        let uv = hit.uv.unwrap();
        assert!((uv - vec2(u, v)).length() < 1e-3, "{uv:?} instead of {u} {v}");
        assert!(hit.normal.y > 0.99);
        // The color of the pixel is the texture at the UV position of the center of the pixel.
        let (x, y) = (p.x as u32, p.y as u32);
        let uv = pick_scene(&s, w, h, x as f32 + 0.5, y as f32 + 0.5).unwrap().uv.unwrap();
        let i = (y as usize * w as usize + x as usize) * 4;
        for (k, c) in [(0, uv.x), (1, uv.y)] {
            let (got, want) = (picture.data[i + k] as f32, c * 256.0 - 0.5);
            assert!((got - want).abs() < 5.0, "channel {k} at {u} {v}: {got} instead of {want}");
        }
    }
    assert!(pick_scene(&s, w, h, 1.0, 1.0).is_none());
    assert!(pick_scene(&s, w, h, f32::NAN, 1.0).is_none());
}

fn box_scene() -> Scene {
    let mut s = Scene::with_light();
    let m = Material { base_color: vec3(0.8, 0.2, 0.1), metallic: 0.25, roughness: 0.625, clearcoat: 0.5, ior: 1.4, ..Material::named("Büchse") };
    let m = s.add_material(m);
    let size = primitives::ShapeSize { width: 1.0, height: 2.0, depth: 3.0, edge: 0.0, segments: 8 };
    let id = s.add_mesh("Kiste ü", None, primitives::shape("box", &size).unwrap(), vec![m]);
    if let Some(n) = s.node_mut(id) {
        n.translation = vec3(0.5, 1.0, -2.0);
    }
    s
}

fn close(a: Vec3, b: Vec3) -> bool {
    (a - b).max_abs() < 1e-4
}

#[test]
fn a_glb_file_keeps_the_shape_and_the_material() {
    let s = box_scene();
    let out = export::write(&s, &LayerTextures::new(), "glb", "model").unwrap();
    assert_eq!(out.files[0].0, "model.glb");
    let back = import::read("model.glb", &out.files[0].1, &no_file).unwrap().scene;
    assert_eq!(back.triangle_count(), s.triangle_count());
    assert!(close(back.bounds().min, s.bounds().min) && close(back.bounds().max, s.bounds().max));
    let (a, b) = (s.materials.values().next().unwrap(), back.materials.values().next().unwrap());
    assert_eq!(a.name, b.name);
    assert!(close(a.base_color, b.base_color));
    assert_eq!((a.metallic, a.roughness, a.clearcoat, a.ior), (b.metallic, b.roughness, b.clearcoat, b.ior));
    assert!(back.nodes.iter().any(|n| matches!(n.kind, NodeKind::Light { .. })));
    assert!(export::write(&s, &LayerTextures::new(), "fbx", "model").is_err());
}

#[test]
fn obj_and_stl_files_keep_the_shape() {
    let s = box_scene();
    let out = export::write(&s, &LayerTextures::new(), "obj", "my model").unwrap();
    assert_eq!(out.files[1].0, "my_model.mtl");
    let mtl = out.files[1].1.clone();
    let load = move |name: &str| if name == "my_model.mtl" { Ok(mtl.clone()) } else { Err("missing".to_string()) };
    let back = import::read("my model.obj", &out.files[0].1, &load).unwrap().scene;
    assert_eq!(back.triangle_count(), s.triangle_count());
    assert!(close(back.bounds().min, s.bounds().min) && close(back.bounds().max, s.bounds().max));
    let b = back.materials.values().next().unwrap();
    assert!((b.roughness - 0.625).abs() < 1e-4 && (b.metallic - 0.25).abs() < 1e-4 && (b.base_color.x - 0.8).abs() < 1e-3);

    let out = export::write(&s, &LayerTextures::new(), "stl", "model").unwrap();
    assert_eq!(out.files[0].1.len(), 84 + 50 * s.triangle_count());
    let mut back = Scene::default();
    import::read("model.stl", &out.files[0].1, &no_file).unwrap().add_to(&mut back, "Model", 0, false).unwrap();
    assert_eq!(back.triangle_count(), s.triangle_count());
    assert!(close(back.bounds().min, s.bounds().min) && close(back.bounds().max, s.bounds().max));
}

const OBJ: &str = "mtllib a.mtl\nv 0 0 0\nv 2 0 0\nv 2 2 0\nv 0 2 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nusemtl red\nf -4/-4 -3/-3 -2/-2 -1/-1\n";
const MTL: &str = "newmtl red\nKd 1 0 0\nNs 6\nd 0.25\nNi 1.3\n";
const PLY: &str = "ply\nformat ascii 1.0\nelement vertex 4\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0 255 0 0\n1 0 0 255 0 0\n1 1 0 255 0 0\n0 1 0 255 0 0\n4 0 1 2 3\n";
const STL: &str = "solid a\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid a\n";

#[test]
fn small_text_files_give_the_correct_meshes() {
    let load = |name: &str| if name == "a.mtl" { Ok(MTL.as_bytes().to_vec()) } else { Err("missing".to_string()) };
    let s = import::read("a.obj", OBJ.as_bytes(), &load).unwrap().scene;
    let mesh = s.meshes.values().next().unwrap();
    assert_eq!(mesh.triangles.len(), 2);
    assert!((mesh.area() - 4.0).abs() < 1e-5);
    // The corner at the origin has V = 0 in the file, which is the bottom of the image.
    let k = mesh.positions.iter().position(|p| *p == Vec3::ZERO).unwrap();
    assert_eq!(mesh.uvs[k], vec2(0.0, 1.0));
    let m = s.materials.values().next().unwrap();
    assert_eq!((m.name.as_str(), m.base_color, m.opacity, m.ior), ("red", vec3(1.0, 0.0, 0.0), 0.25, 1.3));
    assert!((m.roughness - (2.0f32 / 8.0).sqrt().sqrt()).abs() < 1e-6);
    assert!(!import::read("a.obj", OBJ.as_bytes(), &no_file).unwrap().notes.is_empty(), "a missing material file gives a note");

    let s = import::read("a.ply", PLY.as_bytes(), &no_file).unwrap().scene;
    let mesh = s.meshes.values().next().unwrap();
    assert!((mesh.area() - 1.0).abs() < 1e-6);
    assert!(mesh.colors.iter().all(|c| c.x > 0.99 && c.y == 0.0));

    let s = import::read("a.stl", STL.as_bytes(), &no_file).unwrap().scene;
    assert!((s.meshes.values().next().unwrap().area() - 0.5).abs() < 1e-6);
}

#[test]
fn a_binary_ply_file_has_the_same_mesh_in_both_byte_orders() {
    for big in [false, true] {
        let order = if big { "big" } else { "little" };
        let mut b = format!("ply\nformat binary_{order}_endian 1.0\nelement vertex 3\nproperty double x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar ushort vertex_indices\nend_header\n").into_bytes();
        for (x, y) in [(0.0f64, 0.0f32), (3.0, 0.0), (0.0, 2.0)] {
            b.extend(if big { x.to_be_bytes() } else { x.to_le_bytes() });
            b.extend(if big { y.to_be_bytes() } else { y.to_le_bytes() });
            b.extend([0u8; 4]);
        }
        b.push(3);
        for i in 0..3u16 {
            b.extend(if big { i.to_be_bytes() } else { i.to_le_bytes() });
        }
        let s = import::read("a.ply", &b, &no_file).unwrap().scene;
        assert!((s.meshes.values().next().unwrap().area() - 3.0).abs() < 1e-6);
        assert!(import::read("a.ply", &b[..b.len() - 1], &no_file).is_err());
    }
}

#[test]
fn damaged_files_never_cause_a_panic() {
    let glb = export::write(&box_scene(), &LayerTextures::new(), "glb", "m").unwrap().files.remove(0).1;
    let stl = export::write(&box_scene(), &LayerTextures::new(), "stl", "m").unwrap().files.remove(0).1;
    let files: [(&str, Vec<u8>); 5] = [("a.obj", OBJ.into()), ("a.ply", PLY.into()), ("a.stl", STL.into()), ("b.stl", stl), ("a.glb", glb)];
    let mut r = 12345u32;
    let mut next = || {
        r = r.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (r >> 8) as usize
    };
    for (name, bytes) in &files {
        for n in 0..bytes.len() {
            let _ = import::read(name, &bytes[..n], &no_file);
        }
        for _ in 0..2000 {
            let mut b = bytes.clone();
            for _ in 0..1 + next() % 3 {
                let i = next() % b.len();
                b[i] = next() as u8;
            }
            let _ = import::read(name, &b, &no_file);
        }
        // The material reader gets damaged data too.
        let _ = import::read("a.obj", OBJ.as_bytes(), &|_: &str| Ok(bytes.clone()));
    }
}

#[test]
fn each_preset_has_an_image_for_each_map() {
    for k in 0..presets::NAMES.len() {
        let (m, images) = presets::material(k, k % 2 == 0, 2.0).unwrap();
        assert_eq!(m.name, presets::NAMES[k]);
        assert_eq!(m.maps.iter().count(), images.len());
        assert!(images.iter().all(|(slot, _)| m.maps.get(*slot).is_some()));
    }
    assert!(presets::NAMES.len() >= 20);
    assert!(presets::material(presets::NAMES.len(), true, 1.0).is_err());
}

fn session() -> StudioSession {
    StudioSession::new_blank("Test", 96, 64, Rgba8::new(255, 255, 255, 255))
}

#[test]
fn commands_make_and_change_a_3d_layer() {
    let mut s = session();
    let r = dispatch(&mut s, "scene3d.addPrimitive", &json!({"shape": "sphere", "color": "#ff0000"})).unwrap();
    let layer = r["layer"].as_u64().unwrap() as u32;
    let i = s.doc.find_layer_index(layer).unwrap();
    let before = s.doc.layers[i].pixels.data.clone();
    assert!(before.chunks_exact(4).any(|p| p[3] == 255), "the sphere is visible");
    dispatch(&mut s, "scene3d.applyPreset", &json!({"preset": "gold"})).unwrap();
    assert_ne!(before, s.doc.layers[i].pixels.data);
    let info = dispatch(&mut s, "scene3d.info", &json!({})).unwrap();
    assert_eq!(info["layer"], json!(layer));

    // A wrong parameter and a locked layer change nothing.
    let now = s.doc.layers[i].pixels.data.clone();
    s.dirty = false;
    assert!(dispatch(&mut s, "scene3d.setMaterial", &json!({"roughness": 7.0})).is_err());
    s.doc.layers[i].flags.locked_all = true;
    assert!(dispatch(&mut s, "scene3d.setMaterial", &json!({"roughness": 0.9})).is_err());
    assert!(!s.dirty);
    assert_eq!(now, s.doc.layers[i].pixels.data);
}

#[test]
fn each_command_works_without_parameters_or_names_the_problem() {
    for c in COMMANDS {
        let mut s = session();
        dispatch(&mut s, "scene3d.addPrimitive", &json!({})).unwrap();
        // These commands need a file. Other tests cover their parts.
        if ["scene3d.export", "scene3d.turntable"].contains(&c.id) {
            continue;
        }
        match dispatch(&mut s, c.id, &json!({})) {
            Ok(v) => assert!(v.is_object(), "{}", c.id),
            Err(e) => assert!(e.len() > 10 && !e.starts_with("Unknown command"), "{}: {e}", c.id),
        }
    }
}

#[test]
fn the_project_data_gives_the_same_picture() {
    let mut s = session();
    let r = dispatch(&mut s, "scene3d.addPrimitive", &json!({"shape": "torus"})).unwrap();
    let layer = r["layer"].as_u64().unwrap() as u32;
    dispatch(&mut s, "scene3d.applyPreset", &json!({"preset": "leather"})).unwrap();
    let chunks = s.v5.scene3d.save_chunks();
    let mut back = State::default();
    back.load_chunks(&chunks).unwrap();
    let (a, b) = (s.v5.scene3d.scene(layer).unwrap(), back.scene(layer).unwrap());
    let none = LayerTextures::new();
    assert_eq!(raster::render(a, &none, 80, 60).data, raster::render(b, &none, 80, 60).data);
    // Damaged data gives an error and keeps the old state.
    for k in 0..chunks.len() {
        let mut bad = chunks.clone();
        let half = bad[k].data.len() / 2;
        bad[k].data.truncate(half);
        assert!(back.load_chunks(&bad).is_err(), "{}", bad[k].name);
        assert!(back.scene(layer).is_some());
    }
}

/// A cube without light effects, seen from the front.
fn cube() -> Scene {
    let mut s = bare(
        primitives::shape("box", &primitives::ShapeSize::default()).unwrap(),
        Material { base_color: Vec3::ONE, unlit: true, ..Material::default() },
    );
    s.camera.yaw = 0.0;
    s.camera.pitch = 0.0;
    s.camera.distance = 5.0;
    s
}

#[test]
fn a_stroke_on_a_cube_changes_only_the_visible_face() {
    let s = cube();
    let brush = Brush { size: 30.0, hardness: 1.0, color: [255, 0, 0], texture_size: 256, ..Brush::default() };
    let done = paint::stroke(&s, &LayerTextures::new(), 200, 200, None, &brush, &[[90.0, 100.0, 1.0], [110.0, 100.0, 1.0]]).unwrap();
    assert!(done.texels > 100);
    let red = |yaw: f32, pitch: f32| {
        let mut t = done.scene.clone();
        t.camera.yaw = yaw;
        t.camera.pitch = pitch;
        let p = raster::render(&t, &LayerTextures::new(), 200, 200);
        p.data.chunks_exact(4).filter(|p| p[3] > 200 && p[1] < 100).count()
    };
    assert!(red(0.0, 0.0) > 800, "the front has paint");
    for (yaw, pitch) in [(90.0, 0.0), (180.0, 0.0), (270.0, 0.0), (0.0, 89.0), (0.0, -89.0)] {
        assert_eq!(red(yaw, pitch), 0, "yaw {yaw}, pitch {pitch}");
    }
}

#[test]
fn a_stroke_over_an_edge_has_no_gap() {
    let mut s = cube();
    s.camera.yaw = 45.0;
    let brush = Brush { size: 24.0, hardness: 1.0, color: [255, 0, 0], texture_size: 512, ..Brush::default() };
    let done = paint::stroke(&s, &LayerTextures::new(), 200, 200, None, &brush, &[[80.0, 100.0, 1.0], [120.0, 100.0, 1.0]]).unwrap();
    let p = raster::render(&done.scene, &LayerTextures::new(), 200, 200);
    for x in 80..120 {
        let i = (100 * 200 + x) * 4;
        assert!(p.data[i] > 250 && p.data[i + 1] < 5, "x {x}: {:?}", &p.data[i..i + 4]);
    }
}

#[test]
fn undo_removes_a_stroke_in_one_step() {
    let mut s = session();
    let r = dispatch(&mut s, "scene3d.addPrimitive", &json!({"shape": "box"})).unwrap();
    let layer = r["layer"].as_u64().unwrap() as u32;
    let i = s.doc.find_layer_index(layer).unwrap();
    let before = (s.doc.layers[i].pixels.data.clone(), s.v5.scene3d.scene(layer).unwrap().textures.len());
    let r = dispatch(&mut s, "scene3d.paint", &json!({"points": [[40, 32, 1], [56, 32]], "size": 12, "color": "#00ff00"})).unwrap();
    assert!(r["texels"].as_u64().unwrap() > 0);
    assert_ne!(before.0, s.doc.layers[i].pixels.data);
    assert_eq!(s.v5.scene3d.scene(layer).unwrap().textures.len(), before.1 + 1);
    assert!(s.undo());
    let i = s.doc.find_layer_index(layer).unwrap();
    assert_eq!(before.0, s.doc.layers[i].pixels.data);
    assert_eq!(s.v5.scene3d.scene(layer).unwrap().textures.len(), before.1);

    // A stroke beside the object changes nothing.
    s.dirty = false;
    let r = dispatch(&mut s, "scene3d.paint", &json!({"points": [[-500, -500]]})).unwrap();
    assert_eq!(r["texels"], json!(0));
    assert!(!s.dirty);
}

#[test]
fn the_unwrap_gives_each_triangle_its_own_place() {
    let shape = primitives::shape("box", &primitives::ShapeSize::default()).unwrap();
    assert!(unwrap::overlaps(&shape), "the faces of a box share the image");
    for shape in [shape, primitives::sphere(Vec3::ONE, 32)] {
        for method in [0, 1] {
            let m = unwrap::unwrap(&shape, method, 0.01, 50.0);
            m.check().unwrap();
            assert_eq!(m.triangles.len(), shape.triangles.len());
            assert!(!unwrap::overlaps(&m), "{} with method {method}", shape.name);
        }
    }
}

#[test]
fn the_sharp_plane_stays_in_its_place_for_each_point_of_the_lens() {
    let s = cube();
    let v = View::new(&s.camera, 200, 100, &s.bounds());
    let p = s.camera.target + v.right * 0.4 + v.up * 0.3;
    let other = v.through_lens(vec2(0.3, -0.2), s.camera.focus_distance(), vec2(0.0, 0.0));
    let (a, b) = (v.project(p).unwrap().0, other.project(p).unwrap().0);
    assert!((a - b).length() < 0.01, "{a:?} {b:?}");
    let ray = other.ray(b.x, b.y);
    assert!(close(ray.at(other.project(p).unwrap().1), p));
    let far = p - v.back * 3.0;
    assert!((v.project(far).unwrap().0 - other.project(far).unwrap().0).length() > 1.0);
}

#[test]
fn saved_cameras_come_back_from_the_project() {
    let mut s = session();
    dispatch(&mut s, "scene3d.addPrimitive", &json!({})).unwrap();
    dispatch(&mut s, "scene3d.setCamera", &json!({"yaw": 70})).unwrap();
    let r = dispatch(&mut s, "scene3d.saveCamera", &json!({"name": "Side"})).unwrap();
    let layer = r["layer"].as_u64().unwrap() as u32;
    dispatch(&mut s, "scene3d.setCamera", &json!({"yaw": 10})).unwrap();
    let mut back = State::default();
    back.load_chunks(&s.v5.scene3d.save_chunks()).unwrap();
    s.v5.scene3d = back;
    dispatch(&mut s, "scene3d.useCamera", &json!({"camera": r["camera"]})).unwrap();
    assert!((s.v5.scene3d.scene(layer).unwrap().camera.yaw - 70.0).abs() < 1e-3);
    dispatch(&mut s, "scene3d.renameCamera", &json!({"name": "Left"})).unwrap();
    dispatch(&mut s, "scene3d.deleteCamera", &json!({})).unwrap();
    assert!(dispatch(&mut s, "scene3d.useCamera", &json!({})).is_err());
}
