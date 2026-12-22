//! Liquify on a document: the session object for the UI and the command `filter.liquify`.

use std::sync::Arc;

use serde_json::{Value, json};

use super::apply::{self, SelectionMode, Target};
use super::field::{Field, from_base64, to_base64};
use super::geom::{IRect, V2};
use super::liquify::{Brush, Liquify, MaskOp, StrokeData, Tool};
use super::sampler::{Edge, Image, Rgba8Texture};
use crate::rt_core::doc::LayerKind;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// The largest error of a mesh in a file or in JSON, in pixels.
const MESH_ERROR: f32 = 1.0 / 16.0;
/// A mesh file has at most this size.
const MAX_MESH_FILE: usize = 512 << 20;

/// The sources of the freeze mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaskSource {
    /// The selected pixels.
    Selection,
    /// The value of the layer mask.
    LayerMask,
    /// The alpha value of the layer.
    Transparency,
}

/// The values of a mask source, independent of the document.
struct MaskPixels {
    rect: IRect,
    data: Vec<u8>,
}

impl MaskPixels {
    fn read(session: &StudioSession, t: &Target, source: MaskSource) -> Result<MaskPixels, String> {
        let l = &session.doc.layers[t.index];
        let of = |m: &Mask8| MaskPixels { rect: IRect::from_size(0, 0, m.w, m.h), data: m.data.clone() };
        match source {
            MaskSource::Selection if session.doc.has_selection => Ok(of(&session.doc.selection)),
            MaskSource::Selection => Err("The document has no selection for the freeze mask".into()),
            MaskSource::LayerMask if l.has_mask => Ok(of(&l.mask)),
            MaskSource::LayerMask => Err("The active layer has no layer mask for the freeze mask".into()),
            MaskSource::Transparency => Ok(MaskPixels { rect: t.rect, data: l.pixels.data.iter().skip(3).step_by(4).copied().collect() }),
        }
    }

    fn at(&self, x: i32, y: i32) -> f32 {
        if !self.rect.contains(x, y) {
            return 0.0;
        }
        let i = (y - self.rect.y0) as usize * self.rect.w() as usize + (x - self.rect.x0) as usize;
        self.data.get(i).map_or(0.0, |v| *v as f32 / 255.0)
    }
}

/// An interactive Liquify operation.
///
/// The object has its own copy of the layer. The document changes only in
/// [`LiquifySession::commit`]. To cancel, drop the object.
pub struct LiquifySession {
    target: Target,
    source: Surface,
    selection: Option<Mask8>,
    liquify: Liquify,
    preview: Image<[u8; 4]>,
}

impl LiquifySession {
    /// Starts Liquify for the active layer.
    pub fn begin(session: &StudioSession) -> Result<Self, String> {
        let target = Target::find_any(session, false, false)?;
        let liquify = Liquify::new(target.rect, target.canvas)?;
        let source = session.doc.layers[target.index].pixels.clone_surface();
        let mut s = Self {
            target,
            source,
            selection: session.doc.has_selection.then(|| session.doc.selection.clone_mask()),
            preview: Image::new(liquify.field().rect()),
            liquify,
        };
        s.update(s.preview.rect);
        Ok(s)
    }

    /// Draws a part of the preview again.
    fn update(&mut self, area: IRect) -> IRect {
        let r = self.target.rect;
        let tex = Rgba8Texture::new(&self.source, r.x0, r.y0, Edge::Transparent);
        self.liquify.field().render_into(&tex, &mut self.preview, area);
        let area = area.intersect(&self.preview.rect);
        if self.selection.is_none() && !self.target.keep_alpha {
            return area;
        }
        let width = self.preview.rect.w() as usize;
        for y in area.y0..area.y1 {
            for x in area.x0..area.x1 {
                let i = (y - self.preview.rect.y0) as usize * width + (x - self.preview.rect.x0) as usize;
                let old = if r.contains(x, y) {
                    let c = self.source.get_pixel((x - r.x0) as u32, (y - r.y0) as u32);
                    [c.r, c.g, c.b, c.a]
                } else {
                    [0; 4]
                };
                let mut p = self.preview.px[i];
                if let Some(m) = &self.selection {
                    let inside = x >= 0 && y >= 0 && (x as u32) < m.w && (y as u32) < m.h;
                    p = apply::mix(old, p, if inside { m.get(x as u32, y as u32) as f32 / 255.0 } else { 0.0 });
                }
                if self.target.keep_alpha {
                    p = if p[3] > 0 { [p[0], p[1], p[2], old[3]] } else { old };
                }
                self.preview.px[i] = p;
            }
        }
        area
    }

    /// The warped layer without the other layers. The area covers the document and the layer.
    pub fn preview(&self) -> &Image<[u8; 4]> {
        &self.preview
    }

    /// The field, the freeze mask and the undo state.
    pub fn liquify(&self) -> &Liquify {
        &self.liquify
    }

    /// Starts a stroke at a document position. Each function returns the changed area of the
    /// preview.
    pub fn begin_stroke(&mut self, tool: Tool, brush: Brush, p: V2, pressure: f32) -> IRect {
        let r = self.liquify.begin(tool, brush, p, pressure);
        self.update(r)
    }

    /// Moves the pointer.
    pub fn stroke_to(&mut self, p: V2, pressure: f32) -> IRect {
        let r = self.liquify.drag(p, pressure);
        self.update(r)
    }

    /// One time step while the pointer does not move.
    pub fn stroke_hold(&mut self) -> IRect {
        let r = self.liquify.hold();
        self.update(r)
    }

    pub fn end_stroke(&mut self) -> IRect {
        let r = self.liquify.end();
        self.update(r)
    }

    pub fn cancel_stroke(&mut self) -> IRect {
        let r = self.liquify.cancel_stroke();
        self.update(r)
    }

    pub fn undo(&mut self) -> Option<IRect> {
        let r = self.liquify.undo()?;
        Some(self.update(r))
    }

    pub fn redo(&mut self) -> Option<IRect> {
        let r = self.liquify.redo()?;
        Some(self.update(r))
    }

    /// Removes a part of the distortion. 100 percent removes all.
    pub fn reconstruct(&mut self, percent: f32) -> IRect {
        let r = self.liquify.reconstruct(percent);
        self.update(r)
    }

    pub fn restore_all(&mut self) -> IRect {
        let r = self.liquify.restore_all();
        self.update(r)
    }

    pub fn set_pin_edges(&mut self, on: bool) {
        self.liquify.set_pin_edges(on);
    }

    /// Changes the freeze mask from the selection, the layer mask or the transparency.
    pub fn freeze_from(&mut self, session: &StudioSession, source: MaskSource, op: MaskOp) -> Result<IRect, String> {
        if session.doc.layers.get(self.target.index).is_none_or(|l| l.id != self.target.id) {
            return Err("The layer does not exist".into());
        }
        let m = MaskPixels::read(session, &self.target, source)?;
        Ok(self.liquify.set_mask(op, |x, y| m.at(x, y)))
    }

    pub fn freeze_all(&mut self) -> IRect {
        self.liquify.set_mask(MaskOp::Replace, |_, _| 1.0)
    }

    pub fn thaw_all(&mut self) -> IRect {
        self.liquify.clear_mask()
    }

    pub fn invert_freeze(&mut self) -> IRect {
        self.liquify.invert_mask()
    }

    /// The freeze mask for the display. 255 is frozen.
    pub fn freeze_image(&self, region: IRect) -> Image<u8> {
        self.liquify.mask_image(region)
    }

    /// The lines of the mesh for the display, as lists of document positions.
    pub fn mesh_lines(&self, spacing: u32) -> Vec<Vec<(f32, f32)>> {
        self.liquify.field().mesh_lines(spacing)
    }

    /// The mesh in the form of a mesh file.
    pub fn mesh_bytes(&self) -> Vec<u8> {
        self.liquify.field().to_bytes(MESH_ERROR)
    }

    /// Loads a mesh file.
    pub fn load_mesh(&mut self, bytes: &[u8]) -> Result<IRect, String> {
        let r = self.liquify.load(&Field::from_bytes(bytes)?)?;
        Ok(self.update(r))
    }

    /// The parameters of `filter.liquify` that give the same result, for a recorded action.
    pub fn to_params(&self) -> Value {
        json!({"mesh": to_base64(&self.mesh_bytes())})
    }

    /// Writes the result into the document as one undo step. A smart object gets a smart filter with the mesh.
    pub fn commit(mut self, session: &mut StudioSession) -> Result<Value, String> {
        self.liquify.end();
        let now = Target::find_any(session, false, false)?;
        if now != self.target || session.doc.layers[now.index].pixels.data != self.source.data {
            return Err("The layer changed after Liquify started".into());
        }
        if session.doc.layers[now.index].kind == LayerKind::SmartObject {
            return session.dispatch("filter.liquify", &self.to_params());
        }
        write(session, &now, self.liquify.field(), true)
    }
}

fn write(session: &mut StudioSession, t: &Target, field: &Field, link_mask: bool) -> Result<Value, String> {
    let mut out = apply::apply(session, "Liquify", t, field, Edge::Transparent, SelectionMode::Blend, link_mask)?;
    out["maxDisplacement"] = json!(field.max_displacement());
    session.v5.warp.last_mesh = Some(Arc::new(field.clone()));
    Ok(out)
}

/// The command `filter.liquify`.
pub fn command(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    let strokes = p.array("strokes")?;
    if strokes.is_none() && !p.has("mesh") && !p.has("meshPath") {
        return Err("Missing `strokes`: a list of {tool, size, points}. `mesh` or `meshPath` can replace it.".into());
    }
    let strokes = StrokeData::list_from_json(strokes.unwrap_or(&[]))?;
    let reconstruct = p.f32("reconstruct", 0.0, 0.0..=100.0)?;
    let link_mask = p.bool("linkMask", true)?;
    let t = Target::find(session, false, p.bool("rasterize", false)?)?;
    let mut l = Liquify::new(t.rect, t.canvas)?.without_undo();
    l.set_pin_edges(p.bool("pinEdges", true)?);
    if let Some(field) = mesh_param(session, &p)? {
        l.load(&field)?;
    }
    let source = match p.str_or("freeze", "none")? {
        "none" => None,
        "selection" => Some(MaskSource::Selection),
        "layerMask" => Some(MaskSource::LayerMask),
        "transparency" => Some(MaskSource::Transparency),
        _ => return Err("`freeze` must be none, selection, layerMask or transparency".into()),
    };
    if let Some(source) = source {
        let m = MaskPixels::read(session, &t, source)?;
        l.set_mask(MaskOp::Replace, |x, y| m.at(x, y));
    }
    if p.bool("invertFreeze", false)? {
        l.invert_mask();
    }
    for s in &strokes {
        l.run(s)?;
    }
    if reconstruct > 0.0 {
        l.reconstruct(reconstruct);
    }
    let saved = match p.str("saveMesh")? {
        Some(path) => Some(session.io.write(path, &l.field().to_bytes(MESH_ERROR))?),
        None => None,
    };
    let mut out = write(session, &t, l.field(), link_mask)?;
    out["strokes"] = json!(strokes.len());
    if let Some(path) = saved {
        out["meshPath"] = json!(path.to_string_lossy());
    }
    Ok(out)
}

/// Reads the mesh from base64 text, from a file, or from the last Liquify command.
fn mesh_param(session: &StudioSession, p: &Params) -> Result<Option<Field>, String> {
    match p.str("mesh")? {
        Some("last") => {
            let f = session.v5.warp.last_mesh.as_ref().ok_or("No Liquify command ran before, so the mesh \"last\" does not exist")?;
            return Ok(Some(f.as_ref().clone()));
        }
        Some(text) if !text.is_empty() => return Field::from_bytes(&from_base64(text)?).map(Some),
        _ => {}
    }
    match p.str("meshPath")? {
        Some(path) => {
            let bytes = session.io.read(path)?;
            if bytes.len() > MAX_MESH_FILE {
                return Err("The mesh file is too large".into());
            }
            Field::from_bytes(&bytes).map(Some)
        }
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::super::geom::v2;
    use super::*;
    use crate::rt_core::color::{BitDepth, Rgba8};
    use crate::studio5::deep;

    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 160, 120, Rgba8::new(0, 0, 0, 255));
        for y in 0..120 {
            for x in 0..160 {
                s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new((x + 40) as u8, (y * 2) as u8, if x / 10 % 2 == 0 { 255 } else { 0 }, 255));
            }
        }
        s
    }

    fn warp_params() -> Value {
        json!({"strokes": [
            {"tool": "forwardWarp", "size": 60, "points": [[60, 60], [90, 66]]},
            {"tool": "twirlClockwise", "size": 50, "ticks": 6, "points": [[110, 50]]},
        ]})
    }

    #[test]
    fn the_command_warps_the_layer_in_one_undo_step() {
        let mut s = session();
        let before = s.doc.layers[0].pixels.data.clone();
        let out = s.dispatch("filter.liquify", &warp_params()).unwrap();
        assert_eq!((&out["w"], &out["h"], &out["strokes"]), (&json!(160), &json!(120), &json!(2)));
        assert!(out["maxDisplacement"].as_f64().unwrap() > 20.0);
        assert_ne!(s.doc.layers[0].pixels.data, before);
        // The pixel at the start of the stroke is now at its end.
        let p = s.doc.layers[0].pixels.get_pixel(90, 66);
        assert!((p.r as i32 - 100).abs() <= 3, "{p:?}");
        assert_eq!((s.past.len(), s.dirty), (1, true));
        assert!(s.undo());
        assert_eq!(s.doc.layers[0].pixels.data, before);
        // The last mesh gives the same result again.
        s.dispatch("filter.liquify", &json!({"mesh": "last", "strokes": []})).unwrap();
        let again = s.doc.layers[0].pixels.get_pixel(90, 66);
        assert_eq!(again, p);
    }

    #[test]
    fn a_smart_object_gets_a_smart_filter() {
        let mut s = session();
        s.dispatch("layer.smartObjects.convertToSmartObject", &json!({})).unwrap();
        let i = s.active_layer_idx();
        let (id, before, steps) = (s.doc.layers[i].id, s.doc.layers[i].pixels.data.clone(), s.past.len());
        let mut l = LiquifySession::begin(&s).unwrap();
        l.begin_stroke(Tool::ForwardWarp, Brush { size: 60.0, ..Brush::default() }, v2(60.0, 60.0), 1.0);
        l.stroke_to(v2(90.0, 66.0), 1.0);
        l.end_stroke();
        let (shown, rect) = (l.preview().px.clone(), l.preview().rect);
        l.commit(&mut s).unwrap();
        let layer = &s.doc.layers[i];
        assert_eq!((layer.kind, s.past.len()), (LayerKind::SmartObject, steps + 1));
        assert_eq!(s.v5.smart.objects[&id].filters.filters.len(), 1);
        assert_ne!(layer.pixels.data, before);
        // The mesh in the filter has a small rounding error, and the picture must look the same.
        let (mut sum, mut n) = (0u64, 0u64);
        for y in 5..115 {
            for x in 5..155 {
                let want = shown[((y - rect.y0) * rect.w() as i32 + x - rect.x0) as usize];
                let c = layer.pixels.get_pixel((x - layer.offset_x) as u32, (y - layer.offset_y) as u32);
                sum += want.iter().zip([c.r, c.g, c.b, c.a]).map(|(a, b)| a.abs_diff(b) as u64).sum::<u64>();
                n += 4;
            }
        }
        assert!((sum as f64) < n as f64 * 0.6, "mean difference {}", sum as f64 / n as f64);
        assert!(s.undo());
        assert_eq!(s.doc.layers[i].pixels.data, before);
    }

    #[test]
    fn errors_do_not_change_the_document() {
        let mut s = session();
        let bad = [
            json!({}),
            json!({"strokes": 5}),
            json!({"strokes": [{"tool": "x", "points": [[1, 1]]}]}),
            json!({"mesh": "last"}),
            json!({"mesh": "????"}),
            json!({"meshPath": "/does/not/exist.rcwf"}),
            json!({"strokes": [], "freeze": "selection"}),
            json!({"strokes": [], "freeze": "layerMask"}),
            json!({"strokes": [], "freeze": "what"}),
            json!({"strokes": [], "reconstruct": 200}),
        ];
        for v in &bad {
            assert!(s.dispatch("filter.liquify", v).is_err(), "{v}");
        }
        assert!(s.dispatch("filter.liquify", &json!({})).unwrap_err().contains("`strokes`"));
        s.doc.layers[0].flags.locked_pixels = true;
        assert!(s.dispatch("filter.liquify", &warp_params()).unwrap_err().contains("locked"));
        s.doc.layers[0].flags.locked_pixels = false;
        s.doc.layers[0].kind = crate::rt_core::doc::LayerKind::Text;
        assert!(s.dispatch("filter.liquify", &warp_params()).unwrap_err().contains("rasterize"));
        assert_eq!(s.past.len(), 0);
        let mut p = warp_params();
        p["rasterize"] = json!(true);
        assert_eq!(s.dispatch("filter.liquify", &p).unwrap()["rasterized"], json!(true));
        assert_eq!(s.doc.layers[0].kind, crate::rt_core::doc::LayerKind::Raster);
    }

    #[test]
    fn a_selection_limits_the_result_and_a_linked_mask_follows() {
        let mut s = session();
        s.doc.layers[0].has_mask = true;
        s.doc.layers[0].mask = Mask8::new(160, 120, 255);
        for y in 0..120 {
            for x in 0..60 {
                s.doc.layers[0].mask.set(x, y, 0);
            }
        }
        s.dispatch("select.rect", &json!({"x": 0, "y": 0, "w": 160, "h": 60})).unwrap();
        let before = s.doc.layers[0].clone_layer(1);
        let out = s.dispatch("filter.liquify", &json!({"strokes": [{"size": 80, "points": [[60, 60], [90, 60]]}]})).unwrap();
        assert_eq!(out["maskWarped"], json!(true));
        let l = &s.doc.layers[0];
        for (x, y) in [(90, 70), (80, 60), (100, 100)] {
            assert_eq!(l.pixels.get_pixel(x, y), before.pixels.get_pixel(x, y), "outside the selection");
            assert_eq!(l.mask.get(x, y), before.mask.get(x, y));
        }
        assert_ne!(l.pixels.get_pixel(85, 50), before.pixels.get_pixel(85, 50));
        // The edge of the mask moved to the right with the pixels.
        assert_eq!((before.mask.get(75, 55), l.mask.get(75, 55)), (255, 0));
        // Without the link the mask stays.
        s.undo();
        s.dispatch("filter.liquify", &json!({"linkMask": false, "strokes": [{"size": 80, "points": [[60, 60], [90, 60]]}]})).unwrap();
        assert_eq!(s.doc.layers[0].mask.data, before.mask.data);
    }

    #[test]
    fn a_small_layer_grows_only_where_the_content_goes() {
        let mut s = session();
        let l = &mut s.doc.layers[0];
        l.pixels = Surface::new(40, 30, Rgba8::new(200, 10, 20, 255));
        (l.offset_x, l.offset_y) = (50, 40);
        // A layer of a 16-bit document that has only 8-bit values and no float pixels.
        (s.bit_depth, s.doc.depth) = (BitDepth::U16, BitDepth::U16);
        assert!(s.v5.deep.layers.is_empty());
        let out = s.dispatch("filter.liquify", &json!({"strokes": [{"size": 40, "points": [[85, 55], [110, 55]]}]})).unwrap();
        let l = &s.doc.layers[0];
        // The brush reaches the rows 35 to 75, but the content moves only to the right. The
        // filter for the shear at the side of the brush gives the edge a soft row of pixels.
        let (top, bottom) = (l.offset_y, l.offset_y + l.pixels.h as i32);
        assert!(l.offset_x == 50 && (39..=40).contains(&top) && (70..=71).contains(&bottom), "{out}");
        assert!(l.pixels.w > 50 && l.pixels.w < 90, "{out}");
        for x in 0..l.pixels.w {
            for y in (0..l.pixels.h).filter(|y| !(40..70).contains(&(*y as i32 + top))) {
                assert!(l.pixels.get_pixel(x, y).a < 64, "{x} {y}");
            }
        }
        assert_eq!(l.pixels.get_pixel(105 - 50, (55 - top) as u32), Rgba8::new(200, 10, 20, 255));
        let d = deep::resolve(&s, 1).unwrap();
        assert_eq!((d.w, d.h), (l.pixels.w, l.pixels.h));
        // The new soft edge has values between the 8-bit steps.
        assert!(d.rgba.iter().any(|v| (v * 255.0 - (v * 255.0).round()).abs() > 0.1));
        // The 8-bit pixels and the deep pixels have the same shape.
        for (a, b) in l.pixels.data.chunks(4).zip(d.rgba.chunks(4)) {
            assert!((a[3] as f32 / 255.0 - b[3]).abs() < 0.01);
        }
        // With locked transparency the shape stays.
        s.undo();
        s.doc.layers[0].flags.alpha_lock = true;
        s.dispatch("filter.liquify", &json!({"strokes": [{"size": 40, "points": [[85, 55], [110, 55]]}]})).unwrap();
        let l = &s.doc.layers[0];
        assert_eq!((l.pixels.w, l.pixels.h), (40, 30));
        assert!(l.pixels.data.chunks(4).all(|p| p[3] == 255));
    }

    #[test]
    fn the_session_object_gives_the_same_result_as_a_new_render() {
        let mut s = session();
        s.dispatch("select.rect", &json!({"x": 10, "y": 10, "w": 130, "h": 90})).unwrap();
        let before = s.doc.layers[0].pixels.data.clone();
        let mut l = LiquifySession::begin(&s).unwrap();
        assert_eq!(l.preview().px.as_flattened(), &before[..]);
        let b = Brush { size: 50.0, ..Brush::default() };
        l.begin_stroke(Tool::ForwardWarp, b, v2(40.0, 40.0), 1.0);
        for i in 1..12 {
            l.stroke_to(v2(40.0 + i as f64 * 5.0, 40.0 + i as f64 * 2.5), 0.9);
        }
        l.end_stroke();
        l.begin_stroke(Tool::Bloat, b, v2(100.0, 60.0), 1.0);
        for _ in 0..5 {
            l.stroke_hold();
        }
        l.end_stroke();
        l.freeze_from(&s, MaskSource::Selection, MaskOp::Replace).unwrap();
        l.invert_freeze();
        l.reconstruct(30.0);
        let step = l.preview().px.clone();
        assert!(l.undo().is_some() && l.redo().is_some());
        assert_eq!(l.preview().px, step);
        // The parts that changed step by step are equal to a complete render.
        l.update(l.preview().rect);
        assert_eq!(l.preview().px, step);
        assert!(!l.mesh_lines(20).is_empty() && l.freeze_image(IRect::new(0, 0, 160, 120)).get(5, 5) == 255);
        let replay = l.to_params();
        assert_eq!(s.doc.layers[0].pixels.data, before, "the document does not change before the commit");
        l.commit(&mut s).unwrap();
        assert_eq!(s.doc.layers[0].pixels.data, step.as_flattened());
        assert_eq!(s.past.last().unwrap().label, "Liquify");
        // A recorded action repeats the warp with an error of less than 1/16 pixel.
        s.undo();
        s.dispatch("filter.liquify", &replay).unwrap();
        let worst = s.doc.layers[0].pixels.data.iter().zip(step.as_flattened()).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst < Some(30), "{worst:?}");
        // The object refuses a layer that changed.
        let l = LiquifySession::begin(&s).unwrap();
        s.doc.layers[0].pixels.set_pixel(0, 0, Rgba8::new(1, 2, 3, 4));
        assert!(l.commit(&mut s).is_err());
    }

    #[test]
    fn a_mesh_file_moves_a_warp_to_another_document() {
        let dir = std::env::temp_dir().join(format!("rc-warp-mesh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("netz ü.rcwf");
        let mut s = session();
        let mut p = warp_params();
        p["saveMesh"] = json!(path);
        s.dispatch("filter.liquify", &p).unwrap();
        let first = s.doc.layers[0].pixels.data.clone();
        let mut other = session();
        other.dispatch("filter.liquify", &json!({"meshPath": path})).unwrap();
        let worst = other.doc.layers[0].pixels.data.iter().zip(&first).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst < Some(30), "{worst:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
