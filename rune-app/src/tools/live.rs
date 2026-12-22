//! A stroke of a brush engine: the pointer gives samples, and the engine paints them at once.
//!
//! The brush, the pencil, the eraser and the mixer brush use the stylus engine. The other tools use the retouch engine.
//! A complete stroke is one undo step. A stroke that the system stops leaves the document without a change.

use rune::time::Instant;
use std::sync::Arc;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::raster::Mask8;
use rattlecraft_engine::studio_pro3::SymmetryMode;
use rattlecraft_engine::studio_pro4::PressureCurve;
use rattlecraft_engine::studio5::retouch::{brush::Sample, stroke as retouch};
use rattlecraft_engine::studio5::stylus::{
    brush::{Brush, Control, Dynamic, Tip as BrushTip},
    pen::PenSample,
    stroke as stylus,
    symmetry::{Symmetry, SymmetryMode as Axes},
};
use serde_json::{Map, Value, json};

use super::{StageInput, Tool};
use crate::app::AppState;
use crate::geometry::distance;

enum Engine {
    Stylus(stylus::Stroke),
    Retouch(retouch::Stroke),
}

pub struct Live {
    engine: Engine,
    start: Instant,
    /// The position of the tip. With smoothing it is behind the pointer. Only the retouch engine needs it.
    tip: [f32; 2],
}

/// The brush for the stylus engine: the preset of the panel, with the values of the options bar.
pub fn brush(st: &AppState, tool: Tool) -> Brush {
    let (o, tip, s) = (&st.tools.paint, st.tools.paint.tip(tool), st.session());
    let preset = st.panels.brushes.selected_name(st);
    let mut b = preset.and_then(|n| s.v5.stylus.library().get(&n).map(|b| (**b).clone())).unwrap_or_else(|| Brush::round(tip.size, tip.hardness));
    b.size = tip.size;
    if let BrushTip::Round { hardness } = &mut b.tip {
        *hardness = if tool == Tool::Pencil { 100.0 } else { tip.hardness };
    }
    (b.opacity, b.flow) = (tip.opacity, tip.flow);
    let d = s.brush_dynamics;
    b.spacing = (d.spacing_pct as f32).clamp(1.0, 1000.0);
    b.roundness = (d.roundness_pct as f32).clamp(1.0, 100.0);
    if o.pressure_size || d.size_jitter_pct > 0 || d.angle_jitter_deg > 0 {
        b.shape.enabled = true;
        b.shape.size.control = if o.pressure_size { Control::PenPressure } else { Control::Off };
        b.shape.size.minimum = b.shape.size.minimum.max(5.0);
        b.shape.size.jitter = (d.size_jitter_pct as f32).clamp(0.0, 100.0);
        b.shape.angle.jitter = (d.angle_jitter_deg as f32 / 3.6).clamp(0.0, 100.0);
    }
    if d.scatter_px > 0 {
        b.scatter.enabled = true;
        b.scatter.amount = (d.scatter_px as f32 / tip.size * 100.0).clamp(0.0, 1000.0);
        b.scatter.both_axes = true;
    }
    if o.pressure_opacity {
        b.transfer.enabled = true;
        b.transfer.opacity = Dynamic::pen(0.0);
    }
    b.mixer.enabled = tool == Tool::MixerBrush;
    b.smoothing.amount = o.smoothing;
    b
}

fn symmetry(mode: SymmetryMode) -> Symmetry {
    let (mode, count) = match mode {
        SymmetryMode::Off => (Axes::Off, 6),
        SymmetryMode::Vertical => (Axes::Vertical, 6),
        SymmetryMode::Horizontal => (Axes::Horizontal, 6),
        SymmetryMode::Dual => (Axes::Dual, 6),
        SymmetryMode::Radial6 => (Axes::Radial, 6),
        SymmetryMode::Radial8 => (Axes::Radial, 8),
    };
    Symmetry { mode, count, ..Symmetry::default() }
}

/// The command of the retouch engine for a tool, and its parameters.
fn retouch_command(st: &AppState, tool: Tool, at: [f32; 2]) -> Option<(&'static str, Value)> {
    let o = &st.tools.paint;
    let tip = o.tip(tool);
    let mut p = Map::new();
    p.insert("size".into(), json!(tip.size));
    p.insert("hardness".into(), json!(tip.hardness));
    p.insert("flow".into(), json!(tip.flow.max(1.0)));
    let control = match (o.pressure_size, o.pressure_opacity) {
        (false, false) => "none",
        (true, false) => "size",
        (false, true) => "flow",
        (true, true) => "sizeAndFlow",
    };
    p.insert("pressureControls".into(), json!(control));
    let strength = tip.opacity.max(1.0);
    let alt = st.tools.keys.press.alt;
    let source = st.tools.stamp.offset.map(|d| json!([at[0] + d[0], at[1] + d[1]]));
    let mut set = |key: &str, v: Value| {
        p.insert(key.into(), v);
    };
    let id = match tool {
        Tool::Smudge => {
            set("strength", json!(strength));
            "retouch.smudge"
        }
        // Alt changes to the opposite tool for one stroke. The tip stays the same.
        Tool::Blur | Tool::Sharpen => {
            set("strength", json!(strength));
            if (tool == Tool::Blur) != alt { "retouch.blur" } else { "retouch.sharpen" }
        }
        Tool::Dodge | Tool::Burn => {
            set("exposure", json!(strength));
            if (tool == Tool::Dodge) != alt { "retouch.dodge" } else { "retouch.burn" }
        }
        Tool::Sponge => {
            set("strength", json!(strength));
            set("mode", json!(if o.desaturate { "desaturate" } else { "saturate" }));
            "retouch.sponge"
        }
        Tool::HistoryBrush => {
            set("opacity", json!(strength));
            "retouch.historyBrush"
        }
        Tool::ArtHistory => {
            set("opacity", json!(strength));
            "retouch.artHistoryBrush"
        }
        Tool::ColorReplace => {
            set("opacity", json!(strength));
            set("tolerance", json!((o.tolerance / 2.55).clamp(1.0, 100.0)));
            "retouch.colorReplacement"
        }
        Tool::BackgroundEraser => {
            set("tolerance", json!((o.tolerance / 2.55).clamp(1.0, 100.0)));
            "retouch.backgroundEraser"
        }
        Tool::SpotHeal => "retouch.spotHealing",
        Tool::HealBrush => {
            set("source", source?);
            set("aligned", json!(false));
            "retouch.healingBrush"
        }
        Tool::CloneStamp => {
            set("opacity", json!(strength));
            set("source", source?);
            set("aligned", json!(false));
            set("sample", json!(if st.tools.stamp.all_layers { "allLayers" } else { "currentLayer" }));
            "retouch.cloneStamp"
        }
        Tool::PatternStamp => {
            set("opacity", json!(strength));
            set("pattern", json!(st.panels.library.pattern));
            "retouch.patternStamp"
        }
        _ => return None,
    };
    Some((id, Value::Object(p)))
}

/// The tools that can paint on the selection in the quick mask mode, and on a layer mask.
pub fn paints_masks(tool: Tool) -> bool {
    matches!(tool, Tool::Brush | Tool::Pencil | Tool::Eraser)
}

fn begin(st: &mut AppState, tool: Tool, e: &StageInput) -> Result<Live, String> {
    let seed = st.revision as u32;
    let engine = if matches!(tool, Tool::Brush | Tool::Pencil | Tool::Eraser | Tool::MixerBrush) {
        let brush = Arc::new(brush(st, tool));
        let on_mask = st.tools.paint.on_mask && paints_masks(tool) && st.active_layer().is_some_and(|l| l.has_mask);
        let target = if st.quick_mask && paints_masks(tool) {
            stylus::PaintTarget::Selection
        } else if on_mask {
            stylus::PaintTarget::LayerMask
        } else {
            stylus::PaintTarget::Layer
        };
        let s = st.session();
        // On a selection the brush selects, and the eraser removes.
        let (color, background) = if target == stylus::PaintTarget::Selection {
            (Rgba8::new(255, 255, 255, 255), Rgba8::new(0, 0, 0, 255))
        } else {
            (s.foreground, s.background)
        };
        let options = stylus::StrokeOptions {
            tool: match tool {
                Tool::Pencil => stylus::Tool::Pencil,
                Tool::Eraser => stylus::Tool::Eraser,
                _ => stylus::Tool::Brush,
            },
            target,
            color,
            background,
            seed,
            symmetry: symmetry(s.symmetry_mode),
            zoom: e.xf.zoom,
            live: true,
            ..stylus::StrokeOptions::default()
        };
        if target == stylus::PaintTarget::Selection && !st.session().doc.has_selection {
            let [w, h] = st.doc_size();
            st.session_mut().doc.selection = Mask8::new(w, h, 0);
        }
        Engine::Stylus(stylus::Stroke::begin(st.session_mut(), brush, options)?)
    } else {
        let (id, params) = retouch_command(st, tool, e.doc).ok_or("Set a source point first.")?;
        Engine::Retouch(retouch::Stroke::begin(st.session_mut(), id, &params)?)
    };
    Ok(Live { engine, start: e.time, tip: e.doc })
}

/// The pressure of the pen after the curve of the brush panel. A mouse has no pressure, so its lines have the same width
/// everywhere. Only if the person switches it on, the speed of the mouse gives a value.
fn pressure(st: &AppState, e: &StageInput) -> Option<f32> {
    let curve = st.session().pressure_curve;
    let on = st.tools.paint.speed_pressure && curve != PressureCurve::Off;
    let by_speed = || on.then(|| curve.factor_from_velocity(distance(e.last, e.doc) * e.xf.zoom));
    e.pen.pressure.map(|p| crate::panels::brushes::pressure(st, p)).or_else(by_speed).map(|p| p.clamp(0.0, 1.0))
}

/// Paints one sample. The result is the changed rectangle of the document: x, y, width, height.
fn add(st: &mut AppState, live: &mut Live, e: &StageInput) -> Result<[u32; 4], String> {
    let press = pressure(st, e);
    let smoothing = st.tools.paint.smoothing;
    let from = live.tip;
    let changed = match &mut live.engine {
        Engine::Stylus(s) => {
            let time = e.time.duration_since(live.start).as_secs_f64() * 1000.0;
            let sample = PenSample {
                x: e.doc[0],
                y: e.doc[1],
                pressure: press,
                tilt_x: e.pen.tilt.map(|t| t[0]),
                tilt_y: e.pen.tilt.map(|t| t[1]),
                twist: e.pen.twist.map(|t| t.rem_euclid(360.0)),
                tangential_pressure: e.pen.wheel,
                time,
                ..PenSample::default()
            };
            Some(s.add(st.session_mut(), &[sample])?)
        }
        Engine::Retouch(s) => {
            // The tip moves a part of the way to the pointer. At the end of the stroke it reaches the pointer.
            let k = if e.down() || e.up() { 1.0 } else { 1.0 - smoothing / 100.0 * 0.92 };
            let to = [from[0] + (e.doc[0] - from[0]) * k, from[1] + (e.doc[1] - from[1]) * k];
            let changed = s.add(st.session_mut(), Sample { x: to[0] as f64, y: to[1] as f64, pressure: press.unwrap_or(1.0) })?;
            live.tip = to;
            changed
        }
    };
    Ok(changed.map_or([0; 4], |r| [r.x, r.y, r.w, r.h]))
}

/// One event of a stroke. The result is false if no stroke is active.
pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) -> bool {
    // The eraser end of a pen erases with each brush.
    let tool = if e.pen.eraser && matches!(tool, Tool::Brush | Tool::Pencil | Tool::MixerBrush) { Tool::Eraser } else { tool };
    if e.down() {
        stop(st);
        let free = st.quick_mask && paints_masks(tool) || st.tools.paint.on_mask && paints_masks(tool);
        let problem = if free { None } else { super::paint::blocked(st.active_layer()).map(String::from) };
        // With Shift, a straight line comes from the end of the last stroke.
        let from = st.tools.paint.last_end.filter(|(doc, _)| st.tools.keys.press.shift && *doc == st.active).map(|(_, p)| p);
        let first = from.map_or(*e, |p| StageInput { doc: p, last: p, ..*e });
        match problem.map_or_else(|| begin(st, tool, &first), Err) {
            Ok(mut live) => {
                if from.is_some()
                    && let Err(why) = add(st, &mut live, &first)
                {
                    cancel(st, live);
                    st.tools.gesture = None;
                    st.error(why);
                    return false;
                }
                st.tools.paint.live = Some(live);
            }
            Err(why) => {
                st.tools.gesture = None;
                st.error(why);
                return false;
            }
        }
    }
    if e.cancelled {
        return stop(st);
    }
    let Some(mut live) = st.tools.paint.live.take() else { return false };
    let result = add(st, &mut live, e);
    let result = match (result, e.up()) {
        (Ok(changed), false) => {
            st.tools.paint.live = Some(live);
            // The start of a stroke can also change the size of the layer, so the first frame draws the complete document.
            if e.down() {
                st.touch()
            } else {
                st.touch_part(changed)
            }
            return true;
        }
        (Ok(_), true) => {
            st.tools.paint.last_end = Some((st.active, e.doc));
            finish(st, live)
        }
        (Err(why), _) => {
            cancel(st, live);
            Err(why)
        }
    };
    st.touch();
    if let Err(why) = result {
        st.tools.gesture = None;
        st.error(why);
        return false;
    }
    true
}

fn finish(st: &mut AppState, live: Live) -> Result<(), String> {
    match live.engine {
        Engine::Stylus(s) => s.finish(st.session_mut()).map(|_| ()),
        Engine::Retouch(s) => s.finish(st.session_mut()).map(|_| ()),
    }
}

fn cancel(st: &mut AppState, live: Live) {
    match live.engine {
        Engine::Stylus(s) => s.cancel(st.session_mut()),
        Engine::Retouch(s) => s.cancel(st.session_mut()),
    }
}

/// Stops the active stroke. The document has the same pixels as before the stroke.
pub fn stop(st: &mut AppState) -> bool {
    let Some(live) = st.tools.paint.live.take() else { return false };
    cancel(st, live);
    st.touch();
    true
}
