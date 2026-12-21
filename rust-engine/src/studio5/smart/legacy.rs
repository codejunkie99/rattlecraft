//! The smart filters and smart objects of version 4.
//!
//! An old smart filter has a short name and one whole number, for example
//! `{"filter": "gaussianBlur", "param": 4}`. Old callers still use this form, so these filters
//! run here with exactly the same pixels as before. [`import`] moves an old object, with its
//! original pixels, its transform and its filters, into the new model.

use serde_json::{Value, json};

use super::filters::{FilterStack, SmartFilter};
use super::geom::{Point, Quad, check_quad, rect_quad};
use crate::color_modes::SmartObjectData;
use crate::pro_tools::TransformParams;
use crate::rt_core::algo;
use crate::rt_core::doc::AdjustmentParams;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::params::{ParamSpec, Params, Unit};
use crate::tools_ext;

pub struct LegacyFilter {
    pub id: &'static str,
    pub label: &'static str,
    run: fn(&Surface, i32) -> Surface,
}

pub const DEFAULT_PARAM: i32 = 4;

pub const PARAMS: &[ParamSpec] = &[ParamSpec::int("param", "Amount", Unit::None, -999, 999, DEFAULT_PARAM)];

macro_rules! legacy {
    ($($id:literal $label:literal $run:expr;)+) => {
        pub const FILTERS: &[LegacyFilter] = &[$(LegacyFilter { id: $id, label: $label, run: $run }),+];
    };
}

legacy! {
    "gaussianBlur" "Gaussian Blur" |s, p| algo::gaussian_blur(s, p.max(1) as u32);
    "unsharpMask" "Unsharp Mask" |s, p| algo::unsharp_mask(s, 2, p.clamp(10, 100_000) as u32, 0);
    "highPass" "High Pass" |s, p| algo::high_pass(s, p.max(1) as u32);
    "mosaic" "Mosaic" |s, p| algo::pixelate_mosaic(s, p.max(2) as u32);
    "emboss" "Emboss" |s, _| algo::emboss_filter(s);
    "findEdges" "Find Edges" |s, _| algo::find_edges_filter(s);
    "addNoise" "Add Noise" |s, p| algo::add_noise(s, p.clamp(1, 255) as u8, false, 1337);
    "twirl" "Twirl" algo::twirl_filter;
    "vignette" "Vignette" |s, p| algo::vignette_filter(s, p.clamp(5, 100) as u8);
    "motionBlur" "Motion Blur" |s, p| tools_ext::motion_blur_filter(s, p.max(2) as u32, 0);
    "radialBlur" "Radial Blur" |s, p| tools_ext::radial_blur_filter(s, p.max(2) as u32);
    "spherize" "Spherize" |s, p| tools_ext::spherize_or_pinch_filter(s, p.clamp(-100, 100));
    "solarize" "Solarize" |s, p| tools_ext::solarize_filter(s, p.clamp(1, 254) as u8);
    "median" "Median" |s, _| tools_ext::median_filter_3x3(s);
    "invert" "Invert" |s, _| adjusted(s, AdjustmentParams::Invert);
    "threshold" "Threshold" |s, p| adjusted(s, AdjustmentParams::Threshold { level: p.clamp(1, 254) as u8 });
}

fn adjusted(s: &Surface, a: AdjustmentParams) -> Surface {
    let mut out = s.clone_surface();
    algo::apply_adjustment_surface(&mut out, a, false, &Mask8::new(1, 1, 0));
    out
}

pub fn find(id: &str) -> Option<&'static LegacyFilter> {
    FILTERS.iter().find(|f| f.id == id)
}

impl LegacyFilter {
    pub fn check(&self, values: &Value) -> Result<i32, String> {
        Params(values).i32("param", DEFAULT_PARAM, i32::MIN..=i32::MAX)
    }

    pub fn run(&self, s: &Surface, values: &Value) -> Result<Surface, String> {
        Ok((self.run)(s, self.check(values)?))
    }
}

/// The parts of an old object in the new model. `x` and `y` are the offset of the layer.
pub fn import(data: &SmartObjectData, x: i32, y: i32) -> (Surface, Quad, FilterStack) {
    let filters = data
        .filters
        .iter()
        .map(|f| SmartFilter {
            enabled: f.enabled,
            label: find(&f.id).map_or(f.label.clone(), |l| l.label.into()),
            ..SmartFilter::new(&f.id, json!({ "param": f.param }))
        })
        .collect();
    let quad = corners(&data.transform, data.original.w, data.original.h, x as f64, y as f64);
    (data.original.clone_surface(), quad, FilterStack { filters, ..FilterStack::default() })
}

/// The corner points for the old transform. The old code turned the object around the pixel
/// `(w / 2, h / 2)` and used pixel indexes as coordinates. This adds the half pixel.
fn corners(t: &TransformParams, w: u32, h: u32, x: f64, y: f64) -> Quad {
    let (w, h) = (w as f64, h as f64);
    let plain = rect_quad(x, y, w, h);
    if t.is_identity() {
        return plain;
    }
    // The old code ignored a scale below 1 %.
    let scale = |s: f32, flip: bool| {
        let s = if s.is_finite() && s.abs() >= 0.01 { s as f64 } else { 1.0 };
        if flip { -s } else { s }
    };
    let finite = |v: f32| if v.is_finite() { v as f64 } else { 0.0 };
    let (sx, sy) = (scale(t.scale_x, t.flip_h), scale(t.scale_y, t.flip_v));
    let (sin, cos) = finite(t.rotate_deg).to_radians().sin_cos();
    let skew = finite(t.skew_x_deg).to_radians().tan();
    let quad = rect_quad(0.0, 0.0, w, h).map(|[u, v]: Point| {
        let (ux, uy) = ((u - 0.5 - w / 2.0) * sx, (v - 0.5 - h / 2.0) * sy);
        let rx = ux + skew * uy;
        [
            rx * cos - uy * sin + w / 2.0 + 0.5 + finite(t.tx) + x,
            rx * sin + uy * cos + h / 2.0 + 0.5 + finite(t.ty) + y,
        ]
    });
    if check_quad(&quad).is_ok() { quad } else { plain }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color_modes::SmartFilterEntry;
    use crate::io_policy::IoPolicy;
    use crate::rt_core::color::Rgba8;
    use crate::studio5::smart::filters::Stage;
    use crate::studio5::smart::geom::PixelRect;
    use crate::studio5::smart::resample::{Detail, Placed, Sampling, SourceImage};

    fn picture(w: u32, h: u32) -> Surface {
        let mut s = Surface::blank(w, h);
        for y in 0..h {
            for x in 0..w {
                let f = |p: f32| (128.0 + 100.0 * (x as f32 / 9.0 + p).sin() * (y as f32 / 7.0 + p).cos()) as u8;
                s.set_pixel(x, y, Rgba8::new(f(0.0), f(1.0), f(2.0), 255));
            }
        }
        s
    }

    #[test]
    fn the_old_filters_give_the_same_pixels_in_the_new_stack() {
        let src = picture(40, 30);
        for (i, f) in FILTERS.iter().enumerate() {
            for param in [-20, 0, 3, 90, 300] {
                let mut old = SmartObjectData::from_surface(src.clone_surface());
                old.filters.push(SmartFilterEntry { id: f.id.into(), label: f.id.into(), param, enabled: true });
                old.filters.push(SmartFilterEntry { id: "invert".into(), label: "x".into(), param: 0, enabled: i % 2 == 0 });
                let (surface, quad, stack) = import(&old, 5, 6);
                let stage = Stage { area: PixelRect::new(5, 6, 40, 30), quad: &quad, io: &IoPolicy::unrestricted() };
                let (new, warnings) = stack.run(&surface, &stage, None).unwrap();
                assert_eq!(new.data, old.render().data, "{} {param}", f.id);
                assert!(warnings.is_empty());
            }
        }
    }

    #[test]
    fn the_old_transform_keeps_its_place() {
        let src = picture(80, 60);
        let base = TransformParams::default();
        for t in [
            TransformParams { tx: 5.0, ty: -3.5, ..base },
            TransformParams { rotate_deg: 30.0, ..base },
            TransformParams { scale_x: 0.8, scale_y: 1.3, rotate_deg: -20.0, skew_x_deg: 12.0, ..base },
            TransformParams { flip_h: true, flip_v: true, rotate_deg: 10.0, tx: 3.0, ..base },
        ] {
            let old = SmartObjectData { original: src.clone_surface(), transform: t, filters: Vec::new() };
            let (surface, quad, _) = import(&old, 0, 0);
            let clip = Some(PixelRect::new(0, 0, 80, 60));
            let placed = Placed::new(80, 60, &quad, None).unwrap();
            let new = placed.draw(&SourceImage::new(surface), Sampling::Bilinear, clip, Detail::Final).unwrap();
            let before = old.render();
            let (mut sum, mut n) = (0u64, 0u64);
            for y in 0..60i32 {
                for x in 0..80i32 {
                    let (nx, ny) = (x - new.x, y - new.y);
                    if nx < 0 || ny < 0 || nx >= new.pixels.w as i32 || ny >= new.pixels.h as i32 {
                        continue;
                    }
                    let (a, b) = (before.get_pixel(x as u32, y as u32), new.pixels.get_pixel(nx as u32, ny as u32));
                    if a.a == 255 && b.a == 255 {
                        sum += a.r.abs_diff(b.r) as u64 + a.g.abs_diff(b.g) as u64;
                        n += 2;
                    }
                }
            }
            // A shift of half a pixel gives a mean difference of 3.5 levels in this picture.
            let mean = sum as f64 / n as f64;
            assert!(n > 2000 && mean < 1.0, "{t:?}: {mean} in {n} values");
        }
    }

    #[test]
    fn invalid_old_transforms_do_not_break_the_import() {
        let t = TransformParams { scale_x: f32::NAN, rotate_deg: f32::INFINITY, tx: 1.0e30, skew_x_deg: 90.0, ..Default::default() };
        assert_eq!(corners(&t, 10, 20, 1.0, 2.0), rect_quad(1.0, 2.0, 10.0, 20.0));
    }
}
