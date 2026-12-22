//! Gradients: Photoshop GRD versions 3 and 5, GIMP GGR, and export as SVG and CSS.
//!
//! Photoshop does not publish the curve of its "smoothness" option or the generator of its
//! noise gradients. Colors between two stops change in a straight line on each side of the
//! midpoint, and noise gradients use a generator of this program with the same settings.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use super::bytes::{Reader, text_file};
use super::colors::{SwatchColor, hsb_to_rgb, lab_to_rgb, rgb_to_hsb, unit_to_u8};
use super::groups;
use super::xml::escape_attr;
use crate::formats_pro::GradientPreset;
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::studio5::descriptor::{Descriptor, Item};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StopColor {
    Fixed(SwatchColor),
    Foreground,
    Background,
}

/// A color or opacity at one position. All positions are 0 to 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stop<T> {
    pub pos: f32,
    /// Position of the middle color between the previous stop and this stop, 0 to 1.
    pub mid: f32,
    pub value: T,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoiseModel {
    Rgb,
    Hsb,
    Lab,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Noise {
    pub seed: u32,
    /// 0 is smooth and 1 is rough.
    pub roughness: f32,
    pub model: NoiseModel,
    pub transparency: bool,
    pub restrict_colors: bool,
    /// Range of each channel of the color model and of the opacity, 0 to 1.
    pub min: [f32; 4],
    pub max: [f32; 4],
}

/// One segment of a GIMP gradient.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub left: f32,
    pub mid: f32,
    pub right: f32,
    pub colors: [[f32; 4]; 2],
    /// 0 linear, 1 curved, 2 sine, 3 sphere increasing, 4 sphere decreasing, 5 step.
    pub blend: u8,
    /// 0 RGB, 1 hue counter-clockwise, 2 hue clockwise.
    pub space: u8,
    /// For each end: 0 fixed, 1 foreground, 2 transparent foreground, 3 background,
    /// 4 transparent background.
    pub ends: [u8; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Kind {
    Solid { smoothness: f32, colors: Vec<Stop<StopColor>>, opacity: Vec<Stop<f32>> },
    Noise(Noise),
    Segments { segments: Vec<Segment> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gradient {
    pub name: String,
    #[serde(flatten)]
    pub kind: Kind,
}

/// The colors that a gradient takes from the tools when a stop asks for them.
#[derive(Clone, Copy, Debug)]
pub struct ToolColors {
    pub fg: [f32; 3],
    pub bg: [f32; 3],
}

impl ToolColors {
    pub fn new(fg: Rgba8, bg: Rgba8) -> Self {
        let f = |c: Rgba8| [c.r, c.g, c.b].map(|v| v as f32 / 255.0);
        Self { fg: f(fg), bg: f(bg) }
    }
}

impl Default for ToolColors {
    fn default() -> Self {
        Self { fg: [0.0; 3], bg: [1.0; 3] }
    }
}

const MAX_STOPS: usize = 4096;
const MAX_GRADIENTS: usize = 10_000;

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Moves `t` so that 0.5 is at the midpoint `mid`.
fn with_midpoint(t: f32, mid: f32) -> f32 {
    let m = mid.clamp(0.0, 1.0);
    if t <= m { if m <= f32::EPSILON { 0.5 } else { 0.5 * t / m } } else { 0.5 + 0.5 * (t - m) / (1.0 - m).max(f32::EPSILON) }
}

/// Finds the two stops around `t` and the weight of the second one.
fn between<T>(stops: &[Stop<T>], t: f32) -> Option<(&T, &T, f32)> {
    let last = stops.last()?;
    let next = stops.partition_point(|s| s.pos <= t);
    if next == 0 {
        return Some((&stops[0].value, &stops[0].value, 0.0));
    }
    let Some(b) = stops.get(next) else { return Some((&last.value, &last.value, 0.0)) };
    let a = &stops[next - 1];
    let u = (t - a.pos) / (b.pos - a.pos).max(f32::EPSILON);
    Some((&a.value, &b.value, with_midpoint(u.clamp(0.0, 1.0), b.mid)))
}

/// A repeatable random value from 0 to 1.
fn random(seed: u32, channel: u32, i: u32) -> f32 {
    let mut x = seed ^ channel.wrapping_mul(0x9E37_79B9) ^ i.wrapping_mul(0x85EB_CA6B);
    x = (x ^ (x >> 16)).wrapping_mul(0x7FEB_352D);
    x = (x ^ (x >> 15)).wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x as f32 / u32::MAX as f32
}

impl Noise {
    fn channel(&self, c: u32, t: f32) -> f32 {
        let (mut sum, mut weight, mut amp) = (0.0, 0.0, 1.0);
        for octave in 0..6u32 {
            let cells = 4u32 << octave;
            let x = t * cells as f32;
            let i = (x as u32).min(cells - 1);
            let f = (x - i as f32).clamp(0.0, 1.0);
            let f = f * f * (3.0 - 2.0 * f);
            sum += amp * lerp(random(self.seed, c + 16 * octave, i), random(self.seed, c + 16 * octave, i + 1), f);
            weight += amp;
            amp *= 0.25 + 0.7 * self.roughness.clamp(0.0, 1.0);
        }
        // The sum of many octaves stays near the center. Use the complete range.
        let v = (0.5 + (sum / weight - 0.5) * 1.8).clamp(0.0, 1.0);
        lerp(self.min[c as usize], self.max[c as usize], v)
    }

    fn color(&self, t: f32) -> [f32; 4] {
        let v = [self.channel(0, t), self.channel(1, t), self.channel(2, t)];
        let mut rgb = match self.model {
            NoiseModel::Rgb => v,
            NoiseModel::Hsb => hsb_to_rgb(v),
            NoiseModel::Lab => lab_to_rgb([v[0] * 100.0, v[1] * 255.0 - 128.0, v[2] * 255.0 - 128.0]),
        };
        if self.restrict_colors {
            // Printing inks cannot show the strongest colors of a screen.
            let [h, s, b] = rgb_to_hsb(rgb);
            rgb = hsb_to_rgb([h, s.min(0.8), b]);
        }
        let a = if self.transparency { self.channel(3, t) } else { 1.0 };
        [rgb[0], rgb[1], rgb[2], a]
    }
}

impl Segment {
    fn end(&self, i: usize, tools: &ToolColors) -> [f32; 4] {
        let c = |c: [f32; 3], a: f32| [c[0], c[1], c[2], a];
        match self.ends[i] {
            1 => c(tools.fg, 1.0),
            2 => c(tools.fg, 0.0),
            3 => c(tools.bg, 1.0),
            4 => c(tools.bg, 0.0),
            _ => self.colors[i],
        }
    }

    fn color(&self, t: f32, tools: &ToolColors) -> [f32; 4] {
        let len = (self.right - self.left).max(f32::EPSILON);
        let mid = ((self.mid - self.left) / len).clamp(0.0, 1.0);
        let pos = ((t - self.left) / len).clamp(0.0, 1.0);
        let linear = with_midpoint(pos, mid);
        let f = match self.blend {
            1 => pos.powf(0.5f32.ln() / mid.clamp(1e-4, 0.9999).ln()),
            2 => ((linear - 0.5) * std::f32::consts::PI).sin() * 0.5 + 0.5,
            3 => (1.0 - (linear - 1.0) * (linear - 1.0)).max(0.0).sqrt(),
            4 => 1.0 - (1.0 - linear * linear).max(0.0).sqrt(),
            5 => (pos >= mid) as u8 as f32,
            _ => linear,
        };
        let (a, b) = (self.end(0, tools), self.end(1, tools));
        let alpha = lerp(a[3], b[3], f);
        if self.space == 0 {
            return [lerp(a[0], b[0], f), lerp(a[1], b[1], f), lerp(a[2], b[2], f), alpha];
        }
        let (h0, h1) = (rgb_to_hsb([a[0], a[1], a[2]]), rgb_to_hsb([b[0], b[1], b[2]]));
        let turn = match self.space {
            1 if h0[0] < h1[0] => h1[0] - h0[0],
            1 => 1.0 - (h0[0] - h1[0]),
            _ if h1[0] < h0[0] => h1[0] - h0[0],
            _ => -(1.0 - (h1[0] - h0[0])),
        };
        let hue = (h0[0] + turn * f).rem_euclid(1.0);
        let rgb = hsb_to_rgb([hue, lerp(h0[1], h1[1], f), lerp(h0[2], h1[2], f)]);
        [rgb[0], rgb[1], rgb[2], alpha]
    }
}

impl Gradient {
    /// A gradient with evenly spaced opaque colors.
    pub fn even(name: impl Into<String>, colors: &[[u8; 3]]) -> Self {
        let last = colors.len().saturating_sub(1).max(1) as f32;
        let colors =
            colors.iter().enumerate().map(|(i, c)| Stop { pos: i as f32 / last, mid: 0.5, value: StopColor::Fixed(SwatchColor::from_rgb8(*c)) });
        Self {
            name: name.into(),
            kind: Kind::Solid { smoothness: 1.0, colors: colors.collect(), opacity: vec![Stop { pos: 0.0, mid: 0.5, value: 1.0 }] },
        }
    }

    pub fn from_preset(p: &GradientPreset) -> Self {
        let pos = |p: u8| p as f32 / 255.0;
        let mut stops = p.stops.clone();
        stops.sort_by_key(|s| s.0);
        let colors = stops.iter().map(|(p, c)| Stop { pos: pos(*p), mid: 0.5, value: StopColor::Fixed(SwatchColor::from_rgb8([c[0], c[1], c[2]])) });
        let opacity = stops.iter().map(|(p, c)| Stop { pos: pos(*p), mid: 0.5, value: c[3] as f32 / 255.0 });
        Self { name: p.name.clone(), kind: Kind::Solid { smoothness: 1.0, colors: colors.collect(), opacity: opacity.collect() } }
    }

    /// The gradient with 8-bit positions, for code that knows only [`GradientPreset`].
    pub fn to_preset(&self, tools: &ToolColors) -> GradientPreset {
        let mut stops: Vec<(u8, [u8; 4])> = self.stops(tools).iter().map(|(p, c)| (unit_to_u8(*p), c.map(unit_to_u8))).collect();
        stops.dedup();
        GradientPreset { name: self.name.clone(), stops }
    }

    /// The color at `t`, 0 to 1, in sRGB with straight alpha.
    pub fn color_at(&self, t: f32, tools: &ToolColors) -> [f32; 4] {
        let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
        match &self.kind {
            Kind::Solid { colors, opacity, .. } => {
                let rgb = |c: &StopColor| match c {
                    StopColor::Fixed(c) => c.to_rgb(),
                    StopColor::Foreground => tools.fg,
                    StopColor::Background => tools.bg,
                };
                let c = between(colors, t).map_or([0.0; 3], |(a, b, f)| {
                    let (a, b) = (rgb(a), rgb(b));
                    [lerp(a[0], b[0], f), lerp(a[1], b[1], f), lerp(a[2], b[2], f)]
                });
                let a = between(opacity, t).map_or(1.0, |(a, b, f)| lerp(*a, *b, f));
                [c[0], c[1], c[2], a]
            }
            Kind::Noise(n) => n.color(t),
            Kind::Segments { segments } => {
                let i = segments.partition_point(|s| s.right <= t).min(segments.len().saturating_sub(1));
                segments.get(i).map_or([0.0, 0.0, 0.0, 1.0], |s| s.color(t, tools))
            }
        }
    }

    /// Colors for a fast draw loop.
    pub fn table(&self, size: usize, tools: &ToolColors) -> Vec<[f32; 4]> {
        let last = size.saturating_sub(1).max(1) as f32;
        (0..size).map(|i| self.color_at(i as f32 / last, tools)).collect()
    }

    /// Stops with straight lines between them that follow the gradient with an error of
    /// less than one 8-bit step. Two stops with the same position show a hard edge.
    pub fn stops(&self, tools: &ToolColors) -> Vec<(f32, [f32; 4])> {
        let mut cuts = vec![0.0f32, 1.0];
        fn add<T>(stops: &[Stop<T>], cuts: &mut Vec<f32>) {
            cuts.extend(stops.iter().map(|s| s.pos));
            cuts.extend(stops.windows(2).map(|w| lerp(w[0].pos, w[1].pos, w[1].mid)));
        }
        let steps = match &self.kind {
            Kind::Solid { colors, opacity, .. } => {
                add(colors, &mut cuts);
                add(opacity, &mut cuts);
                1
            }
            Kind::Noise(_) => {
                cuts.extend((1..128).map(|i| i as f32 / 128.0));
                2
            }
            Kind::Segments { segments } => {
                cuts.extend(segments.iter().flat_map(|s| [s.left, s.mid, s.right]));
                if segments.iter().all(|s| matches!(s.blend, 0 | 5) && s.space == 0) { 1 } else { 48 }
            }
        };
        cuts.retain(|c| (0.0..=1.0).contains(c));
        cuts.sort_by(f32::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-5);
        let mut out: Vec<(f32, [f32; 4])> = Vec::new();
        for w in cuts.windows(2) {
            let (a, len) = (w[0], w[1] - w[0]);
            // The value just before the end. The next part can start with another color.
            let end = f32::from_bits(w[1].to_bits() - 1);
            let first = out.len();
            for k in 0..=steps {
                let pos = if k == steps { w[1] } else { a + len * k as f32 / steps as f32 };
                let c = self.color_at(pos.min(end), tools);
                if k > 0 && steps > 1 {
                    self.refine(&mut out, (pos, c), 14, tools);
                }
                out.push((pos, c));
            }
            // Join the parts where the color does not jump.
            if first > 0 && near(&out[first - 1].1, &out[first].1) {
                out.remove(first);
            }
        }
        simplify(&out)
    }

    /// Adds stops between the last one and `end` where a straight line is not good enough.
    fn refine(&self, out: &mut Vec<(f32, [f32; 4])>, end: (f32, [f32; 4]), depth: u32, tools: &ToolColors) {
        let Some(&(pos, start)) = out.last() else { return };
        let mid = (pos + end.0) * 0.5;
        if depth == 0 || out.len() > 8192 || mid <= pos || mid >= end.0 {
            return;
        }
        let c = self.color_at(mid, tools);
        if near(&c, &std::array::from_fn(|i| lerp(start[i], end.1[i], 0.5))) {
            return;
        }
        self.refine(out, (mid, c), depth - 1, tools);
        out.push((mid, c));
        self.refine(out, end, depth - 1, tools);
    }

    pub fn thumbnail(&self, w: u32, h: u32, tools: &ToolColors) -> Surface {
        let table: Vec<Rgba8> = self.table(w as usize, tools).iter().map(|c| pixel(*c)).collect();
        let mut s = Surface::new(w, h, Rgba8::transparent());
        for y in 0..h {
            for (x, c) in table.iter().enumerate() {
                s.set_pixel(x as u32, y, *c);
            }
        }
        s
    }

    /// A CSS `linear-gradient` function. CSS mixes colors with premultiplied alpha, so parts
    /// that change the opacity get more stops.
    pub fn css(&self, angle: f32, tools: &ToolColors) -> String {
        let mut out = format!("linear-gradient({}deg", angle);
        for (p, c) in self.dense_alpha_stops(tools) {
            let [r, g, b, a] = c.map(unit_to_u8);
            let _ = write!(out, ", {} {}%", css_color([r, g, b, a]), round(p as f64 * 100.0, 3));
        }
        out.push(')');
        out
    }

    fn dense_alpha_stops(&self, tools: &ToolColors) -> Vec<(f32, [f32; 4])> {
        let stops = self.stops(tools);
        let mut out = Vec::with_capacity(stops.len());
        for (i, s) in stops.iter().enumerate() {
            out.push(*s);
            let Some(n) = stops.get(i + 1) else { break };
            let rgb_differs = !near(&[s.1[0], s.1[1], s.1[2], 0.0], &[n.1[0], n.1[1], n.1[2], 0.0]);
            if (s.1[3] - n.1[3]).abs() > 0.01 && rgb_differs && n.0 > s.0 {
                out.extend((1..8).map(|k| {
                    let f = k as f32 / 8.0;
                    (lerp(s.0, n.0, f), std::array::from_fn(|c| lerp(s.1[c], n.1[c], f)))
                }));
            }
        }
        out
    }

    /// An SVG file with the gradient as a definition and a rectangle that shows it.
    pub fn svg(&self, tools: &ToolColors) -> String {
        let mut out = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"512\" height=\"64\" viewBox=\"0 0 512 64\">\n");
        let _ = writeln!(
            out,
            "  <title>{}</title>\n  <defs>\n    <linearGradient id=\"gradient\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"0\">",
            super::xml::escape_text(&self.name)
        );
        for (p, c) in self.stops(tools) {
            let [r, g, b, a] = c.map(unit_to_u8);
            let color = format!("#{r:02x}{g:02x}{b:02x}");
            let _ = write!(out, "      <stop offset=\"{}\" stop-color=\"{}\"", round(p as f64, 5), escape_attr(&color));
            if a < 255 {
                let _ = write!(out, " stop-opacity=\"{}\"", round(a as f64 / 255.0, 4));
            }
            out.push_str("/>\n");
        }
        out.push_str("    </linearGradient>\n  </defs>\n  <rect width=\"512\" height=\"64\" fill=\"url(#gradient)\"/>\n</svg>\n");
        out
    }
}

pub fn round(v: f64, digits: i32) -> f64 {
    let f = 10f64.powi(digits);
    (v * f).round() / f
}

pub fn css_color([r, g, b, a]: [u8; 4]) -> String {
    if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("rgba({r}, {g}, {b}, {})", round(a as f64 / 255.0, 3)) }
}

pub fn pixel(c: [f32; 4]) -> Rgba8 {
    let [r, g, b, a] = c.map(unit_to_u8);
    Rgba8::new(r, g, b, a)
}

fn near(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1.0 / 512.0)
}

/// Removes stops that lie on the straight line between their neighbors.
fn simplify(points: &[(f32, [f32; 4])]) -> Vec<(f32, [f32; 4])> {
    let mut keep = vec![false; points.len()];
    let mut todo = vec![(0usize, points.len().saturating_sub(1))];
    while let Some((a, b)) = todo.pop() {
        let (Some(pa), Some(pb)) = (points.get(a), points.get(b)) else { break };
        keep[a] = true;
        keep[b] = true;
        let mut worst = (0usize, 1.0 / 512.0);
        for (i, p) in points.iter().enumerate().take(b).skip(a + 1) {
            let f = if pb.0 > pa.0 { (p.0 - pa.0) / (pb.0 - pa.0) } else { 0.0 };
            let e = (0..4).map(|c| (p.1[c] - lerp(pa.1[c], pb.1[c], f)).abs()).fold(0.0, f32::max);
            if e > worst.1 {
                worst = (i, e);
            }
        }
        if worst.0 > 0 {
            todo.push((a, worst.0));
            todo.push((worst.0, b));
        }
    }
    points.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

// ---- Files -------------------------------------------------------------------------------

/// Gradients of a file, each with the name of its group, and the number of gradients that the
/// reader could not use.
#[derive(Clone, Debug, Default)]
pub struct GradientFile {
    pub entries: Vec<(String, Gradient)>,
    pub skipped: usize,
}

pub fn is_gradient_file(bytes: &[u8]) -> bool {
    bytes.starts_with(b"8BGR") || text_file(&bytes[..bytes.len().min(64)]).trim_start().starts_with("GIMP Gradient")
}

pub fn read(bytes: &[u8]) -> Result<GradientFile, String> {
    let file = if bytes.starts_with(b"8BGR") {
        match bytes.get(4..6) {
            // Older versions of this program wrote JSON after the version.
            Some([0, 5]) if bytes.get(6) == Some(&b'{') => {
                let p: GradientPreset = serde_json::from_slice(&bytes[6..]).map_err(|e| format!("The gradient file is damaged: {e}"))?;
                if p.stops.is_empty() || p.stops.len() > MAX_STOPS {
                    return Err("The gradient has no stops".into());
                }
                GradientFile { entries: vec![(String::new(), Gradient::from_preset(&p))], skipped: 0 }
            }
            Some([0, 5]) => read_grd5(&bytes[6..])?,
            Some([0, 3]) => read_grd3(bytes)?,
            Some([a, b]) => return Err(format!("GRD version {} is not supported", u16::from_be_bytes([*a, *b]))),
            _ => return Err("The GRD file is damaged".into()),
        }
    } else if is_gradient_file(bytes) {
        GradientFile { entries: vec![(String::new(), read_ggr(bytes)?)], skipped: 0 }
    } else {
        return Err("The file is not a gradient file (GRD or GGR)".into());
    };
    if file.entries.is_empty() {
        return Err("The file has no gradient that this program can read".into());
    }
    Ok(file)
}

fn read_color(d: &Descriptor) -> Option<SwatchColor> {
    let n = |k: &str| d.number(k).map(|v| v as f32);
    let c = match d.class.as_str() {
        "RGBC" => match (n("Rd  "), n("Grn "), n("Bl  ")) {
            (Some(r), Some(g), Some(b)) => SwatchColor::Rgb([r, g, b].map(|v| (v / 255.0).clamp(0.0, 1.0))),
            _ => SwatchColor::Rgb([n("redFloat")?, n("greenFloat")?, n("blueFloat")?].map(|v| v.clamp(0.0, 1.0))),
        },
        "HSBC" => {
            SwatchColor::Hsb([(n("H   ")? / 360.0).rem_euclid(1.0), (n("Strt")? / 100.0).clamp(0.0, 1.0), (n("Brgh")? / 100.0).clamp(0.0, 1.0)])
        }
        "CMYC" => SwatchColor::Cmyk([n("Cyn ")?, n("Mgnt")?, n("Ylw ")?, n("Blck")?].map(|v| (v / 100.0).clamp(0.0, 1.0))),
        "LbCl" => SwatchColor::Lab([n("Lmnc")?.clamp(0.0, 100.0), n("A   ")?.clamp(-128.0, 127.0), n("B   ")?.clamp(-128.0, 127.0)]),
        "Grsc" => SwatchColor::Gray(1.0 - (n("Gry ")? / 100.0).clamp(0.0, 1.0)),
        _ => return None,
    };
    c.is_finite().then_some(c)
}

fn write_color(c: &SwatchColor) -> Descriptor {
    let d = |v: f32| Item::Double(v as f64);
    match *c {
        SwatchColor::Rgb([r, g, b]) => Descriptor::new("RGBC").with("Rd  ", d(r * 255.0)).with("Grn ", d(g * 255.0)).with("Bl  ", d(b * 255.0)),
        SwatchColor::Hsb([h, s, b]) => {
            Descriptor::new("HSBC").with("H   ", Item::Unit(*b"#Ang", h as f64 * 360.0)).with("Strt", d(s * 100.0)).with("Brgh", d(b * 100.0))
        }
        SwatchColor::Cmyk([c, m, y, k]) => {
            Descriptor::new("CMYC").with("Cyn ", d(c * 100.0)).with("Mgnt", d(m * 100.0)).with("Ylw ", d(y * 100.0)).with("Blck", d(k * 100.0))
        }
        SwatchColor::Lab([l, a, b]) => Descriptor::new("LbCl").with("Lmnc", d(l)).with("A   ", d(a)).with("B   ", d(b)),
        SwatchColor::Gray(v) => Descriptor::new("Grsc").with("Gry ", d((1.0 - v) * 100.0)),
    }
}

fn sort_stops<T>(stops: &mut [Stop<T>]) {
    stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
}

/// Reads the `Grad` object of a preset file or of a layer style.
pub fn from_descriptor(d: &Descriptor) -> Option<Gradient> {
    let name = groups::plain_name(d.text("Nm  ").unwrap_or("Gradient"));
    if d.enumeration("GrdF") == Some("ClNs") {
        let range = |key: &str, default: f32| -> [f32; 4] {
            let l = d.list(key).unwrap_or(&[]);
            std::array::from_fn(|i| match l.get(i) {
                Some(Item::Int(v)) => (*v as f32 / 100.0).clamp(0.0, 1.0),
                Some(Item::Double(v)) => (*v as f32 / 100.0).clamp(0.0, 1.0),
                _ => default,
            })
        };
        let model = match d.enumeration("ClrS") {
            Some("HSBl" | "HSBC") => NoiseModel::Hsb,
            Some("LbCl" | "LabC") => NoiseModel::Lab,
            _ => NoiseModel::Rgb,
        };
        return Some(Gradient {
            name,
            kind: Kind::Noise(Noise {
                seed: d.number("RndS").unwrap_or(0.0) as i64 as u32,
                roughness: (d.number("Smth").unwrap_or(2048.0) as f32 / 4096.0).clamp(0.0, 1.0),
                model,
                transparency: d.bool("ShTr").unwrap_or(false),
                restrict_colors: d.bool("VctC").unwrap_or(false),
                min: range("Mnm ", 0.0),
                max: range("Mxm ", 1.0),
            }),
        });
    }
    let (cl, tl) = (d.list("Clrs")?, d.list("Trns").unwrap_or(&[]));
    if cl.is_empty() || cl.len() > MAX_STOPS || tl.len() > MAX_STOPS {
        return None;
    }
    let place = |s: &Descriptor| {
        let pos = (s.number("Lctn").unwrap_or(0.0) as f32 / 4096.0).clamp(0.0, 1.0);
        let mid = (s.number("Mdpn").unwrap_or(50.0) as f32 / 100.0).clamp(0.0, 1.0);
        (pos, mid)
    };
    let mut colors = Vec::with_capacity(cl.len());
    for i in cl {
        let Item::Descriptor(s) = i else { return None };
        let (pos, mid) = place(s);
        let value = match s.enumeration("Type") {
            Some("FrgC") => StopColor::Foreground,
            Some("BckC") => StopColor::Background,
            _ => StopColor::Fixed(read_color(s.descriptor("Clr ")?)?),
        };
        colors.push(Stop { pos, mid, value });
    }
    let mut opacity = Vec::with_capacity(tl.len());
    for i in tl {
        let Item::Descriptor(s) = i else { return None };
        let (pos, mid) = place(s);
        opacity.push(Stop { pos, mid, value: (s.number("Opct").unwrap_or(100.0) as f32 / 100.0).clamp(0.0, 1.0) });
    }
    if opacity.is_empty() {
        opacity.push(Stop { pos: 0.0, mid: 0.5, value: 1.0 });
    }
    sort_stops(&mut colors);
    sort_stops(&mut opacity);
    let smoothness = (d.number("Intr").unwrap_or(4096.0) as f32 / 4096.0).clamp(0.0, 1.0);
    Some(Gradient { name, kind: Kind::Solid { smoothness, colors, opacity } })
}

pub fn to_descriptor(g: &Gradient) -> Descriptor {
    let base = |form: &str| Descriptor::new("Grdn").with("Nm  ", Item::Text(g.name.clone())).with("GrdF", Item::Enum("GrdF".into(), form.into()));
    let place = |d: Descriptor, pos: f32, mid: f32| {
        d.with("Lctn", Item::Int((pos * 4096.0).round() as i32)).with("Mdpn", Item::Int((mid * 100.0).round() as i32))
    };
    let solid = |smoothness: f32, colors: &[Stop<StopColor>], opacity: &[Stop<f32>]| {
        let clrs = colors.iter().map(|s| {
            let (kind, d) = match &s.value {
                StopColor::Fixed(c) => ("UsrS", Descriptor::new("Clrt").with("Clr ", Item::Descriptor(write_color(c)))),
                StopColor::Foreground => ("FrgC", Descriptor::new("Clrt")),
                StopColor::Background => ("BckC", Descriptor::new("Clrt")),
            };
            Item::Descriptor(place(d.with("Type", Item::Enum("Clry".into(), kind.into())), s.pos, s.mid))
        });
        // Photoshop always writes an opacity at both ends.
        let mut op = opacity.to_vec();
        if let [only] = op.as_slice() {
            op = vec![Stop { pos: 0.0, ..only.clone() }, Stop { pos: 1.0, ..only.clone() }];
        }
        let trns = op
            .iter()
            .map(|s| Item::Descriptor(place(Descriptor::new("TrnS").with("Opct", Item::Unit(*b"#Prc", s.value as f64 * 100.0)), s.pos, s.mid)));
        base("CstS")
            .with("Intr", Item::Double(smoothness as f64 * 4096.0))
            .with("Clrs", Item::List(clrs.collect()))
            .with("Trns", Item::List(trns.collect()))
    };
    match &g.kind {
        Kind::Solid { smoothness, colors, opacity } => solid(*smoothness, colors, opacity),
        Kind::Segments { .. } => {
            let stops = g.stops(&ToolColors::default());
            let colors: Vec<_> =
                stops.iter().map(|(p, c)| Stop { pos: *p, mid: 0.5, value: StopColor::Fixed(SwatchColor::Rgb([c[0], c[1], c[2]])) }).collect();
            let opacity: Vec<_> = stops.iter().map(|(p, c)| Stop { pos: *p, mid: 0.5, value: c[3] }).collect();
            solid(1.0, &colors, &opacity)
        }
        Kind::Noise(n) => {
            let list = |v: &[f32; 4]| Item::List(v.iter().map(|v| Item::Int((v * 100.0).round() as i32)).collect());
            let model = match n.model {
                NoiseModel::Rgb => "RGBC",
                NoiseModel::Hsb => "HSBl",
                NoiseModel::Lab => "LbCl",
            };
            base("ClNs")
                .with("ShTr", Item::Bool(n.transparency))
                .with("VctC", Item::Bool(n.restrict_colors))
                .with("ClrS", Item::Enum("ClrS".into(), model.into()))
                .with("RndS", Item::Int(n.seed as i32))
                .with("Smth", Item::Int((n.roughness * 4096.0).round() as i32))
                .with("Mnm ", list(&n.min))
                .with("Mxm ", list(&n.max))
        }
    }
}

fn read_grd5(body: &[u8]) -> Result<GradientFile, String> {
    let (d, used) = Descriptor::parse_versioned(body).map_err(|e| format!("The GRD file is damaged: {e}"))?;
    let list = d.list("GrdL").ok_or("The GRD file has no list of gradients")?;
    if list.len() > MAX_GRADIENTS {
        return Err("The GRD file has too many gradients".into());
    }
    let names = groups::read(body.get(used..).unwrap_or(&[]), list.len()).unwrap_or_else(|| vec![String::new(); list.len()]);
    let mut out = GradientFile::default();
    for (item, group) in list.iter().zip(names) {
        let g = match item {
            Item::Descriptor(e) => from_descriptor(e.descriptor("Grad").unwrap_or(e)),
            _ => None,
        };
        match g {
            Some(g) => out.entries.push((group, g)),
            None => out.skipped += 1,
        }
    }
    Ok(out)
}

pub fn write_grd(gradients: &[Gradient]) -> Vec<u8> {
    let list = gradients.iter().map(|g| Item::Descriptor(Descriptor::new("Grdn").with("Grad", Item::Descriptor(to_descriptor(g)))));
    let mut out = b"8BGR\0\x05".to_vec();
    Descriptor::new("null").with("GrdL", Item::List(list.collect())).write_versioned(&mut out);
    out
}

/// Reads version 3. Adobe does not publish this version. Programs that read it agree on the
/// stops but not on the bytes after them, so the reader accepts only a layout that ends
/// exactly at the end of the file.
fn read_grd3(bytes: &[u8]) -> Result<GradientFile, String> {
    let layouts: [&dyn Fn(&mut Reader) -> Result<(), String>; 3] = [
        &|r| r.skip(6),
        &|r| {
            r.skip(2)?;
            if r.u16be()? == 1 { r.skip(2 + 32) } else { r.skip(2) }
        },
        &|r| r.skip(6 + 32),
    ];
    for tail in layouts {
        if let Ok(f) = grd3_with_tail(bytes, tail) {
            return Ok(f);
        }
    }
    Err("The GRD version 3 file is damaged".into())
}

fn grd3_with_tail(bytes: &[u8], tail: &dyn Fn(&mut Reader) -> Result<(), String>) -> Result<GradientFile, String> {
    let mut r = Reader::new(bytes, "GRD");
    r.skip(6)?;
    let count = r.u16be()? as usize;
    r.fits(count, 5)?;
    let mut out = GradientFile::default();
    for _ in 0..count {
        let name = r.pascal()?;
        let n = r.u16be()? as usize;
        r.fits(n, 20)?;
        let place = |loc: u32, mid: u32| ((loc as f32 / 4096.0).clamp(0.0, 1.0), (mid as f32 / 100.0).clamp(0.0, 1.0));
        let mut colors = Vec::with_capacity(n);
        let mut known = n > 0;
        for _ in 0..n {
            let (pos, mid) = place(r.u32be()?, r.u32be()?);
            let model = r.u16be()?;
            let v = [r.u16be()?, r.u16be()?, r.u16be()?, r.u16be()?];
            let value = match r.u16be()? {
                1 => StopColor::Foreground,
                2 => StopColor::Background,
                _ => match super::swatches::aco_color(model, v) {
                    Some(c) => StopColor::Fixed(c),
                    None => {
                        known = false;
                        StopColor::Foreground
                    }
                },
            };
            colors.push(Stop { pos, mid, value });
        }
        let n = r.u16be()? as usize;
        r.fits(n, 10)?;
        let mut opacity = Vec::with_capacity(n);
        for _ in 0..n {
            let (pos, mid) = place(r.u32be()?, r.u32be()?);
            opacity.push(Stop { pos, mid, value: r.u16be()?.min(255) as f32 / 255.0 });
        }
        tail(&mut r)?;
        if opacity.is_empty() {
            opacity.push(Stop { pos: 0.0, mid: 0.5, value: 1.0 });
        }
        sort_stops(&mut colors);
        sort_stops(&mut opacity);
        if known {
            out.entries.push((String::new(), Gradient { name: groups::plain_name(&name), kind: Kind::Solid { smoothness: 1.0, colors, opacity } }));
        } else {
            out.skipped += 1;
        }
    }
    if r.at_end() { Ok(out) } else { Err(r.damaged()) }
}

pub fn read_ggr(bytes: &[u8]) -> Result<Gradient, String> {
    let text = text_file(bytes);
    let mut lines = text.lines().map(str::trim);
    if !lines.next().is_some_and(|l| l.starts_with("GIMP Gradient")) {
        return Err("The file is not a GIMP gradient".into());
    }
    let mut name = "Gradient".to_string();
    let mut next = lines.next().ok_or("The GGR file is damaged")?;
    if let Some(n) = next.strip_prefix("Name:") {
        name = n.trim().to_string();
        next = lines.next().ok_or("The GGR file is damaged")?;
    }
    let count: usize = next.parse().map_err(|_| "The GGR file has no segment count")?;
    if count == 0 || count > MAX_STOPS {
        return Err("The GGR file has a segment count that is not valid".into());
    }
    let mut segments: Vec<Segment> = Vec::new();
    for _ in 0..count {
        let line = lines.next().ok_or("The GGR file ends too early")?;
        let v: Vec<f32> =
            line.split_whitespace().map(str::parse).collect::<Result<_, _>>().map_err(|_| "The GGR file has a value that is not a number")?;
        if v.len() < 11 || v.iter().any(|v| !v.is_finite()) {
            return Err("The GGR file has a segment that is not complete".into());
        }
        let left = segments.last().map_or(0.0, |s| s.right);
        let right = v[2].clamp(left, 1.0);
        let code = |i: usize, max: f32| -> Result<u8, String> {
            match v.get(i) {
                None => Ok(0),
                Some(c) if (0.0..=max).contains(c) && c.fract() == 0.0 => Ok(*c as u8),
                Some(c) => Err(format!("The GGR file has the unknown code {c}")),
            }
        };
        let blend = match v.get(11) {
            Some(_) => code(11, 5.0)?,
            None => 0,
        };
        let c = |i: usize| -> [f32; 4] { std::array::from_fn(|k| v.get(i + k).copied().unwrap_or(1.0).clamp(0.0, 1.0)) };
        segments.push(Segment {
            left,
            mid: v[1].clamp(left, right),
            right,
            colors: [c(3), c(7)],
            blend,
            space: code(12, 2.0)?,
            ends: [code(13, 4.0)?, code(14, 4.0)?],
        });
    }
    if let Some(s) = segments.last_mut() {
        s.right = 1.0;
    }
    Ok(Gradient { name, kind: Kind::Segments { segments } })
}

pub fn write_ggr(g: &Gradient) -> String {
    let made;
    let segments = match &g.kind {
        Kind::Segments { segments } => segments,
        _ => {
            let stops = g.stops(&ToolColors::default());
            made = stops
                .windows(2)
                .filter(|w| w[1].0 > w[0].0)
                .map(|w| Segment {
                    left: w[0].0,
                    mid: (w[0].0 + w[1].0) / 2.0,
                    right: w[1].0,
                    colors: [w[0].1, w[1].1],
                    blend: 0,
                    space: 0,
                    ends: [0, 0],
                })
                .collect::<Vec<_>>();
            &made
        }
    };
    let name: String = g.name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut out = format!("GIMP Gradient\nName: {name}\n{}\n", segments.len());
    for s in segments {
        let _ = write!(out, "{:.6} {:.6} {:.6}", s.left, s.mid, s.right);
        for v in s.colors.iter().flatten() {
            let _ = write!(out, " {v:.6}");
        }
        let _ = writeln!(out, " {} {} {} {}", s.blend, s.space, s.ends[0], s.ends[1]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::bytes::Put;
    use super::*;

    fn close(a: [f32; 4], b: [f32; 4]) {
        assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 0.004), "{a:?} {b:?}");
    }

    fn sample() -> Gradient {
        let c = |pos, mid, value| Stop { pos, mid, value };
        Gradient {
            name: "Test <&> \u{1F308}".into(),
            kind: Kind::Solid {
                smoothness: 1.0,
                colors: vec![
                    c(0.0, 0.5, StopColor::Fixed(SwatchColor::from_rgb8([255, 0, 0]))),
                    c(0.25, 0.25, StopColor::Fixed(SwatchColor::Cmyk([1.0, 0.0, 0.0, 0.5]))),
                    c(0.5, 0.5, StopColor::Foreground),
                    c(0.75, 0.5, StopColor::Fixed(SwatchColor::Hsb([0.5, 0.5, 1.0]))),
                    c(1.0, 0.5, StopColor::Background),
                ],
                opacity: vec![Stop { pos: 0.0, mid: 0.5, value: 1.0 }, Stop { pos: 1.0, mid: 0.75, value: 0.25 }],
            },
        }
    }

    #[test]
    fn midpoints_and_tool_colors_change_the_result() {
        let tools = ToolColors { fg: [0.0, 1.0, 0.0], bg: [0.0, 0.0, 1.0] };
        let g = sample();
        close(g.color_at(0.0, &tools), [1.0, 0.0, 0.0, 1.0]);
        // The middle color is at one quarter of the first segment.
        let (a, b) = (g.color_at(0.0, &tools), g.color_at(0.25, &tools));
        let m = g.color_at(0.0625, &tools);
        assert!((m[0] - (a[0] + b[0]) / 2.0).abs() < 0.003 && (m[2] - (a[2] + b[2]) / 2.0).abs() < 0.003, "{a:?} {m:?} {b:?}");
        assert!((g.color_at(0.5, &tools)[1] - 1.0).abs() < 1e-5);
        assert!((g.color_at(1.0, &tools)[2] - 1.0).abs() < 1e-5);
        assert!((g.color_at(0.75, &tools)[3] - 0.625).abs() < 1e-5);
    }

    #[test]
    fn version_5_files_keep_all_values() {
        let noise = Gradient {
            name: "Noise".into(),
            kind: Kind::Noise(Noise {
                seed: 1234,
                roughness: 0.5,
                model: NoiseModel::Hsb,
                transparency: true,
                restrict_colors: true,
                min: [0.0, 0.25, 0.5, 0.75],
                max: [1.0, 0.5, 1.0, 1.0],
            }),
        };
        let bytes = write_grd(&[sample(), noise.clone()]);
        let f = read(&bytes).unwrap();
        assert_eq!((f.entries.len(), f.skipped), (2, 0));
        assert_eq!(f.entries[1].1, noise);
        let tools = ToolColors::default();
        assert_eq!(f.entries[0].1.name, sample().name);
        for i in 0..=100 {
            close(f.entries[0].1.color_at(i as f32 / 100.0, &tools), sample().color_at(i as f32 / 100.0, &tools));
        }
        for n in 0..bytes.len() {
            assert!(read(&bytes[..n]).is_err(), "{n}");
        }
        for i in 0..bytes.len() {
            let mut b = bytes.clone();
            b[i] ^= 0x5A;
            if let Ok(f) = read(&b) {
                f.entries.iter().for_each(|g| assert!(g.1.color_at(0.4, &tools).iter().all(|v| v.is_finite())));
            }
        }
    }

    #[test]
    fn a_file_without_readable_gradients_is_an_error() {
        assert!(read(b"8BGR").is_err());
        assert!(read(b"8BGR\0\x05").is_err());
        assert!(read(b"8BGR\0\x05random bytes that are no descriptor").is_err());
        assert!(read(b"8BGR\0\x02\0\0\0\0\0\0").unwrap_err().contains("version 2"));
        assert!(read(&write_grd(&[])).is_err());
    }

    #[test]
    fn version_3_files_from_the_layout_are_read() {
        let mut b = b"8BGR\0\x03\0\x01".to_vec();
        b.pascal("Old");
        b.u16be(2);
        for (loc, v) in [(0u32, [65535u16, 0, 0, 0]), (4096, [0, 0, 65535, 0])] {
            b.u32be(loc);
            b.u32be(50);
            b.u16be(0);
            v.iter().for_each(|v| b.u16be(*v));
            b.u16be(0);
        }
        b.u16be(2);
        for (loc, a) in [(0u32, 255u16), (4096, 0)] {
            b.u32be(loc);
            b.u32be(50);
            b.u16be(a);
        }
        b.extend_from_slice(&[0; 6]);
        let f = read(&b).unwrap();
        assert_eq!(f.entries[0].1.name, "Old");
        close(f.entries[0].1.color_at(0.5, &ToolColors::default()), [0.5, 0.0, 0.5, 0.5]);
        for n in 0..b.len() {
            assert!(read(&b[..n]).is_err());
        }
    }

    #[test]
    fn gimp_blend_functions_follow_the_specification() {
        let file =
            |blend: u8, space: u8| format!("GIMP Gradient\nName: A \"b\" <c>\n1\n0.000000 0.250000 1.000000 0 0 0 1 1 1 1 1 {blend} {space} 0 0\n");
        let tools = ToolColors::default();
        let at = |blend, t| read(file(blend, 0).as_bytes()).unwrap().entries[0].1.color_at(t, &tools)[0];
        assert!((at(0, 0.25) - 0.5).abs() < 1e-5 && (at(0, 0.625) - 0.75).abs() < 1e-5);
        assert!((at(1, 0.25) - 0.5).abs() < 1e-5 && (at(1, 0.0625) - 0.25).abs() < 1e-5);
        assert!((at(2, 0.25) - 0.5).abs() < 1e-5 && (at(2, 0.125) - 0.14645).abs() < 1e-4);
        assert!((at(3, 0.25) - 0.75f32.sqrt()).abs() < 1e-5);
        assert!((at(4, 0.25) - (1.0 - 0.75f32.sqrt())).abs() < 1e-5);
        assert!(at(5, 0.2499) == 0.0 && at(5, 0.25) == 1.0);
        // Hue from red to green, counter-clockwise through yellow and clockwise through blue.
        let hue = |space: u8| {
            let f = format!("GIMP Gradient\nName: h\n1\n0 0.5 1 1 0 0 1 0 1 0 1 0 {space} 0 0\n");
            read(f.as_bytes()).unwrap().entries[0].1.color_at(0.5, &tools)
        };
        close(hue(1), [1.0, 1.0, 0.0, 1.0]);
        close(hue(2), [0.0, 0.0, 1.0, 1.0]);
        assert!(read(file(9, 0).as_bytes()).is_err());
        let text = file(1, 2);
        for n in 0..text.len() - 1 {
            let _ = read(&text.as_bytes()[..n]);
        }
        assert_eq!(read(write_ggr(&read(text.as_bytes()).unwrap().entries[0].1).as_bytes()).unwrap().entries, read(text.as_bytes()).unwrap().entries);
    }

    #[test]
    fn exported_stops_follow_the_gradient() {
        let tools = ToolColors::default();
        let curved = read_ggr(b"GIMP Gradient\nName: c\n2\n0 0.1 0.5 1 0 0 1 0 0 1 0 1 1 0 0\n0.5 0.8 1 1 1 1 1 0 0 0 1 2 0 0 0\n").unwrap();
        for g in [sample(), curved] {
            let stops: Vec<Stop<[f32; 4]>> = g.stops(&tools).into_iter().map(|(pos, value)| Stop { pos, mid: 0.5, value }).collect();
            for i in 0..=1000 {
                let t = i as f32 / 1000.0;
                let (a, b, f) = between(&stops, t).unwrap();
                let c: [f32; 4] = std::array::from_fn(|k| lerp(a[k], b[k], f));
                // The curves have an infinite slope at some ends, so allow a small error.
                assert!(c.iter().zip(g.color_at(t, &tools)).all(|(a, b)| (a - b).abs() < 0.03), "{} {t}", g.name);
            }
            crate::studio5::formats::xml::parse_str(&g.svg(&tools)).unwrap();
            assert!(g.css(90.0, &tools).starts_with("linear-gradient(90deg, #ff0000"));
            assert!(!g.to_preset(&tools).stops.is_empty());
        }
    }
}
