//! Interactive Photoshop flagship FX kernels:
//! - Liquify live warp brush (Forward Warp, Bloat, Pucker, Twirl CW, Reconstruct)
//! - Color Range soft selection mask extractor
//! - Real selection contour edge segments (for authentic marching ants on arbitrary shapes)
//! - HSV Color Picker 2D Saturation-Value square & Hue bar generators
//! - Before/After Split Compare buffer compositor
//! Pure safe Rust (`#![forbid(unsafe_code)]`).

use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::{Mask8, Surface};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiquifyMode {
    ForwardWarp,
    Bloat,
    Pucker,
    TwirlCw,
    Reconstruct,
}

impl LiquifyMode {
    pub fn label(self) -> &'static str {
        match self {
            LiquifyMode::ForwardWarp => "Forward Warp",
            LiquifyMode::Bloat => "Bloat",
            LiquifyMode::Pucker => "Pucker",
            LiquifyMode::TwirlCw => "Twirl CW",
            LiquifyMode::Reconstruct => "Reconstruct",
        }
    }
}

#[inline]
fn sample_bilinear(src: &Surface, ux: f32, uy: f32) -> Rgba8 {
    let w = src.w.max(1);
    let h = src.h.max(1);
    let cx = ux.clamp(0.0, (w - 1) as f32);
    let cy = uy.clamp(0.0, (h - 1) as f32);
    let x0 = cx.floor() as u32;
    let y0 = cy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = cx - x0 as f32;
    let fy = cy - y0 as f32;
    let p00 = src.get_pixel(x0, y0);
    let p10 = src.get_pixel(x1, y0);
    let p01 = src.get_pixel(x0, y1);
    let p11 = src.get_pixel(x1, y1);
    let b = |a: u8, c: u8, d: u8, e: u8| -> u8 {
        let top = a as f32 * (1.0 - fx) + c as f32 * fx;
        let bot = d as f32 * (1.0 - fx) + e as f32 * fx;
        (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8
    };
    Rgba8::new(
        b(p00.r, p10.r, p01.r, p11.r),
        b(p00.g, p10.g, p01.g, p11.g),
        b(p00.b, p10.b, p01.b, p11.b),
        b(p00.a, p10.a, p01.a, p11.a),
    )
}

/// Applies one interactive Liquify warp stroke segment onto `surf` (comparing against `orig_snap` for Reconstruct).
#[allow(clippy::too_many_arguments)]
pub fn liquify_brush_stroke(
    surf: &mut Surface,
    orig_snap: &Surface,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    radius: u32,
    strength_pct: u8,
    mode: LiquifyMode,
) {
    let r = radius.max(6) as f32;
    let s = (strength_pct.clamp(5, 100) as f32) / 100.0;
    let w_i = surf.w as i32;
    let h_i = surf.h as i32;
    if w_i <= 1 || h_i <= 1 {
        return;
    }
    let dx_move = bx - ax;
    let dy_move = by - ay;
    let snap = surf.clone_surface();

    let x_min = (bx - r).floor().max(0.0) as i32;
    let x_max = (bx + r).ceil().min((w_i - 1) as f32) as i32;
    let y_min = (by - r).floor().max(0.0) as i32;
    let y_max = (by + r).ceil().min((h_i - 1) as f32) as i32;

    for y in y_min..=y_max {
        let dy = y as f32 - by;
        for x in x_min..=x_max {
            let dx = x as f32 - bx;
            let d = dx.hypot(dy);
            if d >= r {
                continue;
            }
            let norm = d / r;
            // Smooth raised-cosine falloff inside brush
            let fall = (1.0 - norm * norm).powi(2);
            let out = match mode {
                LiquifyMode::ForwardWarp => {
                    let pull = fall * s * 0.85;
                    let sx = x as f32 - dx_move * pull;
                    let sy = y as f32 - dy_move * pull;
                    sample_bilinear(&snap, sx, sy)
                }
                LiquifyMode::Bloat => {
                    let scale = 1.0 - fall * s * 0.35;
                    sample_bilinear(&snap, bx + dx * scale, by + dy * scale)
                }
                LiquifyMode::Pucker => {
                    let scale = 1.0 + fall * s * 0.45;
                    sample_bilinear(&snap, bx + dx * scale, by + dy * scale)
                }
                LiquifyMode::TwirlCw => {
                    let ang = fall * s * 0.35;
                    let (sa, ca) = ang.sin_cos();
                    let sx = bx + dx * ca - dy * sa;
                    let sy = by + dx * sa + dy * ca;
                    sample_bilinear(&snap, sx, sy)
                }
                LiquifyMode::Reconstruct => {
                    let cur = snap.get_pixel(x as u32, y as u32);
                    let ori = orig_snap.get_pixel(x as u32, y as u32);
                    let k = (fall * s * 0.65).clamp(0.0, 1.0);
                    Rgba8::new(
                        (cur.r as f32 + (ori.r as f32 - cur.r as f32) * k).round() as u8,
                        (cur.g as f32 + (ori.g as f32 - cur.g as f32) * k).round() as u8,
                        (cur.b as f32 + (ori.b as f32 - cur.b as f32) * k).round() as u8,
                        (cur.a as f32 + (ori.a as f32 - cur.a as f32) * k).round() as u8,
                    )
                }
            };
            surf.set_pixel(x as u32, y as u32, out);
        }
    }
}

/// Computes a smooth Color Range selection mask matching `target` within Euclidean `fuzziness` (`0..=200`).
pub fn color_range_mask(surf: &Surface, target: Rgba8, fuzziness: u8, invert: bool) -> Mask8 {
    let mut mask = Mask8::new(surf.w, surf.h, 0);
    let fuzz = fuzziness.max(1) as f32 * 2.2;
    let inner = fuzz * 0.45;
    let tr = target.r as f32;
    let tg = target.g as f32;
    let tb = target.b as f32;
    for y in 0..surf.h {
        for x in 0..surf.w {
            let p = surf.get_pixel(x, y);
            let dr = p.r as f32 - tr;
            let dg = p.g as f32 - tg;
            let db = p.b as f32 - tb;
            let dist = (dr * dr + dg * dg + db * db).sqrt();
            let raw = if dist <= inner {
                255u8
            } else if dist >= fuzz {
                0u8
            } else {
                let t = 1.0 - (dist - inner) / (fuzz - inner).max(1.0);
                (t * 255.0).round().clamp(0.0, 255.0) as u8
            };
            mask.set(x, y, if invert { 255 - raw } else { raw });
        }
    }
    mask
}

/// Extracts run-merged contour edge segments `(x0, y0, x1, y1)` along the true selection mask boundary.
pub fn extract_selection_contour_segments(mask: &Mask8, stride: u32) -> Vec<(u32, u32, u32, u32)> {
    let mut segs = Vec::new();
    let w = mask.w;
    let h = mask.h;
    if w == 0 || h == 0 {
        return segs;
    }
    let st = stride.max(1) as i32;
    let stu = st as u32;
    let inside = |x: i32, y: i32| -> bool {
        if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
            false
        } else {
            mask.get(x as u32, y as u32) >= 128
        }
    };
    let mut y = 0i32;
    while y < h as i32 {
        let mut x = 0i32;
        while x < w as i32 {
            let cur = inside(x, y);
            let xu = x as u32;
            let yu = y as u32;
            if cur != inside(x, y - st) {
                segs.push((xu, yu, (xu + stu).min(w), yu));
            }
            if cur != inside(x - st, y) {
                segs.push((xu, yu, xu, (yu + stu).min(h)));
            }
            if y + st >= h as i32 && cur {
                segs.push((xu, h, (xu + stu).min(w), h));
            }
            if x + st >= w as i32 && cur {
                segs.push((w, yu, w, (yu + stu).min(h)));
            }
            if segs.len() > 4000 {
                return segs;
            }
            x += st;
        }
        y += st;
    }
    segs
}

/// Converts HSV (`h: 0..360`, `s: 0..1`, `v: 0..1`) to `Rgba8`.
pub fn hsv_to_rgba(h_deg: f32, s: f32, v: f32) -> Rgba8 {
    let h = ((h_deg % 360.0) + 360.0) % 360.0;
    let c = v.clamp(0.0, 1.0) * s.clamp(0.0, 1.0);
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v.clamp(0.0, 1.0) - c;
    let (rp, gp, bp) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    Rgba8::new(
        ((rp + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((gp + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((bp + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        255,
    )
}

/// Converts `Rgba8` to HSV (`h: 0..360`, `s: 0..1`, `v: 0..1`).
pub fn rgba_to_hsv(p: Rgba8) -> (f32, f32, f32) {
    let r = p.r as f32 / 255.0;
    let g = p.g as f32 / 255.0;
    let b = p.b as f32 / 255.0;
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let d = mx - mn;
    let h = if d < 1e-5 {
        0.0
    } else if (mx - r).abs() < 1e-5 {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if (mx - g).abs() < 1e-5 {
        60.0 * (((b - r) / d) + 2.0)
    } else {
        60.0 * (((r - g) / d) + 4.0)
    };
    let s = if mx < 1e-5 { 0.0 } else { d / mx };
    (h, s, mx)
}

/// Generates an `size × size` RGBA8 Saturation-Value square for the given Hue angle.
pub fn render_sv_square_rgba(hue_deg: f32, size: u32) -> Vec<u8> {
    let sz = size.max(16);
    let mut out = Vec::with_capacity((sz * sz * 4) as usize);
    for y in 0..sz {
        let v = 1.0 - y as f32 / (sz - 1) as f32;
        for x in 0..sz {
            let s = x as f32 / (sz - 1) as f32;
            let c = hsv_to_rgba(hue_deg, s, v);
            out.extend_from_slice(&[c.r, c.g, c.b, 255]);
        }
    }
    out
}

/// Generates a vertical RGBA8 Hue rainbow strip (`w × h`).
pub fn render_hue_bar_rgba(w: u32, h: u32) -> Vec<u8> {
    let bw = w.max(4);
    let bh = h.max(16);
    let mut out = Vec::with_capacity((bw * bh * 4) as usize);
    for y in 0..bh {
        let hue = (y as f32 / (bh - 1) as f32) * 359.0;
        let c = hsv_to_rgba(hue, 1.0, 1.0);
        for _ in 0..bw {
            out.extend_from_slice(&[c.r, c.g, c.b, 255]);
        }
    }
    out
}

/// Composites a Before (left) / After (right) split-wipe buffer across `split_x`.
pub fn apply_before_after_split(current_rgba: &[u8], before_rgba: &[u8], w: u32, h: u32, split_x: u32) -> Vec<u8> {
    let mut out = current_rgba.to_vec();
    let sx = split_x.min(w) as usize;
    let wu = w as usize;
    for y in 0..h as usize {
        for x in 0..sx {
            let o = (y * wu + x) * 4;
            if o + 3 < out.len() && o + 3 < before_rgba.len() {
                out[o..o + 4].copy_from_slice(&before_rgba[o..o + 4]);
            }
        }
    }
    out
}
