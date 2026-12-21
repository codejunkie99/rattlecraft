//! Thin safe-Rust adapter (`#![forbid(unsafe_code)]`) delegating all pixel/geometry/spline
//! kernels directly to pure Rattle `crate::rt_core::protools` (`crates/protools/src/lib.rt`).

use crate::rt_core::color::Rgba8;
use crate::rt_core::protools as rt;
use crate::rt_core::raster::{Mask8, Surface};

pub use crate::rt_core::protools::{
    healing_brush_stroke, patch_selection, red_eye_remove, spot_healing_stroke,
};

#[inline]
fn f_to_x16(v: f32) -> i32 {
    (v * 16.0).round() as i32
}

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

impl BrushDynamics {
    fn to_fp(self) -> rt::BrushDynamicsFp {
        rt::BrushDynamicsFp {
            spacing_pct: self.spacing_pct,
            size_jitter_pct: self.size_jitter_pct,
            angle_jitter_deg: self.angle_jitter_deg,
            scatter_px: self.scatter_px,
            flow_pct: self.flow_pct,
            roundness_pct: self.roundness_pct,
            angle_deg_x10: (self.angle_deg * 10.0).round() as i32,
            wet_pct: self.wet_pct,
            load_pct: self.load_pct,
            mix_pct: self.mix_pct,
        }
    }
}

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
    rt::apply_dynamic_brush_segment(
        surf,
        f_to_x16(ax),
        f_to_x16(ay),
        f_to_x16(bx),
        f_to_x16(by),
        radius,
        hardness_pct,
        opacity,
        color,
        dyn_cfg.to_fp(),
        seed,
        has_sel,
        sel,
    );
}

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
    rt::mixer_brush_stroke(
        surf,
        f_to_x16(ax),
        f_to_x16(ay),
        f_to_x16(bx),
        f_to_x16(by),
        radius,
        reservoir,
        fg,
        dyn_cfg.to_fp(),
        has_sel,
        sel,
    );
}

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
    rt::art_history_stroke(
        surf,
        history_snap,
        f_to_x16(ax),
        f_to_x16(ay),
        f_to_x16(bx),
        f_to_x16(by),
        radius,
        seed,
        has_sel,
        sel,
    );
}

pub use crate::rt_core::protools::color_replacement_stroke;

pub fn magnetic_lasso_snap(surf: &Surface, x: f32, y: f32, search_radius: i32) -> (f32, f32) {
    let pt = rt::magnetic_lasso_snap(surf, f_to_x16(x), f_to_x16(y), search_radius);
    (pt.x as f32 / 16.0, pt.y as f32 / 16.0)
}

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
    fn to_fp(self) -> rt::TransformParamsFp {
        rt::TransformParamsFp {
            tx_x16: f_to_x16(self.tx),
            ty_x16: f_to_x16(self.ty),
            scale_x_fp: (self.scale_x * 10000.0).round() as i32,
            scale_y_fp: (self.scale_y * 10000.0).round() as i32,
            rotate_x10: (self.rotate_deg * 10.0).round() as i32,
            skew_x_x10: (self.skew_x_deg * 10.0).round() as i32,
            flip_h: self.flip_h,
            flip_v: self.flip_v,
        }
    }

    pub fn is_identity(self) -> bool {
        self.to_fp().is_identity()
    }
}

pub fn apply_free_transform(src: &Surface, out_w: u32, out_h: u32, tf: TransformParams) -> Surface {
    rt::apply_free_transform(src, out_w, out_h, tf.to_fp())
}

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

    fn to_fp(self) -> rt::BezierNodeFp {
        rt::BezierNodeFp {
            x_x16: f_to_x16(self.x),
            y_x16: f_to_x16(self.y),
            in_dx_x16: f_to_x16(self.in_dx),
            in_dy_x16: f_to_x16(self.in_dy),
            out_dx_x16: f_to_x16(self.out_dx),
            out_dy_x16: f_to_x16(self.out_dy),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VectorPath {
    pub name: String,
    pub nodes: Vec<BezierNode>,
    pub closed: bool,
}

impl VectorPath {
    fn nodes_fp(&self) -> Vec<rt::BezierNodeFp> {
        self.nodes.iter().map(|n| n.to_fp()).collect()
    }

    pub fn flatten(&self, steps_per_seg: usize) -> Vec<(f32, f32)> {
        let poly = rt::flatten_cubic_bezier(&self.nodes_fp(), self.closed, steps_per_seg as u32);
        poly.xs_x16
            .into_iter()
            .zip(poly.ys_x16)
            .map(|(x, y)| (x as f32 / 16.0, y as f32 / 16.0))
            .collect()
    }

    pub fn stroke(&self, surf: &mut Surface, color: Rgba8, radius: u32, has_sel: bool, sel: &Mask8) {
        rt::stroke_bezier_path(surf, &self.nodes_fp(), self.closed, color, radius, has_sel, sel);
    }

    pub fn fill(&self, surf: &mut Surface, color: Rgba8, has_sel: bool, sel: &Mask8) {
        rt::fill_bezier_path(surf, &self.nodes_fp(), self.closed, color, has_sel, sel);
    }

    pub fn to_mask(&self, w: u32, h: u32) -> Mask8 {
        rt::bezier_to_mask(w, h, &self.nodes_fp(), self.closed)
    }
}

pub fn build_curves_lut(raw_pts: &[(u8, u8)]) -> [u8; 256] {
    let xs: Vec<u8> = raw_pts.iter().map(|p| p.0).collect();
    let ys: Vec<u8> = raw_pts.iter().map(|p| p.1).collect();
    let v = rt::build_curves_lut(&xs, &ys);
    let mut out = [0u8; 256];
    for i in 0..256.min(v.len()) {
        out[i] = v[i];
    }
    out
}

pub fn apply_curves_luts(surf: &mut Surface, luts: &[[u8; 256]; 4], has_sel: bool, sel: &Mask8) {
    rt::apply_curves_luts(surf, &luts[0], &luts[1], &luts[2], &luts[3], has_sel, sel);
}
