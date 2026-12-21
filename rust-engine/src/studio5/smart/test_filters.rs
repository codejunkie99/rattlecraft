//! Filters for the tests of this area. They behave like entries of the filter registry.

use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::studio5::filters::registry::{FilterContext, FilterSpec, Values};
use crate::studio5::params::{ParamSpec, Unit};

const fn spec(
    id: &'static str,
    category: &'static str,
    params: &'static [ParamSpec],
    run: fn(&Surface, &Values, &FilterContext) -> Result<Surface, String>,
) -> FilterSpec {
    FilterSpec { id, label: "Test…", category, description: "Test", params, run }
}

const FILTERS: &[FilterSpec] = &[
    spec("test.add", "Test", &[ParamSpec::int("amount", "Amount", Unit::None, -255, 255, 10)], |s, v, _| {
        Ok(each(s, |c| (c as i32 + v.int("amount")).clamp(0, 255) as u8))
    }),
    spec("test.scale", "Test", &[ParamSpec::float("factor", "Factor", Unit::None, 0.0, 9.0, 1.0)], |s, v, _| {
        Ok(each(s, |c| (c as f32 * v.float("factor")).round() as u8))
    }),
    spec("test.fill", "Test", &[ParamSpec::color("color", "Color", [0, 0, 0])], |s, v, _| {
        let [r, g, b] = v.color("color");
        Ok(Surface::new(s.w, s.h, Rgba8::new(r, g, b, 255)))
    }),
    spec("test.foreground", "Test", &[], |s, _, c| Ok(Surface::new(s.w, s.h, c.foreground))),
    spec("test.fail", "Test", &[], |_, _, _| Err("this filter always fails".into())),
    spec("test.resize", "Test", &[], |s, _, _| Ok(Surface::blank(s.w + 1, s.h))),
    spec("test.blur", "Blur", &[ParamSpec::float("radius", "Radius", Unit::Pixels, 0.0, 100.0, 2.0)], |s, v, _| {
        Ok(crate::rt_core::algo::gaussian_blur(s, v.float("radius") as u32))
    }),
];

fn each(s: &Surface, f: impl Fn(u8) -> u8) -> Surface {
    let mut out = s.clone_surface();
    for px in out.data.chunks_exact_mut(4) {
        for c in &mut px[..3] {
            *c = f(*c);
        }
    }
    out
}

pub fn find(id: &str) -> Option<&'static FilterSpec> {
    FILTERS.iter().find(|f| f.id == id)
}
