//! Blur, distort, noise, pixelate, render, sharpen, stylize and other filters.
//!
//! Each category has one module with a list of filters. The modules `img`, `conv`, `kernel`
//! and `radial` have the pixel code that several categories use.

use super::registry::{FilterSpec, Traits};

mod blur;
mod conv;
mod distort;
mod img;
mod kernel;
mod lens;
mod morph;
mod noise;
mod optics;
mod other;
mod pixelate;
mod radial;
mod random;
mod rank;
mod render;
mod sharpen;
mod stylize;
mod surface;

/// A filter of this module with its optional properties.
#[derive(Clone, Copy)]
pub struct CoreFilter {
    pub spec: FilterSpec,
    pub traits: Traits,
}

/// The categories in menu order.
const LISTS: &[&[CoreFilter]] = &[
    blur::LIST,
    surface::LIST,
    optics::LIST,
    distort::LIST,
    noise::LIST,
    pixelate::LIST,
    render::LIST,
    sharpen::LIST,
    stylize::LIST,
    other::LIST,
    lens::LIST,
];

const COUNT: usize = {
    let (mut n, mut i) = (0, 0);
    while i < LISTS.len() {
        n += LISTS[i].len();
        i += 1;
    }
    n
};

const SPECS: [FilterSpec; COUNT] = {
    let mut out = [LISTS[0][0].spec; COUNT];
    let (mut n, mut i) = (0, 0);
    while i < LISTS.len() {
        let mut j = 0;
        while j < LISTS[i].len() {
            out[n] = LISTS[i][j].spec;
            n += 1;
            j += 1;
        }
        i += 1;
    }
    out
};

pub const FILTERS: &[FilterSpec] = &SPECS;

/// The optional properties of a filter. A filter of another module has the default ones.
pub fn traits_of(id: &str) -> &'static Traits {
    LISTS.iter().flat_map(|l| l.iter()).find(|f| f.spec.id == id).map_or(&Traits::DEFAULT, |f| &f.traits)
}
