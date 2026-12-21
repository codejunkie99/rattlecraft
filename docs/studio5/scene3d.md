# 3D layers (`scene3d`)

## Purpose

A 3D layer is a pixel layer that shows a 3D scene. The scene has objects, materials, lights, a
camera, an environment and a ground plane. The scene stays editable. Each change renders the
scene again and writes the result with alpha into the pixels of the layer.

**State of this page:** the geometry, the materials, the environment, the scene and the renderer
were compiled. The commands, the import, the export, the presets, the project data and their tests
were written, but not compiled, when this page was written. See "Checks".

## Commands

The number or word in parentheses is the default. A command without `layer` uses the active layer.
A command that adds an object makes a new 3D layer if the active layer is not a 3D layer.

| Id | Function | Parameters | Result |
|---|---|---|---|
| `scene3d.new` | Add a layer with an empty 3D scene and one light | `name` text ("3D Layer") | layer, width, height |
| `scene3d.addPrimitive` | Add a basic 3D shape to the 3D layer, or to a new 3D layer | `shape` plane / box / sphere / cylinder / cone / torus / capsule / bottle / can / vase / bowl / goblet (box); `width` 0.001 to 1000.0 (2.0); `height` 0.001 to 1000.0 (2.0); `depth` 0.001 to 1000.0 (2.0); `edge` 0.0 to 100.0 (0.0); `segments` 3 to 512 (64); `color` color ([214, 214, 214]); `metallic` 0.0 to 1.0 (0.0); `roughness` 0.0 to 1.0 (0.4); `layer` id (0 = active) | layer, node, triangles, vertices |
| `scene3d.addText` | Extrude text with a bevel. Without text, the command uses the active type layer | `text` text (""); `font` Inter Regular / Inter Medium / Inter SemiBold / JetBrains Mono (Inter SemiBold); `depth` 0.1 to 1000.0 % (25.0); `bevel` 0.0 to 50.0 % (2.0); `bevelShape` round / chamfer / cove / step (round); `bevelSteps` 1 to 32 (5); `color` color ([214, 214, 214]); `layer` id (0 = active) | layer, node, triangles, vertices |
| `scene3d.extrudePath` | Extrude the active path with a bevel | `depth` 0.1 to 1000.0 % (25.0); `bevel` 0.0 to 50.0 % (2.0); `bevelShape` round / chamfer / cove / step (round); `bevelSteps` 1 to 32 (5); `color` color ([214, 214, 214]); `layer` id (0 = active) | layer, node, triangles, vertices |
| `scene3d.depthMap` | Make a relief mesh from the brightness of the active pixel layer | `shape` plane / twoSided / solid / cylinder / sphere (plane); `depth` 0.0 to 100.0 (0.4); `resolution` 2 to 2048 (256); `invert` true / false (false); `texture` true / false (true) | layer, node, triangles, vertices |
| `scene3d.postcard` | Put the active pixel layer on a card that you can turn | `thickness` 0.0 to 1.0 (0.01) | layer, node, triangles, vertices |
| `scene3d.import` | Read an OBJ, STL, PLY, glTF or GLB file into a 3D layer | `path` file; `up` auto / y / z (auto); `fit` true / false (true); `newLayer` true / false (false); `layer` id (0 = active) | layer, node, triangles, objects, notes |
| `scene3d.export` | Write the scene of the 3D layer as GLB, OBJ or STL | `path` file; `layer` id (0 = active) | path, files, triangles, notes |
| `scene3d.info` | List the objects, materials, lights and the camera of the 3D layer | `layer` id (0 = active) | objects, materials, lights, camera |
| `scene3d.setNode` | Move, rotate, scale, rename, show or hide an object | `node` id (0 = the last mesh); `name` text (""); `x` -1e6 to 1e6 (0.0); `y` -1e6 to 1e6 (0.0); `z` -1e6 to 1e6 (0.0); `rotateX` -360.0 to 360.0° (0.0); `rotateY` -360.0 to 360.0° (0.0); `rotateZ` -360.0 to 360.0° (0.0); `scaleX` -1e5 to 1e5 % (100.0); `scaleY` -1e5 to 1e5 % (100.0); `scaleZ` -1e5 to 1e5 % (100.0); `visible` true / false (true); `layer` id (0 = active) | node, position, rotation, scale |
| `scene3d.deleteNode` | Remove an object and everything below it | `node` id (0 = the last mesh); `layer` id (0 = active) | node, removed, objects |
| `scene3d.duplicateNode` | Copy an object and move the copy to its side | `node` id (0 = the last mesh); `layer` id (0 = active) | node, objects |
| `scene3d.setMaterial` | Change the material of an object | `node` id (0 = the last mesh); `slot` -1 to 10000 (-1); `baseColor` color ([214, 214, 214]); `metallic` 0.0 to 1.0 (0.0); `roughness` 0.0 to 1.0 (0.5); `opacity` 0.0 to 1.0 (1.0); `transmission` 0.0 to 1.0 (0.0); `ior` 1.0 to 3.0 (1.5); `clearcoat` 0.0 to 1.0 (0.0); `clearcoatRoughness` 0.0 to 1.0 (0.03); `emissive` color ([0, 0, 0]); `emissiveStrength` 0.0 to 10000.0 (1.0); `doubleSided` true / false (false); `layer` id (0 = active) | node, materials, material |
| `scene3d.applyPreset` | Give an object a material of the library | `node` id (0 = the last mesh); `slot` -1 to 10000 (-1); `preset` gold / silver / copper / chrome / brushedSteel / aluminium / castIron / glossyPlastic / mattePlastic / rubber / carPaint / porcelain / clearGlass / greenGlass / frostedGlass / oak / walnut / marble / granite / concrete / terracotta / cotton / velvet / leather / carbonFiber / paper (gold); `layer` id (0 = active) | node, preset, materials |
| `scene3d.setTexture` | Use an image file or a layer of the document as a map of a material | `node` id (0 = the last mesh); `slot` -1 to 10000 (-1); `map` baseColor / opacity / metallic / roughness / normal / bump / occlusion / emissive / specular / specularColor / clearcoat / clearcoatRoughness / transmission (baseColor); `path` file; `source` 0 to 2147483647 (0); `repeatX` 0.001 to 1000.0 (1.0); `repeatY` 0.001 to 1000.0 (1.0); `clear` true / false (false); `layer` id (0 = active) | node, map, materials, width, height |
| `scene3d.addLight` | Add a directional, point, spot, area or ambient light | `type` directional / point / spot / area / ambient (directional); `color` color ([255, 255, 255]); `intensity` 0.0 to 100000.0 (1.0); `azimuth` -360.0 to 360.0° (-40.0); `elevation` -90.0 to 90.0° (50.0); `distance` 0.001 to 1e5 (4.0); `softness` 0.0 to 90.0 (2.0); `angle` 1.0 to 85.0° (30.0); `width` 0.001 to 1000.0 (2.0); `height` 0.001 to 1000.0 (2.0); `shadow` true / false (true); `layer` id (0 = active) | node, type, position |
| `scene3d.setLight` | Change a light of the scene | `node` 0 to 2147483647 (0); `type` directional / point / spot / area / ambient (directional); `color` color ([255, 255, 255]); `intensity` 0.0 to 100000.0 (1.0); `azimuth` -360.0 to 360.0° (-40.0); `elevation` -90.0 to 90.0° (50.0); `distance` 0.001 to 1e5 (4.0); `softness` 0.0 to 90.0 (2.0); `angle` 1.0 to 85.0° (30.0); `width` 0.001 to 1000.0 (2.0); `height` 0.001 to 1000.0 (2.0); `shadow` true / false (true); `layer` id (0 = active) | node, type, position |
| `scene3d.setEnvironment` | Set the light from the surroundings: studio, sky, color, gradient or panorama | `kind` studio / sky / color / gradient / image / none (studio); `studio` softbox / strips / white / window / warmCool (softbox); `intensity` 0.0 to 100.0 (1.0); `rotation` -360.0 to 360.0° (0.0); `elevation` -20.0 to 90.0° (35.0); `azimuth` -360.0 to 360.0° (-40.0); `haze` 0.0 to 100.0 % (10.0); `color` color ([255, 255, 255]); `horizon` color ([200, 200, 200]); `bottom` color ([90, 90, 90]); `path` file; `backdrop` transparent / color / environment (transparent); `backdropColor` color ([255, 255, 255]); `backdropBlur` 0.0 to 100.0 % (0.0); `layer` id (0 = active) | kind, intensity |
| `scene3d.setGround` | Set the shadow and the reflection on the ground | `visible` true / false (true); `autoHeight` true / false (true); `height` -1e6 to 1e6 (0.0); `shadow` 0.0 to 100.0 % (80.0); `reflection` 0.0 to 100.0 % (0.0); `roughness` 0.0 to 100.0 % (15.0); `layer` id (0 = active) | ground |
| `scene3d.setCamera` | Set the position and the lens of the camera | `projection` perspective / orthographic (perspective); `yaw` -360.0 to 360.0° (25.0); `pitch` -90.0 to 90.0° (18.0); `roll` -180.0 to 180.0° (0.0); `distance` 0.0001 to 1e6 (5.0); `fov` 1.0 to 170.0° (35.0); `targetX` -1e6 to 1e6 (0.0); `targetY` -1e6 to 1e6 (0.0); `targetZ` -1e6 to 1e6 (0.0); `layer` id (0 = active) | camera |
| `scene3d.orbit` | Turn the camera around its target | `yaw` -360.0 to 360.0° (15.0); `pitch` -180.0 to 180.0° (0.0); `layer` id (0 = active) | camera |
| `scene3d.pan` | Move the camera to the side | `x` -1000.0 to 1000.0 % (10.0); `y` -1000.0 to 1000.0 % (0.0); `layer` id (0 = active) | camera |
| `scene3d.dolly` | Move the camera nearer or farther | `distance` 1.0 to 10000.0 % (80.0); `layer` id (0 = active) | camera |
| `scene3d.frame` | Move the camera so that all objects, or one object, fit in the image | `node` 0 to 2147483647 (0); `layer` id (0 = active) | camera |
| `scene3d.renderSettings` | Set the view mode, anti-aliasing, exposure, tone mapping, shadows and occlusion | `mode` shaded / wireframe / shadedWireframe / normals / uv / depth (shaded); `samples` 1 / 4 / 8 (4); `exposure` -16.0 to 16.0 (0.0); `tone` none / neutral / filmic / aces (neutral); `shadows` off / map / ray (map); `occlusion` 0.0 to 100.0 % (70.0); `occlusionRadius` 0.1 to 100.0 % (8.0); `layer` id (0 = active) | settings |
| `scene3d.refresh` | Render the 3D layer again, for example after paint on a layer that is a texture | `layer` id (0 = active) | triangles |
| `scene3d.pick` | Find the object, the surface point and the UV position at a pixel | `x` -1e6 to 1e6 px (0.0); `y` -1e6 to 1e6 px (0.0); `layer` id (0 = active) | hit, node, slot, triangle, point, normal, uv, distance |
| `scene3d.turntable` | Write PNG frames of the camera that turns around the scene | `frames` 1 to 720 (36); `size` 16 to 4096 px (512); `path` file; `layer` id (0 = active) | frames, files |

- Colors are sRGB. The renderer works with linear light.
- `scene3d.setNode`, `setMaterial`, `setLight`, `setGround`, `setCamera` and `renderSettings` change
  only the parameters that are in the call.
- Light intensity 1 makes a white matte surface white if the surface faces the light.

## Session state

`session.v5.scene3d` is `State`. The key of a scene is the id of its layer.

- `State::scene(layer)`, `State::layers()`, `State::insert(layer, scene)`.
- `commands::preview(session, layer, max_side)`: renders a small image and does not change the document.
- `commands::pick(session, layer, x, y)`: the object, the surface point and the UV position.
- `commands::move_camera(session, layer, history, |camera| ...)`: orbit, pan and dolly for the pointer.
  Use `Camera::orbit`, `Camera::pan` and `Camera::dolly`. Set `history` to true one time for each drag.
- `commands::turntable(session, layer, frames, max_side)`: a list of surfaces.
- `commands::open_model(session, name, bytes)`: a new document with one 3D layer.
- `commands::layer_textures(session, scene)`: the document layers that the scene uses as images.
- `presets::NAMES` and `presets::material(k, has_uv, size)`.

Call `scene3d.refresh` after paint on a layer that is a texture. The 3D layer does not follow the
paint by itself.

## File formats

- **OBJ with MTL, read:** positions, vertex colors, UV, normals, polygons (ear clipping), negative
  indices, objects, groups, smoothing groups, `usemtl`, `mtllib`. MTL: Kd, Ks, Ke, Ns, Ni, d, Tr, Pr, Pm,
  Pc, Pcr, Ps, map_Kd, map_Ks, map_Ke, map_d, map_Bump, norm, map_Pr, map_Pm with -s, -o, -bm, -clamp
  and -imfchan.
- **STL, read:** ASCII and binary. The Z axis points up.
- **PLY, read:** ASCII, little-endian and big-endian, with normals, UV and vertex colors.
- **glTF 2.0 and GLB, read:** buffers, `data:` URIs, files next to the model, all component types, sparse
  accessors, triangle lists, strips and fans, nodes, PBR materials, embedded images, and the extensions
  KHR_texture_transform, KHR_lights_punctual, KHR_mesh_quantization and KHR_materials_emissive_strength,
  _unlit, _clearcoat, _transmission, _ior, _specular, _sheen and _volume.
- **Write:** GLB, OBJ with MTL and textures, binary STL. The result has `notes` for each part that the
  format cannot store. A bump map becomes a normal map.
- **Project file:** `scenes.json` has the structure. Each mesh and panorama is a zlib chunk. Each texture
  is an image file.

Limits: 12,000,000 vertices and triangles, 20,000 objects, 10,000 materials, 4,000 textures, 64 lights,
16,384 pixels for each side of a texture, 2 GiB for all textures.

## Checks

- Geometry (math, triangulation, BVH, mesh, shapes, extrusion): 37 unit tests passed.
- `cargo check` of the library passed with the materials, the environment, the scene and the renderer.
  After that check, six settings that had no function were removed from `scene.rs`.
- Not compiled and not run: `commands.rs`, `import.rs`, `export.rs`, `presets.rs`, `project.rs`, `mod.rs`
  and `tests.rs`.
- Not run: the unit tests in `texture.rs`, `material.rs`, `brdf.rs`, `env.rs` and `scene.rs`.
- Not done: a look at rendered images, and a check of GLB and OBJ files with a separate program.

## Performance

Not measured.

## Limits

These parts do not exist:

- a path tracer and noise reduction,
- depth of field,
- texture painting on the model, UV layout, automatic UV unwrap, and baked normal and occlusion maps,
- handles to move, rotate and scale an object with the pointer,
- a time limit for the preview.

Other limits:

- The import ignores animations, skins, morph targets, lines, points and cameras of glTF files.
  Draco compression gives an error.
- `File > Open` gets no folder of the file. External materials and textures then give a note or an
  error. `scene3d.import` reads them.
- The export of a material with a box projection has no textures. glTF cannot store area lights and
  ambient lights.
- Presets on an object without UV coordinates use a box projection.
