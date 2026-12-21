//! Frames: a rectangle or an ellipse that cuts a placed image.
//!
//! A frame is a pixel layer. The state keeps the image with its own number of pixels, so that
//! the image can move and change its scale in the frame without loss.

use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::args::{choice, neat, opt_id, opt_number};
use super::canvas::CanvasMap;
use super::geom::{IRect, Tree, layer_name};
use super::moves::check_unlocked;
use super::{Content, resample};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::Chunk;
use crate::studio5::params::{ParamSpec, Params, Unit};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Frame {
    pub layer_id: u32,
    pub ellipse: bool,
    pub w: u32,
    pub h: u32,
    /// The scale of the image, and the place of its top left corner in the frame.
    pub scale: f64,
    pub x: f64,
    pub y: f64,
    /// The image with its own number of pixels. The project file has it in a separate chunk.
    #[serde(skip)]
    pub image: Option<Arc<Surface>>,
}

impl Content {
    pub fn frame(&self, layer_id: u32) -> Option<&Frame> {
        self.frames.iter().find(|f| f.layer_id == layer_id)
    }
}

/// How an image goes into its frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// The image covers the complete frame.
    Fill,
    /// The complete image is visible.
    Fit,
    /// The image keeps its scale and goes to the center.
    Center,
}

const FITS: &[&str] = &["fill", "fit", "center"];

impl Fit {
    fn from_index(i: usize) -> Self {
        [Self::Fill, Self::Fit, Self::Center][i.min(2)]
    }
}

impl Frame {
    /// Puts the image into the center of the frame.
    pub fn place(&mut self, fit: Fit) {
        let Some(image) = &self.image else { return };
        let (w, h) = (image.w.max(1) as f64, image.h.max(1) as f64);
        let (sx, sy) = (self.w as f64 / w, self.h as f64 / h);
        self.scale = match fit {
            Fit::Fill => sx.max(sy),
            Fit::Fit => sx.min(sy),
            Fit::Center => self.scale,
        };
        self.x = (self.w as f64 - w * self.scale) / 2.0;
        self.y = (self.h as f64 - h * self.scale) / 2.0;
    }

    /// The part of a pixel that is inside of the frame, from 0 to 1.
    fn coverage(&self, x: u32, y: u32) -> f64 {
        if !self.ellipse {
            return 1.0;
        }
        let (rx, ry) = (self.w as f64 / 2.0, self.h as f64 / 2.0);
        let far = |px: f64, py: f64| ((px - rx) / rx).powi(2) + ((py - ry) / ry).powi(2) <= 1.0;
        let corners = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
        let (x, y) = (x as f64, y as f64);
        if corners.iter().all(|c| far(x + c.0, y + c.1)) {
            return 1.0;
        }
        // Samples in a grid of 8 x 8 give a smooth edge.
        let n = (0..64).filter(|i| far(x + ((i % 8) as f64 + 0.5) / 8.0, y + ((i / 8) as f64 + 0.5) / 8.0)).count();
        n as f64 / 64.0
    }

    /// The pixels of the frame layer.
    pub fn render(&self) -> Surface {
        let Some(image) = &self.image else { return Surface::blank(self.w, self.h) };
        let mut out = resample::place(image, (self.scale, self.scale), (self.x, self.y), self.w, self.h);
        if self.ellipse {
            let stride = self.w as usize * 4;
            for (y, row) in out.data.chunks_exact_mut(stride).enumerate() {
                for (x, px) in row.chunks_exact_mut(4).enumerate() {
                    px[3] = (px[3] as f64 * self.coverage(x as u32, y as u32)).round() as u8;
                }
            }
        }
        out
    }
}

/// Gives each frame its new size after a change of the canvas.
pub fn canvas_changed(session: &mut StudioSession, map: CanvasMap) {
    for f in &mut session.v5.layout.content.frames {
        let r = map.rect(IRect::new(0, 0, f.w, f.h));
        let old = f.w.max(1) as f64 * f.h.max(1) as f64;
        let factor = (r.w as f64 * r.h as f64 / old).sqrt();
        (f.w, f.h) = (r.w, r.h);
        (f.scale, f.x, f.y) = (f.scale * factor, f.x * factor, f.y * factor);
    }
}

/// Copies the frame of a layer for a copy of that layer.
pub fn copy(content: &mut Content, from: u32, to: u32) {
    if let Some(f) = content.frame(from).cloned() {
        content.frames.push(Frame { layer_id: to, ..f });
    }
}

/// The images of the frames for the project file. Frames with the same image share one chunk.
pub fn save_images(frames: &[Frame]) -> Vec<Chunk> {
    let pack = |f: &Frame| -> Option<Chunk> {
        let image = f.image.as_ref()?;
        let mut data = Vec::new();
        data.extend_from_slice(&image.w.to_le_bytes());
        data.extend_from_slice(&image.h.to_le_bytes());
        let mut e = ZlibEncoder::new(data, Compression::fast());
        e.write_all(&image.data).ok()?;
        Some(Chunk::new(format!("frame-{}", f.layer_id), e.finish().ok()?))
    };
    frames.iter().filter_map(pack).collect()
}

/// Reads one image of [`save_images`]. The size in the file is not reliable.
pub fn load_image(data: &[u8]) -> Result<Surface, String> {
    let damaged = || "The image of a frame is damaged".to_string();
    let head = data.get(..8).ok_or_else(damaged)?;
    let w = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let h = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return Err(damaged());
    }
    let size = w as u64 * h as u64 * 4;
    let mut pixels = Vec::new();
    ZlibDecoder::new(&data[8..]).take(size + 1).read_to_end(&mut pixels).map_err(|_| damaged())?;
    if pixels.len() as u64 != size {
        return Err(damaged());
    }
    let mut s = Surface::blank(1, 1);
    (s.w, s.h, s.data) = (w, h, pixels);
    Ok(s)
}

fn decode(bytes: &[u8]) -> Result<Surface, String> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| format!("Cannot read the image: {e}"))?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(MAX_DIM), Some(MAX_DIM));
    reader.limits(limits);
    let image = reader.decode().map_err(|e| format!("Cannot read the image: {e}"))?.to_rgba8();
    let mut s = Surface::blank(1, 1);
    (s.w, s.h, s.data) = (image.width(), image.height(), image.into_raw());
    if s.w == 0 || s.h == 0 {
        return Err("The image has no pixels".into());
    }
    Ok(s)
}

const SHAPES: &[&str] = &["rectangle", "ellipse"];

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "layer.frame.new",
        label: "New Frame…",
        menu: "Layer",
        shortcut: None,
        description: "Add a rectangle or an ellipse for an image. With `path`, the image goes into the frame.",
    },
    CommandSpec {
        id: "layer.frame.fromLayer",
        label: "Frame From Layer",
        menu: "Layer",
        shortcut: None,
        description: "Make a frame from a pixel layer. The pixels of the layer are the image.",
    },
    CommandSpec {
        id: "layer.frame.place",
        label: "Place Image in Frame…",
        menu: "Layer",
        shortcut: None,
        description: "Put an image file into a frame",
    },
    CommandSpec {
        id: "layer.frame.fit",
        label: "Fit Image in Frame…",
        menu: "Layer",
        shortcut: None,
        description: "Fill the frame, show the complete image, or center the image",
    },
    CommandSpec {
        id: "layer.frame.adjust",
        label: "Adjust Image in Frame…",
        menu: "Layer",
        shortcut: None,
        description: "Set the scale and the position of the image in the frame",
    },
    CommandSpec { id: "layer.frame.resize", label: "Resize Frame…", menu: "Layer", shortcut: None, description: "Change the size of a frame" },
    CommandSpec {
        id: "layer.frame.release",
        label: "Release Frame",
        menu: "Layer",
        shortcut: None,
        description: "Make a normal pixel layer from a frame",
    },
    CommandSpec { id: "layer.frame.list", label: "List Frames", menu: "Layer", shortcut: None, description: "Show all frames" },
];

const ID: ParamSpec = ParamSpec::int("id", "Layer id (0 = active layer)", Unit::None, 0, i32::MAX, 0);
const FIT: ParamSpec = ParamSpec::choice("fit", "Fit", FITS, 0);
const SHAPE: ParamSpec = ParamSpec::choice("shape", "Shape", SHAPES, 0);
const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff"];

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "layer.frame.new" => {
            static P: [ParamSpec; 8] = [
                SHAPE,
                ParamSpec::int("x", "X", Unit::Pixels, -1_000_000, 1_000_000, 0),
                ParamSpec::int("y", "Y", Unit::Pixels, -1_000_000, 1_000_000, 0),
                ParamSpec::int("width", "Width (0 = canvas)", Unit::Pixels, 0, MAX_DIM as i32, 0),
                ParamSpec::int("height", "Height (0 = canvas)", Unit::Pixels, 0, MAX_DIM as i32, 0),
                ParamSpec::text("name", "Name", "Frame"),
                ParamSpec::file("path", "Image (empty = none)", EXTENSIONS, false),
                FIT,
            ];
            &P
        }
        "layer.frame.fromLayer" => {
            static P: [ParamSpec; 2] = [ID, SHAPE];
            &P
        }
        "layer.frame.place" => {
            static P: [ParamSpec; 3] = [ID, ParamSpec::file("path", "Image", EXTENSIONS, false), FIT];
            &P
        }
        "layer.frame.fit" => {
            static P: [ParamSpec; 2] = [ID, FIT];
            &P
        }
        "layer.frame.adjust" => {
            static P: [ParamSpec; 4] = [
                ID,
                ParamSpec::float("scale", "Scale", Unit::Percent, 0.1, 100_000.0, 100.0),
                ParamSpec::float("x", "X of the image in the frame", Unit::Pixels, -1e6, 1e6, 0.0),
                ParamSpec::float("y", "Y of the image in the frame", Unit::Pixels, -1e6, 1e6, 0.0),
            ];
            &P
        }
        "layer.frame.resize" => {
            static P: [ParamSpec; 4] = [
                ID,
                ParamSpec::int("width", "Width (0 = no change)", Unit::Pixels, 0, MAX_DIM as i32, 0),
                ParamSpec::int("height", "Height (0 = no change)", Unit::Pixels, 0, MAX_DIM as i32, 0),
                ParamSpec::bool("refill", "Fill the new frame with the image", true),
            ];
            &P
        }
        "layer.frame.release" => {
            static P: [ParamSpec; 1] = [ID];
            &P
        }
        _ => &[],
    }
}

pub fn run(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    Some(match id {
        "layer.frame.new" => new_frame(session, p),
        "layer.frame.fromLayer" => from_layer(session, p),
        "layer.frame.place" => place(session, p),
        "layer.frame.fit" => fit(session, p),
        "layer.frame.adjust" => adjust(session, p),
        "layer.frame.resize" => resize(session, p),
        "layer.frame.release" => release(session, p),
        "layer.frame.list" => {
            let frames: Vec<Value> = live(session).iter().map(|f| frame_json(session, f)).collect();
            Ok(json!({"ok": true, "count": frames.len(), "frames": frames}))
        }
        _ => return None,
    })
}

/// The frames whose layer is in the document.
fn live(session: &StudioSession) -> Vec<Frame> {
    let frames = &session.v5.layout.content.frames;
    frames.iter().filter(|f| session.doc.find_layer_index(f.layer_id).is_some()).cloned().collect()
}

fn frame_json(session: &StudioSession, f: &Frame) -> Value {
    let l = session.doc.find_layer_index(f.layer_id).map(|i| &session.doc.layers[i]);
    json!({
        "id": f.layer_id, "name": l.map(layer_name), "shape": SHAPES[f.ellipse as usize],
        "x": l.map_or(0, |l| l.offset_x), "y": l.map_or(0, |l| l.offset_y), "width": f.w, "height": f.h,
        "image": f.image.as_ref().map(|i| json!({
            "width": i.w, "height": i.h, "scale": neat(f.scale * 100.0), "x": neat(f.x), "y": neat(f.y),
        })),
    })
}

/// The frame in the parameters, if its layer is not locked.
fn required(session: &StudioSession, p: Params) -> Result<Frame, String> {
    let active = session.doc.layers.get(session.active_layer_idx()).map_or(0, |l| l.id);
    let id = opt_id(p, "id")?.unwrap_or(active);
    if session.doc.find_layer_index(id).is_none() {
        return Err(format!("The document has no layer with the id {id}"));
    }
    let f = session.v5.layout.content.frame(id).cloned().ok_or_else(|| format!("The layer {id} is not a frame"))?;
    check_unlocked(&Tree::new(&session.doc), id)?;
    Ok(f)
}

/// Stores the frame and draws its layer again.
fn store(session: &mut StudioSession, f: Frame) -> Value {
    let id = f.layer_id;
    if let Some(i) = session.doc.find_layer_index(id) {
        let l = &mut session.doc.layers[i];
        l.pixels = f.render();
        l.has_pixels = true;
    }
    // The pixels are new, so data with more bits for the old pixels is not correct any more.
    session.hdr_buffers.remove(&id);
    session.v5.deep.layers.remove(&id);
    let frames = &mut session.v5.layout.content.frames;
    frames.retain(|o| o.layer_id != id);
    frames.push(f);
    let f = frames.last().cloned().unwrap_or_default();
    let mut out = frame_json(session, &f);
    out["ok"] = json!(true);
    out
}

fn read_image(session: &StudioSession, p: Params) -> Result<Option<Arc<Surface>>, String> {
    let Some(path) = p.str("path")?.map(str::trim).filter(|s| !s.is_empty()) else { return Ok(None) };
    Ok(Some(Arc::new(decode(&session.io.read(path)?)?)))
}

fn new_frame(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let ellipse = choice(p, "shape", SHAPES, 0)? == 1;
    let x = p.i32("x", 0, -1_000_000..=1_000_000)?;
    let y = p.i32("y", 0, -1_000_000..=1_000_000)?;
    let size = |key: &str, all: u32| {
        Ok::<u32, String>(match p.u32(key, 0, 0..=MAX_DIM)? {
            0 => all,
            v => v,
        })
    };
    let (w, h) = (size("width", session.doc.w)?, size("height", session.doc.h)?);
    let name = p.str("name")?.map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Frame").to_string();
    let fit = Fit::from_index(choice(p, "fit", FITS, 0)?);
    let mut f = Frame { ellipse, w, h, scale: 1.0, image: read_image(session, p)?, ..Frame::default() };
    f.place(fit);
    session.push_history("New Frame");
    let mut l = Layer::new_raster(0, name.as_bytes(), 1, 1, Rgba8::transparent());
    (l.offset_x, l.offset_y) = (x, y);
    let i = session.doc.add_layer(l);
    f.layer_id = session.doc.layers[i].id;
    Ok(store(session, f))
}

fn from_layer(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let ellipse = choice(p, "shape", SHAPES, 0)? == 1;
    let active = session.doc.layers.get(session.active_layer_idx()).map_or(0, |l| l.id);
    let id = opt_id(p, "id")?.unwrap_or(active);
    let i = session.doc.find_layer_index(id).ok_or_else(|| format!("The document has no layer with the id {id}"))?;
    let l = &session.doc.layers[i];
    if l.kind != LayerKind::Raster || !l.has_pixels {
        return Err("Only a pixel layer can become a frame".into());
    }
    if session.v5.layout.content.frame(id).is_some() {
        return Err("The layer is a frame already".into());
    }
    check_unlocked(&Tree::new(&session.doc), id)?;
    let image = Arc::new(l.pixels.clone());
    let f = Frame { layer_id: id, ellipse, w: image.w, h: image.h, scale: 1.0, image: Some(image), ..Frame::default() };
    session.push_history("Frame From Layer");
    Ok(store(session, f))
}

fn place(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let mut f = required(session, p)?;
    let fit = Fit::from_index(choice(p, "fit", FITS, 0)?);
    f.image = Some(read_image(session, p)?.ok_or("Missing `path`: the image file")?);
    f.scale = 1.0;
    f.place(fit);
    session.push_history("Place Image in Frame");
    Ok(store(session, f))
}

fn with_image(f: Frame) -> Result<Frame, String> {
    if f.image.is_none() { Err("The frame has no image".into()) } else { Ok(f) }
}

fn fit(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let mut f = with_image(required(session, p)?)?;
    f.place(Fit::from_index(choice(p, "fit", FITS, 0)?));
    session.push_history("Fit Image in Frame");
    Ok(store(session, f))
}

fn adjust(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let mut f = with_image(required(session, p)?)?;
    if let Some(s) = opt_number(p, "scale", 0.1..=100_000.0)? {
        // The center of the frame shows the same place of the image.
        let (cx, cy, k) = (f.w as f64 / 2.0, f.h as f64 / 2.0, s / 100.0 / f.scale);
        (f.x, f.y, f.scale) = (cx - (cx - f.x) * k, cy - (cy - f.y) * k, s / 100.0);
    }
    f.x = opt_number(p, "x", -1e6..=1e6)?.unwrap_or(f.x);
    f.y = opt_number(p, "y", -1e6..=1e6)?.unwrap_or(f.y);
    session.push_history("Adjust Image in Frame");
    Ok(store(session, f))
}

fn resize(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let mut f = required(session, p)?;
    let size = |key: &str, now: u32| {
        Ok::<u32, String>(match p.u32(key, 0, 0..=MAX_DIM)? {
            0 => now,
            v => v,
        })
    };
    (f.w, f.h) = (size("width", f.w)?, size("height", f.h)?);
    if p.bool("refill", true)? {
        f.place(Fit::Fill);
    }
    session.push_history("Resize Frame");
    Ok(store(session, f))
}

fn release(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let f = required(session, p)?;
    session.push_history("Release Frame");
    session.v5.layout.content.frames.retain(|o| o.layer_id != f.layer_id);
    Ok(json!({"ok": true, "id": f.layer_id, "frames": live(session).len()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::layout::testkit::*;

    /// A PNG file with 40 x 20 pixels: the left half is red, the right half is blue.
    fn sample_file() -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("rattlecraft-frame-{}-{:?}.png", std::process::id(), std::thread::current().id()));
        let image = image::RgbaImage::from_fn(40, 20, |x, _| image::Rgba(if x < 20 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }));
        image.save(&path).unwrap();
        path
    }

    #[test]
    fn fill_fit_and_center() {
        let mut s = session(100, 100);
        let path = sample_file();
        let file = path.to_string_lossy().to_string();
        let r = run_ok(&mut s, "layer.frame.new", json!({"x": 10, "y": 5, "width": 40, "height": 40, "path": file}));
        let id = r["id"].as_u64().unwrap() as u32;
        // The image has 40 x 20 pixels, so it needs the scale 2 to fill 40 x 40.
        assert_eq!((r["image"]["scale"].as_f64(), r["image"]["x"].as_f64(), r["image"]["y"].as_f64()), (Some(200.0), Some(-20.0), Some(0.0)));
        let alpha = |s: &StudioSession, x: u32, y: u32| s.doc.layers[s.doc.find_layer_index(id).unwrap()].pixels.get_pixel(x, y).a;
        assert_eq!((alpha(&s, 0, 0), alpha(&s, 39, 39)), (255, 255));
        let r = run_ok(&mut s, "layer.frame.fit", json!({"id": id, "fit": "fit"}));
        assert_eq!((r["image"]["scale"].as_f64(), r["image"]["y"].as_f64()), (Some(100.0), Some(10.0)));
        assert_eq!((alpha(&s, 20, 5), alpha(&s, 20, 10), alpha(&s, 20, 29), alpha(&s, 20, 32)), (0, 255, 255, 0));
        run_ok(&mut s, "layer.frame.adjust", json!({"id": id, "x": 7}));
        let r = run_ok(&mut s, "layer.frame.fit", json!({"id": id, "fit": "center"}));
        assert_eq!((r["image"]["scale"].as_f64(), r["image"]["x"].as_f64()), (Some(100.0), Some(0.0)));
        let r = run_ok(&mut s, "layer.frame.adjust", json!({"id": id, "scale": 50}));
        assert_eq!((r["image"]["x"].as_f64(), r["image"]["y"].as_f64()), (Some(10.0), Some(15.0)), "the center stays");
        let r = run_ok(&mut s, "layer.frame.resize", json!({"id": id, "width": 80}));
        assert_eq!((r["width"].as_u64(), r["image"]["scale"].as_f64()), (Some(80), Some(200.0)));
        // The image keeps all its pixels, and undo brings the old frame back.
        assert_eq!(s.v5.layout.content.frame(id).unwrap().image.as_ref().unwrap().w, 40);
        undo(&mut s);
        assert_eq!(s.v5.layout.content.frame(id).unwrap().w, 40);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_ellipse_cuts_the_image() {
        let mut s = session(100, 100);
        let a = add_box(&mut s, "a", IRect::new(0, 0, 60, 40), 0);
        run_ok(&mut s, "layer.frame.fromLayer", json!({"id": a, "shape": "ellipse"}));
        let px = &s.doc.layers[s.doc.find_layer_index(a).unwrap()].pixels;
        assert_eq!((px.get_pixel(0, 0).a, px.get_pixel(30, 20).a, px.get_pixel(59, 39).a), (0, 255, 0));
        let area: f64 = px.data.chunks_exact(4).map(|p| p[3] as f64 / 255.0).sum();
        assert!((area - std::f64::consts::PI * 30.0 * 20.0).abs() < 2.0, "{area}");
        assert_eq!(run_ok(&mut s, "layer.frame.list", json!({}))["frames"][0]["shape"], "ellipse");
        assert!(run_err(&mut s, "layer.frame.fromLayer", json!({"id": a})).contains("already"));
        run_ok(&mut s, "layer.frame.release", json!({"id": a}));
        assert!(run_err(&mut s, "layer.frame.fit", json!({"id": a})).contains("not a frame"));
    }

    #[test]
    fn wrong_files_and_empty_frames_give_errors() {
        let mut s = session(50, 30);
        let r = run_ok(&mut s, "layer.frame.new", json!({}));
        assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(50), Some(30)));
        assert!(r["image"].is_null());
        assert!(run_err(&mut s, "layer.frame.fit", json!({})).contains("no image"));
        assert!(run_err(&mut s, "layer.frame.place", json!({})).contains("Missing `path`"));
        let path = sample_file();
        std::fs::write(&path, b"\x89PNG\r\n\x1a\n broken").unwrap();
        assert!(run_err(&mut s, "layer.frame.place", json!({"path": path.to_string_lossy()})).contains("Cannot read the image"));
        std::fs::remove_file(&path).unwrap();
        let i = s.doc.active_layer;
        s.doc.layers[i].flags.locked_all = true;
        assert!(run_err(&mut s, "layer.frame.resize", json!({"width": 5})).contains("locked"));
        assert!(run_err(&mut s, "layer.frame.new", json!({"width": 99_999})).contains("width"));
    }

    #[test]
    fn damaged_images_in_a_project_give_errors() {
        let image = Arc::new(Surface::new(7, 5, Rgba8::new(1, 2, 3, 4)));
        let chunks = save_images(&[Frame { layer_id: 3, image: Some(image.clone()), ..Frame::default() }]);
        assert_eq!(chunks[0].name, "frame-3");
        let data = &chunks[0].data;
        assert_eq!(load_image(data).unwrap().data, image.data);
        let mut huge = data.clone();
        huge[..8].copy_from_slice(&[255; 8]);
        let mut wrong = data.clone();
        wrong[0] = 8;
        for bad in [&data[..0], &data[..5], &data[..12], &huge[..], &wrong[..]] {
            assert!(load_image(bad).is_err());
        }
    }
}
