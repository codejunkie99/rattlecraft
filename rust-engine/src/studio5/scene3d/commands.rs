//! The commands of the 3D area, their parameters, and the functions for the user interface.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};

use super::env::{Backdrop, EnvKind, STUDIOS};
use super::extrude::{self, BEVEL_SHAPES, ExtrudeParams, FONTS};
use super::material::{AlphaMode, MAP_NAMES, MapSlot, Material};
use super::math::{Aabb, Quat, Ray, Vec3, vec3};
use super::mesh::Mesh;
use super::paint::{self, Brush, Painted};
use super::presets;
use super::primitives::{self, DEPTH_SHAPES, SHAPES, ShapeSize};
use super::raster;
use super::scene::{
    Camera, Light, LightKind, MAX_LIGHTS, NodeKind, Projection, Scene, ShadowMode, ToneMap, View, ViewMode, light_angles, light_rotation,
};
use super::stage::{LayerTextures, Resources, SceneHit, Stage};
use super::texture::{Channel, HdrImage, MapRef, MapSource, Texture, color_from_srgb8, color_to_srgb8};
use super::{export, import, unwrap};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, Layer};
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::outline::{FillRule, Outline};
use crate::studio5::params::{ParamSpec as P, Params, Unit};

const fn cmd(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    cmd("scene3d.new", "New 3D Layer", "Layer", "Add a layer with an empty 3D scene and one light"),
    cmd("scene3d.addPrimitive", "3D Shape…", "Layer", "Add a basic 3D shape to the 3D layer, or to a new 3D layer"),
    cmd("scene3d.addText", "3D Text…", "Layer", "Extrude text with a bevel. Without text, the command uses the active type layer"),
    cmd("scene3d.extrudePath", "3D Extrusion from Path…", "Layer", "Extrude the active path with a bevel"),
    cmd("scene3d.depthMap", "3D Mesh from Depth Map…", "Layer", "Make a relief mesh from the brightness of the active pixel layer"),
    cmd("scene3d.postcard", "3D Postcard from Layer", "Layer", "Put the active pixel layer on a card that you can turn"),
    cmd("scene3d.import", "Import 3D Model…", "File", "Read an OBJ, STL, PLY, glTF or GLB file into a 3D layer"),
    cmd("scene3d.export", "Export 3D Model…", "File", "Write the scene of the 3D layer as GLB, OBJ or STL"),
    cmd("scene3d.info", "3D Scene Information", "Layer", "List the objects, materials, lights and the camera of the 3D layer"),
    cmd("scene3d.setNode", "3D Object Transform…", "Layer", "Move, rotate, scale, rename, show or hide an object"),
    cmd("scene3d.deleteNode", "Delete 3D Object", "Layer", "Remove an object and everything below it"),
    cmd("scene3d.duplicateNode", "Duplicate 3D Object", "Layer", "Copy an object and move the copy to its side"),
    cmd("scene3d.setMaterial", "3D Material…", "Layer", "Change the material of an object"),
    cmd("scene3d.applyPreset", "3D Material Preset…", "Layer", "Give an object a material of the library"),
    cmd("scene3d.setTexture", "3D Texture…", "Layer", "Use an image file or a layer of the document as a map of a material"),
    cmd(
        "scene3d.paint",
        "Paint on 3D Object",
        "Layer",
        "Paint a stroke on the surface that the camera sees: color, roughness, metal, height, light or opacity",
    ),
    cmd("scene3d.unwrap", "3D UV Unwrap…", "Layer", "Make new UV coordinates for an object, so that a texture or paint has a place for each part"),
    cmd("scene3d.saveCamera", "Save 3D Camera…", "Layer", "Keep the present view of the scene under a name"),
    cmd("scene3d.useCamera", "Use Saved 3D Camera", "Layer", "Go to a saved view"),
    cmd("scene3d.renameCamera", "Rename 3D Camera…", "Layer", "Give a saved view another name"),
    cmd("scene3d.deleteCamera", "Delete 3D Camera", "Layer", "Remove a saved view"),
    cmd("scene3d.addLight", "3D Light…", "Layer", "Add a directional, point, spot, area or ambient light"),
    cmd("scene3d.setLight", "3D Light Settings…", "Layer", "Change a light of the scene"),
    cmd("scene3d.setEnvironment", "3D Environment…", "Layer", "Set the light from the surroundings: studio, sky, color, gradient or panorama"),
    cmd("scene3d.setGround", "3D Ground Plane…", "Layer", "Set the shadow and the reflection on the ground"),
    cmd("scene3d.setCamera", "3D Camera…", "Layer", "Set the position and the lens of the camera"),
    cmd("scene3d.orbit", "Orbit 3D Camera", "Layer", "Turn the camera around its target"),
    cmd("scene3d.pan", "Pan 3D Camera", "Layer", "Move the camera to the side"),
    cmd("scene3d.dolly", "Dolly 3D Camera", "Layer", "Move the camera nearer or farther"),
    cmd("scene3d.frame", "Frame 3D Scene", "Layer", "Move the camera so that all objects, or one object, fit in the image"),
    cmd("scene3d.renderSettings", "3D Render Settings…", "Layer", "Set the view mode, anti-aliasing, exposure, tone mapping, shadows and occlusion"),
    cmd("scene3d.refresh", "Update 3D Layer", "Layer", "Render the 3D layer again, for example after paint on a layer that is a texture"),
    cmd("scene3d.pick", "Pick 3D Point", "Layer", "Find the object, the surface point and the UV position at a pixel"),
    cmd("scene3d.turntable", "3D Turntable…", "File", "Write PNG frames of the camera that turns around the scene"),
];

const LAYER: P = P::int("layer", "3D layer id (0 = active layer)", Unit::None, 0, i32::MAX, 0);
const NODE: P = P::int("node", "Object id (0 = the last mesh)", Unit::None, 0, i32::MAX, 0);
const CAMERA: P = P::int("camera", "Camera id (0 = the last saved camera)", Unit::None, 0, i32::MAX, 0);
const BEVELS: [P; 5] = [
    P::float("depth", "Depth, percent of the height", Unit::Percent, 0.1, 1000.0, 25.0),
    P::float("bevel", "Bevel width, percent of the height", Unit::Percent, 0.0, 50.0, 2.0),
    P::choice("bevelShape", "Bevel shape", BEVEL_SHAPES, 0),
    P::int("bevelSteps", "Bevel steps", Unit::None, 1, 32, 5),
    P::color("color", "Color", [214, 214, 214]),
];
const ENV_KINDS: &[&str] = &["studio", "sky", "color", "gradient", "image", "none"];
const BACKDROPS: &[&str] = &["transparent", "color", "environment"];

pub fn params(id: &str) -> &'static [P] {
    match id {
        "scene3d.new" => const { &[P::text("name", "Name", "3D Layer")] },
        "scene3d.addPrimitive" => {
            const {
                &[
                    P::choice("shape", "Shape", SHAPES, 1),
                    P::float("width", "Width", Unit::None, 0.001, 1000.0, 2.0),
                    P::float("height", "Height", Unit::None, 0.001, 1000.0, 2.0),
                    P::float("depth", "Depth", Unit::None, 0.001, 1000.0, 2.0),
                    P::float("edge", "Edge radius", Unit::None, 0.0, 100.0, 0.0),
                    P::int("segments", "Segments", Unit::None, 3, 512, 64),
                    P::color("color", "Color", [214, 214, 214]),
                    P::float("metallic", "Metallic", Unit::None, 0.0, 1.0, 0.0),
                    P::float("roughness", "Roughness", Unit::None, 0.0, 1.0, 0.4),
                    LAYER,
                ]
            }
        }
        "scene3d.addText" => {
            const {
                &[
                    P::text("text", "Text (empty = active type layer)", ""),
                    P::choice("font", "Font", FONTS, 2),
                    BEVELS[0],
                    BEVELS[1],
                    BEVELS[2],
                    BEVELS[3],
                    BEVELS[4],
                    LAYER,
                ]
            }
        }
        "scene3d.extrudePath" => const { &[BEVELS[0], BEVELS[1], BEVELS[2], BEVELS[3], BEVELS[4], LAYER] },
        "scene3d.depthMap" => {
            const {
                &[
                    P::choice("shape", "Shape", DEPTH_SHAPES, 0),
                    P::float("depth", "Height of white", Unit::None, 0.0, 100.0, 0.4),
                    P::int("resolution", "Resolution", Unit::None, 2, 2048, 256),
                    P::bool("invert", "Black is high", false),
                    P::bool("texture", "Use the layer as the color", true),
                ]
            }
        }
        "scene3d.postcard" => const { &[P::float("thickness", "Thickness", Unit::None, 0.0, 1.0, 0.01)] },
        "scene3d.import" => {
            const {
                &[
                    P::file("path", "3D model", &["obj", "stl", "ply", "gltf", "glb"], false),
                    P::choice("up", "Up axis", import::UP_AXES, 0),
                    P::bool("fit", "Scale the model to the size of the scene", true),
                    P::bool("newLayer", "Make a new 3D layer", false),
                    LAYER,
                ]
            }
        }
        "scene3d.export" => const { &[P::file("path", "Output file", &["glb", "obj", "stl"], true), LAYER] },
        "scene3d.info" | "scene3d.refresh" => const { &[LAYER] },
        "scene3d.setNode" => {
            const {
                &[
                    NODE,
                    P::text("name", "Name", ""),
                    P::float("x", "X", Unit::None, -1e6, 1e6, 0.0),
                    P::float("y", "Y", Unit::None, -1e6, 1e6, 0.0),
                    P::float("z", "Z", Unit::None, -1e6, 1e6, 0.0),
                    P::float("rotateX", "Rotation X", Unit::Degrees, -360.0, 360.0, 0.0),
                    P::float("rotateY", "Rotation Y", Unit::Degrees, -360.0, 360.0, 0.0),
                    P::float("rotateZ", "Rotation Z", Unit::Degrees, -360.0, 360.0, 0.0),
                    P::float("scaleX", "Scale X", Unit::Percent, -1e5, 1e5, 100.0),
                    P::float("scaleY", "Scale Y", Unit::Percent, -1e5, 1e5, 100.0),
                    P::float("scaleZ", "Scale Z", Unit::Percent, -1e5, 1e5, 100.0),
                    P::bool("visible", "Visible", true),
                    LAYER,
                ]
            }
        }
        "scene3d.deleteNode" | "scene3d.duplicateNode" => const { &[NODE, LAYER] },
        "scene3d.setMaterial" => {
            const {
                &[
                    NODE,
                    P::int("slot", "Material slot (-1 = all)", Unit::None, -1, 10_000, -1),
                    P::color("baseColor", "Base color", [214, 214, 214]),
                    P::float("metallic", "Metallic", Unit::None, 0.0, 1.0, 0.0),
                    P::float("roughness", "Roughness", Unit::None, 0.0, 1.0, 0.5),
                    P::float("opacity", "Opacity", Unit::None, 0.0, 1.0, 1.0),
                    P::float("transmission", "Transmission", Unit::None, 0.0, 1.0, 0.0),
                    P::float("ior", "Index of refraction", Unit::None, 1.0, 3.0, 1.5),
                    P::float("clearcoat", "Clear coat", Unit::None, 0.0, 1.0, 0.0),
                    P::float("clearcoatRoughness", "Clear coat roughness", Unit::None, 0.0, 1.0, 0.03),
                    P::color("emissive", "Emissive color", [0, 0, 0]),
                    P::float("emissiveStrength", "Emissive strength", Unit::None, 0.0, 10_000.0, 1.0),
                    P::bool("doubleSided", "Both sides are visible", false),
                    LAYER,
                ]
            }
        }
        "scene3d.applyPreset" => {
            const {
                &[
                    NODE,
                    P::int("slot", "Material slot (-1 = all)", Unit::None, -1, 10_000, -1),
                    P::choice("preset", "Material", presets::NAMES, 0),
                    LAYER,
                ]
            }
        }
        "scene3d.setTexture" => {
            const {
                &[
                    NODE,
                    P::int("slot", "Material slot (-1 = all)", Unit::None, -1, 10_000, -1),
                    P::choice("map", "Map", MAP_NAMES, 0),
                    P::file("path", "Image file", &["png", "jpg", "jpeg", "webp", "tga", "bmp", "tif"], false),
                    P::int("source", "Layer id for the image (0 = use the file)", Unit::None, 0, i32::MAX, 0),
                    P::float("repeatX", "Repeat X", Unit::None, 0.001, 1000.0, 1.0),
                    P::float("repeatY", "Repeat Y", Unit::None, 0.001, 1000.0, 1.0),
                    P::bool("clear", "Remove the map", false),
                    LAYER,
                ]
            }
        }
        "scene3d.paint" => {
            const {
                &[
                    P::float("size", "Size", Unit::Pixels, 0.1, 10_000.0, 40.0),
                    P::float("hardness", "Hardness", Unit::Percent, 0.0, 100.0, 50.0),
                    P::float("opacity", "Opacity", Unit::Percent, 0.0, 100.0, 100.0),
                    P::float("flow", "Flow", Unit::Percent, 0.0, 100.0, 100.0),
                    P::choice("map", "Map", paint::MAPS, 0),
                    P::color("color", "Color", [214, 84, 42]),
                    P::float("value", "Value for a map without color", Unit::None, 0.0, 1.0, 0.2),
                    P::bool("erase", "Erase", false),
                    P::int("textureSize", "Size of a new texture", Unit::Pixels, 16, 8192, 1024),
                    P::int("node", "Object id (0 = each visible object)", Unit::None, 0, i32::MAX, 0),
                    LAYER,
                ]
            }
        }
        "scene3d.unwrap" => {
            const {
                &[
                    NODE,
                    P::choice("method", "Method", unwrap::METHODS, 0),
                    P::float("angle", "Largest angle in one part", Unit::Degrees, 1.0, 85.0, 50.0),
                    P::float("margin", "Space around a part", Unit::Percent, 0.0, 10.0, 1.0),
                    LAYER,
                ]
            }
        }
        "scene3d.saveCamera" => const { &[P::text("name", "Name", ""), LAYER] },
        "scene3d.useCamera" | "scene3d.deleteCamera" => const { &[CAMERA, LAYER] },
        "scene3d.renameCamera" => const { &[CAMERA, P::text("name", "Name", ""), LAYER] },
        "scene3d.addLight" | "scene3d.setLight" => LIGHT,
        "scene3d.setEnvironment" => {
            const {
                &[
                    P::choice("kind", "Source", ENV_KINDS, 0),
                    P::choice("studio", "Studio", STUDIOS, 0),
                    P::float("intensity", "Intensity", Unit::None, 0.0, 100.0, 1.0),
                    P::float("rotation", "Rotation", Unit::Degrees, -360.0, 360.0, 0.0),
                    P::float("elevation", "Sun elevation", Unit::Degrees, -20.0, 90.0, 35.0),
                    P::float("azimuth", "Sun azimuth", Unit::Degrees, -360.0, 360.0, -40.0),
                    P::float("haze", "Haze", Unit::Percent, 0.0, 100.0, 10.0),
                    P::color("color", "Color, or the top of the gradient", [255, 255, 255]),
                    P::color("horizon", "Horizon of the gradient", [200, 200, 200]),
                    P::color("bottom", "Bottom of the gradient", [90, 90, 90]),
                    P::file("path", "Panorama image", &["hdr", "png", "jpg", "jpeg"], false),
                    P::choice("backdrop", "Background", BACKDROPS, 0),
                    P::color("backdropColor", "Background color", [255, 255, 255]),
                    P::float("backdropBlur", "Background blur", Unit::Percent, 0.0, 100.0, 0.0),
                    LAYER,
                ]
            }
        }
        "scene3d.setGround" => {
            const {
                &[
                    P::bool("visible", "Show the ground", true),
                    P::bool("autoHeight", "Lowest point of the scene", true),
                    P::float("height", "Height", Unit::None, -1e6, 1e6, 0.0),
                    P::float("shadow", "Shadow", Unit::Percent, 0.0, 100.0, 80.0),
                    P::float("reflection", "Reflection", Unit::Percent, 0.0, 100.0, 0.0),
                    P::float("roughness", "Blur of the reflection", Unit::Percent, 0.0, 100.0, 15.0),
                    LAYER,
                ]
            }
        }
        "scene3d.setCamera" => {
            const {
                &[
                    P::choice("projection", "Projection", &["perspective", "orthographic"], 0),
                    P::float("yaw", "Yaw", Unit::Degrees, -360.0, 360.0, 25.0),
                    P::float("pitch", "Pitch", Unit::Degrees, -90.0, 90.0, 18.0),
                    P::float("roll", "Roll", Unit::Degrees, -180.0, 180.0, 0.0),
                    P::float("distance", "Distance", Unit::None, 0.0001, 1e6, 5.0),
                    P::float("fov", "Field of view", Unit::Degrees, 1.0, 170.0, 35.0),
                    P::float("aperture", "Aperture, percent of the focus distance", Unit::Percent, 0.0, 50.0, 0.0),
                    P::float("focusDistance", "Focus distance (0 = target)", Unit::None, 0.0, 1e6, 0.0),
                    P::float("targetX", "Target X", Unit::None, -1e6, 1e6, 0.0),
                    P::float("targetY", "Target Y", Unit::None, -1e6, 1e6, 0.0),
                    P::float("targetZ", "Target Z", Unit::None, -1e6, 1e6, 0.0),
                    LAYER,
                ]
            }
        }
        "scene3d.orbit" => {
            const { &[P::float("yaw", "Yaw", Unit::Degrees, -360.0, 360.0, 15.0), P::float("pitch", "Pitch", Unit::Degrees, -180.0, 180.0, 0.0), LAYER] }
        }
        "scene3d.pan" => {
            const { &[P::float("x", "Right", Unit::Percent, -1000.0, 1000.0, 10.0), P::float("y", "Down", Unit::Percent, -1000.0, 1000.0, 0.0), LAYER] }
        }
        "scene3d.dolly" => const { &[P::float("distance", "New distance", Unit::Percent, 1.0, 10_000.0, 80.0), LAYER] },
        "scene3d.frame" => const { &[P::int("node", "Object id (0 = all)", Unit::None, 0, i32::MAX, 0), LAYER] },
        "scene3d.renderSettings" => {
            const {
                &[
                    P::choice("mode", "View", ViewMode::NAMES, 0),
                    P::choice("samples", "Anti-aliasing", &["1", "4", "8"], 1),
                    P::float("exposure", "Exposure in stops", Unit::None, -16.0, 16.0, 0.0),
                    P::choice("tone", "Tone mapping", ToneMap::NAMES, 1),
                    P::choice("shadows", "Shadows", ShadowMode::NAMES, 1),
                    P::float("occlusion", "Ambient occlusion", Unit::Percent, 0.0, 100.0, 70.0),
                    P::float("occlusionRadius", "Occlusion radius, percent of the scene", Unit::Percent, 0.1, 100.0, 8.0),
                    P::int("lensSamples", "Samples for the depth of field", Unit::None, 4, 256, 32),
                    LAYER,
                ]
            }
        }
        "scene3d.pick" => const { &[P::float("x", "X", Unit::Pixels, -1e6, 1e6, 0.0), P::float("y", "Y", Unit::Pixels, -1e6, 1e6, 0.0), LAYER] },
        "scene3d.turntable" => {
            const {
                &[
                    P::int("frames", "Frames", Unit::None, 1, 720, 36),
                    P::int("size", "Longest side", Unit::Pixels, 16, 4096, 512),
                    P::file("path", "Output file (the frame number is added)", &["png"], true),
                    LAYER,
                ]
            }
        }
        _ => &[],
    }
}

const LIGHT: &[P] = &[
    P::int("node", "Light id (0 = the last light; only for a change)", Unit::None, 0, i32::MAX, 0),
    P::choice("type", "Type", LightKind::NAMES, 0),
    P::color("color", "Color", [255, 255, 255]),
    P::float("intensity", "Intensity", Unit::None, 0.0, 100_000.0, 1.0),
    P::float("azimuth", "Azimuth", Unit::Degrees, -360.0, 360.0, -40.0),
    P::float("elevation", "Elevation", Unit::Degrees, -90.0, 90.0, 50.0),
    P::float("distance", "Distance from the center", Unit::None, 0.001, 1e5, 4.0),
    P::float("softness", "Softness: degrees or radius", Unit::None, 0.0, 90.0, 2.0),
    P::float("angle", "Half angle of a spot light", Unit::Degrees, 1.0, 85.0, 30.0),
    P::float("width", "Width of an area light", Unit::None, 0.001, 1000.0, 2.0),
    P::float("height", "Height of an area light", Unit::None, 0.001, 1000.0, 2.0),
    P::bool("shadow", "Shadow", true),
    LAYER,
];

/// The layer that a command works on, if it has a scene.
fn find_layer(s: &StudioSession, p: &Params) -> Result<Option<u32>, String> {
    let id = p.u32("layer", 0, 0..=u32::MAX)?;
    if id != 0 {
        if s.v5.scene3d.scene(id).is_none() || s.doc.find_layer_index(id).is_none() {
            return Err(format!("The layer {id} is not a 3D layer"));
        }
        return Ok(Some(id));
    }
    let active = s.doc.layers.get(s.active_layer_idx()).map(|l| l.id);
    Ok(active.filter(|id| s.v5.scene3d.scene(*id).is_some()))
}

fn need_layer(s: &StudioSession, p: &Params) -> Result<u32, String> {
    find_layer(s, p)?
        .ok_or_else(|| "The active layer is not a 3D layer. Select one, give its id in `layer`, or add a shape with scene3d.addPrimitive.".into())
}

/// The document layers that the scene uses as images.
pub fn layer_textures(s: &StudioSession, scene: &Scene) -> LayerTextures {
    let mut out = LayerTextures::new();
    let maps = scene.materials.values().flat_map(|m| m.maps.iter().map(|(_, r)| r.source)).collect::<Vec<_>>();
    let env = if let EnvKind::Image { source: Some(m), .. } = scene.environment.source { Some(m) } else { None };
    for m in maps.into_iter().chain(env) {
        if let MapSource::Layer(id) = m
            && !out.contains_key(&id)
            && let Some(l) = s.doc.find_layer_index(id).map(|i| &s.doc.layers[i])
            && l.has_pixels
            && let Ok(t) = Texture::from_surface(String::from_utf8_lossy(&l.name), &l.pixels)
        {
            out.insert(id, Arc::new(t));
        }
    }
    out
}

/// Renders a 3D layer at a size. The aspect ratio of the layer stays: the result has at most
/// `max_side` pixels on the longer side. For a fast preview, use a small size.
pub fn preview(s: &StudioSession, layer: u32, max_side: u32) -> Result<Surface, String> {
    let scene = s.v5.scene3d.scene(layer).ok_or("The layer is not a 3D layer")?;
    let l = s.doc.find_layer_index(layer).map(|i| &s.doc.layers[i]).ok_or("The layer does not exist")?;
    let k = (max_side.max(1) as f32 / l.pixels.w.max(l.pixels.h).max(1) as f32).min(1.0);
    let size = |v: u32| ((v as f32 * k).round() as u32).max(1);
    Ok(raster::render(scene, &layer_textures(s, scene), size(l.pixels.w), size(l.pixels.h)))
}

/// Frames of the camera that turns around its target by 360 degrees.
pub fn turntable(s: &StudioSession, layer: u32, frames: u32, max_side: u32) -> Result<Vec<Surface>, String> {
    let scene = s.v5.scene3d.scene(layer).ok_or("The layer is not a 3D layer")?;
    let l = s.doc.find_layer_index(layer).map(|i| &s.doc.layers[i]).ok_or("The layer does not exist")?;
    let k = (max_side.max(1) as f32 / l.pixels.w.max(l.pixels.h).max(1) as f32).min(1.0);
    let (w, h) = (((l.pixels.w as f32 * k) as u32).max(1), ((l.pixels.h as f32 * k) as u32).max(1));
    let images = layer_textures(s, scene);
    let mut scene = (**scene).clone();
    let yaw = scene.camera.yaw;
    Ok((0..frames)
        .map(|i| {
            scene.camera.yaw = yaw;
            scene.camera.orbit(i as f32 * 360.0 / frames as f32, 0.0);
            raster::render(&scene, &images, w, h)
        })
        .collect())
}

/// What is at a position of the document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pick {
    pub node: u32,
    pub slot: usize,
    pub triangle: u32,
    pub point: Vec3,
    pub normal: Vec3,
    pub uv: Option<super::math::Vec2>,
    pub distance: f32,
}

/// Finds the surface under a position of the document in pixels.
pub fn pick(s: &StudioSession, layer: u32, x: f32, y: f32) -> Result<Option<Pick>, String> {
    let scene = s.v5.scene3d.scene(layer).ok_or("The layer is not a 3D layer")?;
    let l = s.doc.find_layer_index(layer).map(|i| &s.doc.layers[i]).ok_or("The layer does not exist")?;
    Ok(pick_scene(scene, l.pixels.w, l.pixels.h, x - l.offset_x as f32, y - l.offset_y as f32))
}

pub fn pick_scene(scene: &Scene, w: u32, h: u32, x: f32, y: f32) -> Option<Pick> {
    if !(x.is_finite() && y.is_finite()) {
        return None;
    }
    // The search needs only the shapes, so the materials get no textures.
    let mut bare = scene.clone();
    bare.environment.source = EnvKind::None;
    let res = Resources::new(&bare, &LayerTextures::new());
    let stage = Stage::new(&bare, &res);
    let view = View::new(&scene.camera, w, h, &stage.bounds);
    let ray: Ray = view.ray(x, y);
    let hit: SceneHit = stage.trace(&ray, if view.ortho { 0.0 } else { view.near }, f32::INFINITY, |h| {
        let inst = &stage.insts[h.inst as usize];
        if stage.mats[inst.mat_of(h.tri)].m.double_sided {
            return true;
        }
        let [a, b, c] = inst.mesh.corner_positions(h.tri);
        inst.normal.mul_vec((b - a).cross(c - a)).dot(ray.dir) < 0.0
    })?;
    let inst = &stage.insts[hit.inst as usize];
    let m = &inst.mesh;
    let t = m.triangles[hit.tri as usize].map(|i| i as usize);
    let k = [1.0 - hit.u - hit.v, hit.u, hit.v];
    let n = m.normals[t[0]] * k[0] + m.normals[t[1]] * k[1] + m.normals[t[2]] * k[2];
    Some(Pick {
        node: inst.node,
        slot: m.slot_of(hit.tri),
        triangle: hit.tri,
        point: ray.at(hit.t),
        normal: inst.normal.mul_vec(n).normalized_or(Vec3::Y),
        uv: m.has_uvs().then(|| m.uvs[t[0]] * k[0] + m.uvs[t[1]] * k[1] + m.uvs[t[2]] * k[2]),
        distance: (ray.at(hit.t) - view.eye).length(),
    })
}

/// Changes the camera of a layer, for example while the pointer moves. Without `history`, the
/// caller must add one history step at the start of the movement.
pub fn move_camera(s: &mut StudioSession, layer: u32, history: bool, f: impl FnOnce(&mut Camera)) -> Result<(), String> {
    let mut scene = (**s.v5.scene3d.scene(layer).ok_or("The layer is not a 3D layer")?).clone();
    f(&mut scene.camera);
    scene.camera.check();
    store(s, layer, scene, history.then_some("3D Camera"))
}

/// Paints a stroke on the objects of a 3D layer as one undo step. A point is x, y and the
/// pressure from 0 to 1, in pixels of the document. Without `node`, each visible object below
/// the brush gets paint. An object without UV coordinates or without a texture gets them.
pub fn paint_stroke(s: &mut StudioSession, layer: u32, node: Option<u32>, brush: &Brush, points: &[[f32; 3]]) -> Result<Value, String> {
    let i = s.doc.find_layer_index(layer).ok_or("The layer does not exist")?;
    let locked = |l: &Layer| l.flags.locked_all || l.flags.locked_pixels;
    if locked(&s.doc.layers[i]) {
        return Err("The 3D layer is locked".into());
    }
    let (w, h) = (s.doc.layers[i].pixels.w, s.doc.layers[i].pixels.h);
    let (done, picture) = painted(s, layer, node, brush, points, w, h)?;
    if done.texels == 0 {
        return Ok(json!({"layer": layer, "texels": 0, "objects": done.nodes}));
    }
    if done.layers.iter().filter_map(|(id, _)| s.doc.find_layer_index(*id)).any(|k| locked(&s.doc.layers[k])) {
        return Err("The layer with the texture is locked".into());
    }
    s.push_history("Paint on 3D Object");
    for (id, pixels) in done.layers {
        if let Some(k) = s.doc.find_layer_index(id) {
            s.doc.layers[k].pixels = pixels;
        }
    }
    s.doc.layers[i].pixels = picture;
    s.v5.scene3d.insert(layer, done.scene);
    s.dirty = true;
    Ok(json!({"layer": layer, "texels": done.texels, "objects": done.nodes}))
}

/// The picture of a 3D layer with a stroke, while the pointer moves. The document does not
/// change. The picture has at most `max_side` pixels on the longer side.
pub fn paint_preview(s: &StudioSession, layer: u32, node: Option<u32>, brush: &Brush, points: &[[f32; 3]], max_side: u32) -> Result<Surface, String> {
    let l = s.doc.find_layer_index(layer).map(|i| &s.doc.layers[i]).ok_or("The layer does not exist")?;
    let k = (max_side.max(1) as f32 / l.pixels.w.max(l.pixels.h).max(1) as f32).min(1.0);
    let size = |v: u32| ((v as f32 * k).round() as u32).max(1);
    Ok(painted(s, layer, node, brush, points, size(l.pixels.w), size(l.pixels.h))?.1)
}

/// The scene after a stroke, and its picture with the size `w` x `h`.
fn painted(
    s: &StudioSession,
    layer: u32,
    node: Option<u32>,
    brush: &Brush,
    points: &[[f32; 3]],
    w: u32,
    h: u32,
) -> Result<(Painted, Surface), String> {
    let scene = s.v5.scene3d.scene(layer).ok_or("The layer is not a 3D layer")?;
    let l = s.doc.find_layer_index(layer).map(|i| &s.doc.layers[i]).ok_or("The layer does not exist")?;
    if let Some(n) = node.filter(|n| scene.node(*n).is_none()) {
        return Err(format!("The scene has no object with the id {n}"));
    }
    let points: Vec<[f32; 3]> = points.iter().map(|p| [p[0] - l.offset_x as f32, p[1] - l.offset_y as f32, p[2]]).collect();
    let mut images = layer_textures(s, scene);
    let done = paint::stroke(scene, &images, l.pixels.w, l.pixels.h, node, brush, &points)?;
    for (id, pixels) in &done.layers {
        images.insert(*id, Arc::new(Texture::from_surface("Layer", pixels)?));
    }
    let picture = raster::render(&done.scene, &images, w, h);
    Ok((done, picture))
}

/// The saved camera of the `camera` parameter. 0 is the last one.
fn camera_id(scene: &Scene, p: &Params) -> Result<u32, String> {
    let id = p.u32("camera", 0, 0..=u32::MAX)?;
    scene.nodes.iter().rev().find(|n| matches!(n.kind, NodeKind::Camera { .. }) && (id == 0 || n.id == id)).map(|n| n.id).ok_or_else(|| {
        if id == 0 {
            "The scene has no saved camera. Use scene3d.saveCamera first.".into()
        } else {
            format!("The scene has no saved camera with the id {id}")
        }
    })
}

/// The ids and the names of the saved cameras.
fn cameras(scene: &Scene) -> Vec<Value> {
    scene.nodes.iter().filter(|n| matches!(n.kind, NodeKind::Camera { .. })).map(|n| json!({"id": n.id, "name": n.name})).collect()
}

/// Renders the scene, and then changes the document. An error changes nothing.
fn store(s: &mut StudioSession, layer: u32, scene: Scene, history: Option<&str>) -> Result<(), String> {
    let i = s.doc.find_layer_index(layer).ok_or("The layer does not exist")?;
    let l = &s.doc.layers[i];
    if l.flags.locked_all || l.flags.locked_pixels {
        return Err("The 3D layer is locked".into());
    }
    let picture = raster::render(&scene, &layer_textures(s, &scene), l.pixels.w, l.pixels.h);
    if let Some(label) = history {
        s.push_history(label);
    }
    s.doc.layers[i].pixels = picture;
    s.v5.scene3d.insert(layer, scene);
    s.dirty = true;
    Ok(())
}

/// Adds a layer with a scene above the active layer.
fn new_layer(s: &mut StudioSession, name: &str, scene: Scene, label: &str) -> Result<u32, String> {
    let picture = raster::render(&scene, &layer_textures(s, &scene), s.doc.w, s.doc.h);
    s.push_history(label);
    let mut l = Layer::new_raster(0, name.as_bytes(), 1, 1, Rgba8::transparent());
    l.pixels = picture;
    l.has_pixels = true;
    let i = s.doc.add_layer(l);
    let id = s.doc.layers[i].id;
    s.v5.scene3d.insert(id, scene);
    s.dirty = true;
    Ok(id)
}

/// Opens a model file as a new document with a white background and one 3D layer.
pub fn open_model(s: &mut StudioSession, name: &str, bytes: &[u8]) -> Result<(), String> {
    let base = s.open_folder.clone().unwrap_or_else(|| Path::new(name).parent().unwrap_or(Path::new("")).to_path_buf());
    let io = s.io.clone();
    let model = import::read(name, bytes, &|file: &str| io.read(base.join(file)))?;
    let stem = Path::new(name).file_stem().map_or("Model".to_string(), |n| n.to_string_lossy().into_owned());
    let mut scene = Scene::with_light();
    model.add_to(&mut scene, &stem, 0, true)?;
    scene.check()?;
    let (w, h) = (1280u32, 960u32);
    let b = scene.bounds();
    scene.frame(&b, w as f32 / h as f32);
    let mut doc = Document::new(w, h, Rgba8::new(255, 255, 255, 255));
    let mut l = Layer::new_raster(0, stem.as_bytes(), 1, 1, Rgba8::transparent());
    l.pixels = raster::render(&scene, &LayerTextures::new(), w, h);
    l.has_pixels = true;
    let i = doc.add_layer(l);
    let id = doc.layers[i].id;
    s.replace_document(doc, stem, None);
    s.v5.scene3d.insert(id, scene);
    Ok(())
}

/// The color of the parameter, as linear light.
fn color(p: &Params, key: &str, default: Vec3) -> Result<Vec3, String> {
    let d = color_to_srgb8(default);
    if !p.has(key) {
        return Ok(default);
    }
    let c = p.color(key, Rgba8::new(d[0], d[1], d[2], 255))?;
    Ok(color_from_srgb8([c.r, c.g, c.b]))
}

fn choice(p: &Params, key: &str, options: &[&str], default: usize) -> Result<usize, String> {
    let Some(v) = p.str(key)? else { return Ok(default) };
    options.iter().position(|o| *o == v).ok_or_else(|| format!("`{key}` must be one of {}", options.join(", ")))
}

/// Puts a new object into the scene of the layer, or into a new layer with this scene.
fn add_object(
    s: &mut StudioSession,
    p: &Params,
    name: &str,
    mesh: Mesh,
    materials: Vec<Material>,
    turn: Option<(f32, f32)>,
) -> Result<Value, String> {
    let layer = find_layer(s, p)?;
    let mut scene = match layer {
        Some(id) => s.v5.scene3d.scene(id).map(|a| (**a).clone()).unwrap_or_default(),
        None => Scene::with_light(),
    };
    let first = !scene.nodes.iter().any(|n| matches!(n.kind, NodeKind::Mesh { .. }));
    let old = scene.bounds();
    let ids = materials.into_iter().map(|m| scene.add_material(m)).collect();
    let (triangles, vertices) = (mesh.triangles.len(), mesh.positions.len());
    let node = scene.add_mesh(name, None, mesh, ids);
    if !first && !old.is_empty() {
        // A new object stands on the ground at the right side of the other objects.
        let b = scene.bounds_of(node);
        let n = scene.node_mut(node).ok_or("The object does not exist")?;
        n.translation = vec3(old.max.x - b.min.x + b.size().x * 0.1, old.min.y - b.min.y, 0.0);
    }
    if first {
        if let Some((yaw, pitch)) = turn {
            (scene.camera.yaw, scene.camera.pitch) = (yaw, pitch);
        }
    }
    scene.check()?;
    let (w, h) = layer.and_then(|id| s.doc.find_layer_index(id)).map_or((s.doc.w, s.doc.h), |i| (s.doc.layers[i].pixels.w, s.doc.layers[i].pixels.h));
    let b = scene.bounds();
    scene.frame(&b, w as f32 / h.max(1) as f32);
    let id = match layer {
        Some(id) => {
            store(s, id, scene, Some("Add 3D Object"))?;
            id
        }
        None => new_layer(s, name, scene, "New 3D Layer")?,
    };
    Ok(json!({"layer": id, "node": node, "triangles": triangles, "vertices": vertices}))
}

/// Changes the scene of a layer in one history step.
fn change(s: &mut StudioSession, p: &Params, label: &str, f: impl FnOnce(&mut Scene) -> Result<Value, String>) -> Result<Value, String> {
    let id = need_layer(s, p)?;
    let mut scene = s.v5.scene3d.scene(id).map(|a| (**a).clone()).ok_or("The layer is not a 3D layer")?;
    let mut out = f(&mut scene)?;
    store(s, id, scene, Some(label))?;
    out["layer"] = json!(id);
    Ok(out)
}

/// The object of the `node` parameter. 0 is the last mesh.
fn node_id(scene: &Scene, p: &Params, light: bool) -> Result<u32, String> {
    let id = p.u32("node", 0, 0..=u32::MAX)?;
    if id != 0 {
        return if scene.node(id).is_some() { Ok(id) } else { Err(format!("The scene has no object with the id {id}")) };
    }
    let kind = |k: &NodeKind| if light { matches!(k, NodeKind::Light { .. }) } else { matches!(k, NodeKind::Mesh { .. }) };
    scene
        .nodes
        .iter()
        .rev()
        .find(|n| kind(&n.kind))
        .map(|n| n.id)
        .ok_or_else(|| if light { "The scene has no light".into() } else { "The scene has no object. Add a shape first.".into() })
}

/// Calls `f` for each selected material of an object. Other objects keep a shared material.
fn edit_materials(scene: &mut Scene, node: u32, slot: i32, mut f: impl FnMut(&mut Material) -> Result<(), String>) -> Result<Vec<u32>, String> {
    // An imported file is a group. The change applies to all meshes below the object.
    let mut out = Vec::new();
    for id in scene.subtree(node) {
        let Some(NodeKind::Mesh { materials, .. }) = scene.node(id).map(|n| n.kind.clone()) else { continue };
        let mut new = materials.clone();
        for (k, m) in materials.iter().enumerate() {
            if slot >= 0 && slot as usize != k {
                continue;
            }
            let mut mat = scene.materials.get(m).map(|m| (**m).clone()).unwrap_or_default();
            f(&mut mat)?;
            let shared = scene.nodes.iter().any(|n| matches!(&n.kind, NodeKind::Mesh { materials, .. } if n.id != id && materials.contains(m)))
                || new.iter().enumerate().any(|(j, x)| j != k && x == m && slot >= 0);
            if shared {
                new[k] = scene.add_material(mat);
            } else {
                scene.materials.insert(*m, Arc::new(mat));
            }
            out.push(new[k]);
        }
        if let Some(NodeKind::Mesh { materials, .. }) = scene.node_mut(id).map(|n| &mut n.kind) {
            *materials = new;
        }
    }
    if out.is_empty() {
        return Err("The object has no material with this slot".into());
    }
    scene.prune();
    Ok(out)
}

fn read_light(p: &Params, old: Option<&Light>, bounds: &Aabb, node: &mut (Vec3, Quat)) -> Result<Light, String> {
    let d = old.copied().unwrap_or_default();
    let kind = choice(p, "type", LightKind::NAMES, LightKind::NAMES.iter().position(|n| *n == d.kind.name()).unwrap_or(0))?;
    let (aw, ah) = if let LightKind::Area { width, height } = d.kind { (width, height) } else { (2.0, 2.0) };
    let spot = if let LightKind::Spot { outer, .. } = d.kind { outer } else { 30.0 };
    let angle = p.f32("angle", spot, 1.0..=85.0)?;
    let light = Light {
        kind: match kind {
            0 => LightKind::Directional,
            1 => LightKind::Point,
            2 => LightKind::Spot { inner: angle * 0.8, outer: angle },
            3 => LightKind::Area { width: p.f32("width", aw, 0.001..=1000.0)?, height: p.f32("height", ah, 0.001..=1000.0)? },
            _ => LightKind::Ambient,
        },
        color: color(p, "color", d.color)?,
        intensity: p.f32("intensity", d.intensity, 0.0..=100_000.0)?,
        shadow: p.bool("shadow", d.shadow)?,
        softness: p.f32("softness", if old.is_none() && matches!(kind, 1 | 2) { 0.1 } else { d.softness }, 0.0..=90.0)?,
        range: d.range,
    };
    if old.is_none() || p.has("azimuth") || p.has("elevation") || p.has("distance") {
        // The position is on a sphere around the center of the scene.
        let center = bounds.center();
        let to = if old.is_some() { node.0 - center } else { Vec3::ZERO };
        let (a0, e0) = if old.is_some() { light_angles(node.1.rotate(Vec3::Z)) } else { (-40.0, 50.0) };
        let r = light_rotation(p.f32("azimuth", a0, -360.0..=360.0)?, p.f32("elevation", e0, -90.0..=90.0)?);
        let far = if to.length() > 0.0 { to.length() } else { (bounds.radius() * 2.2).max(1.0) };
        let dist = p.f32("distance", far, 0.001..=1e5)?;
        *node = (center + r.rotate(Vec3::Z) * dist, r);
    }
    Ok(light)
}

fn describe(scene: &Scene) -> Value {
    let b = scene.bounds();
    let nodes: Vec<Value> = scene
        .nodes
        .iter()
        .map(|n| {
            let r = n.rotation.to_euler_deg();
            let mut v = json!({
                "id": n.id, "name": n.name, "parent": n.parent, "visible": n.visible,
                "position": n.translation, "rotation": r, "scale": n.scale,
            });
            match &n.kind {
                NodeKind::Group => v["kind"] = json!("group"),
                NodeKind::Mesh { mesh, materials, .. } => {
                    v["kind"] = json!("mesh");
                    v["materials"] = json!(materials);
                    if let Some(m) = scene.meshes.get(mesh) {
                        v["triangles"] = json!(m.triangles.len());
                        v["vertices"] = json!(m.positions.len());
                        v["uv"] = json!(m.has_uvs());
                        v["slots"] = json!(m.slots.iter().map(|s| &s.name).collect::<Vec<_>>());
                    }
                }
                NodeKind::Light { light } => {
                    let (a, e) = light_angles(n.rotation.rotate(Vec3::Z));
                    v["kind"] = json!("light");
                    v["type"] = json!(light.kind.name());
                    v["intensity"] = json!(light.intensity);
                    v["color"] = json!(color_to_srgb8(light.color));
                    v["azimuth"] = json!(a);
                    v["elevation"] = json!(e);
                    v["shadow"] = json!(light.shadow);
                }
                NodeKind::Camera { .. } => v["kind"] = json!("camera"),
            }
            v
        })
        .collect();
    json!({
        "name": scene.name,
        "triangles": scene.triangle_count(),
        "bounds": if b.is_empty() { Value::Null } else { json!({"min": b.min, "max": b.max}) },
        "nodes": nodes,
        "materials": scene.materials.iter().map(|(id, m)| { let mut v = m.to_json(); v["id"] = json!(id); v }).collect::<Vec<_>>(),
        "textures": scene.textures.iter().map(|(id, t)| json!({"id": id, "name": t.name, "width": t.w(), "height": t.h()})).collect::<Vec<_>>(),
        "camera": scene.camera,
        "environment": scene.environment,
        "ground": scene.ground,
        "settings": scene.settings,
    })
}

fn extrusion(s: &mut StudioSession, p: &Params, name: &str, outline: &Outline, rule: FillRule) -> Result<Value, String> {
    let (_, y0, _, y1) = outline.bounds().ok_or("The outline is empty")?;
    let height = (y1 - y0).abs().max(1e-6);
    let bevel = p.f32("bevel", 2.0, 0.0..=50.0)? / 100.0 * height;
    let depth = p.f32("depth", 25.0, 0.1..=1000.0)? / 100.0 * height;
    let e = ExtrudeParams {
        depth,
        bevel,
        bevel_depth: bevel.min(depth * 0.45),
        bevel_shape: choice(p, "bevelShape", BEVEL_SHAPES, 0)?,
        bevel_steps: p.u32("bevelSteps", 5, 1..=32)?,
        ..ExtrudeParams::default()
    };
    let r = extrude::extrude(name, outline, rule, &e)?;
    // One unit of the scene is half of the height of the outline.
    let k = 2.0 / height;
    let mesh = r.mesh.transformed(&super::math::Mat4::trs(Vec3::ZERO, Quat::IDENTITY, Vec3::splat(k)));
    let m = Material { name: name.into(), base_color: color(p, "color", color_from_srgb8([214, 214, 214]))?, roughness: 0.35, ..Material::default() };
    let mut out = add_object(s, p, name, mesh, vec![m], Some((-20.0, 12.0)))?;
    out["bevel"] = json!(r.bevel / height * 100.0);
    Ok(out)
}

pub fn dispatch(s: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    match id {
        "scene3d.new" => {
            let name = p.str_or("name", "3D Layer")?.to_string();
            let layer = new_layer(s, &name, Scene::with_light(), "New 3D Layer")?;
            Ok(json!({"layer": layer, "width": s.doc.w, "height": s.doc.h}))
        }
        "scene3d.addPrimitive" => {
            let kind = SHAPES[choice(&p, "shape", SHAPES, 1)?];
            let d = ShapeSize::default();
            let size = ShapeSize {
                width: p.f32("width", d.width, 0.001..=1000.0)?,
                height: p.f32("height", d.height, 0.001..=1000.0)?,
                depth: p.f32("depth", d.depth, 0.001..=1000.0)?,
                edge: p.f32("edge", d.edge, 0.0..=100.0)?,
                segments: p.u32("segments", d.segments, 3..=512)?,
            };
            let mesh = primitives::shape(kind, &size)?;
            let m = Material {
                name: mesh.name.clone(),
                base_color: color(&p, "color", color_from_srgb8([214, 214, 214]))?,
                metallic: p.f32("metallic", 0.0, 0.0..=1.0)?,
                roughness: p.f32("roughness", 0.4, 0.0..=1.0)?,
                double_sided: kind == "plane",
                ..Material::default()
            };
            // A bottle has different materials for the glass, the wine, the capsule and the label.
            let mats = mesh.slots.iter().map(|sl| presets::for_slot(&sl.name, &m)).collect::<Vec<_>>();
            let mats = if mats.iter().all(|x| *x == m) { vec![m] } else { mats };
            let name = mesh.name.clone();
            add_object(s, &p, &name, mesh, mats, None)
        }
        "scene3d.addText" => {
            let text = p.str_or("text", "")?;
            let (outline, name) = if text.is_empty() {
                let l = s.doc.layers.get(s.active_layer_idx()).ok_or("The document has no layer")?;
                let spec = s.type_specs.get(&l.id).ok_or("Missing `text`. Without text, the active layer must be a type layer.")?;
                (extrude::type_outline(spec, 100.0)?, spec.text.chars().take(40).collect::<String>())
            } else {
                let font = extrude::font_by_name(FONTS[choice(&p, "font", FONTS, 2)?]);
                let mut spec = extrude::default_type();
                spec.font = font;
                spec.text = text.to_string();
                (extrude::type_outline(&spec, 100.0)?, text.chars().take(40).collect::<String>())
            };
            extrusion(s, &p, &name, &outline, FillRule::NonZero)
        }
        "scene3d.extrudePath" => {
            let path = s.paths.get(s.active_path_idx).ok_or("The document has no path. Draw a path first.")?;
            let mut o = Outline::default();
            let n = path.nodes.len();
            if n < 3 {
                return Err("The path needs at least three points".into());
            }
            o.move_to(path.nodes[0].x, path.nodes[0].y);
            for i in 0..n {
                let (a, b) = (&path.nodes[i], &path.nodes[(i + 1) % n]);
                o.cubic_to(a.x + a.out_dx, a.y + a.out_dy, b.x + b.in_dx, b.y + b.in_dy, b.x, b.y);
            }
            o.close();
            let name = path.name.clone();
            extrusion(s, &p, &name, &o, FillRule::NonZero)
        }
        "scene3d.depthMap" | "scene3d.postcard" => {
            let l = s.doc.layers.get(s.active_layer_idx()).ok_or("The document has no layer")?;
            if !l.has_pixels || s.v5.scene3d.scene(l.id).is_some() {
                return Err("Select a pixel layer that is not a 3D layer".into());
            }
            let (source, name) = (l.id, String::from_utf8_lossy(&l.name).into_owned());
            let mut m = Material { name: name.clone(), base_color: Vec3::ONE, roughness: 0.6, double_sided: true, ..Material::default() };
            let picture = MapRef { source: MapSource::Layer(source), wrap: [super::texture::Wrap::Clamp; 2], ..MapRef::default() };
            let (mesh, mats) = if id == "scene3d.postcard" {
                m.maps.set(MapSlot::BaseColor, Some(picture));
                m.alpha_mode = AlphaMode::Blend;
                let k = 2.0 / l.pixels.h.max(1) as f32;
                let mesh = primitives::card(l.pixels.w as f32 * k, 2.0, p.f32("thickness", 0.01, 0.0..=1.0)?);
                let paper = Material { name: "Paper".into(), base_color: Vec3::splat(0.85), roughness: 0.8, ..Material::default() };
                (mesh, vec![m, paper.clone(), paper])
            } else {
                let shape = DEPTH_SHAPES[choice(&p, "shape", DEPTH_SHAPES, 0)?];
                let mesh = primitives::from_depth_map(
                    &l.pixels,
                    shape,
                    2.0,
                    p.f32("depth", 0.4, 0.0..=100.0)?,
                    p.u32("resolution", 256, 2..=2048)?,
                    p.bool("invert", false)?,
                )?;
                if p.bool("texture", true)? {
                    m.maps.set(MapSlot::BaseColor, Some(MapRef { over: true, ..picture }));
                }
                (mesh, vec![m])
            };
            add_object(s, &p, &name, mesh, mats, Some(if id == "scene3d.postcard" { (-25.0, 10.0) } else { (-25.0, 40.0) }))
        }
        "scene3d.import" => {
            let path = p.required_str("path")?.to_string();
            let bytes = s.io.read(&path)?;
            let up = choice(&p, "up", import::UP_AXES, 0)?;
            let fit = p.bool("fit", true)?;
            let base = Path::new(&path).parent().unwrap_or(Path::new("")).to_path_buf();
            let io = s.io.clone();
            let model = import::read(&path, &bytes, &|name: &str| io.read(base.join(name)))?;
            let layer = if p.bool("newLayer", false)? { None } else { find_layer(s, &p)? };
            let mut scene = match layer {
                Some(id) => s.v5.scene3d.scene(id).map(|a| (**a).clone()).unwrap_or_default(),
                None => Scene::with_light(),
            };
            let name = Path::new(&path).file_stem().map_or("Model".into(), |n| n.to_string_lossy().into_owned());
            let notes = model.notes.clone();
            let node = model.add_to(&mut scene, &name, up, fit)?;
            scene.check()?;
            let b = scene.bounds();
            scene.frame(&b, s.doc.w as f32 / s.doc.h.max(1) as f32);
            let (triangles, objects) = (scene.triangle_count(), scene.subtree(node).len());
            let id = match layer {
                Some(id) => {
                    store(s, id, scene, Some("Import 3D Model"))?;
                    id
                }
                None => new_layer(s, &name, scene, "Import 3D Model")?,
            };
            Ok(json!({"layer": id, "node": node, "triangles": triangles, "objects": objects, "notes": notes}))
        }
        "scene3d.export" => {
            let layer = need_layer(s, &p)?;
            let scene = s.v5.scene3d.scene(layer).cloned().ok_or("The layer is not a 3D layer")?;
            let path = s.output_path(params, "model.glb");
            let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            let stem = path.file_stem().map_or("model".into(), |n| n.to_string_lossy().into_owned());
            let files = export::write(&scene, &layer_textures(s, &scene), &ext, &stem)?;
            let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
            let mut out = Vec::new();
            for (name, bytes) in &files.files {
                let at = s.io.write(dir.join(name), bytes)?;
                out.push(json!({"path": at.display().to_string(), "bytes": bytes.len()}));
            }
            Ok(json!({"path": out[0]["path"], "files": out, "triangles": scene.triangle_count(), "notes": files.notes}))
        }
        "scene3d.info" => {
            let layer = need_layer(s, &p)?;
            let mut v = s.v5.scene3d.scene(layer).map(|a| describe(a)).ok_or("The layer is not a 3D layer")?;
            v["layer"] = json!(layer);
            Ok(v)
        }
        "scene3d.setNode" => change(s, &p, "3D Transform", |scene| {
            let id = node_id(scene, &p, false)?;
            let n = scene.node_mut(id).ok_or("The object does not exist")?;
            let r = n.rotation.to_euler_deg();
            if let Some(name) = p.str("name")?
                && !name.is_empty()
            {
                n.name = name.chars().take(200).collect();
            }
            let t = n.translation;
            n.translation = vec3(p.f32("x", t.x, -1e6..=1e6)?, p.f32("y", t.y, -1e6..=1e6)?, p.f32("z", t.z, -1e6..=1e6)?);
            if p.has("rotateX") || p.has("rotateY") || p.has("rotateZ") {
                n.rotation = Quat::from_euler_deg(vec3(
                    p.f32("rotateX", r.x, -360.0..=360.0)?,
                    p.f32("rotateY", r.y, -360.0..=360.0)?,
                    p.f32("rotateZ", r.z, -360.0..=360.0)?,
                ));
            }
            let k = n.scale * 100.0;
            n.scale = vec3(p.f32("scaleX", k.x, -1e5..=1e5)?, p.f32("scaleY", k.y, -1e5..=1e5)?, p.f32("scaleZ", k.z, -1e5..=1e5)?) / 100.0;
            if n.scale.x == 0.0 || n.scale.y == 0.0 || n.scale.z == 0.0 {
                return Err("A scale must not be 0".into());
            }
            n.visible = p.bool("visible", n.visible)?;
            Ok(json!({"node": id, "position": n.translation, "rotation": n.rotation.to_euler_deg(), "scale": n.scale}))
        }),
        "scene3d.deleteNode" => change(s, &p, "Delete 3D Object", |scene| {
            let id = node_id(scene, &p, false)?;
            let removed = scene.remove_node(id);
            Ok(json!({"node": id, "removed": removed, "objects": scene.nodes.len()}))
        }),
        "scene3d.duplicateNode" => change(s, &p, "Duplicate 3D Object", |scene| {
            let id = node_id(scene, &p, false)?;
            let width = scene.bounds_of(id).size().x;
            let all: Vec<_> = scene.subtree(id).into_iter().filter_map(|i| scene.node(i).cloned()).collect();
            if scene.nodes.len() + all.len() > super::scene::MAX_NODES {
                return Err("The scene has too many objects".into());
            }
            let map: std::collections::BTreeMap<u32, u32> = all.iter().map(|n| (n.id, scene.new_id())).collect();
            for mut n in all {
                if n.id == id {
                    n.translation.x += if width > 0.0 { width * 1.1 } else { 1.0 };
                    n.name.push_str(" copy");
                }
                n.id = map[&n.id];
                n.parent = n.parent.map(|p| *map.get(&p).unwrap_or(&p));
                scene.nodes.push(n);
            }
            Ok(json!({"node": map[&id], "objects": scene.nodes.len()}))
        }),
        "scene3d.setMaterial" => change(s, &p, "3D Material", |scene| {
            let id = node_id(scene, &p, false)?;
            let mats = edit_materials(scene, id, p.i32("slot", -1, -1..=10_000)?, |m| m.apply_json(params))?;
            let m = scene.materials.get(&mats[0]).map(|m| m.to_json());
            Ok(json!({"node": id, "materials": mats, "material": m}))
        }),
        "scene3d.applyPreset" => change(s, &p, "3D Material Preset", |scene| {
            let id = node_id(scene, &p, false)?;
            let k = choice(&p, "preset", presets::NAMES, 0)?;
            let has_uv = scene.subtree(id).iter().all(|n| match scene.node(*n).map(|n| &n.kind) {
                Some(NodeKind::Mesh { mesh, .. }) => scene.meshes.get(mesh).is_some_and(|m| m.has_uvs()),
                _ => true,
            });
            let size = scene.bounds_of(id).size().max_component().max(1e-3);
            let (mat, images) = presets::material(k, has_uv, size)?;
            let mut mat = mat;
            for (slot, image) in images {
                let t = scene.add_texture(image);
                if let Some(m) = mat.maps.0[slot as usize].as_mut() {
                    m.source = MapSource::Texture(t);
                }
            }
            let mats = edit_materials(scene, id, p.i32("slot", -1, -1..=10_000)?, |m| {
                *m = mat.clone();
                Ok(())
            })?;
            Ok(json!({"node": id, "preset": presets::NAMES[k], "materials": mats}))
        }),
        "scene3d.setTexture" => {
            let slot = MapSlot::ALL[choice(&p, "map", MAP_NAMES, 0)?];
            let clear = p.bool("clear", false)?;
            let source = p.u32("source", 0, 0..=i32::MAX as u32)?;
            let image = if clear || source != 0 {
                None
            } else {
                let path = p.str("path")?.ok_or("Missing `path` or `source`")?;
                Some(Texture::decode(path, &s.io.read(path)?)?)
            };
            if source != 0 {
                let l = s
                    .doc
                    .find_layer_index(source)
                    .map(|i| &s.doc.layers[i])
                    .ok_or_else(|| format!("The document has no layer with the id {source}"))?;
                if !l.has_pixels || Some(source) == find_layer(s, &p)? {
                    return Err("The layer for the texture must be a different layer with pixels".into());
                }
            }
            let scale = super::math::vec2(p.f32("repeatX", 1.0, 0.001..=1000.0)?, p.f32("repeatY", 1.0, 0.001..=1000.0)?);
            let which = p.i32("slot", -1, -1..=10_000)?;
            change(s, &p, "3D Texture", |scene| {
                let id = node_id(scene, &p, false)?;
                let size = image.as_ref().map(|t| (t.w(), t.h()));
                let source = match image {
                    Some(t) => MapSource::Texture(scene.add_texture(t)),
                    None => MapSource::Layer(source),
                };
                let map =
                    (!clear).then(|| MapRef { source, scale, channel: Channel::Luminance, over: slot == MapSlot::BaseColor, ..MapRef::default() });
                let mats = edit_materials(scene, id, which, |m| {
                    m.maps.set(slot, map.clone());
                    // The number is a factor for the map, so a dark factor would hide it.
                    if map.is_some() {
                        match slot {
                            MapSlot::Metallic => m.metallic = 1.0,
                            MapSlot::Roughness => m.roughness = 1.0,
                            MapSlot::Emissive if m.emissive == Vec3::ZERO => m.emissive = Vec3::ONE,
                            MapSlot::Opacity if m.alpha_mode == AlphaMode::Opaque => m.alpha_mode = AlphaMode::Blend,
                            _ => {}
                        }
                    }
                    Ok(())
                })?;
                Ok(json!({"node": id, "map": slot.name(), "materials": mats, "width": size.map(|s| s.0), "height": size.map(|s| s.1)}))
            })
        }
        "scene3d.paint" => {
            let layer = need_layer(s, &p)?;
            let list = p.array("points")?.ok_or("Missing `points`: a list of [x, y, pressure] in pixels of the document")?;
            if list.len() > paint::MAX_POINTS {
                return Err(format!("`points` can have at most {} entries", paint::MAX_POINTS));
            }
            let mut points = Vec::with_capacity(list.len());
            for v in list {
                let a = v.as_array().filter(|a| a.len() == 2 || a.len() == 3).ok_or("Each entry of `points` must be [x, y] or [x, y, pressure]")?;
                let mut q = [0.0f32, 0.0, 1.0];
                for (q, v) in q.iter_mut().zip(a) {
                    *q = v.as_f64().ok_or("`points` must have numbers only")? as f32;
                }
                points.push(q);
            }
            let d = Brush::default();
            let map = p.str_or("map", "baseColor")?;
            let c = p.color("color", Rgba8::new(d.color[0], d.color[1], d.color[2], 255))?;
            let brush = Brush {
                size: p.f32("size", d.size, 0.1..=10_000.0)?,
                hardness: p.f32("hardness", 50.0, 0.0..=100.0)? / 100.0,
                opacity: p.f32("opacity", 100.0, 0.0..=100.0)? / 100.0,
                flow: p.f32("flow", 100.0, 0.0..=100.0)? / 100.0,
                map: paint::map_slot(map).ok_or_else(|| format!("`map` must be one of {}", paint::MAPS.join(", ")))?,
                color: [c.r, c.g, c.b],
                value: p.f32("value", d.value, 0.0..=1.0)?,
                erase: p.bool("erase", false)?,
                texture_size: p.u32("textureSize", d.texture_size, 16..=8192)?,
            };
            let node = p.u32("node", p.u32("mesh", 0, 0..=u32::MAX)?, 0..=u32::MAX)?;
            paint_stroke(s, layer, (node != 0).then_some(node), &brush, &points)
        }
        "scene3d.unwrap" => change(s, &p, "3D UV Unwrap", |scene| {
            let id = node_id(scene, &p, false)?;
            let method = choice(&p, "method", unwrap::METHODS, 0)?;
            let (margin, angle) = (p.f32("margin", 1.0, 0.0..=10.0)? / 100.0, p.f32("angle", 50.0, 1.0..=85.0)?);
            let mut done: Vec<u32> = Vec::new();
            let mut vertices = 0;
            for n in scene.subtree(id) {
                let Some(NodeKind::Mesh { mesh, .. }) = scene.node(n).map(|n| n.kind.clone()) else { continue };
                if done.contains(&mesh) {
                    continue;
                }
                let Some(old) = scene.meshes.get(&mesh).cloned() else { continue };
                let new = unwrap::unwrap(&old, method, margin, angle);
                vertices += new.positions.len();
                scene.meshes.insert(mesh, Arc::new(new));
                done.push(mesh);
            }
            // The textures must use the new coordinates.
            edit_materials(scene, id, -1, |m| {
                m.projection = super::material::Projection::Uv;
                Ok(())
            })?;
            Ok(json!({"node": id, "method": unwrap::METHODS[method], "meshes": done.len(), "vertices": vertices}))
        }),
        "scene3d.saveCamera" => change(s, &p, "Save 3D Camera", |scene| {
            let name = match p.str_or("name", "")?.trim() {
                "" => format!("Camera {}", cameras(scene).len() + 1),
                n => n.to_string(),
            };
            let camera = scene.camera;
            let id = scene.add_node(name.clone(), None, NodeKind::Camera { camera });
            Ok(json!({"camera": id, "name": name, "cameras": cameras(scene)}))
        }),
        "scene3d.useCamera" => change(s, &p, "Use 3D Camera", |scene| {
            let id = camera_id(scene, &p)?;
            if let Some(NodeKind::Camera { camera }) = scene.node(id).map(|n| n.kind.clone()) {
                scene.camera = camera;
            }
            Ok(json!({"node": id, "camera": scene.camera}))
        }),
        "scene3d.renameCamera" => change(s, &p, "Rename 3D Camera", |scene| {
            let id = camera_id(scene, &p)?;
            let name = p.required_str("name")?.trim().to_string();
            if name.is_empty() {
                return Err("`name` must not be empty".into());
            }
            if let Some(n) = scene.node_mut(id) {
                n.name = name;
            }
            Ok(json!({"node": id, "cameras": cameras(scene)}))
        }),
        "scene3d.deleteCamera" => change(s, &p, "Delete 3D Camera", |scene| {
            let id = camera_id(scene, &p)?;
            scene.remove_node(id);
            Ok(json!({"node": id, "cameras": cameras(scene)}))
        }),
        "scene3d.addLight" => change(s, &p, "Add 3D Light", |scene| {
            if scene.nodes.iter().filter(|n| matches!(n.kind, NodeKind::Light { .. })).count() >= MAX_LIGHTS {
                return Err(format!("A scene can have {MAX_LIGHTS} lights"));
            }
            let mut place = (Vec3::ZERO, Quat::IDENTITY);
            let light = read_light(&p, None, &scene.bounds(), &mut place)?;
            let id = scene.add_node(format!("{} light", light.kind.name()), None, NodeKind::Light { light });
            if let Some(n) = scene.node_mut(id) {
                (n.translation, n.rotation) = place;
            }
            Ok(json!({"node": id, "type": light.kind.name(), "position": place.0}))
        }),
        "scene3d.setLight" => change(s, &p, "3D Light", |scene| {
            let id = node_id(scene, &p, true)?;
            let b = scene.bounds();
            let n = scene.node_mut(id).ok_or("The light does not exist")?;
            let mut place = (n.translation, n.rotation);
            let NodeKind::Light { light } = &mut n.kind else { return Err(format!("The object {id} is not a light")) };
            *light = read_light(&p, Some(light), &b, &mut place)?;
            let kind = light.kind.name();
            (n.translation, n.rotation) = place;
            Ok(json!({"node": id, "type": kind, "position": place.0}))
        }),
        "scene3d.setEnvironment" => {
            let image = if choice(&p, "kind", ENV_KINDS, 0)? == 4 && p.has("kind") {
                let path = p.str("path")?.ok_or("Missing `path` for the panorama image")?;
                Some(HdrImage::decode(path, &s.io.read(path)?)?)
            } else {
                None
            };
            change(s, &p, "3D Environment", |scene| {
                let hdr = image.map(|i| {
                    let id = scene.new_id();
                    scene.panoramas.insert(id, Arc::new(i));
                    id
                });
                let white = Vec3::ONE;
                if p.has("kind") || p.has("studio") {
                    scene.environment.source = match choice(&p, "kind", ENV_KINDS, 0)? {
                        0 => EnvKind::Studio { preset: choice(&p, "studio", STUDIOS, 0)? },
                        1 => EnvKind::Sky {
                            elevation: p.f32("elevation", 35.0, -20.0..=90.0)?,
                            azimuth: p.f32("azimuth", -40.0, -360.0..=360.0)?,
                            haze: p.f32("haze", 10.0, 0.0..=100.0)? / 100.0,
                            sun: 1.0,
                            ground: Vec3::splat(0.2),
                        },
                        2 => EnvKind::Color { color: color(&p, "color", white)? },
                        3 => EnvKind::Gradient {
                            top: color(&p, "color", white)?,
                            horizon: color(&p, "horizon", white * 0.58)?,
                            bottom: color(&p, "bottom", white * 0.1)?,
                        },
                        4 => EnvKind::Image { hdr, source: None },
                        _ => EnvKind::None,
                    };
                }
                let e = &mut scene.environment;
                e.intensity = p.f32("intensity", e.intensity, 0.0..=100.0)?;
                e.rotation = p.f32("rotation", e.rotation, -360.0..=360.0)?;
                if p.has("backdrop") {
                    e.backdrop = match choice(&p, "backdrop", BACKDROPS, 0)? {
                        0 => Backdrop::Transparent,
                        1 => Backdrop::Color(color(&p, "backdropColor", white)?),
                        _ => Backdrop::Environment(p.f32("backdropBlur", 0.0, 0.0..=100.0)? / 100.0),
                    };
                }
                scene.prune();
                Ok(json!({"kind": scene.environment.source.name(), "intensity": scene.environment.intensity}))
            })
        }
        "scene3d.setGround" => change(s, &p, "3D Ground", |scene| {
            let g = &mut scene.ground;
            g.visible = p.bool("visible", g.visible)?;
            g.height = p.f32("height", g.height, -1e6..=1e6)?;
            g.auto_height = p.bool("autoHeight", g.auto_height && !p.has("height"))?;
            g.shadow = p.f32("shadow", g.shadow * 100.0, 0.0..=100.0)? / 100.0;
            g.reflection = p.f32("reflection", g.reflection * 100.0, 0.0..=100.0)? / 100.0;
            g.roughness = p.f32("roughness", g.roughness * 100.0, 0.0..=100.0)? / 100.0;
            Ok(json!({"ground": scene.ground}))
        }),
        "scene3d.setCamera" => change(s, &p, "3D Camera", |scene| {
            let c = &mut scene.camera;
            c.projection = if choice(&p, "projection", &["perspective", "orthographic"], c.projection as usize)? == 0 {
                Projection::Perspective
            } else {
                Projection::Orthographic
            };
            c.yaw = p.f32("yaw", c.yaw, -360.0..=360.0)?;
            c.pitch = p.f32("pitch", c.pitch, -90.0..=90.0)?;
            c.roll = p.f32("roll", c.roll, -180.0..=180.0)?;
            c.distance = p.f32("distance", c.distance, 0.0001..=1e6)?;
            c.fov = p.f32("fov", c.fov, 1.0..=170.0)?;
            c.aperture = p.f32("aperture", c.aperture, 0.0..=50.0)?;
            c.focus = p.f32("focusDistance", c.focus, 0.0..=1e6)?;
            c.target =
                vec3(p.f32("targetX", c.target.x, -1e6..=1e6)?, p.f32("targetY", c.target.y, -1e6..=1e6)?, p.f32("targetZ", c.target.z, -1e6..=1e6)?);
            Ok(json!({"camera": scene.camera}))
        }),
        "scene3d.orbit" => change(s, &p, "3D Camera", |scene| {
            scene.camera.orbit(p.f32("yaw", 15.0, -360.0..=360.0)?, p.f32("pitch", 0.0, -180.0..=180.0)?);
            Ok(json!({"camera": scene.camera}))
        }),
        "scene3d.pan" => change(s, &p, "3D Camera", |scene| {
            scene.camera.pan(p.f32("x", 10.0, -1000.0..=1000.0)? / 100.0, p.f32("y", 0.0, -1000.0..=1000.0)? / 100.0);
            Ok(json!({"camera": scene.camera}))
        }),
        "scene3d.dolly" => change(s, &p, "3D Camera", |scene| {
            scene.camera.dolly(p.f32("distance", 80.0, 1.0..=10_000.0)? / 100.0);
            Ok(json!({"camera": scene.camera}))
        }),
        "scene3d.frame" => {
            let aspect = s.doc.w as f32 / s.doc.h.max(1) as f32;
            change(s, &p, "3D Camera", |scene| {
                let id = p.u32("node", 0, 0..=u32::MAX)?;
                let b = if id == 0 { scene.bounds() } else { scene.bounds_of(id) };
                if b.is_empty() {
                    return Err("There is no visible object to frame".into());
                }
                scene.frame(&b, aspect);
                Ok(json!({"camera": scene.camera}))
            })
        }
        "scene3d.renderSettings" => change(s, &p, "3D Render Settings", |scene| {
            let r = &mut scene.settings;
            r.mode = ViewMode::ALL[choice(&p, "mode", ViewMode::NAMES, r.mode as usize)?];
            if p.has("samples") {
                r.samples = [1, 4, 8][choice(&p, "samples", &["1", "4", "8"], 1)?];
            }
            r.exposure = p.f32("exposure", r.exposure, -16.0..=16.0)?;
            r.tone = ToneMap::ALL[choice(&p, "tone", ToneMap::NAMES, r.tone as usize)?];
            r.shadows = ShadowMode::ALL[choice(&p, "shadows", ShadowMode::NAMES, r.shadows as usize)?];
            r.occlusion = p.f32("occlusion", r.occlusion * 100.0, 0.0..=100.0)? / 100.0;
            r.occlusion_radius = p.f32("occlusionRadius", r.occlusion_radius, 0.1..=100.0)?;
            r.lens_samples = p.u32("lensSamples", r.lens_samples, 4..=256)?;
            Ok(json!({"settings": scene.settings}))
        }),
        "scene3d.refresh" => change(s, &p, "Update 3D Layer", |scene| Ok(json!({"triangles": scene.triangle_count()}))),
        "scene3d.pick" => {
            let layer = need_layer(s, &p)?;
            let (x, y) = (p.f32("x", 0.0, -1e6..=1e6)?, p.f32("y", 0.0, -1e6..=1e6)?);
            Ok(match pick(s, layer, x, y)? {
                None => json!({"layer": layer, "hit": false}),
                Some(k) => {
                    json!({"layer": layer, "hit": true, "node": k.node, "slot": k.slot, "triangle": k.triangle, "point": k.point, "normal": k.normal, "uv": k.uv, "distance": k.distance})
                }
            })
        }
        "scene3d.turntable" => {
            let layer = need_layer(s, &p)?;
            let frames = p.u32("frames", 36, 1..=720)?;
            let size = p.u32("size", 512, 16..=4096)?;
            let path = s.output_path(params, "turntable.png");
            let stem = path.file_stem().map_or("turntable".into(), |n| n.to_string_lossy().into_owned());
            let mut out = Vec::new();
            for (i, f) in turntable(s, layer, frames, size)?.iter().enumerate() {
                let png = export::png(f)?;
                out.push(s.io.write(path.with_file_name(format!("{stem}_{:03}.png", i + 1)), &png)?.display().to_string());
            }
            Ok(json!({"layer": layer, "frames": out.len(), "files": out}))
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}
