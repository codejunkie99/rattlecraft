//! Blend modes and color mixing in floating point.
//!
//! The formulas are those of `rt_core::color` for bytes, so a tool that paints with a blend
//! mode gives the same color as a layer with this mode, without the rounding steps.

use crate::rt_core::color::{BlendMode, coord_hash_u8};

use super::canvas::{CLEAR, Px, to_byte};

pub type Rgb = [f32; 3];

/// Seed of the Dissolve pattern in the layer compositor.
const DISSOLVE_SEED: u32 = 7919;

/// Rec. 601 luma with the weights of the engine.
pub fn luma(c: Rgb) -> f32 {
    (77.0 * c[0] + 150.0 * c[1] + 29.0 * c[2]) / 256.0
}

pub fn rgb(p: Px) -> Rgb {
    [p[0], p[1], p[2]]
}

/// Mixes two straight-alpha pixels. The color of each pixel has the weight of its alpha.
pub fn lerp(a: Px, b: Px, t: f32) -> Px {
    if t <= 0.0 || a == b {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    if a[3] == b[3] {
        return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3]];
    }
    let (wa, wb) = (a[3] * (1.0 - t), b[3] * t);
    let sum = wa + wb;
    if sum <= 0.0 {
        return CLEAR;
    }
    let c = |i: usize| (a[i] * wa + b[i] * wb) / sum;
    [c(0), c(1), c(2), sum]
}

/// Mixes only the color. The alpha of `a` stays.
pub fn lerp_rgb(a: Px, b: Rgb, t: f32) -> Px {
    if t >= 1.0 {
        return [b[0], b[1], b[2], a[3]];
    }
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3]]
}

/// Paints `src` with the weight `cover` over `dst`. With `lock_alpha` the alpha of `dst` stays.
/// The position selects the pattern of the Dissolve mode.
pub fn over(mode: BlendMode, dst: Px, src: Px, cover: f32, lock_alpha: bool, x: i32, y: i32) -> Px {
    let sa = (src[3] * cover).clamp(0.0, 1.0);
    if sa <= 0.0 || (lock_alpha && dst[3] <= 0.0) {
        return dst;
    }
    if mode == BlendMode::Dissolve {
        if coord_hash_u8(x as u32, y as u32, DISSOLVE_SEED) >= to_byte(sa) {
            return dst;
        }
        return [src[0], src[1], src[2], if lock_alpha { dst[3] } else { 1.0 }];
    }
    let da = dst[3];
    if da <= 0.0 {
        return [src[0], src[1], src[2], sa];
    }
    let b = blend(mode, rgb(dst), rgb(src));
    if lock_alpha || da >= 1.0 {
        return lerp_rgb(dst, b, sa);
    }
    let out = sa + da * (1.0 - sa);
    let (ws, wd, wb) = (sa * (1.0 - da), da * (1.0 - sa), sa * da);
    let c = |i: usize| (ws * src[i] + wd * dst[i] + wb * b[i]) / out;
    [c(0), c(1), c(2), out]
}

/// The blend function of a mode for two opaque colors.
pub fn blend(mode: BlendMode, d: Rgb, s: Rgb) -> Rgb {
    match mode {
        BlendMode::Normal | BlendMode::PassThrough | BlendMode::Dissolve => s,
        BlendMode::DarkerColor => {
            if luma(s) < luma(d) {
                s
            } else {
                d
            }
        }
        BlendMode::LighterColor => {
            if luma(s) > luma(d) {
                s
            } else {
                d
            }
        }
        BlendMode::Hue => set_luma(set_sat(s, sat(d)), luma(d)),
        BlendMode::Saturation => set_luma(set_sat(d, sat(s)), luma(d)),
        BlendMode::Color => set_luma(s, luma(d)),
        BlendMode::Luminosity => set_luma(d, luma(s)),
        _ => [channel(mode, d[0], s[0]), channel(mode, d[1], s[1]), channel(mode, d[2], s[2])],
    }
}

fn burn(d: f32, s: f32) -> f32 {
    if d >= 1.0 {
        1.0
    } else if s <= 0.0 {
        0.0
    } else {
        1.0 - ((1.0 - d) / s).min(1.0)
    }
}

fn dodge(d: f32, s: f32) -> f32 {
    if d <= 0.0 {
        0.0
    } else if s >= 1.0 {
        1.0
    } else {
        (d / (1.0 - s)).min(1.0)
    }
}

fn channel(mode: BlendMode, d: f32, s: f32) -> f32 {
    use BlendMode::*;
    // These modes also have a meaning for the bright values of a 32-bit document.
    match mode {
        Darken => return d.min(s),
        Lighten => return d.max(s),
        Multiply => return d * s,
        LinearDodge => return if d <= 1.0 && s <= 1.0 { (d + s).min(1.0) } else { d + s },
        Difference => return (d - s).abs(),
        Subtract => return (d - s).max(0.0),
        _ => {}
    }
    let (d, s) = (d.clamp(0.0, 1.0), s.clamp(0.0, 1.0));
    let hard = |a: f32, b: f32| if a <= 0.5 { 2.0 * a * b } else { 1.0 - 2.0 * (1.0 - a) * (1.0 - b) };
    match mode {
        ColorBurn => burn(d, s),
        LinearBurn => (d + s - 1.0).max(0.0),
        Screen => 1.0 - (1.0 - d) * (1.0 - s),
        ColorDodge => dodge(d, s),
        Overlay => hard(d, s),
        HardLight => hard(s, d),
        SoftLight => {
            if s <= 0.5 {
                d - (1.0 - 2.0 * s) * d * (1.0 - d)
            } else {
                let g = if d <= 0.25 { ((16.0 * d - 12.0) * d + 4.0) * d } else { d.sqrt() };
                d + (2.0 * s - 1.0) * (g - d)
            }
        }
        VividLight => {
            if s <= 0.5 {
                burn(d, 2.0 * s)
            } else {
                dodge(d, 2.0 * s - 1.0)
            }
        }
        LinearLight => (d + 2.0 * s - 1.0).clamp(0.0, 1.0),
        PinLight => {
            if s <= 0.5 {
                d.min(2.0 * s)
            } else {
                d.max(2.0 * s - 1.0)
            }
        }
        // Half a byte step, so that two bytes with the sum 255 always give white.
        HardMix => {
            if d + s > 1.0 - 0.5 / 255.0 {
                1.0
            } else {
                0.0
            }
        }
        Exclusion => d + s - 2.0 * d * s,
        Divide => {
            if s <= 0.0 {
                if d <= 0.0 { 0.0 } else { 1.0 }
            } else {
                (d / s).min(1.0)
            }
        }
        Reflect => {
            if s >= 1.0 {
                1.0
            } else {
                (d * d / (1.0 - s)).min(1.0)
            }
        }
        Glow => {
            if d >= 1.0 {
                1.0
            } else {
                (s * s / (1.0 - d)).min(1.0)
            }
        }
        Negation => 1.0 - (d - s).abs(),
        Xor => (to_byte(d) ^ to_byte(s)) as f32 / 255.0,
        PaintNetColorBurn => {
            if s <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - d) / s).min(1.0)
            }
        }
        PaintNetColorDodge => {
            if s >= 1.0 {
                1.0
            } else {
                (d / (1.0 - s)).min(1.0)
            }
        }
        _ => s,
    }
}

pub fn sat(c: Rgb) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

/// The color with the saturation `s` and the lowest channel at zero.
pub fn set_sat(c: Rgb, s: f32) -> Rgb {
    let lo = c[0].min(c[1]).min(c[2]);
    let span = sat(c);
    if span <= 1e-7 { [0.0; 3] } else { c.map(|v| (v - lo) * s / span) }
}

/// Moves the color to the luma `target`, and reduces its saturation if it leaves the range.
pub fn set_luma(c: Rgb, target: f32) -> Rgb {
    let shift = target - luma(c);
    let mut c = c.map(|v| v + shift);
    let lo = c[0].min(c[1]).min(c[2]);
    let hi = c[0].max(c[1]).max(c[2]);
    if lo < 0.0 && target > lo {
        c = c.map(|v| target + (v - target) * target.max(0.0) / (target - lo));
    }
    let top = target.max(1.0);
    if hi > top && hi > target {
        c = c.map(|v| target + (v - target) * (top - target) / (hi - target));
    }
    c.map(|v| v.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::{Rgba8, blend_rgb, blend_rgba8};
    use crate::studio5::blend::BLEND_MODES;
    use crate::studio5::retouch::canvas::BYTE;

    fn colors() -> impl Iterator<Item = (Rgba8, Rgba8)> {
        let h = |i: u32, k: u32| coord_hash_u8(i, k, 5);
        (0..4000).map(move |i| {
            let edge = |v: u8, k: u32| match h(i, k + 20) {
                0..20 => 0,
                20..40 => 255,
                _ => v,
            };
            (
                Rgba8::new(edge(h(i, 1), 1), edge(h(i, 2), 2), edge(h(i, 3), 3), 255),
                Rgba8::new(edge(h(i, 4), 4), edge(h(i, 5), 5), edge(h(i, 6), 6), 255),
            )
        })
    }

    fn px(c: Rgba8) -> Px {
        [BYTE[c.r as usize], BYTE[c.g as usize], BYTE[c.b as usize], BYTE[c.a as usize]]
    }

    #[test]
    fn all_modes_agree_with_the_byte_formulas() {
        for (mode, name, _) in BLEND_MODES {
            // The byte formulas round down and use 128 as the center of these two modes.
            let limit = match mode {
                BlendMode::PinLight => 3,
                BlendMode::VividLight => 5,
                BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity => 6,
                _ => 2,
            };
            let mut worst = 0;
            for (d, s) in colors() {
                // Dodge multiplies the half step of the center by up to 255.
                if *mode == BlendMode::VividLight && [s.r, s.g, s.b].iter().any(|v| *v < 40 || *v > 215) {
                    continue;
                }
                if matches!(mode, BlendMode::DarkerColor | BlendMode::LighterColor) && (luma(rgb(px(d))) - luma(rgb(px(s)))).abs() < 0.005 {
                    continue;
                }
                let a = blend(*mode, rgb(px(d)), rgb(px(s))).map(to_byte);
                let (r, g, b) = blend_rgb(*mode, d, s);
                for (x, y) in a.iter().zip([r, g, b]) {
                    worst = worst.max((*x as i32 - y as i32).abs());
                }
            }
            assert!(worst <= limit, "{name}: {worst}");
        }
    }

    #[test]
    fn painting_agrees_with_the_layer_blend_function() {
        for mode in [BlendMode::Normal, BlendMode::Multiply, BlendMode::Screen, BlendMode::Dissolve] {
            for (i, (mut d, mut s)) in colors().enumerate() {
                let i = i as u32;
                (d.a, s.a) = (coord_hash_u8(i, 7, 9), coord_hash_u8(i, 8, 9));
                let opacity = coord_hash_u8(i, 9, 9);
                let want = blend_rgba8(mode, d, s, opacity, i, 3);
                let got = over(mode, px(d), px(s), BYTE[opacity as usize], false, i as i32, 3).map(to_byte);
                assert!((got[3] as i32 - want.a as i32).abs() <= 1, "{mode:?} {got:?} {want:?}");
                // Low alpha values have a large rounding error in the byte formula.
                if want.a > 60 {
                    for (a, b) in got.iter().zip([want.r, want.g, want.b]) {
                        assert!((*a as i32 - b as i32).abs() <= 6, "{mode:?} {d:?} {s:?} {opacity}: {got:?} {want:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn paint_with_the_same_color_changes_nothing() {
        for i in 0..=255 {
            let c = [BYTE[i], BYTE[255 - i], 0.3, 1.0];
            for cover in [0.0, 0.1, 0.37, 0.9, 1.0] {
                assert_eq!(over(BlendMode::Normal, c, c, cover, false, 0, 0), c);
                assert_eq!(lerp(c, c, cover), c);
            }
        }
    }

    #[test]
    fn locked_alpha_keeps_the_alpha_and_transparent_pixels() {
        let red = [1.0, 0.0, 0.0, 1.0];
        assert_eq!(over(BlendMode::Normal, CLEAR, red, 1.0, true, 0, 0), CLEAR);
        assert_eq!(over(BlendMode::Normal, [0.0, 0.0, 1.0, 0.25], red, 0.5, true, 0, 0), [0.5, 0.0, 0.5, 0.25]);
        assert_eq!(over(BlendMode::Normal, CLEAR, red, 0.5, false, 0, 0), [1.0, 0.0, 0.0, 0.5]);
    }

    #[test]
    fn mixing_two_pixels_uses_their_alpha() {
        let m = lerp([1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 0.0], 0.5);
        assert_eq!(m, [1.0, 0.0, 0.0, 0.5]);
        assert_eq!(lerp(CLEAR, CLEAR, 0.5), CLEAR);
    }

    #[test]
    fn soft_light_has_the_known_values() {
        let f = |d: f32, s: f32| blend(BlendMode::SoftLight, [d; 3], [s; 3])[0];
        assert!((f(0.16, 1.0) - (((16.0 * 0.16 - 12.0) * 0.16 + 4.0) * 0.16)).abs() < 1e-6);
        assert!((f(0.64, 1.0) - 0.8).abs() < 1e-6 && (f(0.5, 0.0) - 0.25).abs() < 1e-6);
        for i in 0..=100 {
            let d = i as f32 / 100.0;
            assert!((f(d, 0.5) - d).abs() < 1e-6 && f(d, 0.9) >= d && f(d, 0.1) <= d);
        }
    }

    #[test]
    fn luma_changes_stay_in_range() {
        for (d, s) in colors() {
            let c = set_luma(rgb(px(s)), luma(rgb(px(d))));
            assert!(c.iter().all(|v| (0.0..=1.000_01).contains(v)), "{c:?}");
            assert!((luma(c) - luma(rgb(px(d)))).abs() < 1e-4);
        }
    }
}
