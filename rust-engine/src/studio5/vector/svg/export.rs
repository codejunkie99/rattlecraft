//! Writes the document as SVG. Shapes and text stay vectors. Pixels become embedded PNG images.

use super::xml::escape;
use super::{css_blend, to_base64};
use crate::codecs_io::{ExportFormat, encode_surface_format};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::compositor::composite_doc;
use crate::studio5::vector::boolean::unite;
use crate::studio5::vector::geom::{Bounds, Matrix, pt};
use crate::studio5::vector::layer::{Gradient, Paint, ShapeLayer, Spread};
use crate::studio5::vector::path::{Builder, FillRule, Path};
use crate::studio5::vector::pathdata::format_number;
use crate::studio5::vector::shapes::Shape;
use crate::studio5::vector::state::shape_data;
use crate::studio5::vector::stroke::{Align, Cap, Join, to_path};
use crate::text_engine::{TextAlign, TypeLayerSpec};

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Decimal places of coordinates.
    pub precision: usize,
    pub minify: bool,
}

struct Writer {
    o: Options,
    defs: String,
    body: String,
    count: usize,
    ids: Vec<String>,
    warnings: Vec<String>,
}

/// The complete document as SVG, with a list of parts that became pixels.
pub fn export(session: &StudioSession, o: &Options) -> Result<(String, Vec<String>), String> {
    let doc = &session.doc;
    let mut w = Writer::new(*o);
    // A layer that depends on the pixels below it has no SVG form. Everything up to this layer
    // becomes one image, so the result has the correct colors.
    let last = doc.layers.iter().rposition(|l| l.flags.visible && needs_backdrop(l));
    let mut from = 0;
    if let Some(i) = last {
        let mut below = copy_document(doc);
        below.layers.truncate(i + 1);
        w.image(&composite_doc(session, &below), 0, 0, "")?;
        w.warnings.push(format!("The layers up to `{}` became one image, because SVG has no form for this layer", name_of(&doc.layers[i])));
        from = i + 1;
    }
    w.layers(session, 0, from, 0)?;
    // Saved paths are not visible. They stay available for other programs.
    let paths = &session.v5.vector.paths;
    if !paths.is_empty() {
        let mut text = String::new();
        for p in paths.iter().filter(|p| !p.path.is_empty()) {
            let id = w.id(&p.name);
            let d = w.path_data(&p.path);
            text.push_str(&format!("<path id=\"{id}\" d=\"{d}\"/>"));
            w.newline(&mut text);
        }
        w.defs.push_str(&text);
    }
    Ok((w.finish(doc.w, doc.h, &session.title), w.warnings))
}

/// Shape layers without a document, for the image trace.
pub fn shapes_to_svg(doc_w: u32, doc_h: u32, layers: &[(String, ShapeLayer)]) -> Result<String, String> {
    let mut w = Writer::new(Options { precision: 2, minify: false });
    for (name, l) in layers {
        let id = w.id(name);
        w.shape(l, &format!(" id=\"{id}\""))?;
    }
    Ok(w.finish(doc_w, doc_h, "Trace"))
}

fn name_of(l: &Layer) -> String {
    String::from_utf8_lossy(&l.name).into_owned()
}

fn copy_document(doc: &Document) -> Document {
    let mut d = Document::new(doc.w, doc.h, Rgba8::transparent());
    d.layers = doc.layers.clone();
    d.active_layer = 0;
    d
}

fn needs_backdrop(l: &Layer) -> bool {
    l.kind == LayerKind::Adjustment || l.flags.clipped || css_blend(l.blend).is_none()
}

impl Writer {
    fn new(o: Options) -> Self {
        Self { o, defs: String::new(), body: String::new(), count: 0, ids: Vec::new(), warnings: Vec::new() }
    }

    fn n(&self, v: f64) -> String {
        format_number(v, self.o.precision, self.o.minify)
    }

    fn newline(&self, s: &mut String) {
        if !self.o.minify {
            s.push('\n');
        }
    }

    /// A valid and unique id from a layer name.
    fn id(&mut self, name: &str) -> String {
        let mut id: String = name.chars().take(80).map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        if !id.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') {
            id.insert(0, '_');
        }
        let mut unique = id.clone();
        let mut k = 2;
        while self.ids.contains(&unique) {
            unique = format!("{id}-{k}");
            k += 1;
        }
        self.ids.push(unique.clone());
        unique
    }

    fn new_ref(&mut self, kind: &str) -> String {
        self.count += 1;
        self.id(&format!("{kind}{}", self.count))
    }

    fn path_data(&self, p: &Path) -> String {
        p.to_svg(self.o.precision, self.o.minify)
    }

    fn finish(&self, w: u32, h: u32, title: &str) -> String {
        let nl = if self.o.minify { "" } else { "\n" };
        let defs = if self.defs.is_empty() { String::new() } else { format!("<defs>{nl}{}</defs>{nl}", self.defs) };
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">{nl}<title>{}</title>{nl}{defs}{}</svg>{nl}",
            escape(title),
            self.body
        )
    }

    fn layers(&mut self, session: &StudioSession, parent: u32, from: usize, depth: u32) -> Result<(), String> {
        let doc = &session.doc;
        for i in from..doc.layers.len() {
            let l = &doc.layers[i];
            // A child of a group that is not in the output belongs to the top level.
            let known =
                l.parent_id != 0 && l.parent_id != l.id && doc.layers[from..].iter().any(|g| g.id == l.parent_id && g.kind == LayerKind::Group);
            if (if known { l.parent_id } else { 0 }) != parent || depth > 32 {
                continue;
            }
            self.layer(session, l, from, depth)?;
        }
        Ok(())
    }

    fn layer(&mut self, session: &StudioSession, l: &Layer, from: usize, depth: u32) -> Result<(), String> {
        let v = &session.v5.vector;
        let name = name_of(l);
        let id = self.id(&name);
        let mut attrs = format!(" id=\"{id}\"");
        if !l.flags.visible {
            attrs.push_str(" display=\"none\"");
        }
        let has_effects = (l.effects.effects_enabled && l.effects.has_any()) || session.ext_styles.contains_key(&l.id);
        let isolated = has_effects || !(l.has_pixels || matches!(l.kind, LayerKind::Group | LayerKind::Raster | LayerKind::Shape));
        // The compositor draws an isolated layer with its masks and opacity.
        if !isolated || l.kind == LayerKind::Group {
            let alpha = l.opacity as f64 / 255.0 * if l.kind == LayerKind::Group { 1.0 } else { l.fill_opacity as f64 / 255.0 };
            if alpha < 1.0 {
                attrs.push_str(&format!(" opacity=\"{}\"", format_number(alpha, 4, self.o.minify)));
            }
            if let Some(m) = v.masks.get(&l.id).filter(|m| m.enabled) {
                let plain = m.density >= 1.0 && m.feather <= 0.0 && !m.inverted;
                if plain {
                    let p = if m.path.components().len() > 1 { unite(&m.path)? } else { m.path.clone() };
                    let (r, d) = (self.new_ref("clip"), self.path_data(&p));
                    let rule = if p.rule == FillRule::EvenOdd { " clip-rule=\"evenodd\"" } else { "" };
                    self.defs.push_str(&format!("<clipPath id=\"{r}\"><path d=\"{d}\"{rule}/></clipPath>"));
                    attrs.push_str(&format!(" clip-path=\"url(#{r})\""));
                }
            }
            let soft =
                session.vector_masks.get(&l.id).filter(|_| v.masks.get(&l.id).is_none_or(|m| m.density < 1.0 || m.feather > 0.0 || m.inverted));
            let mut mask: Option<crate::rt_core::raster::Mask8> = soft.cloned();
            if l.has_mask && l.flags.mask_enabled {
                match &mut mask {
                    Some(m) if m.data.len() == l.mask.data.len() => {
                        m.data.iter_mut().zip(&l.mask.data).for_each(|(a, &b)| *a = ((*a as u32 * b as u32 + 127) / 255) as u8)
                    }
                    _ => mask = Some(l.mask.clone()),
                }
            }
            if let Some(m) = mask {
                let mut s = Surface::blank(m.w, m.h);
                s.data.chunks_exact_mut(4).zip(&m.data).for_each(|(p, &v)| p.copy_from_slice(&[255, 255, 255, v]));
                let r = self.new_ref("mask");
                let image = self.image_tag(&s, 0, 0, "")?;
                self.defs.push_str(&format!(
                    "<mask id=\"{r}\" maskUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"{}\" height=\"{}\">{image}</mask>",
                    m.w, m.h
                ));
                attrs.push_str(&format!(" mask=\"url(#{r})\""));
            }
        }
        if let Some(b) = css_blend(l.blend).filter(|b| *b != "normal") {
            attrs.push_str(&format!(" style=\"mix-blend-mode:{b}\""));
        }
        if l.kind == LayerKind::Group {
            self.body.push_str(&format!("<g{attrs}>"));
            self.layers(session, l.id, from, depth + 1)?;
            self.body.push_str("</g>");
        } else if isolated {
            let mut one = copy_document(&session.doc);
            let mut only = l.clone();
            only.blend = crate::rt_core::color::BlendMode::Normal;
            only.flags.visible = true;
            only.parent_id = 0;
            one.layers = vec![only];
            self.image(&composite_doc(session, &one), 0, 0, &attrs)?;
            if has_effects {
                self.warnings.push(format!("The layer `{name}` became an image with its effects"));
            }
        } else if let Some(s) = shape_data(session, l) {
            let mut s = (*s).clone();
            let d = (l.offset_x - s.offset.0, l.offset_y - s.offset.1);
            if d != (0, 0) {
                s.transform(Matrix::translate(d.0 as f64, d.1 as f64))?;
            }
            self.shape(&s, &attrs)?;
        } else if let Some(t) = session.type_specs.get(&l.id).filter(|_| l.kind == LayerKind::Text) {
            let d = self.path_data(&text_path(t).transform(Matrix::translate(l.offset_x as f64, l.offset_y as f64)));
            let c = t.color;
            let label = escape(&t.text);
            self.body.push_str(&format!("<path{attrs} aria-label=\"{label}\" d=\"{d}\"{}/>", self.color("fill", [c.r, c.g, c.b, c.a])));
        } else {
            self.image(&l.pixels, l.offset_x, l.offset_y, &attrs)?;
        }
        let mut body = std::mem::take(&mut self.body);
        self.newline(&mut body);
        self.body = body;
        Ok(())
    }

    /// An image element without the transparent border.
    fn image_tag(&self, s: &Surface, x: i32, y: i32, attrs: &str) -> Result<String, String> {
        let b = s.opaque_bounds();
        if b.w == 0 || b.h == 0 {
            return Ok(if attrs.is_empty() { String::new() } else { format!("<g{attrs}/>") });
        }
        let mut part = Surface::blank(b.w, b.h);
        let (row, width) = (b.w as usize * 4, s.w as usize * 4);
        for (i, line) in part.data.chunks_exact_mut(row).enumerate() {
            let at = (b.y as usize + i) * width + b.x as usize * 4;
            line.copy_from_slice(&s.data[at..at + row]);
        }
        let png = encode_surface_format(&part, ExportFormat::Png, 100)?;
        Ok(format!(
            "<image{attrs} x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" href=\"data:image/png;base64,{}\"/>",
            x + b.x as i32,
            y + b.y as i32,
            b.w,
            b.h,
            to_base64(&png)
        ))
    }

    fn image(&mut self, s: &Surface, x: i32, y: i32, attrs: &str) -> Result<(), String> {
        let tag = self.image_tag(s, x, y, attrs)?;
        self.body.push_str(&tag);
        Ok(())
    }

    fn color(&self, name: &str, c: [u8; 4]) -> String {
        let mut s = format!(" {name}=\"#{:02x}{:02x}{:02x}\"", c[0], c[1], c[2]);
        if c[3] < 255 {
            s.push_str(&format!(" {name}-opacity=\"{}\"", format_number(c[3] as f64 / 255.0, 4, self.o.minify)));
        }
        s
    }

    fn matrix(&self, m: Matrix) -> String {
        let v = <[f64; 6]>::from(m).map(|v| format_number(v, self.o.precision.max(3) + 3, self.o.minify));
        format!("matrix({})", v.join(" "))
    }

    fn paint(&mut self, name: &str, p: &Paint, b: Bounds) -> Result<String, String> {
        Ok(match p {
            Paint::None => format!(" {name}=\"none\""),
            Paint::Solid { color } => self.color(name, *color),
            Paint::Gradient(g) => {
                let r = self.new_ref("gradient");
                let text = self.gradient(g, b, &r);
                self.defs.push_str(&text);
                format!(" {name}=\"url(#{r})\"")
            }
            Paint::Pattern(t) => {
                let mut s = Surface::blank(t.w, t.h);
                if s.data.len() != t.pixels.len() {
                    return Ok(format!(" {name}=\"none\""));
                }
                s.data.copy_from_slice(&t.pixels);
                let r = self.new_ref("pattern");
                let image = self.image_tag(&s, 0, 0, "")?;
                let m = self.matrix(t.matrix);
                self.defs.push_str(&format!(
                    "<pattern id=\"{r}\" patternUnits=\"userSpaceOnUse\" width=\"{}\" height=\"{}\" patternTransform=\"{m}\">{image}</pattern>",
                    t.w, t.h
                ));
                format!(" {name}=\"url(#{r})\"")
            }
        })
    }

    fn gradient(&self, g: &Gradient, b: Bounds, id: &str) -> String {
        let spread = match g.spread {
            Spread::Pad => "",
            Spread::Reflect => " spreadMethod=\"reflect\"",
            Spread::Repeat => " spreadMethod=\"repeat\"",
        };
        let stops: String = g
            .stops
            .iter()
            .map(|(t, c)| {
                format!(
                    "<stop offset=\"{}\"{}/>",
                    format_number(*t, 5, self.o.minify),
                    self.color("stop-color", *c).replace("stop-color-opacity", "stop-opacity")
                )
            })
            .collect();
        let m = self.matrix(g.placed(b));
        let (tag, geometry) =
            if g.radial { ("radialGradient", "cx=\"0\" cy=\"0\" r=\"1\"") } else { ("linearGradient", "x1=\"0\" y1=\"0\" x2=\"1\" y2=\"0\"") };
        format!("<{tag} id=\"{id}\" gradientUnits=\"userSpaceOnUse\" {geometry} gradientTransform=\"{m}\"{spread}>{stops}</{tag}>")
    }

    fn shape(&mut self, s: &ShapeLayer, attrs: &str) -> Result<(), String> {
        let mut path = s.path()?;
        let bounds = path.bounds().unwrap_or(Bounds::new(0.0, 0.0, 0.0, 0.0));
        if path.components().len() > 1 {
            path = unite(&path)?;
        }
        // Simple live shapes keep their type, so they stay editable after an import.
        let element = match &s.items[..] {
            [i] if i.matrix == Matrix::IDENTITY => match &i.shape {
                Shape::Rectangle { x, y, w, h, radii } if radii.iter().all(|r| *r == radii[0] && r * 2.0 <= w.min(*h)) => {
                    let r = if radii[0] > 0.0 { format!(" rx=\"{}\"", self.n(radii[0])) } else { String::new() };
                    Some(format!("rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"{r}", self.n(*x), self.n(*y), self.n(*w), self.n(*h)))
                }
                Shape::Ellipse { x, y, w, h } => Some(format!(
                    "ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\"",
                    self.n(x + w * 0.5),
                    self.n(y + h * 0.5),
                    self.n(w * 0.5),
                    self.n(h * 0.5)
                )),
                _ => None,
            },
            _ => None,
        };
        let element = element.unwrap_or_else(|| format!("path d=\"{}\"", self.path_data(&path)));
        let rule = if path.rule == FillRule::EvenOdd { " fill-rule=\"evenodd\"" } else { "" };
        let fill = self.paint("fill", &s.fill, bounds)?;
        let Some(k) = s.stroke.as_ref().filter(|k| k.style.width > 0.0) else {
            self.body.push_str(&format!("<{element}{attrs}{fill}{rule}/>"));
            return Ok(());
        };
        let t = &k.style;
        let paint = self.paint("stroke", &k.paint, bounds)?;
        if t.align == Align::Center && t.profile.len() < 2 && t.arrow_start <= 0.0 && t.arrow_end <= 0.0 {
            let mut line = format!("{paint} stroke-width=\"{}\"", self.n(t.width));
            match t.cap {
                Cap::Butt => {}
                Cap::Round => line.push_str(" stroke-linecap=\"round\""),
                Cap::Square => line.push_str(" stroke-linecap=\"square\""),
            }
            match t.join {
                Join::Miter => line.push_str(&format!(" stroke-miterlimit=\"{}\"", self.n(t.miter_limit))),
                Join::Round => line.push_str(" stroke-linejoin=\"round\""),
                Join::Bevel => line.push_str(" stroke-linejoin=\"bevel\""),
            }
            if !t.dashes.is_empty() {
                let d: Vec<String> = t.dashes.iter().map(|d| self.n(*d)).collect();
                line.push_str(&format!(" stroke-dasharray=\"{}\" stroke-dashoffset=\"{}\"", d.join(" "), self.n(t.dash_offset)));
            }
            self.body.push_str(&format!("<{element}{attrs}{fill}{rule}{line}/>"));
        } else {
            // SVG has only centered strokes with one width. Other strokes become a second path.
            let d = self.path_data(&to_path(&path, t)?);
            let paint = paint.replace(" stroke=", " fill=").replace(" stroke-opacity=", " fill-opacity=");
            self.body.push_str(&format!("<g{attrs}><{element}{fill}{rule}/><path d=\"{d}\"{paint}/></g>"));
        }
        Ok(())
    }
}

/// The outlines of a type layer, at the positions of the text engine.
pub fn text_path(t: &TypeLayerSpec) -> Path {
    let px = t.size_px.clamp(6.0, 400.0);
    let mut b = Builder::new();
    let Ok(face) = ttf_parser::Face::parse(t.font.font_bytes(), 0) else { return Path::new() };
    let scale = px / face.units_per_em() as f32;
    let step = (px * t.line_height.clamp(0.8, 3.0)).round();
    let ascent = face.ascender() as f32 * scale;
    for (i, line) in t.text.split('\n').enumerate() {
        let glyphs: Vec<_> = line.chars().map(|c| face.glyph_index(c).unwrap_or_default()).collect();
        let advance = |g| face.glyph_hor_advance(g).unwrap_or(0) as f32 * scale + t.tracking;
        let width: f32 = glyphs.iter().map(|&g| advance(g)).sum();
        let mut x = t.x as f32
            - match t.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => width * 0.5,
                TextAlign::Right => width,
            };
        let y = (t.y as f32 + ascent + i as f32 * step).round();
        for g in glyphs {
            face.outline_glyph(g, &mut Glyph { b: &mut b, x: x.round() as f64, y: y as f64, scale: scale as f64 });
            x += advance(g);
        }
    }
    b.finish(FillRule::NonZero)
}

/// Adds the outline of one glyph to a path.
pub struct Glyph<'a> {
    pub b: &'a mut Builder,
    pub x: f64,
    pub y: f64,
    pub scale: f64,
}

impl Glyph<'_> {
    fn p(&self, x: f32, y: f32) -> crate::studio5::vector::geom::Pt {
        pt(self.x + x as f64 * self.scale, self.y - y as f64 * self.scale)
    }
}

impl ttf_parser::OutlineBuilder for Glyph<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.b.move_to(p);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.b.line_to(p);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (c, p) = (self.p(cx, cy), self.p(x, y));
        self.b.quad_to(c, p);
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        let (a, b, p) = (self.p(ax, ay), self.p(bx, by), self.p(x, y));
        self.b.cubic_to(a, b, p);
    }
    fn close(&mut self) {
        self.b.close();
    }
}
