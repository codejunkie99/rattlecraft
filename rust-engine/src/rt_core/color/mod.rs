// AUTO-GENERATED from crates/color (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Color formats, pixel conversions, and all 34 Photoshop + Paint.NET blend modes (L0).
/// Pure integer fixed-point math (`0..=255` channels) for deterministic verification.

use crate::rt_core::geom::{clamp_i32, clamp_u32};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    Rgb,
    Gray,
    Cmyk,
    Lab,
    Indexed,
    Bitmap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitDepth {
    U8,
    U16,
    F16,
    F32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelFormat {
    pub mode: ColorMode,
    pub depth: BitDepth,
    pub has_alpha: bool,
}

impl PixelFormat {
    pub fn rgba8() -> PixelFormat {
        PixelFormat {
            mode: ColorMode::Rgb,
            depth: BitDepth::U8,
            has_alpha: true,
        }
    }

    pub fn channels(self) -> u32 {
        let base: u32 = match self.mode {
            ColorMode::Rgb => 3,
            ColorMode::Gray => 1,
            ColorMode::Cmyk => 4,
            ColorMode::Lab => 3,
            ColorMode::Indexed => 1,
            ColorMode::Bitmap => 1,
        };
        if self.has_alpha { base + 1 } else { base }
    }

    pub fn bytes_per_sample(self) -> u32 {
        match self.depth {
            BitDepth::U8 => 1,
            BitDepth::U16 => 2,
            BitDepth::F16 => 2,
            BitDepth::F32 => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    pub fn new(r: u8, g: u8, b: u8, a: u8) -> Rgba8 {
        Rgba8 { r, g, b, a }
    }

    pub fn transparent() -> Rgba8 {
        Rgba8 { r: 0, g: 0, b: 0, a: 0 }
    }

    pub fn white() -> Rgba8 {
        Rgba8 { r: 255, g: 255, b: 255, a: 255 }
    }

    pub fn black() -> Rgba8 {
        Rgba8 { r: 0, g: 0, b: 0, a: 255 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hsl {
    /// Hue in `0..=359` degrees.
    pub h: u16,
    /// Saturation in `0..=1000` (0.0% .. 100.0%).
    pub s: u16,
    /// Lightness in `0..=1000` (0.0% .. 100.0%).
    pub l: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cmyk8 {
    pub c: u8,
    pub m: u8,
    pub y: u8,
    pub k: u8,
}

/// All 27 Photoshop blend modes + PassThrough + 6 Paint.NET modes = 34 modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMode {
    PassThrough,
    Normal,
    Dissolve,
    Darken,
    Multiply,
    ColorBurn,
    LinearBurn,
    DarkerColor,
    Lighten,
    Screen,
    ColorDodge,
    LinearDodge,
    LighterColor,
    Overlay,
    SoftLight,
    HardLight,
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    Difference,
    Exclusion,
    Subtract,
    Divide,
    Hue,
    Saturation,
    Color,
    Luminosity,
    Reflect,
    Glow,
    Negation,
    Xor,
    PaintNetColorBurn,
    PaintNetColorDodge,
}

impl BlendMode {
    pub fn to_u8(self) -> u8 {
        match self {
            BlendMode::PassThrough => 0,
            BlendMode::Normal => 1,
            BlendMode::Dissolve => 2,
            BlendMode::Darken => 3,
            BlendMode::Multiply => 4,
            BlendMode::ColorBurn => 5,
            BlendMode::LinearBurn => 6,
            BlendMode::DarkerColor => 7,
            BlendMode::Lighten => 8,
            BlendMode::Screen => 9,
            BlendMode::ColorDodge => 10,
            BlendMode::LinearDodge => 11,
            BlendMode::LighterColor => 12,
            BlendMode::Overlay => 13,
            BlendMode::SoftLight => 14,
            BlendMode::HardLight => 15,
            BlendMode::VividLight => 16,
            BlendMode::LinearLight => 17,
            BlendMode::PinLight => 18,
            BlendMode::HardMix => 19,
            BlendMode::Difference => 20,
            BlendMode::Exclusion => 21,
            BlendMode::Subtract => 22,
            BlendMode::Divide => 23,
            BlendMode::Hue => 24,
            BlendMode::Saturation => 25,
            BlendMode::Color => 26,
            BlendMode::Luminosity => 27,
            BlendMode::Reflect => 28,
            BlendMode::Glow => 29,
            BlendMode::Negation => 30,
            BlendMode::Xor => 31,
            BlendMode::PaintNetColorBurn => 32,
            BlendMode::PaintNetColorDodge => 33,
        }
    }

    pub fn from_u8(v: u8) -> BlendMode {
        match v {
            0 => BlendMode::PassThrough,
            1 => BlendMode::Normal,
            2 => BlendMode::Dissolve,
            3 => BlendMode::Darken,
            4 => BlendMode::Multiply,
            5 => BlendMode::ColorBurn,
            6 => BlendMode::LinearBurn,
            7 => BlendMode::DarkerColor,
            8 => BlendMode::Lighten,
            9 => BlendMode::Screen,
            10 => BlendMode::ColorDodge,
            11 => BlendMode::LinearDodge,
            12 => BlendMode::LighterColor,
            13 => BlendMode::Overlay,
            14 => BlendMode::SoftLight,
            15 => BlendMode::HardLight,
            16 => BlendMode::VividLight,
            17 => BlendMode::LinearLight,
            18 => BlendMode::PinLight,
            19 => BlendMode::HardMix,
            20 => BlendMode::Difference,
            21 => BlendMode::Exclusion,
            22 => BlendMode::Subtract,
            23 => BlendMode::Divide,
            24 => BlendMode::Hue,
            25 => BlendMode::Saturation,
            26 => BlendMode::Color,
            27 => BlendMode::Luminosity,
            28 => BlendMode::Reflect,
            29 => BlendMode::Glow,
            30 => BlendMode::Negation,
            31 => BlendMode::Xor,
            32 => BlendMode::PaintNetColorBurn,
            33 => BlendMode::PaintNetColorDodge,
            _ => BlendMode::Normal,
        }
    }
}

pub fn clamp_u8_i32(v: i32) -> u8
{
    clamp_i32(v, 0, 255) as u8
}

pub fn clamp_u8_u32(v: u32) -> u8
{
    if v > 255 { 255 } else { v as u8 }
}

/// Exact Rec. 601 integer luminance (`0..=255`).
pub fn luma_u8(r: u8, g: u8, b: u8) -> u8
{
    let num: u32 = 77u32 * (r as u32) + 150u32 * (g as u32) + 29u32 * (b as u32);
    ((num + 128u32) / 256u32) as u8
}

/// Porter-Duff src-over channel blend (`0..=255`).
pub fn lerp_u8(dst: u8, src: u8, alpha: u8) -> u8
{
    let s: u32 = src as u32;
    let d: u32 = dst as u32;
    let a: u32 = alpha as u32;
    ((s * a + d * (255u32 - a) + 127u32) / 255u32) as u8
}

/// Color burn separable kernel (`dst` backdrop, `src` source).
fn ch_color_burn(d: u32, s: u32) -> u32 {
    if d == 255 {
        255
    } else if s == 0 {
        0
    } else {
        let inv = ((255u32 - d) * 255u32) / s;
        if inv >= 255 { 0 } else { 255 - inv }
    }
}

/// Color dodge separable kernel (`dst` backdrop, `src` source).
fn ch_color_dodge(d: u32, s: u32) -> u32 {
    if d == 0 {
        0
    } else if s == 255 {
        255
    } else {
        let v = (d * 255u32) / (255u32 - s);
        if v > 255 { 255 } else { v }
    }
}

/// Soft light (W3C / ISO 32000-2 integer approximation).
fn ch_soft_light(d: u32, s: u32) -> u32 {
    if s <= 127 {
        let term = ((255u32 - 2u32 * s) * d * (255u32 - d) + 32512u32) / 65025u32;
        if d > term { d - term } else { 0 }
    } else {
        // The curve D(d) of the W3C formula in steps of 1/255 level. The order of the terms is
        // important: the sum is made before the subtraction, so no value goes below zero.
        let dd = if d * 4 <= 255 {
            d * (16u32 * d * d + 260100u32 - 3060u32 * d) / 255u32
        } else {
            crate::rt_core::geom::isqrt_u64((d as u64) * 16581375u64) as u32
        };
        let base = d * 255u32;
        let delta = if dd > base { dd - base } else { 0 };
        let v = d + ((2u32 * s - 255u32) * delta + 32512u32) / 65025u32;
        if v > 255 { 255 } else { v }
    }
}

/// Separable per-channel blend formula (`0..=255`).
pub fn blend_channel(mode: BlendMode, dst: u8, src: u8) -> u8
{
    let d: u32 = dst as u32;
    let s: u32 = src as u32;
    let res: u32 = match mode {
        BlendMode::PassThrough => s,
        BlendMode::Normal => s,
        BlendMode::Dissolve => s,
        BlendMode::Darken => if d < s { d } else { s },
        BlendMode::Multiply => (d * s + 127u32) / 255u32,
        BlendMode::ColorBurn => ch_color_burn(d, s),
        BlendMode::LinearBurn => if d + s > 255 { d + s - 255 } else { 0 },
        BlendMode::Lighten => if d > s { d } else { s },
        BlendMode::Screen => 255u32 - ((255u32 - d) * (255u32 - s) + 127u32) / 255u32,
        BlendMode::ColorDodge => ch_color_dodge(d, s),
        BlendMode::LinearDodge => if d + s > 255 { 255 } else { d + s },
        BlendMode::Overlay => {
            if d <= 127 {
                (2u32 * d * s + 127u32) / 255u32
            } else {
                255u32 - (2u32 * (255u32 - d) * (255u32 - s) + 127u32) / 255u32
            }
        }
        BlendMode::SoftLight => ch_soft_light(d, s),
        BlendMode::HardLight => {
            if s <= 127 {
                (2u32 * d * s + 127u32) / 255u32
            } else {
                255u32 - (2u32 * (255u32 - d) * (255u32 - s) + 127u32) / 255u32
            }
        }
        BlendMode::VividLight => {
            if s <= 127 {
                ch_color_burn(d, 2u32 * s)
            } else {
                ch_color_dodge(d, 2u32 * (s - 128u32))
            }
        }
        BlendMode::LinearLight => {
            let v: i32 = (d as i32) + 2i32 * (s as i32) - 255i32;
            clamp_i32(v, 0, 255) as u32
        }
        BlendMode::PinLight => {
            if s <= 127 {
                let hi = 2u32 * s;
                if d < hi { d } else { hi }
            } else {
                let lo = 2u32 * (s - 128u32);
                if d > lo { d } else { lo }
            }
        }
        BlendMode::HardMix => if d + s >= 255 { 255 } else { 0 },
        BlendMode::Difference => if d >= s { d - s } else { s - d },
        BlendMode::Exclusion => d + s - (2u32 * d * s + 127u32) / 255u32,
        BlendMode::Subtract => if d > s { d - s } else { 0 },
        BlendMode::Divide => {
            if s == 0 {
                if d == 0 { 0 } else { 255 }
            } else {
                let v = (d * 255u32) / s;
                if v > 255 { 255 } else { v }
            }
        }
        BlendMode::Reflect => {
            if s == 255 {
                255
            } else {
                let v = (d * d) / (255u32 - s);
                if v > 255 { 255 } else { v }
            }
        }
        BlendMode::Glow => {
            if d == 255 {
                255
            } else {
                let v = (s * s) / (255u32 - d);
                if v > 255 { 255 } else { v }
            }
        }
        BlendMode::Negation => {
            let diff = if d >= s { d - s } else { s - d };
            255u32 - diff
        }
        BlendMode::Xor => d ^ s,
        BlendMode::PaintNetColorBurn => {
            if s == 0 {
                0
            } else {
                let inv = ((255u32 - d) * 255u32) / s;
                if inv >= 255 { 0 } else { 255 - inv }
            }
        }
        BlendMode::PaintNetColorDodge => {
            if s == 255 {
                255
            } else {
                let v = (d * 255u32) / (255u32 - s);
                if v > 255 { 255 } else { v }
            }
        }
        _ => s,
    };
    clamp_u8_u32(res)
}

/// Deterministic coordinate hash for Dissolve blend mode and procedural noise.
pub fn coord_hash_u8(x: u32, y: u32, seed: u32) -> u8 {
    let mut h: u32 = x.wrapping_mul(374761393u32)
        .wrapping_add(y.wrapping_mul(668265263u32))
        .wrapping_add(seed.wrapping_mul(1442695041u32));
    h = (h ^ (h >> 13)).wrapping_mul(1274126177u32);
    h = h ^ (h >> 16);
    (h & 255u32) as u8
}

/// Non-separable HSL helpers for Hue / Saturation / Color / Luminosity blend modes.
pub fn set_luma(r: i32, g: i32, b: i32, target_l: i32) -> (u8, u8, u8) {
    let cur = (77 * r + 150 * g + 29 * b + 128) / 256;
    let d = target_l - cur;
    let mut nr = r + d;
    let mut ng = g + d;
    let mut nb = b + d;
    let mn = if nr < ng { if nr < nb { nr } else { nb } } else { if ng < nb { ng } else { nb } };
    let mx = if nr > ng { if nr > nb { nr } else { nb } } else { if ng > nb { ng } else { nb } };
    if mn < 0 && target_l > mn {
        let den = target_l - mn;
        nr = target_l + ((nr - target_l) * target_l) / den;
        ng = target_l + ((ng - target_l) * target_l) / den;
        nb = target_l + ((nb - target_l) * target_l) / den;
    }
    if mx > 255 && mx > target_l {
        let den = mx - target_l;
        let span = 255 - target_l;
        nr = target_l + ((nr - target_l) * span) / den;
        ng = target_l + ((ng - target_l) * span) / den;
        nb = target_l + ((nb - target_l) * span) / den;
    }
    (clamp_u8_i32(nr), clamp_u8_i32(ng), clamp_u8_i32(nb))
}

fn sat_i32(r: i32, g: i32, b: i32) -> i32 {
    let mn = if r < g { if r < b { r } else { b } } else { if g < b { g } else { b } };
    let mx = if r > g { if r > b { r } else { b } } else { if g > b { g } else { b } };
    mx - mn
}

pub fn set_sat(r: i32, g: i32, b: i32, s: i32) -> (i32, i32, i32) {
    let mn = if r < g { if r < b { r } else { b } } else { if g < b { g } else { b } };
    let mx = if r > g { if r > b { r } else { b } } else { if g > b { g } else { b } };
    if mx == mn {
        return (0, 0, 0);
    }
    let span = mx - mn;
    let sr = ((r - mn) * s) / span;
    let sg = ((g - mn) * s) / span;
    let sb = ((b - mn) * s) / span;
    (sr, sg, sb)
}

/// Full non-separable + separable RGB blend function (`0..=255`).
pub fn blend_rgb(mode: BlendMode, dst: Rgba8, src: Rgba8) -> (u8, u8, u8) {
    match mode {
        BlendMode::DarkerColor => {
            let dl = luma_u8(dst.r, dst.g, dst.b);
            let sl = luma_u8(src.r, src.g, src.b);
            if sl < dl { (src.r, src.g, src.b) } else { (dst.r, dst.g, dst.b) }
        }
        BlendMode::LighterColor => {
            let dl = luma_u8(dst.r, dst.g, dst.b);
            let sl = luma_u8(src.r, src.g, src.b);
            if sl > dl { (src.r, src.g, src.b) } else { (dst.r, dst.g, dst.b) }
        }
        BlendMode::Hue => {
            let ds = sat_i32(dst.r as i32, dst.g as i32, dst.b as i32);
            let dl = luma_u8(dst.r, dst.g, dst.b) as i32;
            let (nr, ng, nb) = set_sat(src.r as i32, src.g as i32, src.b as i32, ds);
            set_luma(nr, ng, nb, dl)
        }
        BlendMode::Saturation => {
            let ss = sat_i32(src.r as i32, src.g as i32, src.b as i32);
            let dl = luma_u8(dst.r, dst.g, dst.b) as i32;
            let (nr, ng, nb) = set_sat(dst.r as i32, dst.g as i32, dst.b as i32, ss);
            set_luma(nr, ng, nb, dl)
        }
        BlendMode::Color => {
            let dl = luma_u8(dst.r, dst.g, dst.b) as i32;
            set_luma(src.r as i32, src.g as i32, src.b as i32, dl)
        }
        BlendMode::Luminosity => {
            let sl = luma_u8(src.r, src.g, src.b) as i32;
            set_luma(dst.r as i32, dst.g as i32, dst.b as i32, sl)
        }
        _ => (
            blend_channel(mode, dst.r, src.r),
            blend_channel(mode, dst.g, src.g),
            blend_channel(mode, dst.b, src.b),
        ),
    }
}

/// Full Porter-Duff + W3C alpha compositing of `src` over `dst` with `opacity` (`0..=255`).
pub fn blend_rgba8(mode: BlendMode, dst: Rgba8, src: Rgba8, opacity: u8, x: u32, y: u32) -> Rgba8 {
    let eff_sa: u32 = ((src.a as u32) * (opacity as u32) + 127u32) / 255u32;
    if eff_sa == 0 {
        return dst;
    }
    match mode {
        BlendMode::Dissolve => {
            let thr = coord_hash_u8(x, y, 7919u32) as u32;
            if thr >= eff_sa {
                return dst;
            }
            return Rgba8 { r: src.r, g: src.g, b: src.b, a: 255 };
        }
        _ => {}
    }
    if dst.a == 0 {
        return Rgba8 { r: src.r, g: src.g, b: src.b, a: eff_sa as u8 };
    }
    let da: u32 = dst.a as u32;
    let out_a: u32 = eff_sa + ((da * (255u32 - eff_sa) + 127u32) / 255u32);
    if out_a == 0 {
        return Rgba8::transparent();
    }
    let (br, bg, bb) = blend_rgb(mode, dst, src);
    // W3C non-premultiplied composite:
    // cr = (1 - da) * sa * cs + (1 - sa) * da * cd + sa * da * B(cd, cs)
    let w_src = (eff_sa * (255u32 - da)) / 255u32;
    let w_dst = (da * (255u32 - eff_sa)) / 255u32;
    let w_bld = (eff_sa * da) / 255u32;
    let w_sum = w_src + w_dst + w_bld;
    if w_sum == 0 {
        return Rgba8 { r: src.r, g: src.g, b: src.b, a: out_a as u8 };
    }
    let r = (w_src * (src.r as u32) + w_dst * (dst.r as u32) + w_bld * (br as u32) + w_sum / 2) / w_sum;
    let g = (w_src * (src.g as u32) + w_dst * (dst.g as u32) + w_bld * (bg as u32) + w_sum / 2) / w_sum;
    let b = (w_src * (src.b as u32) + w_dst * (dst.b as u32) + w_bld * (bb as u32) + w_sum / 2) / w_sum;
    Rgba8 {
        r: clamp_u8_u32(r),
        g: clamp_u8_u32(g),
        b: clamp_u8_u32(b),
        a: clamp_u8_u32(out_a),
    }
}

/// Converts RGB8 -> integer HSL (`h: 0..=359`, `s: 0..=1000`, `l: 0..=1000`).
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> Hsl {
    let ri = r as i32;
    let gi = g as i32;
    let bi = b as i32;
    let mx = if ri > gi { if ri > bi { ri } else { bi } } else { if gi > bi { gi } else { bi } };
    let mn = if ri < gi { if ri < bi { ri } else { bi } } else { if gi < bi { gi } else { bi } };
    let delta = mx - mn;
    let l = (((mx + mn) * 1000) / 510) as u16;
    if delta == 0 {
        return Hsl { h: 0, s: 0, l };
    }
    let denom = if l <= 500 { mx + mn } else { 510 - mx - mn };
    let s = if denom == 0 {
        0
    } else {
        clamp_u32(((delta * 1000) / denom) as u32, 0, 1000) as u16
    };
    let h_raw: i32 = if mx == ri {
        60 * (gi - bi) / delta
    } else if mx == gi {
        120 + 60 * (bi - ri) / delta
    } else {
        240 + 60 * (ri - gi) / delta
    };
    let h = if h_raw < 0 { h_raw + 360 } else { h_raw % 360 };
    Hsl { h: h as u16, s, l }
}

fn hue_to_rgb_1000(p: i32, q: i32, t_in: i32) -> i32 {
    let mut t = t_in;
    if t < 0 {
        t += 1000;
    }
    if t > 1000 {
        t -= 1000;
    }
    if t < 167 {
        p + ((q - p) * 6 * t) / 1000
    } else if t < 500 {
        q
    } else if t < 667 {
        p + ((q - p) * (667 - t) * 6) / 1000
    } else {
        p
    }
}

/// Converts integer HSL (`h: 0..=359`, `s: 0..=1000`, `l: 0..=1000`) -> RGB8.
pub fn hsl_to_rgb(hsl: Hsl) -> (u8, u8, u8) {
    let s = clamp_u32(hsl.s as u32, 0, 1000) as i32;
    let l = clamp_u32(hsl.l as u32, 0, 1000) as i32;
    if s == 0 {
        let v = clamp_u8_i32((l * 255 + 500) / 1000);
        return (v, v, v);
    }
    let q = if l < 500 {
        (l * (1000 + s)) / 1000
    } else {
        l + s - (l * s) / 1000
    };
    let p = 2 * l - q;
    let hk = ((hsl.h as i32 % 360) * 1000) / 360;
    let r = (hue_to_rgb_1000(p, q, hk + 333) * 255 + 500) / 1000;
    let g = (hue_to_rgb_1000(p, q, hk) * 255 + 500) / 1000;
    let b = (hue_to_rgb_1000(p, q, hk - 333) * 255 + 500) / 1000;
    (clamp_u8_i32(r), clamp_u8_i32(g), clamp_u8_i32(b))
}

/// Converts RGB8 -> CMYK8 (naive GCR mathematical conversion, pure integer).
pub fn rgb_to_cmyk(r: u8, g: u8, b: u8) -> Cmyk8 {
    let mx = if r > g { if r > b { r } else { b } } else { if g > b { g } else { b } };
    if mx == 0 {
        return Cmyk8 { c: 0, m: 0, y: 0, k: 255 };
    }
    let k = 255u32 - (mx as u32);
    let m = mx as u32;
    Cmyk8 {
        c: (((m - (r as u32)) * 255u32) / m) as u8,
        m: (((m - (g as u32)) * 255u32) / m) as u8,
        y: (((m - (b as u32)) * 255u32) / m) as u8,
        k: k as u8,
    }
}

/// Converts CMYK8 -> RGB8 (pure integer).
pub fn cmyk_to_rgb(c: Cmyk8) -> (u8, u8, u8) {
    let ik = 255u32 - (c.k as u32);
    let r = ((255u32 - (c.c as u32)) * ik + 127u32) / 255u32;
    let g = ((255u32 - (c.m as u32)) * ik + 127u32) / 255u32;
    let b = ((255u32 - (c.y as u32)) * ik + 127u32) / 255u32;
    (clamp_u8_u32(r), clamp_u8_u32(g), clamp_u8_u32(b))
}
