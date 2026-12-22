//! Operations on a video timeline: clips, video groups, keyframes and the conversion between the
//! two timeline types.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::interp::Interp;
use super::model::*;
use super::state::{State, capture_layers};
use super::time::{FrameRate, MAX_TIME, SECOND, Ticks, gcd, scale_round};
use crate::rt_core::doc::Document;
use crate::session::StudioSession;

/// Moves a time to the start of the nearest frame.
pub fn snap(rate: FrameRate, t: Ticks) -> Ticks {
    rate.frame_start(rate.nearest_frame(t))
}

/// Places the clips of a video group one after the other, from the start of the first clip.
pub fn lay_out(v: &mut VideoTimeline, group: usize) {
    let Some(g) = v.groups.get(group) else { return };
    let ids = g.layers.clone();
    let mut end: Option<Ticks> = None;
    for id in ids {
        let mut c = v.clip(id);
        if let Some(end) = end {
            // The clips of a cross fade overlap.
            let overlap = c.intro.filter(|t| t.kind == TransitionKind::CrossFade).map_or(0, |t| t.duration);
            c.start = (end - overlap.min(c.duration)).max(0);
        }
        end = Some(c.end());
        *v.clip_mut(id) = c;
    }
    if let Some(end) = end {
        v.extend_to(end);
    }
}

fn after_change(v: &mut VideoTimeline, layer: u32) {
    let end = v.clip(layer).end();
    v.extend_to(end);
    if let Some(g) = v.group_of(layer) {
        lay_out(v, g);
    }
}

pub fn check(c: &Clip) -> Result<(), String> {
    if c.duration <= 0 {
        return Err("A clip needs a duration".into());
    }
    if c.start < 0 || c.end() > MAX_TIME || c.offset.abs() > MAX_TIME {
        return Err("The clip is outside the timeline".into());
    }
    if !(100..=1_000_000).contains(&c.speed) {
        return Err("The speed must be between 1 and 10000 percent".into());
    }
    Ok(())
}

/// Replaces the clip of a layer after a check.
pub fn set_clip(v: &mut VideoTimeline, layer: u32, c: Clip) -> Result<(), String> {
    check(&c)?;
    *v.clip_mut(layer) = c;
    after_change(v, layer);
    Ok(())
}

/// Moves the in point (`start`) or the out point to `t`. The keyframes keep their place.
pub fn trim(v: &mut VideoTimeline, layer: u32, start: bool, t: Ticks) -> Result<(), String> {
    let mut c = v.clip(layer);
    if start {
        c.offset = c.source_time(t);
        c.duration = c.end() - t;
        c.start = t;
    } else {
        c.duration = t - c.start;
    }
    set_clip(v, layer, c)
}

/// Changes the speed. The clip shows the same source range, so its length changes.
pub fn set_speed(v: &mut VideoTimeline, layer: u32, speed: u32) -> Result<(), String> {
    let mut c = v.clip(layer);
    let source = scale_round(c.duration, c.speed as i64, NORMAL_SPEED as i64);
    c.speed = speed;
    check(&c)?;
    c.duration = snap(v.rate, scale_round(source, NORMAL_SPEED as i64, speed as i64)).max(v.rate.frame_start(1));
    set_clip(v, layer, c)
}

/// Cuts the clip of `layer` at `t`. The second part goes to the layer `copy`.
pub fn split(v: &mut VideoTimeline, layer: u32, copy: u32, t: Ticks) -> Result<(), String> {
    let mut first = v.clip(layer);
    if t <= first.start || t >= first.end() {
        return Err("The cut must be inside the clip".into());
    }
    let mut second = first.clone();
    (second.start, second.duration, second.offset) = (t, first.end() - t, first.source_time(t));
    first.duration = t - first.start;
    (second.intro, first.outro) = (None, None);
    *v.clip_mut(layer) = first;
    *v.clip_mut(copy) = second;
    match v.group_of(layer) {
        Some(g) => {
            let at = v.groups[g].layers.iter().position(|l| *l == layer).unwrap_or(0) + 1;
            v.groups[g].layers.insert(at, copy);
        }
        None => {
            let id = v.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
            v.groups.push(VideoGroup { id, name: format!("Video Group {id}"), layers: vec![layer, copy] });
        }
    }
    after_change(v, layer);
    Ok(())
}

/// The center of the visible pixels of a layer, in layer pixels.
pub fn content_center(doc: &Document, layer: u32) -> [f64; 2] {
    let Some(l) = doc.layers.iter().find(|l| l.id == layer) else { return [0.0; 2] };
    if l.kind == crate::rt_core::doc::LayerKind::Shape {
        return [l.shape.x as f64 + l.shape.w as f64 / 2.0, l.shape.y as f64 + l.shape.h as f64 / 2.0];
    }
    if !l.has_pixels {
        return [doc.w as f64 / 2.0, doc.h as f64 / 2.0];
    }
    let b = l.pixels.opaque_bounds();
    if b.w == 0 || b.h == 0 {
        return [l.pixels.w as f64 / 2.0, l.pixels.h as f64 / 2.0];
    }
    [b.x as f64 + b.w as f64 / 2.0, b.y as f64 + b.h as f64 / 2.0]
}

/// Adds or replaces a keyframe at the timeline time `t`.
pub fn add_key(v: &mut VideoTimeline, doc: &Document, layer: u32, prop: Prop, t: Ticks, value: PropValue, interp: Interp) -> Result<usize, String> {
    if !prop.accepts(&value) {
        return Err(format!("This value is not valid for `{}`", prop.name()));
    }
    if prop == Prop::GlobalLight {
        return Ok(v.light.insert(Key { time: t, value, interp }));
    }
    let c = v.clip_mut(layer);
    if c.tracks.values().map(|t| t.keys().len()).sum::<usize>() >= MAX_KEYS {
        return Err(format!("A clip can have {MAX_KEYS} keyframes"));
    }
    if matches!(prop, Prop::Scale | Prop::Rotation) && c.anchor.is_none() {
        c.anchor = Some(content_center(doc, layer));
    }
    let time = c.source_time(t);
    Ok(c.tracks.entry(prop).or_default().insert(Key { time, value, interp }))
}

/// The frame rate at which all delays are a whole number of frames.
pub fn natural_rate(a: &FrameAnimation) -> FrameRate {
    let g = a.frames.iter().filter(|f| f.delay > 0).fold(0, |g, f| gcd(f.delay as u64, g));
    if g == 0 {
        return FrameRate::default();
    }
    let d = gcd(SECOND as u64, g);
    let (mut num, den) = (SECOND as u64 / d, g / d);
    // A slow animation repeats its frames.
    while num < den {
        num *= 2;
    }
    match (u32::try_from(num), u32::try_from(den)) {
        (Ok(n), Ok(d)) => FrameRate::new(n, d).unwrap_or_default(),
        _ => FrameRate::default(),
    }
}

/// Changes a frame animation into a video timeline. Each change of a layer becomes a keyframe that
/// holds its value.
pub fn from_frames(state: &mut State, session: &StudioSession, rate: Option<FrameRate>) -> Result<bool, String> {
    let a = state.frames()?.clone();
    let rate = rate.unwrap_or_else(|| natural_rate(&a));
    let duration = a.duration().max(rate.frame_start(1));
    let mut v = VideoTimeline::new(rate, duration);
    v.plays = a.plays;
    v.current = a.frame_start(a.active);
    for l in &session.doc.layers {
        let mut tracks: BTreeMap<Prop, Vec<Key>> = BTreeMap::new();
        let mut t = 0;
        for f in &a.frames {
            if let Some(s) = f.layers.get(&l.id) {
                for (prop, value) in [
                    (Prop::Position, PropValue::Pair([s.x as f64, s.y as f64])),
                    (Prop::Opacity, PropValue::Number(super::eval::opacity_to_percent(s.opacity).min(100.0))),
                    (Prop::Visible, PropValue::Flag(s.visible)),
                    (Prop::Style, PropValue::Style(s.style.clone())),
                ] {
                    let keys = tracks.entry(prop).or_default();
                    if keys.last().is_none_or(|k| k.value != value) {
                        keys.push(Key { time: t, value, interp: Interp::Hold });
                    }
                }
            }
            t += f.delay;
        }
        let tracks: BTreeMap<Prop, Track> = tracks.into_iter().filter(|(_, k)| k.len() > 1).map(|(p, k)| (p, Track::from_keys(k))).collect();
        if !tracks.is_empty() {
            v.clip_mut(l.id).tracks = tracks;
        }
    }
    let exact = a.frames.iter().all(|f| f.opacity == 255 && !matches!(f.dispose, Dispose::Keep | Dispose::Previous));
    state.timeline = Timeline::Video(v);
    Ok(exact)
}

/// True when frames can store everything that the timeline does.
pub fn fits_frames(v: &VideoTimeline) -> bool {
    v.light.keys().is_empty()
        && v.clips.values().all(|c| {
            c.media.is_none()
                && c.link_mask.is_none()
                && c.intro.is_none_or(|t| t.kind == TransitionKind::Fade)
                && c.outro.is_none_or(|t| t.kind == TransitionKind::Fade)
                && c.tracks.keys().all(|p| matches!(p, Prop::Position | Prop::Opacity | Prop::Visible | Prop::Style))
        })
        && !v.subpixel
}

/// Changes a video timeline into frames with layer states. Equal frames become one frame.
pub fn to_frames(state: &mut State, session: &StudioSession) -> Result<usize, String> {
    let v = state.video()?.clone();
    let tree = super::eval::Tree::new(&session.doc);
    let rest = capture_layers(session, None);
    let ids: Vec<u32> = session.doc.layers.iter().map(|l| l.id).collect();
    let mut frames: Vec<Arc<AnimFrame>> = Vec::new();
    let (first, last) = (v.rate.nearest_frame(v.work.0), v.rate.nearest_frame(v.work.1));
    let mut active = 0;
    for n in first..last.max(first + 1) {
        let t = v.rate.frame_start(n);
        let delay = v.rate.frame_start(n + 1) - t;
        let m = super::eval::video(&session.doc, &tree, &v, &state.media, &|i| rest[&ids[i]].style.clone(), t);
        let layers: BTreeMap<u32, LayerState> = m
            .layers
            .iter()
            .zip(&ids)
            .map(|(view, id)| {
                let style = view.style.clone().unwrap_or_else(|| rest[id].style.clone());
                (
                    *id,
                    LayerState {
                        visible: view.visible,
                        x: view.matrix.e.round() as i32,
                        y: view.matrix.f.round() as i32,
                        opacity: view.opacity,
                        style,
                    },
                )
            })
            .collect();
        let full = frames.len() >= MAX_FRAMES;
        match frames.last_mut() {
            Some(f) if f.layers == layers => Arc::make_mut(f).delay += delay,
            _ if full => return Err(format!("The result would have more than {MAX_FRAMES} frames")),
            _ => {
                let name = format!("Frame {}", frames.len() + 1);
                frames.push(Arc::new(AnimFrame { id: state.new_id(), name, delay, dispose: Dispose::Auto, opacity: 255, layers }));
            }
        }
        if t <= v.current {
            active = frames.len() - 1;
        }
    }
    let count = frames.len();
    state.timeline = Timeline::Frames(FrameAnimation { frames, active, plays: v.plays, new_layers_in_all_frames: true, propagate_first: false });
    Ok(count)
}
