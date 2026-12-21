//! The filter gallery: artistic, brush stroke, sketch and texture filters, and photo looks.
//!
//! The first group of modules has the shared building blocks. Each filter uses them and adds
//! only its own rules. [`stack::GalleryStack`] applies several filters as one step.
//!
//! Rules for all filters:
//! - The alpha stays unchanged, except where a filter moves pixels (`moved`).
//! - Transparent pixels do not add color to the result. [`buf::load`] replaces their color.
//! - A result depends only on the image, the parameters and the filter context.
//! - A preview can scale a parameter below its minimum, so each filter limits its own sizes.

use rayon::prelude::*;

use super::registry::{FilterContext, FilterSpec, ParamSpec, Unit, Values};
use crate::rt_core::raster::Surface;

pub mod brush;
pub mod buf;
pub mod cells;
pub mod delaunay;
pub mod flow;
pub mod noise;
pub mod raster;
pub mod relief;
pub mod segment;

/// Defines the list of filters of one category.
macro_rules! filters {
    ($category:literal; $($id:literal, $label:literal, $mode:ident($effect:path), $description:literal, [$($param:expr),* $(,)?];)+) => {
        pub const LIST: &[$crate::studio5::filters::registry::FilterSpec] = &[$(
            $crate::studio5::filters::registry::FilterSpec {
                id: $id,
                label: $label,
                category: $category,
                description: $description,
                params: &[$($param),*],
                run: |s, v, c| $crate::studio5::filters::gallery::$mode(s, v, c, $effect),
            }
        ),+];
    };
}

mod artistic;
mod distort;
mod looks;
mod sketch;
pub mod stack;
mod strokes;
mod styles;
mod textures;

const LISTS: &[&[FilterSpec]] = &[artistic::LIST, strokes::LIST, distort::LIST, sketch::LIST, textures::LIST, looks::LIST, styles::LIST];

const COUNT: usize = {
    let (mut n, mut i) = (0, 0);
    while i < LISTS.len() {
        n += LISTS[i].len();
        i += 1;
    }
    n
};

/// All filters of the gallery, in menu order.
pub const FILTERS: &[FilterSpec] = &{
    let mut all = [LISTS[0][0]; COUNT];
    let (mut n, mut i) = (0, 0);
    while i < LISTS.len() {
        let mut j = 0;
        while j < LISTS[i].len() {
            all[n] = LISTS[i][j];
            n += 1;
            j += 1;
        }
        i += 1;
    }
    all
};

/// The largest image, in pixels. A filter holds several float images, and each one needs 16
/// bytes for a pixel.
pub const MAX_PIXELS: u64 = 64 << 20;

type Effect = fn(&buf::Img, &Values, &FilterContext) -> Result<buf::Img, String>;

/// Runs an effect that changes only colors.
fn recolored(s: &Surface, v: &Values, cx: &FilterContext, effect: Effect) -> Result<Surface, String> {
    match prepare(s)? {
        Some(img) => Ok(buf::store(&effect(&img, v, cx)?, s)),
        None => Ok(s.clone_surface()),
    }
}

/// Runs an effect that moves pixels. The alpha moves with the colors.
fn moved(s: &Surface, v: &Values, cx: &FilterContext, effect: Effect) -> Result<Surface, String> {
    match prepare(s)? {
        Some(img) => Ok(buf::store_moved(&effect(&img, v, cx)?)),
        None => Ok(s.clone_surface()),
    }
}

/// Reads the image. The result is `None` if the image has no visible pixel.
fn prepare(s: &Surface) -> Result<Option<buf::Img>, String> {
    let pixels = s.w as u64 * s.h as u64;
    if pixels == 0 || s.data.len() as u64 != pixels * 4 {
        return Err("The image has no pixels".into());
    }
    if pixels > MAX_PIXELS {
        return Err(format!("The image has {} megapixels. A gallery filter accepts at most {}", pixels >> 20, MAX_PIXELS >> 20));
    }
    let visible = s.data.par_chunks(4096).any(|c| c.chunks_exact(4).any(|p| p[3] > 0));
    Ok(visible.then(|| buf::load(s)))
}

/// A length in pixels.
const fn px(key: &'static str, label: &'static str, min: i32, max: i32, default: i32) -> ParamSpec {
    ParamSpec::int(key, label, Unit::Pixels, min, max, default)
}

/// A level without a unit.
const fn level(key: &'static str, label: &'static str, min: i32, max: i32, default: i32) -> ParamSpec {
    ParamSpec::int(key, label, Unit::None, min, max, default)
}

const fn percent(key: &'static str, label: &'static str, min: i32, max: i32, default: i32) -> ParamSpec {
    ParamSpec::int(key, label, Unit::Percent, min, max, default)
}

const fn degrees(key: &'static str, label: &'static str, min: i32, max: i32, default: i32) -> ParamSpec {
    ParamSpec::int(key, label, Unit::Degrees, min, max, default)
}

/// The light direction. `default` is an index in [`relief::LIGHTS`].
const fn light_param(default: usize) -> ParamSpec {
    ParamSpec::choice("lightDirection", "Light", relief::LIGHTS, default)
}

/// The texture. `default` is an index in [`relief::TEXTURES`].
const fn texture_param(default: usize) -> ParamSpec {
    ParamSpec::choice("texture", "Texture", relief::TEXTURES, default)
}

const SCALING: ParamSpec = percent("scaling", "Scaling", 50, 200, 100);
const INVERT: ParamSpec = ParamSpec::bool("invert", "Invert", false);

const STROKE_DIRECTIONS: &[&str] = &["Right Diagonal", "Horizontal", "Left Diagonal", "Vertical"];

/// From the lower left to the upper right.
const RISING: (f32, f32) = (std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2);
/// From the upper left to the lower right.
const FALLING: (f32, f32) = (std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2);

fn stroke_direction(option: usize) -> (f32, f32) {
    [RISING, (1.0, 0.0), FALLING, (0.0, 1.0)][option % 4]
}

fn color(c: [u8; 3]) -> [f32; 4] {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0]
}

/// The foreground and the background color of the context.
fn inks(cx: &FilterContext) -> ([f32; 4], [f32; 4]) {
    let (f, b) = (cx.foreground, cx.background);
    (color([f.r, f.g, f.b]), color([b.r, b.g, b.b]))
}

/// Colors a tone: 0 gives the foreground color (ink) and 1 gives the background color (paper).
fn two_colors(tone: &buf::Plane, cx: &FilterContext) -> buf::Img {
    let (ink, paper) = inks(cx);
    tone.map(|t| buf::mix3(ink, paper, t.clamp(0.0, 1.0)))
}

#[cfg(test)]
mod tests;
