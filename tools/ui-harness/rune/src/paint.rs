//! The painter: from the laid out tree to an image.

use std::collections::HashSet;

use crate::color::Color;
use crate::el::Kind;
use crate::layout::{Rect, Tree};
use crate::path::{Cap, Join, Polyline, StrokeStyle, stroke};
use crate::raster::{Area, Clip, Paint, RoundBox, Surface};
use crate::shape::{Shape, ShapeItem};
use crate::style::LineCap;
use crate::{svg, text};

pub(crate) struct Options<'a> {
    pub scale: f32,
    /// The elements that show their hover color.
    pub hovered: &'a HashSet<usize>,
    /// The layout report compares the text color with the picture below the text.
    pub draw_text: bool,
}

pub(crate) fn paint(tree: &Tree, size: (f32, f32), options: &Options) -> Surface {
    let width = (size.0 * options.scale).round().max(1.0) as usize;
    let height = (size.1 * options.scale).round().max(1.0) as usize;
    let mut painter = Painter { tree, options, surface: Surface::new(width, height, [0.0, 0.0, 0.0, 1.0]) };
    let clip = Clip { area: painter.surface.area(), rounded: Vec::new() };
    if !tree.items.is_empty() {
        painter.item(0, &clip);
    }
    painter.surface
}

struct Painter<'a> {
    tree: &'a Tree,
    options: &'a Options<'a>,
    surface: Surface,
}

fn paint_of(color: Color) -> Paint {
    color.encoded()
}

impl Painter<'_> {
    /// The box of an element with its edges on device pixels.
    fn device(&self, r: &Rect, radius: f32) -> RoundBox {
        let s = self.options.scale;
        RoundBox::new((r.x * s).round(), (r.y * s).round(), (r.right() * s).round(), (r.bottom() * s).round(), radius * s)
    }

    fn item(&mut self, index: usize, clip: &Clip) {
        let tree = self.tree;
        let item = &tree.items[index];
        let style = &item.style;
        let scale = self.options.scale;
        let shape = self.device(&item.rect, style.radius);

        if let Some(shadow) = style.shadow.filter(|s| s.color.is_visible()) {
            let dy = shadow.dy * scale;
            let moved = RoundBox { y0: shape.y0 + dy, y1: shape.y1 + dy, ..shape };
            self.surface.draw_shadow(moved, shadow.blur * 0.5 * scale, paint_of(shadow.color), clip);
        }
        let fill = if self.options.hovered.contains(&index) { style.hover.or(style.fill) } else { style.fill };
        if let Some(color) = fill.filter(|c| c.is_visible()) {
            self.surface.fill_box(shape, paint_of(color), clip);
        }
        if let Some((pixels, _)) = &style.image
            && let Some(image) = &pixels.image
        {
            let target = [shape.x0, shape.y0, shape.x1, shape.y1];
            if shape.radius > 0.0 {
                let mut inner = clip.clone();
                inner.rounded.push(shape);
                self.surface.draw_image(image, target, style.image_filter, &inner);
            } else {
                self.surface.draw_image(image, target, style.image_filter, clip);
            }
        }
        if let Some((widths, color)) = style.border.filter(|(_, c)| c.is_visible()) {
            self.border(shape, widths, color, clip);
        }
        if let Some(drawing) = &style.shape {
            self.shape(drawing, &item.rect, clip);
        }
        match &item.kind {
            Kind::Box => {}
            Kind::Canvas(drawing) => self.shape(drawing, &item.rect, clip),
            Kind::Icon(icon, _) => {
                let size = item.rect.w.min(item.rect.h) * scale;
                let mask = svg::render(icon.name, icon.body, icon.view, size, [0.0, 0.0]);
                self.surface.draw_mask(&mask, shape.x0 as i32, shape.y0 as i32, paint_of(item.color), clip);
            }
            Kind::Text(_) => {
                if self.options.draw_text {
                    self.text(index, clip);
                }
            }
        }

        if item.children.is_empty() {
            return;
        }
        let inner;
        let child_clip = if item.clips() {
            let radius = style.clip.unwrap_or(style.radius);
            let area = shape.area();
            let mut rounded = clip.rounded.clone();
            if radius > 0.0 {
                rounded.push(self.device(&item.rect, radius));
            }
            inner = Clip { area: clip.area.intersect(area), rounded };
            &inner
        } else {
            clip
        };
        if child_clip.area.is_empty() {
            return;
        }
        for &child in &item.children {
            self.item(child, child_clip);
        }
    }

    fn border(&mut self, shape: RoundBox, widths: [f32; 4], color: Color, clip: &Clip) {
        let scale = self.options.scale;
        // A border that is visible has at least one device pixel.
        let w = widths.map(|w| if w > 0.0 { (w * scale).round().max(1.0) } else { 0.0 });
        let inner = RoundBox::new(
            shape.x0 + w[3],
            shape.y0 + w[0],
            (shape.x1 - w[1]).max(shape.x0 + w[3]),
            (shape.y1 - w[2]).max(shape.y0 + w[0]),
            (shape.radius - w.iter().copied().fold(0.0, f32::max)).max(0.0),
        );
        self.surface.fill_ring(shape, inner, paint_of(color), clip);
    }

    fn shape(&mut self, shape: &Shape, at: &Rect, clip: &Clip) {
        let s = self.options.scale;
        let map = |p: [f32; 2]| [(at.x + p[0]) * s, (at.y + p[1]) * s];
        for item in &shape.items {
            match item {
                ShapeItem::Rect { rect: [x, y, w, h], color } => {
                    let (a, b) = (map([*x, *y]), map([x + w, y + h]));
                    let target = RoundBox::new(a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1]), 0.0);
                    self.surface.fill_box(target, paint_of(*color), clip);
                }
                ShapeItem::Stroke { points, closed, width, cap, color } => {
                    let line = Polyline { points: points.iter().map(|&p| map(p)).collect(), closed: *closed };
                    let cap = match cap {
                        LineCap::Butt => Cap::Butt,
                        LineCap::Round => Cap::Round,
                    };
                    let join = if cap == Cap::Round { Join::Round } else { Join::Miter };
                    let mut pieces = Vec::new();
                    stroke(&line, StrokeStyle { width: width * s, cap, join }, &mut pieces);
                    self.surface.fill_polygons(&pieces, paint_of(*color), clip);
                }
            }
        }
    }

    fn text(&mut self, index: usize, clip: &Clip) {
        let item = &self.tree.items[index];
        let Some(layout) = &item.text else { return };
        let s = self.options.scale;
        let paint = paint_of(item.color);
        for (i, line) in layout.lines.iter().enumerate() {
            // The small offset makes the result for exact halves stable.
            let top = ((item.rect.y + layout.line_height * i as f32) * s + 0.001).round();
            let baseline = (top + layout.baseline(s)) as i32;
            let start = item.rect.x * s;
            for glyph in &line.glyphs {
                let x = start + glyph.x * s;
                let steps = (x * text::PHASES).round();
                let whole = (steps / text::PHASES).floor();
                let phase = (steps - whole * text::PHASES) as u8;
                let mask = text::glyph_mask(*glyph, layout.size * s, phase);
                if mask.width > 0 {
                    self.surface.draw_mask(&mask, whole as i32, baseline, paint, clip);
                }
            }
        }
    }
}

/// The area of an element in device pixels, for code that reads the picture.
pub(crate) fn device_area(rect: &Rect, scale: f32, surface: &Surface) -> Area {
    Area {
        x0: (rect.x * scale).floor() as i32,
        y0: (rect.y * scale).floor() as i32,
        x1: (rect.right() * scale).ceil() as i32,
        y1: (rect.bottom() * scale).ceil() as i32,
    }
    .intersect(surface.area())
}
