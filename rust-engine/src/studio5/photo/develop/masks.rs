//! Local adjustments: masks from gradients, brush strokes and color or luminance ranges.
//!
//! All positions are parts of the image width and height (0..1), so a mask has the same place in
//! a preview and in the full image.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::studio5::photo::color::{SPACES, Transfer, lms_to_oklab, mul3, srgb8_to_oklab};
use crate::studio5::photo::fastmath::smoothstep;
use crate::studio5::photo::plane::Plane;

const MAX_MASKS: usize = 64;
const MAX_COMPONENTS: usize = 64;
const MAX_BRUSH_POINTS: usize = 50_000;
/// Rows of one parallel task of the brush.
const BAND: usize = 32;

macro_rules! local_adjust {
    ($($(#[$doc:meta])* $field:ident, $key:literal, $min:literal, $max:literal;)*) => {
        /// Changes inside a mask. Each value adds to the global value of the same name.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        pub struct LocalAdjust {
            $($(#[$doc])* #[serde(rename = $key)] pub $field: f32,)*
        }

        impl LocalAdjust {
            fn check(&self) -> Result<(), String> {
                $(if !($min..=$max).contains(&self.$field) {
                    return Err(format!("`masks`: `{}` must be between {} and {}", $key, $min, $max));
                })*
                Ok(())
            }
        }

        /// The keys of the local adjustments with their limits.
        pub const LOCAL_KEYS: &[(&str, f32, f32)] = &[$(($key, $min, $max)),*];
    };
}

local_adjust! {
    exposure, "exposure", -5.0, 5.0;
    contrast, "contrast", -100.0, 100.0;
    highlights, "highlights", -100.0, 100.0;
    shadows, "shadows", -100.0, 100.0;
    whites, "whites", -100.0, 100.0;
    blacks, "blacks", -100.0, 100.0;
    temperature, "temperature", -100.0, 100.0;
    tint, "tint", -100.0, 100.0;
    texture, "texture", -100.0, 100.0;
    clarity, "clarity", -100.0, 100.0;
    dehaze, "dehaze", -100.0, 100.0;
    vibrance, "vibrance", -100.0, 100.0;
    saturation, "saturation", -100.0, 100.0;
    /// Turns all hues by this angle in degrees.
    hue, "hue", -180.0, 180.0;
    sharpness, "sharpness", -100.0, 100.0;
    /// Noise reduction with the strength of the luminance slider.
    noise, "noise", 0.0, 100.0;
    /// Hue of a color overlay in degrees.
    color_hue, "colorHue", 0.0, 360.0;
    color_saturation, "colorSaturation", 0.0, 100.0;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MaskOp {
    #[default]
    Add,
    Subtract,
    Intersect,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct BrushStroke {
    /// Points as x, y.
    pub points: Vec<[f32; 2]>,
    /// Radius as a part of the long side of the image.
    pub size: f32,
    /// Width of the soft edge, 0 to 100.
    pub feather: f32,
    /// Strength of one stroke, 0 to 100. More strokes build up.
    pub flow: f32,
    /// Removes from the brush mask.
    pub erase: bool,
}

impl Default for BrushStroke {
    fn default() -> Self {
        Self { points: Vec::new(), size: 0.05, feather: 50.0, flow: 100.0, erase: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum MaskShape {
    /// The complete image.
    All,
    /// Full strength before the start line and no effect after the end line.
    Linear {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
    },
    /// An ellipse. `rx` is a part of the width and `ry` is a part of the height.
    Radial {
        x: f32,
        y: f32,
        rx: f32,
        ry: f32,
        #[serde(default)]
        angle: f32,
        #[serde(default = "half")]
        feather: f32,
    },
    Brush {
        strokes: Vec<BrushStroke>,
    },
    /// Pixels that are similar to one of the sRGB colors.
    ColorRange {
        colors: Vec<[u8; 3]>,
        #[serde(default = "half")]
        range: f32,
    },
    /// Pixels with a luminance between `low` and `high`, 0 to 100, with soft limits.
    LuminanceRange {
        low: f32,
        high: f32,
        #[serde(default = "ten")]
        low_falloff: f32,
        #[serde(default = "ten")]
        high_falloff: f32,
    },
}

fn half() -> f32 {
    50.0
}

fn ten() -> f32 {
    10.0
}

fn full() -> f32 {
    100.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskComponent {
    #[serde(flatten)]
    pub shape: MaskShape,
    #[serde(default)]
    pub op: MaskOp,
    #[serde(default)]
    pub invert: bool,
    /// Strength of this component, 0 to 100.
    #[serde(default = "full")]
    pub opacity: f32,
}

/// One mask with its adjustments.
///
/// The components apply from first to last. A list that starts with `subtract` or `intersect`
/// starts with the complete image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalMask {
    pub name: String,
    pub enabled: bool,
    pub invert: bool,
    /// Scales the adjustments, 0 to 200 percent.
    pub amount: f32,
    pub components: Vec<MaskComponent>,
    pub adjust: LocalAdjust,
}

impl Default for LocalMask {
    fn default() -> Self {
        Self { name: String::new(), enabled: true, invert: false, amount: 100.0, components: Vec::new(), adjust: LocalAdjust::default() }
    }
}

impl LocalMask {
    pub fn has_effect(&self) -> bool {
        let a = LocalAdjust { color_hue: 0.0, ..self.adjust };
        self.enabled && self.amount > 0.0 && (!self.components.is_empty() || self.invert) && a != LocalAdjust::default()
    }
}

/// Checks the ranges and the sizes of all masks.
pub fn validate(masks: &[LocalMask]) -> Result<(), String> {
    if masks.len() > MAX_MASKS {
        return Err(format!("`masks` can have {MAX_MASKS} entries"));
    }
    let mut points = 0;
    for m in masks {
        m.adjust.check()?;
        if !(0.0..=200.0).contains(&m.amount) {
            return Err("`masks`: `amount` must be between 0 and 200".into());
        }
        if m.components.len() > MAX_COMPONENTS {
            return Err(format!("`masks`: a mask can have {MAX_COMPONENTS} components"));
        }
        for c in &m.components {
            // Positions outside of the image are useful: a gradient can start there.
            let place = |v: &f32| (-10.0..=10.0).contains(v);
            let percent = |v: &f32| (0.0..=100.0).contains(v);
            let ok = percent(&c.opacity)
                && match &c.shape {
                    MaskShape::All => true,
                    MaskShape::Linear { x0, y0, x1, y1 } => [x0, y0, x1, y1].into_iter().all(place),
                    MaskShape::Radial { x, y, rx, ry, angle, feather } => {
                        [x, y].into_iter().all(place)
                            && [rx, ry].into_iter().all(|r| *r > 0.0 && place(r))
                            && (-360.0..=360.0).contains(angle)
                            && percent(feather)
                    }
                    MaskShape::Brush { strokes } => strokes.iter().all(|s| {
                        points += s.points.len();
                        s.points.iter().flatten().all(place) && s.size > 0.0 && s.size <= 1.0 && percent(&s.feather) && percent(&s.flow)
                    }),
                    MaskShape::ColorRange { colors, range } => colors.len() <= 32 && percent(range),
                    MaskShape::LuminanceRange { low, high, low_falloff, high_falloff } => {
                        [low, high, low_falloff, high_falloff].into_iter().all(percent)
                    }
                };
            if !ok {
                return Err("`masks`: a component has a value outside of its range".into());
            }
            if points > MAX_BRUSH_POINTS {
                return Err(format!("`masks`: the brush strokes can have {MAX_BRUSH_POINTS} points"));
            }
        }
    }
    Ok(())
}

/// The strength of a mask for each pixel, 0..1. `rgb` is the image in linear working light. The
/// color and luminance ranges read it.
pub fn rasterize(mask: &LocalMask, rgb: &[Plane; 3]) -> Plane {
    let (w, h) = (rgb[0].w, rgb[0].h);
    let starts_full = mask.components.first().is_some_and(|c| c.op != MaskOp::Add);
    let mut out = Plane::new(w, h, if starts_full { 1.0 } else { 0.0 });
    for c in &mask.components {
        let v = component(&c.shape, rgb);
        let k = c.opacity / 100.0;
        let (op, invert) = (c.op, c.invert);
        out.rows_mut(|y, row| {
            for (m, v) in row.iter_mut().zip(v.row(y)) {
                let v = if invert { 1.0 - v } else { *v };
                *m = match op {
                    MaskOp::Add => m.max(v * k),
                    MaskOp::Subtract => *m * (1.0 - v * k),
                    MaskOp::Intersect => *m * (1.0 - k + v * k),
                };
            }
        });
    }
    if mask.invert {
        out.data.par_iter_mut().with_min_len(8192).for_each(|v| *v = 1.0 - *v);
    }
    out
}

fn component(shape: &MaskShape, rgb: &[Plane; 3]) -> Plane {
    let (w, h) = (rgb[0].w, rgb[0].h);
    let (fw, fh) = (w as f32, h as f32);
    match shape {
        MaskShape::All => Plane::new(w, h, 1.0),
        MaskShape::Linear { x0, y0, x1, y1 } => {
            let (px, py) = (x0 * fw, y0 * fh);
            let (dx, dy) = (x1 * fw - px, y1 * fh - py);
            let l = dx * dx + dy * dy;
            Plane::from_fn(w, h, |x, y| {
                let t = (x as f32 + 0.5 - px) * dx + (y as f32 + 0.5 - py) * dy;
                // Two equal points give a hard limit instead of a division by zero.
                if l < 1e-6 { 1.0 } else { 1.0 - smoothstep(0.0, 1.0, t / l) }
            })
        }
        MaskShape::Radial { x, y, rx, ry, angle, feather } => {
            let (s, c) = angle.to_radians().sin_cos();
            let (cx, cy) = (x * fw, y * fh);
            let (rx, ry) = ((rx * fw).max(1e-3), (ry * fh).max(1e-3));
            // One pixel of soft edge, centered on the outline, avoids stairs and keeps the size.
            let half = (0.5 / rx.min(ry)).min(0.5);
            let (inner, outer) = (1.0 - feather / 100.0 - half, 1.0 + half);
            Plane::from_fn(w, h, |x, y| {
                let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let (u, v) = ((dx * c + dy * s) / rx, (dy * c - dx * s) / ry);
                1.0 - smoothstep(inner, outer, (u * u + v * v).sqrt())
            })
        }
        MaskShape::Brush { strokes } => {
            let mut m = Plane::new(w, h, 0.0);
            for s in strokes {
                stroke(&mut m, s);
            }
            m
        }
        MaskShape::ColorRange { colors, range } => {
            let targets: Vec<[f32; 3]> = colors.iter().map(|c| srgb8_to_oklab(*c)).collect();
            let outer = 0.04 + range / 100.0 * 0.26;
            let m = SPACES.work_to_lms;
            Plane::from_fn(w, h, |x, y| {
                let c = lms_to_oklab(mul3(&m, [rgb[0].at(x, y), rgb[1].at(x, y), rgb[2].at(x, y)]));
                let mut best = f32::MAX;
                for t in &targets {
                    // Lightness counts less, so that the light and dark parts of an object match.
                    let (dl, da, db) = ((c[0] - t[0]) * 0.4, c[1] - t[1], c[2] - t[2]);
                    best = best.min(dl * dl + da * da + db * db);
                }
                1.0 - smoothstep(outer * 0.35, outer, best.sqrt())
            })
        }
        MaskShape::LuminanceRange { low, high, low_falloff, high_falloff } => {
            let t = Transfer::get();
            let l = SPACES.luma;
            let (lo, hi) = (low.min(*high) / 100.0, low.max(*high) / 100.0);
            let (fl, fh) = ((low_falloff / 100.0).max(1e-3), (high_falloff / 100.0).max(1e-3));
            Plane::from_fn(w, h, |x, y| {
                let v = t.encode(l[0] * rgb[0].at(x, y) + l[1] * rgb[1].at(x, y) + l[2] * rgb[2].at(x, y));
                let below = if lo <= 0.0 { 1.0 } else { smoothstep(lo - fl, lo, v) };
                let above = if hi >= 1.0 { 1.0 } else { 1.0 - smoothstep(hi, hi + fh, v) };
                below * above
            })
        }
    }
}

/// Adds one brush stroke. The coverage depends on the distance from the line through the points.
fn stroke(m: &mut Plane, s: &BrushStroke) {
    let (w, h) = (m.w, m.h);
    let radius = (s.size * w.max(h) as f32).max(0.5);
    // One pixel of soft edge, centered on the outline, keeps the size of the stroke.
    let r = radius + 0.5;
    let pts: Vec<(f32, f32)> = s.points.iter().map(|p| (p[0] * w as f32, p[1] * h as f32)).collect();
    if pts.is_empty() {
        return;
    }
    let segments: Vec<[(f32, f32); 2]> = if pts.len() == 1 { vec![[pts[0], pts[0]]] } else { pts.windows(2).map(|p| [p[0], p[1]]).collect() };
    let inner = radius * (1.0 - s.feather / 100.0) - 0.5;
    let flow = s.flow / 100.0;
    m.data.par_chunks_mut(w * BAND).enumerate().for_each(|(b, rows)| {
        let y0 = b * BAND;
        let n = rows.len() / w;
        let mut best = vec![f32::MAX; rows.len()];
        for [p, q] in &segments {
            let (ylo, yhi) = (p.1.min(q.1) - r, p.1.max(q.1) + r);
            if yhi < y0 as f32 || ylo > (y0 + n) as f32 {
                continue;
            }
            let xlo = (p.0.min(q.0) - r).clamp(0.0, w as f32) as usize;
            let xhi = (p.0.max(q.0) + r + 1.0).clamp(0.0, w as f32) as usize;
            let ya = (ylo.max(y0 as f32) as usize).max(y0);
            let yb = ((yhi + 1.0).max(0.0) as usize).min(y0 + n);
            let (dx, dy) = (q.0 - p.0, q.1 - p.1);
            let inv = 1.0 / (dx * dx + dy * dy).max(1e-9);
            for y in ya..yb {
                let py = y as f32 + 0.5 - p.1;
                for (x, d) in best[(y - y0) * w..][..w].iter_mut().enumerate().take(xhi).skip(xlo) {
                    let px = x as f32 + 0.5 - p.0;
                    let t = ((px * dx + py * dy) * inv).clamp(0.0, 1.0);
                    let (ex, ey) = (px - t * dx, py - t * dy);
                    *d = d.min(ex * ex + ey * ey);
                }
            }
        }
        for (v, d) in rows.iter_mut().zip(&best) {
            if *d < r * r {
                let c = flow * (1.0 - smoothstep(inner, r, d.sqrt()));
                *v = if s.erase { *v * (1.0 - c) } else { *v + c * (1.0 - *v) };
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn flat(w: usize, h: usize, c: [f32; 3]) -> [Plane; 3] {
        c.map(|v| Plane::new(w, h, v))
    }

    fn mask(v: serde_json::Value) -> LocalMask {
        let m: LocalMask = serde_json::from_value(v).unwrap();
        validate(std::slice::from_ref(&m)).unwrap();
        m
    }

    #[test]
    fn a_linear_gradient_goes_from_one_to_zero() {
        let m = mask(json!({"components": [{"type": "linear", "x0": 0.25, "y0": 0.5, "x1": 0.75, "y1": 0.5}]}));
        let p = rasterize(&m, &flat(100, 20, [0.2; 3]));
        assert_eq!((p.at(5, 3), p.at(95, 3)), (1.0, 0.0));
        assert!((p.at(49, 10) - 0.5).abs() < 0.02 && (0..99).all(|x| p.at(x, 4) >= p.at(x + 1, 4)));
    }

    #[test]
    fn a_radial_mask_keeps_its_size_and_turns() {
        let m = mask(json!({"components": [{"type": "radial", "x": 0.5, "y": 0.5, "rx": 0.4, "ry": 0.1, "feather": 0}]}));
        let p = rasterize(&m, &flat(200, 200, [0.2; 3]));
        let area = p.sum();
        assert!((area / (std::f64::consts::PI * 80.0 * 20.0) - 1.0).abs() < 0.03, "{area}");
        assert!(p.at(170, 100) > 0.9 && p.at(100, 170) == 0.0);
        let m = mask(json!({"components": [{"type": "radial", "x": 0.5, "y": 0.5, "rx": 0.4, "ry": 0.1, "feather": 0, "angle": 90}]}));
        let p = rasterize(&m, &flat(200, 200, [0.2; 3]));
        assert!(p.at(170, 100) == 0.0 && p.at(100, 170) > 0.9);
    }

    #[test]
    fn components_add_subtract_and_intersect() {
        let half = |op: &str, x0: f32, x1: f32| json!({"type": "linear", "op": op, "x0": x0, "y0": 0.0, "x1": x1, "y1": 0.0});
        // The left half without the left quarter.
        let m = mask(json!({"components": [half("add", 0.499, 0.501), half("subtract", 0.249, 0.251)]}));
        let p = rasterize(&m, &flat(400, 2, [0.2; 3]));
        assert_eq!((p.at(40, 0), p.at(150, 0), p.at(300, 0)), (0.0, 1.0, 0.0));
        // The intersection with an inverted shape.
        let mut c = half("intersect", 0.249, 0.251);
        c["invert"] = json!(true);
        let m = mask(json!({"components": [half("add", 0.499, 0.501), c]}));
        assert_eq!(rasterize(&m, &flat(400, 2, [0.2; 3])).data, p.data);
        // A list that starts with `subtract` starts with the complete image.
        let m = mask(json!({"components": [half("subtract", 0.499, 0.501)]}));
        let p = rasterize(&m, &flat(400, 2, [0.2; 3]));
        assert_eq!((p.at(40, 0), p.at(300, 0)), (0.0, 1.0));
    }

    #[test]
    fn a_brush_paints_and_erases() {
        let m = mask(json!({"components": [{"type": "brush", "strokes": [
            {"points": [[0.1, 0.5], [0.9, 0.5]], "size": 0.05, "feather": 0},
            {"points": [[0.5, 0.5]], "size": 0.05, "feather": 0, "erase": true}
        ]}]}));
        let p = rasterize(&m, &flat(200, 200, [0.2; 3]));
        assert_eq!((p.at(40, 100), p.at(100, 100), p.at(40, 130), p.at(5, 100)), (1.0, 0.0, 0.0, 0.0));
        let width = (0..200).map(|y| p.at(40, y)).sum::<f32>();
        assert!((width - 20.0).abs() < 0.2, "{width}");
    }

    #[test]
    fn ranges_select_by_color_and_luminance() {
        let mut rgb = flat(3, 1, [0.0; 3]);
        // sRGB red, sRGB blue and gray, in the working space.
        for (i, c) in [[1.0f32, 0.0, 0.0], [0.0, 0.0, 1.0], [0.2, 0.2, 0.2]].into_iter().enumerate() {
            let v = mul3(&SPACES.srgb_to_work, c);
            (0..3).for_each(|k| rgb[k].data[i] = v[k]);
        }
        let p = rasterize(&mask(json!({"components": [{"type": "colorRange", "colors": [[255, 0, 0]], "range": 30}]})), &rgb);
        assert_eq!(p.data, vec![1.0, 0.0, 0.0]);
        let p = rasterize(&mask(json!({"components": [{"type": "luminanceRange", "low": 45, "high": 52}]})), &rgb);
        assert!(p.data[2] == 1.0 && p.data[1] < 0.01, "{:?}", p.data);
    }

    #[test]
    fn invalid_masks_are_rejected() {
        for bad in [
            json!([{"components": [{"type": "radial", "x": 0.5, "y": 0.5, "rx": 0.0, "ry": 0.1}]}]),
            json!([{"adjust": {"exposure": 9}}]),
            json!([{"amount": -1}]),
            json!([{"components": [{"type": "linear", "x0": 1e9, "y0": 0, "x1": 0, "y1": 0}]}]),
        ] {
            let m: Vec<LocalMask> = serde_json::from_value(bad.clone()).unwrap();
            assert!(validate(&m).is_err(), "{bad}");
        }
        assert!(serde_json::from_value::<LocalMask>(json!({"adjust": {"exposre": 1}})).is_err());
    }
}
