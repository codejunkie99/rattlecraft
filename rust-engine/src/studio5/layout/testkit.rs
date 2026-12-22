//! Helpers for the tests of this area.

use serde_json::Value;

use super::geom::IRect;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;
use crate::studio5::AreaState;

/// A transparent document with one empty layer (id 1).
pub fn session(w: u32, h: u32) -> StudioSession {
    StudioSession::new_blank("test", w, h, Rgba8::transparent())
}

pub fn add_layer(s: &mut StudioSession, mut layer: Layer, parent: u32) -> u32 {
    layer.parent_id = parent;
    let i = s.doc.add_layer(layer);
    s.doc.layers[i].id
}

pub fn add_group(s: &mut StudioSession, name: &str, parent: u32) -> u32 {
    let mut l = Layer::new_raster(0, name.as_bytes(), 1, 1, Rgba8::transparent());
    l.kind = LayerKind::Group;
    l.has_pixels = false;
    add_layer(s, l, parent)
}

/// A layer that is completely filled, with a different color for each id.
pub fn add_box(s: &mut StudioSession, name: &str, r: IRect, parent: u32) -> u32 {
    let n = s.doc.next_layer_id as u8;
    let color = Rgba8::new(n.wrapping_mul(83), 200, n.wrapping_mul(41), 255);
    let mut l = Layer::new_raster(0, name.as_bytes(), r.w, r.h, color);
    l.offset_x = r.x;
    l.offset_y = r.y;
    add_layer(s, l, parent)
}

/// A mask of the size `w` x `h` with 255 inside `r` and 0 outside.
pub fn rect_mask(w: u32, h: u32, r: IRect) -> Mask8 {
    let mut m = Mask8::new(w, h, 0);
    for y in 0..h {
        for x in 0..w {
            if r.contains_point(x as f64, y as f64) {
                m.set(x, y, 255);
            }
        }
    }
    m
}

pub fn run_ok(s: &mut StudioSession, id: &str, params: Value) -> Value {
    remember(s);
    let out = s.dispatch(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"));
    assert_eq!(out["ok"], true, "{id}");
    assert!(out.as_object().is_some_and(|o| o.len() > 1), "{id} gives no data");
    out
}

/// Runs a command that must fail, and checks that it changes nothing.
pub fn run_err(s: &mut StudioSession, id: &str, params: Value) -> String {
    let state = |s: &StudioSession| {
        let layers: Vec<_> = s.doc.layers.iter().map(|l| (l.id, l.parent_id, l.offset_x, l.offset_y, l.name.clone())).collect();
        // The settings are not in the chunks, but a command that fails must not change them.
        let layout = (s.v5.layout.save_chunks(), format!("{:?} {:?}", s.v5.layout.view, s.v5.layout.prefs));
        (layers, layout, s.past.len(), s.history_labels.len(), s.dirty, s.doc.w, s.doc.h, s.doc.active_layer, s.doc.guides.clone())
    };
    let before = state(s);
    let err = match s.dispatch(id, &params) {
        Err(e) => e,
        Ok(v) => panic!("{id} {params} must fail, but it gave {v}"),
    };
    assert!(state(s) == before, "{id} {params} failed with {err:?}, but it changed the document");
    err
}

thread_local! {
    static SNAPSHOTS: std::cell::RefCell<Vec<(usize, super::State)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Keeps the state of the area for [`undo`]. The base history has only the document. The
/// area state must come back through `restore_from`, as the undo of the project area does it.
fn remember(s: &StudioSession) {
    SNAPSHOTS.with_borrow_mut(|list| {
        list.retain(|(n, _)| *n < s.past.len());
        list.push((s.past.len(), s.v5.layout.clone()));
    });
}

/// Goes back by one undo step: the document and the state of the area.
pub fn undo(s: &mut StudioSession) {
    assert!(s.undo(), "there is no undo step");
    let depth = s.past.len();
    let snapshot = SNAPSHOTS.with_borrow(|list| list.iter().rev().find(|(n, _)| *n == depth).map(|(_, st)| st.clone()));
    let snapshot = snapshot.expect("each step of the test must use run_ok");
    s.v5.layout.restore_from(&snapshot);
}
