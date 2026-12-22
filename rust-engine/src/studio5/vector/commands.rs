//! The commands of the vector area.

use std::sync::Arc;

use serde_json::{Value, json};

use super::boolean::{boolean, combine, divide, unite};
use super::geom::{Matrix, Pt, pt};
use super::layer::{Gradient, Paint, Pattern, ShapeItem, ShapeLayer, ShapeStroke, VectorMask, blur_mask};
use super::path::{AnchorKind, End, Path, PathOp, Subpath};
use super::pen;
use super::shapes::Shape;
use super::state::{NamedPath, WORK_PATH, add_shape_layer, adopt_offset, redraw, redraw_mask, shape_data, sync_in, sync_out};
use super::stroke::{Align, Cap, Join, StrokeStyle, outline, to_path};
use super::trace::{TraceOptions, contours, fit_contours, trace};
use super::{library, svg};
use crate::rt_core::color::{Rgba8, blend_rgba8};
use crate::rt_core::raster::Mask8;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::blend;
use crate::studio5::edit::edit_active;
use crate::studio5::mask_link::{self, Links};
use crate::studio5::outline::Window;
use crate::studio5::params::{ParamSpec, Params, Unit};

macro_rules! commands {
    ($($id:literal, $menu:literal, $label:literal, $text:literal, $params:expr;)*) => {
        pub const COMMANDS: &[CommandSpec] = &[$(CommandSpec { id: $id, label: $label, menu: $menu, shortcut: None, description: $text }),*];
        const NEW: &[(&str, &[ParamSpec])] = &[$(($id, $params)),*];
    };
}

const OPS: &[&str] = &["unite", "subtract", "intersect", "exclude"];
const CAPS: &[&str] = &["butt", "round", "square"];
const JOINS: &[&str] = &["miter", "round", "bevel"];
const ALIGNS: &[&str] = &["center", "inside", "outside"];
const SELECT_OPS: &[&str] = &["new", "add", "subtract", "intersect"];
const TRANSFORM: &[ParamSpec] = &[
    ParamSpec::float("dx", "Move X", Unit::Pixels, -30000.0, 30000.0, 0.0),
    ParamSpec::float("dy", "Move Y", Unit::Pixels, -30000.0, 30000.0, 0.0),
    ParamSpec::float("scaleX", "Scale X", Unit::Percent, -10000.0, 10000.0, 100.0),
    ParamSpec::float("scaleY", "Scale Y", Unit::Percent, -10000.0, 10000.0, 100.0),
    ParamSpec::float("angle", "Angle", Unit::Degrees, -360.0, 360.0, 0.0),
];
const BOX: [ParamSpec; 4] = [
    ParamSpec::float("x", "X", Unit::Pixels, -30000.0, 30000.0, 0.0),
    ParamSpec::float("y", "Y", Unit::Pixels, -30000.0, 30000.0, 0.0),
    ParamSpec::float("w", "Width", Unit::Pixels, 0.1, 30000.0, 200.0),
    ParamSpec::float("h", "Height", Unit::Pixels, 0.1, 30000.0, 150.0),
];
const STROKE: &[ParamSpec] = &[
    ParamSpec::float("width", "Width", Unit::Pixels, 0.0, 2000.0, 3.0),
    ParamSpec::choice("cap", "Caps", CAPS, 0),
    ParamSpec::choice("join", "Corners", JOINS, 0),
    ParamSpec::choice("align", "Align", ALIGNS, 0),
    ParamSpec::float("miterLimit", "Miter Limit", Unit::None, 1.0, 1000.0, 10.0),
];
const POINT: &[ParamSpec] =
    &[ParamSpec::int("subpath", "Subpath", Unit::None, 0, 100000, 0), ParamSpec::int("anchor", "Anchor", Unit::None, 0, 1000000, 0)];
const STAR: &[ParamSpec] = &[
    ParamSpec::float("cx", "Center X", Unit::Pixels, -30000.0, 30000.0, 100.0),
    ParamSpec::float("cy", "Center Y", Unit::Pixels, -30000.0, 30000.0, 100.0),
    ParamSpec::float("radius", "Radius", Unit::Pixels, 0.1, 30000.0, 80.0),
    ParamSpec::int("sides", "Sides", Unit::None, 3, 1000, 5),
    ParamSpec::float("ratio", "Star Ratio", Unit::Percent, 1.0, 100.0, 45.0),
    ParamSpec::float("cornerRadius", "Corner Radius", Unit::Pixels, 0.0, 30000.0, 0.0),
    ParamSpec::bool("smoothIndents", "Smooth Indents", false),
    ParamSpec::float("rotation", "Rotation", Unit::Degrees, -360.0, 360.0, 0.0),
];
const POLYGON: &[ParamSpec] = &[STAR[0], STAR[1], STAR[2], ParamSpec::int("sides", "Sides", Unit::None, 3, 1000, 6), STAR[5], STAR[7]];
const LINE: &[ParamSpec] = &[
    ParamSpec::float("x0", "Start X", Unit::Pixels, -30000.0, 30000.0, 20.0),
    ParamSpec::float("y0", "Start Y", Unit::Pixels, -30000.0, 30000.0, 20.0),
    ParamSpec::float("x1", "End X", Unit::Pixels, -30000.0, 30000.0, 200.0),
    ParamSpec::float("y1", "End Y", Unit::Pixels, -30000.0, 30000.0, 120.0),
    ParamSpec::float("width", "Width", Unit::Pixels, 0.1, 2000.0, 4.0),
];
const PROPERTIES: &[ParamSpec] = &[
    ParamSpec::float("density", "Density", Unit::Percent, 0.0, 100.0, 100.0),
    ParamSpec::float("feather", "Feather", Unit::Pixels, 0.0, 1000.0, 0.0),
    ParamSpec::bool("inverted", "Invert", false),
    ParamSpec::bool("enabled", "Enabled", true),
    ParamSpec::bool("linked", "Linked", true),
];
const TRACE: &[ParamSpec] = &[
    ParamSpec::int("colors", "Colors", Unit::None, 1, 64, 6),
    ParamSpec::float("detail", "Detail", Unit::Percent, 0.0, 100.0, 60.0),
    ParamSpec::float("corners", "Corners", Unit::Percent, 0.0, 100.0, 50.0),
    ParamSpec::float("noise", "Noise", Unit::Pixels, 0.0, 10000.0, 12.0),
    ParamSpec::choice("method", "Method", &["overlapping", "abutting"], 0),
    ParamSpec::bool("ignoreWhite", "Ignore White", false),
    ParamSpec::choice("output", "Output", &["layers", "svg"], 0),
];
const EXPORT: &[ParamSpec] = &[
    ParamSpec::file("path", "File", &["svg"], true),
    ParamSpec::int("precision", "Decimal Places", Unit::None, 0, 8, 3),
    ParamSpec::bool("minify", "Minify", false),
];

commands! {
    "paths.list", "Select", "List Paths", "List the paths of the document with their sizes", &[];
    "paths.info", "Select", "Path Information", "Show the length, the area, the box and the points of the active path", &[];
    "paths.set", "Select", "Set Path Data…", "Replace the active path with SVG path data or points", &[ParamSpec::text("d", "Path Data", "")];
    "paths.select", "Select", "Select Path…", "Make a path the active path", &[ParamSpec::int("index", "Index", Unit::None, 0, 100000, 0)];
    "paths.rename", "Select", "Rename Path…", "Change the name of the active path", &[ParamSpec::text("name", "Name", "")];
    "paths.save", "Select", "Save Path…", "Save the work path with a name", &[ParamSpec::text("name", "Name", "")];
    "paths.duplicate", "Select", "Duplicate Path", "Copy the active path", &[];
    "paths.reverse", "Select", "Reverse Path Direction", "Reverse the direction of all subpaths", &[];
    "paths.join", "Select", "Join Path Ends", "Join the ends of the open subpaths into one subpath", &[];
    "paths.simplify", "Select", "Simplify Path…", "Remove points that change the path less than the tolerance", &[ParamSpec::float("tolerance", "Tolerance", Unit::Pixels, 0.01, 1000.0, 1.0), ParamSpec::float("cornerAngle", "Corner Angle", Unit::Degrees, 0.0, 180.0, 20.0)];
    "paths.offset", "Select", "Offset Path…", "Make a closed path larger or smaller", &[ParamSpec::float("distance", "Distance", Unit::Pixels, -2000.0, 2000.0, 5.0), ParamSpec::choice("join", "Corners", JOINS, 0)];
    "paths.strokeToPath", "Select", "Stroke to Path…", "Change the stroke of the active path into a closed path", STROKE;
    "paths.transform", "Select", "Transform Path…", "Move, scale and turn the active path", TRANSFORM;
    "paths.mergeComponents", "Select", "Merge Path Components", "Apply the path operations and remove overlaps", &[];
    "paths.divide", "Select", "Divide Paths", "Divide all paths along their outlines into separate paths", &[];
    "paths.makeWorkPath", "Select", "Make Work Path…", "Make a path from the selection", &[ParamSpec::float("tolerance", "Tolerance", Unit::Pixels, 0.1, 20.0, 1.0)];
    "paths.clippingPath", "Select", "Clipping Path…", "Name the path that clips the document in page layout programs", &[ParamSpec::text("name", "Path Name", "")];
    "paths.addPoint", "Select", "Add Anchor Point…", "Add an anchor at the nearest point of the path without a change of its form", &[ParamSpec::float("x", "X", Unit::Pixels, -30000.0, 30000.0, 0.0), ParamSpec::float("y", "Y", Unit::Pixels, -30000.0, 30000.0, 0.0)];
    "paths.deletePoint", "Select", "Delete Anchor Point…", "Delete an anchor of the active path", POINT;
    "paths.convertPoint", "Select", "Convert Anchor Point…", "Change an anchor between corner and smooth", POINT;
    "paths.freeform", "Select", "Freeform Path…", "Make a smooth path through a list of positions", &[ParamSpec::float("tolerance", "Curve Fit", Unit::Pixels, 0.1, 50.0, 2.0), ParamSpec::bool("closed", "Closed", false)];
    "layer.vectorMask.revealAll", "Layer", "Vector Mask: Reveal All", "Add a vector mask that shows the complete layer", &[];
    "layer.vectorMask.hideAll", "Layer", "Vector Mask: Hide All", "Add a vector mask that hides the complete layer", &[];
    "layer.vectorMask.properties", "Layer", "Vector Mask Properties…", "Set density, feather, inversion and link of the vector mask", PROPERTIES;
    "layer.vectorMask.rasterize", "Layer", "Rasterize Vector Mask", "Change the vector mask into a layer mask", &[];
    "layer.vectorMask.toPath", "Layer", "Vector Mask to Path", "Copy the vector mask into the paths panel", &[];
    "layer.shape.rectangle", "Layer", "Rectangle Shape…", "Add a rectangle with separate corner radii", &[BOX[0], BOX[1], BOX[2], BOX[3], ParamSpec::float("radius", "Corner Radius", Unit::Pixels, 0.0, 30000.0, 0.0)];
    "layer.shape.ellipse", "Layer", "Ellipse Shape…", "Add an ellipse", &BOX;
    "layer.shape.triangle", "Layer", "Triangle Shape…", "Add a triangle", &[BOX[0], BOX[1], BOX[2], BOX[3], ParamSpec::float("radius", "Corner Radius", Unit::Pixels, 0.0, 30000.0, 0.0)];
    "layer.shape.polygon", "Layer", "Polygon Shape…", "Add a regular polygon", POLYGON;
    "layer.shape.star", "Layer", "Star Shape…", "Add a star", STAR;
    "layer.shape.line", "Layer", "Line Shape…", "Add a line", LINE;
    "layer.shape.arrow", "Layer", "Arrow Shape…", "Add a line with an arrowhead", LINE;
    "layer.shape.custom", "Layer", "Custom Shape…", "Add a shape of the library", &[ParamSpec::text("name", "Shape", "Heart"), BOX[0], BOX[1], BOX[2], BOX[3]];
    "layer.shape.library", "Layer", "List Custom Shapes", "List the shapes of the library by group", &[];
    "layer.shape.define", "Layer", "Define Custom Shape…", "Add the active path to the library", &[ParamSpec::text("name", "Name", "My Shape")];
    "layer.shape.fromPath", "Layer", "Shape Layer from Path", "Add a shape layer with the active path", &[];
    "layer.shape.info", "Layer", "Shape Information", "Show the parameters of the active shape layer", &[];
    "layer.shape.update", "Layer", "Edit Shape…", "Change the live parameters of the active shape layer", &[];
    "layer.shape.setFill", "Layer", "Shape Fill…", "Set the fill of the active shape layer: a color, a gradient or a pattern", &[ParamSpec::color("color", "Color", [59, 130, 246])];
    "layer.shape.setStroke", "Layer", "Shape Stroke…", "Set the stroke of the active shape layer", &[STROKE[0], ParamSpec::color("color", "Color", [0, 0, 0]), STROKE[1], STROKE[2], STROKE[3], STROKE[4]];
    "layer.shape.transform", "Layer", "Transform Shape…", "Move, scale and turn the active shape layer. Its edges stay sharp", TRANSFORM;
    "layer.shape.combine", "Layer", "Combine Shapes…", "Combine the active shape layer with the shape layers below it", &[ParamSpec::choice("op", "Operation", OPS, 0)];
    "layer.shape.convertToPath", "Layer", "Convert Shape to Path", "Change live shapes into an editable path", &[];
    "layer.shape.outlineStroke", "Layer", "Outline Stroke", "Change the stroke of the active shape layer into a filled shape", &[];
    "image.imageTrace", "Image", "Image Trace…", "Change the pixels of the active layer into shapes", TRACE;
    "file.placeSvg", "File", "Place SVG…", "Add the shapes of an SVG file as layers", &[ParamSpec::file("path", "File", &["svg"], false)];
}

pub const OVERRIDES: &[&str] = &[
    "paths.new",
    "paths.delete",
    "paths.toggleClosed",
    "paths.stroke",
    "paths.fill",
    "paths.makeSelection",
    "paths.boolean",
    "layer.vectorMask.fromPath",
    "layer.vectorMask.delete",
    "file.export.exportSvg",
];

const BASE: &[(&str, &[ParamSpec])] = &[
    ("paths.new", &[ParamSpec::text("name", "Name", "")]),
    (
        "paths.stroke",
        &[
            ParamSpec::float("radius", "Radius", Unit::Pixels, 0.1, 1000.0, 3.0),
            ParamSpec::choice("tool", "Tool", &["brush", "pencil"], 0),
            ParamSpec::float("opacity", "Opacity", Unit::Percent, 0.0, 100.0, 100.0),
        ],
    ),
    (
        "paths.fill",
        &[
            ParamSpec::float("opacity", "Opacity", Unit::Percent, 0.0, 100.0, 100.0),
            ParamSpec::float("feather", "Feather", Unit::Pixels, 0.0, 1000.0, 0.0),
            ParamSpec::text("mode", "Blend Mode", "normal"),
        ],
    ),
    (
        "paths.makeSelection",
        &[
            ParamSpec::float("feather", "Feather", Unit::Pixels, 0.0, 1000.0, 0.0),
            ParamSpec::choice("operation", "Operation", SELECT_OPS, 0),
            ParamSpec::bool("antiAlias", "Anti-alias", true),
        ],
    ),
    ("paths.boolean", &[ParamSpec::choice("op", "Operation", OPS, 0), ParamSpec::choice("output", "Output", &["selection", "path"], 0)]),
    ("file.export.exportSvg", EXPORT),
];

pub fn params(id: &str) -> &'static [ParamSpec] {
    NEW.iter().chain(BASE).find(|p| p.0 == id).map_or(&[], |p| p.1)
}

fn choice<'a>(p: &Params<'a>, key: &str, options: &[&'static str]) -> Result<&'static str, String> {
    let v = p.str_or(key, options[0])?;
    options.iter().copied().find(|o| *o == v).ok_or_else(|| format!("`{key}` must be one of: {}", options.join(", ")))
}

fn num(p: &Params, key: &str, default: f64, min: f64, max: f64) -> Result<f64, String> {
    let Some(v) = p.get(key) else { return Ok(default) };
    let n = v.as_f64().ok_or_else(|| format!("`{key}` must be a number"))?;
    if n.is_finite() && n >= min && n <= max { Ok(n) } else { Err(format!("`{key}` must be between {min} and {max}")) }
}

fn point(v: &Value, key: &str) -> Result<Pt, String> {
    let get = |a: Option<&Value>| a.and_then(Value::as_f64).filter(|n| n.is_finite() && n.abs() < 1e8);
    let xy = match v {
        Value::Array(a) if a.len() == 2 => (get(a.first()), get(a.get(1))),
        Value::Object(o) => (get(o.get("x")), get(o.get("y"))),
        _ => (None, None),
    };
    match xy {
        (Some(x), Some(y)) => Ok(pt(x, y)),
        _ => Err(format!("`{key}` must be a list of positions such as [[10, 20], [30, 40]]")),
    }
}

/// Reads a path from `d` (SVG path data) or `points`.
fn read_path(p: &Params) -> Result<Option<Path>, String> {
    if let Some(d) = p.str("d")? {
        return Path::from_svg(d).map(Some);
    }
    let Some(list) = p.array("points")? else { return Ok(None) };
    let points = list.iter().map(|v| point(v, "points")).collect::<Result<Vec<_>, _>>()?;
    if points.len() > 100_000 {
        return Err("`points` has too many positions".into());
    }
    let closed = p.bool("closed", false)?;
    Ok(Some(if points.is_empty() { Path::new() } else { Subpath::polygon(points, closed).into() }))
}

fn op_of(name: &str) -> PathOp {
    match name {
        "subtract" => PathOp::Subtract,
        "intersect" => PathOp::Intersect,
        "exclude" => PathOp::Exclude,
        _ => PathOp::Combine,
    }
}

fn join_of(name: &str) -> Join {
    match name {
        "round" => Join::Round,
        "bevel" => Join::Bevel,
        _ => Join::Miter,
    }
}

fn read_stroke(p: &Params, mut s: StrokeStyle) -> Result<StrokeStyle, String> {
    s.width = num(p, "width", s.width, 0.0, 2000.0)?;
    if p.has("cap") {
        s.cap = match choice(p, "cap", CAPS)? {
            "round" => Cap::Round,
            "square" => Cap::Square,
            _ => Cap::Butt,
        };
    }
    if p.has("join") {
        s.join = join_of(choice(p, "join", JOINS)?);
    }
    if p.has("align") {
        s.align = match choice(p, "align", ALIGNS)? {
            "inside" => Align::Inside,
            "outside" => Align::Outside,
            _ => Align::Center,
        };
    }
    s.miter_limit = num(p, "miterLimit", s.miter_limit, 1.0, 1000.0)?;
    s.dash_offset = num(p, "dashOffset", s.dash_offset, -1e6, 1e6)?;
    s.arrow_start = num(p, "arrowStart", s.arrow_start, 0.0, 100.0)?;
    s.arrow_end = num(p, "arrowEnd", s.arrow_end, 0.0, 100.0)?;
    if let Some(d) = p.array("dashes")? {
        s.dashes =
            d.iter().map(|v| v.as_f64().filter(|v| *v >= 0.0 && *v < 1e6)).collect::<Option<_>>().ok_or("`dashes` must be a list of lengths")?;
    }
    if let Some(list) = p.array("profile")? {
        let mut out =
            list.iter().map(|v| point(v, "profile").map(|q| (q.x.clamp(0.0, 1.0), q.y.clamp(0.0, 100.0)))).collect::<Result<Vec<_>, _>>()?;
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        s.profile = out;
    }
    Ok(s)
}

/// Reads `color`, `gradient` or `pattern`.
fn read_paint(session: &StudioSession, p: &Params, default: Rgba8) -> Result<Paint, String> {
    if p.str("color").is_ok_and(|c| c == Some("none")) {
        return Ok(Paint::None);
    }
    if let Some(g) = p.get("gradient") {
        let q = Params(g);
        let stops = match q.array("stops")? {
            Some(list) => list
                .iter()
                .map(|s| {
                    let s = Params(s);
                    let c = s.color("color", Rgba8::black())?;
                    Ok((num(&s, "offset", 0.0, 0.0, 1.0)?, [c.r, c.g, c.b, (c.a as f64 * num(&s, "opacity", 1.0, 0.0, 1.0)?).round() as u8]))
                })
                .collect::<Result<Vec<_>, String>>()?,
            None => {
                let name = q.str("preset")?.ok_or("`gradient` needs `stops` or `preset`")?;
                let g = session
                    .gradients
                    .iter()
                    .find(|g| g.name.eq_ignore_ascii_case(name))
                    .ok_or_else(|| format!("No gradient has the name `{name}`"))?;
                g.stops.iter().map(|s| (s.0 as f64 / 255.0, s.1)).collect()
            }
        };
        if stops.len() < 2 {
            return Err("`gradient` needs at least 2 stops".into());
        }
        let mut stops = stops;
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        return Ok(Paint::Gradient(Gradient {
            radial: choice(&q, "type", &["linear", "radial"])? == "radial",
            stops,
            angle: num(&q, "angle", 0.0, -3600.0, 3600.0)?,
            ..Default::default()
        }));
    }
    if let Some(name) = p.str("pattern")? {
        let t = session.patterns.iter().find(|t| t.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("No pattern has the name `{name}`"))?;
        let s = num(p, "patternScale", 100.0, 1.0, 10000.0)? / 100.0;
        return Ok(Paint::Pattern(Pattern { w: t.w, h: t.h, pixels: Arc::new(t.pixels.clone()), matrix: Matrix::scale(s, s) }));
    }
    let c = p.color("color", default)?;
    Ok(Paint::solid([c.r, c.g, c.b, c.a]))
}

fn read_matrix(p: &Params, center: Pt) -> Result<Matrix, String> {
    if let Some(m) = p.array("matrix")? {
        let v: Vec<f64> = m.iter().filter_map(Value::as_f64).collect();
        let m: [f64; 6] = v.try_into().map_err(|_| "`matrix` must have 6 numbers")?;
        let m = Matrix::from(m);
        return if m.inverse().is_some() { Ok(m) } else { Err("`matrix` cannot be inverted".into()) };
    }
    let (sx, sy) = (num(p, "scaleX", 100.0, -10000.0, 10000.0)? / 100.0, num(p, "scaleY", 100.0, -10000.0, 10000.0)? / 100.0);
    if sx == 0.0 || sy == 0.0 {
        return Err("The scale must not be 0".into());
    }
    // A positive angle turns counterclockwise, as in the other tools.
    let m = Matrix::scale(sx, sy).then(Matrix::rotate(-num(p, "angle", 0.0, -360.0, 360.0)?)).about(center);
    Ok(m.then(Matrix::translate(num(p, "dx", 0.0, -30000.0, 30000.0)?, num(p, "dy", 0.0, -30000.0, 30000.0)?)))
}

fn describe(p: &NamedPath) -> Value {
    let b = p.path.bounds();
    json!({
        "name": p.name, "subpaths": p.path.subpaths.len(), "anchors": p.path.anchor_count(),
        "bounds": b.map(|b| json!([b.x0, b.y0, b.w(), b.h()])),
    })
}

fn active(session: &StudioSession) -> Result<usize, String> {
    let i = session.active_path_idx;
    if i < session.v5.vector.paths.len() { Ok(i) } else { Err("No active vector path".into()) }
}

/// Replaces the active path. The change is one undo step.
fn replace(session: &mut StudioSession, label: &str, path: Path) -> Result<Value, String> {
    path.check()?;
    let i = active(session)?;
    session.push_history(label);
    session.v5.vector.paths[i].path = Arc::new(path);
    session.dirty = true;
    let mut v = describe(&session.v5.vector.paths[i]);
    v["ok"] = json!(true);
    v["index"] = json!(i);
    Ok(v)
}

fn add_path(session: &mut StudioSession, name: String, path: Path) -> usize {
    session.v5.vector.paths.push(NamedPath { name, path: Arc::new(path) });
    session.active_path_idx = session.v5.vector.paths.len() - 1;
    session.dirty = true;
    session.active_path_idx
}

fn set_work_path(session: &mut StudioSession, path: Path) -> usize {
    match session.v5.vector.paths.iter().position(|p| p.name == WORK_PATH) {
        Some(i) => {
            session.v5.vector.paths[i].path = Arc::new(path);
            session.active_path_idx = i;
            session.dirty = true;
            i
        }
        None => add_path(session, WORK_PATH.into(), path),
    }
}

fn layer_id(session: &StudioSession) -> Result<u32, String> {
    session.doc.layers.get(session.active_layer_idx()).map(|l| l.id).ok_or_else(|| "The document has no layer".into())
}

fn shape_of(session: &StudioSession) -> Result<(u32, Arc<ShapeLayer>), String> {
    let l = session.doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?;
    let s = shape_data(session, l).ok_or("The active layer is not a shape layer")?;
    if l.flags.locked_all {
        return Err("The active layer is locked".into());
    }
    Ok((l.id, s))
}

/// Changes the data of the active shape layer and draws it again.
fn change_shape(session: &mut StudioSession, label: &str, id: u32, shape: ShapeLayer) -> Result<Value, String> {
    // A drawing test before the undo step: an error must not change the document.
    shape.render(session.doc.w, session.doc.h)?;
    session.push_history(label);
    session.v5.vector.shapes.insert(id, Arc::new(shape));
    redraw(session, id)?;
    shape_info(session, id)
}

fn shape_info(session: &StudioSession, id: u32) -> Result<Value, String> {
    let layer = session.doc.layers.iter().find(|l| l.id == id);
    let s = layer.and_then(|l| shape_data(session, l)).ok_or("The active layer is not a shape layer")?;
    let path = s.path()?;
    let b = path.bounds();
    let fill = match &s.fill {
        Paint::Pattern(p) => json!({"type": "pattern", "w": p.w, "h": p.h}),
        f => json!(f),
    };
    Ok(json!({
        "ok": true, "layerId": id, "items": s.items, "fill": fill, "anchors": path.anchor_count(),
        "stroke": s.stroke.as_ref().map(|s| json!({"style": s.style, "color": s.paint.main_color()})),
        "bounds": b.map(|b| json!([b.x0, b.y0, b.w(), b.h()])),
    }))
}

/// Draws coverage with a color into the active layer.
fn paint_active(
    session: &mut StudioSession,
    label: &str,
    cover: &dyn Fn(Window) -> Vec<f32>,
    c: Rgba8,
    opacity: f64,
    mode: &str,
) -> Result<usize, String> {
    let mode = blend::from_name(mode).ok_or_else(|| format!("`mode` has the unknown blend mode `{mode}`"))?;
    let l = session.doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?;
    let (x, y) = (l.offset_x, l.offset_y);
    let count = std::cell::Cell::new(0usize);
    edit_active(session, label, |old| {
        let cov = cover(Window { x, y, w: old.w, h: old.h });
        let mut out = old.clone_surface();
        let mut n = 0;
        for (i, &v) in cov.iter().enumerate() {
            if v <= 0.0 {
                continue;
            }
            let (px, py) = (i as u32 % old.w, i as u32 / old.w);
            let a = (c.a as f32 * v).round() as u8;
            if a == 0 {
                continue;
            }
            n += 1;
            let d = old.get_pixel(px, py);
            out.set_pixel(px, py, blend_rgba8(mode, d, Rgba8::new(c.r, c.g, c.b, a), (opacity * 2.55).round() as u8, px, py));
        }
        count.set(n);
        Ok(out)
    })?;
    Ok(count.get())
}

fn soft_mask(path: &Path, w: u32, h: u32, feather: f64, smooth: bool) -> Mask8 {
    let mut m = path.mask(w, h);
    if !smooth {
        m.data.iter_mut().for_each(|v| *v = if *v > 127 { 255 } else { 0 });
    }
    if feather > 0.0 {
        blur_mask(&mut m, feather);
    }
    m
}

/// Runs a command. The old path list and the vector state have the same content before and
/// after each command. The session removes the changes of a command that fails.
pub fn dispatch(session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    sync_in(session);
    let result = run(session, id, params);
    sync_out(session);
    result
}

fn run(session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let list = session.v5.vector.shapes.keys().copied().collect::<Vec<_>>();
    for s in list {
        adopt_offset(session, s)?;
    }
    if id.starts_with("paths.") {
        paths(session, id, params)
    } else if id.starts_with("layer.vectorMask.") {
        masks(session, id, params)
    } else {
        shapes(session, id, params)
    }
}

fn paths(session: &mut StudioSession, id: &str, raw: &Value) -> Result<Value, String> {
    let p = Params(raw);
    let current = |s: &StudioSession| active(s).map(|i| s.v5.vector.paths[i].path.clone());
    match id {
        "paths.new" => {
            let name =
                p.str("name")?.filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| format!("Path {}", session.v5.vector.paths.len() + 1));
            let path = read_path(&p)?.unwrap_or_default();
            session.push_history("New Path");
            Ok(json!({"ok": true, "index": add_path(session, name, path)}))
        }
        "paths.delete" => {
            let n = session.v5.vector.paths.len();
            if n == 0 {
                return Ok(json!({"ok": true, "paths": 0}));
            }
            let i = p.u32("index", session.active_path_idx.min(n - 1) as u32, 0..=n as u32 - 1)? as usize;
            session.push_history("Delete Path");
            let old = session.v5.vector.paths.remove(i);
            if session.v5.vector.clipping_path.as_ref() == Some(&old.name) {
                session.v5.vector.clipping_path = None;
            }
            session.active_path_idx = session.active_path_idx.min(n.saturating_sub(2));
            session.dirty = true;
            Ok(json!({"ok": true, "deleted": old.name, "paths": n - 1}))
        }
        "paths.list" => Ok(json!({
            "ok": true, "active": session.active_path_idx, "clippingPath": session.v5.vector.clipping_path,
            "paths": session.v5.vector.paths.iter().map(describe).collect::<Vec<_>>(),
        })),
        "paths.info" => {
            let i = active(session)?;
            let path = current(session)?;
            let mut v = describe(&session.v5.vector.paths[i]);
            v["ok"] = json!(true);
            v["length"] = json!(path.len());
            v["area"] = json!(unite(&path)?.subpaths.iter().map(Subpath::area).sum::<f64>());
            v["d"] = json!(path.to_svg(3, false));
            v["points"] = json!(path.subpaths);
            Ok(v)
        }
        "paths.set" => {
            let path = read_path(&p)?.ok_or("Missing `d` or `points`")?;
            if session.v5.vector.paths.is_empty() {
                session.push_history("Set Path");
                return Ok(json!({"ok": true, "index": set_work_path(session, path)}));
            }
            replace(session, "Set Path", path)
        }
        "paths.select" => {
            let i = match p.str("name")? {
                Some(n) => session.v5.vector.paths.iter().position(|q| q.name == n).ok_or_else(|| format!("No path has the name `{n}`"))?,
                None => p.u32("index", 0, 0..=u32::MAX)? as usize,
            };
            if i >= session.v5.vector.paths.len() {
                return Err(format!("The document has {} paths, so index {i} does not exist", session.v5.vector.paths.len()));
            }
            session.active_path_idx = i;
            Ok(json!({"ok": true, "index": i, "name": session.v5.vector.paths[i].name}))
        }
        "paths.rename" | "paths.save" => {
            let i = active(session)?;
            let name = match p.str("name")?.filter(|n| !n.is_empty()) {
                Some(n) => n.to_string(),
                None if id == "paths.save" => format!("Path {}", session.v5.vector.paths.len()),
                None => return Err("Missing `name`".into()),
            };
            session.push_history(if id == "paths.save" { "Save Path" } else { "Rename Path" });
            let old = std::mem::replace(&mut session.v5.vector.paths[i].name, name.clone());
            if session.v5.vector.clipping_path.as_ref() == Some(&old) {
                session.v5.vector.clipping_path = Some(name.clone());
            }
            session.dirty = true;
            Ok(json!({"ok": true, "index": i, "name": name}))
        }
        "paths.duplicate" => {
            let i = active(session)?;
            let mut copy = session.v5.vector.paths[i].clone();
            copy.name = format!("{} copy", copy.name);
            session.push_history("Duplicate Path");
            Ok(json!({"ok": true, "index": add_path(session, copy.name, (*copy.path).clone())}))
        }
        "paths.toggleClosed" => {
            let Ok(path) = current(session) else { return Ok(json!({"ok": true, "closed": Value::Null})) };
            let mut path = (*path).clone();
            let close = !path.subpaths.first().is_some_and(|s| s.closed);
            for s in &mut path.subpaths {
                s.closed = close && !s.anchors.is_empty();
            }
            let mut v = replace(session, if close { "Close Path" } else { "Open Path" }, path)?;
            v["closed"] = json!(close);
            Ok(v)
        }
        "paths.reverse" => {
            let mut path = (*current(session)?).clone();
            path.reverse();
            replace(session, "Reverse Path", path)
        }
        "paths.join" => {
            let mut path = (*current(session)?).clone();
            let open = |p: &Path| (0..p.subpaths.len()).filter(|&i| !p.subpaths[i].closed && p.subpaths[i].anchors.len() > 1).collect::<Vec<_>>();
            if open(&path).is_empty() {
                return Err("The active path has no open subpath".into());
            }
            loop {
                let list = open(&path);
                let ends: Vec<(usize, End, Pt)> = list
                    .iter()
                    .flat_map(|&i| {
                        let a = &path.subpaths[i].anchors;
                        [(i, End::Start, a[0].p), (i, End::Finish, a[a.len() - 1].p)]
                    })
                    .collect();
                let pairs = ends.iter().enumerate().flat_map(|(i, a)| ends[i + 1..].iter().map(move |b| (a, b)));
                let Some((a, b)) =
                    pairs.filter(|(a, b)| list.len() == 1 || a.0 != b.0).min_by(|x, y| x.0.2.dist(x.1.2).total_cmp(&y.0.2.dist(y.1.2)))
                else {
                    break;
                };
                path.join((a.0, a.1), (b.0, b.1))?;
                if list.len() == 1 {
                    break;
                }
            }
            replace(session, "Join Path", path)
        }
        "paths.simplify" => {
            let path = current(session)?;
            let q = path.simplify(num(&p, "tolerance", 1.0, 0.01, 1000.0)?, num(&p, "cornerAngle", 20.0, 0.0, 180.0)?);
            let before = path.anchor_count();
            let mut v = replace(session, "Simplify Path", q)?;
            v["anchorsBefore"] = json!(before);
            Ok(v)
        }
        "paths.offset" => {
            let q = super::stroke::offset(&*current(session)?, num(&p, "distance", 5.0, -2000.0, 2000.0)?, join_of(choice(&p, "join", JOINS)?))?;
            replace(session, "Offset Path", q)
        }
        "paths.strokeToPath" => {
            let q = to_path(&*current(session)?, &read_stroke(&p, StrokeStyle { width: 3.0, ..Default::default() })?)?;
            replace(session, "Stroke to Path", q)
        }
        "paths.transform" => {
            let path = current(session)?;
            let m = read_matrix(&p, path.bounds().map_or(pt(0.0, 0.0), |b| b.center()))?;
            replace(session, "Transform Path", path.transform(m))
        }
        "paths.mergeComponents" => {
            let q = unite(&*current(session)?)?;
            replace(session, "Merge Path Components", q)
        }
        "paths.boolean" => {
            let n = session.v5.vector.paths.len();
            if n < 2 {
                return Err("Need at least 2 paths for boolean op".into());
            }
            let op = choice(&p, "op", OPS)?;
            let (a, b) = (p.u32("a", 0, 0..=n as u32 - 1)? as usize, p.u32("b", 1, 0..=n as u32 - 1)? as usize);
            let (first, second) = (session.v5.vector.paths[a].path.clone(), session.v5.vector.paths[b].path.clone());
            let result = boolean(&first, &second, op_of(op))?;
            let anchors = result.anchor_count();
            session.push_history("Boolean Path");
            if choice(&p, "output", &["selection", "path"])? == "path" {
                let i = add_path(session, format!("{op} {} {}", session.v5.vector.paths[a].name, session.v5.vector.paths[b].name), result);
                return Ok(json!({"ok": true, "op": op, "index": i, "anchors": anchors}));
            }
            session.doc.selection = result.mask(session.doc.w, session.doc.h);
            session.doc.has_selection = true;
            Ok(json!({"ok": true, "op": op, "anchors": anchors, "selected": session.doc.selection.count_selected()}))
        }
        "paths.divide" => {
            let list: Vec<Arc<Path>> = session.v5.vector.paths.iter().map(|p| p.path.clone()).collect();
            if list.is_empty() {
                return Err("The document has no paths".into());
            }
            let faces = divide(&list.iter().map(|p| &**p).collect::<Vec<_>>())?;
            if faces.is_empty() {
                return Err("The paths have no area".into());
            }
            session.push_history("Divide Paths");
            let info: Vec<Value> = faces.iter().map(|f| json!({"inside": f.inside, "anchors": f.path.anchor_count()})).collect();
            for (i, f) in faces.into_iter().enumerate() {
                add_path(session, format!("Face {}", i + 1), f.path);
            }
            Ok(json!({"ok": true, "faces": info}))
        }
        "paths.fill" => {
            let path = current(session)?;
            let feather = num(&p, "feather", 0.0, 0.0, 1000.0)?;
            let (c, opacity) = (p.color("color", session.foreground)?, num(&p, "opacity", 100.0, 0.0, 100.0)?);
            let mode = p.str_or("mode", "normal")?;
            if path.anchor_count() < 2 {
                return Err("The active path has no area".into());
            }
            let cover = |w: Window| {
                if feather <= 0.0 {
                    return path.coverage(Matrix::IDENTITY, w);
                }
                let m = soft_mask(&path.transform(Matrix::translate(-w.x as f64, -w.y as f64)), w.w, w.h, feather, true);
                m.data.iter().map(|&v| v as f32 / 255.0).collect()
            };
            let n = paint_active(session, "Fill Path", &cover, c, opacity, mode)?;
            Ok(json!({"ok": true, "pixels": n}))
        }
        "paths.stroke" => {
            let path = current(session)?;
            let radius = num(&p, "radius", 3.0, 0.1, 1000.0)?;
            // Old callers give a radius of a round brush. `width` is the complete width.
            let base = StrokeStyle { width: radius * 2.0, cap: Cap::Round, join: Join::Round, ..Default::default() };
            let style = read_stroke(&p, base)?;
            let pencil = choice(&p, "tool", &["brush", "pencil"])? == "pencil";
            let (c, opacity) = (p.color("color", session.foreground)?, num(&p, "opacity", 100.0, 0.0, 100.0)?);
            let band = if style.align == Align::Center { outline(&path, &style) } else { to_path(&path, &style)? };
            if band.is_empty() {
                return Err("The active path has no line to stroke".into());
            }
            let cover = |w: Window| {
                let mut v = band.coverage(Matrix::IDENTITY, w);
                if pencil {
                    v.iter_mut().for_each(|v| *v = if *v >= 0.5 { 1.0 } else { 0.0 });
                }
                v
            };
            let n = paint_active(session, "Stroke Path", &cover, c, opacity, p.str_or("mode", "normal")?)?;
            Ok(json!({"ok": true, "pixels": n, "width": style.width}))
        }
        "paths.makeSelection" => {
            let path = current(session)?;
            let (w, h) = (session.doc.w, session.doc.h);
            let new = soft_mask(&path, w, h, num(&p, "feather", 0.0, 0.0, 1000.0)?, p.bool("antiAlias", true)?);
            let op = choice(&p, "operation", SELECT_OPS)?;
            let old = session.doc.has_selection.then(|| session.doc.selection.clone_mask());
            let mut out = new;
            if let (Some(old), true) = (old, op != "new") {
                for (n, &o) in out.data.iter_mut().zip(&old.data) {
                    *n = match op {
                        "add" => o.max(*n),
                        "subtract" => o.min(255 - *n),
                        _ => o.min(*n),
                    };
                }
            } else if op == "subtract" {
                out.invert();
            }
            session.push_history("Path to Selection");
            session.doc.selection = out;
            session.doc.has_selection = true;
            Ok(json!({"ok": true, "selected": session.doc.selection.count_selected()}))
        }
        "paths.makeWorkPath" => {
            if !session.doc.has_selection {
                return Err("The document has no selection".into());
            }
            let tolerance = num(&p, "tolerance", 1.0, 0.1, 20.0)?;
            let m = &session.doc.selection;
            let (w, h) = (m.w as usize, m.h as usize);
            let list = contours(w, h, &|x, y| m.data[y * w + x] as f32 / 255.0);
            let path = fit_contours(&list, tolerance * 0.5, 45.0, 1.0);
            if path.is_empty() {
                return Err("The selection is empty".into());
            }
            session.push_history("Make Work Path");
            let i = set_work_path(session, path);
            let mut v = describe(&session.v5.vector.paths[i]);
            v["ok"] = json!(true);
            v["index"] = json!(i);
            Ok(v)
        }
        "paths.clippingPath" => {
            let name = match p.str("name")?.filter(|n| !n.is_empty()) {
                Some("none") => None,
                Some(n) => Some(n.to_string()),
                None => Some(session.v5.vector.paths[active(session)?].name.clone()),
            };
            if let Some(n) = &name {
                if n == WORK_PATH || !session.v5.vector.paths.iter().any(|q| q.name == *n) {
                    return Err(format!("No saved path has the name `{n}`"));
                }
            }
            session.push_history("Clipping Path");
            session.v5.vector.clipping_path = name.clone();
            session.dirty = true;
            Ok(json!({"ok": true, "clippingPath": name}))
        }
        "paths.addPoint" => {
            let mut path = (*current(session)?).clone();
            let at = pt(num(&p, "x", 0.0, -1e7, 1e7)?, num(&p, "y", 0.0, -1e7, 1e7)?);
            let n = path.nearest(at).ok_or("The active path has no line")?;
            let i = path.subpaths[n.subpath].insert(n.segment, n.t).ok_or("The active path has no line")?;
            let mut v = replace(session, "Add Anchor Point", path)?;
            v["subpath"] = json!(n.subpath);
            v["anchor"] = json!(i);
            v["position"] = json!(n.point);
            Ok(v)
        }
        "paths.deletePoint" | "paths.convertPoint" => {
            let mut path = (*current(session)?).clone();
            let (si, ai) = (p.u32("subpath", 0, 0..=100_000)? as usize, p.u32("anchor", 0, 0..=1_000_000)? as usize);
            let s = path.subpaths.get_mut(si).ok_or("The path has no such subpath")?;
            if id == "paths.deletePoint" {
                pen::delete_anchor(s, ai)?;
                if s.anchors.is_empty() {
                    path.subpaths.remove(si);
                }
                return replace(session, "Delete Anchor Point", path);
            }
            let kind = match p.str("kind")? {
                Some("corner") => Some(AnchorKind::Corner),
                Some("smooth") => Some(AnchorKind::Smooth),
                Some(_) => return Err("`kind` must be corner or smooth".into()),
                None => None,
            };
            let kind = pen::convert(s, ai, kind)?;
            let mut v = replace(session, "Convert Anchor Point", path)?;
            v["kind"] = json!(kind);
            Ok(v)
        }
        "paths.freeform" => {
            let list = p.array("points")?.ok_or("Missing `points`")?;
            let points = list.iter().map(|v| point(v, "points")).collect::<Result<Vec<_>, _>>()?;
            let closed = p.bool("closed", false)?;
            let s = if p.bool("curvature", false)? {
                pen::curvature(&points, &[], closed)
            } else {
                pen::freeform(&points, num(&p, "tolerance", 2.0, 0.1, 50.0)?, closed, None)
            };
            if s.anchors.len() < 2 {
                return Err("`points` needs at least 2 different positions".into());
            }
            let n = s.anchors.len();
            session.push_history("Freeform Path");
            Ok(json!({"ok": true, "index": set_work_path(session, s.into()), "anchors": n}))
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}

fn masks(session: &mut StudioSession, id: &str, raw: &Value) -> Result<Value, String> {
    let p = Params(raw);
    let lid = layer_id(session)?;
    let set = |session: &mut StudioSession, label: &str, m: Option<VectorMask>| {
        session.push_history(label);
        let links = Links { vector: m.as_ref().is_none_or(|m| m.linked), ..mask_link::of(session, lid) };
        match m {
            Some(m) => session.v5.vector.masks.insert(lid, Arc::new(m)),
            None => session.v5.vector.masks.remove(&lid),
        };
        mask_link::set(session, lid, links);
        redraw_mask(session, lid);
        json!({"ok": true, "layerId": lid, "visiblePixels": session.vector_masks.get(&lid).map(|m| m.count_selected())})
    };
    let old = session.v5.vector.masks.get(&lid).cloned();
    let need = || old.clone().ok_or("The active layer has no vector mask");
    match id {
        "layer.vectorMask.fromPath" => {
            let path = active(session).map(|i| session.v5.vector.paths[i].path.clone())?;
            Ok(set(session, "Vector Mask from Path", Some(VectorMask::new((*path).clone()))))
        }
        "layer.vectorMask.revealAll" => {
            Ok(set(session, "Vector Mask: Reveal All", Some(VectorMask { inverted: true, ..VectorMask::new(Path::new()) })))
        }
        "layer.vectorMask.hideAll" => Ok(set(session, "Vector Mask: Hide All", Some(VectorMask::new(Path::new())))),
        "layer.vectorMask.delete" => Ok(set(session, "Delete Vector Mask", None)),
        "layer.vectorMask.properties" => {
            let mut m = (*need()?).clone();
            m.density = num(&p, "density", m.density * 100.0, 0.0, 100.0)? / 100.0;
            m.feather = num(&p, "feather", m.feather, 0.0, 1000.0)?;
            m.inverted = p.bool("inverted", m.inverted)?;
            m.enabled = p.bool("enabled", m.enabled)?;
            m.linked = p.bool("linked", mask_link::of(session, lid).vector)?;
            let info = json!({"density": m.density * 100.0, "feather": m.feather, "inverted": m.inverted, "enabled": m.enabled, "linked": m.linked});
            let mut v = set(session, "Vector Mask Properties", Some(m));
            v["properties"] = info;
            Ok(v)
        }
        "layer.vectorMask.rasterize" => {
            let m = need()?.render(session.doc.w, session.doc.h);
            let v = set(session, "Rasterize Vector Mask", None);
            let i = session.active_layer_idx();
            let l = &mut session.doc.layers[i];
            if l.has_mask && l.mask.data.len() == m.data.len() {
                l.mask.data.iter_mut().zip(&m.data).for_each(|(a, &b)| *a = ((*a as u32 * b as u32 + 127) / 255) as u8);
            } else {
                l.mask = m;
            }
            l.has_mask = true;
            l.flags.mask_enabled = true;
            Ok(json!({"ok": true, "layerId": v["layerId"], "maskPixels": l.mask.count_selected()}))
        }
        "layer.vectorMask.toPath" => {
            let m = need()?;
            session.push_history("Vector Mask to Path");
            let name = format!("Vector Mask {lid}");
            Ok(json!({"ok": true, "index": add_path(session, name, m.path.clone())}))
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}

/// Reads the parameters of a new shape, or changes the parameters of an existing shape.
fn read_shape(kind: &str, p: &Params, old: Option<&Shape>) -> Result<Shape, String> {
    let old = old.map(|s| serde_json::to_value(s).unwrap_or_default()).unwrap_or_default();
    let prior = |key: &str, default: f64| old.get(key).and_then(Value::as_f64).unwrap_or(default);
    let n = |key: &str, default: f64| num(p, key, prior(key, default), -1e6, 1e6);
    let size = |key: &str, default: f64| num(p, key, prior(key, default), 0.0, 1e6);
    Ok(match kind {
        "rectangle" => {
            let mut radii: [f64; 4] = old.get("radii").and_then(|r| serde_json::from_value(r.clone()).ok()).unwrap_or([0.0; 4]);
            if p.has("radius") {
                radii = [num(p, "radius", 0.0, 0.0, 30000.0)?; 4];
            }
            if let Some(r) = p.array("radii")? {
                let v: Vec<f64> = r.iter().filter_map(Value::as_f64).filter(|v| (0.0..=30000.0).contains(v)).collect();
                radii = v.try_into().map_err(|_| "`radii` must have 4 radii: top left, top right, bottom right, bottom left")?;
            }
            Shape::Rectangle { x: n("x", 0.0)?, y: n("y", 0.0)?, w: size("w", 200.0)?, h: size("h", 150.0)?, radii }
        }
        "ellipse" => Shape::Ellipse { x: n("x", 0.0)?, y: n("y", 0.0)?, w: size("w", 200.0)?, h: size("h", 150.0)? },
        "triangle" => Shape::Triangle { x: n("x", 0.0)?, y: n("y", 0.0)?, w: size("w", 200.0)?, h: size("h", 150.0)?, radius: size("radius", 0.0)? },
        "polygon" | "star" => Shape::Polygon {
            cx: n("cx", 100.0)?,
            cy: n("cy", 100.0)?,
            radius: size("radius", 80.0)?,
            sides: p.u32("sides", prior("sides", if kind == "star" { 5.0 } else { 6.0 }) as u32, 3..=1000)?,
            rotation: n("rotation", 0.0)?,
            ratio: num(p, "ratio", prior("ratio", if kind == "star" { 0.45 } else { 1.0 }) * 100.0, 1.0, 100.0)? / 100.0,
            corner_radius: size("cornerRadius", 0.0)?,
            smooth_indents: p.bool("smoothIndents", old.get("smoothIndents").and_then(Value::as_bool).unwrap_or(false))?,
        },
        "line" | "arrow" => Shape::Line {
            x0: n("x0", 20.0)?,
            y0: n("y0", 20.0)?,
            x1: n("x1", 200.0)?,
            y1: n("y1", 120.0)?,
            width: size("width", 4.0)?,
            arrow_start: num(p, "arrowStart", prior("arrowStart", 0.0), 0.0, 100.0)?,
            arrow_end: num(p, "arrowEnd", prior("arrowEnd", if kind == "arrow" { 5.0 } else { 0.0 }), 0.0, 100.0)?,
        },
        "custom" => {
            let name = p.str("name")?.or(old.get("name").and_then(Value::as_str)).unwrap_or("Heart").to_string();
            Shape::Custom { name, x: n("x", 0.0)?, y: n("y", 0.0)?, w: size("w", 200.0)?, h: size("h", 200.0)? }
        }
        _ => {
            Shape::Path { path: read_path(p)?.or_else(|| old.get("path").and_then(|v| serde_json::from_value(v.clone()).ok())).ok_or("Missing `d`")? }
        }
    })
}

fn shapes(session: &mut StudioSession, id: &str, raw: &Value) -> Result<Value, String> {
    let p = Params(raw);
    match id {
        "layer.shape.rectangle"
        | "layer.shape.ellipse"
        | "layer.shape.triangle"
        | "layer.shape.polygon"
        | "layer.shape.star"
        | "layer.shape.line"
        | "layer.shape.arrow"
        | "layer.shape.custom"
        | "layer.shape.fromPath" => {
            let kind = &id["layer.shape.".len()..];
            let mut shape = match kind {
                "fromPath" => Shape::Path { path: (*session.v5.vector.paths[active(session)?].path).clone() },
                _ => read_shape(kind, &p, None)?,
            };
            let own = match &shape {
                Shape::Custom { name, x, y, w, h } => {
                    session.v5.vector.own_shapes.iter().find(|s| s.name.eq_ignore_ascii_case(name)).map(|s| (s.path.clone(), *x, *y, *w, *h))
                }
                _ => None,
            };
            if let Some((path, x, y, w, h)) = own {
                let b = path.bounds().ok_or("The shape is empty")?;
                let m = Matrix::translate(-b.x0, -b.y0).then(Matrix::scale(w / b.w().max(1e-9), h / b.h().max(1e-9))).then(Matrix::translate(x, y));
                shape = Shape::Path { path: path.transform(m) };
            }
            let fill = read_paint(session, &Params(p.get("fill").filter(|f| f.is_object()).unwrap_or(raw)), session.foreground)?;
            let stroke = match p.get("stroke").filter(|s| s.is_object()) {
                Some(s) => {
                    let s = Params(s);
                    Some(ShapeStroke {
                        style: read_stroke(&s, StrokeStyle { width: 3.0, ..Default::default() })?,
                        paint: read_paint(session, &s, Rgba8::black())?,
                    })
                }
                None => None,
            };
            let name = p.str("layerName")?.map(String::from).unwrap_or_else(|| match &shape {
                Shape::Custom { name, .. } => name.clone(),
                _ => {
                    let mut c = kind.chars();
                    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
                }
            });
            let layer = ShapeLayer::new(shape, fill, stroke);
            layer.render(session.doc.w, session.doc.h)?;
            session.push_history("New Shape Layer");
            let lid = add_shape_layer(session, &name, layer)?;
            shape_info(session, lid)
        }
        "layer.shape.library" => {
            let groups: Vec<Value> = library::GROUPS
                .iter()
                .map(|g| json!({"group": g, "shapes": library::all().iter().filter(|e| e.group == *g).map(|e| e.name).collect::<Vec<_>>()}))
                .collect();
            let own: Vec<&String> = session.v5.vector.own_shapes.iter().map(|s| &s.name).collect();
            Ok(json!({"ok": true, "count": library::all().len() + own.len(), "groups": groups, "ownShapes": own}))
        }
        "layer.shape.define" => {
            let path = session.v5.vector.paths[active(session)?].path.clone();
            if path.bounds().is_none_or(|b| b.w() <= 0.0 || b.h() <= 0.0) {
                return Err("The active path has no area".into());
            }
            let name = p.str_or("name", "My Shape")?.to_string();
            session.v5.vector.own_shapes.retain(|s| s.name != name);
            session.v5.vector.own_shapes.push(NamedPath { name: name.clone(), path });
            Ok(json!({"ok": true, "name": name, "ownShapes": session.v5.vector.own_shapes.len()}))
        }
        "layer.shape.info" => shape_info(session, shape_of(session)?.0),
        "layer.shape.update" => {
            let (lid, s) = shape_of(session)?;
            let mut s = (*s).clone();
            let i = p.u32("item", s.items.len().saturating_sub(1) as u32, 0..=s.items.len().saturating_sub(1) as u32)? as usize;
            let item = s.items.get_mut(i).ok_or("The shape layer is empty")?;
            item.shape = read_shape(item.shape.kind(), &p, Some(&item.shape))?;
            if p.has("op") {
                item.op = op_of(choice(&p, "op", OPS)?);
            }
            change_shape(session, "Edit Shape", lid, s)
        }
        "layer.shape.setFill" => {
            let (lid, s) = shape_of(session)?;
            let fill = read_paint(session, &p, session.foreground)?;
            change_shape(session, "Shape Fill", lid, ShapeLayer { fill, ..(*s).clone() })
        }
        "layer.shape.setStroke" => {
            let (lid, s) = shape_of(session)?;
            let old = s
                .stroke
                .clone()
                .unwrap_or(ShapeStroke { style: StrokeStyle { width: 3.0, ..Default::default() }, paint: Paint::solid([0, 0, 0, 255]) });
            let style = read_stroke(&p, old.style)?;
            let has_paint = p.has("color") || p.has("gradient") || p.has("pattern");
            let paint = if has_paint { read_paint(session, &p, Rgba8::black())? } else { old.paint };
            let stroke = (style.width > 0.0 && paint != Paint::None).then_some(ShapeStroke { style, paint });
            change_shape(session, "Shape Stroke", lid, ShapeLayer { stroke, ..(*s).clone() })
        }
        "layer.shape.transform" => {
            let (lid, s) = shape_of(session)?;
            let mut s = (*s).clone();
            let center = s.path()?.bounds().map_or(pt(0.0, 0.0), |b| b.center());
            s.transform(read_matrix(&p, center)?)?;
            change_shape(session, "Transform Shape", lid, s)
        }
        "layer.shape.combine" => {
            let (lid, top) = shape_of(session)?;
            let op = op_of(choice(&p, "op", OPS)?);
            // The parameter `layers` gives the ids of the other layers. Without it, the next
            // shape layer below is used.
            let ids: Vec<u32> = match p.array("layers")? {
                Some(l) => l
                    .iter()
                    .map(|v| v.as_u64().and_then(|v| u32::try_from(v).ok()))
                    .collect::<Option<_>>()
                    .ok_or("`layers` must be a list of layer ids")?,
                None => {
                    let at = session.active_layer_idx();
                    let below = session.doc.layers[..at].iter().rev().find(|l| shape_data(session, l).is_some());
                    vec![below.map(|l| l.id).ok_or("No shape layer is below the active layer")?]
                }
            };
            let used: Vec<(u32, Arc<ShapeLayer>)> = session
                .doc
                .layers
                .iter()
                .filter(|l| l.id == lid || ids.contains(&l.id))
                .filter_map(|l| Some((l.id, shape_data(session, l)?)))
                .collect();
            let order: Vec<u32> = used.iter().map(|s| s.0).collect();
            if order.len() < 2 || ids.iter().any(|i| !order.contains(i)) {
                return Err("`layers` must name at least one other shape layer".into());
            }
            // The lowest layer is the base. The operation applies to each higher layer.
            let mut out = ShapeLayer { items: Vec::new(), ..(*top).clone() };
            for (n, (_, s)) in used.iter().enumerate() {
                if s.items.len() == 1 {
                    let mut item = s.items[0].clone();
                    item.op = if n == 0 { PathOp::Combine } else { op };
                    out.items.push(item);
                } else {
                    out.items.push(ShapeItem {
                        shape: Shape::Path { path: unite(&s.path()?)? },
                        matrix: Matrix::IDENTITY,
                        op: if n == 0 { PathOp::Combine } else { op },
                    });
                }
            }
            out.render(session.doc.w, session.doc.h)?;
            session.push_history("Combine Shapes");
            session.doc.layers.retain(|l| l.id == lid || !order.contains(&l.id));
            for i in order.iter().filter(|i| **i != lid) {
                session.v5.vector.shapes.remove(i);
                session.v5.vector.masks.remove(i);
                session.vector_masks.remove(i);
            }
            session.doc.active_layer = session.doc.layers.iter().position(|l| l.id == lid).unwrap_or(0);
            session.v5.vector.shapes.insert(lid, Arc::new(out));
            redraw(session, lid)?;
            shape_info(session, lid)
        }
        "layer.shape.convertToPath" => {
            let (lid, s) = shape_of(session)?;
            let list: Vec<(Path, PathOp)> = s.items.iter().map(|i| Ok((i.shape.path()?.transform(i.matrix), i.op))).collect::<Result<_, String>>()?;
            let path = combine(&list.iter().map(|(p, o)| (p, *o)).collect::<Vec<_>>())?;
            // One simple shape keeps its own points. A union would only change their order.
            let path = if list.len() == 1 { list[0].0.clone() } else { path };
            let items = vec![ShapeItem { shape: Shape::Path { path: path.clone() }, matrix: Matrix::IDENTITY, op: PathOp::Combine }];
            let mut v = change_shape(session, "Convert Shape to Path", lid, ShapeLayer { items, ..(*s).clone() })?;
            if p.bool("addToPaths", false)? {
                v["index"] = json!(add_path(session, format!("Shape {lid}"), path));
            }
            Ok(v)
        }
        "layer.shape.outlineStroke" => {
            let (lid, s) = shape_of(session)?;
            let stroke = s.stroke.clone().ok_or("The active shape layer has no stroke")?;
            let path = to_path(&s.path()?, &stroke.style)?;
            let line = ShapeLayer::new(Shape::Path { path }, stroke.paint, None);
            if s.fill == Paint::None {
                return change_shape(session, "Outline Stroke", lid, line);
            }
            session.push_history("Outline Stroke");
            session.v5.vector.shapes.insert(lid, Arc::new(ShapeLayer { stroke: None, ..(*s).clone() }));
            redraw(session, lid)?;
            let new = add_shape_layer(session, "Stroke", line)?;
            shape_info(session, new)
        }
        "image.imageTrace" => {
            let i = session.active_layer_idx();
            let l = session.doc.layers.get(i).ok_or("The document has no layer")?;
            if !l.has_pixels {
                return Err("The active layer has no pixels to trace".into());
            }
            let (detail, corners) = (num(&p, "detail", 60.0, 0.0, 100.0)?, num(&p, "corners", 50.0, 0.0, 100.0)?);
            let o = TraceOptions {
                colors: p.u32("colors", 6, 1..=64)? as usize,
                tolerance: 0.3 + 2.7 * (1.0 - detail / 100.0).powi(2),
                corner_angle: 90.0 - corners * 0.75,
                noise: num(&p, "noise", 12.0, 0.0, 10000.0)?,
                abutting: choice(&p, "method", &["overlapping", "abutting"])? == "abutting",
                ignore_white: p.bool("ignoreWhite", false)?,
            };
            let m = Matrix::translate(l.offset_x as f64, l.offset_y as f64);
            let list = trace(&l.pixels, &o)?;
            let anchors: usize = list.iter().map(|l| l.1.anchor_count()).sum();
            if list.is_empty() {
                return Err("The trace found no shapes. Use more colors or less noise".into());
            }
            let layers: Vec<(String, ShapeLayer)> = list
                .into_iter()
                .map(|(c, path)| {
                    (
                        format!("Trace #{:02x}{:02x}{:02x}", c[0], c[1], c[2]),
                        ShapeLayer::new(Shape::Path { path: path.transform(m) }, Paint::solid(c), None),
                    )
                })
                .collect();
            if choice(&p, "output", &["layers", "svg"])? == "svg" {
                let text = svg::shapes_to_svg(session.doc.w, session.doc.h, &layers)?;
                let out = session.io.write(session.output_path(raw, "trace.svg"), text.as_bytes())?;
                return Ok(json!({"ok": true, "path": out.display().to_string(), "bytes": text.len(), "colors": layers.len(), "anchors": anchors}));
            }
            session.push_history("Image Trace");
            session.doc.active_layer = i;
            let ids = layers.into_iter().map(|(n, l)| add_shape_layer(session, &n, l)).collect::<Result<Vec<_>, _>>()?;
            Ok(json!({"ok": true, "layerIds": ids, "colors": ids.len(), "anchors": anchors}))
        }
        "file.placeSvg" => {
            let bytes = session.io.read(p.required_str("path")?)?;
            let doc = svg::import(&bytes)?;
            session.push_history("Place SVG");
            let (n, warnings) = (doc.shapes.len(), doc.warnings.clone());
            let ids = svg::add_layers(session, doc)?;
            Ok(json!({"ok": true, "shapes": n, "layerIds": ids, "warnings": warnings}))
        }
        "file.export.exportSvg" => {
            let o = svg::Options { precision: p.u32("precision", 3, 0..=8)? as usize, minify: p.bool("minify", false)? };
            let (text, warnings) = svg::export(session, &o)?;
            let out = session.io.write(session.output_path(raw, "rattlecraft_paths.svg"), text.as_bytes())?;
            Ok(json!({"ok": true, "path": out.display().to_string(), "bytes": text.len(), "warnings": warnings}))
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}
