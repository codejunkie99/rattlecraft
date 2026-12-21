//! The commands of the pen and brush area.

use std::sync::Arc;

use serde_json::{Map as Object, Value, json};

use super::brush::{Brush, SampledTip, Tip};
use super::curve::PressureCurve;
use super::dabs::MouseRule;
use super::library::Library;
use super::pen::{PenSample, PointerType, RecordedStroke, Recording, statistics};
use super::preview::stroke_preview;
use super::stroke::{PaintTarget, StrokeOptions, StrokeReport, Tool, paint_stroke};
use super::symmetry::{MODES, Symmetry, SymmetryMode};
use super::tip::TipImage;
use super::{abr, gimp};
use crate::session::{CommandSpec, StudioSession};
use crate::studio_pro3::SymmetryMode as OldSymmetry;
use crate::studio_pro4::PressureCurve as OldCurve;
use crate::studio5::params::{ParamSpec, Params, Unit};

const fn cmd(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    cmd("paint.stroke", "Paint Stroke…", "Edit", "Paint a stroke through a list of points with any brush"),
    cmd("paint.replay", "Replay Pen Recording…", "Edit", "Paint the strokes of a pen recording again"),
    cmd("paint.record", "Record Pen Strokes", "Edit", "Start or stop the recording of the strokes"),
    cmd("paint.saveRecording", "Save Pen Recording…", "File", "Write the recorded strokes as JSON lines"),
    cmd("paint.penInfo", "Pen Telemetry…", "Window", "Show the sample rate, pressure range, latency and jitter of recorded strokes"),
    cmd("paint.symmetry", "Paint Symmetry…", "View", "Set the symmetry mode, the number of segments, the centre and the angle"),
    cmd("paint.pressureCurve", "Pen Pressure Curve…", "Edit", "Select a pressure curve or set its points"),
    cmd("paint.calibratePressure", "Calibrate Pen Pressure…", "Edit", "Make a pressure curve from the recorded strokes"),
    cmd("paint.sharpenTip", "Sharpen Brush Tip", "Edit", "Restore the original shape of a worn erodible tip"),
    cmd("brush.list", "List Brushes", "Window", "List the brush presets with their groups"),
    cmd("brush.select", "Select Brush…", "Window", "Make a brush preset the current brush"),
    cmd("brush.settings", "Brush Settings…", "Window", "Change the settings of the current brush"),
    cmd("brush.new", "New Brush Preset…", "Window", "Save the current brush as a new preset"),
    cmd("brush.define", "Define Brush Preset…", "Edit", "Make a bitmap brush from the active layer inside the selection"),
    cmd("brush.delete", "Delete Brush Preset…", "Window", "Delete a brush preset"),
    cmd("brush.rename", "Rename Brush Preset…", "Window", "Change the name of a brush preset"),
    cmd("brush.move", "Move Brush to Group…", "Window", "Move a brush preset to a group"),
    cmd("brush.newGroup", "New Brush Group…", "Window", "Add an empty group of brushes"),
    cmd("brush.renameGroup", "Rename Brush Group…", "Window", "Change the name of a group of brushes"),
    cmd("brush.deleteGroup", "Delete Brush Group…", "Window", "Delete a group with all its brushes"),
    cmd("brush.import", "Import Brushes…", "File", "Read brushes from ABR, GBR, GIH, VBR or JSON files"),
    cmd("brush.export", "Export Brushes…", "File", "Write brushes to an ABR or JSON file"),
    cmd("brush.preview", "Brush Preview…", "Window", "Write an image with a sample stroke of a brush"),
    cmd("brush.reset", "Reset Brushes", "Window", "Restore the built-in brushes"),
];

pub const OVERRIDES: &[&str] = &["view.cyclePressureCurve", "view.cycleSymmetry", "presets.exportAbr"];

const TOOLS: &[&str] = &["brush", "pencil", "eraser"];
const TARGETS: &[&str] = &["layer", "layerMask", "channel", "selection", "red", "green", "blue"];
const SYMMETRIES: &[&str] = &["off", "vertical", "horizontal", "dual", "diagonal", "circular", "spiral", "parallelLines", "radial", "mandala"];
const CURVES: &[&str] = super::curve::PRESETS;
const BRUSH: ParamSpec = ParamSpec::text("brush", "Brush", "");
const NAME: ParamSpec = ParamSpec::text("name", "Name", "");
const GROUP: ParamSpec = ParamSpec::text("group", "Group", "My Brushes");

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "paint.stroke" => {
            const P: &[ParamSpec] = &[
                ParamSpec::text("points", "Points (x,y,pressure …)", ""),
                BRUSH,
                ParamSpec::float("size", "Size", Unit::Pixels, 0.1, 5000.0, 30.0),
                ParamSpec::float("hardness", "Hardness", Unit::Percent, 0.0, 100.0, 100.0),
                ParamSpec::float("opacity", "Opacity", Unit::Percent, 0.0, 100.0, 100.0),
                ParamSpec::float("flow", "Flow", Unit::Percent, 0.0, 100.0, 100.0),
                ParamSpec::float("spacing", "Spacing", Unit::Percent, 1.0, 1000.0, 25.0),
                ParamSpec::text("mode", "Mode", "normal"),
                ParamSpec::color("color", "Color", [0, 0, 0]),
                ParamSpec::choice("tool", "Tool", TOOLS, 0),
                ParamSpec::choice("target", "Target", TARGETS, 0),
                ParamSpec::int("channel", "Alpha Channel", Unit::None, 0, 999, 0),
                ParamSpec::float("smoothing", "Smoothing", Unit::Percent, 0.0, 100.0, 0.0),
                ParamSpec::int("seed", "Seed", Unit::None, 0, i32::MAX, 1),
                ParamSpec::choice("interpolation", "Interpolation", &["curve", "linear"], 0),
                ParamSpec::choice("mousePressure", "Mouse Pressure", &["constant", "velocity"], 0),
            ];
            P
        }
        "paint.replay" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "Recording", &["jsonl", "json", "txt"], false)];
            P
        }
        "paint.record" => {
            const P: &[ParamSpec] = &[ParamSpec::choice("action", "Action", &["toggle", "start", "stop", "clear"], 0)];
            P
        }
        "paint.saveRecording" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "File", &["jsonl"], true)];
            P
        }
        "paint.penInfo" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "Recording", &["jsonl", "json", "txt"], false)];
            P
        }
        "paint.symmetry" => {
            const P: &[ParamSpec] = &[
                ParamSpec::choice("mode", "Mode", SYMMETRIES, 0),
                ParamSpec::int("count", "Segments", Unit::None, 1, 12, 6),
                ParamSpec::float("centerPercentX", "Centre X", Unit::Percent, -100.0, 200.0, 50.0),
                ParamSpec::float("centerPercentY", "Centre Y", Unit::Percent, -100.0, 200.0, 50.0),
                ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 0.0),
                ParamSpec::float("distance", "Radius or Distance", Unit::Pixels, 0.0, 100000.0, 0.0),
                ParamSpec::float("spiralScale", "Spiral Scale", Unit::Percent, 10.0, 200.0, 82.0),
            ];
            P
        }
        "paint.pressureCurve" => {
            const P: &[ParamSpec] = &[ParamSpec::choice("preset", "Curve", CURVES, 0)];
            P
        }
        "paint.calibratePressure" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "Recording", &["jsonl", "json", "txt"], false)];
            P
        }
        "paint.sharpenTip" | "brush.select" | "brush.delete" => {
            const P: &[ParamSpec] = &[BRUSH];
            P
        }
        "brush.settings" => {
            const P: &[ParamSpec] = &[
                ParamSpec::float("size", "Size", Unit::Pixels, 0.1, 5000.0, 30.0),
                ParamSpec::float("hardness", "Hardness", Unit::Percent, 0.0, 100.0, 100.0),
                ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 0.0),
                ParamSpec::float("roundness", "Roundness", Unit::Percent, 1.0, 100.0, 100.0),
                ParamSpec::float("spacing", "Spacing", Unit::Percent, 1.0, 1000.0, 25.0),
                ParamSpec::float("opacity", "Opacity", Unit::Percent, 0.0, 100.0, 100.0),
                ParamSpec::float("flow", "Flow", Unit::Percent, 0.0, 100.0, 100.0),
                ParamSpec::text("mode", "Mode", "normal"),
                ParamSpec::float("smoothing", "Smoothing", Unit::Percent, 0.0, 100.0, 0.0),
                ParamSpec::bool("noise", "Noise", false),
                ParamSpec::bool("wetEdges", "Wet Edges", false),
                ParamSpec::bool("buildUp", "Build-up", false),
                ParamSpec::bool("protectTexture", "Protect Texture", false),
            ];
            P
        }
        "brush.new" => {
            const P: &[ParamSpec] = &[NAME, GROUP];
            P
        }
        "brush.define" => {
            const P: &[ParamSpec] = &[NAME, GROUP, ParamSpec::float("spacing", "Spacing", Unit::Percent, 1.0, 1000.0, 25.0)];
            P
        }
        "brush.rename" => {
            const P: &[ParamSpec] = &[BRUSH, NAME];
            P
        }
        "brush.move" => {
            const P: &[ParamSpec] = &[BRUSH, GROUP];
            P
        }
        "brush.newGroup" | "brush.deleteGroup" => {
            const P: &[ParamSpec] = &[GROUP];
            P
        }
        "brush.renameGroup" => {
            const P: &[ParamSpec] = &[GROUP, NAME];
            P
        }
        "brush.import" => {
            const P: &[ParamSpec] =
                &[ParamSpec::file("path", "File", &["abr", "gbr", "gih", "vbr", "json"], false), ParamSpec::text("group", "Group", "")];
            P
        }
        "brush.export" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "File", &["abr", "json"], true), BRUSH, ParamSpec::text("group", "Group", "")];
            P
        }
        "presets.exportAbr" => {
            const P: &[ParamSpec] = &[ParamSpec::file("path", "File", &["abr"], true), ParamSpec::text("group", "Group", "")];
            P
        }
        "brush.preview" => {
            const P: &[ParamSpec] = &[
                BRUSH,
                ParamSpec::file("path", "File", &["png"], true),
                ParamSpec::int("width", "Width", Unit::None, 8, 4096, 320),
                ParamSpec::int("height", "Height", Unit::None, 8, 4096, 96),
            ];
            P
        }
        _ => &[],
    }
}

pub fn dispatch(session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    match id {
        "paint.stroke" => stroke(session, params),
        "paint.replay" => {
            let rec = recording(session, &p)?;
            let mut out = Vec::new();
            for (i, s) in rec.strokes.iter().enumerate() {
                let mut settings = if s.settings.is_object() { s.settings.clone() } else { json!({}) };
                // The caller can change settings of all strokes, for example the color.
                if let (Some(o), Some(extra)) = (settings.as_object_mut(), params.as_object()) {
                    o.extend(extra.iter().filter(|(k, _)| *k != "path" && *k != "points").map(|(k, v)| (k.clone(), v.clone())));
                }
                let r = paint(session, &settings, &s.samples).map_err(|e| format!("Stroke {}: {e}", i + 1))?;
                out.push(r.to_json());
            }
            Ok(json!({"strokes": out.len(), "reports": out}))
        }
        "paint.record" => {
            let st = &mut session.v5.stylus;
            st.recording_on = match p.str_or("action", "toggle")? {
                "toggle" => !st.recording_on,
                "start" => true,
                "stop" => false,
                "clear" => {
                    st.recording = Arc::default();
                    st.recording_on
                }
                a => return Err(format!("`action` must be toggle, start, stop or clear, not `{a}`")),
            };
            Ok(json!({"recording": st.recording_on, "strokes": st.recording.strokes.len()}))
        }
        "paint.saveRecording" => {
            let rec = session.v5.stylus.recording.clone();
            if rec.strokes.is_empty() {
                return Err("The recording is empty. Start it with `paint.record`.".into());
            }
            let text = rec.to_json_lines();
            let path = output(session, &p, "pen-recording.jsonl")?;
            let path = session.io.write(path, text.as_bytes())?;
            Ok(
                json!({"path": path.display().to_string(), "bytes": text.len(), "strokes": rec.strokes.len(), "samples": rec.strokes.iter().map(|s| s.samples.len()).sum::<usize>()}),
            )
        }
        "paint.penInfo" => {
            let rec = recording(session, &p)?;
            let all: Vec<PenSample> = rec.strokes.iter().flat_map(|s| s.samples.iter().copied()).collect();
            // Time and distance between two strokes are not part of the movement.
            let strokes: Vec<Value> = rec.strokes.iter().map(|s| json!(statistics(&s.samples))).collect();
            let mut total = statistics(&all);
            if rec.strokes.len() > 1 {
                let each: Vec<_> = rec.strokes.iter().map(|s| statistics(&s.samples)).collect();
                total.duration_ms = each.iter().map(|s| s.duration_ms).sum();
                total.length_px = each.iter().map(|s| s.length_px).sum();
                let intervals: usize = each.iter().map(|s| s.samples.saturating_sub(1)).sum();
                total.interval_ms = total.duration_ms / intervals.max(1) as f64;
                total.sample_rate_hz = if total.duration_ms > 0.0 { intervals as f64 * 1000.0 / total.duration_ms } else { 0.0 };
                total.mean_speed_px_s = if total.duration_ms > 0.0 { total.length_px * 1000.0 / total.duration_ms } else { 0.0 };
                total.max_interval_ms = each.iter().map(|s| s.max_interval_ms).fold(0.0, f64::max);
                total.max_speed_px_s = each.iter().map(|s| s.max_speed_px_s).fold(0.0, f64::max);
                let mean = |f: &dyn Fn(&super::pen::PenStats) -> f64| {
                    each.iter().map(|s| f(s) * s.samples as f64).sum::<f64>() / each.iter().map(|s| s.samples).sum::<usize>().max(1) as f64
                };
                total.interval_jitter_ms = mean(&|s| s.interval_jitter_ms);
                total.position_jitter_px =
                    each.iter().any(|s| s.position_jitter_px.is_some()).then(|| mean(&|s| s.position_jitter_px.unwrap_or(0.0)));
            }
            Ok(json!({"total": total, "strokes": strokes}))
        }
        "paint.symmetry" => {
            let old = session.v5.stylus.symmetry;
            let (w, h) = (session.doc.w, session.doc.h);
            let mut next = symmetry(params, old)?;
            if p.has("centerPercentX") || p.has("centerPercentY") {
                let (x, y) = (p.f32("centerPercentX", 50.0, -100.0..=200.0)?, p.f32("centerPercentY", 50.0, -100.0..=200.0)?);
                next.center = if (x, y) == (50.0, 50.0) { None } else { Some((w as f32 * x / 100.0, h as f32 * y / 100.0)) };
            }
            next.validate()?;
            set_symmetry(session, next);
            Ok(json!({"symmetry": next, "copies": next.maps(w, h).len(), "center": next.center_in(w, h), "guides": next.guides(w, h).len()}))
        }
        "paint.pressureCurve" => {
            let curve = match p.get("points") {
                Some(v) => {
                    let points: Vec<(f32, f32)> =
                        serde_json::from_value(v.clone()).map_err(|e| format!("`points` must be a list of [input, output]: {e}"))?;
                    PressureCurve::new(p.str_or("name", "custom")?, points)?
                }
                None => match p.str("preset")? {
                    Some(n) => PressureCurve::preset(n).ok_or_else(|| format!("Unknown curve `{n}`. The curves are: {}", CURVES.join(", ")))?,
                    None => (*session.v5.stylus.curve()).clone(),
                },
            };
            Ok(set_curve(session, curve))
        }
        "paint.calibratePressure" => {
            let rec = recording(session, &p)?;
            let v: Vec<f32> = rec
                .strokes
                .iter()
                .flat_map(|s| &s.samples)
                .filter(|s| !s.hover && s.pointer == PointerType::Pen)
                .filter_map(|s| s.pressure)
                .collect();
            let curve = PressureCurve::calibrate(&v)?;
            Ok(set_curve(session, curve))
        }
        "paint.sharpenTip" => {
            let st = &mut session.v5.stylus;
            let name = p.str("brush")?.filter(|s| !s.is_empty()).map_or_else(|| st.brush().name.clone(), str::to_string);
            let worn = st.wear.remove(&name).is_some();
            Ok(json!({"brush": name, "sharpened": worn}))
        }
        "brush.list" => {
            let lib = session.v5.stylus.library();
            let groups: Vec<Value> = lib
                .groups
                .iter()
                .map(|g| json!({"name": g.name, "brushes": g.brushes.iter().map(|b| json!({"name": b.name, "tip": b.tip.kind(), "size": b.size})).collect::<Vec<_>>()}))
                .collect();
            Ok(json!({"count": lib.len(), "current": session.v5.stylus.brush().name, "groups": groups}))
        }
        "brush.select" => {
            let name = p.required_str("brush")?;
            let lib = session.v5.stylus.library();
            let brush = lib.get(name).ok_or_else(|| format!("The brush `{name}` does not exist"))?.clone();
            session.v5.stylus.select(brush);
            Ok(json!({"brush": session.v5.stylus.brush().settings_json()}))
        }
        "brush.settings" => {
            let next = patched(&session.v5.stylus.brush(), params)?;
            session.v5.stylus.set_brush(Arc::new(next));
            Ok(json!({"brush": session.v5.stylus.brush().settings_json()}))
        }
        "brush.new" => {
            let mut b = (*session.v5.stylus.brush()).clone();
            if let Some(v) = p.get("settings") {
                b = patched(&b, v)?;
            }
            let name = p.str("name")?.unwrap_or("").to_string();
            add_brush(session, b, &name, p.str_or("group", "My Brushes")?)
        }
        "brush.define" => {
            let spacing = p.f32("spacing", 25.0, 1.0..=1000.0)?;
            let image = tip_from_layer(session)?;
            let b = Brush {
                size: image.side() as f32,
                spacing,
                tip: Tip::Sampled(SampledTip { images: vec![Arc::new(image)], ranks: Vec::new() }),
                ..Brush::default()
            };
            b.validate()?;
            let name = p.str("name")?.filter(|n| !n.is_empty()).unwrap_or("Sampled Brush").to_string();
            add_brush(session, b, &name, p.str_or("group", "My Brushes")?)
        }
        "brush.delete" => {
            let name = p.required_str("brush")?;
            let count = edit(session, |lib| {
                let (g, i) = lib.position(name).ok_or_else(|| format!("The brush `{name}` does not exist"))?;
                lib.groups[g].brushes.remove(i);
                Ok(lib.len())
            })?;
            Ok(json!({"deleted": name, "count": count}))
        }
        "brush.rename" => {
            let (old, new) = (p.required_str("brush")?, valid_name(p.required_str("name")?)?);
            edit(session, |lib| {
                let (g, i) = lib.position(old).ok_or_else(|| format!("The brush `{old}` does not exist"))?;
                if lib.position(&new).is_some_and(|q| q != (g, i)) {
                    return Err(format!("A brush with the name `{new}` exists"));
                }
                Arc::make_mut(&mut lib.groups[g].brushes[i]).name = new.clone();
                Ok(())
            })?;
            let st = &mut session.v5.stylus;
            if let Some(w) = st.wear.remove(old) {
                st.wear.insert(new.clone(), w);
            }
            if st.brush().name == old {
                let mut b = (*st.brush()).clone();
                b.name = new.clone();
                st.set_brush(Arc::new(b));
            }
            Ok(json!({"name": new}))
        }
        "brush.move" => {
            let (name, group) = (p.required_str("brush")?, valid_name(p.required_str("group")?)?);
            let index = p.get("index").map(|_| p.u32("index", 0, 0..=100_000)).transpose()?;
            edit(session, |lib| {
                let (g, i) = lib.position(name).ok_or_else(|| format!("The brush `{name}` does not exist"))?;
                let b = lib.groups[g].brushes.remove(i);
                let to = lib.group_mut(&group);
                let at = index.map_or(to.brushes.len(), |i| (i as usize).min(to.brushes.len()));
                to.brushes.insert(at, b);
                Ok(())
            })?;
            Ok(json!({"brush": name, "group": group}))
        }
        "brush.newGroup" => {
            let name = valid_name(p.str_or("group", "My Brushes")?)?;
            let n = edit(session, |lib| {
                if lib.groups.iter().any(|g| g.name == name) {
                    return Err(format!("The group `{name}` exists"));
                }
                lib.group_mut(&name);
                Ok(lib.groups.len())
            })?;
            Ok(json!({"group": name, "groups": n}))
        }
        "brush.renameGroup" => {
            let (old, new) = (p.required_str("group")?, valid_name(p.required_str("name")?)?);
            edit(session, |lib| {
                if old != new && lib.groups.iter().any(|g| g.name == new) {
                    return Err(format!("The group `{new}` exists"));
                }
                lib.groups.iter_mut().find(|g| g.name == old).ok_or_else(|| format!("The group `{old}` does not exist"))?.name = new.clone();
                Ok(())
            })?;
            Ok(json!({"group": new}))
        }
        "brush.deleteGroup" => {
            let name = p.required_str("group")?;
            let n = edit(session, |lib| {
                let i = lib.groups.iter().position(|g| g.name == name).ok_or_else(|| format!("The group `{name}` does not exist"))?;
                Ok(lib.groups.remove(i).brushes.len())
            })?;
            Ok(json!({"group": name, "deleted": n}))
        }
        "brush.import" => import(session, &p),
        "brush.export" => export(session, &p, "brushes.abr"),
        "presets.exportAbr" => {
            let mut v = export(session, &p, "rattlecraft.abr")?;
            v["ok"] = json!(true);
            Ok(v)
        }
        "brush.preview" => {
            let brush = find_brush(session, params)?;
            let (w, h) = (p.u32("width", 320, 8..=4096)?, p.u32("height", 96, 8..=4096)?);
            let image = stroke_preview(&brush, w, h, session.foreground, crate::rt_core::color::Rgba8::white());
            let png = crate::rt_core::format::encode_png_rgba(&image);
            let path = output(session, &p, "brush-preview.png")?;
            let path = session.io.write(path, &png)?;
            Ok(json!({"brush": brush.name, "path": path.display().to_string(), "width": image.w, "height": image.h, "bytes": png.len()}))
        }
        "brush.reset" => {
            let st = &mut session.v5.stylus;
            st.reset_library();
            Ok(json!({"count": st.library().len()}))
        }
        "view.cycleSymmetry" => {
            session.symmetry_mode = session.symmetry_mode.next();
            let old = session.v5.stylus.symmetry;
            let (mode, count) = match session.symmetry_mode {
                OldSymmetry::Off => (SymmetryMode::Off, old.count),
                OldSymmetry::Vertical => (SymmetryMode::Vertical, old.count),
                OldSymmetry::Horizontal => (SymmetryMode::Horizontal, old.count),
                OldSymmetry::Dual => (SymmetryMode::Dual, old.count),
                OldSymmetry::Radial6 => (SymmetryMode::Radial, 6),
                OldSymmetry::Radial8 => (SymmetryMode::Radial, 8),
            };
            session.v5.stylus.symmetry = Symmetry { mode, count, ..old };
            Ok(json!({"ok": true, "mode": session.symmetry_mode.label()}))
        }
        "view.cyclePressureCurve" => {
            session.pressure_curve = session.pressure_curve.next();
            let name = match session.pressure_curve {
                OldCurve::Off => "off",
                OldCurve::Soft => "soft",
                OldCurve::Linear => "linear",
                OldCurve::Firm => "firm",
            };
            if let Some(c) = PressureCurve::preset(name) {
                session.v5.stylus.set_curve(Arc::new(c));
            }
            Ok(json!({"ok": true, "mode": session.pressure_curve.label()}))
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}

fn output(session: &StudioSession, p: &Params, name: &str) -> Result<std::path::PathBuf, String> {
    Ok(match p.str("path")?.filter(|s| !s.is_empty()) {
        Some(s) => s.into(),
        None => session.io.default_output(name),
    })
}

fn valid_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 255 {
        return Err("The name must have 1 to 255 characters".into());
    }
    Ok(n.to_string())
}

/// Changes a copy of the library, so that a command that fails has no effect.
fn edit<T>(session: &mut StudioSession, f: impl FnOnce(&mut Library) -> Result<T, String>) -> Result<T, String> {
    let mut lib = (*session.v5.stylus.library()).clone();
    let out = f(&mut lib)?;
    session.v5.stylus.set_library(Arc::new(lib));
    Ok(out)
}

fn add_brush(session: &mut StudioSession, mut b: Brush, name: &str, group: &str) -> Result<Value, String> {
    let group = valid_name(group)?;
    let name = if name.trim().is_empty() { b.name.clone() } else { valid_name(name)? };
    let count = edit(session, |lib| {
        b.name = lib.free_name(&name);
        lib.group_mut(&group).brushes.push(Arc::new(b.clone()));
        Ok(lib.len())
    })?;
    let out = json!({"name": b.name, "group": group, "count": count, "brush": b.settings_json()});
    session.v5.stylus.set_brush(Arc::new(b));
    Ok(out)
}

/// Applies short names such as `hardness` and a number for `smoothing`.
fn patched(brush: &Brush, v: &Value) -> Result<Brush, String> {
    let mut o = v.as_object().cloned().unwrap_or_default();
    if let Some(h) = o.remove("hardness").filter(|h| !h.is_null()) {
        match (&brush.tip, o.get("tip")) {
            (Tip::Round { .. }, None) => {
                o.insert("tip".into(), json!({"type": "round", "hardness": h}));
            }
            (_, Some(Value::Object(t))) if t.get("type").is_none_or(|t| t == "round") => {
                let mut t = t.clone();
                t.insert("hardness".into(), h);
                o.insert("tip".into(), Value::Object(t));
            }
            _ => {}
        }
    }
    if let Some(n) = o.get("smoothing").and_then(Value::as_f64) {
        o.insert("smoothing".into(), json!({"amount": n}));
    }
    brush.patched(&Value::Object(o))
}

/// The brush of a command: a preset name, an object with settings, or the current brush.
/// Settings next to `brush`, for example `size`, change it.
fn find_brush(session: &StudioSession, params: &Value) -> Result<Brush, String> {
    let st = &session.v5.stylus;
    let by_name = |n: &str| st.library().get(n).cloned().ok_or_else(|| format!("The brush `{n}` does not exist. `brush.list` shows all brushes."));
    let mut b = match params.get("brush").filter(|v| !v.is_null()) {
        None => (*st.brush()).clone(),
        Some(Value::String(n)) if n.is_empty() => (*st.brush()).clone(),
        Some(Value::String(n)) => (*by_name(n)?).clone(),
        Some(Value::Object(o)) => {
            let mut o = o.clone();
            let base = match o.remove("preset") {
                Some(Value::String(n)) => (*by_name(&n)?).clone(),
                Some(_) => return Err("`brush.preset` must be a string".into()),
                None => Brush::default(),
            };
            patched(&base, &Value::Object(o))?
        }
        Some(_) => return Err("`brush` must be a name or an object".into()),
    };
    let mut short = Object::new();
    for k in ["size", "hardness", "opacity", "flow", "spacing", "mode", "smoothing", "angle", "roundness"] {
        if let Some(v) = params.get(k).filter(|v| !v.is_null()) {
            short.insert(k.into(), v.clone());
        }
    }
    if !short.is_empty() {
        b = patched(&b, &Value::Object(short))?;
    }
    Ok(b)
}

fn symmetry(params: &Value, old: Symmetry) -> Result<Symmetry, String> {
    let p = Params(params);
    let mut s = old;
    if let Some(m) = p.str("mode")? {
        s.mode = MODES
            .iter()
            .find(|x| x.0.eq_ignore_ascii_case(m))
            .ok_or_else(|| format!("Unknown symmetry `{m}`. The modes are: {}", SYMMETRIES.join(", ")))?
            .1;
        let (lo, hi) = s.count_range();
        if !p.has("count") {
            s.count = s.count.clamp(lo, hi);
        }
    }
    s.count = p.u32("count", s.count, 1..=12)?;
    s.angle = p.f32("angle", s.angle, -360.0..=360.0)?;
    s.distance = p.f32("distance", s.distance, 0.0..=100_000.0)?;
    s.spiral_scale = p.f32("spiralScale", s.spiral_scale, 10.0..=200.0)?;
    if let Some(v) = p.get("center") {
        s.center = Some(serde_json::from_value(v.clone()).map_err(|_| "`center` must be [x, y]".to_string())?);
    }
    match (p.has("centerX"), p.has("centerY")) {
        (true, true) => s.center = Some((p.f32("centerX", 0.0, -1.0e5..=1.0e5)?, p.f32("centerY", 0.0, -1.0e5..=1.0e5)?)),
        (false, false) => {}
        _ => return Err("`centerX` and `centerY` are necessary together".into()),
    }
    if p.bool("resetCenter", false)? {
        s.center = None;
    }
    Ok(s)
}

fn set_symmetry(session: &mut StudioSession, s: Symmetry) {
    session.v5.stylus.symmetry = s;
    // The old field shows the nearest mode that it has.
    session.symmetry_mode = match (s.mode, s.count) {
        (SymmetryMode::Off, _) => OldSymmetry::Off,
        (SymmetryMode::Horizontal, _) => OldSymmetry::Horizontal,
        (SymmetryMode::Dual, _) => OldSymmetry::Dual,
        (SymmetryMode::Radial | SymmetryMode::Mandala | SymmetryMode::Spiral, 7..) => OldSymmetry::Radial8,
        (SymmetryMode::Radial | SymmetryMode::Mandala | SymmetryMode::Spiral, _) => OldSymmetry::Radial6,
        _ => OldSymmetry::Vertical,
    };
}

fn set_curve(session: &mut StudioSession, c: PressureCurve) -> Value {
    session.pressure_curve = match c.name() {
        "off" => OldCurve::Off,
        "soft" => OldCurve::Soft,
        "firm" => OldCurve::Firm,
        _ => OldCurve::Linear,
    };
    let out = json!({"name": c.name(), "points": c.points(), "samples": (0..=10).map(|i| (c.eval(i as f32 / 10.0) * 1000.0).round() / 1000.0).collect::<Vec<_>>()});
    session.v5.stylus.set_curve(Arc::new(c));
    out
}

/// The recording in the file `path`, or the recording of this session.
fn recording(session: &StudioSession, p: &Params) -> Result<Recording, String> {
    match p.str("path")?.or(p.str("file")?).filter(|s| !s.is_empty()) {
        Some(path) => Recording::from_json_lines(&session.io.read_to_string(path)?),
        None => {
            let r = &session.v5.stylus.recording;
            if r.strokes.is_empty() {
                return Err("Missing `path`: this session has no recorded strokes".into());
            }
            Ok((**r).clone())
        }
    }
}

fn points(v: &Value) -> Result<Vec<PenSample>, String> {
    let list = match v {
        Value::String(s) if s.trim_start().starts_with('[') => {
            return points(&serde_json::from_str(s).map_err(|e| format!("Invalid `points`: {e}"))?);
        }
        Value::Array(a) => a.iter().map(PenSample::from_json).collect::<Result<Vec<_>, _>>()?,
        Value::String(s) => s
            .split([' ', ';', '\n'])
            .filter(|t| !t.is_empty())
            .map(|t| {
                let n: Vec<f64> = t.split(',').map(|x| x.trim().parse().map_err(|_| format!("Invalid point `{t}`"))).collect::<Result<_, _>>()?;
                PenSample::from_json(&json!(n))
            })
            .collect::<Result<Vec<_>, String>>()?,
        _ => return Err("`points` must be a list".into()),
    };
    if list.is_empty() {
        return Err("`points` is empty".into());
    }
    Ok(list)
}

fn stroke(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = params.get("points").filter(|v| !v.is_null() && *v != &json!("")).ok_or("Missing `points`, for example [[10, 10], [200, 80, 0.5]]")?;
    let samples = points(v)?;
    Ok(paint(session, params, &samples)?.to_json())
}

/// Paints samples with the settings of `paint.stroke`.
fn paint(session: &mut StudioSession, settings: &Value, samples: &[PenSample]) -> Result<StrokeReport, String> {
    let p = Params(settings);
    let brush = Arc::new(find_brush(session, settings)?);
    let mut samples = samples.to_vec();
    if samples.iter().all(|s| s.time == 0.0) {
        for (i, s) in samples.iter_mut().enumerate() {
            s.time = i as f64 * 8.0;
        }
    }
    let st = &session.v5.stylus;
    let tool = match p.str("tool")? {
        None => {
            if samples.first().is_some_and(|s| s.eraser) {
                Tool::Eraser
            } else {
                Tool::Brush
            }
        }
        Some("brush") => Tool::Brush,
        Some("pencil") => Tool::Pencil,
        Some("eraser") => Tool::Eraser,
        Some(t) => return Err(format!("`tool` must be brush, pencil or eraser, not `{t}`")),
    };
    let target = match p.str_or("target", "layer")? {
        "layer" => PaintTarget::Layer,
        "layerMask" => PaintTarget::LayerMask,
        "channel" => PaintTarget::Channel(p.u32("channel", 0, 0..=999)? as usize),
        "selection" => PaintTarget::Selection,
        "red" => PaintTarget::Component(0),
        "green" => PaintTarget::Component(1),
        "blue" => PaintTarget::Component(2),
        t => return Err(format!("`target` must be one of {}, not `{t}`", TARGETS.join(", "))),
    };
    let symmetry = match p.get("symmetry") {
        None => st.symmetry,
        Some(Value::String(m)) => symmetry(&json!({"mode": m}), Symmetry::default())?,
        Some(v @ Value::Object(_)) => symmetry(v, Symmetry::default())?,
        Some(_) => return Err("`symmetry` must be a mode or an object".into()),
    };
    let options = StrokeOptions {
        tool,
        target,
        color: p.color("color", session.foreground)?,
        background: p.color("background", session.background)?,
        seed: p.u32("seed", 1, 0..=u32::MAX)?,
        symmetry,
        curve: st.curve(),
        mouse: match p.str("mousePressure")? {
            None => st.mouse,
            Some("constant") => MouseRule::Constant,
            Some("velocity") => MouseRule::Velocity,
            Some(m) => return Err(format!("`mousePressure` must be constant or velocity, not `{m}`")),
        },
        zoom: p.f32("zoom", 1.0, 0.01..=64.0)?,
        linear: match p.str_or("interpolation", "curve")? {
            "curve" => false,
            "linear" => true,
            i => return Err(format!("`interpolation` must be curve or linear, not `{i}`")),
        },
        live: false,
        predict_ms: 0.0,
    };
    let current = st.brush();
    let known = st.library().get(&current.name).is_some_and(|b| **b == *current);
    let rgb = |c: crate::rt_core::color::Rgba8| json!([c.r, c.g, c.b]);
    let fixed = if st.recording_on {
        vec![
            ("brush", if known { json!(current.name) } else { json!(*current) }),
            ("color", rgb(options.color)),
            ("background", rgb(options.background)),
            ("symmetry", json!(options.symmetry)),
        ]
    } else {
        Vec::new()
    };
    let report = paint_stroke(session, brush, options, &samples)?;
    if session.v5.stylus.recording_on {
        let mut o: Object<String, Value> = settings.as_object().cloned().unwrap_or_default();
        o.remove("points");
        // The stroke must look the same when the current brush or color is different.
        for (key, value) in fixed {
            o.entry(key).or_insert(value);
        }
        session.v5.stylus.record((session.doc.w, session.doc.h), RecordedStroke { settings: Value::Object(o), samples });
    }
    Ok(report)
}

/// Coverage from the active layer: dark and opaque pixels paint. The selection limits the area.
fn tip_from_layer(session: &StudioSession) -> Result<TipImage, String> {
    let layer = session.doc.layers.get(session.active_layer_idx()).filter(|l| l.has_pixels).ok_or("The active layer has no pixels")?;
    let (doc, s) = (&session.doc, &layer.pixels);
    let (w, h) = (s.w.min(super::tip::MAX_SIDE), s.h.min(super::tip::MAX_SIDE));
    let mut data = Vec::with_capacity(w as usize * h as usize);
    for y in 0..h {
        for x in 0..w {
            let c = s.get_pixel(x, y);
            let dark = 255.0 - (0.299 * c.r as f32 + 0.587 * c.g as f32 + 0.114 * c.b as f32);
            let mut v = dark * c.a as f32 / 255.0;
            if doc.has_selection {
                let (dx, dy) = (x as i32 + layer.offset_x, y as i32 + layer.offset_y);
                let inside = dx >= 0 && dy >= 0 && (dx as u32) < doc.w && (dy as u32) < doc.h;
                v *= if inside { doc.selection.get(dx as u32, dy as u32) as f32 / 255.0 } else { 0.0 };
            }
            data.push((v + 0.5) as u8);
        }
    }
    let t = TipImage::new8(w, h, data)?.trimmed().ok_or("The area has no dark pixels for a brush")?;
    if t.side() as f32 > super::brush::MAX_SIZE {
        return Err("The area is larger than 5000 pixels".into());
    }
    Ok(t)
}

fn import(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = p.required_str("path")?;
    let bytes = session.io.read(path)?;
    let file = std::path::Path::new(path);
    let stem = file.file_stem().map_or_else(|| "Brushes".to_string(), |s| s.to_string_lossy().into_owned());
    let found = read_brushes(&bytes, &stem)?;
    let forced = p.str("group")?.filter(|g| !g.is_empty()).map(valid_name).transpose()?;
    let (mut names, warnings) = (Vec::new(), found.warnings);
    let count = edit(session, |lib| {
        for (group, mut b) in found.brushes {
            let group = forced.clone().or(group).unwrap_or_else(|| stem.clone());
            b.name = lib.free_name(&b.name);
            names.push(b.name.clone());
            lib.group_mut(&group).brushes.push(Arc::new(b));
        }
        Ok(lib.len())
    })?;
    Ok(json!({"imported": names.len(), "names": names, "count": count, "warnings": warnings}))
}

/// Brushes from a file, each with an optional group.
#[derive(Debug, Default)]
pub struct Imported {
    pub brushes: Vec<(Option<String>, Brush)>,
    pub warnings: Vec<String>,
}

/// Reads any supported brush file. A file without a readable brush gives an error.
pub fn read_brushes(bytes: &[u8], name: &str) -> Result<Imported, String> {
    if bytes.first() == Some(&b'{') {
        let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("Invalid JSON: {e}"))?;
        if v.get("rattlecraftBrushes") != Some(&json!(1)) {
            return Err("The JSON file has no brushes".into());
        }
        let mut out = Imported::default();
        for g in v["groups"].as_array().ok_or("The file has no `groups`")? {
            let group = g["name"].as_str().map(str::to_string);
            for b in g["brushes"].as_array().ok_or("A group has no `brushes`")? {
                out.brushes.push((group.clone(), Brush::from_json(b)?));
            }
        }
        if out.brushes.is_empty() {
            return Err("The file has no brushes".into());
        }
        return Ok(out);
    }
    if let Some(found) = gimp::read(bytes, name)? {
        return Ok(found);
    }
    abr::read(bytes, name)
}

fn export(session: &mut StudioSession, p: &Params, default: &str) -> Result<Value, String> {
    let lib = session.v5.stylus.library();
    let (one, group) = (p.str("brush")?.filter(|s| !s.is_empty()), p.str("group")?.filter(|s| !s.is_empty()));
    let mut list: Vec<(&str, &Arc<Brush>)> = Vec::new();
    match (one, group) {
        (Some(n), _) => list.push(("", lib.get(n).ok_or_else(|| format!("The brush `{n}` does not exist"))?)),
        (None, Some(g)) => {
            let g = lib.groups.iter().find(|x| x.name == g).ok_or_else(|| format!("The group `{g}` does not exist"))?;
            list.extend(g.brushes.iter().map(move |b| (g.name.as_str(), b)));
        }
        (None, None) => list.extend(lib.iter()),
    }
    if list.is_empty() {
        return Err("There are no brushes to export".into());
    }
    let path = output(session, p, default)?;
    let json_file = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"));
    let (bytes, warnings) = if json_file {
        let mut out = Library::default();
        for (g, b) in &list {
            out.group_mut(if g.is_empty() { "Brushes" } else { *g }).brushes.push((*b).clone());
        }
        let groups: Vec<Value> =
            out.groups.iter().map(|g| json!({"name": g.name, "brushes": g.brushes.iter().map(|b| json!(**b)).collect::<Vec<_>>()})).collect();
        (serde_json::to_vec(&json!({"rattlecraftBrushes": 1, "groups": groups})).map_err(|e| e.to_string())?, Vec::new())
    } else {
        abr::write(&list)?
    };
    let path = session.io.write(path, &bytes)?;
    Ok(json!({"path": path.display().to_string(), "bytes": bytes.len(), "brushes": list.len(), "warnings": warnings}))
}
