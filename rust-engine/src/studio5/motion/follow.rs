//! The timeline follows a transform of a layer or of the complete document.
//!
//! The document shows one moment. The transform area changes this moment: pixels, offsets and the
//! canvas. The functions here change all other moments in the same way.

use std::sync::Arc;

use super::eval::Tree;
use super::model::{Prop, PropValue, Timeline};
use super::video::content_center;
use crate::rt_core::doc::LayerKind;
use crate::session::StudioSession;
use crate::studio5::transform::matrix::Mat3;

/// Reads the edits of the user and remembers the offsets of all layers before a transform.
pub fn prepare(session: &mut StudioSession) {
    let mut next = session.v5.motion.synced(session);
    next.before = match next.timeline {
        Timeline::None => Default::default(),
        _ => session.doc.layers.iter().map(|l| (l.id, [l.offset_x, l.offset_y])).collect(),
    };
    session.v5.motion = next;
}

/// The vector `d` after the transform. A perspective has another scale in each place, so it uses
/// the place `at`.
fn turn(m: &Mat3, at: [f64; 2], d: [f64; 2]) -> [f64; 2] {
    let (x, y) = if m.is_affine() {
        let (x, y) = m.apply_vector(d[0], d[1]);
        (x / m.0[2][2], y / m.0[2][2])
    } else {
        let (a, b) = (m.apply(at[0], at[1]), m.apply(at[0] + d[0], at[1] + d[1]));
        (b.0 - a.0, b.1 - a.1)
    };
    if x.is_finite() && y.is_finite() { [x, y] } else { d }
}

/// A point of the old layer pixels as a point of the new layer pixels. `old` and `new` are the
/// offsets of the layer.
fn layer_point(m: &Mat3, old: [f64; 2], new: [f64; 2], p: [f64; 2]) -> [f64; 2] {
    let q = m.apply(old[0] + p[0], old[1] + p[1]);
    if q.0.is_finite() && q.1.is_finite() { [q.0 - new[0], q.1 - new[1]] } else { p }
}

/// `new` + `d`, inside the range that a keyframe accepts.
fn moved(new: [f64; 2], d: [f64; 2]) -> [f64; 2] {
    [new[0] + d[0], new[1] + d[1]].map(|v| v.clamp(-1.0e6, 1.0e6))
}

/// Changes the timeline after a transform of one layer. The layer in the document must already
/// have its new pixels and its new offset.
///
/// The transform changes the pixels, and all moments share them. A new corner of the pixels must
/// not move the picture, so the other moments get a correction. The movement of the layer itself
/// is an edit of the current moment only. Turn and scale keyframes stay as they are, because they
/// turn and scale the new picture in the same way.
pub fn transform_layer(session: &mut StudioSession, id: u32, m: &Mat3) -> Result<(), String> {
    let Some(old) = session.v5.motion.before.remove(&id) else { return Ok(()) };
    let Some(l) = session.doc.layers.iter().find(|l| l.id == id) else { return Ok(()) };
    if !l.has_pixels && l.kind != LayerKind::Shape {
        return Ok(());
    }
    let (o, n) = (old.map(f64::from), [l.offset_x as f64, l.offset_y as f64]);
    let c = content_center(&session.doc, id);
    let c = [n[0] + c[0], n[1] + c[1]];
    let Some(from) = m.inverse().map(|i| i.apply(c[0], c[1])).filter(|p| p.0.is_finite() && p.1.is_finite()) else { return Ok(()) };
    let shift = [(n[0] - o[0]) - (c[0] - from.0), (n[1] - o[1]) - (c[1] - from.1)].map(f64::round);
    match &mut session.v5.motion.timeline {
        Timeline::None => {}
        Timeline::Frames(a) => {
            for f in a.frames.iter_mut().filter(|f| f.layers.contains_key(&id)) {
                if let Some(s) = Arc::make_mut(f).layers.get_mut(&id) {
                    (s.x, s.y) = ((s.x as f64 + shift[0]) as i32, (s.y as f64 + shift[1]) as i32);
                }
            }
        }
        Timeline::Video(v) if v.clips.contains_key(&id) => {
            let clip = v.clip_mut(id);
            clip.anchor = clip.anchor.map(|p| layer_point(m, o, n, p));
            clip.link_mask = clip.link_mask.map(|k| moved(n, turn(m, o, [k[0] - o[0], k[1] - o[1]])));
            if let Some(track) = clip.tracks.get_mut(&Prop::Position) {
                track.map_values(|value| {
                    if let PropValue::Pair(p) = value {
                        *p = moved(*p, shift);
                    }
                });
            }
        }
        Timeline::Video(_) => {}
    }
    Ok(())
}

/// Changes the timeline after a change of the document: crop, canvas size, image size, a turn or
/// a mirror. The document must already have its new layers and its new canvas.
///
/// A path of a layer gets the same turn, mirror and scale as the image. A mirror changes the
/// direction of rotation keyframes, and a quarter turn exchanges width and height of scale
/// keyframes.
pub fn transform_document(session: &mut StudioSession, m: &Mat3) -> Result<(), String> {
    let doc = &session.doc;
    let state = &mut session.v5.motion;
    let before = std::mem::take(&mut state.before);
    if before.is_empty() {
        return Ok(());
    }
    state.doc_size = (doc.w, doc.h);
    let new = |i: usize| [doc.layers[i].offset_x as f64, doc.layers[i].offset_y as f64];
    let old = |i: usize| before.get(&doc.layers[i].id).map_or(new(i), |o| o.map(f64::from));
    match &mut state.timeline {
        Timeline::None => {}
        Timeline::Frames(a) => {
            for f in &mut a.frames {
                let f = Arc::make_mut(f);
                for (i, l) in doc.layers.iter().enumerate() {
                    let Some(s) = f.layers.get_mut(&l.id) else { continue };
                    let o = old(i);
                    let p = moved(new(i), turn(m, o, [s.x as f64 - o[0], s.y as f64 - o[1]]));
                    (s.x, s.y) = (p[0].round() as i32, p[1].round() as i32);
                }
            }
        }
        Timeline::Video(v) => {
            let tree = Tree::new(doc);
            let k = &m.0;
            let mirror = k[0][0] * k[1][1] - k[0][1] * k[1][0] < 0.0;
            let quarter = k[0][1].abs() + k[1][0].abs() > k[0][0].abs() + k[1][1].abs();
            let now = v.current;
            for (i, l) in doc.layers.iter().enumerate().filter(|(_, l)| v.clips.contains_key(&l.id)).collect::<Vec<_>>() {
                let (o, n, group) = (old(i), new(i), tree.group_offset(i, new));
                let clip = v.clip_mut(l.id);
                // The path turns around the position at the playhead, because the document has it.
                let center = match clip.value_at(Prop::Position, now) {
                    Some(PropValue::Pair(p)) => p,
                    _ => [0.0; 2],
                };
                clip.anchor = clip.anchor.map(|p| layer_point(m, o, n, p));
                clip.link_mask = clip.link_mask.map(|q| moved(n, turn(m, o, [q[0] - o[0], q[1] - o[1]])));
                for (prop, track) in &mut clip.tracks {
                    track.map_values(|value| match (prop, value) {
                        (Prop::Position, PropValue::Pair(p)) => {
                            *p = moved([n[0] - group[0], n[1] - group[1]], turn(m, o, [p[0] - center[0], p[1] - center[1]]));
                        }
                        (Prop::MaskPosition, PropValue::Pair(p)) => *p = moved([0.0; 2], turn(m, o, *p)),
                        (Prop::Scale, PropValue::Pair(p)) if quarter => p.swap(0, 1),
                        (Prop::Rotation, PropValue::Number(r)) if mirror => *r = -*r,
                        _ => {}
                    });
                }
            }
        }
    }
    Ok(())
}
