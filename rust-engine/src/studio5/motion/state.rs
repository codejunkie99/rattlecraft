//! The session state of the timeline, and its connection to the document.
//!
//! The document always shows the active frame or the playhead. [`State::synced`] reads the edits
//! that the user made in the document since the last command. [`edit`] runs one timeline command
//! as one undo step, and [`show`] writes the selected moment back into the document.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::audio::{AudioClip, Sound};
use super::eval::{self, Tree};
use super::export::Job;
use super::media::Media;
use super::model::*;
use super::render::FrameCache;
use super::style::StyleState;
use super::time::{Ticks, from_seconds};
use crate::rt_core::doc::Document;
use crate::session::StudioSession;
use crate::studio5::AreaState;

/// Playback data for the timeline panel. It belongs to the application, not to the document.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Playback {
    pub playing: bool,
    /// The clock of the caller, in seconds, when the playback started.
    pub started_at: f64,
    /// The timeline time when the playback started.
    pub from: Ticks,
    /// The last frame that the panel showed, counted from the start of the playback.
    pub last: i64,
    pub shown: u64,
    pub dropped: u64,
}

#[derive(Clone, Default)]
pub struct State {
    pub timeline: Timeline,
    pub audio: Vec<AudioClip>,
    pub sounds: BTreeMap<u32, Arc<Sound>>,
    pub media: BTreeMap<u32, Arc<Media>>,
    pub(super) next_id: u32,
    /// The size of the document at the last command.
    pub(super) doc_size: (u32, u32),
    /// The offsets of the layers before a transform that is not complete.
    pub(super) before: BTreeMap<u32, [i32; 2]>,
    /// Set in the session of a background export.
    pub(super) job: Option<Arc<Job>>,
    /// Application state: the frames for playback.
    pub cache: Arc<FrameCache>,
    pub playback: Playback,
}

impl AreaState for State {
    fn on_document_replaced(&mut self, doc: &Document) {
        self.cache.clear();
        *self = State { cache: self.cache.clone(), doc_size: (doc.w, doc.h), ..Default::default() };
    }

    fn restore_from(&mut self, snapshot: &Self) {
        let (cache, playback) = (self.cache.clone(), self.playback);
        *self = State { cache, playback, ..snapshot.clone() };
    }

    fn save_chunks(&self) -> Vec<super::super::Chunk> {
        super::store::save(self)
    }

    fn load_chunks(&mut self, chunks: &[super::super::Chunk]) -> Result<(), String> {
        super::store::load(self, chunks)
    }
}

impl State {
    /// Gives an error after the caller cancelled a background export.
    pub(super) fn check_job(&self) -> Result<(), String> {
        self.job.as_ref().map_or(Ok(()), |j| j.check())
    }

    pub fn new_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    pub fn frames(&self) -> Result<&FrameAnimation, String> {
        match &self.timeline {
            Timeline::Frames(a) => Ok(a),
            _ => Err("The document has no frame animation. Use `timeline.createFrames` first.".into()),
        }
    }

    pub fn frames_mut(&mut self) -> Result<&mut FrameAnimation, String> {
        self.frames()?;
        match &mut self.timeline {
            Timeline::Frames(a) => Ok(a),
            _ => Err("The document has no frame animation".into()),
        }
    }

    pub fn video(&self) -> Result<&VideoTimeline, String> {
        match &self.timeline {
            Timeline::Video(v) => Ok(v),
            _ => Err("The document has no video timeline. Use `timeline.createVideo` first.".into()),
        }
    }

    pub fn video_mut(&mut self) -> Result<&mut VideoTimeline, String> {
        self.video()?;
        match &mut self.timeline {
            Timeline::Video(v) => Ok(v),
            _ => Err("The document has no video timeline".into()),
        }
    }

    pub fn duration(&self) -> Ticks {
        match &self.timeline {
            Timeline::None => 0,
            Timeline::Frames(a) => a.duration(),
            Timeline::Video(v) => v.duration,
        }
    }

    /// The state with the edits that the user made in the document.
    pub fn synced(&self, session: &StudioSession) -> State {
        let mut s = self.clone();
        let doc = &session.doc;
        let old = s.doc_size;
        s.doc_size = (doc.w, doc.h);
        // "Image Size" scales the layers. Then the distances between the frames scale too.
        let resized = old != s.doc_size && old.0 > 0 && old.1 > 0 && session.history_labels.last().is_some_and(|l| l == "Image Size");
        let scale = if resized { [doc.w as f64 / old.0 as f64, doc.h as f64 / old.1 as f64] } else { [1.0; 2] };
        let moved = old != s.doc_size && old.0 > 0;
        match &mut s.timeline {
            Timeline::None => {
                if let Some(a) = migrate_v4(session, &mut s.next_id) {
                    s.timeline = Timeline::Frames(a);
                }
            }
            Timeline::Frames(a) => sync_frames(a, session, moved.then_some(scale)),
            Timeline::Video(v) => sync_video(v, session, moved.then_some(scale)),
        }
        s
    }
}

pub fn capture_layers(session: &StudioSession, old: Option<&AnimFrame>) -> BTreeMap<u32, LayerState> {
    let mut out = BTreeMap::new();
    for l in &session.doc.layers {
        let style = StyleState::capture_shared(session, l, old.and_then(|f| f.layers.get(&l.id)).map(|s| &s.style));
        out.insert(l.id, LayerState { visible: l.flags.visible, x: l.offset_x, y: l.offset_y, opacity: l.opacity, style });
    }
    out
}

fn sync_frames(a: &mut FrameAnimation, session: &StudioSession, moved: Option<[f64; 2]>) {
    if a.frames.is_empty() {
        return;
    }
    a.active = a.active.min(a.frames.len() - 1);
    let before = a.frames[a.active].clone();
    let now = capture_layers(session, Some(&before));
    if now == before.layers {
        return;
    }
    let propagate = a.propagate_first && a.active == 0;
    for (i, f) in a.frames.iter_mut().enumerate() {
        if i == a.active {
            Arc::make_mut(f).layers = now.clone();
            continue;
        }
        let f = Arc::make_mut(f);
        f.layers.retain(|id, _| now.contains_key(id));
        for (id, new) in &now {
            let Some(own) = f.layers.get_mut(id) else {
                f.layers.insert(*id, LayerState { visible: new.visible && a.new_layers_in_all_frames, ..new.clone() });
                continue;
            };
            let Some(old) = before.layers.get(id) else { continue };
            if let Some([sx, sy]) = moved {
                // The canvas changed. The distances to the active frame stay the same.
                own.x = (new.x as f64 + (own.x as f64 - old.x as f64) * sx).round() as i32;
                own.y = (new.y as f64 + (own.y as f64 - old.y as f64) * sy).round() as i32;
            } else if propagate {
                own.x = own.x.saturating_add(new.x.saturating_sub(old.x));
                own.y = own.y.saturating_add(new.y.saturating_sub(old.y));
            }
            if propagate {
                own.opacity = (own.opacity as i32 + new.opacity as i32 - old.opacity as i32).clamp(0, 255) as u8;
                if new.visible != old.visible {
                    own.visible = new.visible;
                }
                if new.style != old.style {
                    own.style = new.style.clone();
                }
            }
        }
    }
}

fn sync_video(v: &mut VideoTimeline, session: &StudioSession, moved: Option<[f64; 2]>) {
    let doc = &session.doc;
    let tree = Tree::new(doc);
    let t = v.current;
    let ids: Vec<u32> = doc.layers.iter().map(|l| l.id).collect();
    v.clips.retain(|id, _| ids.contains(id));
    for g in &mut v.groups {
        g.layers.retain(|id| ids.contains(id));
    }
    v.groups.retain(|g| !g.layers.is_empty());
    let shown = eval::doc_values(doc, &tree, v, t);
    let offset = |i: usize| [doc.layers[i].offset_x as f64, doc.layers[i].offset_y as f64];
    for (i, l) in doc.layers.iter().enumerate() {
        if !v.clips.get(&l.id).is_some_and(|c| !c.tracks.is_empty()) {
            continue;
        }
        let want = &shown[i];
        let style = v.clips[&l.id].tracks.contains_key(&Prop::Style).then(|| Arc::new(StyleState::capture(session, l)));
        let source = v.clips[&l.id].source_time(t);
        let mut changes: Vec<(Prop, PropValue)> = Vec::new();
        if want.offset.map(|o| o.round() as i64) != [l.offset_x as i64, l.offset_y as i64] {
            let (o, g) = (offset(i), tree.group_offset(i, offset));
            let new = [o[0] - g[0], o[1] - g[1]];
            if let (Some([sx, sy]), Some(track)) = (moved, v.clip_mut(l.id).tracks.get_mut(&Prop::Position)) {
                let old = [want.offset[0], want.offset[1]];
                track.map_values(|p| {
                    if let PropValue::Pair(p) = p {
                        *p = [new[0] + (p[0] - old[0]) * sx, new[1] + (p[1] - old[1]) * sy];
                    }
                });
            } else {
                changes.push((Prop::Position, PropValue::Pair(new)));
            }
        }
        if want.opacity != l.opacity {
            changes.push((Prop::Opacity, PropValue::Number(eval::opacity_to_percent(l.opacity).min(100.0))));
        }
        if want.visible != l.flags.visible {
            changes.push((Prop::Visible, PropValue::Flag(l.flags.visible)));
        }
        if want.mask_enabled != l.flags.mask_enabled {
            changes.push((Prop::MaskEnabled, PropValue::Flag(l.flags.mask_enabled)));
        }
        if let (Some(now), Some(old)) = (style, &want.style)
            && *now != **old
        {
            changes.push((Prop::Style, PropValue::Style(now)));
        }
        for (prop, value) in changes {
            // A property with keyframes gets a keyframe at the playhead. Without keyframes the
            // value of the document is the value for the complete clip.
            if let Some(track) = v.clip_mut(l.id).tracks.get_mut(&prop).filter(|t| !t.keys().is_empty()) {
                let interp = track.keys()[track.keys().partition_point(|k| k.time <= source).saturating_sub(1)].interp;
                track.insert(Key { time: source, value, interp });
            }
        }
    }
}

/// Reads the frames of the older timeline. The untouched example of a new document is no data.
fn migrate_v4(session: &StudioSession, next_id: &mut u32) -> Option<FrameAnimation> {
    let old = &session.timeline;
    let example = old.frames.len() == 3
        && old
            .frames
            .iter()
            .zip([(180, 0, 100), (180, -4, 95), (220, -8, 100)])
            .enumerate()
            .all(|(i, (f, e))| f.name == format!("Frame {}", i + 1) && (f.duration_ms as i64, f.offset_y as i64, f.opacity_pct as i64) == e);
    if old.frames.is_empty() || example {
        return None;
    }
    let doc = &session.doc;
    let top = doc.layers.len().saturating_sub(1);
    let rest = capture_layers(session, None);
    let frames: Vec<Arc<AnimFrame>> = old
        .frames
        .iter()
        .map(|f| {
            *next_id += 1;
            let mut layers = rest.clone();
            for (i, l) in doc.layers.iter().enumerate() {
                if let Some(s) = layers.get_mut(&l.id) {
                    s.visible = f.layer_vis.get(i).copied().unwrap_or(l.flags.visible);
                    // The old player moved the top layer and all text layers.
                    if i == top || l.kind == crate::rt_core::doc::LayerKind::Text {
                        s.y = s.y.saturating_add(f.offset_y);
                    }
                }
            }
            Arc::new(AnimFrame {
                id: *next_id,
                name: f.name.clone(),
                delay: from_seconds(f.duration_ms as f64 / 1000.0).unwrap_or(0),
                dispose: Dispose::Auto,
                opacity: (f.opacity_pct as f64 * 2.55).round().clamp(0.0, 255.0) as u8,
                layers,
            })
        })
        .collect();
    let active = old.active_frame.min(frames.len() - 1);
    Some(FrameAnimation { frames, active, plays: if old.loop_forever { 0 } else { 1 }, new_layers_in_all_frames: true, propagate_first: false })
}

/// Writes the active frame or the values at the playhead into the document.
pub fn show(session: &mut StudioSession) {
    match session.v5.motion.timeline.clone() {
        Timeline::None => {}
        Timeline::Frames(a) => {
            let Some(f) = a.frames.get(a.active) else { return };
            for i in 0..session.doc.layers.len() {
                let Some(s) = f.layers.get(&session.doc.layers[i].id) else { continue };
                let l = &mut session.doc.layers[i];
                (l.flags.visible, l.offset_x, l.offset_y, l.opacity) = (s.visible, s.x, s.y, s.opacity);
                s.style.apply(session, i);
            }
        }
        Timeline::Video(v) => {
            let values = eval::doc_values(&session.doc, &Tree::new(&session.doc), &v, v.current);
            for (i, d) in values.into_iter().enumerate() {
                let l = &mut session.doc.layers[i];
                (l.flags.visible, l.opacity, l.flags.mask_enabled) = (d.visible, d.opacity, d.mask_enabled);
                (l.offset_x, l.offset_y) = (d.offset[0].round() as i32, d.offset[1].round() as i32);
                if let Some(s) = d.style {
                    s.apply(session, i);
                }
            }
        }
    }
}

/// Runs one change of the timeline as one undo step. When `f` fails, nothing changes.
pub fn edit<T>(session: &mut StudioSession, label: &str, f: impl FnOnce(&mut State, &StudioSession) -> Result<T, String>) -> Result<T, String> {
    let mut next = session.v5.motion.synced(session);
    let out = f(&mut next, session)?;
    session.push_history(label);
    session.v5.motion = next;
    show(session);
    Ok(out)
}

/// Selects another frame or time. This is not an undo step, and the document does not count as
/// changed.
pub fn select<T>(session: &mut StudioSession, f: impl FnOnce(&mut State) -> Result<T, String>) -> Result<T, String> {
    let mut next = session.v5.motion.synced(session);
    let out = f(&mut next)?;
    session.v5.motion = next;
    show(session);
    Ok(out)
}
