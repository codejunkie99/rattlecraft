//! Operations on a frame animation.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::interp::Interp;
use super::model::*;
use super::render::{At, render_frames};
use super::state::{State, capture_layers};
use super::style::{StyleState, lerp};
use super::time::Ticks;
use crate::rt_core::doc::{Document, Layer};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

pub const DEFAULT_DELAY: f64 = 0.1;

pub fn create(state: &mut State, session: &StudioSession, delay: Ticks) -> Result<(), String> {
    if state.timeline != Timeline::None {
        return Err("The document already has a timeline. Use `timeline.delete` or `timeline.convert`.".into());
    }
    let id = state.new_id();
    let first = AnimFrame { id, name: "Frame 1".into(), delay, dispose: Dispose::Auto, opacity: 255, layers: capture_layers(session, None) };
    state.timeline = Timeline::Frames(FrameAnimation {
        frames: vec![Arc::new(first)],
        active: 0,
        plays: 0,
        new_layers_in_all_frames: true,
        propagate_first: false,
    });
    Ok(())
}

/// Adds a copy of the frame `source` at the position `at`. Returns the new index.
pub fn add_copy(state: &mut State, source: usize, at: usize, delay: Option<Ticks>) -> Result<usize, String> {
    let id = state.new_id();
    let a = state.frames_mut()?;
    if a.frames.len() >= MAX_FRAMES {
        return Err(format!("An animation can have {MAX_FRAMES} frames"));
    }
    let mut f = (**a.frames.get(source).ok_or("This frame does not exist")?).clone();
    f.id = id;
    f.name = format!("Frame {}", a.frames.len() + 1);
    f.delay = delay.unwrap_or(f.delay);
    let at = at.min(a.frames.len());
    a.frames.insert(at, Arc::new(f));
    a.active = at;
    Ok(at)
}

pub fn delete(a: &mut FrameAnimation, index: usize) -> Result<(), String> {
    if a.frames.len() < 2 {
        return Err("An animation needs at least one frame. Use `timeline.delete` to remove the timeline.".into());
    }
    a.frames.remove(index);
    if a.active > index || a.active >= a.frames.len() {
        a.active -= 1;
    }
    Ok(())
}

pub fn move_frame(a: &mut FrameAnimation, from: usize, to: usize) {
    let active = a.frames[a.active].id;
    let f = a.frames.remove(from);
    a.frames.insert(to, f);
    a.active = a.frames.iter().position(|f| f.id == active).unwrap_or(0);
}

pub fn reverse(a: &mut FrameAnimation) {
    a.frames.reverse();
    a.active = a.frames.len() - 1 - a.active;
}

/// What a tween changes. The other values stay as they are in the first frame.
#[derive(Clone, Copy)]
pub struct TweenParts {
    pub position: bool,
    pub opacity: bool,
    pub effects: bool,
}

/// Adds `count` frames after the frame `index`. They lead to the next frame. After the last frame
/// they lead to the first frame, so the loop closes.
pub fn tween(state: &mut State, index: usize, count: usize, parts: TweenParts, only: Option<u32>, curve: Interp) -> Result<(), String> {
    let first_id = state.next_id;
    state.next_id += count as u32;
    let a = state.frames_mut()?;
    if a.frames.len() < 2 {
        return Err("A tween needs two frames".into());
    }
    if a.frames.len() + count > MAX_FRAMES {
        return Err(format!("An animation can have {MAX_FRAMES} frames"));
    }
    let (from, to) = (a.frames[index].clone(), a.frames[(index + 1) % a.frames.len()].clone());
    let seconds = super::time::to_seconds(from.delay * (count as i64 + 1));
    let new: Vec<Arc<AnimFrame>> = (1..=count)
        .map(|k| {
            let t = curve.progress(k as f64 / (count + 1) as f64, seconds);
            let mut f = (*from).clone();
            f.id = first_id + k as u32;
            f.name = format!("Tween {k}");
            if parts.opacity {
                f.opacity = lerp(from.opacity as f64, to.opacity as f64, t).round() as u8;
            }
            for (id, s) in f.layers.iter_mut().filter(|(id, _)| only.is_none_or(|o| o == **id)) {
                let Some(b) = to.layers.get(id) else { continue };
                tween_layer(s, b, t, parts);
            }
            Arc::new(f)
        })
        .collect();
    a.frames.splice(index + 1..index + 1, new);
    if a.active > index {
        a.active += count;
    }
    Ok(())
}

fn tween_layer(s: &mut LayerState, b: &LayerState, t: f64, parts: TweenParts) {
    let a = s.clone();
    if parts.position {
        // A hidden layer has no position that the user sees. So the other side gives it.
        let (p, q) = if !a.visible && b.visible && parts.opacity {
            (b, b)
        } else if a.visible && !b.visible && parts.opacity {
            (&a, &a)
        } else {
            (&a, b)
        };
        s.x = lerp(p.x as f64, q.x as f64, t).round() as i32;
        s.y = lerp(p.y as f64, q.y as f64, t).round() as i32;
    }
    if parts.opacity && (a.visible || b.visible) {
        // A hidden layer is the same as a layer with the opacity 0.
        let o = |l: &LayerState| if l.visible { l.opacity as f64 } else { 0.0 };
        s.opacity = lerp(o(&a), o(b), t).round() as u8;
        s.visible = true;
    }
    if parts.effects && a.style != b.style {
        s.style = Arc::new(StyleState::mix(&a.style, &b.style, t));
    }
}

/// Makes one frame for each layer without a parent. `keep_background` shows the lowest layer in
/// all frames.
pub fn from_layers(state: &mut State, session: &StudioSession, delay: Ticks, keep_background: bool) -> Result<usize, String> {
    let doc = &session.doc;
    let known: Vec<u32> = doc.layers.iter().map(|l| l.id).collect();
    let roots: Vec<u32> = doc.layers.iter().filter(|l| l.parent_id == 0 || !known.contains(&l.parent_id)).map(|l| l.id).collect();
    let skip = usize::from(keep_background);
    if roots.len() <= skip {
        return Err("There are no layers for the frames".into());
    }
    let rest = capture_layers(session, None);
    let mut frames = Vec::new();
    for (n, id) in roots.iter().skip(skip).enumerate() {
        let mut layers = rest.clone();
        for root in &roots {
            if let Some(s) = layers.get_mut(root) {
                s.visible = root == id || (keep_background && *root == roots[0]);
            }
        }
        frames.push(Arc::new(AnimFrame {
            id: state.new_id(),
            name: format!("Frame {}", n + 1),
            delay,
            dispose: Dispose::Auto,
            opacity: 255,
            layers,
        }));
    }
    let count = frames.len();
    state.timeline = Timeline::Frames(FrameAnimation { frames, active: 0, plays: 0, new_layers_in_all_frames: true, propagate_first: false });
    Ok(count)
}

/// Merges frames that follow each other and have the same picture. Returns the number of removed
/// frames. The duration stays the same.
pub fn optimize(state: &mut State, session: &StudioSession) -> Result<usize, String> {
    let list: Vec<At> = (0..state.frames()?.frames.len()).map(At::Index).collect();
    let mut last: Option<Surface> = None;
    let mut same = Vec::new();
    render_frames(session, &list, None, |_, s| {
        same.push(last.as_ref().is_some_and(|l| l.data == s.data));
        last = Some(s);
        Ok(())
    })?;
    let a = state.frames_mut()?;
    let active = a.frames[a.active].id;
    let mut kept: Vec<Arc<AnimFrame>> = Vec::new();
    let mut new_active = 0;
    for (f, same) in a.frames.iter().zip(same) {
        match kept.last_mut() {
            Some(k) if same => Arc::make_mut(k).delay += f.delay,
            _ => kept.push(f.clone()),
        }
        if f.id == active {
            new_active = kept.len() - 1;
        }
    }
    let removed = a.frames.len() - kept.len();
    (a.frames, a.active) = (kept, new_active);
    Ok(removed)
}

/// Gives a layer in all frames the values of the active frame.
pub fn unify(a: &mut FrameAnimation, layer: Option<u32>, position: bool, opacity: bool, visibility: bool, style: bool) {
    let source = a.frames[a.active].clone();
    for f in &mut a.frames {
        let f = Arc::make_mut(f);
        for (id, s) in f.layers.iter_mut().filter(|(id, _)| layer.is_none_or(|l| l == **id)) {
            let Some(from) = source.layers.get(id) else { continue };
            if position {
                (s.x, s.y) = (from.x, from.y);
            }
            if opacity {
                s.opacity = from.opacity;
            }
            if visibility {
                s.visible = from.visible;
            }
            if style {
                s.style = from.style.clone();
            }
        }
    }
}

/// The memory limit for frames that become layers.
const LAYER_LIMIT: u64 = 3 << 30;

pub fn check_layers(count: usize, w: u32, h: u32) -> Result<(), String> {
    let bytes = count as u64 * w as u64 * h as u64 * 4;
    if count > MAX_FRAMES || bytes > LAYER_LIMIT {
        return Err(format!("{count} layers with {w} x {h} pixels need {} MB. The limit is {} MB.", bytes >> 20, LAYER_LIMIT >> 20));
    }
    Ok(())
}

/// Adds one layer for each picture, and an animation that shows them one after the other. `rest`
/// has the states of the layers that the document already has. They are hidden in the new frames.
pub fn layers_from_pictures(state: &mut State, doc: &mut Document, mut rest: BTreeMap<u32, LayerState>, pictures: Vec<(Surface, Ticks)>, plays: u32) {
    rest.values_mut().for_each(|s| s.visible = false);
    let mut shown = Vec::new();
    for (n, (s, delay)) in pictures.into_iter().enumerate() {
        let mut l = Layer::new_raster(0, format!("Frame {}", n + 1).as_bytes(), 1, 1, crate::rt_core::color::Rgba8::transparent());
        l.pixels = s;
        l.flags.visible = n == 0;
        let i = doc.add_layer(l);
        let id = doc.layers[i].id;
        rest.insert(id, LayerState { visible: false, x: 0, y: 0, opacity: 255, style: Arc::default() });
        shown.push((id, delay));
    }
    let mut frames = Vec::new();
    for (n, (id, delay)) in shown.iter().enumerate() {
        let mut layers = rest.clone();
        if let Some(s) = layers.get_mut(id) {
            s.visible = true;
        }
        let id = state.new_id();
        frames.push(Arc::new(AnimFrame { id, name: format!("Frame {}", n + 1), delay: *delay, dispose: Dispose::Auto, opacity: 255, layers }));
    }
    state.timeline = Timeline::Frames(FrameAnimation { frames, active: 0, plays, new_layers_in_all_frames: true, propagate_first: false });
}
