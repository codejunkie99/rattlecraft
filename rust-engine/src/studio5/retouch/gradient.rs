//! The Gradient tool and live gradient layers.
//!
//! A gradient has color stops and opacity stops with their own positions and midpoints. The
//! method selects the space between two colors: encoded values, linear light, or Oklab.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::formats_pro::GradientPreset;
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::{FillSpec, Layer};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::compositor::style::{EffectFill, GradientFill, GradientStop, GradientStyle};
use crate::studio5::params::{ParamSpec, Params, Unit, parse_color};

use super::adjust::insert_above;
use super::brush::{Sample, parse_points};
use super::canvas::{Bounds, Px, Target, decode, encode, to_byte};
use super::clone::{PAINT, PLANE, mode_from_index, plane, rgb_of};
use super::mix::{Rgb, luma, over, sat};
use super::noise::hash01;
use super::stroke::{DragTool, Opened, rows_mut};
use super::{read, specs};

pub const STYLE_NAMES: &[&str] = &["linear", "radial", "angle", "reflected", "diamond"];
const STYLES: [GradientStyle; 5] =
    [GradientStyle::Linear, GradientStyle::Radial, GradientStyle::Angle, GradientStyle::Reflected, GradientStyle::Diamond];

const LOOK: [ParamSpec; 11] = [
    ParamSpec::choice("style", "Style", STYLE_NAMES, 0),
    ParamSpec::choice("method", "Method", &["perceptual", "linear", "classic"], 0),
    ParamSpec::bool("reverse", "Reverse", false),
    ParamSpec::bool("dither", "Dither", true),
    ParamSpec::bool("transparency", "Transparency", true),
    ParamSpec::choice("type", "Gradient Type", &["solid", "noise"], 0),
    ParamSpec::float("roughness", "Roughness", Unit::Percent, 0.0, 100.0, 50.0),
    ParamSpec::choice("colorModel", "Noise Color Model", &["rgb", "hsb", "lab"], 0),
    ParamSpec::bool("restrictColors", "Restrict Noise Colors", true),
    ParamSpec::bool("noiseTransparency", "Noise Transparency", false),
    ParamSpec::int("seed", "Random Seed", Unit::None, 0, 1_000_000, 1),
];

pub const GRADIENT_SPECS: &[ParamSpec] = specs![LOOK, PAINT, PLANE];
pub const LAYER_SPECS: &[ParamSpec] = specs![LOOK, PAINT];

/// The largest number of stops of one kind.
const MAX_STOPS: usize = 256;
const TABLE: usize = 16_384;

/// A stop: the position, the value, and the midpoint between this stop and the next one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop<T> {
    pub pos: f32,
    pub value: T,
    pub midpoint: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Perceptual,
    Linear,
    Classic,
}

/// Oklab from encoded sRGB.
pub fn to_oklab(c: Rgb) -> Rgb {
    let [r, g, b] = c.map(decode);
    let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Encoded sRGB from Oklab.
pub fn from_oklab(c: Rgb) -> Rgb {
    let l = (c[0] + 0.396_337_78 * c[1] + 0.215_803_76 * c[2]).powi(3);
    let m = (c[0] - 0.105_561_346 * c[1] - 0.063_854_17 * c[2]).powi(3);
    let s = (c[0] - 0.089_484_18 * c[1] - 1.291_485_5 * c[2]).powi(3);
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
    .map(encode)
}

/// Finds the two stops around `t`, and the position between them with the midpoint applied.
fn between<T: Copy>(stops: &[Stop<T>], t: f32) -> (T, T, f32) {
    let k = stops.partition_point(|s| s.pos <= t);
    if k == 0 {
        return (stops[0].value, stops[0].value, 0.0);
    }
    if k == stops.len() {
        return (stops[k - 1].value, stops[k - 1].value, 0.0);
    }
    let (a, b) = (&stops[k - 1], &stops[k]);
    let u = (t - a.pos) / (b.pos - a.pos).max(1e-9);
    let m = a.midpoint.clamp(0.001, 0.999);
    (a.value, b.value, if u < m { 0.5 * u / m } else { 0.5 + 0.5 * (u - m) / (1.0 - m) })
}

/// The colors of a gradient from position 0 to 1.
#[derive(Clone, Debug, PartialEq)]
pub struct Ramp {
    pub colors: Vec<Stop<Rgb>>,
    /// Opacity from 0 to 1.
    pub opacities: Vec<Stop<f32>>,
    pub method: Method,
}

impl Ramp {
    pub fn at(&self, t: f32) -> Px {
        let (a, b, u) = between(&self.colors, t);
        let c = if u <= 0.0 {
            a
        } else if u >= 1.0 {
            b
        } else {
            let mix = |a: Rgb, b: Rgb| -> Rgb { std::array::from_fn(|c| a[c] + (b[c] - a[c]) * u) };
            match self.method {
                Method::Classic => mix(a, b),
                Method::Linear => mix(a.map(decode), b.map(decode)).map(encode),
                Method::Perceptual => from_oklab(mix(to_oklab(a), to_oklab(b))),
            }
        };
        let (x, y, v) = between(&self.opacities, t);
        [c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0), x + (y - x) * v]
    }
}

/// A gradient with random colors.
#[derive(Clone, Debug, PartialEq)]
pub struct Noise {
    /// From 0 to 1. A rough gradient has more and shorter color changes.
    pub roughness: f32,
    /// 0 is RGB, 1 is HSB, 2 is Lab.
    pub model: usize,
    pub restrict: bool,
    pub transparency: bool,
    pub seed: u32,
}

impl Noise {
    pub fn at(&self, t: f32) -> Px {
        // Waves with a double number of steps each time. The roughness is the strength of the
        // fast waves.
        let channel = |k: u32| {
            let (mut sum, mut total, mut amp) = (0.0, 0.0, 1.0f32);
            for octave in 0..6u32 {
                let n = 3.0 * 2f32.powi(octave as i32);
                let (i, f) = ((t * n).floor(), (t * n).fract());
                let s = f * f * (3.0 - 2.0 * f);
                let r = |j: f32| hash01(j as u32, octave * 8 + k, self.seed);
                sum += amp * (r(i) + (r(i + 1.0) - r(i)) * s);
                total += amp;
                amp *= 0.15 + 0.8 * self.roughness;
            }
            // The sum of random values stays near the center. This uses more of the range.
            ((sum / total - 0.5) * 1.6 + 0.5).clamp(0.0, 1.0)
        };
        let v = [channel(0), channel(1), channel(2)];
        let mut c = match self.model {
            0 => v,
            1 => hsb(v[0], v[1], v[2]),
            _ => from_oklab([v[0], (v[1] - 0.5) * 0.5, (v[2] - 0.5) * 0.5]).map(|v| v.clamp(0.0, 1.0)),
        };
        if self.restrict {
            // Printable colors have a limited saturation.
            let (y, s) = (luma(c), sat(c));
            if s > 0.6 {
                c = c.map(|v| y + (v - y) * 0.6 / s);
            }
        }
        [c[0], c[1], c[2], if self.transparency { channel(3) } else { 1.0 }]
    }
}

fn hsb(h: f32, s: f32, b: f32) -> Rgb {
    let f = |n: f32| {
        let k = (n + h * 6.0) % 6.0;
        b - b * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

/// The position of a pixel in the gradient. `a` is the start and `b` the end of the drag.
pub fn position(style: GradientStyle, a: (f64, f64), b: (f64, f64), x: f64, y: f64) -> f32 {
    let (dx, dy, px, py) = (b.0 - a.0, b.1 - a.1, x - a.0, y - a.1);
    let len2 = dx * dx + dy * dy;
    let (u, v) = ((px * dx + py * dy) / len2, (dx * py - dy * px) / len2);
    let t = match style {
        GradientStyle::Linear => u,
        GradientStyle::Radial => u.hypot(v),
        // Counterclockwise on the screen. The y axis goes down, so the sign changes.
        GradientStyle::Angle => (-v.atan2(u) / std::f64::consts::TAU).rem_euclid(1.0),
        GradientStyle::Reflected => u.abs(),
        GradientStyle::Diamond => u.abs() + v.abs(),
    };
    t.clamp(0.0, 1.0) as f32
}

/// All settings of a gradient without its position.
#[derive(Clone, Debug)]
pub struct Gradient {
    pub style: GradientStyle,
    pub reverse: bool,
    pub dither: bool,
    pub ramp: Ramp,
    table: Arc<Vec<Px>>,
}

impl Gradient {
    /// The color at a position in the document, for the drag from `a` to `b`.
    pub fn color(&self, a: (f64, f64), b: (f64, f64), x: i32, y: i32) -> Px {
        let t = position(self.style, a, b, x as f64 + 0.5, y as f64 + 0.5);
        let at = (if self.reverse { 1.0 - t } else { t }) * TABLE as f32;
        let i = (at as usize).min(TABLE - 1);
        let (p, q, f) = (self.table[i], self.table[i + 1], at - i as f32);
        let mut c: Px = std::array::from_fn(|k| p[k] + (q[k] - p[k]) * f);
        if self.dither {
            // Noise with a triangular distribution removes the steps of 8-bit channels. The
            // mean color stays exact.
            for (k, v) in c[..3].iter_mut().enumerate() {
                let (r, s) = (hash01(x as u32, y as u32, 11 + 2 * k as u32), hash01(x as u32, y as u32, 12 + 2 * k as u32));
                *v += (r - s) / 255.0;
            }
        }
        c
    }
}

/// What a gradient uses if the parameters have no colors.
struct Defaults<'a> {
    colors: [Rgba8; 2],
    presets: &'a [GradientPreset],
}

impl<'a> Defaults<'a> {
    fn of(session: &'a StudioSession) -> Self {
        Self { colors: [session.foreground, session.background], presets: &session.gradients }
    }
}

/// Reads the settings: `stops` and `opacityStops`, or `preset`, or the session colors.
fn read_gradient(defaults: &Defaults, params: &Value, v: &crate::studio5::filters::registry::Values) -> Result<Gradient, String> {
    let p = Params(params);
    let method = [Method::Perceptual, Method::Linear, Method::Classic][v.choice("method").min(2)];
    let full = vec![Stop { pos: 0.0, value: 1.0, midpoint: 0.5 }];
    let (mut colors, mut opacities) = (Vec::new(), full.clone());
    if let Some(list) = p.array("stops")? {
        for s in check_count("stops", list)? {
            let (pos, midpoint) = stop_place("stops", s)?;
            let c = s.get("color").or_else(|| s.get(1)).and_then(parse_color).ok_or("`stops`: each stop needs a `color` such as \"#336699\"")?;
            colors.push(Stop { pos, value: rgb_of(c), midpoint });
        }
    } else if let Some(name) = p.str("preset")? {
        let g = defaults.presets.iter().find(|g| g.name.eq_ignore_ascii_case(name) && !g.stops.is_empty()).ok_or_else(|| {
            let names: Vec<&str> = defaults.presets.iter().map(|g| g.name.as_str()).collect();
            format!("`preset`: there is no gradient \"{name}\". The gradients are: {}", names.join(", "))
        })?;
        opacities.clear();
        for (at, c) in &g.stops {
            let pos = *at as f32 / 255.0;
            colors.push(Stop { pos, value: rgb_of(Rgba8::new(c[0], c[1], c[2], 255)), midpoint: 0.5 });
            opacities.push(Stop { pos, value: c[3] as f32 / 255.0, midpoint: 0.5 });
        }
    } else {
        for (pos, c) in [(0.0, defaults.colors[0]), (1.0, defaults.colors[1])] {
            colors.push(Stop { pos, value: rgb_of(c), midpoint: 0.5 });
        }
    }
    if let Some(list) = p.array("opacityStops")? {
        opacities.clear();
        for s in check_count("opacityStops", list)? {
            let (pos, midpoint) = stop_place("opacityStops", s)?;
            let o = s.get("opacity").or_else(|| s.get(1)).and_then(Value::as_f64).filter(|o| (0.0..=100.0).contains(o));
            opacities.push(Stop { pos, value: o.ok_or("`opacityStops`: each stop needs an `opacity` from 0 to 100")? as f32 / 100.0, midpoint });
        }
    }
    if !v.bool("transparency") {
        opacities = full;
    }
    colors.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    opacities.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    let mut ramp = Ramp { colors, opacities, method };
    let table: Vec<Px> = if v.choice("type") == 1 {
        let noise = Noise {
            roughness: v.float("roughness") / 100.0,
            model: v.choice("colorModel"),
            restrict: v.bool("restrictColors"),
            transparency: v.bool("noiseTransparency"),
            seed: v.int("seed") as u32,
        };
        // Other parts of the program know only stops, so they get samples of the noise.
        let at = |i: usize| i as f32 / 64.0;
        ramp.colors = (0..=64).map(|i| Stop { pos: at(i), value: super::mix::rgb(noise.at(at(i))), midpoint: 0.5 }).collect();
        ramp.opacities = (0..=64).map(|i| Stop { pos: at(i), value: noise.at(at(i))[3], midpoint: 0.5 }).collect();
        (0..=TABLE).map(|i| noise.at(i as f32 / TABLE as f32)).collect()
    } else {
        (0..=TABLE).map(|i| ramp.at(i as f32 / TABLE as f32)).collect()
    };
    Ok(Gradient { style: STYLES[v.choice("style").min(4)], reverse: v.bool("reverse"), dither: v.bool("dither"), ramp, table: Arc::new(table) })
}

fn check_count<'a>(key: &str, list: &'a [Value]) -> Result<&'a [Value], String> {
    if list.is_empty() || list.len() > MAX_STOPS {
        return Err(format!("`{key}` must have 1 to {MAX_STOPS} stops"));
    }
    Ok(list)
}

/// Reads `pos` and `midpoint` of a stop, or the short form `[pos, value, midpoint]`.
fn stop_place(key: &str, s: &Value) -> Result<(f32, f32), String> {
    let num = |name: &str, i: usize| s.get(name).or_else(|| s.get(i)).filter(|v| !v.is_null());
    let unit = |v: &Value| v.as_f64().filter(|v| (0.0..=1.0).contains(v)).map(|v| v as f32);
    let pos = num("pos", 0).and_then(unit).ok_or_else(|| format!("`{key}`: each stop needs a `pos` from 0 to 1"))?;
    let mid = match num("midpoint", 2) {
        None => 0.5,
        Some(v) => unit(v).ok_or_else(|| format!("`{key}`: `midpoint` must be between 0 and 1"))?,
    };
    Ok((pos, mid))
}

struct GradientTool {
    gradient: Gradient,
    mode: BlendMode,
    opacity: f32,
    first: Option<Sample>,
    last: Option<Sample>,
}

impl DragTool for GradientTool {
    fn drag(&mut self, target: &mut Target, session: &mut StudioSession, samples: &[Sample]) -> Result<Bounds, String> {
        let Some(last) = samples.last() else { return Ok(Bounds::EMPTY) };
        let a = *self.first.get_or_insert(samples[0]);
        self.last = Some(*last);
        let (a, b) = ((a.x, a.y), (last.x, last.y));
        let area = target.canvas;
        let (before, lock, selection) = (target.before.clone(), target.alpha_lock, target.selection().cloned());
        let (g, mode, opacity, empty) = (&self.gradient, self.mode, self.opacity, a == b);
        target.render(session, area, &|y, x0, out| {
            before.read_row(y, x0, out);
            if empty {
                return;
            }
            for (i, o) in out.iter_mut().enumerate() {
                let x = x0 + i as i32;
                let s = selection.as_ref().map_or(1.0, |m| m.get(x as u32, y as u32) as f32 / 255.0);
                if s > 0.0 {
                    *o = over(mode, *o, g.color(a, b, x, y), opacity * s, lock, x, y);
                }
            }
        })?;
        Ok(area)
    }

    fn finish(&mut self, _target: &mut Target, _session: &mut StudioSession) -> Result<Value, String> {
        match (self.first, self.last) {
            (Some(a), Some(b)) if (a.x, a.y) != (b.x, b.y) => Ok(json!({"from": [a.x, a.y], "to": [b.x, b.y]})),
            _ => Err("`points` must have a start point and a different end point".into()),
        }
    }
}

pub fn open_gradient(session: &mut StudioSession, params: &Value) -> Result<Opened, String> {
    let v = read(GRADIENT_SPECS, params)?;
    let gradient = read_gradient(&Defaults::of(session), params, &v)?;
    let target = Target::open(session, plane(&v))?;
    let tool = GradientTool { gradient, mode: mode_from_index(v.choice("mode")), opacity: v.float("opacity") / 100.0, first: None, last: None };
    Ok(Opened::drag("Gradient", target, tool))
}

/// The complete description of a gradient fill layer.
///
/// The compositor calls [`LiveGradient::surface`] to draw the layer in full quality. Without
/// this call it uses the simpler description in `v5.compositor.fills`.
#[derive(Clone, Debug)]
pub struct LiveGradient {
    pub from: (f64, f64),
    pub to: (f64, f64),
    pub gradient: Gradient,
    /// The parameters of the command, for the project file.
    pub params: Value,
}

impl LiveGradient {
    pub fn read(session: &StudioSession, params: &Value) -> Result<LiveGradient, String> {
        Self::build(&Defaults::of(session), (session.doc.w as f64, session.doc.h as f64), params)
    }

    /// Reads the parameters that [`LiveGradient::params`] has. They do not need a session.
    pub fn from_params(params: &Value) -> Result<LiveGradient, String> {
        Self::build(&Defaults { colors: [Rgba8::black(), Rgba8::white()], presets: &[] }, (1.0, 1.0), params)
    }

    fn build(defaults: &Defaults, (w, h): (f64, f64), params: &Value) -> Result<LiveGradient, String> {
        let v = read(LAYER_SPECS, params)?;
        let gradient = read_gradient(defaults, params, &v)?;
        let (from, to) = if params.get("points").is_some() {
            let p = parse_points(params)?;
            let (a, b) = (p[0], p[p.len() - 1]);
            ((a.x, a.y), (b.x, b.y))
        } else if matches!(gradient.style, GradientStyle::Linear) {
            ((w / 2.0, 0.0), (w / 2.0, h))
        } else {
            ((w / 2.0, h / 2.0), (w, h / 2.0))
        };
        if from == to {
            return Err("`points` must have a start point and a different end point".into());
        }
        // The project file keeps the stops, because the session colors can change later.
        let mut params = params.as_object().cloned().unwrap_or_default();
        params.insert("points".into(), json!([[from.0, from.1], [to.0, to.1]]));
        if v.choice("type") == 0 {
            let hex = |c: Rgb| {
                let b = c.map(to_byte);
                json!([b[0], b[1], b[2]])
            };
            let stops: Vec<Value> =
                gradient.ramp.colors.iter().map(|s| json!({"pos": s.pos, "color": hex(s.value), "midpoint": s.midpoint})).collect();
            let opacities: Vec<Value> =
                gradient.ramp.opacities.iter().map(|s| json!({"pos": s.pos, "opacity": s.value * 100.0, "midpoint": s.midpoint})).collect();
            params.insert("stops".into(), json!(stops));
            params.insert("opacityStops".into(), json!(opacities));
            params.remove("preset");
        }
        Ok(LiveGradient { from, to, gradient, params: Value::Object(params) })
    }

    /// The pixels of the layer on `area`.
    pub fn surface(&self, area: Bounds) -> Surface {
        let mut s = Surface::blank(area.w().max(1) as u32, area.h().max(1) as u32);
        rows_mut(&mut s.data, area.w().max(1) * 4, area.area(), |j, row| {
            for (i, o) in row.chunks_exact_mut(4).enumerate() {
                o.copy_from_slice(&self.gradient.color(self.from, self.to, area.x0 + i as i32, area.y0 + j as i32).map(to_byte));
            }
        });
        s
    }

    /// The description for a compositor that knows only [`GradientFill`]. More stops show the
    /// midpoints and the method.
    fn fill(&self) -> GradientFill {
        let g = &self.gradient;
        let stops = (0..=32)
            .map(|i| {
                let pos = i as f32 / 32.0;
                let c = g.table[(pos * TABLE as f32) as usize];
                GradientStop { pos, color: [to_byte(c[0]), to_byte(c[1]), to_byte(c[2])], opacity: c[3] }
            })
            .collect();
        let angle = (self.from.1 - self.to.1).atan2(self.to.0 - self.from.0).to_degrees() as f32;
        GradientFill {
            stops,
            style: g.style,
            angle_deg: angle,
            scale: 1.0,
            reverse: g.reverse,
            align_with_layer: false,
            dither: g.dither,
            smoothness: 0.0,
        }
    }
}

/// `retouch.gradientLayer`: adds a fill layer with a gradient that stays editable.
pub fn gradient_layer(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let v = read(LAYER_SPECS, params)?;
    let live = LiveGradient::read(session, params)?;
    let layer_id = Params(params).u32("layer", 0, 0..=u32::MAX)?;
    let idx = if layer_id == 0 {
        None
    } else {
        let known = session.doc.find_layer_index(layer_id).filter(|_| session.v5.retouch.live_gradients.contains_key(&layer_id));
        Some(known.ok_or_else(|| format!("`layer`: {layer_id} is not a gradient layer"))?)
    };
    if let Some(i) = idx
        && session.doc.layers[i].flags.locked_all
    {
        return Err("The layer is locked".into());
    }
    session.push_history("Gradient Layer");
    let g = &live.gradient;
    let end = |t: f32| {
        let c = g.table[((if g.reverse { 1.0 - t } else { t }) * TABLE as f32) as usize].map(to_byte);
        Rgba8::new(c[0], c[1], c[2], c[3])
    };
    let angle = (live.to.1 - live.from.1).atan2(live.to.0 - live.from.0).to_degrees().round().rem_euclid(360.0) as i32;
    // This simple form is for old readers of the project file.
    let spec = if matches!(g.style, GradientStyle::Linear | GradientStyle::Reflected) {
        FillSpec::LinearGradient { start: end(0.0), end: end(1.0), angle_deg: angle }
    } else {
        FillSpec::RadialGradient { inner: end(0.0), outer: end(1.0) }
    };
    let i = match idx {
        Some(i) => i,
        None => {
            let below = session.active_layer_idx();
            insert_above(session, below, Layer::new_fill(0, b"Gradient Fill", spec));
            session.doc.active_layer
        }
    };
    let l = &mut session.doc.layers[i];
    l.fill = spec;
    l.blend = mode_from_index(v.choice("mode"));
    l.opacity = to_byte(v.float("opacity") / 100.0);
    let id = l.id;
    session.v5.compositor.fills.insert(id, EffectFill::Gradient(live.fill()));
    session.v5.retouch.live_gradients.insert(id, live);
    session.dirty = true;
    Ok(json!({"layer": id, "index": i}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Px, b: Px, limit: f32) {
        assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() <= limit), "{a:?} {b:?}");
    }

    fn ramp(method: Method, mid: f32) -> Ramp {
        let c = |pos, value, midpoint| Stop { pos, value, midpoint };
        Ramp {
            colors: vec![c(0.0, [1.0, 0.0, 0.0], mid), c(1.0, [0.0, 0.0, 1.0], 0.5)],
            opacities: vec![Stop { pos: 0.0, value: 1.0, midpoint: 0.5 }],
            method,
        }
    }

    #[test]
    fn oklab_has_the_published_values() {
        let c = to_oklab([1.0, 0.0, 0.0]);
        near([c[0], c[1], c[2], 0.0], [0.627_96, 0.224_86, 0.125_85, 0.0], 1e-4);
        let w = to_oklab([1.0; 3]);
        near([w[0], w[1], w[2], 0.0], [1.0, 0.0, 0.0, 0.0], 1e-4);
        for c in [[0.2, 0.5, 0.9], [0.0, 1.0, 0.0], [0.03, 0.01, 0.02]] {
            let b = from_oklab(to_oklab(c));
            near([b[0], b[1], b[2], 0.0], [c[0], c[1], c[2], 0.0], 2e-3);
        }
    }

    #[test]
    fn each_method_has_the_known_middle_color() {
        near(ramp(Method::Classic, 0.5).at(0.5), [0.5, 0.0, 0.5, 1.0], 1e-6);
        // Half of the light is the encoded value 0.7354.
        near(ramp(Method::Linear, 0.5).at(0.5), [0.735_36, 0.0, 0.735_36, 1.0], 1e-4);
        near(ramp(Method::Perceptual, 0.5).at(0.5), [140.0 / 255.0, 83.0 / 255.0, 162.0 / 255.0, 1.0], 0.004);
        // The midpoint moves the middle color.
        near(ramp(Method::Classic, 0.25).at(0.25), [0.5, 0.0, 0.5, 1.0], 1e-6);
        near(ramp(Method::Classic, 0.25).at(0.625), [0.25, 0.0, 0.75, 1.0], 1e-6);
    }

    #[test]
    fn positions_have_the_known_values_for_each_style() {
        let (a, b) = ((10.0, 10.0), (30.0, 10.0));
        let at = |s, x, y| position(s, a, b, x, y);
        assert_eq!(at(GradientStyle::Linear, 15.0, 99.0), 0.25);
        assert_eq!(at(GradientStyle::Linear, 5.0, 10.0), 0.0);
        assert_eq!(at(GradientStyle::Reflected, 5.0, 10.0), 0.25);
        assert_eq!(at(GradientStyle::Radial, 10.0, 20.0), 0.5);
        assert_eq!(at(GradientStyle::Radial, 22.0, 26.0), 1.0);
        assert_eq!(at(GradientStyle::Diamond, 15.0, 5.0), 0.5);
        // Up on the screen is a quarter turn counterclockwise.
        assert_eq!(at(GradientStyle::Angle, 10.0, 0.0), 0.25);
        assert_eq!(at(GradientStyle::Angle, 0.0, 10.0), 0.5);
        assert_eq!(at(GradientStyle::Angle, 10.0, 30.0), 0.75);
    }

    #[test]
    fn noise_gradients_depend_on_the_seed_and_stay_in_range() {
        let n = |seed, roughness| Noise { roughness, model: 1, restrict: true, transparency: true, seed };
        let line = |n: &Noise| (0..=200).map(|i| n.at(i as f32 / 200.0)).collect::<Vec<_>>();
        assert_eq!(line(&n(3, 0.5)), line(&n(3, 0.5)));
        assert_ne!(line(&n(3, 0.5)), line(&n(4, 0.5)));
        let change = |n: &Noise| line(n).windows(2).map(|w| (w[0][0] - w[1][0]).abs()).sum::<f32>();
        assert!(change(&n(3, 1.0)) > 1.5 * change(&n(3, 0.0)));
        for model in 0..3 {
            let g = Noise { roughness: 1.0, model, restrict: true, transparency: false, seed: 9 };
            assert!(line(&g).iter().all(|p| p.iter().all(|v| (0.0..=1.0).contains(v)) && sat(super::super::mix::rgb(*p)) <= 0.6001));
        }
    }
}
