//! Transforms between the devices of ICC profiles.
//!
//! [`link`] joins the profiles to one list of stages. [`Transform`] runs this list with 64-bit
//! floating point values, and it has a fast path for 8-bit pixels: tables for matrix profiles,
//! and a fine grid for profiles with color tables.

use std::sync::{Arc, OnceLock};

use rayon::prelude::*;

use super::curve::Curve;
use super::icc::{Class, Intent, Lut, Profile, Space, XYZ_RANGE};
use super::pipeline::{Color, MAX_CHANNELS, Matrix, Pipeline, Stage};
use super::spaces::{D50, Vec3, invert, lab_to_xyz, xyz_to_lab};

/// One profile of a chain. The intent and the black point compensation belong to the
/// conversion into this profile.
#[derive(Clone, Copy)]
pub struct Step<'a> {
    pub profile: &'a Profile,
    pub intent: Intent,
    pub bpc: bool,
}

/// Black of the perceptual reference medium in version 4 (ICC.1:2022, 6.3.4.3).
const PERCEPTUAL_BLACK: Vec3 = [0.003_36, 0.003_473_1, 0.002_87];

/// Scale and offset of XYZ between two profiles.
type Adjust = ([f64; 3], [f64; 3]);

/// Joins the profiles. The first profile reads device values. The next profiles take colors
/// from the connection space, or read device values when the profile before them gave device
/// values. A device link or an abstract profile can be at each place.
pub fn link(steps: &[Step]) -> Result<Transform, String> {
    let first = steps.first().ok_or("A color transform needs a profile")?;
    let mut p = Pipeline::default();
    let mut current = first.profile.space;
    for (i, step) in steps.iter().enumerate() {
        let prof = step.profile;
        let mismatch = || format!("The profile \"{}\" does not take {} colors", prof.description, current.name());
        if prof.is_link() {
            let adjust = if i > 0 && prof.class == Class::Abstract { adjustment(steps[i - 1].profile, step) } else { None };
            if current != prof.space && !(current.is_pcs() && prof.space.is_pcs()) {
                return Err(mismatch());
            }
            connect(&mut p, current, prof.space, adjust);
            let lut = prof.to_pcs_lut(step.intent).ok_or_else(|| format!("The profile \"{}\" has no table", prof.description))?;
            push_lut(&mut p, lut, prof.space, prof.pcs);
            current = prof.pcs;
        } else if i == 0 || !current.is_pcs() {
            if prof.space != current {
                return Err(mismatch());
            }
            // The device between two steps is real, for example the press of a soft proof. Curves and a matrix alone
            // would let colors outside of its gamut pass.
            if i > 0 {
                p.push(Stage::Clamp);
            }
            push_input(&mut p, prof, step.intent)?;
            current = prof.pcs;
        } else {
            connect(&mut p, current, prof.pcs, adjustment(steps[i - 1].profile, step));
            push_output(&mut p, prof, step.intent)?;
            current = prof.space;
        }
    }
    Ok(Transform { from: first.profile.space, to: current, pipeline: p, fast: OnceLock::new() })
}

/// The transform from one profile to another profile.
pub fn between(from: &Profile, to: &Profile, intent: Intent, bpc: bool) -> Result<Transform, String> {
    link(&[Step { profile: from, intent, bpc }, Step { profile: to, intent, bpc }])
}

/// The transform from device values to Lab, relative to the media white.
pub fn to_lab(from: &Profile, intent: Intent) -> Result<Transform, String> {
    let mut p = Pipeline::default();
    push_input(&mut p, from, intent)?;
    connect(&mut p, from.pcs, Space::Lab, None);
    Ok(Transform { from: from.space, to: Space::Lab, pipeline: p, fast: OnceLock::new() })
}

/// The transform from Lab, relative to the media white, to device values.
pub fn from_lab(to: &Profile, intent: Intent) -> Result<Transform, String> {
    let mut p = Pipeline::default();
    connect(&mut p, Space::Lab, to.pcs, None);
    push_output(&mut p, to, intent)?;
    Ok(Transform { from: Space::Lab, to: to.space, pipeline: p, fast: OnceLock::new() })
}

/// The transform from Lab to the device and back to Lab. Its error shows how well the device
/// reproduces a color.
pub fn round_trip(p: &Profile, intent: Intent) -> Result<Transform, String> {
    let mut l = Pipeline::default();
    // Version 4 defines the black of the perceptual connection space.
    let scaled = p.version.0 >= 4 && matches!(intent, Intent::Perceptual | Intent::Saturation) && p.matrix.is_none() && p.gray.is_none();
    connect(&mut l, Space::Lab, p.pcs, if scaled { black_scale([0.0; 3], PERCEPTUAL_BLACK) } else { None });
    push_output(&mut l, p, intent)?;
    // Lab and XYZ have natural units, and all other spaces have values in 0..1.
    if !p.space.is_pcs() {
        l.push(Stage::Clamp);
    }
    push_input(&mut l, p, Intent::RelativeColorimetric)?;
    connect(&mut l, p.pcs, Space::Lab, None);
    Ok(Transform { from: Space::Lab, to: Space::Lab, pipeline: l, fast: OnceLock::new() })
}

/// The factors from natural units to the numbers in 0..1 that a table stores.
fn encoding(space: Space, legacy_lab: bool) -> Option<Matrix> {
    match (space, legacy_lab) {
        (Space::Xyz, _) => Some(Matrix::diagonal([1.0 / XYZ_RANGE; 3], [0.0; 3])),
        (Space::Lab, false) => Some(Matrix::diagonal([1.0 / 100.0, 1.0 / 255.0, 1.0 / 255.0], [0.0, 128.0 / 255.0, 128.0 / 255.0])),
        (Space::Lab, true) => {
            let k = 256.0 / 65535.0;
            Some(Matrix::diagonal([652.8 / 65535.0, k, k], [0.0, 128.0 * k, 128.0 * k]))
        }
        _ => None,
    }
}

fn decoding(space: Space, legacy_lab: bool) -> Option<Matrix> {
    let e = encoding(space, legacy_lab)?;
    let k = [0, 1, 2].map(|i| 1.0 / e.m[i][i]);
    Some(Matrix::diagonal(k, [0, 1, 2].map(|i| -e.o[i] * k[i])))
}

fn push_lut(p: &mut Pipeline, lut: &Lut, from: Space, to: Space) {
    if let Some(m) = encoding(from, lut.legacy_lab) {
        p.push(Stage::Matrix(m));
    }
    for s in &lut.stages {
        p.push(match s {
            Stage::Clut { table, .. } => Stage::Clut { table: table.clone(), trilinear: from == Space::Lab },
            other => other.clone(),
        });
    }
    if let Some(m) = decoding(to, lut.legacy_lab) {
        p.push(Stage::Matrix(m));
    }
}

fn no_direction(p: &Profile, what: &str) -> String {
    format!("The profile \"{}\" cannot {what} colors", p.description)
}

fn push_input(p: &mut Pipeline, prof: &Profile, intent: Intent) -> Result<(), String> {
    if let Some(lut) = prof.to_pcs_lut(intent) {
        push_lut(p, lut, prof.space, prof.pcs);
    } else if let Some(m) = &prof.matrix {
        p.push(Stage::Curves(Arc::new(m.curves.clone())));
        p.push(Stage::Matrix(Matrix::new3(m.to_xyz, [0.0; 3])));
    } else if let Some(g) = &prof.gray {
        p.push(Stage::Curves([g.clone()].into()));
        p.push(Stage::Matrix(Matrix::spread(if prof.pcs == Space::Lab { [100.0, 0.0, 0.0] } else { D50 })));
    } else {
        return Err(no_direction(prof, "read"));
    }
    Ok(())
}

fn push_output(p: &mut Pipeline, prof: &Profile, intent: Intent) -> Result<(), String> {
    if let Some(lut) = prof.from_pcs_lut(intent) {
        push_lut(p, lut, prof.pcs, prof.space);
    } else if let Some(m) = &prof.matrix {
        let inverse = invert(&m.to_xyz).ok_or_else(|| format!("The primaries of the profile \"{}\" are not valid", prof.description))?;
        p.push(Stage::Matrix(Matrix::new3(inverse, [0.0; 3])));
        p.push(Stage::Curves(m.curves.iter().map(Curve::inverse).collect()));
    } else if let Some(g) = &prof.gray {
        p.push(Stage::Matrix(Matrix::weights(if prof.pcs == Space::Lab { [0.01, 0.0, 0.0] } else { [0.0, 1.0, 0.0] })));
        p.push(Stage::Curves([g.inverse()].into()));
    } else {
        return Err(no_direction(prof, "write"));
    }
    Ok(())
}

fn connect(p: &mut Pipeline, from: Space, to: Space, adjust: Option<Adjust>) {
    if let Some((k, o)) = adjust {
        if from == Space::Lab {
            p.push(Stage::LabToXyz);
        }
        p.push(Stage::Matrix(Matrix::diagonal(k, o)));
        if to == Space::Lab {
            p.push(Stage::XyzToLab);
        }
    } else if from == Space::Lab && to == Space::Xyz {
        p.push(Stage::LabToXyz);
    } else if from == Space::Xyz && to == Space::Lab {
        p.push(Stage::XyzToLab);
    }
}

/// White or black scaling between the profile before `step` and the profile of `step`.
fn adjustment(before: &Profile, step: &Step) -> Option<Adjust> {
    let (prof, intent) = (step.profile, step.intent);
    if intent == Intent::AbsoluteColorimetric {
        let (a, b) = (media_white(before), media_white(prof));
        return Some(([a[0] / b[0], a[1] / b[1], a[2] / b[2]], [0.0; 3]));
    }
    // Version 4 profiles always scale the black for the perceptual and the saturation intent.
    let v4_rule = prof.version.0 >= 4 && matches!(intent, Intent::Perceptual | Intent::Saturation);
    if step.bpc || v4_rule {
        return black_scale(source_black(before, intent), destination_black(prof, intent));
    }
    None
}

/// A display of version 2 stores its real white, but its colors are relative to D50.
fn media_white(p: &Profile) -> Vec3 {
    if p.version.0 < 4 && p.class == Class::Display { D50 } else { p.white }
}

/// The scale of XYZ that moves one black to another black and keeps white.
fn black_scale(from: Vec3, to: Vec3) -> Option<Adjust> {
    if (0..3).all(|i| (from[i] - to[i]).abs() < 1e-9) {
        return None;
    }
    let mut out = ([1.0; 3], [0.0; 3]);
    for i in 0..3 {
        let d = from[i] - D50[i];
        if d.abs() < 1e-6 {
            return None;
        }
        out.0[i] = (to[i] - D50[i]) / d;
        out.1[i] = -D50[i] * (to[i] - from[i]) / d;
    }
    Some(out)
}

/// Neutral XYZ of a lightness. The method limits the black point to L = 50.
fn neutral_black(l: f64) -> Vec3 {
    lab_to_xyz([if l.is_finite() { l.clamp(0.0, 50.0) } else { 0.0 }, 0.0, 0.0])
}

fn device_black(space: Space) -> Option<Color> {
    let mut c = [0.0; MAX_CHANNELS];
    match space {
        Space::Rgb | Space::Gray => {}
        Space::Cmyk => c[..4].fill(1.0),
        Space::Other(sig, 3) if &sig == b"CMY " => c[..3].fill(1.0),
        _ => return None,
    }
    Some(c)
}

/// The black point of the profile that gives the colors (ISO 18619, Adobe's method of 2006).
pub fn source_black(p: &Profile, intent: Intent) -> Vec3 {
    let no_black = [0.0; 3];
    if p.is_link() || p.class == Class::NamedColor || intent == Intent::AbsoluteColorimetric {
        return no_black;
    }
    let is_table = p.matrix.is_none() && p.gray.is_none();
    if p.version.0 >= 4 && is_table && matches!(intent, Intent::Perceptual | Intent::Saturation) {
        return PERCEPTUAL_BLACK;
    }
    if intent == Intent::RelativeColorimetric && p.class == Class::Output && p.space == Space::Cmyk {
        // The darkest printable color. 400 % ink is above the ink limit of the press.
        if let Ok(t) = round_trip(p, Intent::Perceptual) {
            return neutral_black(t.eval(&[0.0; 3])[0]);
        }
    }
    match (device_black(p.space), to_lab(p, intent)) {
        (Some(c), Ok(t)) => neutral_black(t.eval(&c)[0]),
        _ => no_black,
    }
}

/// The black point of the profile that receives the colors.
///
/// A table can compress dark colors, so its darkest color is not always the best black. The
/// method converts a gray ramp to the device and back, and finds the lightness where the
/// ramp leaves the flat part near black.
pub fn destination_black(p: &Profile, intent: Intent) -> Vec3 {
    let table = p.from_pcs_lut(intent).is_some() && matches!(p.space, Space::Gray | Space::Rgb | Space::Cmyk);
    let perceptual = matches!(intent, Intent::Perceptual | Intent::Saturation);
    if p.is_link() || !table || (p.version.0 >= 4 && perceptual) {
        return source_black(p, intent);
    }
    let Ok(trip) = round_trip(p, intent) else { return [0.0; 3] };
    let first_guess = if perceptual { 0.0 } else { xyz_to_lab(source_black(p, intent))[0] };
    let ramp = |i: usize| i as f64 * 100.0 / 255.0;
    let mut out: Vec<f64> = (0..256).map(|i| trip.eval(&[ramp(i), 0.0, 0.0])[0]).collect();
    for i in (1..255).rev() {
        out[i] = out[i].min(out[i + 1]);
    }
    let (min, max) = (out[0], out[255]);
    if !(min < max) {
        return [0.0; 3];
    }
    let range = max - min;
    if !perceptual {
        let straight = (0..256).all(|i| ramp(i) <= min + 0.2 * range || (ramp(i) - out[i]).abs() < 4.0);
        if straight {
            return neutral_black(first_guess);
        }
    }
    let (low, high) = if perceptual { (0.03, 0.25) } else { (0.1, 0.5) };
    let points: Vec<(f64, f64)> = (0..256).map(|i| (ramp(i), (out[i] - min) / range)).filter(|p| p.1 >= low && p.1 < high).collect();
    if points.len() < 3 {
        return [0.0; 3];
    }
    neutral_black(zero_of_quadratic_fit(&points))
}

/// Fits `y = a x^2 + b x + c` to the points and returns the zero on the rising side.
fn zero_of_quadratic_fit(points: &[(f64, f64)]) -> f64 {
    let mut s = [0.0; 5];
    let mut v = [0.0; 3];
    for &(x, y) in points {
        for (k, sum) in s.iter_mut().enumerate() {
            *sum += x.powi(k as i32);
        }
        for (k, sum) in v.iter_mut().enumerate() {
            *sum += y * x.powi(k as i32);
        }
    }
    let Some(inv) = invert(&[[s[0], s[1], s[2]], [s[1], s[2], s[3]], [s[2], s[3], s[4]]]) else { return 0.0 };
    let [c, b, a] = super::spaces::mul(&inv, v);
    if a.abs() < 1e-10 {
        return if b.abs() < 1e-10 { 0.0 } else { -c / b };
    }
    let d = b * b - 4.0 * a * c;
    if d <= 0.0 { 0.0 } else { (-b + d.sqrt()) / (2.0 * a) }
}

/// A color transform. Device values are in 0..1. Lab and XYZ values are in natural units.
#[derive(Debug)]
pub struct Transform {
    pub from: Space,
    pub to: Space,
    pipeline: Pipeline,
    fast: OnceLock<Fast>,
}

/// Pixels in one parallel task.
const TASK: usize = 8192;

impl Transform {
    /// Converts one color with full precision. Missing input channels are 0.
    pub fn eval(&self, input: &[f64]) -> Color {
        let mut c = [0.0; MAX_CHANNELS];
        for (o, &i) in c.iter_mut().zip(input) {
            *o = if i.is_nan() { 0.0 } else { i };
        }
        self.pipeline.eval(&mut c);
        c
    }

    pub fn eval3(&self, v: Vec3) -> Vec3 {
        let c = self.eval(&v);
        [c[0], c[1], c[2]]
    }

    /// Converts a color between two spaces that are RGB or gray, as straight RGB. A gray source
    /// takes the luminance-weighted mean, which is the value itself when all channels are equal.
    pub fn rgb(&self, v: Vec3) -> Vec3 {
        let input = if self.from == Space::Gray { [gray_of(v), 0.0, 0.0] } else { v };
        let c = self.eval(&input);
        if self.to == Space::Gray { [c[0]; 3] } else { [c[0], c[1], c[2]] }
    }

    /// True when no 8-bit color changes by a visible amount, for example between two
    /// profiles of sRGB.
    pub fn is_identity(&self) -> bool {
        if self.from != self.to || !matches!(self.from, Space::Rgb | Space::Gray) {
            return false;
        }
        let near = |v: Vec3| {
            let c = self.eval(&v);
            (0..self.from.channels()).all(|i| (c[i] - v[i]).abs() < 0.4 / 255.0)
        };
        (0..=32).all(|i| near([i as f64 / 32.0; 3]))
            && (self.from == Space::Gray || (0..729).all(|i| near([(i / 81) as f64 / 8.0, (i / 9 % 9) as f64 / 8.0, (i % 9) as f64 / 8.0])))
    }

    fn check(&self, from: &[Space], to: &[Space]) -> Result<(), String> {
        if from.contains(&self.from) && to.contains(&self.to) {
            Ok(())
        } else {
            Err(format!("A transform from {} to {} does not fit these pixels", self.from.name(), self.to.name()))
        }
    }

    fn fast(&self) -> &Fast {
        crate::studio5::once::once(&self.fast, || Fast::new(self))
    }

    /// Converts straight-alpha RGBA pixels in place. The alpha channel stays. A gray space uses
    /// three equal channels. With `dither`, noise below one step hides the bands in soft
    /// gradients. The noise depends only on the position of the pixel.
    pub fn rgba8(&self, data: &mut [u8], dither: bool) -> Result<(), String> {
        self.check(&[Space::Rgb, Space::Gray], &[Space::Rgb, Space::Gray])?;
        let gray_in = self.from == Space::Gray;
        let gray_out = self.to == Space::Gray;
        let spread = |c: [u8; 4]| if gray_out { [c[0], c[0], c[0]] } else { [c[0], c[1], c[2]] };
        let direct = data.len() / 4 < SMALL_IMAGE;
        if dither {
            // The table must exist before the parallel work, or each thread makes its own.
            let fast = (!direct && !self.is_shaper()).then(|| self.fast());
            data.par_chunks_mut(4 * TASK).enumerate().for_each(|(task, part)| {
                for (i, p) in part.chunks_exact_mut(4).enumerate() {
                    let c = if let Some(fast) = fast {
                        let g = gray_u8(p, gray_in);
                        let c = fast.eval(g);
                        if gray_out { [c[0]; 3] } else { [c[0], c[1], c[2]] }
                    } else {
                        self.rgb([p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0]).map(|v| v as f32)
                    };
                    let index = (task * TASK + i) as u32;
                    for k in 0..3 {
                        let channel = if gray_out { 0 } else { k as u32 };
                        p[k] = (c[k].clamp(0.0, 1.0) * 255.0 + 0.5 + noise(index, channel)) as u8;
                    }
                }
            });
        } else if direct && !self.is_shaper() {
            data.par_chunks_mut(4 * TASK).for_each(|part| {
                for p in part.chunks_exact_mut(4) {
                    let c = super::spaces::to_u8(self.rgb([p[0] as f64 / 255.0, p[1] as f64 / 255.0, p[2] as f64 / 255.0]));
                    p[..3].copy_from_slice(&c);
                }
            });
        } else {
            let fast = self.fast();
            data.par_chunks_mut(4 * TASK).for_each(|part| {
                for p in part.chunks_exact_mut(4) {
                    let c = spread(fast.eval8(gray_u8(p, gray_in)));
                    p[..3].copy_from_slice(&c);
                }
            });
        }
        Ok(())
    }

    /// Converts RGBA pixels to 4 ink channels. The alpha channel has no effect.
    pub fn rgba8_to_cmyk8(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        self.check(&[Space::Rgb, Space::Gray], &[Space::Cmyk])?;
        let gray_in = self.from == Space::Gray;
        let mut out = vec![0u8; data.len() / 4 * 4];
        let fast = (data.len() / 4 >= SMALL_IMAGE).then(|| self.fast());
        out.par_chunks_mut(4 * TASK).zip(data.par_chunks(4 * TASK)).for_each(|(o, i)| {
            for (o, p) in o.chunks_exact_mut(4).zip(i.chunks_exact(4)) {
                let c = gray_u8(p, gray_in);
                let ink = fast.map_or_else(|| self.eval8_direct(&c[..3]), |f| f.eval8(c));
                o.copy_from_slice(&ink);
            }
        });
        Ok(out)
    }

    /// Converts pixels with 4 ink channels to opaque RGBA pixels.
    pub fn cmyk8_to_rgba8(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        self.check(&[Space::Cmyk], &[Space::Rgb, Space::Gray])?;
        let mut out = vec![255u8; data.len() / 4 * 4];
        let fast = (data.len() / 4 >= SMALL_IMAGE).then(|| self.fast());
        out.par_chunks_mut(4 * TASK).zip(data.par_chunks(4 * TASK)).for_each(|(o, i)| {
            for (o, p) in o.chunks_exact_mut(4).zip(i.chunks_exact(4)) {
                let c = [p[0], p[1], p[2], p[3]];
                let rgb = fast.map_or_else(|| self.eval8_direct(&c), |f| f.eval8(c));
                o[..3].copy_from_slice(&if self.to == Space::Gray { [rgb[0]; 3] } else { [rgb[0], rgb[1], rgb[2]] });
            }
        });
        Ok(out)
    }

    /// Converts straight-alpha RGBA pixels with 32-bit channels. The result has full precision.
    /// With `clip`, the result stays in 0..1, as 16-bit pixels need it.
    pub fn rgba_f32(&self, data: &mut [f32], clip: bool) -> Result<(), String> {
        self.check(&[Space::Rgb, Space::Gray], &[Space::Rgb, Space::Gray])?;
        data.par_chunks_mut(4 * TASK).for_each(|part| {
            for p in part.chunks_exact_mut(4) {
                let c = self.rgb([p[0] as f64, p[1] as f64, p[2] as f64]);
                for (o, v) in p.iter_mut().zip(c) {
                    *o = if clip { v.clamp(0.0, 1.0) as f32 } else { v as f32 };
                }
            }
        });
        Ok(())
    }

    /// Converts RGBA pixels with 32-bit channels to 4 ink channels in 0..1.
    pub fn rgba_f32_to_cmyk(&self, data: &[f32]) -> Result<Vec<f32>, String> {
        self.check(&[Space::Rgb, Space::Gray], &[Space::Cmyk])?;
        let gray_in = self.from == Space::Gray;
        let mut out = vec![0f32; data.len() / 4 * 4];
        out.par_chunks_mut(4 * TASK).zip(data.par_chunks(4 * TASK)).for_each(|(o, i)| {
            for (o, p) in o.chunks_exact_mut(4).zip(i.chunks_exact(4)) {
                let v = [p[0] as f64, p[1] as f64, p[2] as f64];
                let c = self.eval(&if gray_in { [gray_of(v), 0.0, 0.0] } else { v });
                for (o, v) in o.iter_mut().zip(c) {
                    *o = v.clamp(0.0, 1.0) as f32;
                }
            }
        });
        Ok(out)
    }

    fn eval8_direct(&self, c: &[u8]) -> [u8; 4] {
        let mut v = [0.0; 4];
        for (v, c) in v.iter_mut().zip(c) {
            *v = *c as f64 / 255.0;
        }
        let r = self.eval(&v);
        [0, 1, 2, 3].map(|i| (r[i].clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    /// The parts of a transform that has only curves and one matrix.
    fn shaper_parts(&self) -> Option<(Option<&Arc<[Curve]>>, Matrix, Option<&Arc<[Curve]>>)> {
        let n = self.from.channels();
        let unit = Matrix::diagonal([1.0; 3], [0.0; 3]);
        if n != 3 || !matches!(self.to.channels(), 1 | 3) {
            return None;
        }
        let parts = match &self.pipeline.stages[..] {
            [] => (None, unit, None),
            [Stage::Curves(a)] => (Some(a), unit, None),
            [Stage::Matrix(m)] => (None, *m, None),
            [Stage::Curves(a), Stage::Curves(b)] => (Some(a), unit, Some(b)),
            [Stage::Curves(a), Stage::Matrix(m)] => (Some(a), *m, None),
            [Stage::Matrix(m), Stage::Curves(b)] => (None, *m, Some(b)),
            [Stage::Curves(a), Stage::Matrix(m), Stage::Curves(b)] => (Some(a), *m, Some(b)),
            _ => return None,
        };
        (parts.1.cols == 3 && parts.1.rows == self.to.channels()).then_some(parts)
    }

    fn is_shaper(&self) -> bool {
        self.from.channels() == 1 || self.shaper_parts().is_some()
    }
}

/// Below this number of pixels, the direct calculation takes less time than a new grid.
const SMALL_IMAGE: usize = 20_000;

/// The gray value of an RGB color in a gray document. All channels are equal there, unless
/// a tool painted with a color.
fn gray_of(v: Vec3) -> f64 {
    if v[0] == v[1] && v[1] == v[2] { v[0] } else { 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2] }
}

#[inline]
fn gray_u8(p: &[u8], gray: bool) -> [u8; 4] {
    if gray && !(p[0] == p[1] && p[1] == p[2]) {
        let v = (p[0] as u32 * 54 + p[1] as u32 * 183 + p[2] as u32 * 19 + 128) >> 8;
        return [v as u8, 0, 0, 0];
    }
    [p[0], p[1], p[2], 0]
}

/// A value in -0.49..0.49 from the pixel index and the channel. The limit keeps a value that is
/// exact in 8 bits.
#[inline]
fn noise(index: u32, channel: u32) -> f32 {
    let mut h = index.wrapping_mul(0x9e37_79b1) ^ channel.wrapping_mul(0x85eb_ca77).wrapping_add(0x2545_f491);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h >> 8) as f32 * (0.98 / 16_777_216.0) - 0.49
}

/// Converts linear values to 8-bit codes with exact rounding.
#[derive(Debug)]
struct Quantizer {
    /// The first code of each part of 0..1.
    start: Vec<u8>,
    /// `limit[c]` is the smallest value that gives the code `c + 1`.
    limit: [f32; 256],
}

const QUANTIZER_PARTS: usize = 4096;

impl Quantizer {
    /// `curve` goes from linear values to encoded values. Returns `None` for a curve that decreases.
    fn new(curve: &Curve) -> Option<Quantizer> {
        let back = curve.inverse();
        let mut limit = [f32::INFINITY; 256];
        for (c, l) in limit.iter_mut().enumerate().take(255) {
            let encoded = (c as f64 + 0.5) / 255.0;
            // A curve that does not reach this code never gives it.
            *l = if curve.eval(1.0) < encoded {
                f32::INFINITY
            } else if curve.eval(0.0) >= encoded {
                f32::NEG_INFINITY
            } else {
                back.eval(encoded) as f32
            };
        }
        if limit.windows(2).any(|w| !(w[0] <= w[1])) {
            return None;
        }
        let start =
            (0..=QUANTIZER_PARTS).map(|i| limit.iter().take(255).filter(|l| **l <= i as f32 / QUANTIZER_PARTS as f32).count() as u8).collect();
        Some(Quantizer { start, limit })
    }

    #[inline]
    fn code(&self, v: f32) -> u8 {
        // `max` turns NaN into 0.
        let v = v.max(0.0).min(1.0);
        let mut c = self.start[(v * QUANTIZER_PARTS as f32) as usize];
        while v >= self.limit[c as usize] {
            c += 1;
        }
        c
    }
}

/// A grid over 3 input channels with 4 output values in each node.
#[derive(Debug)]
pub struct Grid {
    n: usize,
    nodes: Vec<[f32; 4]>,
    /// Node index and fraction for each 8-bit value.
    cells: Vec<(u32, f32)>,
}

impl Grid {
    pub fn new(n: usize, f: impl Fn(Vec3) -> [f32; 4] + Sync) -> Grid {
        let last = (n - 1) as f64;
        let nodes = (0..n * n * n)
            .into_par_iter()
            .with_min_len(256)
            .map(|i| f([(i / (n * n)) as f64 / last, (i / n % n) as f64 / last, (i % n) as f64 / last]))
            .collect();
        let cells = (0..256)
            .map(|v| {
                let pos = v as f64 / 255.0 * last;
                let k = (pos as usize).min(n - 2);
                (k as u32, (pos - k as f64) as f32)
            })
            .collect();
        Grid { n, nodes, cells }
    }

    /// Tetrahedral interpolation. See [`super::pipeline::Clut`].
    #[inline]
    pub fn eval(&self, c: [u8; 3]) -> [f32; 4] {
        let (n1, n2) = (self.n, self.n * self.n);
        let ((x, fx), (y, fy), (z, fz)) = (self.cells[c[0] as usize], self.cells[c[1] as usize], self.cells[c[2] as usize]);
        let base = x as usize * n2 + y as usize * n1 + z as usize;
        let (s1, f1, s2, f2, f3) = if fx >= fy {
            if fy >= fz {
                (n2, fx, n2 + n1, fy, fz)
            } else if fx >= fz {
                (n2, fx, n2 + 1, fz, fy)
            } else {
                (1, fz, n2 + 1, fx, fy)
            }
        } else if fx >= fz {
            (n1, fy, n2 + n1, fx, fz)
        } else if fy >= fz {
            (n1, fy, n1 + 1, fz, fx)
        } else {
            (1, fz, n1 + 1, fy, fx)
        };
        let (a, b) = (&self.nodes[base], &self.nodes[base + s1]);
        let (c, d) = (&self.nodes[base + s2], &self.nodes[base + n2 + n1 + 1]);
        let (wa, wb, wc) = (1.0 - f1, f1 - f2, f2 - f3);
        std::array::from_fn(|i| a[i] * wa + b[i] * wb + c[i] * wc + d[i] * f3)
    }
}

/// Nodes for each channel of an RGB grid. With 49 nodes the mean error is below 0.2 steps of 8
/// bits for the profiles in the tests.
pub const GRID_NODES: usize = 49;
const CMYK_NODES: usize = 17;

/// The prepared tables for 8-bit pixels.
#[derive(Debug)]
enum Fast {
    /// One input channel: the result for each value.
    Table(Vec<[f32; 4]>),
    /// The products of the matrix for each value of each channel, and the output curves.
    Shaper {
        product: Vec<[f32; 4]>,
        codes: Vec<Quantizer>,
        curves: Option<Arc<[Curve]>>,
    },
    Grid(Grid),
    /// One grid of magenta, yellow and black for each node of cyan.
    Cmyk(Vec<Grid>),
}

impl Fast {
    fn new(t: &Transform) -> Fast {
        let outputs = t.to.channels().min(4);
        let node = |v: &[f64]| -> [f32; 4] {
            let c = t.eval(v);
            let mut out = [0f32; 4];
            for (o, v) in out.iter_mut().zip(&c).take(outputs) {
                *o = v.clamp(0.0, 1.0) as f32;
            }
            out
        };
        if t.from.channels() == 1 {
            return Fast::Table((0..256).map(|v| node(&[v as f64 / 255.0])).collect());
        }
        if t.from == Space::Cmyk {
            let last = (CMYK_NODES - 1) as f64;
            return Fast::Cmyk((0..CMYK_NODES).map(|c| Grid::new(CMYK_NODES, |v| node(&[c as f64 / last, v[0], v[1], v[2]]))).collect());
        }
        if let Some((a, m, b)) = t.shaper_parts() {
            let codes: Option<Vec<Quantizer>> = (0..m.rows).map(|r| Quantizer::new(b.map_or(&Curve::Linear, |b| &b[r]))).collect();
            if let Some(codes) = codes {
                let mut product = vec![[0f32; 4]; 768];
                for c in 0..3 {
                    for v in 0..256 {
                        let x = v as f64 / 255.0;
                        let x = a.map_or(x, |a| a[c].eval(x));
                        for r in 0..m.rows {
                            product[c * 256 + v][r] = (m.m[r][c] * x + if c == 0 { m.o[r] } else { 0.0 }) as f32;
                        }
                    }
                }
                return Fast::Shaper { product, codes, curves: b.cloned() };
            }
        }
        Fast::Grid(Grid::new(GRID_NODES, |v| node(&v)))
    }

    #[inline]
    fn eval8(&self, c: [u8; 4]) -> [u8; 4] {
        if let Fast::Shaper { product, codes, .. } = self {
            let v = shaper_sum(product, c);
            let mut out = [0; 4];
            for (o, (q, v)) in out.iter_mut().zip(codes.iter().zip(v)) {
                *o = q.code(v);
            }
            return out;
        }
        self.eval(c).map(|v| (v * 255.0 + 0.5) as u8)
    }

    fn eval(&self, c: [u8; 4]) -> [f32; 4] {
        match self {
            Fast::Table(t) => t[c[0] as usize],
            Fast::Grid(g) => g.eval([c[0], c[1], c[2]]),
            Fast::Cmyk(grids) => {
                let (k, f) = grids[0].cells[c[0] as usize];
                let (a, b) = (grids[k as usize].eval([c[1], c[2], c[3]]), grids[k as usize + 1].eval([c[1], c[2], c[3]]));
                std::array::from_fn(|i| a[i] + (b[i] - a[i]) * f)
            }
            Fast::Shaper { product, curves, .. } => {
                let mut v = shaper_sum(product, c);
                if let Some(b) = curves {
                    for (v, b) in v.iter_mut().zip(b.iter()) {
                        *v = b.eval(*v as f64) as f32;
                    }
                }
                v.map(|v| v.clamp(0.0, 1.0))
            }
        }
    }
}

#[inline]
fn shaper_sum(product: &[[f32; 4]], c: [u8; 4]) -> [f32; 4] {
    let (r, g, b) = (&product[c[0] as usize], &product[256 + c[1] as usize], &product[512 + c[2] as usize]);
    std::array::from_fn(|i| r[i] + g[i] + b[i])
}

/// The gray value that the 8-bit functions use, for tests in other modules.
#[cfg(test)]
pub(super) fn tests_gray(p: &[u8]) -> u8 {
    gray_u8(p, true)[0]
}
