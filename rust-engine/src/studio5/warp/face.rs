//! Face-aware Liquify: named settings for the parts of a face.
//!
//! This area has no face detector. The caller gives the landmark points of the face, for
//! example from a detector or from points that a person sets. The numbers of the points are
//! the common scheme with 68 points: 0 to 16 the jaw from the left ear over the chin to the
//! right ear, 17 to 26 the eyebrows, 27 to 35 the nose, 36 to 41 the left eye, 42 to 47 the
//! right eye, 48 to 59 the outer lips and 60 to 67 the inner lips. Left and right are the
//! sides of the image.

use serde_json::{Value, json};

use super::apply::{self, SelectionMode, Target};
use super::field::Field;
use super::geom::{IRect, V2, point_from_json, v2};
use super::liquify::Liquify;
use super::sampler::Edge;
use crate::session::StudioSession;
use crate::studio5::params::{ParamSpec, Params, Unit};

pub const LANDMARKS: usize = 68;

/// The settings of a face, from -100 to 100. 0 changes nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FaceSettings {
    pub eye_size: f32,
    pub eye_height: f32,
    pub eye_width: f32,
    /// A positive value moves the outer corners of the eyes up.
    pub eye_tilt: f32,
    pub eye_distance: f32,
    /// A positive value moves the base of the nose down, so the nose becomes longer.
    pub nose_height: f32,
    pub nose_width: f32,
    pub smile: f32,
    pub upper_lip: f32,
    pub lower_lip: f32,
    pub mouth_width: f32,
    pub mouth_height: f32,
    /// A positive value moves the upper edge of the forehead up.
    pub forehead: f32,
    /// A positive value moves the chin down.
    pub chin_height: f32,
    pub jawline: f32,
    pub face_width: f32,
}

const fn slider(key: &'static str, label: &'static str) -> ParamSpec {
    ParamSpec::float(key, label, Unit::None, -100.0, 100.0, 0.0)
}

pub const PARAMS: &[ParamSpec] = &[
    slider("eyeSize", "Eye Size"),
    slider("eyeHeight", "Eye Height"),
    slider("eyeWidth", "Eye Width"),
    slider("eyeTilt", "Eye Tilt"),
    slider("eyeDistance", "Eye Distance"),
    slider("noseHeight", "Nose Height"),
    slider("noseWidth", "Nose Width"),
    slider("smile", "Smile"),
    slider("upperLip", "Upper Lip"),
    slider("lowerLip", "Lower Lip"),
    slider("mouthWidth", "Mouth Width"),
    slider("mouthHeight", "Mouth Height"),
    slider("forehead", "Forehead"),
    slider("chinHeight", "Chin Height"),
    slider("jawline", "Jawline"),
    slider("faceWidth", "Face Width"),
    ParamSpec::bool("linkMask", "Warp Layer Mask", true),
    ParamSpec::bool("rasterize", "Rasterize Text Layer", false),
];

impl FaceSettings {
    fn from_params(p: &Params) -> Result<Self, String> {
        let g = |key: &str| p.f32(key, 0.0, -100.0..=100.0);
        Ok(Self {
            eye_size: g("eyeSize")?,
            eye_height: g("eyeHeight")?,
            eye_width: g("eyeWidth")?,
            eye_tilt: g("eyeTilt")?,
            eye_distance: g("eyeDistance")?,
            nose_height: g("noseHeight")?,
            nose_width: g("noseWidth")?,
            smile: g("smile")?,
            upper_lip: g("upperLip")?,
            lower_lip: g("lowerLip")?,
            mouth_width: g("mouthWidth")?,
            mouth_height: g("mouthHeight")?,
            forehead: g("forehead")?,
            chin_height: g("chinHeight")?,
            jawline: g("jawline")?,
            face_width: g("faceWidth")?,
        })
    }
}

/// The new positions of all control points: the 68 landmarks and points on the forehead.
/// Each value is the old position and the new position.
pub fn targets(marks: &[V2; LANDMARKS], s: &FaceSettings) -> Result<Vec<(V2, V2)>, String> {
    let mean = |r: std::ops::Range<usize>| marks[r.clone()].iter().fold(v2(0.0, 0.0), |a, p| a + *p) * (1.0 / r.len() as f64);
    let eyes = [mean(36..42), mean(42..48)];
    let between = (eyes[1] - eyes[0]).len();
    let width = (marks[16] - marks[0]).len();
    if !(between > 2.0 && width > 4.0) || (eyes[1] - eyes[0]).dot(marks[16] - marks[0]) <= 0.0 {
        return Err("The landmarks do not have the form of a face. Use the scheme with 68 points.".into());
    }
    let k = |v: f32| if v.is_finite() { v.clamp(-100.0, 100.0) as f64 / 100.0 } else { 0.0 };
    // `right` and `down` are the directions of the face, which can be tilted.
    let right = (eyes[1] - eyes[0]) * (1.0 / between);
    let down = v2(-right.y, right.x);
    let center = (eyes[0] + eyes[1]) * 0.5;
    let height = (marks[8] - center).dot(down).max(between * 0.5);
    let scaled = |p: V2, c: V2, x: f64, y: f64| c + right * ((p - c).dot(right) * x) + down * ((p - c).dot(down) * y);
    let mut new = *marks;

    for (side, range) in [(-1.0, 36..42), (1.0, 42..48)] {
        let c = eyes[if side < 0.0 { 0 } else { 1 }];
        let size = 1.0 + 0.3 * k(s.eye_size);
        let turn = V2::polar(-side * k(s.eye_tilt) * 15f64.to_radians());
        for i in range {
            let p = scaled(marks[i], c, size * (1.0 + 0.25 * k(s.eye_width)), size * (1.0 + 0.4 * k(s.eye_height)));
            new[i] = c + (p - c).cmul(turn) + right * (side * 0.08 * between * k(s.eye_distance));
        }
    }
    let base = marks[33];
    let nose = (base - marks[27]).dot(down).max(1.0);
    for i in 27..36 {
        // The movement increases along the nose, so the bridge does not fold.
        let t = ((marks[i] - marks[27]).dot(down) / nose).clamp(0.0, 1.0);
        let wide = if i < 30 { 1.0 } else { 1.0 + 0.3 * k(s.nose_width) };
        new[i] = scaled(marks[i], base, wide, 1.0) + down * (0.08 * height * k(s.nose_height) * t);
    }
    let mouth = mean(48..60);
    let half = ((marks[54] - marks[48]).dot(right) * 0.5).max(1.0);
    let thick = (marks[57] - marks[51]).dot(down).abs().max(half * 0.2);
    let upper = (marks[62] - marks[51]).dot(down).abs();
    let lower = (marks[57] - marks[66]).dot(down).abs();
    for i in 48..LANDMARKS {
        let mut p = scaled(marks[i], mouth, 1.0 + 0.25 * k(s.mouth_width), 1.0 + 0.35 * k(s.mouth_height));
        let x = ((marks[i] - mouth).dot(right) / half).clamp(-1.0, 1.0);
        // The corners go up and out, and the center goes down a little.
        p += down * (-k(s.smile) * thick * (0.55 * x * x - 0.1)) + right * (k(s.smile) * 0.06 * half * x);
        let curve = 1.0 - x * x;
        if (49..54).contains(&i) {
            p += down * (-0.5 * upper * k(s.upper_lip) * curve);
        } else if (55..60).contains(&i) {
            p += down * (0.5 * lower * k(s.lower_lip) * curve);
        }
        new[i] = p;
    }
    for i in 0..17 {
        // The distance from the chin along the jaw, from 0 to 1.
        let far = (i as f64 - 8.0).abs() / 8.0;
        let jaw = (1.0 - ((far - 0.45) / 0.4).powi(2)).max(0.0);
        let x = 1.0 + 0.12 * k(s.jawline) * jaw + 0.1 * k(s.face_width) * (far / 0.6).min(1.0);
        let chin = (1.0 - (far / 0.4).powi(2)).max(0.0);
        new[i] = scaled(marks[i], center, x, 1.0) + down * (0.1 * height * k(s.chin_height) * chin);
    }
    let mut out: Vec<(V2, V2)> = marks.iter().copied().zip(new).collect();
    // The scheme has no points on the forehead. The height above the eyes is an estimate.
    for x in [-0.6, -0.3, 0.0, 0.3, 0.6] {
        let p = center + right * (x * between) + down * (-0.75 * height * (1.0 - 0.3 * x * x));
        out.push((p, p + down * (-0.1 * height * k(s.forehead))));
    }
    Ok(out)
}

/// The displacement field for a face. It covers `rect`, and it is zero far from the face.
pub fn face_field(rect: IRect, marks: &[V2; LANDMARKS], s: &FaceSettings) -> Result<Field, String> {
    let points = targets(marks, s)?;
    let center = (marks[0] + marks[16]) * 0.5;
    let size = (marks[16] - marks[0]).len().max((marks[8] - center).len());
    // Interpolation with radial functions that end at a fixed distance. The content of each
    // landmark goes exactly to its new position.
    let mut nodes: Vec<(V2, V2)> = Vec::new();
    for (old, new) in &points {
        // Two landmarks at the same position can occur in small faces.
        if nodes.iter().all(|n| (n.0 - *new).len() > 0.01 * size) {
            nodes.push((*new, *old - *new));
        }
    }
    for i in 0..24 {
        nodes.push((center + V2::polar(i as f64 * std::f64::consts::TAU / 24.0) * (1.35 * size), v2(0.0, 0.0)));
    }
    let reach = 0.55 * size;
    let kernel = |r: f64| {
        let t = r / reach;
        if t < 1.0 { (1.0 - t).powi(4) * (4.0 * t + 1.0) } else { 0.0 }
    };
    let n = nodes.len();
    let mut a: Vec<f64> = (0..n * n).map(|k| kernel((nodes[k / n].0 - nodes[k % n].0).len()) + if k / n == k % n { 1e-9 } else { 0.0 }).collect();
    let mut x: Vec<V2> = nodes.iter().map(|n| n.1).collect();
    // Cholesky decomposition. The matrix of this kernel is positive definite.
    for j in 0..n {
        let d = a[j * n + j] - (0..j).map(|k| a[j * n + k] * a[j * n + k]).sum::<f64>();
        if !(d > 1e-12) {
            return Err("The landmarks are too near to each other".into());
        }
        let d = d.sqrt();
        a[j * n + j] = d;
        for i in j + 1..n {
            a[i * n + j] = (a[i * n + j] - (0..j).map(|k| a[i * n + k] * a[j * n + k]).sum::<f64>()) / d;
        }
    }
    for i in 0..n {
        let sum = (0..i).fold(x[i], |s, k| s + x[k] * -a[i * n + k]);
        x[i] = sum * (1.0 / a[i * n + i]);
    }
    for i in (0..n).rev() {
        let sum = (i + 1..n).fold(x[i], |s, k| s + x[k] * -a[k * n + i]);
        x[i] = sum * (1.0 / a[i * n + i]);
    }
    let area = IRect::around(nodes.iter().map(|n| n.0)).expand(reach.min(1e6) as i32 + 2);
    let step = ((size / 100.0) as u32).clamp(1, 16).max(super::field::auto_step(&rect));
    Field::from_map(rect, step, |p| {
        if !area.contains(p.x as i32, p.y as i32) {
            return p;
        }
        nodes.iter().zip(&x).fold(p, |s, (n, w)| s + *w * kernel((n.0 - p).len()))
    })
}

/// The command `filter.faceLiquify`.
pub fn command(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    let list = p
        .array("landmarks")?
        .ok_or("Missing `landmarks`: the 68 points of the face as [x, y]. This editor has no face detector for this command.")?;
    if list.len() != LANDMARKS {
        return Err(format!("`landmarks` must contain {LANDMARKS} points, but {} exist", list.len()));
    }
    let mut marks = [v2(0.0, 0.0); LANDMARKS];
    for (m, v) in marks.iter_mut().zip(list) {
        *m = point_from_json(v, "Each landmark")?;
    }
    let settings = FaceSettings::from_params(&p)?;
    let t = Target::find(session, false, p.bool("rasterize", false)?)?;
    let mut l = Liquify::new(t.rect, t.canvas)?.without_undo();
    let rect = l.field().rect();
    l.add(&face_field(rect, &marks, &settings)?);
    let link = p.bool("linkMask", true)?;
    let mut out = apply::apply(session, "Face-Aware Liquify", &t, l.field(), Edge::Transparent, SelectionMode::Blend, link)?;
    out["maxDisplacement"] = json!(l.field().max_displacement());
    session.v5.warp.last_mesh = Some(std::sync::Arc::new(l.field().clone()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    /// A face with a simple shape around (150, 140).
    fn face() -> [V2; LANDMARKS] {
        let mut m = [v2(0.0, 0.0); LANDMARKS];
        for (i, p) in m.iter_mut().enumerate().take(17) {
            let a = std::f64::consts::PI * (1.0 - i as f64 / 16.0);
            *p = v2(150.0 + 70.0 * a.cos(), 130.0 + 95.0 * a.sin());
        }
        for i in 0..5 {
            m[17 + i] = v2(95.0 + 9.0 * i as f64, 100.0);
            m[22 + i] = v2(169.0 + 9.0 * i as f64, 100.0);
            m[31 + i] = v2(138.0 + 6.0 * i as f64, 165.0);
        }
        for i in 0..4 {
            m[27 + i] = v2(150.0, 125.0 + 11.0 * i as f64);
        }
        for i in 0..6 {
            let a = std::f64::consts::PI * (1.0 + i as f64 / 3.0);
            let d = v2(13.0 * a.cos(), 6.0 * a.sin());
            m[36 + i] = v2(118.0, 122.0) + d;
            m[42 + i] = v2(182.0, 122.0) + d;
        }
        for i in 0..12 {
            let a = std::f64::consts::PI * (1.0 + i as f64 / 6.0);
            m[48 + i] = v2(150.0 + 26.0 * a.cos(), 190.0 + 11.0 * a.sin());
        }
        for i in 0..8 {
            let a = std::f64::consts::PI * (1.0 + i as f64 / 4.0);
            m[60 + i] = v2(150.0 + 18.0 * a.cos(), 190.0 + 4.0 * a.sin());
        }
        m
    }

    const RECT: IRect = IRect { x0: 0, y0: 0, x1: 320, y1: 280 };

    #[test]
    fn landmarks_go_to_their_new_positions() {
        let marks = face();
        let s = FaceSettings {
            eye_size: 60.0,
            eye_tilt: -30.0,
            nose_width: 50.0,
            smile: 80.0,
            jawline: -70.0,
            chin_height: 40.0,
            forehead: 50.0,
            ..Default::default()
        };
        let f = face_field(RECT, &marks, &s).unwrap();
        for (i, (old, new)) in targets(&marks, &s).unwrap().iter().enumerate() {
            assert!((f.source(*new) - *old).len() < 0.25, "landmark {i}: {:?} {old:?}", f.source(*new));
        }
        assert_eq!(f.at(v2(3.0, 3.0)), v2(0.0, 0.0));
        assert!(face_field(RECT, &marks, &FaceSettings::default()).unwrap().max_displacement() < 1e-4);
    }

    #[test]
    fn each_setting_changes_its_own_part() {
        let marks = face();
        let moved = |s: FaceSettings| -> Vec<usize> {
            targets(&marks, &s).unwrap().iter().enumerate().filter(|(_, (a, b))| (*a - *b).len() > 0.2).map(|(i, _)| i).collect()
        };
        let d = FaceSettings::default();
        assert!(moved(FaceSettings { eye_size: 50.0, ..d }).iter().all(|i| (36..48).contains(i)));
        assert!(moved(FaceSettings { nose_width: 50.0, ..d }).iter().all(|i| (30..36).contains(i)));
        assert!(moved(FaceSettings { smile: 50.0, ..d }).iter().all(|i| (48..68).contains(i)));
        assert!(moved(FaceSettings { forehead: 50.0, ..d }).iter().all(|i| *i >= 68));
        assert!(moved(FaceSettings { face_width: 50.0, ..d }).iter().all(|i| *i < 17));
        // A smile moves the corners of the mouth up. A larger eye distance moves the eyes apart.
        let t = targets(&marks, &FaceSettings { smile: 100.0, eye_distance: 100.0, ..d }).unwrap();
        assert!(t[48].1.y < t[48].0.y && t[54].1.y < t[54].0.y);
        assert!(t[36].1.x < t[36].0.x && t[45].1.x > t[45].0.x);
    }

    #[test]
    fn the_full_range_does_not_fold_the_face() {
        let marks = face();
        let d = FaceSettings::default();
        for v in [-100.0f32, 100.0] {
            for s in [
                FaceSettings { eye_size: v, ..d },
                FaceSettings { eye_height: v, eye_tilt: v, ..d },
                FaceSettings { eye_distance: v, eye_width: v, ..d },
                FaceSettings { nose_width: v, nose_height: v, ..d },
                FaceSettings { smile: v, ..d },
                FaceSettings { mouth_width: v, mouth_height: v, ..d },
                FaceSettings { upper_lip: v, lower_lip: v, ..d },
                FaceSettings { face_width: v, jawline: v, ..d },
                FaceSettings { chin_height: v, forehead: v, ..d },
            ] {
                let f = face_field(RECT, &marks, &s).unwrap();
                for y in 20..260 {
                    for x in 40..260 {
                        let p = v2(x as f64 + 0.5, y as f64 + 0.5);
                        let (a, b) = (f.source(p + v2(1.0, 0.0)) - f.source(p), f.source(p + v2(0.0, 1.0)) - f.source(p));
                        assert!(a.cross(b) > 0.0, "{s:?} at {x} {y}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_command_needs_landmarks() {
        let mut s = StudioSession::new_blank("t", 320, 280, Rgba8::white());
        for (i, p) in s.doc.layers[0].pixels.data.chunks_mut(4).enumerate() {
            p[0] = (i % 320) as u8;
        }
        let e = s.dispatch("filter.faceLiquify", &json!({"smile": 50})).unwrap_err();
        assert!(e.contains("`landmarks`") && e.contains("no face detector"), "{e}");
        assert!(s.dispatch("filter.faceLiquify", &json!({"landmarks": [[1, 2]]})).is_err());
        assert!(s.dispatch("filter.faceLiquify", &json!({"landmarks": vec![[5, 5]; 68]})).is_err());
        let marks: Vec<[f64; 2]> = face().iter().map(|p| [p.x, p.y]).collect();
        assert!(s.dispatch("filter.faceLiquify", &json!({"landmarks": marks, "smile": 900})).is_err());
        assert!(s.past.is_empty());
        let out = s.dispatch("filter.faceLiquify", &json!({"landmarks": marks, "smile": 80, "eyeSize": 40})).unwrap();
        assert!(out["maxDisplacement"].as_f64().unwrap() > 2.0 && s.past.len() == 1);
    }
}
