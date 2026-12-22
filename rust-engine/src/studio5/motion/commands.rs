//! The commands of the timeline.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};

use super::audio::{self, AudioClip};
use super::codec::{anim, png};
use super::export;
use super::frames::{self, DEFAULT_DELAY, TweenParts};
use super::interp::Interp;
use super::model::*;
use super::render::{At, CACHE_LIMIT, render_frame, render_frames};
use super::state::{Playback, State, capture_layers, edit, select};
use super::style::StyleState;
use super::time::{FrameRate, SECOND, Ticks, from_seconds, to_seconds};
use super::{eval, video};
use crate::rt_core::color::{Rgba8, blend_rgba8};
use crate::rt_core::doc::Document;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::params::Params;

pub const WHICH: &[&str] = &["index", "next", "previous", "first", "last"];
pub const EDGES: &[&str] = &["start", "end"];
pub const TRANSITIONS: &[&str] = &["fade", "crossFade", "black", "white", "color", "none"];

type Reply = Result<Value, String>;

/// A time in seconds. Without the key the result is `None`.
fn seconds(p: Params, key: &str) -> Result<Option<Ticks>, String> {
    match p.get(key) {
        None => Ok(None),
        Some(v) => from_seconds(v.as_f64().ok_or_else(|| format!("`{key}` must be a time in seconds"))?).map(Some),
    }
}

/// A time on a video timeline: seconds, or a timecode such as "00:00:02:12". The result is the
/// start of the nearest frame.
fn moment(p: Params, key: &str, v: &VideoTimeline) -> Result<Option<Ticks>, String> {
    if let Some(Value::String(s)) = p.get(key) {
        return Ok(Some(v.rate.frame_start(v.rate.parse_timecode(s, v.drop_frame)? - v.start_frame)));
    }
    Ok(seconds(p, key)?.map(|t| video::snap(v.rate, t)))
}

/// `time`, or `frame` as a frame number, or the playhead.
fn position(p: Params, v: &VideoTimeline) -> Result<Ticks, String> {
    if p.has("frame") {
        return Ok(v.rate.frame_start(p.i32("frame", 0, 0..=i32::MAX)? as i64));
    }
    let t = moment(p, "time", v)?.unwrap_or(v.current);
    if t < 0 { Err("`time` must not be negative".into()) } else { Ok(t) }
}

fn layer(session: &StudioSession, p: Params) -> Result<u32, String> {
    let id = p.u32("layer", 0, 0..=u32::MAX)?;
    let layers = &session.doc.layers;
    if id == 0 {
        return layers.get(session.active_layer_idx()).map(|l| l.id).ok_or_else(|| "The document has no layer".into());
    }
    layers.iter().any(|l| l.id == id).then_some(id).ok_or_else(|| format!("There is no layer with the id {id}"))
}

fn index(p: Params, a: &FrameAnimation) -> Result<usize, String> {
    let i = p.u32("index", a.active as u32, 0..=u32::MAX)? as usize;
    if i < a.frames.len() { Ok(i) } else { Err(format!("`index` must be between 0 and {}", a.frames.len() - 1)) }
}

fn frames_reply(session: &StudioSession) -> Value {
    match &session.v5.motion.timeline {
        Timeline::Frames(a) => {
            json!({"ok": true, "type": "frames", "frames": a.frames.len(), "active": a.active, "duration": to_seconds(a.duration()), "plays": a.plays})
        }
        Timeline::Video(v) => {
            json!({"ok": true, "type": "video", "frames": v.frame_count(), "duration": to_seconds(v.duration), "time": to_seconds(v.current),
            "frame": v.rate.frame_at(v.current), "timecode": v.timecode(v.current), "fps": v.rate.fps(), "rate": [v.rate.num(), v.rate.den()]})
        }
        Timeline::None => json!({"ok": true, "type": "none", "frames": 0}),
    }
}

/// A change of the frame animation. A document without a timeline gets one first.
fn change_frames(session: &mut StudioSession, label: &str, start: bool, f: impl FnOnce(&mut State, &StudioSession) -> Result<(), String>) -> Reply {
    edit(session, label, |s, doc| {
        if start && s.timeline == Timeline::None {
            let delay = from_seconds(DEFAULT_DELAY)?;
            frames::create(s, doc, delay)?;
        }
        f(s, doc)
    })?;
    Ok(frames_reply(session))
}

fn clip_reply(session: &StudioSession, id: u32) -> Reply {
    let v = session.v5.motion.video()?;
    let c = v.clip(id);
    Ok(
        json!({"layer": id, "start": to_seconds(c.start), "end": to_seconds(c.end()), "duration": to_seconds(c.duration), "offset": to_seconds(c.offset),
        "speed": c.speed as f64 / 100.0, "timelineDuration": to_seconds(v.duration)}),
    )
}

fn write_file(
    session: &mut StudioSession,
    p: Params,
    name: &str,
    make: impl FnOnce(&StudioSession, &State, Params) -> Result<(Vec<u8>, usize), String>,
) -> Reply {
    let state = session.v5.motion.synced(session);
    let path = session.output_path(p.0, name);
    session.io.resolve_write(&path)?;
    let (bytes, frames) = make(session, &state, p)?;
    state.check_job()?;
    let written = session.io.write(&path, &bytes)?.display().to_string();
    Ok(json!({"ok": true, "path": written, "bytes": bytes.len(), "frames": frames}))
}

/// Replaces the document with one layer for each picture.
pub fn open_pictures(session: &mut StudioSession, title: &str, pictures: Vec<(Surface, Ticks)>, plays: u32) {
    let (w, h) = pictures.first().map_or((1, 1), |p| (p.0.w, p.0.h));
    let mut doc = Document::new(w, h, Rgba8::transparent());
    doc.layers.clear();
    let mut state = State::default();
    frames::layers_from_pictures(&mut state, &mut doc, Default::default(), pictures, plays);
    doc.active_layer = 0;
    session.replace_document(doc, title, None);
    let motion = &mut session.v5.motion;
    (motion.timeline, motion.next_id) = (state.timeline, state.next_id);
}

/// Adds one layer for each picture to the document, and shows them as frames.
fn add_pictures(session: &mut StudioSession, label: &str, pictures: Vec<(Surface, Ticks)>, plays: u32) {
    let rest = capture_layers(session, None);
    let mut next = session.v5.motion.synced(session);
    session.push_history(label);
    frames::layers_from_pictures(&mut next, &mut session.doc, rest, pictures, plays);
    session.v5.motion = next;
    super::state::show(session);
}

fn all_pictures(session: &StudioSession, list: Vec<(At, Ticks)>) -> Result<Vec<(Surface, Ticks)>, String> {
    frames::check_layers(list.len(), session.doc.w, session.doc.h)?;
    let at: Vec<At> = list.iter().map(|f| f.0).collect();
    let mut out: Vec<(Surface, Ticks)> = Vec::new();
    render_frames(session, &at, None, |i, s| {
        match out.last_mut() {
            Some((old, delay)) if old.data == s.data => *delay += list[i].1,
            _ => out.push((s, list[i].1)),
        }
        Ok(())
    })?;
    Ok(out)
}

fn key_value(session: &StudioSession, v: &VideoTimeline, p: Params, id: u32, prop: Prop, t: Ticks) -> Result<PropValue, String> {
    let l = session.doc.layers.iter().find(|l| l.id == id).ok_or("The layer does not exist")?;
    let number = |v: &Value| v.as_f64().filter(|n| n.is_finite());
    let given = p.get("value");
    let bad = |what: &str| format!("`value` must be {what} for the property `{}`", prop.name());
    let pair = |v: &Value| Some(PropValue::Pair([number(v.get(0)?)?, number(v.get(1)?)?])).filter(|_| v.as_array().is_some_and(|a| a.len() == 2));
    let current = |default: PropValue| v.clip(id).value_at(prop, t).unwrap_or(default);
    Ok(match (prop, given) {
        (Prop::Position, None) => current(PropValue::Pair([l.offset_x as f64, l.offset_y as f64])),
        (Prop::Scale, None) => current(PropValue::Pair([100.0; 2])),
        (Prop::Scale, Some(v)) if v.is_number() => PropValue::Pair([number(v).unwrap_or(100.0); 2]),
        (Prop::MaskPosition, None) => current(PropValue::Pair([0.0; 2])),
        (Prop::GlobalLight, None) => v.light.value_at(prop, t).unwrap_or(PropValue::Pair([120.0, 30.0])),
        (Prop::Position | Prop::Scale | Prop::MaskPosition | Prop::GlobalLight, Some(v)) => pair(v).ok_or_else(|| bad("two numbers"))?,
        (Prop::Rotation, None) => current(PropValue::Number(0.0)),
        (Prop::Opacity, None) => current(PropValue::Number(eval::opacity_to_percent(l.opacity).min(100.0))),
        (Prop::Rotation | Prop::Opacity, Some(v)) => PropValue::Number(number(v).ok_or_else(|| bad("a number"))?),
        (Prop::Visible, None) => current(PropValue::Flag(l.flags.visible)),
        (Prop::MaskEnabled, None) => current(PropValue::Flag(l.flags.mask_enabled)),
        (Prop::Visible | Prop::MaskEnabled, Some(v)) => PropValue::Flag(v.as_bool().ok_or_else(|| bad("true or false"))?),
        // The style of the layer in the document is the value.
        (Prop::Style, _) => PropValue::Style(Arc::new(StyleState::capture(session, l))),
        (Prop::TextWarp, None) => current(PropValue::Warp(Warp::default())),
        (Prop::TextWarp, Some(v)) => {
            let kind = v.get("kind").and_then(Value::as_str).and_then(WarpKind::from_name).ok_or_else(|| bad("an object with `kind` and `bend`"))?;
            let amount = |k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            PropValue::Warp(Warp { kind, bend: amount("bend"), horizontal: amount("horizontal"), vertical: amount("vertical") })
        }
    })
}

fn property(p: Params) -> Result<Prop, String> {
    let name = p.str_or("property", "position")?;
    Prop::from_name(name).ok_or_else(|| format!("`property` must be one of: {}", PROP_NAMES.join(", ")))
}

fn split(session: &mut StudioSession, p: Params) -> Reply {
    let id = layer(session, p)?;
    let mut state = session.v5.motion.synced(session);
    let t = position(p, state.video()?)?;
    let clip = state.video()?.clip(id);
    if t <= clip.start || t >= clip.end() {
        return Err("The cut must be inside the clip".into());
    }
    let from = session.doc.find_layer_index(id).ok_or("The layer does not exist")?;
    if session.doc.layers[from].kind == crate::rt_core::doc::LayerKind::Group {
        return Err("A group cannot be split. Split the layers in the group.".into());
    }
    // The command of the engine copies all data of the layer, and it is the undo step.
    let before: Vec<u32> = session.doc.layers.iter().map(|l| l.id).collect();
    let (active, recording) = (session.doc.active_layer, std::mem::replace(&mut session.recording, false));
    session.doc.active_layer = from;
    let result = session.dispatch("layer.duplicateLayer", &json!({}));
    session.recording = recording;
    if let Err(e) = result {
        session.doc.active_layer = active;
        return Err(e);
    }
    let copy = session.doc.layers.iter().map(|l| l.id).find(|i| !before.contains(i)).ok_or("The layer could not be copied")?;
    if let (Some(a), Some(b)) = (session.doc.find_layer_index(copy), session.doc.find_layer_index(id)) {
        let l = session.doc.layers.remove(a);
        session.doc.layers.insert((b + 1).min(session.doc.layers.len()), l);
        session.doc.active_layer = b + 1;
    }
    video::split(state.video_mut()?, id, copy, t)?;
    session.v5.motion = state;
    super::state::show(session);
    let mut reply = clip_reply(session, id)?;
    reply["second"] = clip_reply(session, copy)?;
    Ok(reply)
}

fn set_transition(v: &mut VideoTimeline, p: Params, id: u32) -> Result<(), String> {
    let at_start = p.str_or("edge", "start")?.eq_ignore_ascii_case("start");
    let kind = p.str_or("kind", "fade")?;
    let mut c = v.clip(id);
    let transition = if kind.eq_ignore_ascii_case("none") {
        None
    } else {
        let kind = TransitionKind::from_name(kind).ok_or_else(|| format!("`kind` must be one of: {}", TRANSITIONS.join(", ")))?;
        let duration = video::snap(v.rate, seconds(p, "duration")?.unwrap_or(SECOND));
        if duration <= 0 || duration > c.duration {
            return Err("The transition must not be longer than the clip".into());
        }
        if kind == TransitionKind::CrossFade {
            let previous = v.group_of(id).and_then(|g| {
                let i = v.groups[g].layers.iter().position(|l| *l == id)?;
                i.checked_sub(1).map(|i| v.groups[g].layers[i])
            });
            let previous = previous.ok_or("A cross fade needs a clip before this one in a video group")?;
            if !at_start || duration > v.clip(previous).duration {
                return Err("A cross fade is at the start of a clip, and it must not be longer than the clip before".into());
            }
        }
        let color = p.color("color", Rgba8::black())?;
        Some(Transition { kind, duration, color: [color.r, color.g, color.b] })
    };
    if at_start {
        c.intro = transition
    } else {
        c.outro = transition
    }
    video::set_clip(v, id, c)
}

fn sequence_files(session: &StudioSession, pattern: &str) -> Result<Vec<std::path::PathBuf>, String> {
    let path = Path::new(pattern);
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().and_then(|n| n.to_str()).ok_or("`path` must have a file name")?;
    // The parts of the name before and after the number.
    let (before, after) = if let Some(i) = name.find('#') {
        (name[..i].to_string(), name[i..].trim_start_matches('#').to_string())
    } else if let Some(i) = name.find('%') {
        let rest = name[i + 1..].trim_start_matches(|c: char| c.is_ascii_digit());
        (name[..i].to_string(), rest.strip_prefix('d').ok_or("The number in `path` must have the form `%04d`")?.to_string())
    } else {
        let dot = name.rfind('.').unwrap_or(name.len());
        (name[..dot].trim_end_matches(|c: char| c.is_ascii_digit()).to_string(), name[dot..].to_string())
    };
    let mut found: Vec<(u64, std::path::PathBuf)> = session
        .io
        .read_dir(folder)?
        .into_iter()
        .filter_map(|f| {
            let n = f.file_name()?.to_str()?.strip_prefix(before.as_str())?.strip_suffix(after.as_str())?.to_string();
            (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then(|| n.parse().ok().map(|n| (n, f))).flatten()
        })
        .collect();
    found.sort();
    if found.is_empty() { Err(format!("There are no pictures for `{pattern}`")) } else { Ok(found.into_iter().map(|f| f.1).collect()) }
}

/// All frames, clips, keyframes, markers, groups and sounds in one flat list for the timeline
/// panel. Times are in seconds.
pub fn items(session: &StudioSession) -> Vec<Value> {
    let state = session.v5.motion.synced(session);
    let mut out = Vec::new();
    let s = to_seconds;
    match &state.timeline {
        Timeline::None => {}
        Timeline::Frames(a) => {
            let mut t = 0;
            for (i, f) in a.frames.iter().enumerate() {
                out.push(json!({"type": "frame", "id": f.id, "index": i, "name": f.name, "start": s(t), "end": s(t + f.delay), "delay": s(f.delay),
                    "dispose": f.dispose.name(), "opacity": f.opacity as f64 / 2.55, "active": i == a.active}));
                t += f.delay;
            }
        }
        Timeline::Video(v) => {
            for l in &session.doc.layers {
                let c = v.clip(l.id);
                let edge = |t: Option<Transition>| t.map(|t| json!({"kind": t.kind.name(), "duration": s(t.duration), "color": t.color}));
                out.push(json!({"type": "clip", "layer": l.id, "name": String::from_utf8_lossy(&l.name), "start": s(c.start), "end": s(c.end()), "offset": s(c.offset),
                    "speed": c.speed as f64 / 100.0, "video": c.media.is_some(), "intro": edge(c.intro), "outro": edge(c.outro), "group": v.group_of(l.id).map(|g| v.groups[g].id)}));
                for (prop, track) in &c.tracks {
                    for (i, k) in track.keys().iter().enumerate() {
                        let t = c.timeline_time(k.time);
                        out.push(
                            json!({"type": "keyframe", "layer": l.id, "property": prop.name(), "index": i, "time": s(t), "frame": v.rate.frame_at(t),
                            "value": value_json(&k.value), "interp": k.interp.to_json()}),
                        );
                    }
                }
            }
            for (i, k) in v.light.keys().iter().enumerate() {
                out.push(json!({"type": "keyframe", "layer": null, "property": "globalLight", "index": i, "time": s(k.time), "frame": v.rate.frame_at(k.time),
                    "value": value_json(&k.value), "interp": k.interp.to_json()}));
            }
            for g in &v.groups {
                out.push(json!({"type": "group", "id": g.id, "name": g.name, "layers": g.layers}));
            }
            for m in &v.markers {
                out.push(json!({"type": "marker", "id": m.id, "start": s(m.time), "end": s(m.time + m.duration), "name": m.name, "comment": m.comment, "color": m.color}));
            }
        }
    }
    for a in &state.audio {
        out.push(json!({"type": "audio", "id": a.id, "name": a.name, "start": s(a.start), "end": s(a.start + a.duration), "offset": s(a.offset), "gain": a.gain_db,
            "pan": a.pan * 100.0, "fadeIn": s(a.fade_in), "fadeOut": s(a.fade_out), "mute": a.mute}));
    }
    out
}

fn value_json(v: &PropValue) -> Value {
    match v {
        PropValue::Pair(p) => json!(p),
        PropValue::Number(n) => json!(n),
        PropValue::Flag(f) => json!(f),
        PropValue::Style(_) => json!("style"),
        PropValue::Warp(w) => json!({"kind": w.kind.name(), "bend": w.bend, "horizontal": w.horizontal, "vertical": w.vertical}),
    }
}

/// The picture for the canvas at the playhead or the active frame, from the frame cache. The
/// onion skin is part of it.
pub fn playback_frame(session: &StudioSession, scale: f64) -> Result<Arc<Surface>, String> {
    let motion = &session.v5.motion;
    let at = match &motion.timeline {
        Timeline::None => At::Index(0),
        Timeline::Frames(a) => At::Index(a.active),
        Timeline::Video(v) => At::Time(v.current),
    };
    let main = motion.cache.get(session, at, scale, CACHE_LIMIT)?;
    let Timeline::Video(v) = &motion.timeline else { return Ok(main) };
    let o = v.onion;
    if !o.enabled || motion.playback.playing {
        return Ok(main);
    }
    let mut out = (*main).clone();
    let now = v.rate.nearest_frame(v.current);
    let last = v.frame_count();
    for (count, direction) in [(o.before, -1i64), (o.after, 1)] {
        for k in (1..=count as i64).rev() {
            let n = now + direction * k * o.step as i64;
            if n < 0 || n >= last {
                continue;
            }
            let part = if count > 1 { (k - 1) as f64 / (count - 1) as f64 } else { 0.0 };
            let opacity = (super::style::lerp(o.max_opacity as f64, o.min_opacity as f64, part) * 2.55).round() as u8;
            let skin = motion.cache.get(session, At::Time(v.rate.frame_start(n)), scale, CACHE_LIMIT)?;
            let w = out.w as usize;
            for (i, (p, q)) in out.data.chunks_exact_mut(4).zip(skin.data.chunks_exact(4)).enumerate() {
                let (d, s) = (Rgba8::new(p[0], p[1], p[2], p[3]), Rgba8::new(q[0], q[1], q[2], q[3]));
                let r = blend_rgba8(o.blend, d, s, opacity, (i % w) as u32, (i / w) as u32);
                p.copy_from_slice(&[r.r, r.g, r.b, r.a]);
            }
        }
    }
    Ok(Arc::new(out))
}

fn tick(session: &mut StudioSession, clock: f64) -> Reply {
    let motion = &session.v5.motion;
    let play = motion.playback;
    if !play.playing {
        let mut v = frames_reply(session);
        v["playing"] = json!(false);
        return Ok(v);
    }
    let (from, to, plays) = match &motion.timeline {
        Timeline::Video(v) => (v.work.0, v.work.1, v.plays),
        Timeline::Frames(a) => (0, a.duration(), a.plays),
        Timeline::None => return Err("The document has no timeline".into()),
    };
    let length = (to - from).max(1);
    let passed = from_seconds((clock - play.started_at).max(0.0))? + (play.from - from).clamp(0, length);
    let finished = plays > 0 && passed / length >= plays as i64;
    let t = if finished { to - 1 } else { from + passed % length };
    let number = match &motion.timeline {
        Timeline::Video(v) => (passed / length) * v.rate.frame_count(length) + v.rate.frame_at(t - from),
        Timeline::Frames(a) => (passed / length) * a.frames.len() as i64 + a.frame_at(t) as i64,
        Timeline::None => 0,
    };
    select(session, |s| {
        match &mut s.timeline {
            Timeline::Video(v) => v.current = v.rate.frame_start(v.rate.frame_at(t)),
            Timeline::Frames(a) => a.active = a.frame_at(t),
            Timeline::None => {}
        }
        let p = &mut s.playback;
        p.dropped += (number - p.last - 1).max(0) as u64;
        p.shown += u64::from(number != p.last);
        p.last = number;
        p.playing = !finished;
        Ok(())
    })?;
    let p = session.v5.motion.playback;
    let mut v = frames_reply(session);
    (v["playing"], v["shown"], v["dropped"], v["time"]) = (json!(p.playing), json!(p.shown), json!(p.dropped), json!(to_seconds(t)));
    Ok(v)
}

pub fn dispatch(session: &mut StudioSession, id: &str, p: Params) -> Reply {
    let delay = seconds(p, "delay")?;
    if delay.is_some_and(|d| !(0..=3600 * SECOND).contains(&d)) {
        return Err("`delay` must be between 0 and 3600 seconds".into());
    }
    match id {
        "timeline.createFrames" => {
            change_frames(session, "Create Frame Animation", false, |s, doc| frames::create(s, doc, delay.unwrap_or(from_seconds(DEFAULT_DELAY)?)))
        }
        "timeline.addFrame" => change_frames(session, "New Frame", true, |s, _| {
            let last = s.frames()?.frames.len() - 1;
            let source = s.frames()?.active;
            frames::add_copy(s, source, last + 1, delay).map(drop)
        }),
        "timeline.dupFrame" => change_frames(session, "Duplicate Frame", true, |s, _| {
            let i = index(p, s.frames()?)?;
            frames::add_copy(s, i, i + 1, None).map(drop)
        }),
        "timeline.deleteFrame" => change_frames(session, "Delete Frame", false, |s, _| {
            let i = index(p, s.frames()?)?;
            frames::delete(s.frames_mut()?, i)
        }),
        "timeline.selectFrame" => {
            let which = p.str_or("which", "index")?;
            select(session, |s| {
                let a = s.frames_mut()?;
                let n = a.frames.len();
                a.active = match which {
                    "next" => (a.active + 1) % n,
                    "previous" => (a.active + n - 1) % n,
                    "first" => 0,
                    "last" => n - 1,
                    "index" => index(p, a)?,
                    _ => return Err(format!("`which` must be one of: {}", WHICH.join(", "))),
                };
                Ok(())
            })?;
            Ok(frames_reply(session))
        }
        "timeline.moveFrame" => change_frames(session, "Move Frame", false, |s, _| {
            let a = s.frames_mut()?;
            let last = a.frames.len() as u32 - 1;
            let (from, to) = (p.u32("from", a.active as u32, 0..=last)?, p.u32("to", 0, 0..=last)?);
            frames::move_frame(a, from as usize, to as usize);
            Ok(())
        }),
        "timeline.setFrame" => {
            let dispose = match p.str("dispose")? {
                Some(d) => Some(Dispose::from_name(d).ok_or_else(|| format!("`dispose` must be one of: {}", DISPOSE_NAMES.join(", ")))?),
                None => None,
            };
            let opacity = p.has("opacity").then(|| p.f32("opacity", 100.0, 0.0..=100.0)).transpose()?;
            let (name, all) = (p.str("name")?.filter(|n| !n.is_empty()), p.bool("all", false)?);
            change_frames(session, "Frame Settings", false, |s, _| {
                let a = s.frames_mut()?;
                let i = index(p, a)?;
                for (k, f) in a.frames.iter_mut().enumerate().filter(|(k, _)| all || *k == i) {
                    let f = Arc::make_mut(f);
                    f.delay = delay.unwrap_or(f.delay);
                    f.dispose = dispose.unwrap_or(f.dispose);
                    f.opacity = opacity.map_or(f.opacity, |o| (o as f64 * 2.55).round() as u8);
                    if let (Some(n), true) = (name, k == i) {
                        f.name = n.into();
                    }
                }
                Ok(())
            })
        }
        "timeline.setLoop" => {
            let n = p.u32("plays", 0, 0..=65_535)?;
            edit(session, "Loop Count", |s, _| match &mut s.timeline {
                Timeline::Frames(a) => Ok(a.plays = n),
                Timeline::Video(v) => Ok(v.plays = n),
                Timeline::None => Err("The document has no timeline".to_string()),
            })?;
            Ok(json!({"ok": true, "plays": n}))
        }
        "timeline.tween" => {
            let parts = TweenParts { position: p.bool("position", true)?, opacity: p.bool("opacity", true)?, effects: p.bool("effects", true)? };
            let count = p.u32("count", 5, 1..=999)? as usize;
            let only = if p.bool("allLayers", true)? { None } else { Some(layer(session, p)?) };
            let curve = Interp::from_params(p)?.unwrap_or(Interp::Linear);
            change_frames(session, "Tween", false, |s, _| {
                let i = index(p, s.frames()?)?;
                frames::tween(s, i, count, parts, only, curve)
            })
        }
        "timeline.reverse" => change_frames(session, "Reverse Frames", false, |s, _| Ok(frames::reverse(s.frames_mut()?))),
        "timeline.optimize" => {
            let removed = edit(session, "Optimize Animation", |s, doc| frames::optimize(s, doc))?;
            let mut v = frames_reply(session);
            v["removed"] = json!(removed);
            Ok(v)
        }
        "timeline.unify" => {
            let only = if p.bool("allLayers", false)? { None } else { Some(layer(session, p)?) };
            let on = |k: &str| p.bool(k, true);
            let (a, b, c, d) = (on("position")?, on("opacity")?, on("visibility")?, on("style")?);
            change_frames(session, "Match Layer Across Frames", false, |s, _| Ok(frames::unify(s.frames_mut()?, only, a, b, c, d)))
        }
        "timeline.framesFromLayers" => {
            let keep = p.bool("keepBackground", false)?;
            change_frames(session, "Make Frames From Layers", false, |s, doc| {
                frames::from_layers(s, doc, delay.unwrap_or(from_seconds(DEFAULT_DELAY)?), keep).map(drop)
            })
        }
        "timeline.framesToLayers" => {
            let state = session.v5.motion.synced(session);
            let plan = export::plan(session, &state, p, false)?;
            let plays = plan.plays;
            if state.timeline == Timeline::None {
                return Err("The document has no timeline".into());
            }
            let pictures = all_pictures(session, plan.frames)?;
            add_pictures(session, "Flatten Frames Into Layers", pictures, plays);
            Ok(frames_reply(session))
        }
        "timeline.delete" => {
            if session.v5.motion.timeline == Timeline::None && session.v5.motion.audio.is_empty() {
                return Err("The document has no timeline".into());
            }
            edit(session, "Delete Timeline", |s, _| {
                s.timeline = Timeline::None;
                s.audio.clear();
                s.sounds.clear();
                s.media.clear();
                Ok(())
            })?;
            Ok(frames_reply(session))
        }
        "timeline.createVideo" => {
            let rate = p.get("fps").map(FrameRate::from_json).transpose()?.unwrap_or_default();
            let duration = video::snap(rate, seconds(p, "duration")?.unwrap_or(5 * SECOND)).max(rate.frame_start(1));
            edit(session, "Create Video Timeline", |s, _| {
                if s.timeline != Timeline::None {
                    return Err("The document already has a timeline. Use `timeline.delete` or `timeline.convert`.".into());
                }
                s.timeline = Timeline::Video(VideoTimeline::new(rate, duration));
                Ok(())
            })?;
            Ok(frames_reply(session))
        }
        "timeline.convert" => {
            let state = session.v5.motion.synced(session);
            let mut exact = true;
            match &state.timeline {
                Timeline::None => return Err("The document has no timeline".into()),
                Timeline::Frames(_) => {
                    let rate = p.get("fps").map(FrameRate::from_json).transpose()?;
                    exact = edit(session, "Convert to Video Timeline", |s, doc| video::from_frames(s, doc, rate))?;
                }
                Timeline::Video(v) if video::fits_frames(v) => {
                    edit(session, "Convert to Frame Animation", |s, doc| video::to_frames(s, doc))?;
                }
                Timeline::Video(v) => {
                    let plays = v.plays;
                    let plan = export::plan(session, &state, p, true)?;
                    let pictures = all_pictures(session, plan.frames)?;
                    add_pictures(session, "Convert to Frame Animation", pictures, plays);
                }
            }
            let mut v = frames_reply(session);
            v["exact"] = json!(exact);
            Ok(v)
        }
        "timeline.settings" => {
            let rate = p.get("fps").map(FrameRate::from_json).transpose()?;
            let duration = seconds(p, "duration")?;
            edit(session, "Timeline Settings", |s, _| {
                let v = s.video_mut()?;
                v.rate = rate.unwrap_or(v.rate);
                v.drop_frame =
                    p.bool("dropFrame", if rate.is_some() { v.rate.supports_drop_frame() } else { v.drop_frame })? && v.rate.supports_drop_frame();
                v.subpixel = p.bool("subpixel", v.subpixel)?;
                if let Some(d) = duration {
                    if d <= 0 {
                        return Err("`duration` must be larger than 0".into());
                    }
                    let whole = v.work == (0, v.duration);
                    v.duration = video::snap(v.rate, d).max(v.rate.frame_start(1));
                    v.work = if whole { (0, v.duration) } else { (v.work.0.min(v.duration - 1), v.work.1.min(v.duration)) };
                }
                v.current = video::snap(v.rate, v.current).min(v.rate.frame_start((v.frame_count() - 1).max(0)));
                Ok(())
            })?;
            let mut out = frames_reply(session);
            let v = session.v5.motion.video()?;
            (out["dropFrame"], out["subpixel"]) = (json!(v.drop_frame), json!(v.subpixel));
            Ok(out)
        }
        "timeline.setWorkArea" => {
            let work = edit(session, "Set Work Area", |s, _| {
                let v = s.video_mut()?;
                let a = moment(p, "start", v)?.unwrap_or(v.work.0);
                let b = moment(p, "end", v)?.unwrap_or(v.work.1).min(v.duration);
                if a < 0 || a >= b {
                    return Err("The start of the work area must be before its end".into());
                }
                v.work = (a, b);
                Ok(v.work)
            })?;
            Ok(json!({"start": to_seconds(work.0), "end": to_seconds(work.1)}))
        }
        "timeline.seek" => {
            select(session, |s| {
                let v = s.video_mut()?;
                v.current = position(p, v)?.min(v.rate.frame_start((v.frame_count() - 1).max(0)));
                Ok(())
            })?;
            Ok(frames_reply(session))
        }
        "timeline.setClip" => {
            let id = layer(session, p)?;
            edit(session, "Clip Settings", |s, doc| {
                let v = s.video_mut()?;
                if p.has("speed") {
                    video::set_speed(v, id, (p.f32("speed", 100.0, 1.0..=10_000.0)? as f64 * 100.0).round() as u32)?;
                }
                let mut c = v.clip(id);
                c.start = moment(p, "start", v)?.unwrap_or(c.start);
                c.duration = moment(p, "duration", v)?.unwrap_or(c.duration);
                c.offset = seconds(p, "offset")?.unwrap_or(c.offset);
                if p.has("linkMask") {
                    let l = doc.doc.layers.iter().find(|l| l.id == id).ok_or("The layer does not exist")?;
                    c.link_mask = p.bool("linkMask", false)?.then_some([l.offset_x as f64, l.offset_y as f64]);
                }
                video::set_clip(v, id, c)
            })?;
            clip_reply(session, id)
        }
        "timeline.trimClip" => {
            let id = layer(session, p)?;
            let start = match p.str_or("edge", "end")? {
                "start" => true,
                "end" => false,
                _ => return Err("`edge` must be start or end".into()),
            };
            edit(session, "Trim Clip", |s, _| {
                let v = s.video_mut()?;
                let t = position(p, v)?;
                video::trim(v, id, start, t)
            })?;
            clip_reply(session, id)
        }
        "timeline.splitClip" => split(session, p),
        "timeline.addKeyframe" => {
            let prop = property(p)?;
            let id = if prop == Prop::GlobalLight { 0 } else { layer(session, p)? };
            let curve = Interp::from_params(p)?.unwrap_or(Interp::Linear);
            let (index, t) = edit(session, "Add Keyframe", |s, doc| {
                let v = s.video_mut()?;
                let t = position(p, v)?;
                let of = if id == 0 { doc.doc.layers.first().map_or(0, |l| l.id) } else { id };
                let value = key_value(doc, v, p, of, prop, t)?;
                Ok((video::add_key(v, &doc.doc, id, prop, t, value, curve)?, t))
            })?;
            Ok(json!({"layer": id, "property": prop.name(), "index": index, "time": to_seconds(t), "interp": curve.to_json()}))
        }
        "timeline.deleteKeyframe" => {
            let prop = property(p)?;
            let id = if prop == Prop::GlobalLight { 0 } else { layer(session, p)? };
            let all = p.bool("all", false)?;
            let left = edit(session, "Delete Keyframe", |s, _| {
                let v = s.video_mut()?;
                let t = position(p, v)?;
                let half = v.rate.frame_start(1) / 2;
                let (time, near) =
                    if prop == Prop::GlobalLight { (t, half) } else { (v.clip(id).source_time(t), half * v.clip(id).speed as i64 / 10_000 + 1) };
                let missing = "There is no keyframe at this time";
                let track = if prop == Prop::GlobalLight { &mut v.light } else { v.clip_mut(id).tracks.get_mut(&prop).ok_or(missing)? };
                if all {
                    track.retain(|_| false);
                } else {
                    let i = track.find_near(time, near).ok_or(missing)?;
                    track.remove(i);
                }
                let left = track.keys().len();
                if left == 0 && prop != Prop::GlobalLight {
                    v.clip_mut(id).tracks.remove(&prop);
                }
                Ok(left)
            })?;
            Ok(json!({"layer": id, "property": prop.name(), "keyframes": left}))
        }
        "timeline.addMarker" => {
            let color = p.color("color", Rgba8::new(255, 160, 0, 255))?;
            let m = edit(session, "Add Marker", |s, _| {
                let id = s.new_id();
                let v = s.video_mut()?;
                if v.markers.len() >= MAX_MARKERS {
                    return Err(format!("A timeline can have {MAX_MARKERS} markers"));
                }
                let (name, comment) = (p.str_or("name", "Marker")?.to_string(), p.str_or("comment", "")?.to_string());
                let duration = seconds(p, "duration")?.unwrap_or(0).max(0);
                let m = Marker { id, time: position(p, v)?, duration, name, comment, color: [color.r, color.g, color.b] };
                v.markers.push(m.clone());
                v.markers.sort_by_key(|m| (m.time, m.id));
                Ok(m)
            })?;
            Ok(json!({"id": m.id, "time": to_seconds(m.time), "name": m.name}))
        }
        "timeline.deleteMarker" | "timeline.deleteGroup" | "timeline.deleteAudioClip" => {
            let n = p.u32("id", 0, 0..=u32::MAX)?;
            if n == 0 {
                return Err("Missing `id`".into());
            }
            let (label, left) = match id {
                "timeline.deleteMarker" => ("Delete Marker", 0),
                "timeline.deleteGroup" => ("Delete Video Group", 1),
                _ => ("Delete Audio Clip", 2),
            };
            let left = edit(session, label, |s, _| {
                let (before, after) = match left {
                    0 => {
                        let v = s.video_mut()?;
                        let k = v.markers.len();
                        v.markers.retain(|m| m.id != n);
                        (k, v.markers.len())
                    }
                    1 => {
                        let v = s.video_mut()?;
                        let k = v.groups.len();
                        v.groups.retain(|m| m.id != n);
                        (k, v.groups.len())
                    }
                    _ => {
                        let k = s.audio.len();
                        s.audio.retain(|m| m.id != n);
                        let used: Vec<u32> = s.audio.iter().map(|a| a.sound).collect();
                        s.sounds.retain(|id, _| used.contains(id));
                        (k, s.audio.len())
                    }
                };
                if before == after { Err(format!("There is no item with the id {n}")) } else { Ok(after) }
            })?;
            Ok(json!({"id": n, "left": left}))
        }
        "timeline.onionSkin" => {
            let o = edit(session, "Onion Skin", |s, _| {
                let v = s.video_mut()?;
                let d = v.onion;
                v.onion = OnionSkin {
                    enabled: p.bool("enabled", true)?,
                    before: p.u32("before", d.before, 0..=8)?,
                    after: p.u32("after", d.after, 0..=8)?,
                    step: p.u32("step", d.step, 1..=1000)?,
                    max_opacity: p.u32("maxOpacity", d.max_opacity as u32, 1..=100)? as u8,
                    min_opacity: p.u32("minOpacity", d.min_opacity as u32, 1..=100)? as u8,
                    blend: match p.str("blend")? {
                        None => d.blend,
                        Some(b) => crate::studio5::blend::from_name(b).ok_or("`blend` is not a blend mode")?,
                    },
                };
                Ok(v.onion)
            })?;
            serde_json::to_value(o).map_err(|e| e.to_string())
        }
        "timeline.createGroup" => {
            let mut layers = Vec::new();
            for v in p.array("layers")?.ok_or("Missing `layers`: a list of layer ids in the order of time")? {
                let id = v
                    .as_u64()
                    .map(|n| n as u32)
                    .filter(|n| session.doc.layers.iter().any(|l| l.id == *n))
                    .ok_or("`layers` must have ids of layers")?;
                if !layers.contains(&id) {
                    layers.push(id);
                }
            }
            if layers.len() < 2 {
                return Err("A video group needs two layers".into());
            }
            let g = edit(session, "New Video Group", |s, _| {
                let id = s.new_id();
                let v = s.video_mut()?;
                if layers.iter().any(|l| v.group_of(*l).is_some()) {
                    return Err("A layer is already in a video group".into());
                }
                v.groups.push(VideoGroup { id, name: p.str_or("name", "Video Group")?.into(), layers: layers.clone() });
                let i = v.groups.len() - 1;
                video::lay_out(v, i);
                Ok(id)
            })?;
            let mut out = frames_reply(session);
            (out["id"], out["layers"]) = (json!(g), json!(layers));
            Ok(out)
        }
        "timeline.setTransition" => {
            let id = layer(session, p)?;
            edit(session, "Transition", |s, _| set_transition(s.video_mut()?, p, id))?;
            clip_reply(session, id)
        }
        "timeline.importAudio" => {
            let path = p.required_str("path")?;
            let name = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("Sound").to_string();
            let sound = Arc::new(audio::read_wav(&name, &session.io.read(path)?)?);
            let start = seconds(p, "start")?.unwrap_or(0).max(0);
            let gain_db = p.f32("gain", 0.0, -96.0..=24.0)? as f64;
            let (duration, rate, channels) = (sound.duration(), sound.rate, sound.channels);
            let n = edit(session, "Add Audio", |s, _| {
                let (id, key) = (s.new_id(), s.new_id());
                s.sounds.insert(key, sound);
                s.audio.push(AudioClip { id, name, sound: key, start, offset: 0, duration, gain_db, pan: 0.0, fade_in: 0, fade_out: 0, mute: false });
                Ok(id)
            })?;
            Ok(json!({"id": n, "duration": to_seconds(duration), "sampleRate": rate, "channels": channels}))
        }
        "timeline.setAudioClip" => {
            let n = p.u32("id", 0, 0..=u32::MAX)?;
            let c = edit(session, "Audio Clip Settings", |s, _| {
                let c = s.audio.iter_mut().find(|c| c.id == n).ok_or_else(|| format!("There is no sound with the id {n}"))?;
                c.start = seconds(p, "start")?.unwrap_or(c.start);
                c.offset = seconds(p, "offset")?.unwrap_or(c.offset);
                c.duration = seconds(p, "duration")?.unwrap_or(c.duration);
                c.fade_in = seconds(p, "fadeIn")?.unwrap_or(c.fade_in);
                c.fade_out = seconds(p, "fadeOut")?.unwrap_or(c.fade_out);
                if c.start < 0 || c.offset < 0 || c.duration <= 0 || c.fade_in < 0 || c.fade_out < 0 {
                    return Err("The times of a sound must not be negative, and it needs a duration".into());
                }
                c.gain_db = p.f32("gain", c.gain_db as f32, -96.0..=24.0)? as f64;
                c.pan = p.f32("pan", c.pan as f32 * 100.0, -100.0..=100.0)? as f64 / 100.0;
                c.mute = p.bool("mute", c.mute)?;
                Ok(c.clone())
            })?;
            Ok(
                json!({"id": c.id, "start": to_seconds(c.start), "duration": to_seconds(c.duration), "gain": c.gain_db, "pan": c.pan * 100.0, "mute": c.mute}),
            )
        }
        "timeline.waveform" => {
            let motion = &session.v5.motion;
            let n = p.u32("id", motion.audio.first().map_or(0, |a| a.id), 0..=u32::MAX)?;
            let clip = motion.audio.iter().find(|c| c.id == n).ok_or_else(|| format!("There is no sound with the id {n}"))?;
            let s = motion.sounds.get(&clip.sound).ok_or("The sound data is missing")?;
            let columns = p.u32("columns", 1000, 1..=16_384)? as usize;
            let w = audio::waveform(s, 0, s.frames(), columns);
            let part = |i: usize| w.iter().map(|c| c[i]).collect::<Vec<f32>>();
            Ok(
                json!({"id": n, "sampleRate": s.rate, "channels": s.channels, "duration": to_seconds(s.duration()), "min": part(0), "max": part(1), "rms": part(2)}),
            )
        }
        "timeline.list" => {
            let mut v = frames_reply(session);
            v["items"] = json!(items(session));
            Ok(v)
        }
        "timeline.renderFrame" => {
            let at = match &session.v5.motion.synced(session).timeline {
                Timeline::Video(v) if !p.has("index") => At::Time(position(p, v)?),
                Timeline::Frames(a) if p.has("time") && !p.has("index") => At::Index(a.frame_at(seconds(p, "time")?.unwrap_or(0))),
                Timeline::Frames(a) => At::Index(index(p, a)?),
                _ => At::Index(p.u32("index", 0, 0..=i32::MAX as u32)? as usize),
            };
            let s = render_frame(session, at, p.f32("scale", 100.0, 1.0..=1600.0)? as f64 / 100.0)?;
            let path = session.output_path(p.0, "frame.png");
            let written = session.io.write(path, &png::encode(&s, 6))?;
            Ok(json!({"path": written.display().to_string(), "width": s.w, "height": s.h}))
        }
        "timeline.play" => {
            let clock = p.f32("clock", 0.0, 0.0..=1.0e9)? as f64;
            let clock = p.get("clock").and_then(Value::as_f64).unwrap_or(clock);
            select(session, |s| {
                let from = match &s.timeline {
                    Timeline::None => return Err("The document has no timeline".into()),
                    Timeline::Frames(a) => a.frame_start(a.active),
                    Timeline::Video(v) => v.current,
                };
                s.playback = Playback { playing: true, started_at: clock, from, last: -1, shown: 0, dropped: 0 };
                if let Timeline::Video(v) = &s.timeline {
                    s.playback.last = v.rate.frame_at((v.current - v.work.0).max(0)) - 1;
                } else if let Timeline::Frames(a) = &s.timeline {
                    s.playback.last = a.active as i64 - 1;
                }
                Ok(())
            })?;
            tick(session, clock)
        }
        "timeline.tick" => {
            let clock = p.get("clock").and_then(Value::as_f64).ok_or("Missing `clock`: the time of the caller in seconds")?;
            tick(session, clock)
        }
        "timeline.stop" => {
            session.v5.motion.playback.playing = false;
            let b = session.v5.motion.playback;
            let mut v = frames_reply(session);
            (v["playing"], v["shown"], v["dropped"]) = (json!(false), json!(b.shown), json!(b.dropped));
            Ok(v)
        }
        "file.export.exportGif" => {
            let state = session.v5.motion.synced(session);
            let setting = session.timeline.out_path.clone();
            let path = session.configured_path(p.0, &setting);
            session.io.resolve_write(&path)?;
            let (bytes, frames) = export::gif_bytes(session, &state, p)?;
            state.check_job()?;
            let written = session.io.write(&path, &bytes)?.display().to_string();
            session.timeline.out_path = written.clone();
            Ok(json!({"ok": true, "path": written, "bytes": bytes.len(), "frames": frames}))
        }
        "file.export.exportApng" => write_file(session, p, "animation.png", |s, m, p| export::anim_bytes(s, m, p, anim::Kind::Apng)),
        "file.export.exportWebpAnimation" => write_file(session, p, "animation.webp", |s, m, p| export::anim_bytes(s, m, p, anim::Kind::WebP)),
        "file.export.exportAvi" => write_file(session, p, "video.avi", export::avi_bytes),
        "file.export.exportMov" => write_file(session, p, "video.mov", export::mov_bytes),
        "file.export.exportY4m" => write_file(session, p, "video.y4m", export::y4m_bytes),
        "file.export.exportImageSequence" => {
            let state = session.v5.motion.synced(session);
            export::sequence(session, &state, p)
        }
        "file.export.exportSpriteSheet" => {
            let state = session.v5.motion.synced(session);
            export::sprite_sheet(session, &state, p)
        }
        "file.export.exportVideo" => {
            let state = session.v5.motion.synced(session);
            export::ffmpeg_export(session, &state, p)
        }
        "file.export.exportAudio" => {
            let state = session.v5.motion.synced(session);
            export::wav(session, &state, p)
        }
        "file.import.animation" => {
            let path = p.required_str("path")?;
            let (pictures, plays) = export::read_animation(&session.io.read(path)?)?;
            let title = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("Animation").to_string();
            open_pictures(session, &title, pictures, plays);
            let mut v = frames_reply(session);
            (v["width"], v["height"]) = (json!(session.doc.w), json!(session.doc.h));
            Ok(v)
        }
        "file.import.imageSequence" => {
            let files = sequence_files(session, p.required_str("path")?)?;
            let delay = delay.unwrap_or(from_seconds(DEFAULT_DELAY)?);
            let mut pictures = Vec::new();
            for f in &files {
                let img = image::load_from_memory(&session.io.read(f)?).map_err(|e| format!("Cannot read {}: {e}", f.display()))?;
                frames::check_layers(pictures.len() + 1, img.width(), img.height())?;
                let (w, h) = (img.width(), img.height());
                pictures.push((Surface { w, h, fmt: crate::rt_core::color::PixelFormat::rgba8(), data: img.into_rgba8().into_raw() }, delay));
            }
            open_pictures(session, "Image Sequence", pictures, 0);
            let mut v = frames_reply(session);
            (v["width"], v["height"]) = (json!(session.doc.w), json!(session.doc.h));
            Ok(v)
        }
        "file.import.video" => {
            let (media, rate) = export::read_video(session, p.required_str("path")?, p)?;
            let first = media.frame(0)?;
            let (count, duration, size) = (media.len(), media.duration(), (media.w, media.h));
            let mut next = session.v5.motion.synced(session);
            if matches!(next.timeline, Timeline::Frames(_)) {
                return Err("The document has a frame animation. Use `timeline.convert` first.".into());
            }
            session.push_history("Import Video");
            if next.timeline == Timeline::None {
                next.timeline = Timeline::Video(VideoTimeline::new(rate, duration));
            }
            let mut l = crate::rt_core::doc::Layer::new_raster(0, media.name.as_bytes(), 1, 1, Rgba8::transparent());
            l.pixels = first;
            let i = session.doc.add_layer(l);
            let id = session.doc.layers[i].id;
            let key = next.new_id();
            next.media.insert(key, Arc::new(media));
            let v = next.video_mut()?;
            let start = v.current;
            *v.clip_mut(id) = Clip { media: Some(key), ..Clip::new(start, duration) };
            v.extend_to(start + duration);
            session.v5.motion = next;
            Ok(json!({"layer": id, "frames": count, "width": size.0, "height": size.1, "fps": rate.fps(), "duration": to_seconds(duration)}))
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}
