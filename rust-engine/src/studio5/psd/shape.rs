//! Live shapes with a stroke: the blocks `vstk` (stroke), `vscg` (fill) and `vogk` (parameters)
//! together with the path in `vmsk` or `vsms`.

use super::bytes::Put;
use super::color::{decode_colors, encode_colors};
use super::model::{Blocks, LayerRecord};
use super::path::{Knot, Operation, PathData, Subpath as FilePath};
use crate::studio5::descriptor::{Descriptor, Item};
use crate::studio5::vector::geom::{Matrix, Pt, pt};
use crate::studio5::vector::layer::{Paint, ShapeItem, ShapeLayer, ShapeStroke};
use crate::studio5::vector::path::{Anchor, AnchorKind, FillRule, Path, PathOp, Subpath};
use crate::studio5::vector::shapes::Shape;
use crate::studio5::vector::stroke::{Align, Cap, Join, StrokeStyle};

const SIDES: [&str; 4] = ["Left", "Top ", "Rght", "Btom"];
const RADII: [&str; 4] = ["topLeft", "topRight", "bottomRight", "bottomLeft"];

fn color(d: &Descriptor) -> Option<Paint> {
    let c = d.descriptor("Clr ")?;
    let part = |k: &str| c.number(k).map(|v| v.round().clamp(0.0, 255.0) as u8);
    Some(Paint::solid([part("Rd  ")?, part("Grn ")?, part("Bl  ")?, 255]))
}

/// The opacity of the stroke with 256 levels.
fn alpha(d: &Descriptor) -> u8 {
    (d.number("strokeStyleOpacity").unwrap_or(100.0).clamp(0.0, 100.0) * 2.55).round() as u8
}

/// A length in pixels.
fn length(d: &Descriptor, key: &str, ppi: f64) -> Option<f64> {
    let v = match d.get(key)? {
        Item::Unit(u, v) if u == b"#Pnt" => v * ppi / 72.0,
        Item::Unit(_, v) | Item::Double(v) => *v,
        _ => return None,
    };
    (v.is_finite() && v.abs() < 1e5).then_some(v)
}

/// The path of the file in pixels of the document.
fn read_path(p: &PathData, size: (u32, u32)) -> Path {
    let at = |v: (f64, f64)| pt(v.0 * size.0 as f64, v.1 * size.1 as f64);
    let anchor = |k: &Knot| {
        let kind = if k.linked { AnchorKind::Smooth } else { AnchorKind::Corner };
        Anchor { p: at(k.anchor), h_in: at(k.before), h_out: at(k.after), kind }
    };
    let subpaths = p.subpaths.iter().map(|s| Subpath {
        anchors: s.knots.iter().map(anchor).collect(),
        closed: s.closed,
        op: match s.operation {
            Operation::Same => None,
            Operation::Exclude => Some(PathOp::Exclude),
            Operation::Combine => Some(PathOp::Combine),
            Operation::Subtract => Some(PathOp::Subtract),
            Operation::Intersect => Some(PathOp::Intersect),
        },
    });
    let rule = if p.subpaths.first().is_some_and(|s| s.non_zero) { FillRule::NonZero } else { FillRule::EvenOdd };
    Path { subpaths: subpaths.collect(), rule }
}

fn write_path(p: &Path, size: (u32, u32)) -> PathData {
    let at = |v: Pt| (v.x / size.0.max(1) as f64, v.y / size.1.max(1) as f64);
    let knot = |a: &Anchor| Knot { before: at(a.h_in), anchor: at(a.p), after: at(a.h_out), linked: a.kind == AnchorKind::Smooth };
    let subpaths = p.subpaths.iter().enumerate().map(|(i, s)| FilePath {
        closed: s.closed,
        operation: match s.op {
            None if i > 0 => Operation::Same,
            None | Some(PathOp::Combine) => Operation::Combine,
            Some(PathOp::Exclude) => Operation::Exclude,
            Some(PathOp::Subtract) => Operation::Subtract,
            Some(PathOp::Intersect) => Operation::Intersect,
        },
        non_zero: p.rule == FillRule::NonZero,
        knots: s.anchors.iter().map(knot).collect(),
    });
    PathData { subpaths: subpaths.collect(), initial_fill: false }
}

/// The parameters of a rectangle or an ellipse. Other shapes use their path.
fn parameters(rec: &LayerRecord, path: &Path) -> Option<Shape> {
    let (d, _) = Descriptor::parse_versioned(rec.blocks.block(b"vogk")?.get(4..)?).ok()?;
    let [Item::Descriptor(k)] = d.list("keyDescriptorList")? else { return None };
    // A path with more parts, or with changed points, has more than the parameters give.
    if path.subpaths.len() != 1 || k.bool("keyShapeInvalidated") == Some(true) {
        return None;
    }
    let b = k.descriptor("keyOriginShapeBBox")?;
    let [left, top, right, bottom] = SIDES.map(|s| b.number(s).filter(|v| v.is_finite() && v.abs() < 1e6));
    let (x, y) = (left?, top?);
    let (w, h) = (right? - x, bottom? - y);
    if w <= 0.0 || h <= 0.0 || k.get("Trnf").is_some() {
        return None;
    }
    let radii = k.descriptor("keyOriginRRectRadii").map_or([0.0; 4], |r| RADII.map(|n| r.number(n).unwrap_or(0.0).clamp(0.0, 1e5)));
    match k.number("keyOriginType")? as i32 {
        1 | 2 => Some(Shape::Rectangle { x, y, w, h, radii }),
        5 => Some(Shape::Ellipse { x, y, w, h }),
        _ => None,
    }
}

/// The shape of a layer with a solid fill and a solid stroke. `offset` is the place of its
/// pixels. `None`: the layer stays a pixel layer, and the blocks stay in the file.
pub fn read(rec: &LayerRecord, path: &PathData, fill: &[u8], offset: (i32, i32), size: (u32, u32), depth: u16) -> Option<ShapeLayer> {
    let (mut s, _) = Descriptor::parse_versioned(rec.blocks.block(b"vstk")?).ok()?;
    let (mut fill, _) = Descriptor::parse_versioned(fill).ok()?;
    decode_colors(&mut s, depth);
    decode_colors(&mut fill, depth);
    let ppi = s.number("strokeStyleResolution").filter(|v| (1.0..1e5).contains(v)).unwrap_or(72.0);
    let fill = match s.bool("fillEnabled") {
        Some(false) => Paint::None,
        _ => color(&fill)?,
    };
    let width = length(&s, "strokeStyleLineWidth", ppi)?.max(0.0);
    let dashes = s.list("strokeStyleLineDashSet").unwrap_or_default().iter();
    let style = StrokeStyle {
        width,
        cap: match s.enumeration("strokeStyleLineCapType") {
            Some("strokeStyleRoundCap") => Cap::Round,
            Some("strokeStyleSquareCap") => Cap::Square,
            _ => Cap::Butt,
        },
        join: match s.enumeration("strokeStyleLineJoinType") {
            Some("strokeStyleRoundJoin") => Join::Round,
            Some("strokeStyleBevelJoin") => Join::Bevel,
            _ => Join::Miter,
        },
        align: match s.enumeration("strokeStyleLineAlignment") {
            Some("strokeStyleAlignInside") => Align::Inside,
            Some("strokeStyleAlignOutside") => Align::Outside,
            _ => Align::Center,
        },
        miter_limit: s.number("strokeStyleMiterLimit").filter(|v| (1.0..1e4).contains(v)).unwrap_or(4.0),
        // The file has factors of the line width.
        dashes: dashes.filter_map(|i| if let Item::Unit(_, v) = i { Some(v.clamp(0.0, 1e4) * width) } else { None }).collect(),
        dash_offset: length(&s, "strokeStyleLineDashOffset", ppi).unwrap_or(0.0),
        ..Default::default()
    };
    let stroke = match s.bool("strokeEnabled") {
        Some(true) => {
            let mut paint = color(s.descriptor("strokeStyleContent")?)?;
            if let Paint::Solid { color } = &mut paint {
                color[3] = alpha(&s);
            }
            Some(ShapeStroke { style, paint })
        }
        _ => None,
    };
    let path = read_path(path, size);
    path.check().ok()?;
    let shape = parameters(rec, &path).unwrap_or(Shape::Path { path });
    Some(ShapeLayer { items: vec![ShapeItem { shape, matrix: Matrix::IDENTITY, op: PathOp::Combine }], fill, stroke, offset })
}

fn solid(p: &Paint) -> Option<Descriptor> {
    let Paint::Solid { color: [r, g, b, _] } = p else { return None };
    let part = |v: &u8| Item::Double(f64::from(*v));
    let c = Descriptor::new("RGBC").with("Rd  ", part(r)).with("Grn ", part(g)).with("Bl  ", part(b));
    Some(Descriptor::new("solidColorLayer").with("Clr ", Item::Descriptor(c)))
}

/// Writes a shape. `false`: the file format or this module has no form for the paint, and the
/// record did not change.
pub fn write(rec: &mut LayerRecord, l: &ShapeLayer, size: (u32, u32), wide: bool, depth: u16) -> Result<bool, String> {
    let black = Paint::solid([0, 0, 0, 255]);
    let paint = l.stroke.as_ref().map_or(&black, |s| &s.paint);
    let fill = solid(if l.fill == Paint::None { &black } else { &l.fill });
    let (Some(mut fill), Some(mut line)) = (fill, solid(paint)) else { return Ok(false) };
    encode_colors(&mut fill, depth);
    encode_colors(&mut line, depth);
    let style = l.stroke.as_ref().map(|s| s.style.clone()).unwrap_or_default();
    let px = |v: f64| Item::Unit(*b"#Pxl", v);
    let name = |t: &str, v: &str| Item::Enum(t.into(), v.into());
    let old = rec.blocks.block(b"vstk").and_then(|d| Descriptor::parse_versioned(d).ok()).map(|d| d.0);
    let mut s = old.unwrap_or_else(|| {
        Descriptor::new("strokeStyle")
            .with("strokeStyleVersion", Item::Int(2))
            .with("strokeStyleScaleLock", Item::Bool(false))
            .with("strokeStyleStrokeAdjust", Item::Bool(false))
            .with("strokeStyleBlendMode", name("BlnM", "Nrml"))
            .with("strokeStyleOpacity", Item::Unit(*b"#Prc", 100.0))
            .with("strokeStyleResolution", Item::Double(72.0))
    });
    s.set("strokeEnabled", Item::Bool(l.stroke.is_some()));
    s.set("fillEnabled", Item::Bool(l.fill != Paint::None));
    s.set("strokeStyleLineWidth", px(style.width));
    s.set("strokeStyleLineDashOffset", px(style.dash_offset));
    s.set("strokeStyleMiterLimit", Item::Double(style.miter_limit));
    let cap = match style.cap {
        Cap::Butt => "strokeStyleButtCap",
        Cap::Round => "strokeStyleRoundCap",
        Cap::Square => "strokeStyleSquareCap",
    };
    let join = match style.join {
        Join::Miter => "strokeStyleMiterJoin",
        Join::Round => "strokeStyleRoundJoin",
        Join::Bevel => "strokeStyleBevelJoin",
    };
    let align = match style.align {
        Align::Center => "strokeStyleAlignCenter",
        Align::Inside => "strokeStyleAlignInside",
        Align::Outside => "strokeStyleAlignOutside",
    };
    s.set("strokeStyleLineCapType", name("strokeStyleLineCapType", cap));
    s.set("strokeStyleLineJoinType", name("strokeStyleLineJoinType", join));
    s.set("strokeStyleLineAlignment", name("strokeStyleLineAlignment", align));
    let factor = |v: &f64| Item::Unit(*b"#Nne", v / style.width.max(1e-6));
    s.set("strokeStyleLineDashSet", Item::List(style.dashes.iter().map(factor).collect()));
    s.set("strokeStyleContent", Item::Descriptor(line));
    if let Some(Paint::Solid { color: [.., a] }) = l.stroke.as_ref().map(|s| &s.paint)
        && *a != alpha(&s)
    {
        s.set("strokeStyleOpacity", Item::Unit(*b"#Prc", f64::from(*a) / 2.55));
    }

    let path = write_path(&l.path()?, size).write();
    let key = if rec.blocks.block(b"vsms").is_some() { b"vsms" } else { b"vmsk" };
    // The flags stay, for example "not linked".
    let flags = rec.blocks.block(key).and_then(|d| d.get(4..8)).map_or(vec![0; 4], |f| f.to_vec());
    let mut mask = vec![0, 0, 0, 3];
    mask.extend(flags);
    mask.extend(path);
    mask.pad(0, 4);
    rec.blocks.set_block(key, mask, wide);
    let mut out = Vec::new();
    s.write_versioned(&mut out);
    out.pad(0, 4);
    rec.blocks.set_block(b"vstk", out, wide);
    let mut out = b"SoCo".to_vec();
    fill.write_versioned(&mut out);
    out.pad(0, 4);
    rec.blocks.set_block(b"vscg", out, wide);
    for k in [b"SoCo", b"GdFl", b"PtFl"] {
        rec.blocks.remove_block(k);
    }

    let (kind, b, radii) = match l.items.as_slice() {
        [ShapeItem { shape: Shape::Rectangle { x, y, w, h, radii }, matrix, .. }] if *matrix == Matrix::IDENTITY => {
            (if *radii == [0.0; 4] { 1 } else { 2 }, [*x, *y, x + w, y + h], *radii)
        }
        [ShapeItem { shape: Shape::Ellipse { x, y, w, h }, matrix, .. }] if *matrix == Matrix::IDENTITY => (5, [*x, *y, x + w, y + h], [0.0; 4]),
        _ => {
            rec.blocks.remove_block(b"vogk");
            return Ok(true);
        }
    };
    let quad = |class: &str, names: [&str; 4], v: [f64; 4]| {
        let start = Descriptor::new(class).with("unitValueQuadVersion", Item::Int(1));
        Item::Descriptor(names.iter().zip(v).fold(start, |d, (n, v)| d.with(n, px(v))))
    };
    let mut k = Descriptor::new("null").with("keyOriginType", Item::Int(kind)).with("keyOriginResolution", Item::Double(72.0));
    if kind == 2 {
        k.set("keyOriginRRectRadii", quad("radii", RADII, radii));
    }
    k.set("keyOriginShapeBBox", quad("unitRect", SIDES, b));
    k.set("keyOriginIndex", Item::Int(0));
    let mut out = vec![0, 0, 0, 1];
    Descriptor::new("null").with("keyDescriptorList", Item::List(vec![Item::Descriptor(k)])).write_versioned(&mut out);
    out.pad(0, 4);
    rec.blocks.set_block(b"vogk", out, wide);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_with_a_stroke_survives_write_and_read() {
        let file = super::super::model::File::parse(&super::super::bytes::Blob::from(super::super::tests::file("layers.psd"))).unwrap();
        let style =
            StrokeStyle { width: 4.0, cap: Cap::Round, join: Join::Bevel, align: Align::Outside, dashes: vec![8.0, 4.0], ..Default::default() };
        let stroke = Some(ShapeStroke { style: StrokeStyle { miter_limit: 4.0, ..style }, paint: Paint::solid([1, 2, 3, 255]) });
        let shape = Shape::Rectangle { x: 10.0, y: 12.0, w: 40.0, h: 20.0, radii: [1.0, 2.0, 3.0, 4.0] };
        let l = ShapeLayer { offset: (6, 8), ..ShapeLayer::new(shape, Paint::solid([200, 100, 50, 255]), stroke) };
        let mut rec = file.records()[0].clone();
        assert!(write(&mut rec, &l, (128, 64), false, 8).unwrap());
        let path = PathData::parse(&rec.blocks.block(b"vmsk").unwrap()[8..]);
        let fill = rec.blocks.block(b"vscg").unwrap()[4..].to_vec();
        assert_eq!(read(&rec, &path, &fill, (6, 8), (128, 64), 8), Some(l));

        // The opacity of the stroke goes into the file, and the flags of the mask stay.
        let mut half = read(&rec, &path, &fill, (6, 8), (128, 64), 8).unwrap();
        half.stroke.as_mut().unwrap().paint = Paint::solid([1, 2, 3, 128]);
        let mut mask = rec.blocks.block(b"vmsk").unwrap().to_vec();
        mask[7] = 2;
        rec.blocks.set_block(b"vmsk", mask, false);
        assert!(write(&mut rec, &half, (128, 64), false, 8).unwrap());
        assert_eq!(read(&rec, &path, &fill, (6, 8), (128, 64), 8), Some(half));
        assert_eq!(rec.blocks.block(b"vmsk").unwrap()[7], 2);

        // The parameters do not describe a second subpath or a path with changed points.
        let is_path = |rec: &LayerRecord, path: &PathData| {
            let l = read(rec, path, &fill, (6, 8), (128, 64), 8).unwrap();
            matches!(&l.items[0].shape, Shape::Path { path: p } if p.subpaths.len() == path.subpaths.len())
        };
        let mut two = path.clone();
        two.subpaths.extend(path.subpaths.clone());
        assert!(!is_path(&rec, &path) && is_path(&rec, &two));
        let mut d = Descriptor::parse_versioned(&rec.blocks.block(b"vogk").unwrap()[4..]).unwrap().0;
        let Some(Item::List(list)) = d.get("keyDescriptorList").cloned() else { panic!("no list") };
        let [Item::Descriptor(k)] = &list[..] else { panic!("no parameters") };
        d.set("keyDescriptorList", Item::List(vec![Item::Descriptor(k.clone().with("keyShapeInvalidated", Item::Bool(true)))]));
        let mut out = vec![0, 0, 0, 1];
        d.write_versioned(&mut out);
        rec.blocks.set_block(b"vogk", out, false);
        assert!(is_path(&rec, &path));
    }
}
