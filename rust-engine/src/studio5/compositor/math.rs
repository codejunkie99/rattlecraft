//! Blend modes in 32-bit floating point.
//!
//! The formulas are the ones of the W3C "Compositing and Blending Level 1" document and of
//! ISO 32000. Modes that these documents do not define use the published Photoshop
//! formulas. `b` is the backdrop and `s` is the source, both straight (not premultiplied).
//!
//! The functions work on planar rows, so that the compiler can use vector instructions.
//! `Dst` is premultiplied. `Src` is straight, and its alpha is a separate row.

use crate::rt_core::color::BlendMode;

/// Differences below this value come from rounding, not from the document. The formulas for
/// Color Burn, Color Dodge and Hard Mix have a step at the end of the range. Without the
/// tolerance, a rounding error in the last bit selects the wrong side of the step.
const EPS: f32 = 2e-6;

/// Destination rows: premultiplied color and alpha.
pub struct Dst<'a> {
    pub r: &'a mut [f32],
    pub g: &'a mut [f32],
    pub b: &'a mut [f32],
    pub a: &'a mut [f32],
}

/// Source rows: straight color.
#[derive(Clone, Copy)]
pub struct Src<'a> {
    pub r: &'a [f32],
    pub g: &'a [f32],
    pub b: &'a [f32],
}

/// The parameters of one blend operation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mix {
    pub mode: BlendMode,
    /// Fill opacity. Eight modes use it inside the formula. The other modes multiply the
    /// source alpha with it.
    pub fill: f32,
    /// The result keeps the alpha of the backdrop. Adjustment layers use this.
    pub atop: bool,
    /// Linear light with values above 1.
    pub hdr: bool,
}

impl Mix {
    pub fn new(mode: BlendMode, hdr: bool) -> Self {
        Self { mode, fill: 1.0, atop: false, hdr }
    }
}

// `f32::min` and `f32::max` also handle NaN. That costs extra instructions in each loop, and
// the inputs of this module are always finite.
#[inline(always)]
pub fn mn(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

#[inline(always)]
pub fn mx(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// The eight modes for which Fill and Opacity give different results.
pub fn fill_is_special(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::ColorBurn
            | BlendMode::LinearBurn
            | BlendMode::ColorDodge
            | BlendMode::LinearDodge
            | BlendMode::VividLight
            | BlendMode::LinearLight
            | BlendMode::HardMix
            | BlendMode::Difference
    )
}

#[inline(always)]
fn color_burn(b: f32, s: f32) -> f32 {
    let v = 1.0 - mn(1.0, (1.0 - b) / s);
    let v = if s <= 0.0 { 0.0 } else { v };
    if 1.0 - b <= EPS { 1.0 } else { v }
}

#[inline(always)]
fn color_dodge(b: f32, s: f32) -> f32 {
    let v = mn(1.0, b / (1.0 - s));
    let v = if s >= 1.0 { 1.0 } else { v };
    if b <= EPS { 0.0 } else { v }
}

#[inline(always)]
fn hard_light(b: f32, s: f32) -> f32 {
    let t = 2.0 * s;
    let screen = b + (t - 1.0) - b * (t - 1.0);
    if s <= 0.5 { b * t } else { screen }
}

#[inline(always)]
fn soft_light(b: f32, s: f32) -> f32 {
    let b = mx(b, 0.0);
    let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
    let low = b - (1.0 - 2.0 * s) * b * (1.0 - b);
    let high = b + (2.0 * s - 1.0) * (d - b);
    if s <= 0.5 { low } else { high }
}

#[inline(always)]
fn vivid_light(b: f32, s: f32) -> f32 {
    let burn = color_burn(b, 2.0 * s);
    let dodge = color_dodge(b, 2.0 * s - 1.0);
    if s <= 0.5 { burn } else { dodge }
}

#[inline(always)]
fn pin_light(b: f32, s: f32) -> f32 {
    let t = 2.0 * s;
    if s <= 0.5 { mn(b, t) } else { mx(b, t - 1.0) }
}

#[inline(always)]
fn hard_mix(b: f32, s: f32) -> f32 {
    if b + s >= 1.0 - EPS { 1.0 } else { 0.0 }
}

#[inline(always)]
fn divide(b: f32, s: f32) -> f32 {
    let v = b / s;
    let white = if b <= EPS { 0.0 } else { mx(1.0, b) };
    if s <= 0.0 { white } else { v }
}

#[inline(always)]
fn reflect(b: f32, s: f32) -> f32 {
    let v = mn(1.0, b * b / (1.0 - s));
    if 1.0 - s <= EPS { 1.0 } else { v }
}

#[inline(always)]
fn paint_net_burn(b: f32, s: f32) -> f32 {
    let v = mx(0.0, 1.0 - (1.0 - b) / s);
    if s <= 0.0 { 0.0 } else { v }
}

#[inline(always)]
fn paint_net_dodge(b: f32, s: f32) -> f32 {
    let v = mn(1.0, b / (1.0 - s));
    if s >= 1.0 { 1.0 } else { v }
}

#[inline(always)]
fn xor(b: f32, s: f32) -> f32 {
    let q = |v: f32| (mn(mx(v, 0.0), 1.0) * 255.0 + 0.5) as i32;
    (q(b) ^ q(s)) as f32 / 255.0
}

#[inline(always)]
pub fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

/// `ClipColor` of the W3C document. A document with values above 1 has no upper limit.
#[inline(always)]
fn clip_color(c: [f32; 3], hdr: bool) -> [f32; 3] {
    let l = lum(c);
    let n = mn(c[0], mn(c[1], c[2]));
    let x = mx(c[0], mx(c[1], c[2]));
    // The lower limit of the divisor prevents 0 / 0 for a gray that is slightly outside the
    // range because of rounding.
    let low = if n < 0.0 { l / mx(l - n, 1e-20) } else { 1.0 };
    let high = if x > 1.0 && !hdr { (1.0 - l) / mx(x - l, 1e-20) } else { 1.0 };
    let k = low * high;
    [l + (c[0] - l) * k, l + (c[1] - l) * k, l + (c[2] - l) * k]
}

#[inline(always)]
fn set_lum(c: [f32; 3], l: f32, hdr: bool) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d], hdr)
}

#[inline(always)]
fn sat(c: [f32; 3]) -> f32 {
    mx(c[0], mx(c[1], c[2])) - mn(c[0], mn(c[1], c[2]))
}

/// `SetSat`: the smallest channel becomes 0, the largest one becomes `s`, and the other one
/// keeps its relative position.
#[inline(always)]
fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let n = mn(c[0], mn(c[1], c[2]));
    let range = mx(c[0], mx(c[1], c[2])) - n;
    let k = if range > 0.0 { s / range } else { 0.0 };
    [(c[0] - n) * k, (c[1] - n) * k, (c[2] - n) * k]
}

/// The blend function of one pixel, for modes that use all three channels.
#[inline(always)]
fn non_separable(mode: BlendMode, b: [f32; 3], s: [f32; 3], hdr: bool) -> [f32; 3] {
    match mode {
        BlendMode::Hue => set_lum(set_sat(s, sat(b)), lum(b), hdr),
        BlendMode::Saturation => set_lum(set_sat(b, sat(s)), lum(b), hdr),
        BlendMode::Color => set_lum(s, lum(b), hdr),
        BlendMode::Luminosity => set_lum(b, lum(s), hdr),
        BlendMode::DarkerColor => {
            let take = lum(s) < lum(b);
            pick(take, s, b)
        }
        _ => {
            let take = lum(s) > lum(b);
            pick(take, s, b)
        }
    }
}

#[inline(always)]
fn pick(take: bool, s: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let f = |i: usize| if take { s[i] } else { b[i] };
    [f(0), f(1), f(2)]
}

/// Cuts all rows to the same length, which removes the bounds checks from the loops.
macro_rules! rows {
    ($d:ident, $s:ident, $a:ident => $n:ident, $dr:ident, $dg:ident, $db:ident, $da:ident, $sr:ident, $sg:ident, $sb:ident) => {
        let $n = $a.len();
        let ($dr, $dg, $db, $da) = (&mut $d.r[..$n], &mut $d.g[..$n], &mut $d.b[..$n], &mut $d.a[..$n]);
        let ($sr, $sg, $sb) = (&$s.r[..$n], &$s.g[..$n], &$s.b[..$n]);
    };
}

/// Blends rows with a function for one channel.
///
/// The backdrop alpha splits a pixel into two parts. In the covered part, the result is
/// `f(b, s)`. In the open part, the result is the source with the weight `open`.
#[inline(always)]
fn separable(d: Dst, s: Src, a: &[f32], k: f32, open: f32, f: impl Fn(f32, f32) -> f32 + Copy) {
    rows!(d, s, a => n, dr, dg, db, da, sr, sg, sb);
    for i in 0..n {
        let al = a[i] * k;
        let ab = da[i];
        let rcp = 1.0 / mx(ab, 1e-20);
        let keep = 1.0 - al;
        let both = al * ab;
        let only = al * (1.0 - ab) * open;
        dr[i] = dr[i] * keep + both * f(dr[i] * rcp, sr[i]) + only * sr[i];
        dg[i] = dg[i] * keep + both * f(dg[i] * rcp, sg[i]) + only * sg[i];
        db[i] = db[i] * keep + both * f(db[i] * rcp, sb[i]) + only * sb[i];
        da[i] = ab + only;
    }
}

#[inline(always)]
fn three_channel(d: Dst, s: Src, a: &[f32], k: f32, open: f32, mode: BlendMode, hdr: bool) {
    rows!(d, s, a => n, dr, dg, db, da, sr, sg, sb);
    for i in 0..n {
        let al = a[i] * k;
        let ab = da[i];
        let rcp = 1.0 / mx(ab, 1e-20);
        let keep = 1.0 - al;
        let both = al * ab;
        let only = al * (1.0 - ab) * open;
        let src = [sr[i], sg[i], sb[i]];
        let c = non_separable(mode, [dr[i] * rcp, dg[i] * rcp, db[i] * rcp], src, hdr);
        dr[i] = dr[i] * keep + both * c[0] + only * src[0];
        dg[i] = dg[i] * keep + both * c[1] + only * src[1];
        db[i] = db[i] * keep + both * c[2] + only * src[2];
        da[i] = ab + only;
    }
}

/// Blends `s` with the alpha `a` onto `d`.
///
/// Dissolve and Pass Through have no color formula, so they act as Normal here. The caller
/// makes the noise pattern of Dissolve in `a`.
pub fn blend(m: Mix, d: Dst, s: Src, a: &[f32]) {
    use BlendMode as M;
    let special = m.fill < 1.0 && fill_is_special(m.mode);
    let k = if special { 1.0 } else { m.fill };
    let open = if m.atop {
        0.0
    } else if special {
        m.fill
    } else {
        1.0
    };
    // Bounded modes work on the range 0..1. In a 32-bit document, the part of the backdrop
    // above 1 stays, so that a neutral source does not change a highlight.
    macro_rules! bounded {
        ($f:expr) => {{
            let f = $f;
            if m.hdr {
                separable(d, s, a, k, open, |b, s| {
                    let low = mn(b, 1.0);
                    f(low, mn(s, 1.0)) + (b - low)
                })
            } else {
                separable(d, s, a, k, open, f)
            }
        }};
    }
    let f = m.fill;
    match m.mode {
        M::Normal | M::Dissolve | M::PassThrough => normal(d, s, a, k, m.atop),
        M::Darken => separable(d, s, a, k, open, mn),
        M::Multiply => separable(d, s, a, k, open, |b, s| b * s),
        M::ColorBurn if special => bounded!(move |b, s| color_burn(b, 1.0 - f * (1.0 - s))),
        M::ColorBurn => bounded!(color_burn),
        M::LinearBurn if special => separable(d, s, a, k, open, move |b, s| mx(0.0, b - f * (1.0 - s))),
        M::LinearBurn => separable(d, s, a, k, open, |b, s| mx(0.0, b + s - 1.0)),
        M::Lighten => separable(d, s, a, k, open, mx),
        M::Screen => bounded!(|b: f32, s: f32| b + s - b * s),
        M::ColorDodge if special => bounded!(move |b, s| color_dodge(b, f * s)),
        M::ColorDodge => bounded!(color_dodge),
        M::LinearDodge if m.hdr => separable(d, s, a, k, open, move |b, s| b + f * s),
        M::LinearDodge => separable(d, s, a, k, open, move |b, s| mn(1.0, b + f * s)),
        M::Overlay => bounded!(|b, s| hard_light(s, b)),
        M::SoftLight => bounded!(soft_light),
        M::HardLight => bounded!(hard_light),
        M::VividLight if special => bounded!(move |b, s| vivid_light(b, 0.5 + f * (s - 0.5))),
        M::VividLight => bounded!(vivid_light),
        M::LinearLight => bounded!(move |b: f32, s: f32| mn(1.0, mx(0.0, b + f * (2.0 * s - 1.0)))),
        M::PinLight => bounded!(pin_light),
        M::HardMix if special => {
            let r = 1.0 / (1.0 - f);
            bounded!(move |b: f32, s: f32| mn(1.0, mx(0.0, (b - f * (1.0 - s)) * r)))
        }
        M::HardMix => bounded!(hard_mix),
        M::Difference => separable(d, s, a, k, open, move |b, s| (b - f * s).abs()),
        M::Exclusion => bounded!(|b: f32, s: f32| b + s - 2.0 * b * s),
        M::Subtract => separable(d, s, a, k, open, |b, s| mx(0.0, b - s)),
        M::Divide if m.hdr => separable(d, s, a, k, open, divide),
        M::Divide => separable(d, s, a, k, open, |b, s| mn(1.0, divide(b, s))),
        M::Reflect => bounded!(reflect),
        M::Glow => bounded!(|b, s| reflect(s, b)),
        M::Negation => bounded!(|b: f32, s: f32| 1.0 - (b - s).abs()),
        M::Xor => bounded!(xor),
        M::PaintNetColorBurn => bounded!(paint_net_burn),
        M::PaintNetColorDodge => bounded!(paint_net_dodge),
        M::Hue => three_channel(d, s, a, k, open, M::Hue, m.hdr),
        M::Saturation => three_channel(d, s, a, k, open, M::Saturation, m.hdr),
        M::Color => three_channel(d, s, a, k, open, M::Color, m.hdr),
        M::Luminosity => three_channel(d, s, a, k, open, M::Luminosity, m.hdr),
        M::DarkerColor => three_channel(d, s, a, k, open, M::DarkerColor, m.hdr),
        M::LighterColor => three_channel(d, s, a, k, open, M::LighterColor, m.hdr),
    }
}

/// Blends an effect. The opacity of an effect acts like Fill: in the modes that have their own formula for Fill, it changes the
/// source color before the blend. A bevel with "Linear Dodge" and "Linear Burn" that Photoshop drew agrees with this rule.
///
/// Hard Mix has another form, which has no value at an alpha of 1, so it stays with the usual blend.
pub fn blend_effect(m: Mix, d: Dst, s: Src, a: &[f32]) {
    if !fill_is_special(m.mode) || m.mode == BlendMode::HardMix {
        return blend(m, d, s, a);
    }
    let neutral = match m.mode {
        BlendMode::ColorBurn | BlendMode::LinearBurn => 1.0,
        BlendMode::VividLight | BlendMode::LinearLight => 0.5,
        _ => 0.0,
    };
    let n = a.len();
    let toned = |s: &[f32]| -> Vec<f32> { s[..n].iter().zip(a).map(|(s, a)| neutral + (s - neutral) * a).collect() };
    let (r, g, b) = (toned(s.r), toned(s.g), toned(s.b));
    // The part over the backdrop, and then the part where the backdrop is transparent.
    let over = Dst { r: &mut *d.r, g: &mut *d.g, b: &mut *d.b, a: &mut *d.a };
    blend(Mix { atop: true, ..m }, over, Src { r: &r, g: &g, b: &b }, &vec![1.0; n]);
    if m.atop {
        return;
    }
    for i in 0..n {
        let only = a[i] * (1.0 - d.a[i]);
        d.r[i] += only * s.r[i];
        d.g[i] += only * s.g[i];
        d.b[i] += only * s.b[i];
        d.a[i] += only;
    }
}

/// The source over the backdrop, or only inside the alpha of the backdrop.
fn normal(d: Dst, s: Src, a: &[f32], k: f32, atop: bool) {
    rows!(d, s, a => n, dr, dg, db, da, sr, sg, sb);
    if atop {
        for i in 0..n {
            let al = a[i] * k;
            let keep = 1.0 - al;
            let w = al * da[i];
            dr[i] = dr[i] * keep + sr[i] * w;
            dg[i] = dg[i] * keep + sg[i] * w;
            db[i] = db[i] * keep + sb[i] * w;
        }
        return;
    }
    for i in 0..n {
        let al = a[i] * k;
        let keep = 1.0 - al;
        dr[i] = dr[i] * keep + sr[i] * al;
        dg[i] = dg[i] * keep + sg[i] * al;
        db[i] = db[i] * keep + sb[i] * al;
        da[i] = da[i] * keep + al;
    }
}

/// Normal blending of 8-bit straight pixels with a constant opacity. This is the most
/// frequent operation, so it has its own loop without intermediate rows.
pub fn over_u8(d: Dst, px: &[[u8; 4]], opacity: f32) {
    const K: f32 = 1.0 / 255.0;
    let ka = opacity * K;
    let n = px.len();
    let (dr, dg, db, da) = (&mut d.r[..n], &mut d.g[..n], &mut d.b[..n], &mut d.a[..n]);
    for i in 0..n {
        let p = u32::from_le_bytes(px[i]);
        let a = (p >> 24) as i32 as f32 * ka;
        let keep = 1.0 - a;
        let c = a * K;
        dr[i] = dr[i] * keep + (p & 255) as i32 as f32 * c;
        dg[i] = dg[i] * keep + ((p >> 8) & 255) as i32 as f32 * c;
        db[i] = db[i] * keep + ((p >> 16) & 255) as i32 as f32 * c;
        da[i] = da[i] * keep + a;
    }
}

/// `a = a * (1 - t) + b * t` for premultiplied rows.
pub fn lerp_rows(a: &mut [f32], b: &[f32], t: &[f32]) {
    let n = t.len();
    let (a, b) = (&mut a[..n], &b[..n]);
    for i in 0..n {
        a[i] = a[i] * (1.0 - t[i]) + b[i] * t[i];
    }
}

/// Blends one pair of opaque colors. The reference for tools that show a blend result.
pub fn blend_color(mode: BlendMode, b: [f32; 3], s: [f32; 3], hdr: bool) -> [f32; 3] {
    let (mut r, mut g, mut bl, mut a) = ([b[0]], [b[1]], [b[2]], [1.0]);
    let d = Dst { r: &mut r, g: &mut g, b: &mut bl, a: &mut a };
    blend(Mix::new(mode, hdr), d, Src { r: &[s[0]], g: &[s[1]], b: &[s[2]] }, &[1.0]);
    [r[0], g[0], bl[0]]
}
