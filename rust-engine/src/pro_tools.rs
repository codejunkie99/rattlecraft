//! Pro interactive retouching, transform, Bézier vector path, brush dynamics,
//! magnetic edge snapping, and interactive Curves spline kernels for RattleCraft.
//! Pure safe Rust (`#![forbid(unsafe_code)]`).

use crate::rt_core::color::{Rgba8, lerp_u8, luma_u8, rgb_to_hsl, hsl_to_rgb};
use crate::rt_core::raster::{Mask8, Surface};
use crate::tools_ext::{fill_polygon_path, rasterize_polygon_mask, stroke_polygon_path};

#[inline]
fn sel_w(has_sel: bool, sel: &Mask8, x: u32, y: u32) -> u8 {
    if has_sel { sel.get(x, y) } else { 255 }
}

/// Deterministic fast PRNG (LCG) for repeatable brush jitter, scatter, and art dabs.
#[derive(Clone, Copy, Debug)]
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 32) as u32
    }

    pub fn next_f32(&mut self) -> f32 {
        (self.next_u32() as f32) / (u32::MAX as f32)
    }

    pub fn signed(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }
}

/// Full Photoshop-style brush dynamics settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushDynamics {
    pub spacing_pct: u32,
    pub size_jitter_pct: u32,
    pub angle_jitter_deg: u32,
    pub scatter_px: u32,
    pub flow_pct: u32,
    pub roundness_pct: u32,
    pub angle_deg: f32,
    pub wet_pct: u32,
    pub load_pct: u32,
    pub mix_pct: u32,
}

impl Default for BrushDynamics {
    fn default() -> Self {
        Self {
            spacing_pct: 20,
            size_jitter_pct: 0,
            angle_jitter_deg: 0,
            scatter_px: 0,
            flow_pct: 100,
            roundness_pct: 100,
            angle_deg: 0.0,
            wet_pct: 50,
            load_pct: 70,
            mix_pct: 50,
        }
    }
}

/// Applies dynamic round/elliptical brush strokes with spacing, scatter, jitter, and flow.
#[allow(clippy::too_many_arguments)]
pub fn apply_dynamic_brush_segment(
    surf: &mut Surface,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    radius: u32,
    hardness_pct: u8,
    opacity: u8,
    color: Rgba8,
    dyn_cfg: BrushDynamics,
    seed: u64,
    has_sel: bool,
    sel: &Mask8,
) {
    let mut rng = Rng(seed ^ ((ax as u64) << 16) ^ (ay as u64).wrapping_mul(31));
    let base_r = radius.max(1) as f32;
    let step = (base_r * 2.0 * (dyn_cfg.spacing_pct.max(5) as f32 / 100.0)).max(1.0);
    let dist = (bx - ax).hypot(by - ay);
    let n = (dist / step).ceil().max(1.0) as u32;
    let hard = (hardness_pct as f32 / 100.0).clamp(0.0, 0.99);
    let flow = (dyn_cfg.flow_pct.clamp(5, 100) as f32) / 100.0;
    let round = (dyn_cfg.roundness_pct.clamp(15, 100) as f32) / 100.0;

    for i in 0..=n {
        let t = i as f32 / n as f32;
        let sc = dyn_cfg.scatter_px as f32;
        let cx = ax + (bx - ax) * t + if sc > 0.0 { rng.signed() * sc } else { 0.0 };
        let cy = ay + (by - ay) * t + if sc > 0.0 { rng.signed() * sc } else { 0.0 };
        let sj = 1.0 - (dyn_cfg.size_jitter_pct.min(95) as f32 / 100.0) * rng.next_f32();
        let rx = (base_r * sj).max(1.0);
        let ry = (rx * round).max(1.0);
        let ang = (dyn_cfg.angle_deg + rng.signed() * dyn_cfg.angle_jitter_deg as f32).to_radians();
        let (sa, ca) = ang.sin_cos();
        let bound = rx.ceil() as i32 + 1;
        let icx = cx.round() as i32;
        let icy = cy.round() as i32;
        for dy in -bound..=bound {
            let py = icy + dy;
            if py < 0 || py >= surf.h as i32 { continue; }
            for dx in -bound..=bound {
                let px = icx + dx;
                if px < 0 || px >= surf.w as i32 { continue; }
                let lx = dx as f32 * ca + dy as f32 * sa;
                let ly = -dx as f32 * sa + dy as f32 * ca;
                let norm = ((lx / rx) * (lx / rx) + (ly / ry) * (ly / ry)).sqrt();
                if norm > 1.0 { continue; }
                let falloff = if norm <= hard {
                    1.0
                } else {
                    1.0 - ((norm - hard) / (1.0 - hard).max(0.01))
                };
                let sw = sel_w(has_sel, sel, px as u32, py as u32) as f32 / 255.0;
                let a = ((opacity as f32 / 255.0) * flow * falloff * sw * (color.a as f32 / 255.0) * 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                if a == 0 { continue; }
                let dst = surf.get_pixel(px as u32, py as u32);
                let out_a = dst.a.max(a);
                let nr = lerp_u8(dst.r, color.r, a);
                let ng = lerp_u8(dst.g, color.g, a);
                let nb = lerp_u8(dst.b, color.b, a);
                surf.set_pixel(px as u32, py as u32, Rgba8::new(nr, ng, nb, out_a));
            }
        }
    }
}

/// Spot Healing Brush: samples surrounding ring texture/color and blends harmonically inward.
pub fn spot_healing_stroke(
    surf: &mut Surface,
    cx: i32,
    cy: i32,
    radius: u32,
    has_sel: bool,
    sel: &Mask8,
) {
    let r = radius.max(3) as i32;
    let outer = r + (r / 2).max(3);
    let src = surf.clone_surface();
    // Collect ring samples around the spot perimeter
    let mut ring: Vec<(i32, i32, Rgba8)> = Vec::new();
    let mut sr = 0.0f32;
    let mut sg = 0.0f32;
    let mut sb = 0.0f32;
    for a_idx in 0..24 {
        let ang = (a_idx as f32) * std::f32::consts::TAU / 24.0;
        let sx = (cx as f32 + ang.cos() * outer as f32).round() as i32;
        let sy = (cy as f32 + ang.sin() * outer as f32).round() as i32;
        if sx >= 0 && sy >= 0 && sx < src.w as i32 && sy < src.h as i32 {
            let p = src.get_pixel(sx as u32, sy as u32);
            ring.push((sx, sy, p));
            sr += p.r as f32;
            sg += p.g as f32;
            sb += p.b as f32;
        }
    }
    if ring.is_empty() {
        return;
    }
    let avg_r = sr / ring.len() as f32;
    let avg_g = sg / ring.len() as f32;
    let avg_b = sb / ring.len() as f32;

    for dy in -r..=r {
        let py = cy + dy;
        if py < 0 || py >= surf.h as i32 { continue; }
        for dx in -r..=r {
            let px = cx + dx;
            if px < 0 || px >= surf.w as i32 { continue; }
            let d2 = dx * dx + dy * dy;
            if d2 > r * r { continue; }
            let d = (d2 as f32).sqrt() / r as f32;
            let sw = sel_w(has_sel, sel, px as u32, py as u32) as f32 / 255.0;
            // Inverse-distance weighted interpolation across ring boundary samples
            let mut wr = 0.0f32;
            let mut wg = 0.0f32;
            let mut wb = 0.0f32;
            let mut wt = 0.0f32;
            for &(rx, ry, p) in &ring {
                let dd = ((px - rx) * (px - rx) + (py - ry) * (py - ry)).max(1) as f32;
                let w = 1.0 / dd;
                wr += p.r as f32 * w;
                wg += p.g as f32 * w;
                wb += p.b as f32 * w;
                wt += w;
            }
            let tr = if wt > 0.0 { wr / wt } else { avg_r };
            let tg = if wt > 0.0 { wg / wt } else { avg_g };
            let tb = if wt > 0.0 { wb / wt } else { avg_b };
            // Subtle high-frequency grain preservation from opposite ring point
            let ox = (cx - dx * 2).clamp(0, src.w as i32 - 1) as u32;
            let oy = (cy - dy * 2).clamp(0, src.h as i32 - 1) as u32;
            let op = src.get_pixel(ox, oy);
            let grain_r = (op.r as f32 - avg_r) * 0.25;
            let grain_g = (op.g as f32 - avg_g) * 0.25;
            let grain_b = (op.b as f32 - avg_b) * 0.25;
            let dst = src.get_pixel(px as u32, py as u32);
            let alpha = ((1.0 - d * d) * 235.0 * sw).round().clamp(0.0, 255.0) as u8;
            let hr = (tr + grain_r).round().clamp(0.0, 255.0) as u8;
            let hg = (tg + grain_g).round().clamp(0.0, 255.0) as u8;
            let hb = (tb + grain_b).round().clamp(0.0, 255.0) as u8;
            surf.set_pixel(
                px as u32,
                py as u32,
                Rgba8::new(lerp_u8(dst.r, hr, alpha), lerp_u8(dst.g, hg, alpha), lerp_u8(dst.b, hb, alpha), dst.a),
            );
        }
    }
}

/// Healing Brush: transfers high-frequency texture from `(src_x, src_y)` while matching target low-frequency tone.
pub fn healing_brush_stroke(
    surf: &mut Surface,
    dst_x: i32,
    dst_y: i32,
    src_dx: i32,
    src_dy: i32,
    radius: u32,
    has_sel: bool,
    sel: &Mask8,
) {
    let r = radius.max(3) as i32;
    let src_snap = surf.clone_surface();
    // Compute low-frequency mean in source and target disks
    let sample_mean = |img: &Surface, cx: i32, cy: i32| -> (f32, f32, f32) {
        let (mut sr, mut sg, mut sb, mut c) = (0.0f32, 0.0f32, 0.0f32, 0u32);
        for dy in (-r..=r).step_by(2) {
            for dx in (-r..=r).step_by(2) {
                let px = cx + dx;
                let py = cy + dy;
                if px >= 0 && py >= 0 && px < img.w as i32 && py < img.h as i32 && dx * dx + dy * dy <= r * r {
                    let p = img.get_pixel(px as u32, py as u32);
                    sr += p.r as f32;
                    sg += p.g as f32;
                    sb += p.b as f32;
                    c += 1;
                }
            }
        }
        if c == 0 { (128.0, 128.0, 128.0) } else { (sr / c as f32, sg / c as f32, sb / c as f32) }
    };
    let (dmr, dmg, dmb) = sample_mean(&src_snap, dst_x, dst_y);
    let (smr, smg, smb) = sample_mean(&src_snap, dst_x + src_dx, dst_y + src_dy);

    for dy in -r..=r {
        let py = dst_y + dy;
        let sy = py + src_dy;
        if py < 0 || py >= surf.h as i32 || sy < 0 || sy >= surf.h as i32 { continue; }
        for dx in -r..=r {
            let px = dst_x + dx;
            let sx = px + src_dx;
            if px < 0 || px >= surf.w as i32 || sx < 0 || sx >= surf.w as i32 { continue; }
            let d2 = dx * dx + dy * dy;
            if d2 > r * r { continue; }
            let d = (d2 as f32).sqrt() / r as f32;
            let sw = sel_w(has_sel, sel, px as u32, py as u32) as f32 / 255.0;
            let sp = src_snap.get_pixel(sx as u32, sy as u32);
            let dp = src_snap.get_pixel(px as u32, py as u32);
            // Frequency-separated heal: target mean + source detail
            let hr = (dmr + (sp.r as f32 - smr)).round().clamp(0.0, 255.0) as u8;
            let hg = (dmg + (sp.g as f32 - smg)).round().clamp(0.0, 255.0) as u8;
            let hb = (dmb + (sp.b as f32 - smb)).round().clamp(0.0, 255.0) as u8;
            let a = ((1.0 - d * d) * 240.0 * sw).round().clamp(0.0, 255.0) as u8;
            surf.set_pixel(
                px as u32,
                py as u32,
                Rgba8::new(lerp_u8(dp.r, hr, a), lerp_u8(dp.g, hg, a), lerp_u8(dp.b, hb, a), dp.a),
            );
        }
    }
}

/// Patch Tool: heals active selection region from offset `(src_dx, src_dy)` matching mean luminance.
pub fn patch_selection(surf: &mut Surface, has_sel: bool, sel: &Mask8, src_dx: i32, src_dy: i32) {
    if !has_sel {
        return;
    }
    let snap = surf.clone_surface();
    let (mut dsr, mut dsg, mut dsb, mut ssr, mut ssg, mut ssb, mut cnt) =
        (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0u32);
    for y in 0..surf.h {
        for x in 0..surf.w {
            if sel.get(x, y) > 128 {
                let sx = (x as i32 + src_dx).clamp(0, surf.w as i32 - 1) as u32;
                let sy = (y as i32 + src_dy).clamp(0, surf.h as i32 - 1) as u32;
                let dp = snap.get_pixel(x, y);
                let sp = snap.get_pixel(sx, sy);
                dsr += dp.r as f32; dsg += dp.g as f32; dsb += dp.b as f32;
                ssr += sp.r as f32; ssg += sp.g as f32; ssb += sp.b as f32;
                cnt += 1;
            }
        }
    }
    if cnt == 0 {
        return;
    }
    let br = (dsr - ssr) / cnt as f32;
    let bg = (dsg - ssg) / cnt as f32;
    let bb = (dsb - ssb) / cnt as f32;
    for y in 0..surf.h {
        for x in 0..surf.w {
            let m = sel.get(x, y);
            if m == 0 { continue; }
            let sx = (x as i32 + src_dx).clamp(0, surf.w as i32 - 1) as u32;
            let sy = (y as i32 + src_dy).clamp(0, surf.h as i32 - 1) as u32;
            let dp = snap.get_pixel(x, y);
            let sp = snap.get_pixel(sx, sy);
            let hr = (sp.r as f32 + br * 0.65).round().clamp(0.0, 255.0) as u8;
            let hg = (sp.g as f32 + bg * 0.65).round().clamp(0.0, 255.0) as u8;
            let hb = (sp.b as f32 + bb * 0.65).round().clamp(0.0, 255.0) as u8;
            surf.set_pixel(
                x,
                y,
                Rgba8::new(lerp_u8(dp.r, hr, m), lerp_u8(dp.g, hg, m), lerp_u8(dp.b, hb, m), dp.a),
            );
        }
    }
}

/// Red Eye Removal: neutralizes overly saturated red pupils while protecting specular catchlights.
pub fn red_eye_remove(surf: &mut Surface, cx: i32, cy: i32, radius: u32, darken_pct: u8) {
    let r = radius.max(4) as i32;
    let dark = 1.0 - (darken_pct.clamp(10, 95) as f32 / 100.0) * 0.65;
    for dy in -r..=r {
        let py = cy + dy;
        if py < 0 || py >= surf.h as i32 { continue; }
        for dx in -r..=r {
            let px = cx + dx;
            if px < 0 || px >= surf.w as i32 || dx * dx + dy * dy > r * r { continue; }
            let p = surf.get_pixel(px as u32, py as u32);
            let avg_gb = (p.g as f32 + p.b as f32) * 0.5;
            if p.r as f32 > avg_gb * 1.35 + 18.0 && avg_gb < 195.0 {
                let lum = ((avg_gb * 0.8 + p.r as f32 * 0.2) * dark).round().clamp(0.0, 255.0) as u8;
                surf.set_pixel(px as u32, py as u32, Rgba8::new(lum, lum, lum, p.a));
            }
        }
    }
}

/// Mixer Brush: stateful wet pigment brush blending reservoir color with canvas paint.
#[allow(clippy::too_many_arguments)]
pub fn mixer_brush_stroke(
    surf: &mut Surface,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    radius: u32,
    reservoir: &mut Rgba8,
    fg: Rgba8,
    dyn_cfg: BrushDynamics,
    has_sel: bool,
    sel: &Mask8,
) {
    let r = radius.max(2) as i32;
    let wet = (dyn_cfg.wet_pct as f32 / 100.0).clamp(0.05, 0.98);
    let load = (dyn_cfg.load_pct as f32 / 100.0).clamp(0.05, 0.98);
    let mix = (dyn_cfg.mix_pct as f32 / 100.0).clamp(0.0, 1.0);
    let dist = (bx - ax).hypot(by - ay).ceil().max(1.0) as i32;
    let step = (r / 2).max(1);
    for i in (0..=dist).step_by(step as usize) {
        let t = i as f32 / dist as f32;
        let cx = (ax + (bx - ax) * t).round() as i32;
        let cy = (ay + (by - ay) * t).round() as i32;
        if cx >= 0 && cy >= 0 && cx < surf.w as i32 && cy < surf.h as i32 {
            let under = surf.get_pixel(cx as u32, cy as u32);
            let pickup = (wet * 255.0) as u8;
            let reload = ((1.0 - mix) * load * 96.0) as u8;
            *reservoir = Rgba8::new(
                lerp_u8(lerp_u8(reservoir.r, under.r, pickup), fg.r, reload),
                lerp_u8(lerp_u8(reservoir.g, under.g, pickup), fg.g, reload),
                lerp_u8(lerp_u8(reservoir.b, under.b, pickup), fg.b, reload),
                255,
            );
        }
        for dy in -r..=r {
            let py = cy + dy;
            if py < 0 || py >= surf.h as i32 { continue; }
            for dx in -r..=r {
                let px = cx + dx;
                if px < 0 || px >= surf.w as i32 || dx * dx + dy * dy > r * r { continue; }
                let d = ((dx * dx + dy * dy) as f32).sqrt() / r as f32;
                let sw = sel_w(has_sel, sel, px as u32, py as u32) as f32 / 255.0;
                let a = ((1.0 - d) * load * 190.0 * sw).round().clamp(0.0, 255.0) as u8;
                let dst = surf.get_pixel(px as u32, py as u32);
                surf.set_pixel(
                    px as u32,
                    py as u32,
                    Rgba8::new(
                        lerp_u8(dst.r, reservoir.r, a),
                        lerp_u8(dst.g, reservoir.g, a),
                        lerp_u8(dst.b, reservoir.b, a),
                        dst.a.max(a),
                    ),
                );
            }
        }
    }
}

/// Art History Brush: painterly impressionist dabs pulling color from `history_snap`.
#[allow(clippy::too_many_arguments)]
pub fn art_history_stroke(
    surf: &mut Surface,
    history_snap: &Surface,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    radius: u32,
    seed: u64,
    has_sel: bool,
    sel: &Mask8,
) {
    let mut rng = Rng(seed ^ ((bx as u64) << 12) ^ (by as u64));
    let r = radius.max(3) as f32;
    let dabs = (((bx - ax).hypot(by - ay) / (r * 0.45)).ceil() as u32).clamp(3, 18);
    for i in 0..dabs {
        let t = i as f32 / dabs as f32;
        let cx = ax + (bx - ax) * t + rng.signed() * r * 0.7;
        let cy = ay + (by - ay) * t + rng.signed() * r * 0.7;
        let sx = cx.round().clamp(0.0, history_snap.w.saturating_sub(1) as f32) as u32;
        let sy = cy.round().clamp(0.0, history_snap.h.saturating_sub(1) as f32) as u32;
        let col = history_snap.get_pixel(sx, sy);
        let rx = (r * (0.45 + rng.next_f32() * 0.65)).max(1.5);
        let ry = (rx * (0.28 + rng.next_f32() * 0.35)).max(1.0);
        let ang = (by - ay).atan2(bx - ax) + rng.signed() * 0.55;
        let (sa, ca) = ang.sin_cos();
        let bnd = rx.ceil() as i32 + 1;
        let (icx, icy) = (cx.round() as i32, cy.round() as i32);
        for dy in -bnd..=bnd {
            let py = icy + dy;
            if py < 0 || py >= surf.h as i32 { continue; }
            for dx in -bnd..=bnd {
                let px = icx + dx;
                if px < 0 || px >= surf.w as i32 { continue; }
                let lx = dx as f32 * ca + dy as f32 * sa;
                let ly = -dx as f32 * sa + dy as f32 * ca;
                let n = (lx / rx) * (lx / rx) + (ly / ry) * (ly / ry);
                if n > 1.0 { continue; }
                let sw = sel_w(has_sel, sel, px as u32, py as u32) as f32 / 255.0;
                let a = ((1.0 - n) * 210.0 * sw).round().clamp(0.0, 255.0) as u8;
                let dst = surf.get_pixel(px as u32, py as u32);
                surf.set_pixel(
                    px as u32,
                    py as u32,
                    Rgba8::new(lerp_u8(dst.r, col.r, a), lerp_u8(dst.g, col.g, a), lerp_u8(dst.b, col.b, a), dst.a.max(a)),
                );
            }
        }
    }
}

/// Color Replacement Brush: replaces hue/saturation toward `fg` while preserving pixel luminance.
#[allow(clippy::too_many_arguments)]
pub fn color_replacement_stroke(
    surf: &mut Surface,
    cx: i32,
    cy: i32,
    radius: u32,
    fg: Rgba8,
    tolerance: u8,
    has_sel: bool,
    sel: &Mask8,
) {
    let r = radius.max(2) as i32;
    let center = surf.get_pixel(cx.clamp(0, surf.w as i32 - 1) as u32, cy.clamp(0, surf.h as i32 - 1) as u32);
    let fh = rgb_to_hsl(fg.r, fg.g, fg.b);
    let tol = (tolerance.max(8) as i32) * 3;
    for dy in -r..=r {
        let py = cy + dy;
        if py < 0 || py >= surf.h as i32 { continue; }
        for dx in -r..=r {
            let px = cx + dx;
            if px < 0 || px >= surf.w as i32 || dx * dx + dy * dy > r * r { continue; }
            let dst = surf.get_pixel(px as u32, py as u32);
            let diff = (dst.r as i32 - center.r as i32).abs()
                + (dst.g as i32 - center.g as i32).abs()
                + (dst.b as i32 - center.b as i32).abs();
            if diff > tol { continue; }
            let dh = rgb_to_hsl(dst.r, dst.g, dst.b);
            let (rr, rg, rb) = hsl_to_rgb(crate::rt_core::color::Hsl { h: fh.h, s: fh.s, l: dh.l }); let rep = Rgba8::new(rr, rg, rb, dst.a);
            let sw = sel_w(has_sel, sel, px as u32, py as u32);
            surf.set_pixel(
                px as u32,
                py as u32,
                Rgba8::new(lerp_u8(dst.r, rep.r, sw), lerp_u8(dst.g, rep.g, sw), lerp_u8(dst.b, rep.b, sw), dst.a),
            );
        }
    }
}

/// Magnetic Lasso: snaps `(x, y)` to the strongest local Sobel edge within `search_radius`.
pub fn magnetic_lasso_snap(surf: &Surface, x: f32, y: f32, search_radius: i32) -> (f32, f32) {
    let cx = x.round() as i32;
    let cy = y.round() as i32;
    let r = search_radius.clamp(2, 24);
    let mut best = (x, y);
    let mut best_g = -1i32;
    let luma = |px: i32, py: i32| -> i32 {
        let p = surf.get_pixel(px.clamp(0, surf.w as i32 - 1) as u32, py.clamp(0, surf.h as i32 - 1) as u32);
        luma_u8(p.r, p.g, p.b) as i32
    };
    for dy in -r..=r {
        let py = cy + dy;
        if py <= 0 || py >= surf.h as i32 - 1 { continue; }
        for dx in -r..=r {
            let px = cx + dx;
            if px <= 0 || px >= surf.w as i32 - 1 || dx * dx + dy * dy > r * r { continue; }
            let gx = -luma(px - 1, py - 1) + luma(px + 1, py - 1)
                - 2 * luma(px - 1, py) + 2 * luma(px + 1, py)
                - luma(px - 1, py + 1) + luma(px + 1, py + 1);
            let gy = -luma(px - 1, py - 1) - 2 * luma(px, py - 1) - luma(px + 1, py - 1)
                + luma(px - 1, py + 1) + 2 * luma(px, py + 1) + luma(px + 1, py + 1);
            let g = gx.abs() + gy.abs() - (dx.abs() + dy.abs()) * 2;
            if g > best_g {
                best_g = g;
                best = (px as f32, py as f32);
            }
        }
    }
    best
}

/// Free Transform parameters (non-destructive for Smart Objects, rasterized for pixel layers).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformParams {
    pub tx: f32,
    pub ty: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub rotate_deg: f32,
    pub skew_x_deg: f32,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl Default for TransformParams {
    fn default() -> Self {
        Self {
            tx: 0.0,
            ty: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            rotate_deg: 0.0,
            skew_x_deg: 0.0,
            flip_h: false,
            flip_v: false,
        }
    }
}

impl TransformParams {
    pub fn is_identity(self) -> bool {
        self.tx.abs() < 0.01
            && self.ty.abs() < 0.01
            && (self.scale_x - 1.0).abs() < 0.001
            && (self.scale_y - 1.0).abs() < 0.001
            && self.rotate_deg.abs() < 0.01
            && self.skew_x_deg.abs() < 0.01
            && !self.flip_h
            && !self.flip_v
    }
}

/// Bilinear inverse-mapped Free Transform producing a `w × h` transformed surface.
pub fn apply_free_transform(src: &Surface, out_w: u32, out_h: u32, tf: TransformParams) -> Surface {
    let mut dst = Surface::new(out_w, out_h, Rgba8::transparent());
    let cx = out_w as f32 * 0.5;
    let cy = out_h as f32 * 0.5;
    let scx = src.w as f32 * 0.5;
    let scy = src.h as f32 * 0.5;
    let (sr, cr) = (-tf.rotate_deg).to_radians().sin_cos();
    let sx = if tf.flip_h { -tf.scale_x } else { tf.scale_x };
    let sy = if tf.flip_v { -tf.scale_y } else { tf.scale_y };
    let inv_sx = if sx.abs() < 0.01 { 1.0 } else { 1.0 / sx };
    let inv_sy = if sy.abs() < 0.01 { 1.0 } else { 1.0 / sy };
    let skew = (-tf.skew_x_deg).to_radians().tan();

    for y in 0..out_h {
        for x in 0..out_w {
            let dx = x as f32 - cx - tf.tx;
            let dy = y as f32 - cy - tf.ty;
            let rx = dx * cr - dy * sr;
            let ry = dx * sr + dy * cr;
            let ux = (rx + skew * ry) * inv_sx + scx;
            let uy = ry * inv_sy + scy;
            if ux < 0.0 || uy < 0.0 || ux >= (src.w.saturating_sub(1)) as f32 || uy >= (src.h.saturating_sub(1)) as f32 {
                continue;
            }
            let x0 = ux.floor() as u32;
            let y0 = uy.floor() as u32;
            let fx = ux - x0 as f32;
            let fy = uy - y0 as f32;
            let p00 = src.get_pixel(x0, y0);
            let p10 = src.get_pixel(x0 + 1, y0);
            let p01 = src.get_pixel(x0, y0 + 1);
            let p11 = src.get_pixel(x0 + 1, y0 + 1);
            let bl = |a: u8, b: u8, c: u8, d: u8| -> u8 {
                let top = a as f32 * (1.0 - fx) + b as f32 * fx;
                let bot = c as f32 * (1.0 - fx) + d as f32 * fx;
                (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8
            };
            dst.set_pixel(
                x,
                y,
                Rgba8::new(bl(p00.r, p10.r, p01.r, p11.r), bl(p00.g, p10.g, p01.g, p11.g), bl(p00.b, p10.b, p01.b, p11.b), bl(p00.a, p10.a, p01.a, p11.a)),
            );
        }
    }
    dst
}

/// Editable cubic Bézier anchor node (relative incoming/outgoing tangent handles).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BezierNode {
    pub x: f32,
    pub y: f32,
    pub in_dx: f32,
    pub in_dy: f32,
    pub out_dx: f32,
    pub out_dy: f32,
}

impl BezierNode {
    pub fn corner(x: f32, y: f32) -> Self {
        Self { x, y, in_dx: 0.0, in_dy: 0.0, out_dx: 0.0, out_dy: 0.0 }
    }

    pub fn smooth(x: f32, y: f32, hx: f32, hy: f32) -> Self {
        Self { x, y, in_dx: -hx, in_dy: -hy, out_dx: hx, out_dy: hy }
    }
}

/// Named editable cubic Bézier vector path stored in the Paths panel.
#[derive(Clone, Debug, PartialEq)]
pub struct VectorPath {
    pub name: String,
    pub nodes: Vec<BezierNode>,
    pub closed: bool,
}

impl VectorPath {
    pub fn flatten(&self, steps_per_seg: usize) -> Vec<(f32, f32)> {
        if self.nodes.is_empty() {
            return Vec::new();
        }
        if self.nodes.len() == 1 {
            return vec![(self.nodes[0].x, self.nodes[0].y)];
        }
        let n = self.nodes.len();
        let segs = if self.closed { n } else { n - 1 };
        let steps = steps_per_seg.max(4);
        let mut pts = Vec::with_capacity(segs * steps + 1);
        for i in 0..segs {
            let a = self.nodes[i];
            let b = self.nodes[(i + 1) % n];
            let p0 = (a.x, a.y);
            let p1 = (a.x + a.out_dx, a.y + a.out_dy);
            let p2 = (b.x + b.in_dx, b.y + b.in_dy);
            let p3 = (b.x, b.y);
            for s in 0..steps {
                let t = s as f32 / steps as f32;
                let u = 1.0 - t;
                let px = u * u * u * p0.0 + 3.0 * u * u * t * p1.0 + 3.0 * u * t * t * p2.0 + t * t * t * p3.0;
                let py = u * u * u * p0.1 + 3.0 * u * u * t * p1.1 + 3.0 * u * t * t * p2.1 + t * t * t * p3.1;
                pts.push((px, py));
            }
        }
        let last = if self.closed { self.nodes[0] } else { self.nodes[n - 1] };
        pts.push((last.x, last.y));
        pts
    }

    pub fn stroke(&self, surf: &mut Surface, color: Rgba8, radius: u32, has_sel: bool, sel: &Mask8) {
        let flat = self.flatten(24);
        stroke_polygon_path(surf, &flat, self.closed, color, radius, has_sel, sel);
    }

    pub fn fill(&self, surf: &mut Surface, color: Rgba8, has_sel: bool, sel: &Mask8) {
        let flat = self.flatten(24);
        fill_polygon_path(surf, &flat, color, has_sel, sel);
    }

    pub fn to_mask(&self, w: u32, h: u32) -> Mask8 {
        let flat = self.flatten(24);
        rasterize_polygon_mask(w, h, &flat)
    }
}

/// Evaluates monotone cubic Hermite (Fritsch-Carlson) interpolation from sorted control points into a 256-entry LUT.
pub fn build_curves_lut(raw_pts: &[(u8, u8)]) -> [u8; 256] {
    let mut pts = raw_pts.to_vec();
    if pts.len() < 2 {
        pts = vec![(0, 0), (255, 255)];
    }
    pts.sort_by_key(|p| p.0);
    pts.dedup_by_key(|p| p.0);
    if pts.len() < 2 {
        pts = vec![(0, 0), (255, 255)];
    }
    let n = pts.len();
    let xs: Vec<f32> = pts.iter().map(|p| p.0 as f32).collect();
    let ys: Vec<f32> = pts.iter().map(|p| p.1 as f32).collect();
    let mut d = vec![0.0f32; n - 1];
    for i in 0..n - 1 {
        d[i] = (ys[i + 1] - ys[i]) / (xs[i + 1] - xs[i]).max(1.0);
    }
    let mut m = vec![0.0f32; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        if d[i - 1] * d[i] <= 0.0 {
            m[i] = 0.0;
        } else {
            m[i] = 0.5 * (d[i - 1] + d[i]);
        }
    }
    for i in 0..n - 1 {
        if d[i].abs() < 1e-6 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let a = m[i] / d[i];
            let b = m[i + 1] / d[i];
            let s = a * a + b * b;
            if s > 9.0 {
                let tau = 3.0 / s.sqrt();
                m[i] = tau * a * d[i];
                m[i + 1] = tau * b * d[i];
            }
        }
    }
    let mut lut = [0u8; 256];
    for x in 0..256 {
        let xf = x as f32;
        if xf <= xs[0] {
            lut[x] = ys[0].round().clamp(0.0, 255.0) as u8;
        } else if xf >= xs[n - 1] {
            lut[x] = ys[n - 1].round().clamp(0.0, 255.0) as u8;
        } else {
            let mut seg = 0;
            for i in 0..n - 1 {
                if xf >= xs[i] && xf <= xs[i + 1] {
                    seg = i;
                    break;
                }
            }
            let h = (xs[seg + 1] - xs[seg]).max(1.0);
            let t = (xf - xs[seg]) / h;
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            let y = h00 * ys[seg] + h10 * h * m[seg] + h01 * ys[seg + 1] + h11 * h * m[seg + 1];
            lut[x] = y.round().clamp(0.0, 255.0) as u8;
        }
    }
    lut
}

/// Applies RGB + R/G/B curve spline LUTs to `surf` respecting active selection.
pub fn apply_curves_luts(surf: &mut Surface, luts: &[[u8; 256]; 4], has_sel: bool, sel: &Mask8) {
    for y in 0..surf.h {
        for x in 0..surf.w {
            let w = sel_w(has_sel, sel, x, y);
            if w == 0 { continue; }
            let p = surf.get_pixel(x, y);
            let nr = luts[1][luts[0][p.r as usize] as usize];
            let ng = luts[2][luts[0][p.g as usize] as usize];
            let nb = luts[3][luts[0][p.b as usize] as usize];
            surf.set_pixel(x, y, Rgba8::new(lerp_u8(p.r, nr, w), lerp_u8(p.g, ng, w), lerp_u8(p.b, nb, w), p.a));
        }
    }
}
