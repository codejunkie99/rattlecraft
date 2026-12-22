//! Reads SVG files. Shapes become editable shape layers.

use std::collections::HashMap;
use std::sync::Arc;

use super::css::{Rules, length, numbers, parse_color, transform};
use super::export::Glyph;
use super::from_base64;
use super::xml::{Node, parse};
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::{Document, Layer};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::compositor::composite_doc;
use crate::studio5::outline::Window;
use crate::studio5::vector::boolean::{boolean, unite};
use crate::studio5::vector::geom::{Bounds, Matrix, Pt, pt};
use crate::studio5::vector::layer::{Gradient, Paint, Pattern, ShapeItem, ShapeLayer, ShapeStroke, Spread, VectorMask};
use crate::studio5::vector::path::{Builder, FillRule, Path, PathOp, Subpath};
use crate::studio5::vector::shapes::Shape;
use crate::studio5::vector::state::{add_shape_layer, redraw_mask};
use crate::studio5::vector::stroke::{Cap, Join, StrokeStyle, to_path};
use crate::text_engine::TypeFont;

/// Limits the work of files in which `use` elements refer to each other.
const MAX_STEPS: usize = 200_000;
const MAX_LAYERS: usize = 5_000;
const MAX_LEVEL: usize = 40;

pub enum Content {
    Shape(ShapeLayer),
    Image(Surface, i32, i32),
}

pub struct SvgLayer {
    pub name: String,
    pub content: Content,
    pub opacity: f64,
    pub blend: BlendMode,
    pub visible: bool,
    /// In document coordinates.
    pub clip: Option<Path>,
    pub mask: Option<Mask8>,
}

pub struct SvgDoc {
    pub w: u32,
    pub h: u32,
    pub shapes: Vec<SvgLayer>,
    /// Parts of the file that the reader ignored or changed.
    pub warnings: Vec<String>,
}

#[derive(Clone)]
struct Style {
    color: [u8; 4],
    fill: String,
    stroke: String,
    fill_opacity: f64,
    stroke_opacity: f64,
    rule: FillRule,
    clip_rule: FillRule,
    stroke_style: StrokeStyle,
    font_size: f64,
    font: TypeFont,
    anchor: f64,
    spacing: f64,
    visible: bool,
}

#[derive(Clone)]
struct Context {
    m: Matrix,
    style: Style,
    opacity: f64,
    blend: BlendMode,
    clip: Option<Path>,
    mask: Option<Mask8>,
    /// The size for percent values.
    view: (f64, f64),
    level: usize,
}

struct Reader<'a> {
    session: &'a StudioSession,
    nodes: &'a [Node],
    ids: HashMap<&'a str, usize>,
    rules: Rules,
    w: u32,
    h: u32,
    out: Vec<SvgLayer>,
    warnings: Vec<String>,
    steps: usize,
}

type Props = HashMap<String, String>;

/// Reads an SVG file. The document has the size of the `svg` element.
pub fn import(bytes: &[u8]) -> Result<SvgDoc, String> {
    let nodes = parse(bytes)?;
    let root = nodes[0].children.iter().copied().find(|&i| nodes[i].name == "svg").ok_or("The file has no `svg` element")?;
    let node = &nodes[root];
    let view: Vec<f64> = node.attr("viewBox").map(numbers).unwrap_or_default();
    let view = (view.len() == 4 && view[2] > 0.0 && view[3] > 0.0).then(|| (view[2], view[3]));
    let size = |name: &str| node.attr(name).filter(|v| !v.trim().ends_with('%')).and_then(|v| length(v, 0.0, 16.0)).filter(|v| *v > 0.0);
    let (w, h) = match (size("width"), size("height"), view) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some(v)) => (w, w * v.1 / v.0),
        (None, Some(h), Some(v)) => (h * v.0 / v.1, h),
        (None, None, Some(v)) => v,
        (w, h, None) => (w.unwrap_or(300.0), h.unwrap_or(150.0)),
    };
    if !(w * h).is_finite() || w > 30_000.0 || h > 30_000.0 || w * h > 4e8 {
        return Err(format!("The SVG size {w} x {h} is too large"));
    }
    // A small session gives the compositor for masks and patterns.
    let session = StudioSession::new_blank("svg", 1, 1, Rgba8::transparent());
    let mut r = Reader {
        session: &session,
        nodes: &nodes,
        ids: HashMap::new(),
        rules: Rules::default(),
        w: (w.ceil() as u32).max(1),
        h: (h.ceil() as u32).max(1),
        out: Vec::new(),
        warnings: Vec::new(),
        steps: 0,
    };
    for (i, n) in nodes.iter().enumerate() {
        if let Some(id) = n.attr("id") {
            r.ids.entry(id).or_insert(i);
        }
        if n.name == "style" {
            let text: String = n.children.iter().map(|&c| nodes[c].text.as_str()).collect();
            r.rules.add(&text, &mut r.warnings);
        }
    }
    let c = Context {
        m: Matrix::IDENTITY,
        style: Style {
            color: [0, 0, 0, 255],
            fill: "black".into(),
            stroke: "none".into(),
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
            rule: FillRule::NonZero,
            clip_rule: FillRule::NonZero,
            stroke_style: StrokeStyle { width: 1.0, miter_limit: 4.0, ..Default::default() },
            font_size: 16.0,
            font: TypeFont::InterRegular,
            anchor: 0.0,
            spacing: 0.0,
            visible: true,
        },
        opacity: 1.0,
        blend: BlendMode::Normal,
        clip: None,
        mask: None,
        view: (w, h),
        level: 0,
    };
    let c = c.enter_view(node, (0.0, 0.0, w, h), false);
    if let Some(c) = r.apply(root, &c, None)? {
        r.children(root, &c)?;
    }
    Ok(SvgDoc { w: r.w, h: r.h, shapes: r.out, warnings: r.warnings })
}

impl Context {
    /// The context inside an element with a `viewBox`, which fills the box (x, y, w, h).
    fn enter_view(&self, node: &Node, b: (f64, f64, f64, f64), clip: bool) -> Context {
        let mut c = self.clone();
        let outer = c.m;
        let v = node.attr("viewBox").map(numbers).unwrap_or_default();
        if v.len() == 4 && v[2] > 0.0 && v[3] > 0.0 {
            c.m = fit_box((v[0], v[1], v[2], v[3]), b, node.attr("preserveAspectRatio").unwrap_or("")).then(c.m);
            c.view = (v[2], v[3]);
        } else {
            c.m = Matrix::translate(b.0, b.1).then(c.m);
            c.view = (b.2, b.3);
        }
        if clip && node.attr("overflow") != Some("visible") {
            c.add_clip(&Path::rect(b.0, b.1, b.2, b.3).transform(outer));
        }
        c
    }

    fn add_clip(&mut self, p: &Path) {
        self.clip = Some(match &self.clip {
            Some(old) => boolean(old, p, PathOp::Intersect).unwrap_or_else(|_| p.clone()),
            None => p.clone(),
        });
    }
}

/// The matrix of `preserveAspectRatio`.
fn fit_box(v: (f64, f64, f64, f64), b: (f64, f64, f64, f64), ratio: &str) -> Matrix {
    let (mut sx, mut sy) = (b.2 / v.2, b.3 / v.3);
    let (mut x, mut y) = (b.0, b.1);
    if !ratio.contains("none") {
        let s = if ratio.contains("slice") { sx.max(sy) } else { sx.min(sy) };
        let part = |min: &str, max: &str| {
            if ratio.contains(min) {
                0.0
            } else if ratio.contains(max) {
                1.0
            } else {
                0.5
            }
        };
        x += (b.2 - v.2 * s) * part("xMin", "xMax");
        y += (b.3 - v.3 * s) * part("YMin", "YMax");
        (sx, sy) = (s, s);
    }
    Matrix::translate(-v.0, -v.1).then(Matrix::scale(sx, sy)).then(Matrix::translate(x, y))
}

fn reference(v: &str) -> Option<&str> {
    let r = v.trim().strip_prefix("url(")?;
    let r = r[..r.find(')')?].trim().trim_matches(|c| c == '"' || c == '\'');
    r.strip_prefix('#')
}

fn amount(v: &str) -> Option<f64> {
    let v = v.trim();
    let n = match v.strip_suffix('%') {
        Some(p) => p.trim().parse::<f64>().ok()? / 100.0,
        None => v.parse().ok()?,
    };
    n.is_finite().then(|| n.clamp(0.0, 1.0))
}

impl<'a> Reader<'a> {
    fn warn(&mut self, text: String) {
        if self.warnings.len() < 100 && !self.warnings.contains(&text) {
            self.warnings.push(text);
        }
    }

    fn len(&self, i: usize, name: &str, percent: f64, c: &Context) -> Option<f64> {
        self.nodes[i].attr(name).and_then(|v| length(v, percent, c.style.font_size))
    }

    fn by_id(&self, id: &str) -> Option<usize> {
        self.ids.get(id).copied()
    }

    fn children(&mut self, i: usize, c: &Context) -> Result<(), String> {
        let nodes = self.nodes;
        for &k in &nodes[i].children {
            self.element(k, c)?;
        }
        Ok(())
    }

    /// The context of an element: its transform and its properties. `None`: it is not displayed.
    fn apply(&mut self, i: usize, parent: &Context, bounds: Option<Bounds>) -> Result<Option<Context>, String> {
        let p: Props = self.rules.of(&self.nodes[i]);
        if p.get("display").is_some_and(|v| v == "none") {
            return Ok(None);
        }
        let mut c = parent.clone();
        c.level += 1;
        if let Some(t) = p.get("transform") {
            match transform(t) {
                Some(m) => c.m = m.then(c.m),
                None => self.warn(format!("The transform `{}` is not valid", t.chars().take(60).collect::<String>())),
            }
        }
        self.style(&p, &mut c);
        if let Some(o) = p.get("opacity").and_then(|v| amount(v)) {
            c.opacity *= o;
        }
        if let Some(b) = p.get("mix-blend-mode") {
            const MODES: [BlendMode; 16] = [
                BlendMode::Normal,
                BlendMode::Multiply,
                BlendMode::Screen,
                BlendMode::Overlay,
                BlendMode::Darken,
                BlendMode::Lighten,
                BlendMode::ColorDodge,
                BlendMode::ColorBurn,
                BlendMode::HardLight,
                BlendMode::SoftLight,
                BlendMode::Difference,
                BlendMode::Exclusion,
                BlendMode::Hue,
                BlendMode::Saturation,
                BlendMode::Color,
                BlendMode::Luminosity,
            ];
            match MODES.iter().find(|m| super::css_blend(**m) == Some(b.trim())) {
                Some(m) => c.blend = *m,
                None => self.warn(format!("The blend mode `{b}` is not known")),
            }
        }
        for name in ["filter", "marker-start", "marker-mid", "marker-end", "marker"] {
            if p.get(name).is_some_and(|v| v != "none") {
                self.warn(format!("`{name}` is ignored"));
            }
        }
        if let Some(id) = p.get("clip-path").and_then(|v| reference(v)) {
            match self.by_id(id).filter(|&k| self.nodes[k].name == "clipPath") {
                Some(k) => {
                    let clip = self.clip_path(k, &c, bounds, 0)?;
                    c.add_clip(&clip);
                }
                None => self.warn(format!("The clip path `{id}` does not exist")),
            }
        }
        if let Some(id) = p.get("mask").and_then(|v| reference(v)) {
            match self.by_id(id).filter(|&k| self.nodes[k].name == "mask" && c.level < MAX_LEVEL) {
                Some(k) => {
                    let m = self.mask(k, &c, bounds)?;
                    c.mask = Some(match c.mask.take() {
                        Some(mut old) => {
                            old.data.iter_mut().zip(&m.data).for_each(|(a, &b)| *a = ((*a as u32 * b as u32 + 127) / 255) as u8);
                            old
                        }
                        None => m,
                    });
                }
                None => self.warn(format!("The mask `{id}` does not exist")),
            }
        }
        Ok(Some(c))
    }

    fn style(&mut self, p: &Props, c: &mut Context) {
        let s = &mut c.style;
        let get = |name: &str| p.get(name).map(|v| v.trim()).filter(|v| *v != "inherit");
        if let Some(v) = get("font-size").and_then(|v| length(v, s.font_size, s.font_size)).filter(|v| *v >= 0.0) {
            s.font_size = v;
        }
        let size = s.font_size;
        let diagonal = ((c.view.0 * c.view.0 + c.view.1 * c.view.1) * 0.5).sqrt();
        if let Some(v) = get("color").and_then(|v| parse_color(v, s.color)) {
            s.color = v;
        }
        // The current color belongs to the element that sets the paint.
        let current = |v: &str, color: [u8; 4]| {
            if v.eq_ignore_ascii_case("currentcolor") {
                format!("#{:02x}{:02x}{:02x}{:02x}", color[0], color[1], color[2], color[3])
            } else {
                v.to_string()
            }
        };
        if let Some(v) = get("fill") {
            s.fill = current(v, s.color);
        }
        if let Some(v) = get("stroke") {
            s.stroke = current(v, s.color);
        }
        if let Some(v) = get("fill-opacity").and_then(amount) {
            s.fill_opacity = v;
        }
        if let Some(v) = get("stroke-opacity").and_then(amount) {
            s.stroke_opacity = v;
        }
        let rule = |v: &str| if v == "evenodd" { FillRule::EvenOdd } else { FillRule::NonZero };
        if let Some(v) = get("fill-rule") {
            s.rule = rule(v);
        }
        if let Some(v) = get("clip-rule") {
            s.clip_rule = rule(v);
        }
        let k = &mut s.stroke_style;
        if let Some(v) = get("stroke-width").and_then(|v| length(v, diagonal, size)).filter(|v| *v >= 0.0) {
            k.width = v;
        }
        match get("stroke-linecap") {
            Some("butt") => k.cap = Cap::Butt,
            Some("round") => k.cap = Cap::Round,
            Some("square") => k.cap = Cap::Square,
            _ => {}
        }
        match get("stroke-linejoin") {
            Some("miter") => k.join = Join::Miter,
            Some("round") => k.join = Join::Round,
            Some("bevel") => k.join = Join::Bevel,
            _ => {}
        }
        if let Some(v) = get("stroke-miterlimit").and_then(|v| v.parse::<f64>().ok()).filter(|v| *v >= 1.0) {
            k.miter_limit = v;
        }
        if let Some(v) = get("stroke-dasharray") {
            let d: Vec<f64> =
                v.split([',', ' ', '\t', '\n']).filter(|t| !t.is_empty()).filter_map(|t| length(t, diagonal, size)).take(1000).collect();
            k.dashes = if d.iter().all(|d| *d >= 0.0) && d.iter().sum::<f64>() > 0.0 { d } else { Vec::new() };
        }
        if let Some(v) = get("stroke-dashoffset").and_then(|v| length(v, diagonal, size)) {
            k.dash_offset = v;
        }
        if let Some(v) = get("visibility") {
            s.visible = v == "visible";
        }
        if let Some(v) = get("text-anchor") {
            s.anchor = match v {
                "middle" => 0.5,
                "end" => 1.0,
                _ => 0.0,
            };
        }
        if let Some(v) = get("letter-spacing") {
            s.spacing = length(v, 0.0, size).unwrap_or(0.0);
        }
        if let Some(v) = get("font-family") {
            s.font = if v.to_ascii_lowercase().contains("mono") {
                TypeFont::JetBrainsMono
            } else if s.font == TypeFont::JetBrainsMono {
                TypeFont::InterRegular
            } else {
                s.font
            };
        }
        if let Some(v) = get("font-weight").filter(|_| s.font != TypeFont::JetBrainsMono) {
            s.font = match v {
                "bold" | "bolder" => TypeFont::InterSemiBold,
                v => match v.parse::<f64>().unwrap_or(400.0) {
                    w if w >= 550.0 => TypeFont::InterSemiBold,
                    w if w >= 450.0 => TypeFont::InterMedium,
                    _ => TypeFont::InterRegular,
                },
            };
        }
    }

    fn element(&mut self, i: usize, parent: &Context) -> Result<(), String> {
        self.steps += 1;
        if self.steps > MAX_STEPS || self.out.len() > MAX_LAYERS {
            return Err("The SVG file is too complex".into());
        }
        if parent.level > MAX_LEVEL {
            self.warn("Some elements are ignored, because they have too many levels".into());
            return Ok(());
        }
        let node = &self.nodes[i];
        match node.name.as_str() {
            "g" | "a" | "switch" => {
                if let Some(c) = self.apply(i, parent, None)? {
                    if node.children.len() > 1 && (c.opacity < parent.opacity || c.blend != parent.blend) {
                        self.warn("The opacity and the blend mode of a group are applied to each layer in it".into());
                    }
                    self.children(i, &c)?;
                }
            }
            "svg" => {
                if let Some(c) = self.apply(i, parent, None)? {
                    let b = self.view_box(i, &c, c.view);
                    let c = c.enter_view(node, b, true);
                    self.children(i, &c)?;
                }
            }
            "use" => {
                let Some(target) = node.attr("href").and_then(|v| v.trim().strip_prefix('#')).and_then(|id| self.by_id(id)) else {
                    self.warn("A `use` element refers to an element that does not exist in the file".into());
                    return Ok(());
                };
                let Some(mut c) = self.apply(i, parent, None)? else { return Ok(()) };
                let (x, y) = (self.len(i, "x", c.view.0, &c).unwrap_or(0.0), self.len(i, "y", c.view.1, &c).unwrap_or(0.0));
                c.m = Matrix::translate(x, y).then(c.m);
                if self.nodes[target].name == "symbol" {
                    let b = self.view_box(i, &c, c.view);
                    if let Some(c) = self.apply(target, &c, None)? {
                        let c = c.enter_view(&self.nodes[target], (0.0, 0.0, b.2, b.3), true);
                        self.children(target, &c)?;
                    }
                } else {
                    self.element(target, &c)?;
                }
            }
            "text" => {
                if let Some(c) = self.apply(i, parent, None)? {
                    self.text(i, &c)?;
                }
            }
            "image" => self.image(i, parent)?,
            "" | "defs" | "symbol" | "clipPath" | "mask" | "marker" | "pattern" | "linearGradient" | "radialGradient" | "style" | "title"
            | "desc" | "metadata" | "filter" | "namedview" | "script" | "view" => {}
            name => match self.geometry(i, parent) {
                Some(shape) => {
                    let path = shape.path()?;
                    let Some(b) = path.bounds() else { return Ok(()) };
                    if let Some(c) = self.apply(i, parent, Some(b))? {
                        self.shape(i, shape, &path, b, c)?;
                    }
                }
                None => {
                    const SHAPES: [&str; 7] = ["path", "rect", "circle", "ellipse", "line", "polyline", "polygon"];
                    if !SHAPES.contains(&name) {
                        let name: String = name.chars().take(40).collect();
                        self.warn(format!("The element `{name}` is ignored"));
                    }
                }
            },
        }
        Ok(())
    }

    fn view_box(&self, i: usize, c: &Context, all: (f64, f64)) -> (f64, f64, f64, f64) {
        let f = |name, of, or| self.len(i, name, of, c).unwrap_or(or);
        (f("x", all.0, 0.0), f("y", all.1, 0.0), f("width", all.0, all.0).max(0.0), f("height", all.1, all.1).max(0.0))
    }

    /// The live shape of a basic element, in its own coordinates.
    fn geometry(&mut self, i: usize, c: &Context) -> Option<Shape> {
        let node = &self.nodes[i];
        let (vw, vh) = c.view;
        let diagonal = ((vw * vw + vh * vh) * 0.5).sqrt();
        let x = |r: &Self, n: &str| r.len(i, n, vw, c);
        let y = |r: &Self, n: &str| r.len(i, n, vh, c);
        Some(match node.name.as_str() {
            "rect" => {
                let (w, h) = (x(self, "width")?, y(self, "height")?);
                if w <= 0.0 || h <= 0.0 {
                    return None;
                }
                let (rx, ry) = (x(self, "rx"), y(self, "ry"));
                let (rx, ry) = (rx.or(ry).unwrap_or(0.0).clamp(0.0, w * 0.5), ry.or(rx).unwrap_or(0.0).clamp(0.0, h * 0.5));
                let (px, py) = (x(self, "x").unwrap_or(0.0), y(self, "y").unwrap_or(0.0));
                if rx > 0.0 && ry > 0.0 && (rx - ry).abs() > 1e-9 {
                    // The live rectangle has circular corners. Scaled corners become a path.
                    let k = ry / rx;
                    let p = crate::studio5::vector::shapes::rounded_rect(0.0, 0.0, w, h / k, [rx; 4]);
                    Shape::Path { path: p.transform(Matrix::new(1.0, 0.0, 0.0, k, px, py)) }
                } else {
                    Shape::Rectangle { x: px, y: py, w, h, radii: [rx.min(ry); 4] }
                }
            }
            "circle" | "ellipse" => {
                let r = self.len(i, "r", diagonal, c);
                let (rx, ry) = if node.name == "circle" {
                    (r?, r?)
                } else {
                    let (a, b) = (x(self, "rx"), y(self, "ry"));
                    (a.or(b)?, b.or(a)?)
                };
                if rx <= 0.0 || ry <= 0.0 {
                    return None;
                }
                Shape::Ellipse { x: x(self, "cx").unwrap_or(0.0) - rx, y: y(self, "cy").unwrap_or(0.0) - ry, w: rx * 2.0, h: ry * 2.0 }
            }
            "line" => {
                let p = [("x1", "y1"), ("x2", "y2")].map(|(a, b)| pt(x(self, a).unwrap_or(0.0), y(self, b).unwrap_or(0.0)));
                Shape::Path { path: Subpath::polygon(p, false).into() }
            }
            "polyline" | "polygon" => {
                let v = numbers(node.attr("points")?);
                let p: Vec<Pt> = v.chunks_exact(2).map(|p| pt(p[0], p[1])).collect();
                if p.len() < 2 {
                    return None;
                }
                Shape::Path { path: Subpath::polygon(p, node.name == "polygon").into() }
            }
            "path" => {
                let (path, problem) = crate::studio5::vector::pathdata::parse(node.attr("d")?);
                if let Some(e) = problem {
                    self.warn(format!("A path is not complete: {e}"));
                }
                if path.is_empty() {
                    return None;
                }
                Shape::Path { path }
            }
            _ => return None,
        })
    }

    fn name(&self, i: usize) -> String {
        let n = &self.nodes[i];
        let title = n
            .children
            .iter()
            .find(|&&k| self.nodes[k].name == "title")
            .and_then(|&k| self.nodes[k].children.first())
            .map(|&k| self.nodes[k].text.trim());
        let name = n.attr("label").or(n.attr("id")).or(title).filter(|v| !v.is_empty()).unwrap_or(match n.name.as_str() {
            "rect" => "Rectangle",
            "circle" | "ellipse" => "Ellipse",
            "line" => "Line",
            "polygon" | "polyline" => "Polygon",
            "text" | "tspan" => "Text",
            "image" => "Image",
            _ => "Path",
        });
        name.chars().take(200).collect()
    }

    /// Adds a layer for a shape in its own coordinates.
    fn shape(&mut self, i: usize, mut shape: Shape, path: &Path, b: Bounds, c: Context) -> Result<(), String> {
        let s = c.style.clone();
        if let Shape::Path { path } = &mut shape {
            path.rule = s.rule;
        }
        let fill = self.paint(&s.fill, s.fill_opacity, b, &c)?;
        let line = if s.stroke_style.width > 0.0 { self.paint(&s.stroke, s.stroke_opacity, b, &c)? } else { Paint::None };
        if fill == Paint::None && line == Paint::None {
            return Ok(());
        }
        let push = |r: &mut Self, name: String, content: ShapeLayer| {
            r.out.push(SvgLayer {
                name,
                content: Content::Shape(content),
                opacity: c.opacity,
                blend: c.blend,
                visible: s.visible,
                clip: c.clip.clone(),
                mask: c.mask.clone(),
            });
        };
        let name = self.name(i);
        // The shape keeps its live parameters when the matrix allows this. Otherwise the item
        // keeps the matrix.
        let item = match shape.transform(c.m) {
            Some(shape) => ShapeItem { shape, matrix: Matrix::IDENTITY, op: PathOp::Combine },
            None => ShapeItem { shape, matrix: c.m, op: PathOp::Combine },
        };
        let mut layer = ShapeLayer::new(item.shape.clone(), fill, None);
        layer.items = vec![item];
        if line == Paint::None {
            push(self, name, layer);
            return Ok(());
        }
        if c.m.keeps_circles() {
            let k = c.m.mean_scale();
            let mut style = s.stroke_style.clone();
            style.width *= k;
            style.dash_offset *= k;
            style.dashes.iter_mut().for_each(|d| *d *= k);
            layer.stroke = Some(ShapeStroke { style, paint: line });
            push(self, name, layer);
            return Ok(());
        }
        // A matrix that is not uniform also changes the line. The line becomes a second shape.
        let mut p = path.clone();
        p.rule = s.rule;
        let outline = to_path(&p, &s.stroke_style)?.transform(c.m);
        if layer.fill != Paint::None {
            push(self, name.clone(), layer);
        }
        push(self, format!("{name} stroke"), ShapeLayer::new(Shape::Path { path: outline }, line, None));
        Ok(())
    }

    fn paint(&mut self, value: &str, opacity: f64, b: Bounds, c: &Context) -> Result<Paint, String> {
        let v = value.trim();
        let fade = |mut c: [u8; 4]| {
            c[3] = (c[3] as f64 * opacity).round() as u8;
            c
        };
        if v == "none" || v == "transparent" || opacity <= 0.0 {
            return Ok(Paint::None);
        }
        if let Some(id) = reference(v) {
            let rest = v.find(')').map_or("", |i| v[i + 1..].trim());
            let paint = match self.by_id(id) {
                Some(k) if self.nodes[k].name.ends_with("Gradient") => self.gradient(k, b, c, &fade),
                Some(k) if self.nodes[k].name == "pattern" => self.pattern(k, b, c, opacity)?,
                _ => None,
            };
            return match paint {
                Some(p) => Ok(p),
                None if rest.is_empty() => {
                    self.warn(format!("The paint `{id}` does not exist or is empty"));
                    Ok(Paint::None)
                }
                None => self.paint(rest, opacity, b, c),
            };
        }
        match parse_color(v, c.style.color) {
            Some(color) => Ok(Paint::Solid { color: fade(color) }),
            None => {
                self.warn(format!("The color `{}` is not known", v.chars().take(40).collect::<String>()));
                Ok(Paint::None)
            }
        }
    }

    /// The element and the elements that it refers to with `href`.
    fn chain(&self, first: usize) -> Vec<usize> {
        let mut list = vec![first];
        while list.len() < 16 {
            let last = &self.nodes[list[list.len() - 1]];
            match last.attr("href").and_then(|v| v.trim().strip_prefix('#')).and_then(|id| self.by_id(id)) {
                Some(k) if !list.contains(&k) => list.push(k),
                _ => break,
            }
        }
        list
    }

    fn gradient(&mut self, k: usize, b: Bounds, c: &Context, fade: &dyn Fn([u8; 4]) -> [u8; 4]) -> Option<Paint> {
        let chain = self.chain(k);
        let attr = |name: &str| chain.iter().find_map(|&k| self.nodes[k].attr(name));
        let mut stops: Vec<(f64, [u8; 4])> = Vec::new();
        let owner = chain.iter().find(|&&k| self.nodes[k].children.iter().any(|&s| self.nodes[s].name == "stop"))?;
        for &s in self.nodes[*owner].children.iter().filter(|&&s| self.nodes[s].name == "stop") {
            let p = self.rules.of(&self.nodes[s]);
            let mut color = p.get("stop-color").and_then(|v| parse_color(v, c.style.color)).unwrap_or([0, 0, 0, 255]);
            color[3] = (color[3] as f64 * p.get("stop-opacity").and_then(|v| amount(v)).unwrap_or(1.0)).round() as u8;
            let t = self.nodes[s].attr("offset").and_then(amount).unwrap_or(0.0).max(stops.last().map_or(0.0, |s| s.0));
            stops.push((t, fade(color)));
        }
        let last = stops.last()?.1;
        let units = attr("gradientUnits") == Some("userSpaceOnUse");
        let (w, h) = if units { c.view } else { (1.0, 1.0) };
        let size = c.style.font_size;
        let f = |name: &str, of: f64, or: f64| attr(name).and_then(|v| length(v, of, size)).unwrap_or(or * of);
        let radial = self.nodes[k].name == "radialGradient";
        let base = if radial {
            let r = f("r", if units { ((w * w + h * h) * 0.5).sqrt() } else { 1.0 }, 0.5);
            Matrix::new(r, 0.0, 0.0, r, f("cx", w, 0.5), f("cy", h, 0.5))
        } else {
            let (x, y) = (f("x1", w, 0.0), f("y1", h, 0.0));
            let (dx, dy) = (f("x2", w, 1.0) - x, f("y2", h, 0.0) - y);
            Matrix::new(dx, dy, -dy, dx, x, y)
        };
        let focus = radial && ((attr("fx").is_some() && attr("fx") != attr("cx")) || (attr("fy").is_some() && attr("fy") != attr("cy")));
        let local = attr("gradientTransform").and_then(transform).unwrap_or(Matrix::IDENTITY);
        let spread = match attr("spreadMethod") {
            Some("reflect") => Spread::Reflect,
            Some("repeat") => Spread::Repeat,
            _ => Spread::Pad,
        };
        if focus {
            self.warn("The focus point of a radial gradient is ignored".into());
        }
        let place = if units { Matrix::IDENTITY } else { Matrix::new(b.w(), 0.0, 0.0, b.h(), b.x0, b.y0) };
        let matrix = base.then(local).then(place).then(c.m);
        if stops.len() < 2 || matrix.det().abs() < 1e-12 {
            return Some(Paint::Solid { color: last });
        }
        Some(Paint::Gradient(Gradient { radial, stops, angle: 0.0, spread, matrix: Some(matrix) }))
    }

    /// Draws one tile of a pattern.
    fn pattern(&mut self, k: usize, b: Bounds, c: &Context, opacity: f64) -> Result<Option<Paint>, String> {
        let chain = self.chain(k);
        let nodes = self.nodes;
        let attr = |name: &str| chain.iter().find_map(|&k| nodes[k].attr(name));
        let Some(&owner) = chain.iter().find(|&&k| !nodes[k].children.is_empty()).filter(|_| c.level < MAX_LEVEL) else { return Ok(None) };
        let user = attr("patternUnits") == Some("userSpaceOnUse");
        let (w, h) = if user { c.view } else { (1.0, 1.0) };
        let f = |name: &str, of: f64| attr(name).and_then(|v| length(v, of, c.style.font_size)).unwrap_or(0.0);
        let mut t = (f("x", w), f("y", h), f("width", w), f("height", h));
        if !user {
            t = (b.x0 + t.0 * b.w(), b.y0 + t.1 * b.h(), t.2 * b.w(), t.3 * b.h());
        }
        let local = attr("patternTransform").and_then(transform).unwrap_or(Matrix::IDENTITY).then(c.m);
        if !(t.2 > 0.0 && t.3 > 0.0) || local.det().abs() < 1e-12 {
            return Ok(None);
        }
        let scale = local.max_scale();
        let side = |v: f64| ((v * scale - 1e-6).ceil()).clamp(1.0, 2048.0);
        let (pw, ph) = (side(t.2), side(t.3));
        let to_tile = Matrix::translate(-t.0, -t.1).then(Matrix::scale(pw / t.2, ph / t.3));
        let inner = match attr("viewBox").map(numbers).filter(|v| v.len() == 4 && v[2] > 0.0 && v[3] > 0.0) {
            Some(v) => fit_box((v[0], v[1], v[2], v[3]), (0.0, 0.0, pw, ph), attr("preserveAspectRatio").unwrap_or("")),
            None if attr("patternContentUnits") == Some("objectBoundingBox") => Matrix::new(b.w(), 0.0, 0.0, b.h(), b.x0, b.y0).then(to_tile),
            None => to_tile,
        };
        let mut tile = self.render(owner, inner, pw as u32, ph as u32, c)?;
        if opacity < 1.0 {
            tile.data.chunks_exact_mut(4).for_each(|p| p[3] = (p[3] as f64 * opacity).round() as u8);
        }
        let Some(back) = to_tile.inverse() else { return Ok(None) };
        Ok(Some(Paint::Pattern(Pattern { w: tile.w, h: tile.h, pixels: Arc::new(tile.data), matrix: back.then(local) })))
    }

    /// Draws the children of an element into new pixels.
    fn render(&mut self, i: usize, m: Matrix, w: u32, h: u32, c: &Context) -> Result<Surface, String> {
        let old = (std::mem::take(&mut self.out), self.w, self.h);
        (self.w, self.h) = (w, h);
        let mut inner = c.clone();
        inner.m = m;
        (inner.clip, inner.mask, inner.opacity, inner.blend) = (None, None, 1.0, BlendMode::Normal);
        inner.level += 1;
        let result = self.children(i, &inner);
        let layers = std::mem::replace(&mut self.out, old.0);
        (self.w, self.h) = (old.1, old.2);
        result?;
        let mut doc = Document::new(w, h, Rgba8::transparent());
        for l in layers {
            let (layer, clip, _) = l.into_layer(w, h)?;
            doc.add_layer(clip_pixels(layer, clip.as_ref(), w, h));
        }
        Ok(composite_doc(self.session, &doc))
    }

    fn mask(&mut self, k: usize, c: &Context, b: Option<Bounds>) -> Result<Mask8, String> {
        let mut m = c.m;
        if self.nodes[k].attr("maskContentUnits") == Some("objectBoundingBox") {
            match b {
                Some(b) => m = Matrix::new(b.w(), 0.0, 0.0, b.h(), b.x0, b.y0).then(m),
                None => self.warn("A mask with units of the object box on a group is not exact".into()),
            }
        }
        let alpha = self.rules.of(&self.nodes[k]).get("mask-type").is_some_and(|v| v == "alpha");
        let s = self.render(k, m, self.w, self.h, c)?;
        let mut out = Mask8::new(s.w, s.h, 0);
        for (o, p) in out.data.iter_mut().zip(s.data.chunks_exact(4)) {
            let l = if alpha { 1.0 } else { (0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64) / 255.0 };
            *o = (l * p[3] as f64).round() as u8;
        }
        if self.nodes[k].attr("maskUnits") == Some("userSpaceOnUse") {
            let r = self.view_box(k, c, c.view);
            let region = Path::rect(r.0, r.1, r.2, r.3).transform(c.m).mask(s.w, s.h);
            out.data.iter_mut().zip(&region.data).for_each(|(a, &b)| *a = ((*a as u32 * b as u32 + 127) / 255) as u8);
        }
        Ok(out)
    }

    /// The united area of a `clipPath` element in document coordinates.
    fn clip_path(&mut self, k: usize, c: &Context, b: Option<Bounds>, depth: usize) -> Result<Path, String> {
        let nodes = self.nodes;
        let p = self.rules.of(&nodes[k]);
        let mut inner = c.clone();
        inner.clip = None;
        if let Some(m) = p.get("transform").and_then(|t| transform(t)) {
            inner.m = m.then(inner.m);
        }
        if nodes[k].attr("clipPathUnits") == Some("objectBoundingBox") {
            match b {
                Some(b) => inner.m = Matrix::new(b.w(), 0.0, 0.0, b.h(), b.x0, b.y0).then(inner.m),
                None => self.warn("A clip path with units of the object box on a group is not exact".into()),
            }
        }
        let mut all = Path::new();
        for &i in &nodes[k].children {
            let mut m = inner.m;
            let mut at = i;
            if nodes[i].name == "use" {
                let Some(t) = nodes[i].attr("href").and_then(|v| v.trim().strip_prefix('#')).and_then(|id| self.by_id(id)) else { continue };
                let shift = Matrix::translate(self.len(i, "x", c.view.0, c).unwrap_or(0.0), self.len(i, "y", c.view.1, c).unwrap_or(0.0));
                let own = self.rules.of(&nodes[i]).get("transform").and_then(|t| transform(t)).unwrap_or(Matrix::IDENTITY);
                m = shift.then(own).then(m);
                at = t;
            }
            let p = self.rules.of(&nodes[at]);
            if p.get("display").is_some_and(|v| v == "none") {
                continue;
            }
            let Some(shape) = self.geometry(at, &inner) else { continue };
            let own = p.get("transform").and_then(|t| transform(t)).unwrap_or(Matrix::IDENTITY);
            let mut path = shape.path()?.transform(own.then(m));
            path.rule = match p.get("clip-rule").map(|v| v.as_str()) {
                Some("evenodd") => FillRule::EvenOdd,
                Some(_) => FillRule::NonZero,
                None => c.style.clip_rule,
            };
            all = if all.is_empty() { unite(&path)? } else { boolean(&all, &path, PathOp::Combine)? };
        }
        if let Some(n) = p
            .get("clip-path")
            .and_then(|v| reference(v))
            .and_then(|id| self.by_id(id))
            .filter(|&n| n != k && depth < 8 && nodes[n].name == "clipPath")
        {
            let other = self.clip_path(n, c, b, depth + 1)?;
            all = boolean(&all, &other, PathOp::Intersect)?;
        }
        Ok(all)
    }

    fn text(&mut self, i: usize, c: &Context) -> Result<(), String> {
        let mut pen = pt(self.first(i, "x", c.view.0, c).unwrap_or(0.0), self.first(i, "y", c.view.1, c).unwrap_or(0.0));
        pen = pen + pt(self.first(i, "dx", c.view.0, c).unwrap_or(0.0), self.first(i, "dy", c.view.1, c).unwrap_or(0.0));
        // Runs up to the next absolute position move together for `text-anchor`.
        let mut runs: Vec<(usize, Path, Context)> = Vec::new();
        let mut start = pen.x;
        let mut space = true;
        self.text_runs(i, c, &mut pen, &mut start, &mut runs, &mut space)?;
        self.finish_text(&mut runs, start, pen.x)
    }

    fn first(&self, i: usize, name: &str, of: f64, c: &Context) -> Option<f64> {
        let v = self.nodes[i].attr(name)?;
        length(v.split([' ', ',']).find(|t| !t.is_empty())?, of, c.style.font_size)
    }

    fn finish_text(&mut self, runs: &mut Vec<(usize, Path, Context)>, start: f64, end: f64) -> Result<(), String> {
        let shift = runs.first().map_or(0.0, |r| (start - end) * r.2.style.anchor);
        for (i, path, c) in std::mem::take(runs) {
            let path = path.transform(Matrix::translate(shift, 0.0));
            if let Some(b) = path.bounds() {
                self.shape(i, Shape::Path { path: path.clone() }, &path, b, c)?;
            }
        }
        Ok(())
    }

    fn text_runs(
        &mut self,
        i: usize,
        c: &Context,
        pen: &mut Pt,
        start: &mut f64,
        runs: &mut Vec<(usize, Path, Context)>,
        space: &mut bool,
    ) -> Result<(), String> {
        let nodes = self.nodes;
        for &k in &nodes[i].children {
            let n = &nodes[k];
            if n.name.is_empty() {
                let mut text = String::new();
                for ch in n.text.chars() {
                    let blank = ch.is_whitespace();
                    if !(blank && *space) {
                        text.push(if blank { ' ' } else { ch });
                    }
                    *space = blank;
                }
                // Space at the end of the element has no width.
                if nodes[i].name == "text" && nodes[i].children.last() == Some(&k) {
                    text.truncate(text.trim_end().len());
                }
                let mut b = Builder::new();
                if let Ok(face) = ttf_parser::Face::parse(c.style.font.font_bytes(), 0) {
                    let scale = c.style.font_size / face.units_per_em() as f64;
                    for ch in text.chars() {
                        let g = face.glyph_index(ch).unwrap_or_default();
                        face.outline_glyph(g, &mut Glyph { b: &mut b, x: pen.x, y: pen.y, scale });
                        pen.x += face.glyph_hor_advance(g).unwrap_or(0) as f64 * scale + c.style.spacing;
                    }
                }
                let path = b.finish(FillRule::NonZero);
                if !path.is_empty() {
                    runs.push((i, path, Context { style: Style { rule: FillRule::NonZero, ..c.style.clone() }, ..c.clone() }));
                }
            } else if n.name == "tspan" || n.name == "a" {
                let Some(inner) = self.apply(k, c, None)?.filter(|c| c.level < MAX_LEVEL) else { continue };
                let (x, y) = (self.first(k, "x", c.view.0, &inner), self.first(k, "y", c.view.1, &inner));
                if x.is_some() || y.is_some() {
                    self.finish_text(runs, *start, pen.x)?;
                    *pen = pt(x.unwrap_or(pen.x), y.unwrap_or(pen.y));
                    *start = pen.x;
                }
                *pen = *pen + pt(self.first(k, "dx", c.view.0, &inner).unwrap_or(0.0), self.first(k, "dy", c.view.1, &inner).unwrap_or(0.0));
                self.text_runs(k, &inner, pen, start, runs, space)?;
            } else if n.name != "title" && n.name != "desc" {
                self.warn(format!("The element `{}` in a text is ignored", n.name.chars().take(40).collect::<String>()));
            }
        }
        Ok(())
    }

    fn image(&mut self, i: usize, parent: &Context) -> Result<(), String> {
        let href = self.nodes[i].attr("href").unwrap_or("").trim();
        let data = href.strip_prefix("data:").and_then(|d| d.split_once(',')).filter(|(kind, _)| kind.ends_with(";base64") && !kind.contains("svg"));
        let Some(bytes) = data.and_then(|(_, d)| from_base64(d)) else {
            self.warn("An image is ignored, because its pixels are not in the file".into());
            return Ok(());
        };
        let picture = match crate::codecs_io::open_document_bytes(&bytes, "image") {
            Ok(d) => composite_doc(self.session, &d),
            Err(e) => {
                self.warn(format!("An image is ignored: {e}"));
                return Ok(());
            }
        };
        let natural = (picture.w as f64, picture.h as f64);
        let f = |r: &Self, name: &str, of: f64| r.len(i, name, of, parent);
        let (x, y) = (f(self, "x", parent.view.0).unwrap_or(0.0), f(self, "y", parent.view.1).unwrap_or(0.0));
        let (w, h) = match (f(self, "width", parent.view.0), f(self, "height", parent.view.1)) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * natural.1 / natural.0),
            (None, Some(h)) => (h * natural.0 / natural.1, h),
            _ => natural,
        };
        if w <= 0.0 || h <= 0.0 {
            return Ok(());
        }
        let Some(mut c) = self.apply(i, parent, Some(Bounds::new(x, y, x + w, y + h)))? else { return Ok(()) };
        let ratio = self.nodes[i].attr("preserveAspectRatio").unwrap_or("");
        let m = fit_box((0.0, 0.0, natural.0, natural.1), (x, y, w, h), ratio).then(c.m);
        if ratio.contains("slice") {
            c.add_clip(&Path::rect(x, y, w, h).transform(c.m));
        }
        let Some((pixels, px, py)) = place(&picture, m, self.w, self.h) else { return Ok(()) };
        let name = self.name(i);
        self.out.push(SvgLayer {
            name,
            content: Content::Image(pixels, px, py),
            opacity: c.opacity,
            blend: c.blend,
            visible: c.style.visible,
            clip: c.clip,
            mask: c.mask,
        });
        Ok(())
    }
}

/// Puts an image into the document. A move by complete pixels keeps the pixels.
fn place(s: &Surface, m: Matrix, doc_w: u32, doc_h: u32) -> Option<(Surface, i32, i32)> {
    let v: [f64; 6] = m.into();
    let whole = |v: f64| (v - v.round()).abs() < 1e-6 && v.abs() < 1e6;
    if (v[0] - 1.0).abs() < 1e-9 && v[1].abs() < 1e-9 && v[2].abs() < 1e-9 && (v[3] - 1.0).abs() < 1e-9 && whole(v[4]) && whole(v[5]) {
        return Some((s.clone(), v[4].round() as i32, v[5].round() as i32));
    }
    let back = m.inverse()?;
    let area = Path::rect(0.0, 0.0, s.w as f64, s.h as f64).transform(m);
    let b = area.bounds()?.intersect(Bounds::new(0.0, 0.0, doc_w as f64, doc_h as f64));
    if b.is_empty() {
        return None;
    }
    let (x0, y0) = (b.x0.floor(), b.y0.floor());
    let window = Window { x: x0 as i32, y: y0 as i32, w: (b.x1.ceil() - x0).max(1.0) as u32, h: (b.y1.ceil() - y0).max(1.0) as u32 };
    let cover = area.coverage(Matrix::IDENTITY, window);
    let mut out = Surface::blank(window.w, window.h);
    // More samples in a pixel when the image becomes smaller.
    let n = (back.max_scale().ceil() as usize).clamp(1, 8);
    use rayon::prelude::*;
    out.data.par_chunks_exact_mut(window.w as usize * 4).enumerate().for_each(|(row, line)| {
        for (col, px) in line.chunks_exact_mut(4).enumerate() {
            let k = cover[row * window.w as usize + col] as f64;
            if k <= 0.0 {
                continue;
            }
            let mut sum = [0.0f64; 4];
            for j in 0..n * n {
                let p = pt(x0 + col as f64 + ((j % n) as f64 + 0.5) / n as f64, y0 + row as f64 + ((j / n) as f64 + 0.5) / n as f64);
                let q = back.apply(p) - pt(0.5, 0.5);
                let (fx, fy) = (q.x - q.x.floor(), q.y - q.y.floor());
                for (dx, dy, w) in
                    [(0.0, 0.0, (1.0 - fx) * (1.0 - fy)), (1.0, 0.0, fx * (1.0 - fy)), (0.0, 1.0, (1.0 - fx) * fy), (1.0, 1.0, fx * fy)]
                {
                    let x = (q.x.floor() + dx).clamp(0.0, s.w as f64 - 1.0) as usize;
                    let y = (q.y.floor() + dy).clamp(0.0, s.h as f64 - 1.0) as usize;
                    let c = &s.data[(y * s.w as usize + x) * 4..][..4];
                    let a = c[3] as f64 * w;
                    sum[0] += c[0] as f64 * a;
                    sum[1] += c[1] as f64 * a;
                    sum[2] += c[2] as f64 * a;
                    sum[3] += a;
                }
            }
            if sum[3] > 0.0 {
                for i in 0..3 {
                    px[i] = (sum[i] / sum[3]).round() as u8;
                }
                px[3] = (sum[3] / (n * n) as f64 * k).round() as u8;
            }
        }
    });
    Some((out, window.x, window.y))
}

impl SvgLayer {
    /// The layer with its pixels, its clip path and its shape.
    fn into_layer(self, w: u32, h: u32) -> Result<(Layer, Option<Path>, Option<ShapeLayer>), String> {
        let mut l = Layer::new_raster(0, self.name.as_bytes(), 1, 1, Rgba8::transparent());
        let mut shape = None;
        match self.content {
            Content::Shape(s) => {
                (l.pixels, l.offset_x, l.offset_y) = s.render(w, h)?;
                shape = Some(s);
            }
            Content::Image(p, x, y) => (l.pixels, l.offset_x, l.offset_y) = (p, x, y),
        }
        l.opacity = (self.opacity * 255.0).round() as u8;
        l.blend = self.blend;
        l.flags.visible = self.visible;
        if let Some(m) = self.mask {
            l.has_mask = true;
            l.flags.mask_enabled = true;
            l.mask = m;
        }
        Ok((l, self.clip, shape))
    }
}

/// Applies a clip path to the pixels, for tiles and masks that have no vector masks.
fn clip_pixels(mut l: Layer, clip: Option<&Path>, w: u32, h: u32) -> Layer {
    if let Some(p) = clip {
        let m = p.mask(w, h);
        let (lw, x0, y0) = (l.pixels.w as usize, l.offset_x, l.offset_y);
        for (i, px) in l.pixels.data.chunks_exact_mut(4).enumerate() {
            let (x, y) = (x0 + (i % lw) as i32, y0 + (i / lw) as i32);
            let inside = x >= 0 && y >= 0 && x < w as i32 && y < h as i32;
            let k = if inside { m.data[y as usize * w as usize + x as usize] as u32 } else { 0 };
            px[3] = ((px[3] as u32 * k + 127) / 255) as u8;
        }
    }
    l
}

/// Adds the layers to the open document. The caller adds the undo step.
pub fn add_layers(session: &mut StudioSession, doc: SvgDoc) -> Result<Vec<u32>, String> {
    let (w, h) = (session.doc.w, session.doc.h);
    let mut ids = Vec::new();
    for s in doc.shapes {
        let name = s.name.clone();
        // Masks have the size of the file. The document can have a different size.
        let mask = s.mask.as_ref().map(|m| resize_mask(m, w, h));
        let (mut l, clip, shape) = SvgLayer { mask, ..s }.into_layer(w, h)?;
        let id = match shape {
            Some(shape) => {
                let id = add_shape_layer(session, &name, shape)?;
                if let Some(new) = session.doc.layers.iter_mut().find(|n| n.id == id) {
                    (new.opacity, new.blend, new.flags, new.has_mask) = (l.opacity, l.blend, l.flags, l.has_mask);
                    std::mem::swap(&mut new.mask, &mut l.mask);
                }
                id
            }
            None => {
                session.doc.add_layer(l);
                session.doc.layers.last().map_or(0, |l| l.id)
            }
        };
        if let Some(path) = clip {
            session.v5.vector.masks.insert(id, Arc::new(VectorMask::new(path)));
            redraw_mask(session, id);
        }
        ids.push(id);
    }
    session.dirty = true;
    Ok(ids)
}

fn resize_mask(m: &Mask8, w: u32, h: u32) -> Mask8 {
    let mut out = Mask8::new(w, h, 0);
    let n = m.w.min(w) as usize;
    for y in 0..m.h.min(h) as usize {
        let (a, b) = (y * w as usize, y * m.w as usize);
        out.data[a..a + n].copy_from_slice(&m.data[b..b + n]);
    }
    out
}

/// Opens an SVG file as a new document. `None`: the file is not SVG.
pub fn open(session: &mut StudioSession, name: &str, bytes: &[u8]) -> Option<Result<(), String>> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    let text = head.trim_start_matches('\u{feff}').trim_start();
    if !name.to_ascii_lowercase().ends_with(".svg") && !(text.starts_with('<') && text.contains("<svg")) {
        return None;
    }
    Some(import(bytes).and_then(|doc| {
        // The layers are made in a separate session. An error leaves the open document.
        let mut next = StudioSession::new_blank(name, doc.w, doc.h, Rgba8::transparent());
        let ids = add_layers(&mut next, doc)?;
        if !ids.is_empty() {
            next.doc.layers.retain(|l| ids.contains(&l.id));
            next.doc.active_layer = next.doc.layers.len().saturating_sub(1);
        }
        let (shapes, masks) = (next.v5.vector.shapes.clone(), next.v5.vector.masks.clone());
        let drawn = std::mem::take(&mut next.vector_masks);
        session.replace_document(std::mem::replace(&mut next.doc, Document::new(1, 1, Rgba8::transparent())), name, None);
        session.v5.vector.shapes = shapes;
        session.v5.vector.masks = masks;
        session.vector_masks = drawn;
        Ok(())
    }))
}
