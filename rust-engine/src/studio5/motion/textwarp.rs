//! The hook for keyframes of a text warp.
//!
//! [`TEXT_WARP`] is the function that draws a text layer with another warp. The built-in function
//! bends the pixels of the layer with the same curves as the text tool of the base engine. An
//! engine that draws the glyph outlines again can take its place.

use rayon::prelude::*;

use super::model::{Warp, WarpKind};
use super::transform::{Affine, warp_surface};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::Layer;
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

/// Draws a text layer with a warp. The result is the picture and its position in layer pixels.
pub type TextWarpHook = fn(&StudioSession, &Layer, &Warp) -> Option<(Surface, i32, i32)>;

pub const TEXT_WARP: TextWarpHook = |_, layer, warp| layer.has_pixels.then(|| bend(&layer.pixels, warp));

/// Bends a picture. The result can be larger than the source, so nothing is cut off.
pub fn bend(src: &Surface, warp: &Warp) -> (Surface, i32, i32) {
    let (b, hd, vd) = (warp.bend / 100.0, warp.horizontal / 100.0, warp.vertical / 100.0);
    if (warp.kind == WarpKind::None || b == 0.0) && hd == 0.0 && vd == 0.0 {
        return (src.clone(), 0, 0);
    }
    let (w, h) = (src.w as f64, src.h as f64);
    // The curves move a point by not more than half the height. A distortion makes a side up to
    // 1.5 times as long.
    let pad_x = ((w * 0.25 * vd.abs()).ceil() as i32 + 1).min((MAX_DIM.saturating_sub(src.w) / 2) as i32);
    let pad_y = ((h * 0.5).ceil() as i32 + 1).min((MAX_DIM.saturating_sub(src.h) / 2) as i32);
    let mut out = Surface::new(src.w + 2 * pad_x as u32, src.h + 2 * pad_y as u32, Rgba8::transparent());
    let row = out.w as usize * 4;
    let at = |x: i64, y: i64| -> [f32; 4] {
        if x < 0 || y < 0 || x >= src.w as i64 || y >= src.h as i64 {
            return [0.0; 4];
        }
        let p = &src.data[(y as usize * src.w as usize + x as usize) * 4..][..4];
        let a = p[3] as f32;
        [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, a]
    };
    out.data.par_chunks_mut(row).enumerate().for_each(|(y, line)| {
        for (x, o) in line.chunks_exact_mut(4).enumerate() {
            let (px, py) = ((x as i32 - pad_x) as f64 / w - 0.5, (y as i32 - pad_y) as f64 / h - 0.5);
            // The way back: first the distortion, then the curve.
            let ny = py / (1.0 + hd * px).max(0.05);
            let nx = px / (1.0 + vd * ny).max(0.05);
            let arch = 0.25 - nx * nx;
            let sy = match warp.kind {
                WarpKind::None => ny,
                WarpKind::Arc => ny - arch * b * 0.45,
                WarpKind::Wave => ny - (nx * std::f64::consts::TAU).sin() * b * 0.14,
                WarpKind::Flag => ny - (nx * std::f64::consts::PI).sin() * b * 0.22,
                WarpKind::Bulge => ny * (1.0 - arch.max(0.0) * b * 0.85),
            };
            let (u, v) = ((nx + 0.5) * w, (sy + 0.5) * h);
            let (iu, iv) = (u.floor(), v.floor());
            let (wu, wv) = ((u - iu) as f32, (v - iv) as f32);
            let mut sum = [0.0f32; 4];
            for (dy, ky) in [(0, 1.0 - wv), (1, wv)] {
                for (dx, kx) in [(0, 1.0 - wu), (1, wu)] {
                    let p = at(iu as i64 + dx, iv as i64 + dy);
                    (0..4).for_each(|c| sum[c] += p[c] * kx * ky);
                }
            }
            let a = (sum[3] + 0.5) as u8;
            if a > 0 {
                (0..3).for_each(|c| o[c] = (sum[c] / sum[3] + 0.5) as u8);
                o[3] = a;
            }
        }
    });
    trim(out, -pad_x, -pad_y)
}

/// Removes the transparent border.
fn trim(s: Surface, x: i32, y: i32) -> (Surface, i32, i32) {
    let b = s.opaque_bounds();
    if b.w == 0 || b.h == 0 {
        return (Surface::blank(1, 1), x, y);
    }
    let clip = [b.x as i64, b.y as i64, (b.x + b.w) as i64, (b.y + b.h) as i64];
    match warp_surface(&s, Affine::IDENTITY, clip) {
        Some((t, tx, ty)) => (t, x + tx, y + ty),
        None => (s, x, y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio_pro3::{TextWarp, apply_text_warp};

    fn bars() -> Surface {
        let mut s = Surface::new(60, 40, Rgba8::transparent());
        for y in 12..28 {
            for x in 4..56 {
                s.set_pixel(x, y, Rgba8::new((x * 4) as u8, (y * 6) as u8, 90, 255));
            }
        }
        s
    }

    #[test]
    fn the_curves_agree_with_the_text_tool() {
        let s = bars();
        for (kind, base) in [
            (WarpKind::Arc, TextWarp::Arc),
            (WarpKind::Wave, TextWarp::Wave),
            (WarpKind::Flag, TextWarp::Flag),
            (WarpKind::Bulge, TextWarp::Bulge),
        ] {
            let reference = apply_text_warp(&s, base, 60);
            let (own, dx, dy) = bend(&s, &Warp { kind, bend: 60.0, ..Default::default() });
            let mut compared = 0;
            for y in 0..40i32 {
                for x in 0..60i32 {
                    let (a, b) = (reference.get_pixel(x as u32, y as u32), own.get_pixel((x - dx).max(0) as u32, (y - dy).max(0) as u32));
                    if a.a == 255 && b.a == 255 && x >= dx && y >= dy {
                        assert!(a.r.abs_diff(b.r) <= 3 && a.g.abs_diff(b.g) <= 3, "{kind:?} {x} {y}: {a:?} {b:?}");
                        compared += 1;
                    }
                }
            }
            assert!(compared > 500, "{kind:?}: {compared}");
        }
    }

    #[test]
    fn no_warp_keeps_the_pixels_and_a_distortion_makes_one_side_larger() {
        let s = bars();
        assert_eq!(bend(&s, &Warp::default()).0.data, s.data);
        assert_eq!(bend(&s, &Warp { kind: WarpKind::Arc, ..Default::default() }).0.data, s.data);
        let (r, dx, _) = bend(&s, &Warp { horizontal: 100.0, ..Default::default() });
        let height = |x: i32| (0..r.h).filter(|y| r.get_pixel((x - dx) as u32, *y).a > 127).count();
        assert!(height(54) > height(6) + 8, "{} {}", height(54), height(6));
        // An empty layer stays empty.
        let empty = bend(&Surface::blank(5, 5), &Warp { kind: WarpKind::Wave, bend: -100.0, horizontal: 50.0, vertical: -50.0 });
        assert!(empty.0.data.iter().all(|v| *v == 0));
    }
}
