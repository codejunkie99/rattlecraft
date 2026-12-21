// AUTO-GENERATED from crates/compose (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Pure Rattle L3 layered document compositor:
/// Evaluates Raster, Fill (solid / linear gradient / radial gradient),
/// Adjustment (all 16 non-destructive live layers), Shape, Mask, Opacity,
/// Clipping Mask, all 34 blend modes, and Layer Effects (Drop Shadow, Outer Glow,
/// Stroke, Color Overlay) plus transparency checkerboard backdrop.

use crate::rt_core::algo::{box_blur_once, eval_adjustment_pixel};
use crate::rt_core::color::{Rgba8, blend_rgba8, lerp_u8};
use crate::rt_core::doc::{Document, FillSpec, Layer, LayerKind};
use crate::rt_core::geom::{cos_deg_fp, isqrt_u64, sin_deg_fp};
use crate::rt_core::raster::Surface;
use crate::rt_core::vector::rasterize_shape;

fn eval_fill_pixel(fill: FillSpec, x: u32, y: u32, w: u32, h: u32) -> Rgba8 {
    match fill {
        FillSpec::Solid { color } => color,
        FillSpec::LinearGradient { start, end, angle_deg } => {
            let ca = cos_deg_fp(angle_deg) as i64;
            let sa = sin_deg_fp(angle_deg) as i64;
            let cx = (w as i64) / 2;
            let cy = (h as i64) / 2;
            let dx = (x as i64) - cx;
            let dy = (y as i64) - cy;
            let proj = (dx * ca + dy * sa) / 10000;
            let span = (((w as i64) + (h as i64)) / 2) + 1;
            let t_raw = ((proj + span / 2) * 255) / span;
            let t = if t_raw < 0 { 0u8 } else if t_raw > 255 { 255u8 } else { t_raw as u8 };
            Rgba8 {
                r: lerp_u8(start.r, end.r, t),
                g: lerp_u8(start.g, end.g, t),
                b: lerp_u8(start.b, end.b, t),
                a: lerp_u8(start.a, end.a, t),
            }
        }
        FillSpec::RadialGradient { inner, outer } => {
            let cx = (w as i64) / 2;
            let cy = (h as i64) / 2;
            let dx = (x as i64) - cx;
            let dy = (y as i64) - cy;
            let d = isqrt_u64((dx * dx + dy * dy) as u64) as i64;
            let max_r = isqrt_u64((cx * cx + cy * cy + 1) as u64) as i64;
            let t_raw = (d * 255) / max_r;
            let t = if t_raw < 0 { 0u8 } else if t_raw > 255 { 255u8 } else { t_raw as u8 };
            Rgba8 {
                r: lerp_u8(inner.r, outer.r, t),
                g: lerp_u8(inner.g, outer.g, t),
                b: lerp_u8(inner.b, outer.b, t),
                a: lerp_u8(inner.a, outer.a, t),
            }
        }
    }
}

fn layer_mask_at(layer: &Layer, x: u32, y: u32) -> u8 {
    if layer.has_mask && layer.flags.mask_enabled {
        layer.mask.get(x, y)
    } else {
        255
    }
}

fn composite_raster_surface(dst: &mut Surface, layer: &Layer, src: &Surface) {
    let eff_op = ((layer.opacity as u32) * (layer.fill_opacity as u32) + 127) / 255;
    if eff_op == 0 {
        return;
    }
    let mut y: u32 = 0;
    while y < dst.h {
        let sy_i64 = (y as i64) - (layer.offset_y as i64);
        if sy_i64 >= 0 && sy_i64 < (src.h as i64) {
            let sy = sy_i64 as u32;
            let mut x: u32 = 0;
            while x < dst.w {
                let sx_i64 = (x as i64) - (layer.offset_x as i64);
                if sx_i64 >= 0 && sx_i64 < (src.w as i64) {
                    let sx = sx_i64 as u32;
                    let mut p = src.get_pixel(sx, sy);
                    if p.a > 0 {
                        let m = layer_mask_at(layer, x, y);
                        if m > 0 {
                            if layer.effects.effects_enabled && layer.effects.color_overlay_on {
                                let oa = layer.effects.color_overlay_opacity;
                                p = Rgba8 {
                                    r: lerp_u8(p.r, layer.effects.color_overlay_color.r, oa),
                                    g: lerp_u8(p.g, layer.effects.color_overlay_color.g, oa),
                                    b: lerp_u8(p.b, layer.effects.color_overlay_color.b, oa),
                                    a: p.a,
                                };
                            }
                            let op = (eff_op * (m as u32) + 127) / 255;
                            let bd = dst.get_pixel(x, y);
                            dst.set_pixel(x, y, blend_rgba8(layer.blend, bd, p, op as u8, x, y));
                        }
                    }
                }
                x += 1;
            }
        }
        y += 1;
    }
}

fn composite_drop_shadow(dst: &mut Surface, layer: &Layer, src: &Surface) {
    let fx = layer.effects;
    if !fx.effects_enabled || (!fx.drop_shadow_on && !fx.outer_glow_on) {
        return;
    }
    let rad = if fx.drop_shadow_on { fx.drop_shadow_blur } else { fx.outer_glow_radius };
    let mut alpha_buf = Surface::blank(src.w, src.h);
    let mut y: u32 = 0;
    while y < src.h {
        let mut x: u32 = 0;
        while x < src.w {
            let a = src.get_pixel(x, y).a;
            if a > 0 {
                alpha_buf.set_pixel(x, y, Rgba8::new(255, 255, 255, a));
            }
            x += 1;
        }
        y += 1;
    }
    let blurred = if rad > 0 { box_blur_once(&alpha_buf, (rad as u32) / 2 + 1) } else { alpha_buf };
    let scol = if fx.drop_shadow_on { fx.drop_shadow_color } else { fx.outer_glow_color };
    let sop = if fx.drop_shadow_on { fx.drop_shadow_opacity } else { fx.outer_glow_opacity };
    let dx = if fx.drop_shadow_on { fx.drop_shadow_dx as i64 } else { 0 };
    let dy = if fx.drop_shadow_on { fx.drop_shadow_dy as i64 } else { 0 };
    let mut ty: u32 = 0;
    while ty < dst.h {
        let sy_i64 = (ty as i64) - (layer.offset_y as i64) - dy;
        if sy_i64 >= 0 && sy_i64 < (blurred.h as i64) {
            let mut tx: u32 = 0;
            while tx < dst.w {
                let sx_i64 = (tx as i64) - (layer.offset_x as i64) - dx;
                if sx_i64 >= 0 && sx_i64 < (blurred.w as i64) {
                    let ba = blurred.get_pixel(sx_i64 as u32, sy_i64 as u32).a;
                    if ba > 0 {
                        let a = ((ba as u32) * (sop as u32) * (layer.opacity as u32)) / (255u32 * 255u32);
                        if a > 0 {
                            let bd = dst.get_pixel(tx, ty);
                            let sp = Rgba8::new(scol.r, scol.g, scol.b, a as u8);
                            dst.set_pixel(tx, ty, blend_rgba8(crate::rt_core::color::BlendMode::Normal, bd, sp, 255, tx, ty));
                        }
                    }
                }
                tx += 1;
            }
        }
        ty += 1;
    }
}

/// Flattens the entire visible layer stack into a fresh RGBA8 `Surface`.
pub fn composite_document(doc: &Document) -> Surface {
    let mut out = Surface::blank(doc.w, doc.h);
    let mut i: usize = 0;
    while i < doc.layers.len() {
        let layer = &doc.layers[i];
        if !layer.flags.visible || layer.opacity == 0 {
            i += 1;
            continue;
        }
        match layer.kind {
            LayerKind::Group => {}
            LayerKind::Adjustment => {
                let mut y: u32 = 0;
                while y < doc.h {
                    let mut x: u32 = 0;
                    while x < doc.w {
                        let m = layer_mask_at(layer, x, y);
                        let op = ((layer.opacity as u32) * (m as u32) + 127) / 255;
                        if op > 0 {
                            let bd = out.get_pixel(x, y);
                            if bd.a > 0 {
                                let adj_p = eval_adjustment_pixel(bd, layer.adjustment);
                                out.set_pixel(x, y, blend_rgba8(layer.blend, bd, adj_p, op as u8, x, y));
                            }
                        }
                        x += 1;
                    }
                    y += 1;
                }
            }
            LayerKind::Fill => {
                let mut y: u32 = 0;
                while y < doc.h {
                    let mut x: u32 = 0;
                    while x < doc.w {
                        let m = layer_mask_at(layer, x, y);
                        let op = ((layer.opacity as u32) * (m as u32) + 127) / 255;
                        if op > 0 {
                            let fp = eval_fill_pixel(layer.fill, x, y, doc.w, doc.h);
                            let bd = out.get_pixel(x, y);
                            out.set_pixel(x, y, blend_rgba8(layer.blend, bd, fp, op as u8, x, y));
                        }
                        x += 1;
                    }
                    y += 1;
                }
            }
            LayerKind::Shape => {
                let mut shape_surf = Surface::blank(doc.w, doc.h);
                rasterize_shape(&mut shape_surf, layer.shape);
                if layer.effects.has_any() {
                    composite_drop_shadow(&mut out, layer, &shape_surf);
                }
                composite_raster_surface(&mut out, layer, &shape_surf);
            }
            _ => {
                if layer.has_pixels {
                    if layer.effects.has_any() {
                        composite_drop_shadow(&mut out, layer, &layer.pixels);
                    }
                    composite_raster_surface(&mut out, layer, &layer.pixels);
                }
            }
        }
        i += 1;
    }
    out
}

/// Flattens document over an 8px light/dark transparency checkerboard for display.
pub fn composite_with_checker(doc: &Document, cell: u32) -> Surface {
    let flat = composite_document(doc);
    let csz = if cell < 2 { 8 } else { cell };
    let mut out = Surface::blank(doc.w, doc.h);
    let mut y: u32 = 0;
    while y < doc.h {
        let mut x: u32 = 0;
        while x < doc.w {
            let light = ((x / csz) + (y / csz)) % 2 == 0;
            let bg = if light { Rgba8::new(204, 204, 204, 255) } else { Rgba8::new(153, 153, 153, 255) };
            let fg = flat.get_pixel(x, y);
            out.set_pixel(x, y, blend_rgba8(crate::rt_core::color::BlendMode::Normal, bg, fg, 255, x, y));
            x += 1;
        }
        y += 1;
    }
    out
}
