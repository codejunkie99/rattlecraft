//! What the interface needs to know about layers: position, size, order, names and icons.

use rattlecraft_engine::doc::{AdjustmentParams, Document, Layer, LayerKind, ShapeKind};
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::studio5::vector::simple;
use rune::Icon;

use crate::geometry::Rect;
use crate::ui::icons;

pub fn name(l: &Layer) -> String {
    String::from_utf8_lossy(&l.name).into_owned()
}

/// The part of a surface that is not transparent. The search starts at the edges, so it is fast for a full layer.
pub fn opaque_rect(s: &Surface) -> Option<Rect> {
    let (w, h) = (s.w as usize, s.h as usize);
    let row = |y: usize| &s.data[y * w * 4..(y + 1) * w * 4];
    let used = |y: &usize| row(*y).chunks_exact(4).any(|p| p[3] > 0);
    let top = (0..h).find(used)?;
    let bottom = (top..h).rev().find(used)? + 1;
    let (mut left, mut right) = (w, 0);
    for y in top..bottom {
        let line = row(y);
        if let Some(x) = line[..left * 4].chunks_exact(4).position(|p| p[3] > 0) {
            left = x;
        }
        if let Some(x) = line[right * 4..].chunks_exact(4).rposition(|p| p[3] > 0) {
            right += x + 1;
        }
    }
    (right > left).then(|| Rect::new(left as f32, top as f32, (right - left) as f32, (bottom - top) as f32))
}

/// The layer and all layers inside it, if it is a group.
pub fn family(doc: &Document, id: u32) -> Vec<u32> {
    let mut out = vec![id];
    let mut next = 0;
    while next < out.len() {
        let parent = out[next];
        out.extend(doc.layers.iter().filter(|l| l.parent_id == parent && l.id != parent && !out.contains(&l.id)).map(|l| l.id).collect::<Vec<_>>());
        next += 1;
    }
    out
}

/// How deep a layer is inside groups. A wrong parent gives zero.
pub fn depth(doc: &Document, l: &Layer) -> usize {
    let mut n = 0;
    let mut at = l.parent_id;
    while at != 0 && n < 16 {
        match doc.layers.iter().find(|p| p.id == at && p.kind == LayerKind::Group) {
            Some(p) => {
                n += 1;
                at = p.parent_id;
            }
            None => break,
        }
    }
    n
}

pub fn position(l: &Layer) -> [i32; 2] {
    if l.kind == LayerKind::Shape { [l.shape.x, l.shape.y] } else { [l.offset_x, l.offset_y] }
}

pub fn set_position(l: &mut Layer, p: [i32; 2]) {
    if l.kind == LayerKind::Shape {
        (l.shape.x, l.shape.y) = (p[0], p[1]);
    } else {
        (l.offset_x, l.offset_y) = (p[0], p[1]);
    }
}

/// The place of the visible content of a layer in the document. A group has the size of its content.
pub fn bounds(doc: &Document, id: u32) -> Option<Rect> {
    let l = &doc.layers[doc.find_layer_index(id)?];
    match l.kind {
        LayerKind::Shape => Some(Rect::new(l.shape.x as f32, l.shape.y as f32, l.shape.w as f32, l.shape.h as f32)),
        LayerKind::Group => {
            let parts: Vec<[f32; 2]> = family(doc, id).into_iter().skip(1).filter_map(|c| bounds(doc, c)).flat_map(|r| r.corners()).collect();
            Rect::around(&parts)
        }
        _ if l.has_pixels => opaque_rect(&l.pixels).map(|r| Rect::new(r.x + l.offset_x as f32, r.y + l.offset_y as f32, r.w, r.h)),
        _ => None,
    }
}

/// The highest visible layer with a pixel at this position.
pub fn at(doc: &Document, p: [i32; 2]) -> Option<usize> {
    (0..doc.layers.len()).rev().find(|i| {
        let l = &doc.layers[*i];
        if !l.flags.visible {
            return false;
        }
        match l.kind {
            LayerKind::Shape => {
                let d = simple::draw(&l.shape, doc.w, doc.h);
                // A thin line is easier to find with some pixels around it.
                let reach = if l.shape.kind == ShapeKind::Line { 2 } else { 0 };
                let shows = |x: i32, y: i32| {
                    x >= 0 && y >= 0 && (x as u32) < d.pixels.w && (y as u32) < d.pixels.h && d.pixels.get_pixel(x as u32, y as u32).a > 12
                };
                (-reach..=reach).any(|dy| (-reach..=reach).any(|dx| shows(p[0] - d.x + dx, p[1] - d.y + dy)))
            }
            _ if l.has_pixels => {
                let (x, y) = (p[0] - l.offset_x, p[1] - l.offset_y);
                x >= 0 && y >= 0 && (x as u32) < l.pixels.w && (y as u32) < l.pixels.h && l.pixels.get_pixel(x as u32, y as u32).a > 12
            }
            _ => false,
        }
    })
}

pub fn kind_label(l: &Layer) -> &'static str {
    match l.kind {
        LayerKind::Raster => "Pixel layer",
        LayerKind::Group => "Group",
        LayerKind::Adjustment => adjustment(&l.adjustment).1,
        LayerKind::Fill => "Fill layer",
        LayerKind::Text => "Type layer",
        LayerKind::Shape => "Shape layer",
        LayerKind::SmartObject => "Smart object",
    }
}

pub fn kind_icon(l: &Layer) -> &'static Icon {
    match l.kind {
        LayerKind::Raster => &icons::IMAGE,
        LayerKind::Group => &icons::FOLDER,
        LayerKind::Adjustment => adjustment(&l.adjustment).0,
        LayerKind::Fill => &icons::BUCKET,
        LayerKind::Text => &icons::TYPE,
        LayerKind::Shape => shape_icon(l.shape.kind),
        LayerKind::SmartObject => &icons::SMART_OBJECT,
    }
}

pub fn shape_icon(k: ShapeKind) -> &'static Icon {
    match k {
        ShapeKind::Rect => &icons::RECT,
        ShapeKind::RoundedRect => &icons::ROUND_RECT,
        ShapeKind::Ellipse => &icons::ELLIPSE,
        ShapeKind::Triangle => &icons::TRIANGLE,
        ShapeKind::Polygon => &icons::POLYGON,
        ShapeKind::Star => &icons::STAR,
        ShapeKind::Line => &icons::LINE,
    }
}

pub fn adjustment(a: &AdjustmentParams) -> (&'static Icon, &'static str) {
    use AdjustmentParams::*;
    match a {
        BrightnessContrast { .. } => (&icons::BRIGHTNESS, "Brightness/Contrast"),
        Levels { .. } => (&icons::LEVELS, "Levels"),
        Curves { .. } => (&icons::CURVES, "Curves"),
        Exposure { .. } => (&icons::EXPOSURE, "Exposure"),
        Vibrance { .. } => (&icons::VIBRANCE, "Vibrance"),
        HueSaturation { .. } => (&icons::HUE, "Hue/Saturation"),
        ColorBalance { .. } => (&icons::BALANCE, "Color Balance"),
        BlackWhite { .. } => (&icons::BLACK_WHITE, "Black & White"),
        PhotoFilter { .. } => (&icons::PHOTO_FILTER, "Photo Filter"),
        ChannelMixer { .. } => (&icons::MIXER, "Channel Mixer"),
        Invert => (&icons::INVERT, "Invert"),
        Posterize { .. } => (&icons::POSTERIZE, "Posterize"),
        Threshold { .. } => (&icons::THRESHOLD, "Threshold"),
        GradientMap { .. } => (&icons::GRADIENT_MAP, "Gradient Map"),
        SelectiveColor { .. } => (&icons::SELECTIVE_COLOR, "Selective Color"),
        ColorLookup { .. } => (&icons::LUT, "Color Lookup"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::color::Rgba8;

    #[test]
    fn the_opaque_part_is_exact() {
        let mut s = Surface::blank(20, 12);
        assert_eq!(opaque_rect(&s), None);
        s.set_pixel(5, 3, Rgba8::white());
        assert_eq!(opaque_rect(&s), Some(Rect::new(5.0, 3.0, 1.0, 1.0)));
        s.set_pixel(17, 10, Rgba8::white());
        s.set_pixel(2, 7, Rgba8::white());
        assert_eq!(opaque_rect(&s), Some(Rect::new(2.0, 3.0, 16.0, 8.0)));
        assert_eq!(opaque_rect(&Surface::new(4, 4, Rgba8::white())), Some(Rect::new(0.0, 0.0, 4.0, 4.0)));
    }

    #[test]
    fn a_group_contains_the_layers_inside_its_groups() {
        let mut d = Document::new(40, 40, Rgba8::transparent());
        d.layers.clear();
        for (id, parent, kind) in [(1, 0, LayerKind::Raster), (2, 3, LayerKind::Raster), (3, 4, LayerKind::Group), (4, 0, LayerKind::Group)] {
            let mut l = Layer::new_raster(id, b"x", 4, 4, Rgba8::white());
            (l.id, l.parent_id, l.kind, l.offset_x) = (id, parent, kind, id as i32 * 5);
            d.layers.push(l);
        }
        let mut f = family(&d, 4);
        f.sort();
        assert_eq!(f, [2, 3, 4]);
        assert_eq!(depth(&d, &d.layers[1]), 2);
        assert_eq!(bounds(&d, 4), Some(Rect::new(10.0, 0.0, 4.0, 4.0)));
        assert_eq!(at(&d, [6, 1]), Some(0));
    }
}
