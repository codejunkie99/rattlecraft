//! Brush strokes for the `paint_stroke` tool.
//!
//! The module stamps the dabs of the engine brush into a coverage buffer, and then draws the
//! buffer on the active layer one time. Thus the opacity applies to the complete stroke, and
//! dabs that overlap do not make the stroke darker. The selection, the locks and the undo
//! step come from `studio5::edit`.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::rt_core::color::{Rgba8, lerp_u8};
use crate::rt_core::paint::{BrushMode, BrushParams, stamp_dab};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::edit::{edit_active, mix};

pub const MAX_POINTS: usize = 10_000;
/// The largest radius of the engine brush.
pub const MAX_RADIUS: u32 = 250;
/// The limit for a coordinate. The largest document has 32768 pixels on one side.
pub const MAX_COORDINATE: i32 = 100_000;

/// The limit for the number of pixel tests in one stroke. The largest strokes run for some
/// seconds.
const MAX_WORK: u64 = 400_000_000;
const MAX_DABS: u64 = 1_000_000;

const NO_CHANGE: &str = "no change";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// A round tip with a soft edge.
    Brush,
    /// A round tip with a hard edge. It ignores the hardness.
    Pencil,
    Eraser,
}

impl Mode {
    pub const NAMES: [&'static str; 3] = ["brush", "pencil", "eraser"];

    pub fn from_name(name: &str) -> Result<Self, String> {
        match name {
            "brush" => Ok(Self::Brush),
            "pencil" => Ok(Self::Pencil),
            "eraser" => Ok(Self::Eraser),
            _ => Err(format!(
                "The mode must be one of {}",
                Self::NAMES.join(", ")
            )),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Stroke {
    /// The positions in document pixels. One position gives one dab.
    pub points: Vec<(f64, f64)>,
    pub mode: Mode,
    pub radius: u32,
    /// Percent. 100 gives a hard edge.
    pub hardness: u8,
    /// The strength of the complete stroke in percent.
    pub opacity: u8,
    /// The strength of one dab in percent. Dabs that overlap become stronger.
    pub flow: u8,
    /// The distance between two dabs in percent of the radius.
    pub spacing: u8,
    /// `None` uses the foreground color of the session.
    pub color: Option<Rgba8>,
}

/// A rectangle in layer pixels. The end is not included.
#[derive(Clone, Copy)]
struct Area {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

/// Paints on the active layer and describes the result. A stroke that changes no pixel does
/// not add an undo step.
pub fn paint(
    session: &mut StudioSession,
    stroke: &Stroke,
    cancelled: &AtomicBool,
) -> Result<Value, String> {
    check(stroke)?;
    let index = session.active_layer_idx();
    let layer = session
        .doc
        .layers
        .get(index)
        .ok_or("The document has no layer")?;
    let (layer_id, name) = (layer.id, session.layer_name(index));
    let offset = (layer.offset_x, layer.offset_y);
    let keep_alpha = layer.flags.alpha_lock;
    let (width, height) = (layer.pixels.w, layer.pixels.h);
    let dabs = dab_centers(stroke, offset);

    let radius = i64::from(stroke.radius);
    let axis = |f: fn(&(i32, i32)) -> i32, size: u32| {
        let low = dabs.iter().map(f).min().map_or(0, i64::from) - radius;
        let high = dabs.iter().map(f).max().map_or(0, i64::from) + radius + 1;
        (
            low.clamp(0, i64::from(size)),
            high.clamp(0, i64::from(size)),
        )
    };
    let ((left, right), (top, bottom)) = (axis(|p| p.0, width), axis(|p| p.1, height));
    let area = Area {
        left,
        top,
        right,
        bottom,
    };

    // The eraser on a layer with locked transparency paints the background color.
    let erase = stroke.mode == Mode::Eraser && !keep_alpha;
    let color = match stroke.mode {
        Mode::Eraser => Rgba8 {
            a: 255,
            ..session.background
        },
        _ => stroke.color.unwrap_or(session.foreground),
    };
    let strength = (u32::from(stroke.opacity.min(100)) * u32::from(color.a) + 50) / 100;
    let selection = Selection::new(session, area, offset);

    let mut changed = Changes::default();
    let result = edit_active(session, "Brush Stroke", |old| {
        if area.left >= area.right || area.top >= area.bottom {
            return Err(NO_CHANGE.into());
        }
        let cover = coverage(stroke, &dabs, area, cancelled)?;
        let mut new = old.clone_surface();
        for y in 0..cover.h {
            for x in 0..cover.w {
                let a = u32::from(cover.get_pixel(x, y).a);
                let w = ((a * strength + 127) / 255) as u8;
                if w == 0 {
                    continue;
                }
                let (px, py) = (area.left as u32 + x, area.top as u32 + y);
                let before = old.get_pixel(px, py);
                if erase {
                    let alpha = (u32::from(before.a) * u32::from(255 - w) + 127) / 255;
                    new.set_pixel(
                        px,
                        py,
                        Rgba8 {
                            a: alpha as u8,
                            ..before
                        },
                    );
                } else if keep_alpha {
                    let blend = |from, to| lerp_u8(from, to, w);
                    let (r, g, b) = (
                        blend(before.r, color.r),
                        blend(before.g, color.g),
                        blend(before.b, color.b),
                    );
                    if before.a > 0 {
                        new.set_pixel(px, py, Rgba8::new(r, g, b, before.a));
                    }
                } else {
                    new.blend_pixel_over(px, py, Rgba8 { a: 255, ..color }, w);
                }
                if mix(before, new.get_pixel(px, py), selection.weight(x, y)) != before {
                    changed.add(i64::from(px), i64::from(py));
                }
            }
        }
        if changed.count == 0 {
            Err(NO_CHANGE.into())
        } else {
            Ok(new)
        }
    });
    match result {
        Err(e) if e != NO_CHANGE => return Err(e),
        _ => {}
    }
    Ok(json!({
        "ok": true,
        "layer_id": layer_id,
        "layer": name,
        "dabs": dabs.len(),
        "changed_pixels": changed.count,
        "bounds": changed.bounds(offset),
    }))
}

fn check(stroke: &Stroke) -> Result<(), String> {
    let limit = f64::from(MAX_COORDINATE);
    if stroke.points.is_empty() || stroke.points.len() > MAX_POINTS {
        return Err(format!("A stroke must have 1 to {MAX_POINTS} points"));
    }
    if !stroke
        .points
        .iter()
        .all(|p| p.0.abs() <= limit && p.1.abs() <= limit)
    {
        return Err(format!(
            "A coordinate must be between -{MAX_COORDINATE} and {MAX_COORDINATE}"
        ));
    }
    if !(1..=MAX_RADIUS).contains(&stroke.radius) {
        return Err(format!("The radius must be between 1 and {MAX_RADIUS}"));
    }
    let side = u64::from(stroke.radius) * 2 + 1;
    let dabs = dab_steps(stroke) + 1;
    if dabs > MAX_DABS || dabs * side * side > MAX_WORK {
        return Err(
            "The stroke is too large. Use a shorter path, a smaller radius or a larger spacing"
                .into(),
        );
    }
    Ok(())
}

/// The distance from the first point to each point along the path.
fn distances(points: &[(f64, f64)]) -> Vec<f64> {
    let mut sum = 0.0;
    let mut out = vec![0.0];
    for pair in points.windows(2) {
        sum += (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1);
        out.push(sum);
    }
    out
}

/// The number of intervals between the dabs. The path has one dab more.
fn dab_steps(stroke: &Stroke) -> u64 {
    let total = distances(&stroke.points).last().copied().unwrap_or(0.0);
    let gap = (stroke.radius * u32::from(stroke.spacing.clamp(5, 200)) / 100).max(1);
    if total == 0.0 {
        0
    } else {
        (total / f64::from(gap)) as u64 + 1
    }
}

/// The dab centers in layer pixels, with equal distances along the complete path.
fn dab_centers(stroke: &Stroke, offset: (i32, i32)) -> Vec<(i32, i32)> {
    let points = &stroke.points;
    let at = distances(points);
    let total = at.last().copied().unwrap_or(0.0);
    let steps = dab_steps(stroke);
    // The limits keep the arithmetic of the brush in the range of `i32`. A position at the
    // limit is far outside of each layer.
    let local = |v: f64, o: i32| (v.round() - f64::from(o)).clamp(-1e6, 1e6) as i32;
    let mut segment = 0;
    (0..=steps)
        .map(|i| {
            let wanted = if steps == 0 {
                0.0
            } else {
                total * i as f64 / steps as f64
            };
            while segment + 2 < points.len() && at[segment + 1] < wanted {
                segment += 1;
            }
            let from = points[segment];
            let to = points[(segment + 1).min(points.len() - 1)];
            let length = at[(segment + 1).min(at.len() - 1)] - at[segment];
            let t = if length > 0.0 {
                ((wanted - at[segment]) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (x, y) = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            (local(x, offset.0), local(y, offset.1))
        })
        .collect()
}

/// The alpha channel of the result is the coverage of the stroke.
fn coverage(
    stroke: &Stroke,
    dabs: &[(i32, i32)],
    area: Area,
    cancelled: &AtomicBool,
) -> Result<Surface, String> {
    let mut cover = Surface::blank(
        (area.right - area.left) as u32,
        (area.bottom - area.top) as u32,
    );
    let brush = BrushParams {
        mode: if stroke.mode == Mode::Pencil {
            BrushMode::Pencil
        } else {
            BrushMode::Brush
        },
        radius: stroke.radius,
        hardness: stroke.hardness.min(100),
        opacity: 255,
        flow: ((u32::from(stroke.flow.min(100)) * 255 + 50) / 100) as u8,
        color: Rgba8::white(),
        spacing_pct: stroke.spacing,
    };
    let unused = Mask8::new(1, 1, 0);
    for (i, (x, y)) in dabs.iter().enumerate() {
        if i % 32 == 0 && cancelled.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let (x, y) = (*x - area.left as i32, *y - area.top as i32);
        stamp_dab(&mut cover, x, y, brush, false, &unused);
    }
    Ok(cover)
}

/// The selection in the painted area.
struct Selection {
    /// `None` means that the complete layer is selected.
    weights: Option<Vec<u8>>,
    width: usize,
}

impl Selection {
    fn new(session: &StudioSession, area: Area, offset: (i32, i32)) -> Self {
        let width = (area.right - area.left).max(0) as usize;
        let doc = &session.doc;
        let weights = doc.has_selection.then(|| {
            let weight = |x: i64, y: i64| {
                let inside = x >= 0 && y >= 0 && x < i64::from(doc.w) && y < i64::from(doc.h);
                if inside {
                    doc.selection.get(x as u32, y as u32)
                } else {
                    0
                }
            };
            let (ox, oy) = (i64::from(offset.0), i64::from(offset.1));
            (area.top..area.bottom)
                .flat_map(|y| (area.left..area.right).map(move |x| (x + ox, y + oy)))
                .map(|(x, y)| weight(x, y))
                .collect()
        });
        Self { weights, width }
    }

    fn weight(&self, x: u32, y: u32) -> u8 {
        self.weights
            .as_ref()
            .map_or(255, |w| w[y as usize * self.width + x as usize])
    }
}

#[derive(Default)]
struct Changes {
    count: u64,
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

impl Changes {
    fn add(&mut self, x: i64, y: i64) {
        if self.count == 0 {
            (self.left, self.top, self.right, self.bottom) = (x, y, x, y);
        }
        (self.left, self.right) = (self.left.min(x), self.right.max(x));
        (self.top, self.bottom) = (self.top.min(y), self.bottom.max(y));
        self.count += 1;
    }

    /// The changed rectangle in document pixels.
    fn bounds(&self, offset: (i32, i32)) -> Value {
        if self.count == 0 {
            return Value::Null;
        }
        json!({
            "x": self.left + i64::from(offset.0),
            "y": self.top + i64::from(offset.1),
            "width": self.right - self.left + 1,
            "height": self.bottom - self.top + 1,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::algo::select_rect;
    use crate::rt_core::geom::Rect;

    const RED: Rgba8 = Rgba8 {
        r: 255,
        g: 0,
        b: 0,
        a: 255,
    };

    fn session(background: Rgba8) -> StudioSession {
        StudioSession::new_blank("test", 100, 80, background)
    }

    fn stroke(points: &[(f64, f64)], radius: u32) -> Stroke {
        Stroke {
            points: points.to_vec(),
            mode: Mode::Brush,
            radius,
            hardness: 100,
            opacity: 100,
            flow: 100,
            spacing: 20,
            color: Some(RED),
        }
    }

    fn run(s: &mut StudioSession, stroke: &Stroke) -> Result<Value, String> {
        paint(s, stroke, &AtomicBool::new(false))
    }

    fn pixel(s: &StudioSession, x: u32, y: u32) -> Rgba8 {
        s.doc.layers[s.active_layer_idx()].pixels.get_pixel(x, y)
    }

    #[test]
    fn a_stroke_paints_the_color_and_is_one_undo_step() {
        let mut s = session(Rgba8::white());
        let before = s.doc.layers[0].pixels.data.clone();
        let r = run(&mut s, &stroke(&[(20.0, 40.0), (60.0, 40.0)], 5)).unwrap();
        assert_eq!(pixel(&s, 40, 40), RED);
        assert_eq!(pixel(&s, 40, 50), Rgba8::white());
        let changed = s.doc.layers[0]
            .pixels
            .data
            .chunks(4)
            .zip(before.chunks(4))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(r["changed_pixels"], changed);
        assert_eq!(
            r["bounds"],
            json!({"x": 16, "y": 36, "width": 49, "height": 9})
        );
        assert!(s.undo());
        assert_eq!(s.doc.layers[0].pixels.data, before);
        assert!(!s.can_undo());
    }

    #[test]
    fn the_foreground_color_is_the_default() {
        let mut s = session(Rgba8::white());
        s.foreground = Rgba8::new(0, 0, 255, 255);
        run(
            &mut s,
            &Stroke {
                color: None,
                ..stroke(&[(10.0, 10.0)], 3)
            },
        )
        .unwrap();
        assert_eq!(pixel(&s, 10, 10), Rgba8::new(0, 0, 255, 255));
    }

    #[test]
    fn the_opacity_applies_to_the_complete_stroke() {
        let mut s = session(Rgba8::black());
        // The path passes the same positions three times.
        let path = [(20.0, 40.0), (60.0, 40.0), (20.0, 40.0), (60.0, 40.0)];
        run(
            &mut s,
            &Stroke {
                opacity: 50,
                ..stroke(&path, 6)
            },
        )
        .unwrap();
        for x in 20..=60 {
            assert!(
                pixel(&s, x, 40).r.abs_diff(128) <= 1,
                "{x} {:?}",
                pixel(&s, x, 40)
            );
        }
        let mut s = session(Rgba8::black());
        let color = Some(Rgba8 { a: 128, ..RED });
        run(
            &mut s,
            &Stroke {
                color,
                ..stroke(&path, 6)
            },
        )
        .unwrap();
        assert!(pixel(&s, 40, 40).r.abs_diff(128) <= 1);
    }

    #[test]
    fn the_result_is_similar_to_the_engine_brush() {
        let back = Rgba8::new(10, 200, 90, 255);
        let unused = Mask8::new(1, 1, 0);
        let brush = BrushParams {
            hardness: 75,
            ..BrushParams::default_round(9, RED)
        };
        let soft = |points: &[(f64, f64)]| Stroke {
            hardness: 75,
            ..stroke(points, 9)
        };
        let mut s = session(back);
        let mut expected = s.doc.layers[0].pixels.clone_surface();
        stamp_dab(&mut expected, 30, 40, brush, false, &unused);
        run(&mut s, &soft(&[(30.0, 40.0)])).unwrap();
        assert_eq!(
            s.doc.layers[0].pixels.data, expected.data,
            "one dab is equal"
        );

        // The engine rounds the dab positions down, so the edges of a line are different.
        crate::rt_core::paint::stroke_segment(&mut expected, 12, 20, 80, 50, brush, false, &unused);
        run(&mut s, &soft(&[(12.0, 20.0), (80.0, 50.0)])).unwrap();
        let actual = &s.doc.layers[0].pixels.data;
        let sum: u64 = actual
            .iter()
            .zip(&expected.data)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        assert!(
            sum < 2 * actual.len() as u64,
            "the mean difference is {}",
            sum / actual.len() as u64
        );
        for (x, y) in [(12, 20), (46, 35), (80, 50)] {
            assert_eq!(pixel(&s, x, y), expected.get_pixel(x, y));
        }
    }

    #[test]
    fn the_layer_offset_and_the_selection_limit_the_stroke() {
        let mut s = session(Rgba8::white());
        s.doc.layers[0].offset_x = 30;
        s.doc.has_selection = true;
        s.doc.selection = select_rect(100, 80, Rect::new(50, 0, 10, 80));
        let r = run(&mut s, &stroke(&[(0.0, 40.0), (99.0, 40.0)], 4)).unwrap();
        assert_eq!(
            (&r["bounds"]["x"], &r["bounds"]["width"]),
            (&json!(50), &json!(10))
        );
        // Document x = 50 is layer x = 20.
        assert_eq!(
            (pixel(&s, 19, 40), pixel(&s, 20, 40)),
            (Rgba8::white(), RED)
        );
        assert_eq!(
            (pixel(&s, 29, 40), pixel(&s, 30, 40)),
            (RED, Rgba8::white())
        );
    }

    #[test]
    fn the_eraser_removes_alpha_and_respects_locked_transparency() {
        let mut s = session(Rgba8::white());
        let eraser = Stroke {
            mode: Mode::Eraser,
            ..stroke(&[(40.0, 40.0)], 5)
        };
        run(&mut s, &eraser).unwrap();
        assert_eq!(pixel(&s, 40, 40).a, 0);
        let mut s = session(Rgba8::new(9, 9, 9, 100));
        s.doc.layers[0].flags.alpha_lock = true;
        s.background = Rgba8::new(1, 2, 3, 255);
        run(&mut s, &eraser).unwrap();
        assert_eq!(pixel(&s, 40, 40), Rgba8::new(1, 2, 3, 100));
        run(&mut s, &stroke(&[(40.0, 40.0)], 5)).unwrap();
        assert_eq!(pixel(&s, 40, 40), Rgba8 { a: 100, ..RED });
    }

    #[test]
    fn a_stroke_without_effect_adds_no_undo_step() {
        let mut s = session(RED);
        for points in [[(40.0, 40.0)], [(-500.0, 40.0)], [(100_000.0, -100_000.0)]] {
            let r = run(&mut s, &stroke(&points, 5)).unwrap();
            assert_eq!(
                (&r["changed_pixels"], &r["bounds"]),
                (&json!(0), &Value::Null)
            );
        }
        s.doc.layers[0].offset_x = i32::MIN;
        assert_eq!(
            run(&mut s, &stroke(&[(40.0, 40.0)], 5)).unwrap()["changed_pixels"],
            0
        );
        assert!(!s.can_undo() && !s.dirty);
    }

    #[test]
    fn wrong_strokes_give_an_error_and_do_not_change_the_document() {
        let mut s = session(Rgba8::white());
        let long: Vec<(f64, f64)> = (0..MAX_POINTS)
            .map(|i| (if i % 2 == 0 { -1e5 } else { 1e5 }, 0.0))
            .collect();
        for wrong in [
            stroke(&[], 5),
            stroke(&vec![(0.0, 0.0); MAX_POINTS + 1], 5),
            stroke(&[(f64::NAN, 0.0)], 5),
            stroke(&[(0.0, f64::INFINITY)], 5),
            stroke(&[(1e9, 0.0)], 5),
            stroke(&[(1.0, 1.0)], 0),
            stroke(&[(1.0, 1.0)], MAX_RADIUS + 1),
            stroke(&long, 250),
        ] {
            assert!(run(&mut s, &wrong).is_err());
        }
        let good = stroke(&[(40.0, 40.0)], 5);
        assert_eq!(
            paint(&mut s, &good, &AtomicBool::new(true)),
            Err("Cancelled".into())
        );
        s.doc.layers[0].flags.locked_pixels = true;
        assert!(run(&mut s, &good).unwrap_err().contains("locked"));
        s.doc.layers.clear();
        assert!(run(&mut s, &good).is_err());
        assert!(!s.can_undo() && !s.dirty);
    }

    #[test]
    fn dabs_have_equal_distances_on_a_path_with_many_points() {
        let path: Vec<(f64, f64)> = (0..=90).map(|x| (f64::from(x), 10.0)).collect();
        let many = dab_centers(&stroke(&path, 10), (0, 0));
        let two = dab_centers(&stroke(&[(0.0, 10.0), (90.0, 10.0)], 10), (0, 0));
        assert_eq!(many, two);
        assert_eq!((many[0], many[many.len() - 1]), ((0, 10), (90, 10)));
        assert_eq!(dab_centers(&stroke(&[(5.0, 5.0); 3], 10), (0, 0)), [(5, 5)]);
    }
}
