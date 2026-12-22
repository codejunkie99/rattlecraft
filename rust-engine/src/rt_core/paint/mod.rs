// AUTO-GENERATED from crates/paint (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Pure Rattle L2 brush, eraser, clone, dodge/burn, paint bucket, and gradient engine.

use std::vec::Vec;
use crate::rt_core::color::{Rgba8, clamp_u8_i32, clamp_u8_u32, lerp_u8};
use crate::rt_core::geom::{abs_diff_u32, canvas_coord, clamp_i32, clamp_u32, isqrt_u64, min_u32};
use crate::rt_core::raster::{Mask8, Surface};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushMode {
    Brush,
    Pencil,
    Eraser,
    Dodge,
    Burn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrushParams {
    pub mode: BrushMode,
    pub radius: u32,
    /// `0..=100` (100 = crisp hard edge, 0 = soft Gaussian-like falloff).
    pub hardness: u8,
    /// `0..=255`.
    pub opacity: u8,
    /// `0..=255`.
    pub flow: u8,
    pub color: Rgba8,
    /// Spacing percentage (`1..=200`, default ~25).
    pub spacing_pct: u8,
}

impl BrushParams {
    pub fn default_round(radius: u32, color: Rgba8) -> BrushParams {
        BrushParams {
            mode: BrushMode::Brush,
            radius,
            hardness: 80,
            opacity: 255,
            flow: 255,
            color,
            spacing_pct: 20,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientKind {
    Linear,
    Radial,
    Reflected,
    Diamond,
}

fn dab_coverage(dist_x100: u32, rad_x100: u32, hardness: u8) -> u8 {
    if rad_x100 == 0 || dist_x100 >= rad_x100 {
        return 0;
    }
    let hard_r = (rad_x100 * (clamp_u32(hardness as u32, 0, 100))) / 100;
    if dist_x100 <= hard_r {
        return 255;
    }
    let span = rad_x100 - hard_r;
    if span == 0 {
        return 255;
    }
    let rem = rad_x100 - dist_x100;
    clamp_u8_u32((rem * 255) / span)
}

/// Stamps a single brush/pencil/eraser/dodge/burn dab onto `surf`, respecting optional selection mask.
pub fn stamp_dab(surf: &mut Surface, cx: i32, cy: i32, bp: BrushParams, has_sel: bool, sel: &Mask8) {
    let cx = canvas_coord(cx);
    let cy = canvas_coord(cy);
    let rad = clamp_u32(bp.radius, 1, 250) as i32;
    let rad_x100 = (rad as u32) * 100;
    let eff_alpha = ((bp.opacity as u32) * (bp.flow as u32) + 127) / 255;
    let min_x = clamp_i32(cx - rad, 0, (surf.w as i32) - 1);
    let max_x = clamp_i32(cx + rad, 0, (surf.w as i32) - 1);
    let min_y = clamp_i32(cy - rad, 0, (surf.h as i32) - 1);
    let max_y = clamp_i32(cy + rad, 0, (surf.h as i32) - 1);
    let mut y = min_y;
    while y <= max_y {
        let dy = (y - cy) as i64;
        let mut x = min_x;
        while x <= max_x {
            let dx = (x - cx) as i64;
            let dist_x100 = isqrt_u64(((dx * dx + dy * dy) as u64) * 10000u64) as u32;
            let cov = match bp.mode {
                BrushMode::Pencil => if dist_x100 < rad_x100 { 255u8 } else { 0u8 },
                _ => dab_coverage(dist_x100, rad_x100, bp.hardness),
            };
            if cov > 0 {
                let sel_w = if has_sel { sel.get(x as u32, y as u32) as u32 } else { 255u32 };
                let w = ((cov as u32) * eff_alpha * sel_w) / (255u32 * 255u32);
                if w > 0 {
                    match bp.mode {
                        BrushMode::Eraser => {
                            let dst = surf.get_pixel(x as u32, y as u32);
                            let na = if dst.a as u32 > w { dst.a - (w as u8) } else { 0 };
                            surf.set_pixel(x as u32, y as u32, Rgba8 { r: dst.r, g: dst.g, b: dst.b, a: na });
                        }
                        BrushMode::Dodge => {
                            let dst = surf.get_pixel(x as u32, y as u32);
                            let lift = (w as i32) / 6;
                            surf.set_pixel(x as u32, y as u32, Rgba8 {
                                r: clamp_u8_i32((dst.r as i32) + lift),
                                g: clamp_u8_i32((dst.g as i32) + lift),
                                b: clamp_u8_i32((dst.b as i32) + lift),
                                a: dst.a,
                            });
                        }
                        BrushMode::Burn => {
                            let dst = surf.get_pixel(x as u32, y as u32);
                            let dark = (w as i32) / 6;
                            surf.set_pixel(x as u32, y as u32, Rgba8 {
                                r: clamp_u8_i32((dst.r as i32) - dark),
                                g: clamp_u8_i32((dst.g as i32) - dark),
                                b: clamp_u8_i32((dst.b as i32) - dark),
                                a: dst.a,
                            });
                        }
                        _ => {
                            surf.blend_pixel_over(x as u32, y as u32, bp.color, w as u8);
                        }
                    }
                }
            }
            x += 1;
        }
        y += 1;
    }
}

/// Interpolates a continuous stroke segment from `(x0, y0)` to `(x1, y1)`.
pub fn stroke_segment(surf: &mut Surface, x0: i32, y0: i32, x1: i32, y1: i32, bp: BrushParams, has_sel: bool, sel: &Mask8) {
    let x0 = canvas_coord(x0);
    let y0 = canvas_coord(y0);
    let x1 = canvas_coord(x1);
    let y1 = canvas_coord(y1);
    let dx = (x1 as i64) - (x0 as i64);
    let dy = (y1 as i64) - (y0 as i64);
    let dist = isqrt_u64((dx * dx + dy * dy) as u64) as u32;
    let sp = clamp_u32(bp.spacing_pct as u32, 5, 200);
    // A dab has a radius of 250 pixels at most. The distance of the dabs uses the same limit.
    let gap = (min_u32(bp.radius, 250) * sp) / 100;
    let step = if gap < 1 { 1 } else { gap };
    if dist == 0 {
        stamp_dab(surf, x0, y0, bp, has_sel, sel);
        return;
    }
    let steps = (dist / step) + 1;
    let mut i: u32 = 0;
    while i <= steps {
        let px = ((x0 as i64) + (dx * (i as i64)) / (steps as i64)) as i32;
        let py = ((y0 as i64) + (dy * (i as i64)) / (steps as i64)) as i32;
        stamp_dab(surf, px, py, bp, has_sel, sel);
        i += 1;
    }
}

/// Flood-fill Paint Bucket matching target color within `tolerance`.
pub fn paint_bucket(surf: &mut Surface, sx: u32, sy: u32, fill: Rgba8, tolerance: u8, contiguous: bool, has_sel: bool, sel: &Mask8) {
    if sx >= surf.w || sy >= surf.h {
        return;
    }
    let target = surf.get_pixel(sx, sy);
    let t = tolerance as u32;
    if !contiguous {
        let mut y: u32 = 0;
        while y < surf.h {
            let mut x: u32 = 0;
            while x < surf.w {
                let sw = if has_sel { sel.get(x, y) } else { 255 };
                if sw > 0 {
                    let p = surf.get_pixel(x, y);
                    if abs_diff_u32(p.r as u32, target.r as u32) <= t
                        && abs_diff_u32(p.g as u32, target.g as u32) <= t
                        && abs_diff_u32(p.b as u32, target.b as u32) <= t
                        && abs_diff_u32(p.a as u32, target.a as u32) <= t
                    {
                        surf.blend_pixel_over(x, y, fill, sw);
                    }
                }
                x += 1;
            }
            y += 1;
        }
        return;
    }
    let mut visited = Mask8::new(surf.w, surf.h, 0);
    let mut stack_x = Vec::new();
    let mut stack_y = Vec::new();
    visited.set(sx, sy, 1);
    stack_x.push(sx);
    stack_y.push(sy);
    while stack_x.len() > 0 {
        let cx = match stack_x.pop() {
            Some(v) => v,
            None => break,
        };
        let cy = match stack_y.pop() {
            Some(v) => v,
            None => break,
        };
        let sw = if has_sel { sel.get(cx, cy) } else { 255 };
        if sw > 0 {
            surf.blend_pixel_over(cx, cy, fill, sw);
        }
        if cx > 0 && visited.get(cx - 1, cy) == 0 {
            let p = surf.get_pixel(cx - 1, cy);
            if abs_diff_u32(p.r as u32, target.r as u32) <= t && abs_diff_u32(p.g as u32, target.g as u32) <= t && abs_diff_u32(p.b as u32, target.b as u32) <= t && abs_diff_u32(p.a as u32, target.a as u32) <= t {
                visited.set(cx - 1, cy, 1);
                stack_x.push(cx - 1);
                stack_y.push(cy);
            }
        }
        if cx + 1 < surf.w && visited.get(cx + 1, cy) == 0 {
            let p = surf.get_pixel(cx + 1, cy);
            if abs_diff_u32(p.r as u32, target.r as u32) <= t && abs_diff_u32(p.g as u32, target.g as u32) <= t && abs_diff_u32(p.b as u32, target.b as u32) <= t && abs_diff_u32(p.a as u32, target.a as u32) <= t {
                visited.set(cx + 1, cy, 1);
                stack_x.push(cx + 1);
                stack_y.push(cy);
            }
        }
        if cy > 0 && visited.get(cx, cy - 1) == 0 {
            let p = surf.get_pixel(cx, cy - 1);
            if abs_diff_u32(p.r as u32, target.r as u32) <= t && abs_diff_u32(p.g as u32, target.g as u32) <= t && abs_diff_u32(p.b as u32, target.b as u32) <= t && abs_diff_u32(p.a as u32, target.a as u32) <= t {
                visited.set(cx, cy - 1, 1);
                stack_x.push(cx);
                stack_y.push(cy - 1);
            }
        }
        if cy + 1 < surf.h && visited.get(cx, cy + 1) == 0 {
            let p = surf.get_pixel(cx, cy + 1);
            if abs_diff_u32(p.r as u32, target.r as u32) <= t && abs_diff_u32(p.g as u32, target.g as u32) <= t && abs_diff_u32(p.b as u32, target.b as u32) <= t && abs_diff_u32(p.a as u32, target.a as u32) <= t {
                visited.set(cx, cy + 1, 1);
                stack_x.push(cx);
                stack_y.push(cy + 1);
            }
        }
    }
}

/// Renders Linear, Radial, Reflected, or Diamond gradient from `(x0, y0)` to `(x1, y1)`.
pub fn render_gradient(
    surf: &mut Surface,
    kind: GradientKind,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    c0: Rgba8,
    c1: Rgba8,
    has_sel: bool,
    sel: &Mask8,
) {
    let x0 = canvas_coord(x0);
    let y0 = canvas_coord(y0);
    let x1 = canvas_coord(x1);
    let y1 = canvas_coord(y1);
    let dx = (x1 as i64) - (x0 as i64);
    let dy = (y1 as i64) - (y0 as i64);
    let len2 = dx * dx + dy * dy;
    let len = isqrt_u64(if len2 <= 0 { 1u64 } else { len2 as u64 }) as i64;
    let mut y: u32 = 0;
    while y < surf.h {
        let py = (y as i64) - (y0 as i64);
        let mut x: u32 = 0;
        while x < surf.w {
            let sw = if has_sel { sel.get(x, y) } else { 255 };
            if sw > 0 {
                let px = (x as i64) - (x0 as i64);
                let t_i64: i64 = match kind {
                    GradientKind::Linear => if len2 <= 0 { 0 } else { ((px * dx + py * dy) * 255) / len2 },
                    GradientKind::Reflected => {
                        let raw = if len2 <= 0 { 0 } else { ((px * dx + py * dy) * 255) / len2 };
                        if raw < 0 { 0 - raw } else { raw }
                    }
                    GradientKind::Radial => {
                        let d = isqrt_u64((px * px + py * py) as u64) as i64;
                        (d * 255) / len
                    }
                    GradientKind::Diamond => {
                        let ax = if px < 0 { 0 - px } else { px };
                        let ay = if py < 0 { 0 - py } else { py };
                        ((ax + ay) * 255) / len
                    }
                };
                let t = clamp_i32(t_i64 as i32, 0, 255) as u8;
                let col = Rgba8 {
                    r: lerp_u8(c0.r, c1.r, t),
                    g: lerp_u8(c0.g, c1.g, t),
                    b: lerp_u8(c0.b, c1.b, t),
                    a: lerp_u8(c0.a, c1.a, t),
                };
                surf.blend_pixel_over(x, y, col, sw);
            }
            x += 1;
        }
        y += 1;
    }
}
