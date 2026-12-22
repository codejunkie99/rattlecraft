//! The link between a layer and its masks. A linked mask moves with its layer.
//!
//! Four areas store the link, because each file format has its own place for it. A mask has no link if one of the places
//! says so. [`set`] changes all places together, so a PSD file and a project file get the same value.

use std::sync::Arc;

use crate::session::StudioSession;
use crate::studio5::compositor::options::MaskOptions;

/// The links of the layer mask and of the vector mask of one layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Links {
    pub layer: bool,
    pub vector: bool,
}

pub fn of(session: &StudioSession, id: u32) -> Links {
    let v = &session.v5;
    let (both, layout) = (!v.transform.unlinked_masks.contains(&id), &v.layout.content);
    let options = v.compositor.masks.get(&id).copied().unwrap_or_default();
    Links {
        layer: both && options.linked && !layout.unlinked_masks.contains(&id),
        vector: both && options.vector_linked && !layout.unlinked_vector_masks.contains(&id) && v.vector.masks.get(&id).is_none_or(|k| k.linked),
    }
}

/// Stores the links in all places. The caller adds the undo step.
pub fn set(session: &mut StudioSession, id: u32, links: Links) {
    let v = &mut session.v5;
    v.transform.unlinked_masks.remove(&id);
    let layout = &mut v.layout.content;
    for (list, linked) in [(&mut layout.unlinked_masks, links.layer), (&mut layout.unlinked_vector_masks, links.vector)] {
        if linked {
            list.remove(&id);
        } else {
            list.insert(id);
        }
    }
    let old = v.compositor.masks.get(&id).copied().unwrap_or_default();
    let options = MaskOptions { linked: links.layer, vector_linked: links.vector, ..old };
    if options == MaskOptions::default() {
        v.compositor.masks.remove(&id);
    } else {
        v.compositor.masks.insert(id, options);
    }
    if let Some(k) = v.vector.masks.get_mut(&id).filter(|k| k.linked != links.vector) {
        Arc::make_mut(k).linked = links.vector;
    }
    session.dirty = true;
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::studio5::vector::layer::VectorMask;
    use crate::studio5::vector::path::Path;
    use crate::studio5::vector::state::redraw_mask;

    /// A layer with a layer mask and a vector mask.
    fn session() -> (StudioSession, u32) {
        let mut s = StudioSession::new_blank("t", 60, 40, Rgba8::white());
        s.dispatch("layer.new.layer", &json!({})).unwrap();
        s.doc.layers[1].pixels.fill_all(Rgba8::new(200, 0, 0, 255));
        s.dispatch("select.rect", &json!({"x": 10, "y": 10, "w": 20, "h": 10})).unwrap();
        s.dispatch("layer.layerMask.revealSelection", &json!({})).unwrap();
        let id = s.doc.layers[1].id;
        s.v5.vector.masks.insert(id, Arc::new(VectorMask::new(Path::rect(5.0, 5.0, 20.0, 20.0))));
        redraw_mask(&mut s, id);
        (s, id)
    }

    /// Moves the layer by 7 pixels and tells which masks moved.
    fn moved(s: &mut StudioSession, command: &str) -> (bool, bool) {
        let params = match command {
            "layer.move" => json!({"dx": 7}),
            _ => json!({"tx": 7, "target": "layers"}),
        };
        let state = |s: &StudioSession| (s.doc.layers[1].mask.data.clone(), s.vector_masks[&s.doc.layers[1].id].data.clone());
        let before = state(s);
        s.dispatch(command, &params).unwrap();
        let after = state(s);
        // The path and the pixels of a vector mask agree.
        let id = s.doc.layers[1].id;
        redraw_mask(s, id);
        assert_eq!(state(s), after, "{command}");
        (before.0 != after.0, before.1 != after.1)
    }

    #[test]
    fn each_place_of_the_link_stops_the_mask() {
        for command in ["layer.move", "edit.freeTransform"] {
            let (mut s, _) = session();
            assert_eq!(moved(&mut s, command), (true, true), "{command}");
            // A PSD file stores the link here.
            let (mut s, id) = session();
            s.v5.compositor.masks.insert(id, MaskOptions { linked: false, ..Default::default() });
            assert_eq!(moved(&mut s, command), (false, true), "{command}");
            s.v5.compositor.masks.insert(id, MaskOptions { vector_linked: false, ..Default::default() });
            assert_eq!(moved(&mut s, command), (true, false), "{command}");
            let (mut s, id) = session();
            s.v5.layout.content.unlinked_vector_masks.insert(id);
            assert_eq!(moved(&mut s, command), (true, false), "{command}");
            let (mut s, id) = session();
            Arc::make_mut(s.v5.vector.masks.get_mut(&id).unwrap()).linked = false;
            assert_eq!(moved(&mut s, command), (true, false), "{command}");
            let (mut s, id) = session();
            s.v5.transform.unlinked_masks.insert(id);
            assert_eq!(moved(&mut s, command), (false, false), "{command}");
        }
    }

    #[test]
    fn each_command_changes_all_places() {
        let off = json!({"linked": false});
        let both = Links { layer: true, vector: true };
        for (command, params, want) in [
            ("edit.transform.toggleMaskLink", json!({}), Links { layer: false, vector: false }),
            ("layer.linkMask", json!({"mask": "layer", "linked": false}), Links { layer: false, vector: true }),
            ("layer.linkMask", json!({"mask": "vector", "linked": false}), Links { layer: true, vector: false }),
            ("layer.layerMask.setOptions", off.clone(), Links { layer: false, vector: true }),
            ("layer.vectorMask.properties", off, Links { layer: true, vector: false }),
        ] {
            let (mut s, id) = session();
            s.dispatch(command, &params).unwrap();
            let o = s.v5.compositor.masks[&id];
            assert_eq!((of(&s, id), o.linked, o.vector_linked), (want, want.layer, want.vector), "{command}");
            assert_eq!(s.v5.vector.masks[&id].linked, want.vector);
            // Each other command can make the link again.
            s.dispatch("layer.linkMask", &json!({"linked": true})).unwrap();
            assert_eq!((of(&s, id), s.v5.compositor.masks.contains_key(&id)), (both, false), "{command}");
            s.undo();
            // A new mask has a link and the normal settings.
            s.dispatch("layer.layerMask.setOptions", &json!({"density": 40, "feather": 3})).unwrap();
            for id in ["layer.layerMask.delete", "layer.vectorMask.delete"] {
                s.dispatch(id, &json!({})).unwrap();
            }
            assert_eq!((of(&s, id), s.v5.compositor.masks.contains_key(&id)), (both, false), "{command}");
        }
    }
}
