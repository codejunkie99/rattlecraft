//! Color Range: selects colors, tones, hues or skin colors in the complete image.

use rayon::prelude::*;
use serde_json::Value;

use super::lab::{distance2, lab};
use super::{mask, shapes, wand};
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::params::{Params, parse_color};

/// The names of the presets in JSON, in the order of [`Preset`].
pub const PRESETS: &[&str] =
    &["sampledColors", "reds", "yellows", "greens", "cyans", "blues", "magentas", "highlights", "midtones", "shadows", "skinTones", "outOfGamut"];

/// Largest number of samples of one kind.
const MAX_SAMPLES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Preset {
    Sampled,
    /// The center of the hue in degrees.
    Hue(f32),
    /// Levels from 0 to 255 that are fully selected.
    Tones(f32, f32),
    Skin,
    OutOfGamut,
}

/// A color that the user picked, with its place if it came from the image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub lab: [f32; 3],
    pub at: Option<(f32, f32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColorRange {
    pub preset: Preset,
    pub plus: Vec<Sample>,
    pub minus: Vec<Sample>,
    /// 0 to 255. Colors at a distance of `fuzziness / 2` (CIE76) are not selected.
    pub fuzziness: f32,
    /// Width of the falloff of the tonal presets in levels.
    pub tone_falloff: f32,
    /// Localized color clusters: the distance in pixels where the effect of a sample ends.
    pub cluster: Option<f32>,
    pub invert: bool,
}

impl ColorRange {
    /// Reads the parameters of the command. `img` is the image that gives the sample colors.
    pub fn from_params(p: &Params, img: &Surface, foreground: Rgba8) -> Result<Self, String> {
        // All values are checked, also those that the preset does not use.
        let range = |key: &str, default: f32| p.f32(key, default, 0.0..=255.0);
        let (highlights, shadows) = (range("highlightsFrom", 190.0)?, range("shadowsTo", 65.0)?);
        let (lo, hi) = (range("midtonesFrom", 105.0)?, range("midtonesTo", 150.0)?);
        let preset = match mask::choice(p, "select", PRESETS, 0)? {
            0 => Preset::Sampled,
            i @ 1..=6 => Preset::Hue((i as f32 - 1.0) * 60.0),
            7 => Preset::Tones(highlights, 255.0),
            8 if lo > hi => return Err("`midtonesFrom` must not be larger than `midtonesTo`".into()),
            8 => Preset::Tones(lo, hi),
            9 => Preset::Tones(0.0, shadows),
            10 => Preset::Skin,
            _ => Preset::OutOfGamut,
        };
        let size = sample_size(p)?;
        let mut plus = samples(p, "plus", img, size)?;
        let minus = samples(p, "minus", img, size)?;
        if plus.is_empty() {
            // Callers of the base command give one color as `r`, `g` and `b`.
            let c = p.color("color", foreground)?;
            let ch = |key: &str, v: u8| p.u32(key, v as u32, 0..=255).map(|v| v as u8);
            plus.push(Sample { lab: lab(ch("r", c.r)?, ch("g", c.g)?, ch("b", c.b)?), at: None });
        }
        let cluster = if p.bool("localized", false)? {
            let diagonal = (img.w as f32).hypot(img.h as f32);
            Some((p.f32("clusterRange", 100.0, 0.0..=100.0)? / 100.0 * 2.0 * diagonal).max(1.0))
        } else {
            None
        };
        Ok(Self {
            preset,
            plus,
            minus,
            fuzziness: p.f32("fuzziness", 45.0, 0.0..=255.0)?,
            tone_falloff: p.f32("toneFuzziness", 20.0, 0.0..=100.0)? * 2.55,
            cluster,
            invert: p.bool("invert", false)?,
        })
    }

    /// Calculates the mask. `marked` tells which pixels are out of gamut. It is necessary only
    /// for [`Preset::OutOfGamut`].
    pub fn mask(&self, img: &Surface, marked: Option<&Mask8>) -> Mask8 {
        let w = img.w as usize;
        let mut out = Mask8::new(img.w, img.h, 0);
        out.data.par_chunks_mut(w).zip(img.data.par_chunks(w * 4)).enumerate().for_each(|(y, (row, src))| {
            // Neighbours often have the same color.
            let mut last = ([0u8; 3], f32::NAN);
            for (x, (v, p)) in row.iter_mut().zip(src.chunks_exact(4)).enumerate() {
                let rgb = [p[0], p[1], p[2]];
                let part = match self.preset {
                    Preset::Sampled if self.cluster.is_some() => self.sampled(rgb, x as f32 + 0.5, y as f32 + 0.5),
                    Preset::OutOfGamut => marked.map_or(0.0, |m| m.data.get(y * w + x).map_or(0.0, |&v| v as f32 / 255.0)),
                    _ => {
                        if rgb != last.0 || last.1.is_nan() {
                            last = (
                                rgb,
                                match self.preset {
                                    Preset::Sampled => self.sampled(rgb, 0.0, 0.0),
                                    Preset::Hue(center) => hue(rgb, center),
                                    Preset::Tones(lo, hi) => tone(rgb, lo, hi, self.tone_falloff),
                                    _ => skin(rgb, self.fuzziness),
                                },
                            );
                        }
                        last.1
                    }
                };
                // A transparent pixel has no color.
                let level = (part * p[3] as f32 + 0.5) as u8;
                *v = if self.invert { 255 - level } else { level };
            }
        });
        out
    }

    fn sampled(&self, rgb: [u8; 3], x: f32, y: f32) -> f32 {
        let color = lab(rgb[0], rgb[1], rgb[2]);
        let radius = (self.fuzziness / 2.0).max(0.5);
        let near = |s: &Sample| {
            let d2 = distance2(color, s.lab);
            if d2 >= radius * radius {
                return 0.0;
            }
            let v = falloff(d2.sqrt(), radius);
            match (self.cluster, s.at) {
                (Some(r), Some((sx, sy))) => v * falloff((x - sx).hypot(y - sy), r),
                _ => v,
            }
        };
        let all = |list: &[Sample]| list.iter().map(near).fold(0.0, f32::max);
        let v = all(&self.plus);
        if v > 0.0 && !self.minus.is_empty() { v * (1.0 - all(&self.minus)) } else { v }
    }
}

/// 1 up to 45 % of the radius, and then a straight line to 0 at the radius.
fn falloff(d: f32, radius: f32) -> f32 {
    ((radius - d) / (0.55 * radius)).clamp(0.0, 1.0)
}

/// The part of a color in one of six hue ranges.
///
/// A range is complete up to 15 degrees from its center and ends at 45 degrees, so two
/// neighbours always add to 1. A gray color has no hue: the value follows the difference
/// between the largest and the smallest channel, and it is complete from 128 levels.
fn hue(rgb: [u8; 3], center: f32) -> f32 {
    let [r, g, b] = rgb.map(|v| v as f32);
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let c = hi - lo;
    if c <= 0.0 {
        return 0.0;
    }
    let h = if hi == r {
        (g - b) / c
    } else if hi == g {
        (b - r) / c + 2.0
    } else {
        (r - g) / c + 4.0
    } * 60.0;
    let d = (h - center).rem_euclid(360.0);
    let d = d.min(360.0 - d);
    ((45.0 - d) / 30.0).clamp(0.0, 1.0) * (c / 128.0).min(1.0)
}

fn tone(rgb: [u8; 3], lo: f32, hi: f32, falloff: f32) -> f32 {
    let v = crate::rt_core::color::luma_u8(rgb[0], rgb[1], rgb[2]) as f32;
    let outside = (lo - v).max(v - hi).max(0.0);
    (1.0 - outside / falloff.max(0.5)).clamp(0.0, 1.0)
}

/// The rule of Hsu, Abdel-Mottaleb and Jain, "Face detection in color images" (2002).
///
/// Skin colors are inside an ellipse in the plane of Cb and Cr. The position and the width of
/// the ellipse change with the luma. The fuzziness makes the ellipse larger.
fn skin(rgb: [u8; 3], fuzziness: f32) -> f32 {
    let [r, g, b] = rgb.map(|v| v as f32 / 255.0);
    let y = 16.0 + 65.481 * r + 128.553 * g + 24.966 * b;
    let cb = 128.0 - 37.797 * r - 74.203 * g + 112.0 * b;
    let cr = 128.0 + 112.0 * r - 93.786 * g - 18.214 * b;
    const DARK: f32 = 125.0;
    const LIGHT: f32 = 188.0;
    let (mean_b, mean_r) = if y < DARK {
        let t = (DARK - y) / (DARK - 16.0);
        (108.0 + 10.0 * t, 154.0 - 10.0 * t)
    } else if y > LIGHT {
        let t = (y - LIGHT) / (235.0 - LIGHT);
        (108.0 + 10.0 * t, 154.0 - 22.0 * t)
    } else {
        (108.0, 154.0)
    };
    let spread = |full: f32, dark: f32, light: f32| {
        if y < DARK {
            dark + (y - 16.0) * (full - dark) / (DARK - 16.0)
        } else if y > LIGHT {
            light + (235.0 - y) * (full - light) / (235.0 - LIGHT)
        } else {
            full
        }
    };
    let cb = (cb - mean_b) * 46.97 / spread(46.97, 23.0, 14.0).max(1.0) + 108.0;
    let cr = (cr - mean_r) * 38.76 / spread(38.76, 20.0, 10.0).max(1.0) + 154.0;
    let (sin, cos) = 2.53f32.sin_cos();
    let (dx, dy) = (cb - 109.38, cr - 152.02);
    let (u, v) = (cos * dx + sin * dy - 1.60, -sin * dx + cos * dy - 2.41);
    let radius = ((u / 25.39).powi(2) + (v / 14.03).powi(2)).sqrt();
    let soft = (fuzziness / 200.0).max(0.02);
    ((1.0 + soft - radius) / soft).clamp(0.0, 1.0)
}

pub fn sample_size(p: &Params) -> Result<u32, String> {
    // The value is text in the dialog. A number is easier for a script.
    if let Some(n) = p.get("sampleSize").and_then(|v| v.as_u64()) {
        return u32::try_from(n)
            .ok()
            .filter(|n| wand::SAMPLE_SIZES.contains(&n.to_string().as_str()))
            .ok_or_else(|| format!("`sampleSize` must be one of: {}", wand::SAMPLE_SIZES.join(", ")));
    }
    let i = mask::choice(p, "sampleSize", wand::SAMPLE_SIZES, 0)?;
    Ok(wand::SAMPLE_SIZES[i].parse().unwrap_or(1))
}

/// Reads a list of samples. An item is a point `[x, y]` in the image, a color, or an object
/// with `x`, `y` and `color`.
fn samples(p: &Params, key: &str, img: &Surface, size: u32) -> Result<Vec<Sample>, String> {
    let Some(list) = p.array(key)? else { return Ok(Vec::new()) };
    if list.len() > MAX_SAMPLES {
        return Err(format!("`{key}` must have at most {MAX_SAMPLES} samples"));
    }
    let read = |v: &Value| -> Option<Sample> {
        let color = v.get("color").or(Some(v)).filter(|c| c.is_string() || c.as_array().is_some_and(|a| a.len() > 2));
        let at = if v.is_object() || v.as_array().is_some_and(|a| a.len() == 2) { shapes::point(v) } else { None };
        match (color, at) {
            (Some(c), at) => parse_color(c).map(|c| Sample { lab: lab(c.r, c.g, c.b), at }),
            (None, Some((x, y))) if x >= 0.0 && y >= 0.0 && x < img.w as f32 && y < img.h as f32 => {
                let c = wand::sample(img, x as u32, y as u32, size);
                let c = Rgba8::new(c[0], c[1], c[2], c[3]);
                // The mean has multiplied colors. Divide by the alpha to get the color.
                let un = |v: u8| if c.a == 0 { 0 } else { (v as u32 * 255 / c.a as u32).min(255) as u8 };
                Some(Sample { lab: lab(un(c.r), un(c.g), un(c.b)), at })
            }
            _ => None,
        }
    };
    list.iter()
        .enumerate()
        .map(|(i, v)| read(v).ok_or_else(|| format!("`{key}`: sample {i} must be a point [x, y] inside of the canvas or a color")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(colors: &[[u8; 3]]) -> Surface {
        let mut s = Surface::blank(colors.len() as u32, 1);
        for (i, c) in colors.iter().enumerate() {
            s.set_pixel(i as u32, 0, Rgba8::new(c[0], c[1], c[2], 255));
        }
        s
    }

    fn run(img: &Surface, v: Value) -> Vec<u8> {
        ColorRange::from_params(&Params(&v), img, Rgba8::black()).expect("valid parameters").mask(img, None).data
    }

    #[test]
    fn samples_add_and_remove_colors() {
        let img = row(&[[200, 30, 30], [205, 34, 30], [30, 30, 200], [30, 160, 30], [200, 60, 30]]);
        assert_eq!(run(&img, json!({"plus": [[0, 0]], "fuzziness": 20})), [255, 255, 0, 0, 0]);
        assert_eq!(run(&img, json!({"plus": [[0, 0], [2, 0]], "fuzziness": 20})), [255, 255, 255, 0, 0]);
        assert_eq!(run(&img, json!({"plus": ["#c81e1e", [30, 160, 30]], "fuzziness": 20})), [255, 255, 0, 255, 0]);
        // The orange red is in the range of the red, until a sample removes it.
        let wide = run(&img, json!({"plus": [[0, 0]], "fuzziness": 60}));
        assert!(wide[4] > 150);
        let less = run(&img, json!({"plus": [[0, 0]], "minus": [[4, 0]], "fuzziness": 60}));
        assert_eq!(less[4], 0);
        assert!(less[0] < 255, "the two ranges overlap");
        let inverse = run(&img, json!({"plus": [[0, 0]], "fuzziness": 60, "invert": true}));
        assert!(wide.iter().zip(&inverse).all(|(a, b)| a + b == 255));
    }

    #[test]
    fn the_parameters_of_the_base_command_work() {
        let img = row(&[[10, 200, 90], [10, 10, 10], [255, 255, 255]]);
        assert_eq!(run(&img, json!({"r": 10, "g": 200, "b": 90, "fuzziness": 45})), [255, 0, 0]);
        // Without a color, the foreground color is the sample.
        assert_eq!(run(&img, json!({}))[1..], [255, 0]);
    }

    #[test]
    fn the_fuzziness_gives_a_known_falloff() {
        // Fuzziness 100 ends at a distance of 50. Gray levels change only L*.
        let grays: Vec<[u8; 3]> = (0..=255).map(|v| [v as u8; 3]).collect();
        let m = run(&row(&grays), json!({"color": "#000000", "fuzziness": 100}));
        for (v, &got) in m.iter().enumerate() {
            let l = lab(v as u8, v as u8, v as u8)[0];
            let want = ((50.0 - l) / 27.5).clamp(0.0, 1.0) * 255.0;
            assert!((got as f32 - want).abs() <= 1.0, "level {v}: {got} and {want}");
        }
    }

    #[test]
    fn localized_clusters_need_a_near_sample() {
        let mut img = Surface::new(200, 10, Rgba8::new(80, 90, 100, 255));
        img.set_pixel(0, 0, Rgba8::new(80, 90, 100, 255));
        let v = json!({"plus": [[20, 5]], "localized": true, "clusterRange": 25, "fuzziness": 30});
        let m = run(&img, v);
        // 25 % of two diagonals is 100 pixels: complete to 45 pixels, and 0 at 100 pixels.
        assert_eq!((m[5 * 200 + 20], m[5 * 200 + 64], m[5 * 200 + 125]), (255, 255, 0));
        assert!((m[5 * 200 + 92] as i32 - 128).abs() < 8, "{}", m[5 * 200 + 92]);
        assert_eq!(run(&img, json!({"plus": [[20, 5]], "localized": true}))[..], [255; 2000][..]);
    }

    #[test]
    fn hue_ranges_add_to_the_chroma() {
        let img = row(&[[255, 0, 0], [255, 255, 0], [0, 255, 0], [0, 255, 255], [0, 0, 255], [255, 0, 255], [90, 90, 90], [180, 116, 116]]);
        let masks: Vec<Vec<u8>> = PRESETS[1..7].iter().map(|n| run(&img, json!({"select": n}))).collect();
        for (i, m) in masks.iter().enumerate() {
            for (j, &v) in m[..6].iter().enumerate() {
                assert_eq!(v, if i == j { 255 } else { 0 }, "preset {i}, color {j}");
            }
            assert_eq!(m[6], 0, "gray has no hue");
        }
        assert_eq!(masks[0][7], 128, "a chroma of 64 levels gives one half");
        let any = row(&[[255, 100, 0], [40, 200, 90], [120, 30, 200]]);
        for x in 0..3 {
            let sum: u32 = PRESETS[1..7].iter().map(|n| run(&any, json!({"select": n}))[x] as u32).sum();
            assert!((254..=257).contains(&sum), "color {x}: {sum}");
        }
    }

    #[test]
    fn tones_have_a_range_and_a_falloff() {
        let grays: Vec<[u8; 3]> = (0..=255).map(|v| [v as u8; 3]).collect();
        let img = row(&grays);
        let m = run(&img, json!({"select": "shadows"}));
        assert_eq!((m[0], m[65], m[116], m[200]), (255, 255, 0, 0));
        assert!((m[90] as i32 - 130).abs() <= 2, "{}", m[90]);
        let m = run(&img, json!({"select": "highlights", "toneFuzziness": 0, "highlightsFrom": 100}));
        assert_eq!((m[99], m[100], m[255]), (0, 255, 255));
        let m = run(&img, json!({"select": "midtones"}));
        assert_eq!((m[40], m[105], m[150], m[220]), (0, 255, 255, 0));
        let v = json!({"select": "midtones", "midtonesFrom": 200, "midtonesTo": 100});
        assert!(ColorRange::from_params(&Params(&v), &img, Rgba8::black()).is_err());
    }

    #[test]
    fn skin_colors_are_different_from_other_colors() {
        let skin = [[224, 172, 142], [198, 134, 102], [141, 85, 60], [241, 194, 170], [90, 56, 40]];
        let other = [[60, 90, 200], [40, 160, 60], [128, 128, 128], [255, 255, 255], [0, 0, 0], [250, 240, 20], [255, 0, 255]];
        let img = row(&skin);
        assert!(run(&img, json!({"select": "skinTones"})).iter().all(|&v| v > 200), "{:?}", run(&img, json!({"select": "skinTones"})));
        assert_eq!(run(&row(&other), json!({"select": "skinTones"})), [0; 7]);
    }

    #[test]
    fn samples_are_checked() {
        let img = row(&[[1, 2, 3]]);
        let read = |v: Value| ColorRange::from_params(&Params(&v), &img, Rgba8::black());
        for bad in [json!([[5, 0]]), json!([[-1, 0]]), json!(["#zz"]), json!([[1]]), json!([null]), json!("x"), json!([{"x": 0}])] {
            assert!(read(json!({"plus": bad})).is_err_and(|e| e.contains("plus")), "{bad}");
        }
        assert_eq!(read(json!({"plus": [{"color": [1, 2, 3], "x": 0, "y": 0}]})).map(|r| r.plus[0].at), Ok(Some((0.0, 0.0))));
        assert_eq!(sample_size(&Params(&json!({"sampleSize": 11}))), Ok(11));
        assert_eq!(sample_size(&Params(&json!({"sampleSize": "101"}))), Ok(101));
        assert!(sample_size(&Params(&json!({"sampleSize": 4}))).is_err());
    }

    #[test]
    fn transparent_pixels_are_not_selected() {
        let mut img = row(&[[0, 0, 0], [0, 0, 0]]);
        img.data[3] = 0;
        assert_eq!(run(&img, json!({"color": "#000000"})), [0, 255]);
    }
}
