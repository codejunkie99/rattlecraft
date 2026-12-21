//! Gradients in descriptors, and contour curves.

use super::color;
use crate::studio5::compositor::style::{Contour, GradientFill, GradientStop, GradientStyle};
use crate::studio5::descriptor::{Descriptor, Item};

/// Positions in a gradient go from 0 to 4096.
const SCALE: f32 = 4096.0;

pub fn percent(v: f32) -> Item {
    Item::Unit(*b"#Prc", round(v * 100.0))
}

pub fn pixels(v: f32) -> Item {
    Item::Unit(*b"#Pxl", round(v))
}

pub fn angle(v: f32) -> Item {
    Item::Unit(*b"#Ang", round(v))
}

/// Removes the noise of the conversion from `f32`, so that 35 % is 35 and not 34.999999.
fn round(v: f32) -> f64 {
    if v.is_finite() { (v as f64 * 1e4).round() / 1e4 } else { 0.0 }
}

pub fn enumeration(kind: &str, value: &str) -> Item {
    Item::Enum(kind.into(), value.into())
}

pub fn text(s: &str) -> Item {
    Item::Text(s.into())
}

const STYLES: [(GradientStyle, &str); 5] = [
    (GradientStyle::Linear, "Lnr "),
    (GradientStyle::Radial, "Rdl "),
    (GradientStyle::Angle, "Angl"),
    (GradientStyle::Reflected, "Rflc"),
    (GradientStyle::Diamond, "Dmnd"),
];

/// Reads the color stops and the opacity stops of a gradient object into one list.
///
/// The two lists can have different positions, and a midpoint bends the ramp between two
/// stops. The result has a stop at each position and at each midpoint that is not 50 %, so a
/// linear ramp between the stops gives the same colors. Stops with the color "foreground" or
/// "background" use black and white.
pub fn stops_from(d: &Descriptor) -> Vec<GradientStop> {
    let list = |key: &str| -> Vec<(f32, f32, &Descriptor)> {
        let mut v: Vec<_> = d
            .list(key)
            .unwrap_or(&[])
            .iter()
            .filter_map(|i| match i {
                Item::Descriptor(d) => {
                    let pos = d.number("Lctn").unwrap_or(0.0) as f32 / SCALE;
                    let mid = d.number("Mdpn").unwrap_or(50.0) as f32 / 100.0;
                    Some((if pos.is_finite() { pos.clamp(0.0, 1.0) } else { 0.0 }, mid.clamp(0.0, 1.0), d))
                }
                _ => None,
            })
            .collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v
    };
    let mut colors: Vec<(f32, [f32; 3])> = Vec::new();
    for (i, (pos, mid, c)) in list("Clrs").into_iter().enumerate() {
        let rgb = match c.enumeration("Type") {
            Some("FrgC") => [0; 3],
            Some("BckC") => [255; 3],
            _ => c.descriptor("Clr ").and_then(color::from_descriptor).unwrap_or([0; 3]),
        }
        .map(|v| v as f32);
        push(&mut colors, i, pos, mid, rgb);
    }
    if colors.is_empty() {
        // A noise gradient has ranges of colors and no stops. Show the center of the ranges.
        let center = |i: usize| {
            let v = |k: &str| match d.list(k).and_then(|l| l.get(i)) {
                Some(Item::Int(v)) => *v as f32,
                _ => 50.0,
            };
            (v("Mnm ") + v("Mxm ")) / 2.0 * 2.55
        };
        let c = [center(0), center(1), center(2)];
        colors = vec![(0.0, c), (1.0, c)];
    }
    let mut opacity: Vec<(f32, [f32; 3])> = Vec::new();
    for (i, (pos, mid, o)) in list("Trns").into_iter().enumerate() {
        let v = o.number("Opct").unwrap_or(100.0) as f32 / 100.0;
        push(&mut opacity, i, pos, mid, [v; 3]);
    }
    if opacity.is_empty() {
        opacity.push((0.0, [1.0; 3]));
    }
    let mut positions: Vec<f32> = colors.iter().chain(&opacity).map(|s| s.0).collect();
    positions.sort_by(f32::total_cmp);
    positions.dedup();
    let mut out = Vec::with_capacity(positions.len());
    for pos in positions {
        // Two stops at the same position make a hard edge. Keep both.
        let same = |v: &[(f32, [f32; 3])]| -> Vec<[f32; 3]> { v.iter().filter(|s| s.0 == pos).map(|s| s.1).collect() };
        let (mut c, mut o) = (same(&colors), same(&opacity));
        if c.is_empty() {
            c.push(at(&colors, pos));
        }
        if o.is_empty() {
            o.push(at(&opacity, pos));
        }
        let ends = |v: &[[f32; 3]]| [v[0], v[v.len() - 1]];
        let (c, o) = (ends(&c), ends(&o));
        for i in 0..if c[0] == c[1] && o[0] == o[1] { 1 } else { 2 } {
            out.push(GradientStop { pos, color: c[i].map(|v| v.round().clamp(0.0, 255.0) as u8), opacity: o[i][0].clamp(0.0, 1.0) });
        }
    }
    out
}

/// Adds a stop, and before it a stop at the midpoint when this point is not in the center.
fn push(list: &mut Vec<(f32, [f32; 3])>, i: usize, pos: f32, mid: f32, v: [f32; 3]) {
    if i > 0
        && (mid - 0.5).abs() > 0.001
        && let Some(&(p, c)) = list.last()
    {
        list.push((p + (pos - p) * mid, [0, 1, 2].map(|k| (c[k] + v[k]) / 2.0)));
    }
    list.push((pos, v));
}

fn at(list: &[(f32, [f32; 3])], pos: f32) -> [f32; 3] {
    let after = list.partition_point(|s| s.0 <= pos);
    match (after.checked_sub(1).and_then(|i| list.get(i)), list.get(after)) {
        (Some(a), Some(b)) => {
            let t = if b.0 > a.0 { (pos - a.0) / (b.0 - a.0) } else { 0.0 };
            [0, 1, 2].map(|i| a.1[i] + (b.1[i] - a.1[i]) * t)
        }
        (Some(s), None) | (None, Some(s)) => s.1,
        (None, None) => [0.0; 3],
    }
}

pub fn stops_to(stops: &[GradientStop], smoothness: f32, name: &str) -> Descriptor {
    let place =
        |d: Descriptor, s: &GradientStop| d.with("Lctn", Item::Int((s.pos.clamp(0.0, 1.0) * SCALE).round() as i32)).with("Mdpn", Item::Int(50));
    let colors = stops
        .iter()
        .map(|s| {
            let d = Descriptor::new("Clrt").with("Clr ", color::to_descriptor(s.color)).with("Type", enumeration("Clry", "UsrS"));
            Item::Descriptor(place(d, s))
        })
        .collect();
    let opacity = stops.iter().map(|s| Item::Descriptor(place(Descriptor::new("TrnS").with("Opct", percent(s.opacity)), s)));
    let mut d = Descriptor::new("Grdn");
    // Photoshop gives the class a readable name.
    d.name = "Gradient".into();
    d.with("Nm  ", text(name))
        .with("GrdF", enumeration("GrdF", "CstS"))
        .with("Intr", Item::Double(round(smoothness.clamp(0.0, 1.0) * SCALE)))
        .with("Clrs", Item::List(colors))
        .with("Trns", Item::List(opacity.collect()))
}

/// Reads the gradient keys of an overlay, of a stroke or of a fill layer.
pub fn fill_from(d: &Descriptor) -> Option<GradientFill> {
    let g = d.descriptor("Grad")?;
    let n = |k: &str, default: f32| d.number(k).map(|v| v as f32).filter(|v| v.is_finite()).unwrap_or(default);
    Some(GradientFill {
        stops: stops_from(g),
        style: style_from(d),
        angle_deg: n("Angl", 90.0),
        scale: n("Scl ", 100.0) / 100.0,
        reverse: d.bool("Rvrs").unwrap_or(false),
        align_with_layer: d.bool("Algn").unwrap_or(true),
        dither: d.bool("Dthr").unwrap_or(false),
        smoothness: g.number("Intr").map_or(0.0, |v| (v as f32 / SCALE).clamp(0.0, 1.0)),
    })
}

fn style_from(d: &Descriptor) -> GradientStyle {
    let id = d.enumeration("Type").unwrap_or("Lnr ");
    STYLES.iter().find(|s| s.1 == id).map_or(GradientStyle::Linear, |s| s.0)
}

/// Adds the keys that [`fill_from`] reads.
pub fn fill_to(d: Descriptor, g: &GradientFill) -> Descriptor {
    let style = STYLES.iter().find(|s| s.0 == g.style).map_or("Lnr ", |s| s.1);
    d.with("Grad", Item::Descriptor(stops_to(&g.stops, g.smoothness, "Custom")))
        .with("Angl", angle(g.angle_deg))
        .with("Type", enumeration("GrdT", style))
        .with("Rvrs", Item::Bool(g.reverse))
        .with("Dthr", Item::Bool(g.dither))
        .with("Algn", Item::Bool(g.align_with_layer))
        .with("Scl ", percent(g.scale))
}

/// Reads a contour object. A straight line gives an empty contour.
pub fn contour_from(d: Option<&Descriptor>) -> Contour {
    let points: Vec<(f32, f32)> = d
        .and_then(|d| d.list("Crv "))
        .unwrap_or(&[])
        .iter()
        .filter_map(|p| match p {
            Item::Descriptor(p) => {
                let v = |k: &str| Some((p.number(k)? as f32 / 255.0).clamp(0.0, 1.0)).filter(|v| v.is_finite());
                Some((v("Hrzn")?, v("Vrtc")?))
            }
            _ => None,
        })
        .collect();
    if points.len() < 2 || points == [(0.0, 0.0), (1.0, 1.0)] { Contour::default() } else { Contour(points) }
}

pub fn contour_to(c: &Contour) -> Item {
    let line = [(0.0, 0.0), (1.0, 1.0)];
    let (name, points) = if c.0.is_empty() { ("Linear", &line[..]) } else { ("Custom", &c.0[..]) };
    let list = points
        .iter()
        .map(|(x, y)| {
            let v = |v: f32| Item::Double(round(v * 255.0));
            Item::Descriptor(Descriptor::new("CrPt").with("Hrzn", v(*x)).with("Vrtc", v(*y)))
        })
        .collect();
    Item::Descriptor(Descriptor::new("ShpC").with("Nm  ", text(name)).with("Crv ", Item::List(list)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(pos: i32, mid: i32, key: &str, v: Item) -> Item {
        Item::Descriptor(Descriptor::new("x").with(key, v).with("Lctn", Item::Int(pos)).with("Mdpn", Item::Int(mid)))
    }

    #[test]
    fn color_and_opacity_stops_become_one_list() {
        let d = Descriptor::new("Grdn")
            .with(
                "Clrs",
                Item::List(vec![stop(4096, 25, "Clr ", color::to_descriptor([200, 100, 0])), stop(0, 50, "Clr ", color::to_descriptor([0, 0, 0]))]),
            )
            .with(
                "Trns",
                Item::List(vec![stop(0, 50, "Opct", percent(1.0)), stop(2048, 50, "Opct", percent(0.0)), stop(2048, 50, "Opct", percent(0.5))]),
            );
        let s = stops_from(&d);
        let got: Vec<_> = s.iter().map(|s| (s.pos, s.color[0], s.opacity)).collect();
        // The midpoint of the colors is at 25 %. The hard edge at 50 % has two stops.
        assert_eq!(got, [(0.0, 0, 1.0), (0.25, 100, 0.5), (0.5, 133, 0.0), (0.5, 133, 0.5), (1.0, 200, 0.5)]);
        // A second conversion does not change the list.
        assert_eq!(stops_from(&stops_to(&s, 0.0, "x")), s);
    }

    #[test]
    fn damaged_gradients_have_safe_values() {
        assert_eq!(stops_from(&Descriptor::new("Grdn")).len(), 2);
        let d = Descriptor::new("Grdn").with("Clrs", Item::List(vec![stop(-90000, 900, "Clr ", Item::Bool(true)), Item::Int(3)]));
        assert_eq!(stops_from(&d), [GradientStop { pos: 0.0, color: [0; 3], opacity: 1.0 }]);
        assert!(fill_from(&Descriptor::new("GrFl")).is_none());
    }

    #[test]
    fn a_contour_returns_to_the_same_points() {
        for c in [Contour::default(), Contour(vec![(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)])] {
            let Item::Descriptor(d) = contour_to(&c) else { unreachable!() };
            let back = contour_from(Some(&d));
            assert_eq!(back.0.len(), c.0.len());
            assert!(back.0.iter().zip(&c.0).all(|(a, b)| (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4));
        }
        assert_eq!(contour_from(None), Contour::default());
    }
}
