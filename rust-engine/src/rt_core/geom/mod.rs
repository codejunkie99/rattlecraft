// AUTO-GENERATED from crates/geom (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Fixed-point 2D geometry, bounding rectangles, tiles, Bezier evaluation,
/// integer trigonometry, and viewport math for RattleCraft (L0).

pub const TILE_SIZE: u32 = 256;
pub const MAX_DIM: u32 = 16384;
pub const FP_SCALE: u32 = 10000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UPoint {
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileCoord {
    pub tx: u32,
    pub ty: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Anchor for Canvas Size resizing (0..=2 on each axis: Left/Center/Right, Top/Middle/Bottom).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    pub ax: u8,
    pub ay: u8,
}

impl Point {
    pub fn new(x: i32, y: i32) -> Point {
        Point { x, y }
    }
}

impl Rect {
    pub fn new(x: u32, y: u32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn empty() -> Rect {
        Rect { x: 0, y: 0, w: 0, h: 0 }
    }

    pub fn is_empty(self) -> bool {
        self.w == 0 || self.h == 0
    }
}

pub fn min_u32(a: u32, b: u32) -> u32
{
    if a < b { a } else { b }
}

pub fn max_u32(a: u32, b: u32) -> u32
{
    if a > b { a } else { b }
}

pub fn clamp_u32(v: u32, lo: u32, hi: u32) -> u32
{
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

pub fn clamp_i32(v: i32, lo: i32, hi: i32) -> i32 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

pub fn abs_i32(v: i32) -> u32 {
    if v < 0 {
        let wide: i64 = 0i64 - (v as i64);
        wide as u32
    } else {
        v as u32
    }
}

pub fn abs_diff_u32(a: u32, b: u32) -> u32
{
    if a >= b { a - b } else { b - a }
}

/// Clamps `r` to fit inside `[0, doc_w] x [0, doc_h]`.
pub fn clamp_rect(doc_w: u32, doc_h: u32, r: Rect) -> Rect
{
    let x = min_u32(r.x, doc_w);
    let y = min_u32(r.y, doc_h);
    let w = min_u32(r.w, doc_w - x);
    let h = min_u32(r.h, doc_h - y);
    Rect { x, y, w, h }
}

/// Intersection of two rectangles (empty if disjoint).
pub fn intersect_rect(a: Rect, b: Rect) -> Rect {
    let ax2 = (a.x as u64) + (a.w as u64);
    let ay2 = (a.y as u64) + (a.h as u64);
    let bx2 = (b.x as u64) + (b.w as u64);
    let by2 = (b.y as u64) + (b.h as u64);
    let x1 = max_u32(a.x, b.x) as u64;
    let y1 = max_u32(a.y, b.y) as u64;
    let x2 = if ax2 < bx2 { ax2 } else { bx2 };
    let y2 = if ay2 < by2 { ay2 } else { by2 };
    if x2 <= x1 || y2 <= y1 {
        Rect::empty()
    } else {
        Rect {
            x: x1 as u32,
            y: y1 as u32,
            w: (x2 - x1) as u32,
            h: (y2 - y1) as u32,
        }
    }
}

/// Bounding union of two rectangles.
pub fn union_rect(a: Rect, b: Rect) -> Rect {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    let ax2 = (a.x as u64) + (a.w as u64);
    let ay2 = (a.y as u64) + (a.h as u64);
    let bx2 = (b.x as u64) + (b.w as u64);
    let by2 = (b.y as u64) + (b.h as u64);
    let x1 = min_u32(a.x, b.x) as u64;
    let y1 = min_u32(a.y, b.y) as u64;
    let x2 = if ax2 > bx2 { ax2 } else { bx2 };
    let y2 = if ay2 > by2 { ay2 } else { by2 };
    let w = if x2 - x1 > 4294967295u64 { 4294967295u32 } else { (x2 - x1) as u32 };
    let h = if y2 - y1 > 4294967295u64 { 4294967295u32 } else { (y2 - y1) as u32 };
    Rect { x: x1 as u32, y: y1 as u32, w, h }
}

pub fn point_in_rect(px: u32, py: u32, r: Rect) -> bool {
    px >= r.x && py >= r.y && (px as u64) < (r.x as u64) + (r.w as u64) && (py as u64) < (r.y as u64) + (r.h as u64)
}

pub fn tile_of_pixel(x: u32, y: u32) -> TileCoord {
    TileCoord {
        tx: x / TILE_SIZE,
        ty: y / TILE_SIZE,
    }
}

/// The largest coordinate of a command, in pixels. A point farther away is moved to this limit, so
/// sums and differences of two coordinates fit in 32 bits, and their products fit in 64 bits.
pub const MAX_COORD: i32 = 1048576;

/// Limits a pixel coordinate to `-MAX_COORD..=MAX_COORD`.
pub fn canvas_coord(v: i32) -> i32 {
    clamp_i32(v, 0 - MAX_COORD, MAX_COORD)
}

/// The same limit for a coordinate in 1/16 pixel.
pub fn canvas_coord_x16(v: i32) -> i32 {
    clamp_i32(v, 0 - MAX_COORD * 16, MAX_COORD * 16)
}

pub fn tiles_needed(dim: u32) -> u32 {
    if dim == 0 {
        0
    } else {
        ((dim - 1) / TILE_SIZE) + 1
    }
}

pub fn isqrt_u64(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// Computes `(dx, dy)` offset when resizing a canvas from `(old_w, old_h)` to `(new_w, new_h)`
/// with anchor `ax, ay` in `0..=2`.
pub fn canvas_resize_offset(old_w: u32, old_h: u32, new_w: u32, new_h: u32, anchor: Anchor) -> Point {
    let dw: i64 = (new_w as i64) - (old_w as i64);
    let dh: i64 = (new_h as i64) - (old_h as i64);
    let ox: i64 = if anchor.ax == 0 {
        0
    } else if anchor.ax == 1 {
        dw / 2
    } else {
        dw
    };
    let oy: i64 = if anchor.ay == 0 {
        0
    } else if anchor.ay == 1 {
        dh / 2
    } else {
        dh
    };
    Point { x: ox as i32, y: oy as i32 }
}

/// Integer quarter-sine LUT (0..=90 degrees in 1-degree steps, scaled by 10000).
fn sin_deg_q1(deg: u32) -> i32 {
    let d = if deg > 90 { 90 } else { deg };
    // Bhaskara I approximation: sin(x) ~ 4x(180-x) / (40500 - x(180-x)), error < 0.0016
    let num: u64 = 4u64 * (d as u64) * (180u64 - (d as u64)) * 10000u64;
    let den: u64 = 40500u64 - (d as u64) * (180u64 - (d as u64));
    if den == 0 { 0 } else { ((num + den / 2) / den) as i32 }
}

/// Fixed-point sine for angle in degrees, scaled by 10000 (-10000..=10000).
pub fn sin_deg_fp(deg: i32) -> i32 {
    let mut a = deg % 360;
    if a < 0 {
        a += 360;
    }
    let u = a as u32;
    if u <= 90 {
        sin_deg_q1(u)
    } else if u <= 180 {
        sin_deg_q1(180 - u)
    } else if u <= 270 {
        0 - sin_deg_q1(u - 180)
    } else {
        0 - sin_deg_q1(360 - u)
    }
}

/// Fixed-point cosine for angle in degrees, scaled by 10000 (-10000..=10000).
pub fn cos_deg_fp(deg: i32) -> i32 {
    sin_deg_fp(deg + 90)
}

/// Linear interpolation in 0..=10000 fixed-point parameter `t`.
pub fn lerp_i32_fp(a: i32, b: i32, t_fp: u32) -> i32 {
    let t = clamp_u32(t_fp, 0, FP_SCALE) as i64;
    let inv = (FP_SCALE as i64) - t;
    let num = (a as i64) * inv + (b as i64) * t;
    (num / (FP_SCALE as i64)) as i32
}

/// De Casteljau cubic Bezier evaluation at `t_fp` in `0..=10000`.
pub fn eval_cubic_bezier(p0: Point, p1: Point, p2: Point, p3: Point, t_fp: u32) -> Point {
    let t = clamp_u32(t_fp, 0, FP_SCALE);
    let q0x = lerp_i32_fp(p0.x, p1.x, t);
    let q0y = lerp_i32_fp(p0.y, p1.y, t);
    let q1x = lerp_i32_fp(p1.x, p2.x, t);
    let q1y = lerp_i32_fp(p1.y, p2.y, t);
    let q2x = lerp_i32_fp(p2.x, p3.x, t);
    let q2y = lerp_i32_fp(p2.y, p3.y, t);
    let r0x = lerp_i32_fp(q0x, q1x, t);
    let r0y = lerp_i32_fp(q0y, q1y, t);
    let r1x = lerp_i32_fp(q1x, q2x, t);
    let r1y = lerp_i32_fp(q1y, q2y, t);
    Point {
        x: lerp_i32_fp(r0x, r1x, t),
        y: lerp_i32_fp(r0y, r1y, t),
    }
}

/// Computes source nearest-neighbor pixel coordinate inside `[0, src_dim - 1]`.
pub fn nearest_coord(dst_idx: u32, dst_dim: u32, src_dim: u32) -> u32
{
    let raw = ((dst_idx as u64) * (src_dim as u64)) / (dst_dim as u64);
    if raw >= (src_dim as u64) {
        src_dim - 1
    } else {
        raw as u32
    }
}

/// Computes zoom-to-fit scale factor (in basis points, 10000 = 100%), clamped to `100..=640000`.
pub fn fit_zoom_bp(doc_w: u32, doc_h: u32, view_w: u32, view_h: u32) -> u32 {
    if doc_w == 0 || doc_h == 0 || view_w == 0 || view_h == 0 {
        return 10000;
    }
    let zw = ((view_w as u64) * 10000u64) / (doc_w as u64);
    let zh = ((view_h as u64) * 10000u64) / (doc_h as u64);
    let z = if zw < zh { zw } else { zh };
    let z32 = if z > 640000u64 { 640000u32 } else { z as u32 };
    clamp_u32(z32, 100, 640000)
}

/// Bilinear interpolation weights summing strictly to 65536 (`256 * 256`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BilinearSample {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    pub w00: u32,
    pub w10: u32,
    pub w01: u32,
    pub w11: u32,
}

pub fn bilinear_sample(dst_x: u32, dst_y: u32, dst_w: u32, dst_h: u32, src_w: u32, src_h: u32) -> BilinearSample {
    if dst_w == 0 || dst_h == 0 || src_w == 0 || src_h == 0 {
        return BilinearSample { x0: 0, y0: 0, x1: 0, y1: 0, w00: 65536, w10: 0, w01: 0, w11: 0 };
    }
    let fx256: u64 = if src_w == 1 || dst_w == 1 {
        0
    } else {
        ((dst_x as u64) * ((src_w - 1) as u64) * 256u64) / ((dst_w - 1) as u64)
    };
    let fy256: u64 = if src_h == 1 || dst_h == 1 {
        0
    } else {
        ((dst_y as u64) * ((src_h - 1) as u64) * 256u64) / ((dst_h - 1) as u64)
    };
    let x0 = min_u32((fx256 / 256u64) as u32, src_w - 1);
    let y0 = min_u32((fy256 / 256u64) as u32, src_h - 1);
    let x1 = min_u32(x0 + 1, src_w - 1);
    let y1 = min_u32(y0 + 1, src_h - 1);
    let tx = (fx256 % 256u64) as u32;
    let ty = (fy256 % 256u64) as u32;
    let ix = 256u32 - tx;
    let iy = 256u32 - ty;
    BilinearSample {
        x0,
        y0,
        x1,
        y1,
        w00: ix * iy,
        w10: tx * iy,
        w01: ix * ty,
        w11: tx * ty,
    }
}
