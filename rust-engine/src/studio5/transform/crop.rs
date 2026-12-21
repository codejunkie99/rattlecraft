//! Crop, trim, reveal all, straighten, perspective crop, and the overlay lines of the crop tool.

use serde_json::{Value, json};

use super::geometry::{DocumentChange, change_document, turn_matrix};
use super::matrix::{Mat3, Quad, bounds, rect_quad};
use super::resample::{Options, check_size};
use crate::rt_core::color::Rgba8;
use crate::session::StudioSession;

/// One crop. `x`, `y`, `w` and `h` describe the crop box before its turn.
#[derive(Clone, Debug)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Clockwise turn of the crop box around its centre, in degrees.
    pub angle: f64,
    /// Remove the layer pixels outside of the crop box.
    pub delete: bool,
    /// The size of the result in pixels. `None` keeps the scale of the image.
    pub output: Option<(u32, u32)>,
    pub options: Options,
}

pub(super) fn size_json(session: &StudioSession) -> Value {
    json!({"ok": true, "width": session.doc.w, "height": session.doc.h, "resolution": super::resolution(session)})
}

/// Crops the document and moves all of its data.
pub fn crop(session: &mut StudioSession, label: &str, c: &Crop) -> Result<Value, String> {
    if ![c.x, c.y, c.w, c.h, c.angle].iter().all(|v| v.is_finite()) || c.w < 1.0 || c.h < 1.0 {
        return Err("The crop box must be at least 1 x 1 pixel".into());
    }
    let (w, h) = c.output.unwrap_or((c.w.round().clamp(1.0, 1e9) as u32, c.h.round().clamp(1.0, 1e9) as u32));
    check_size(w, h)?;
    let quad = Mat3::rotate_deg(c.angle).about(c.x + c.w / 2.0, c.y + c.h / 2.0).apply_quad(&rect_quad(c.x, c.y, c.x + c.w, c.y + c.h));
    let b = bounds(&quad);
    if b.0 >= session.doc.w as f64 || b.1 >= session.doc.h as f64 || b.2 <= 0.0 || b.3 <= 0.0 {
        return Err("The crop box is outside of the canvas".into());
    }
    let matrix = Mat3::translate(-(c.x + c.w / 2.0), -(c.y + c.h / 2.0))
        .then(&Mat3::rotate_deg(-c.angle))
        .then(&Mat3::scale(w as f64 / c.w, h as f64 / c.h))
        .then(&Mat3::translate(w as f64 / 2.0, h as f64 / 2.0));
    let change = DocumentChange { options: c.options, keep_outside: !c.delete, ..DocumentChange::new(matrix, w, h) };
    change_document(session, label, &change)?;
    Ok(size_json(session))
}

/// The largest box with the proportion `ratio` (width / height) inside of a box, with the same
/// centre.
pub fn fit_ratio(b: (f64, f64, f64, f64), ratio: f64) -> (f64, f64, f64, f64) {
    let (w, h) = (b.2 - b.0, b.3 - b.1);
    if !(ratio > 0.0) || !ratio.is_finite() || w <= 0.0 || h <= 0.0 {
        return b;
    }
    let (nw, nh) = if w / h > ratio { (h * ratio, h) } else { (w, w / ratio) };
    let (cx, cy) = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
    (cx - nw / 2.0, cy - nh / 2.0, cx + nw / 2.0, cy + nh / 2.0)
}

/// A crop preset: a proportion, or a size in pixels with a resolution.
pub struct Preset {
    pub name: &'static str,
    /// Width and height as a proportion.
    pub ratio: Option<(f64, f64)>,
    /// Width and height in pixels, and pixels per inch.
    pub size: Option<(u32, u32, f64)>,
}

const fn ratio(name: &'static str, w: f64, h: f64) -> Preset {
    Preset { name, ratio: Some((w, h)), size: None }
}

const fn size(name: &'static str, w: u32, h: u32, ppi: f64) -> Preset {
    Preset { name, ratio: None, size: Some((w, h, ppi)) }
}

/// The presets of the crop tool. "none" has no limit, "original" uses the canvas proportion.
pub const PRESETS: &[Preset] = &[
    Preset { name: "none", ratio: None, size: None },
    Preset { name: "original", ratio: None, size: None },
    ratio("1:1", 1.0, 1.0),
    ratio("4:5", 4.0, 5.0),
    ratio("5:7", 5.0, 7.0),
    ratio("2:3", 2.0, 3.0),
    ratio("3:2", 3.0, 2.0),
    ratio("4:3", 4.0, 3.0),
    ratio("16:9", 16.0, 9.0),
    ratio("9:16", 9.0, 16.0),
    size("4x5in300", 1200, 1500, 300.0),
    size("5x7in300", 1500, 2100, 300.0),
    size("8x10in300", 2400, 3000, 300.0),
    size("letter300", 2550, 3300, 300.0),
    size("a4at300", 2480, 3508, 300.0),
    size("1920x1080", 1920, 1080, 72.0),
    size("1080x1080", 1080, 1080, 72.0),
];
pub const PRESET_NAMES: &[&str] = &[
    "none",
    "original",
    "1:1",
    "4:5",
    "5:7",
    "2:3",
    "3:2",
    "4:3",
    "16:9",
    "9:16",
    "4x5in300",
    "5x7in300",
    "8x10in300",
    "letter300",
    "a4at300",
    "1920x1080",
    "1080x1080",
];

/// The dark area around the crop box in the user interface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shield {
    pub on: bool,
    pub color: Rgba8,
    /// 0 to 1.
    pub opacity: f32,
}

impl Default for Shield {
    fn default() -> Self {
        Self { on: true, color: Rgba8::black(), opacity: 0.75 }
    }
}

impl Shield {
    /// The four rectangles `(x0, y0, x1, y1)` between the canvas and an upright crop box.
    pub fn areas(canvas: (f64, f64), b: (f64, f64, f64, f64)) -> [(f64, f64, f64, f64); 4] {
        let (x0, x1) = (b.0.clamp(0.0, canvas.0), b.2.clamp(0.0, canvas.0));
        let (y0, y1) = (b.1.clamp(0.0, canvas.1), b.3.clamp(0.0, canvas.1));
        [(0.0, 0.0, canvas.0, y0), (0.0, y1, canvas.0, canvas.1), (0.0, y0, x0, y1), (x1, y0, canvas.0, y1)]
    }
}

/// The guide lines inside of the crop box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    Thirds,
    Grid,
    Diagonal,
    Triangle,
    GoldenRatio,
    GoldenSpiral,
}

pub const OVERLAY_NAMES: &[&str] = &["thirds", "grid", "diagonal", "triangle", "goldenRatio", "goldenSpiral"];

impl Overlay {
    pub fn parse(name: &str) -> Option<Overlay> {
        use Overlay::*;
        let all = [Thirds, Grid, Diagonal, Triangle, GoldenRatio, GoldenSpiral];
        OVERLAY_NAMES.iter().position(|n| *n == name).map(|i| all[i])
    }
}

/// The lines of an overlay in the box `(x0, y0, x1, y1)`. `orientation` from 0 to 3 mirrors the
/// triangle and the spiral: bit 0 is horizontal, bit 1 is vertical.
pub fn overlay_lines(kind: Overlay, b: (f64, f64, f64, f64), orientation: u8) -> Vec<Vec<(f64, f64)>> {
    let mut out: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut cross = |list: &[f64]| {
        for &t in list {
            out.push(vec![(t, 0.0), (t, 1.0)]);
            out.push(vec![(0.0, t), (1.0, t)]);
        }
    };
    let (w, h) = (b.2 - b.0, b.3 - b.1);
    let golden = (5f64.sqrt() - 1.0) / 2.0;
    match kind {
        Overlay::Thirds => cross(&[1.0 / 3.0, 2.0 / 3.0]),
        Overlay::GoldenRatio => cross(&[1.0 - golden, golden]),
        Overlay::Grid => cross(&(1..8).map(|i| i as f64 / 8.0).collect::<Vec<_>>()),
        Overlay::Diagonal => {
            // Lines at 45 degrees from each corner.
            let s = w.min(h);
            let (dx, dy) = (s / w, s / h);
            out = vec![
                vec![(0.0, 0.0), (dx, dy)],
                vec![(1.0, 0.0), (1.0 - dx, dy)],
                vec![(1.0, 1.0), (1.0 - dx, 1.0 - dy)],
                vec![(0.0, 1.0), (dx, 1.0 - dy)],
            ];
        }
        Overlay::Triangle => {
            // The diagonal, and a line from each other corner at a right angle to it.
            let t = w * w / (w * w + h * h);
            out = vec![vec![(0.0, 1.0), (1.0, 0.0)], vec![(0.0, 0.0), (1.0 - t, t)], vec![(1.0, 1.0), (t, 1.0 - t)]];
        }
        Overlay::GoldenSpiral => {
            // Quarter circles in squares that become smaller by the golden ratio.
            let (mut x, mut y, mut rw, mut rh) = (0.0, 0.0, 1.0, golden);
            let mut line = Vec::new();
            for i in 0..10 {
                let s = f64::min(rw, rh);
                let (cx, cy, start) = match i % 4 {
                    0 => (x + s, y + s, 180.0),
                    1 => (x + rw - s, y + s, 270.0),
                    2 => (x + rw - s, y + rh - s, 0.0),
                    _ => (x + s, y + rh - s, 90.0),
                };
                for k in 0..=16 {
                    let a = f64::to_radians(start + 90.0 * k as f64 / 16.0);
                    line.push((cx + s * a.cos(), (cy + s * a.sin()) / golden));
                }
                match i % 4 {
                    0 => (x, rw) = (x + s, rw - s),
                    1 => (y, rh) = (y + s, rh - s),
                    2 => rw -= s,
                    _ => rh -= s,
                }
            }
            out.push(line);
        }
    }
    let turn = matches!(kind, Overlay::Triangle | Overlay::GoldenSpiral);
    for p in out.iter_mut().flatten() {
        let x = if turn && orientation & 1 != 0 { 1.0 - p.0 } else { p.0 };
        let y = if turn && orientation & 2 != 0 { 1.0 - p.1 } else { p.1 };
        *p = (b.0 + x * w, b.1 + y * h);
    }
    out
}

/// The part of the image that [`trim`] removes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrimBase {
    Transparent,
    TopLeftColor,
    BottomRightColor,
}

/// The box that stays after a trim: `(x, y, w, h)`. `sides` are top, bottom, left and right.
pub fn trim_box(session: &StudioSession, base: TrimBase, tolerance: u8, sides: [bool; 4]) -> Option<(u32, u32, u32, u32)> {
    let flat = session.composite_output();
    let (w, h) = (flat.w as usize, flat.h as usize);
    let key: [u8; 4] = match base {
        TrimBase::Transparent => [0; 4],
        TrimBase::TopLeftColor => flat.data[..4].try_into().ok()?,
        TrimBase::BottomRightColor => flat.data[(w * h - 1) * 4..w * h * 4].try_into().ok()?,
    };
    let differs = |p: &[u8]| match base {
        TrimBase::Transparent => p[3] > tolerance,
        _ => (p[3] != 0 || key[3] != 0) && p.iter().zip(&key).any(|(a, b)| a.abs_diff(*b) > tolerance),
    };
    let rows: Vec<Option<(usize, usize)>> = flat
        .data
        .chunks(w * 4)
        .take(h)
        .map(|r| {
            let first = r.chunks(4).position(differs)?;
            Some((first, w - 1 - r.chunks(4).rev().position(differs)?))
        })
        .collect();
    let top = rows.iter().position(|r| r.is_some())?;
    let bottom = rows.iter().rposition(|r| r.is_some())?;
    let (left, right) = rows.iter().flatten().fold((w, 0), |b, r| (b.0.min(r.0), b.1.max(r.1)));
    let (x0, y0) = (if sides[2] { left } else { 0 }, if sides[0] { top } else { 0 });
    let (x1, y1) = (if sides[3] { right + 1 } else { w }, if sides[1] { bottom + 1 } else { h });
    Some((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// Makes the canvas large enough for all layer pixels.
pub fn reveal_all(session: &mut StudioSession) -> Result<Value, String> {
    let (w, h) = (session.doc.w as f64, session.doc.h as f64);
    let b = session
        .doc
        .layers
        .iter()
        .filter_map(super::free::layer_bounds)
        .fold((0.0, 0.0, w, h), |b: (f64, f64, f64, f64), l| (b.0.min(l.0), b.1.min(l.1), b.2.max(l.2), b.3.max(l.3)));
    let (nw, nh) = (b.2 - b.0, b.3 - b.1);
    if nw > crate::rt_core::geom::MAX_DIM as f64 || nh > crate::rt_core::geom::MAX_DIM as f64 {
        return Err(format!("The canvas would have {nw} x {nh} pixels. The limit is {} for each side", crate::rt_core::geom::MAX_DIM));
    }
    let changed = (nw, nh) != (w, h);
    if changed {
        change_document(session, "Reveal All", &DocumentChange::new(Mat3::translate(-b.0, -b.1), nw as u32, nh as u32))?;
    }
    let mut v = size_json(session);
    v["changed"] = json!(changed);
    Ok(v)
}

/// The angle that makes a line horizontal or vertical, from -45 to 45 degrees.
pub fn straighten_angle(a: (f64, f64), b: (f64, f64)) -> Option<f64> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    if !(dx.hypot(dy) >= 1.0) || !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    let deg = dy.atan2(dx).to_degrees();
    Some((deg / 90.0).round() * 90.0 - deg)
}

/// The largest box with the canvas proportion that has no empty corner after a turn.
pub fn inner_size(w: f64, h: f64, deg: f64) -> (f64, f64) {
    let (s, c) = deg.to_radians().sin_cos();
    let (s, c) = (s.abs(), c.abs());
    let k = (w / (w * c + h * s)).min(h / (w * s + h * c));
    (w * k, h * k)
}

/// Turns the document. With `cut` the canvas becomes the largest box without empty corners.
pub fn turn(session: &mut StudioSession, label: &str, deg: f64, cut: bool, options: Options) -> Result<Value, String> {
    let (w, h) = (session.doc.w, session.doc.h);
    if cut {
        let (iw, ih) = inner_size(w as f64, h as f64, deg);
        let (nw, nh) = ((iw + 1e-6).floor().max(1.0), (ih + 1e-6).floor().max(1.0));
        let c = Crop { x: (w as f64 - nw) / 2.0, y: (h as f64 - nh) / 2.0, w: nw, h: nh, angle: -deg, delete: true, output: None, options };
        return crop(session, label, &c);
    }
    let (m, nw, nh) = turn_matrix(w, h, deg, true);
    change_document(session, label, &DocumentChange { options, ..DocumentChange::new(m, nw, nh) })?;
    Ok(size_json(session))
}

/// The proportion (width / height) of the flat rectangle that a photo shows as `q`. The method
/// uses the two vanishing points and the centre of the photo as the optical axis. If the
/// geometry gives no solution, the function uses the mean lengths of the sides.
pub fn rectangle_ratio(q: &Quad, centre: (f64, f64)) -> f64 {
    let side = |a: usize, b: usize| (q[a].0 - q[b].0).hypot(q[a].1 - q[b].1);
    let mean = (side(0, 1) + side(3, 2)) / (side(0, 3) + side(1, 2)).max(1e-9);
    let p: Vec<[f64; 3]> = [0, 1, 3, 2].iter().map(|i| [q[*i].0 - centre.0, q[*i].1 - centre.1, 1.0]).collect();
    let cross = |a: &[f64; 3], b: &[f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: &[f64; 3], b: &[f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let d2 = dot(&cross(&p[1], &p[3]), &p[2]);
    let d3 = dot(&cross(&p[2], &p[3]), &p[1]);
    if d2.abs() < 1e-9 || d3.abs() < 1e-9 {
        return mean;
    }
    let k2 = dot(&cross(&p[0], &p[3]), &p[2]) / d2;
    let k3 = dot(&cross(&p[0], &p[3]), &p[1]) / d3;
    let n2: [f64; 3] = std::array::from_fn(|i| k2 * p[1][i] - p[0][i]);
    let n3: [f64; 3] = std::array::from_fn(|i| k3 * p[2][i] - p[0][i]);
    if n2[2].abs() < 1e-6 || n3[2].abs() < 1e-6 {
        return mean;
    }
    let f2 = -(n2[0] * n3[0] + n2[1] * n3[1]) / (n2[2] * n3[2]);
    if !(f2 > 1.0) || !f2.is_finite() {
        return mean;
    }
    let len = |n: &[f64; 3]| (n[0] * n[0] + n[1] * n[1]) / f2 + n[2] * n[2];
    let r = (len(&n2) / len(&n3)).sqrt();
    if r.is_finite() && r > mean / 3.0 && r < mean * 3.0 { r } else { mean }
}

/// Crops to four corners and makes the shape a rectangle.
pub fn perspective_crop(session: &mut StudioSession, q: &Quad, size: Option<(u32, u32)>, options: Options) -> Result<Value, String> {
    let (cw, ch) = (session.doc.w as f64, session.doc.h as f64);
    let side = |a: usize, b: usize| (q[a].0 - q[b].0).hypot(q[a].1 - q[b].1);
    let (w, h) = match size {
        Some(s) => s,
        None => {
            // Keep the longest side of the source, so the result loses no detail.
            let ratio = rectangle_ratio(q, (cw / 2.0, ch / 2.0));
            let (w, h) = (side(0, 1).max(side(3, 2)), side(0, 3).max(side(1, 2)));
            let (w, h) = if w / ratio >= h { (w, w / ratio) } else { (h * ratio, h) };
            (w.round().clamp(1.0, 1e9) as u32, h.round().clamp(1.0, 1e9) as u32)
        }
    };
    check_size(w, h)?;
    let matrix = Mat3::quad_to_quad(q, &rect_quad(0.0, 0.0, w as f64, h as f64))?;
    let b = bounds(q);
    if b.0 >= cw || b.1 >= ch || b.2 <= 0.0 || b.3 <= 0.0 {
        return Err("The corners are outside of the canvas".into());
    }
    change_document(session, "Perspective Crop", &DocumentChange { options, keep_outside: false, ..DocumentChange::new(matrix, w, h) })?;
    Ok(size_json(session))
}
