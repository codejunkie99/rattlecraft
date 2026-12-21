//! Selections: shapes, combine modes, live wire, color range, focus area and transforms.
//!
//! The selection is a mask with 8 bits for each pixel in document coordinates
//! (`Document::selection`). All commands of this area end in [`mask::commit`]. So an empty
//! result always removes the selection, and each change is one undo step.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use serde_json::{Value, json};

use super::outline::FillRule;
use super::params::{ParamSpec, Params};
use super::{Area, AreaState, Chunk};
use crate::rt_core::doc::Document;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::{CommandSpec, StudioSession};

mod catalog;

pub mod blur;
pub mod channels;
pub mod contour;
pub mod detect;
pub mod distance;
pub mod fill;
pub mod lab;
pub mod livewire;
pub mod mask;
pub mod matting;
pub mod maxflow;
pub mod morph;
pub mod quick;
pub mod range;
pub mod refine;
pub mod regions;
pub mod shapes;
pub mod sources;
pub mod transform;
pub mod view;
pub mod wand;

pub use catalog::COMMANDS;
use mask::Combine;

#[derive(Default)]
pub struct State {
    /// The last selection that had pixels, for the command "Reselect".
    pub last: Option<Arc<Mask8>>,
    /// The regions of the image that Quick Selection used last.
    pub quick: Option<quick::Cache>,
    /// The stroke of Quick Selection that is active now.
    pub stroke: Option<Box<quick::Stroke>>,
    /// The solidity of each spot channel in percent. The key is the name of the channel.
    pub spots: BTreeMap<String, u8>,
    /// The ids of the layers that "All Layers" selected.
    pub layers: Vec<u32>,
}

/// An undo snapshot does not need the regions or an active stroke, and they are large.
impl Clone for State {
    fn clone(&self) -> Self {
        Self { last: self.last.clone(), quick: None, stroke: None, spots: self.spots.clone(), layers: self.layers.clone() }
    }
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        *self = Self::default();
    }

    fn restore_from(&mut self, snapshot: &Self) {
        // The regions have a check of their own, so they can stay.
        *self = Self { quick: self.quick.take(), ..snapshot.clone() };
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        if self.spots.is_empty() { Vec::new() } else { vec![Chunk::new(SPOTS, json!(self.spots).to_string().into_bytes())] }
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        for c in chunks.iter().filter(|c| c.name == SPOTS) {
            let spots: BTreeMap<String, u8> = serde_json::from_slice(&c.data).map_err(|e| format!("The list of spot channels is damaged: {e}"))?;
            self.spots = spots.into_iter().map(|(name, v)| (name, v.min(100))).collect();
        }
        Ok(())
    }
}

/// The name of the block with the spot channels in the project file.
const SPOTS: &str = "select.spots";

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "select"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        catalog::OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        catalog::params(id)
    }

    fn dispatch(&self, s: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        let p = &Params(params);
        match id {
            "select.info" => Ok(mask::report(&mask::current(s).map(|m| mask::stats(&m)).unwrap_or_default())),
            "select.all" => {
                let all = Mask8::new(s.doc.w, s.doc.h, 255);
                Ok(mask::commit(s, "Select All", all))
            }
            "select.deselect" => {
                let none = Mask8::new(s.doc.w, s.doc.h, 0);
                Ok(mask::commit(s, "Deselect", none))
            }
            "select.reselect" => reselect(s),
            "select.inverse" => {
                // Without a selection the command selects all pixels.
                let m = mask::current(s).unwrap_or_else(|| Mask8::new(s.doc.w, s.doc.h, 0));
                Ok(mask::commit(s, "Inverse Selection", mask::inverse(&m)))
            }
            "select.rect" => marquee(s, p, "Rectangular Marquee", shapes::rectangle),
            "select.ellipse" => marquee(s, p, "Elliptical Marquee", shapes::ellipse),
            "select.singleRow" => {
                let y = p.i32("y", 0, 0..=s.doc.h as i32 - 1)? as f64;
                let f = shapes::Frame { x0: 0.0, y0: y, x1: s.doc.w as f64, y1: y + 1.0 };
                shape(s, p, "Single Row Marquee", shapes::rectangle(s.doc.w, s.doc.h, f))
            }
            "select.singleColumn" => {
                let x = p.i32("x", 0, 0..=s.doc.w as i32 - 1)? as f64;
                let f = shapes::Frame { x0: x, y0: 0.0, x1: x + 1.0, y1: s.doc.h as f64 };
                shape(s, p, "Single Column Marquee", shapes::rectangle(s.doc.w, s.doc.h, f))
            }
            "select.lasso" => lasso(s, p, "Lasso"),
            "select.polygonalLasso" => lasso(s, p, "Polygonal Lasso"),
            "select.modify.expand" => {
                let r = p.f32("radius", 4.0, 0.0..=morph::MAX_RADIUS)?;
                modify(s, "Expand Selection", |m| morph::expand(m, r))
            }
            "select.modify.contract" => {
                let r = p.f32("radius", 4.0, 0.0..=morph::MAX_RADIUS)?;
                let bounds = p.bool("applyAtCanvasBounds", false)?;
                modify(s, "Contract Selection", |m| morph::contract(m, r, bounds))
            }
            "select.modify.feather" => {
                let r = p.f32("radius", 5.0, 0.0..=1000.0)?;
                let bounds = p.bool("applyAtCanvasBounds", false)?;
                modify(s, "Feather Selection", |m| morph::feather(m, r, bounds))
            }
            "select.modify.smooth" => {
                let r = p.f32("radius", 3.0, 0.0..=morph::MAX_RADIUS)?;
                let bounds = p.bool("applyAtCanvasBounds", false)?;
                modify(s, "Smooth Selection", |m| morph::smooth(m, r, bounds))
            }
            "select.modify.border" => {
                let w = p.f32("width", 6.0, 1.0..=400.0)?;
                let (soft, bounds) = (p.bool("soft", false)?, p.bool("applyAtCanvasBounds", false)?);
                modify(s, "Border Selection", |m| morph::border(m, w, soft, bounds))
            }
            "select.move" => {
                let limit = 32768;
                let (dx, dy) = (p.i32("dx", 0, -limit..=limit)?, p.i32("dy", 0, -limit..=limit)?);
                modify(s, "Move Selection", |m| mask::shift(m, dx as i64, dy as i64, m.w, m.h))
            }
            "select.transformSelection" => {
                let m = mask::required(s)?;
                let bounds = mask::stats(&m).bounds.unwrap_or((0, 0, m.w, m.h));
                let t = transform::from_params(p, bounds)?;
                let new = transform::transform(&m, &t)?;
                Ok(mask::commit(s, "Transform Selection", new))
            }
            "select.magicWand" => {
                let o = wand::Wand {
                    tolerance: p.u32("tolerance", 28, 0..=255)? as u8,
                    contiguous: p.bool("contiguous", true)?,
                    anti_alias: p.bool("antiAlias", true)?,
                    sample_size: range::sample_size(p)?,
                };
                let (x, y) = (p.u32("x", 0, 0..=s.doc.w - 1)?, p.u32("y", 0, 0..=s.doc.h - 1)?);
                let op = Combine::from_params(p)?;
                // Callers of the base command got the merged image.
                let img = sources::image(s, p.bool("sampleAllLayers", true)?)?;
                Ok(mask::commit_combined(s, "Magic Wand", wand::magic_wand(&img, x, y, o), op))
            }
            "select.quickSelect" => {
                let o = quick::Options {
                    mode: Combine::from_params(p)?,
                    auto_enhance: p.bool("autoEnhance", true)?,
                    sample_all_layers: p.bool("sampleAllLayers", true)?,
                };
                let radius = p.f32("radius", 15.0, 0.5..=2500.0)?;
                let limit = -32768.0..=32768.0;
                let point = (p.f32("x", 0.0, limit.clone())?, p.f32("y", 0.0, limit)?);
                let points = if p.has("points") {
                    shapes::points(p, "points", 1)?
                } else if p.has("x") && p.has("y") {
                    vec![point]
                } else {
                    return Err("Quick Selection needs `points` or `x` and `y`: the positions of the brush".into());
                };
                quick::begin(s, o)?;
                quick::extend(s, &points, radius)?;
                quick::finish(s)
            }
            "select.grow" | "select.similar" => {
                let tolerance = p.u32("tolerance", 32, 0..=255)? as u8;
                let (smooth, all) = (p.bool("antiAlias", true)?, p.bool("sampleAllLayers", true)?);
                let m = mask::required(s)?;
                let img = sources::image(s, all)?;
                Ok(if id == "select.grow" {
                    mask::commit(s, "Grow Selection", wand::grow(&img, &m, tolerance, smooth))
                } else {
                    mask::commit(s, "Similar Selection", wand::similar(&img, &m, tolerance, smooth))
                })
            }
            "select.colorRange" => {
                let op = Combine::from_params(p)?;
                let (r, m) = color_range(s, p)?;
                let mut v = mask::commit_combined(s, "Color Range", m, op);
                v["fuzziness"] = json!(r.fuzziness);
                v["invert"] = json!(r.invert);
                v["samples"] = json!({"plus": r.plus.len(), "minus": r.minus.len()});
                Ok(v)
            }
            "select.magneticLasso" => {
                let points = shapes::points(p, "points", 3)?;
                let o = livewire::Options {
                    width: p.f32("width", 10.0, 1.0..=256.0)?,
                    contrast: p.f32("contrast", 10.0, 1.0..=100.0)?,
                    frequency: p.f32("frequency", 57.0, 0.0..=100.0)?,
                };
                let img = sources::image(s, p.bool("sampleAllLayers", true)?)?;
                let mut wire = livewire::LiveWire::new(Arc::new(livewire::EdgeMap::new(&img)), o);
                points.iter().for_each(|&(x, y)| wire.move_to(x, y));
                let anchors = wire.anchors().len();
                let line = wire.close();
                let mut v = shape(s, p, "Magnetic Lasso", shapes::polygon(s.doc.w, s.doc.h, &[line.clone()], FillRule::NonZero))?;
                v["points"] = json!(line.len());
                v["anchors"] = json!(anchors);
                Ok(v)
            }
            "select.allLayers" => {
                // The background layer is not in the list, because its position is locked.
                let ids = s.doc.layers.iter().filter(|l| !l.flags.locked_position && !l.flags.locked_all).map(|l| l.id).collect();
                s.v5.select.layers = ids;
                Ok(json!({"ok": true, "layerIds": s.v5.select.layers, "count": s.v5.select.layers.len()}))
            }
            "select.deselectLayers" => {
                let n = std::mem::take(&mut s.v5.select.layers).len();
                Ok(json!({"ok": true, "layerIds": [], "removed": n}))
            }
            "select.layerTransparency" | "select.layerMask" | "select.fromChannel" | "select.luminosity" => channels::select_from(s, id, p),
            "select.fromPath" => {
                let rule = [FillRule::NonZero, FillRule::EvenOdd][mask::choice(p, "fillRule", catalog::FILL_RULES, 0)?];
                // A wrong value gives its own message, also in a document without a path.
                shape_params(p)?;
                let m = sources::path(s, p, rule)?;
                shape(s, p, "Selection from Path", m)
            }
            "select.saveSelection" => channels::save(s, p),
            "select.saveToAlpha" => channels::save_to_alpha(s, p),
            "select.loadSelection" => channels::load(s, p, "channel"),
            "select.loadFromAlpha" => channels::load(s, p, if p.has("index") { "index" } else { "channel" }),
            "select.selectAndMask" => refine::select_and_mask(s, p),
            "select.focusArea" | "select.sky" => detect::dispatch(s, id, p),
            "edit.fill" => fill::fill(s, p),
            "edit.stroke" => fill::stroke(s, p),
            _ if id.starts_with("channels.") || id.starts_with("image.") => channels::dispatch(s, id, p),
            _ => Err(format!("Unknown command: {id}")),
        }
    }
}

/// Finds the object inside of a rectangle `(x, y, w, h)` of an image. The mask has the size of
/// the image.
pub type ObjectSelector = fn(&Surface, (u32, u32, u32, u32)) -> Result<Mask8, String>;

static OBJECT_SELECTOR: OnceLock<ObjectSelector> = OnceLock::new();

/// Sets a different function that finds objects. Without a call, the graph cut of the area `ai`
/// does this work. The result is false if a function is set already.
pub fn set_object_selector(f: ObjectSelector) -> bool {
    OBJECT_SELECTOR.set(f).is_ok()
}

/// Selects the object inside of a rectangle, for the rectangle mode of the object tool.
pub fn select_object(s: &mut StudioSession, rect: (u32, u32, u32, u32), op: Combine, all_layers: bool) -> Result<Value, String> {
    let find: ObjectSelector = OBJECT_SELECTOR.get().copied().unwrap_or(super::ai::segment::object_in_rect);
    let (x, y, w, h) = rect;
    if x >= s.doc.w || y >= s.doc.h || w == 0 || h == 0 {
        return Err("The rectangle is outside of the canvas".into());
    }
    let img = sources::image(s, all_layers)?;
    let m = find(&img, (x, y, w.min(s.doc.w - x), h.min(s.doc.h - y)))?;
    Ok(mask::commit_combined(s, "Object Selection", m, op))
}

/// Calculates a Color Range mask without a change of the document. The UI uses it for the
/// preview image of the dialog.
pub fn color_range(s: &mut StudioSession, p: &Params) -> Result<(range::ColorRange, Mask8), String> {
    let img = sources::image(s, p.bool("sampleAllLayers", true)?)?;
    let r = range::ColorRange::from_params(p, &img, s.foreground)?;
    let marked = (r.preset == range::Preset::OutOfGamut).then(|| out_of_gamut(s, &img));
    let m = r.mask(&img, marked.as_ref());
    Ok((r, m))
}

/// The pixels that the gamut warning of the canvas marks.
///
/// The color area owns the test. A pixel is out of gamut if the view with the warning is
/// different from the view without the warning.
fn out_of_gamut(s: &mut StudioSession, img: &Surface) -> Mask8 {
    let old = s.gamut_warning;
    let mut view = |on: bool| {
        s.gamut_warning = on;
        super::color::apply_view(s, img.clone_surface())
    };
    let (with, without) = (view(true), view(false));
    s.gamut_warning = old;
    let data = with.data.chunks_exact(4).zip(without.data.chunks_exact(4)).map(|(a, b)| if a[..3] != b[..3] { 255 } else { 0 }).collect();
    mask::fit(&Mask8 { w: with.w, h: with.h, data }, img.w, img.h)
}

/// Reads the parameters that all shape tools have: `mode`, `feather` and `antiAlias`.
fn shape_params(p: &Params) -> Result<(Combine, f32, bool), String> {
    Ok((Combine::from_params(p)?, p.f32("feather", 0.0, 0.0..=1000.0)?, p.bool("antiAlias", true)?))
}

/// Applies the parameters that all shape tools have, and changes the selection.
fn shape(s: &mut StudioSession, p: &Params, label: &str, mut m: Mask8) -> Result<Value, String> {
    let (op, radius, anti_alias) = shape_params(p)?;
    if !anti_alias {
        m = mask::threshold(&m);
    }
    if radius > 0.0 {
        m = morph::feather(&m, radius, false);
    }
    Ok(mask::commit_combined(s, label, m, op))
}

fn marquee(s: &mut StudioSession, p: &Params, label: &str, draw: fn(u32, u32, shapes::Frame) -> Mask8) -> Result<Value, String> {
    let frame = shapes::Frame::from_params(p, s.doc.w, s.doc.h)?;
    shape(s, p, label, draw(s.doc.w, s.doc.h, frame))
}

fn lasso(s: &mut StudioSession, p: &Params, label: &str) -> Result<Value, String> {
    let points = shapes::points(p, "points", 3)?;
    let rule = [FillRule::NonZero, FillRule::EvenOdd][mask::choice(p, "fillRule", catalog::FILL_RULES, 0)?];
    shape(s, p, label, shapes::polygon(s.doc.w, s.doc.h, &[points], rule))
}

fn modify(s: &mut StudioSession, label: &str, f: impl FnOnce(&Mask8) -> Mask8) -> Result<Value, String> {
    let m = mask::required(s)?;
    let new = f(&m);
    Ok(mask::commit(s, label, new))
}

/// Selects the last selection again. This works after "Deselect" and after a command that
/// removed all pixels from the selection.
fn reselect(s: &mut StudioSession) -> Result<Value, String> {
    if mask::current(s).is_some() {
        return Err("There is a selection. Reselect works after a selection was removed.".into());
    }
    let last = s.v5.select.last.clone().ok_or("There is no earlier selection")?;
    Ok(mask::commit(s, "Reselect", mask::fit(&last, s.doc.w, s.doc.h)))
}

#[cfg(test)]
mod tests;
