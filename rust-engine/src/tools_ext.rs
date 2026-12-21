//! Thin safe-Rust adapter (`#![forbid(unsafe_code)]`) delegating directly to
//! pure Rattle `crate::rt_core::retouch` (`crates/retouch/src/lib.rt`).

pub use crate::rt_core::retouch::{
    RetouchMode, auto_color_surface, auto_contrast_surface, clone_stamp_segment,
    equalize_surface, magic_eraser_flood, median_filter_3x3, modify_selection_contract,
    modify_selection_expand, modify_selection_feather, motion_blur_filter, radial_blur_filter,
    retouch_brush_segment, solarize_filter, spherize_or_pinch_filter,
};
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::{Mask8, Surface};

fn to_x16_vecs(pts: &[(f32, f32)]) -> (Vec<i32>, Vec<i32>) {
    let mut xs = Vec::with_capacity(pts.len());
    let mut ys = Vec::with_capacity(pts.len());
    for &(x, y) in pts {
        xs.push((x * 16.0).round() as i32);
        ys.push((y * 16.0).round() as i32);
    }
    (xs, ys)
}

pub fn rasterize_polygon_mask(w: u32, h: u32, pts: &[(f32, f32)]) -> Mask8 {
    let (xs, ys) = to_x16_vecs(pts);
    crate::rt_core::retouch::rasterize_polygon_mask_fp(w, h, &xs, &ys)
}

pub fn stroke_polygon_path(
    surf: &mut Surface,
    pts: &[(f32, f32)],
    closed: bool,
    color: Rgba8,
    radius: u32,
    has_sel: bool,
    sel: &Mask8,
) {
    let (xs, ys) = to_x16_vecs(pts);
    crate::rt_core::retouch::stroke_polygon_path_fp(surf, &xs, &ys, closed, color, radius, has_sel, sel);
}

pub fn fill_polygon_path(
    surf: &mut Surface,
    pts: &[(f32, f32)],
    color: Rgba8,
    has_sel: bool,
    sel: &Mask8,
) {
    let (xs, ys) = to_x16_vecs(pts);
    crate::rt_core::retouch::fill_polygon_path_fp(surf, &xs, &ys, color, has_sel, sel);
}
