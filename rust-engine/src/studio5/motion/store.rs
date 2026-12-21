//! The timeline in the project file.
//!
//! `timeline` has all values as compressed JSON. The sounds, the frames of video layers and the
//! pattern pixels are in their own chunks. Floating point numbers are text, because the JSON
//! reader of the project can change the last bit of a number.

use std::io::Read;
use std::sync::Arc;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::audio::{AudioClip, MAX_SAMPLES, Sound};
use super::codec::png;
use super::interp::Interp;
use super::media::Media;
use super::model::*;
use super::state::State;
use super::style::{StyleState, TileTable};
use super::time::{FrameRate, MAX_TIME, Ticks};
use crate::studio5::Chunk;

const VERSION: u32 = 1;
const MAX_JSON: u64 = 1 << 29;
const MAX_TILE_PIXELS: u64 = 1 << 28;

struct Num(f64);

impl Serialize for Num {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("{:?}", self.0))
    }
}

impl<'de> Deserialize<'de> for Num {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        text.parse::<f64>().ok().filter(|n| n.is_finite()).map(Num).ok_or_else(|| D::Error::custom("a number is not valid"))
    }
}

#[derive(Serialize, Deserialize)]
enum StoredValue {
    Pair([Num; 2]),
    Number(Num),
    Flag(bool),
    Style(usize),
    Warp(WarpKind, [Num; 3]),
}

#[derive(Serialize, Deserialize)]
struct StoredKey(Ticks, StoredValue, String, Vec<Num>);

#[derive(Serialize, Deserialize)]
struct StoredFrame {
    id: u32,
    name: String,
    delay: Ticks,
    dispose: Dispose,
    opacity: u8,
    /// Layer id, visible, x, y, opacity, style.
    layers: Vec<(u32, bool, i32, i32, u8, usize)>,
}

#[derive(Serialize, Deserialize)]
struct StoredFrames {
    active: usize,
    plays: u32,
    new_layers_in_all_frames: bool,
    propagate_first: bool,
    list: Vec<StoredFrame>,
}

#[derive(Serialize, Deserialize)]
struct StoredClip {
    layer: u32,
    start: Ticks,
    duration: Ticks,
    offset: Ticks,
    speed: u32,
    media: Option<u32>,
    anchor: Option<[Num; 2]>,
    link_mask: Option<[Num; 2]>,
    tracks: Vec<(Prop, Vec<StoredKey>)>,
    intro: Option<Transition>,
    outro: Option<Transition>,
}

#[derive(Serialize, Deserialize)]
struct StoredVideo {
    rate: FrameRate,
    drop_frame: bool,
    start_frame: i64,
    duration: Ticks,
    work: (Ticks, Ticks),
    current: Ticks,
    plays: u32,
    clips: Vec<StoredClip>,
    groups: Vec<VideoGroup>,
    light: Vec<StoredKey>,
    markers: Vec<Marker>,
    onion: OnionSkin,
    subpixel: bool,
}

#[derive(Serialize, Deserialize)]
struct StoredSound {
    id: u32,
    name: String,
    sound: u32,
    start: Ticks,
    offset: Ticks,
    duration: Ticks,
    gain_db: Num,
    pan: Num,
    fade_in: Ticks,
    fade_out: Ticks,
    mute: bool,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    next_id: u32,
    doc_size: (u32, u32),
    styles: Vec<Value>,
    frames: Option<StoredFrames>,
    video: Option<StoredVideo>,
    audio: Vec<StoredSound>,
}

/// The different styles of all frames and keyframes, each one time.
#[derive(Default)]
struct Styles {
    list: Vec<Arc<StyleState>>,
    tiles: TileTable,
}

impl Styles {
    fn index_of(&mut self, s: &Arc<StyleState>) -> usize {
        self.list.iter().position(|x| Arc::ptr_eq(x, s)).unwrap_or_else(|| {
            self.list.push(s.clone());
            self.list.len() - 1
        })
    }

    fn keys(&mut self, t: &Track) -> Vec<StoredKey> {
        t.keys()
            .iter()
            .map(|k| {
                let value = match &k.value {
                    PropValue::Pair(p) => StoredValue::Pair(p.map(Num)),
                    PropValue::Number(n) => StoredValue::Number(Num(*n)),
                    PropValue::Flag(f) => StoredValue::Flag(*f),
                    PropValue::Style(s) => StoredValue::Style(self.index_of(s)),
                    PropValue::Warp(w) => StoredValue::Warp(w.kind, [w.bend, w.horizontal, w.vertical].map(Num)),
                };
                let amounts: Vec<Num> = match k.interp {
                    Interp::Bezier(h) => h.map(Num).into(),
                    Interp::Spring { stiffness, damping, mass } => [stiffness, damping, mass].map(Num).into(),
                    _ => Vec::new(),
                };
                StoredKey(k.time, value, k.interp.name().into(), amounts)
            })
            .collect()
    }
}

pub fn save(state: &State) -> Vec<Chunk> {
    if state.timeline == Timeline::None && state.audio.is_empty() {
        return Vec::new();
    }
    let mut styles = Styles::default();
    let mut stored = Stored {
        version: VERSION,
        next_id: state.next_id,
        doc_size: state.doc_size,
        styles: Vec::new(),
        frames: None,
        video: None,
        audio: Vec::new(),
    };
    match &state.timeline {
        Timeline::None => {}
        Timeline::Frames(a) => {
            let list = a.frames.iter().map(|f| StoredFrame {
                id: f.id,
                name: f.name.clone(),
                delay: f.delay,
                dispose: f.dispose,
                opacity: f.opacity,
                layers: f.layers.iter().map(|(id, l)| (*id, l.visible, l.x, l.y, l.opacity, styles.index_of(&l.style))).collect(),
            });
            stored.frames = Some(StoredFrames {
                list: list.collect(),
                active: a.active,
                plays: a.plays,
                new_layers_in_all_frames: a.new_layers_in_all_frames,
                propagate_first: a.propagate_first,
            });
        }
        Timeline::Video(v) => {
            let clips = v.clips.iter().map(|(id, c)| StoredClip {
                layer: *id,
                start: c.start,
                duration: c.duration,
                offset: c.offset,
                speed: c.speed,
                media: c.media,
                anchor: c.anchor.map(|p| p.map(Num)),
                link_mask: c.link_mask.map(|p| p.map(Num)),
                tracks: c.tracks.iter().map(|(p, t)| (*p, styles.keys(t))).collect(),
                intro: c.intro,
                outro: c.outro,
            });
            let clips: Vec<StoredClip> = clips.collect();
            stored.video = Some(StoredVideo {
                rate: v.rate,
                drop_frame: v.drop_frame,
                start_frame: v.start_frame,
                duration: v.duration,
                work: v.work,
                current: v.current,
                plays: v.plays,
                clips,
                groups: v.groups.clone(),
                light: styles.keys(&v.light),
                markers: v.markers.clone(),
                onion: v.onion,
                subpixel: v.subpixel,
            });
        }
    }
    stored.audio = state
        .audio
        .iter()
        .map(|a| StoredSound {
            id: a.id,
            name: a.name.clone(),
            sound: a.sound,
            start: a.start,
            offset: a.offset,
            duration: a.duration,
            gain_db: Num(a.gain_db),
            pan: Num(a.pan),
            fade_in: a.fade_in,
            fade_out: a.fade_out,
            mute: a.mute,
        })
        .collect();
    let list = std::mem::take(&mut styles.list);
    stored.styles = list.iter().map(|s| s.to_json(&mut styles.tiles)).collect();
    let mut out = vec![Chunk::new("timeline", png::zlib(&serde_json::to_vec(&stored).unwrap_or_default(), 6))];
    for (i, t) in styles.tiles.tiles.iter().enumerate() {
        out.push(Chunk::new(format!("tile/{i}"), png::encode(t, 6)));
    }
    // Only data that a clip uses. Undo can hold more.
    for (id, s) in state.sounds.iter().filter(|(id, _)| state.audio.iter().any(|a| a.sound == **id)) {
        out.push(Chunk::new(format!("sound/{id}"), sound_to_bytes(s)));
    }
    if let Timeline::Video(v) = &state.timeline {
        for (id, m) in state.media.iter().filter(|(id, _)| v.clips.values().any(|c| c.media == Some(**id))) {
            out.push(Chunk::new(format!("media/{id}"), media_to_bytes(m)));
        }
    }
    out
}

fn text(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as u32).to_le_bytes());
    out.extend(s.as_bytes());
}

/// The bytes of the samples are sorted by their place in the number: that compresses better.
fn sound_to_bytes(s: &Sound) -> Vec<u8> {
    let mut out = Vec::new();
    text(&mut out, &s.name);
    out.extend(s.rate.to_le_bytes());
    out.extend(s.channels.to_le_bytes());
    out.extend((s.samples.len() as u64).to_le_bytes());
    let mut raw = Vec::with_capacity(s.samples.len() * 4);
    for k in 0..4 {
        raw.extend(s.samples.iter().map(|v| v.to_le_bytes()[k]));
    }
    out.extend(png::zlib(&raw, 6));
    out
}

fn media_to_bytes(m: &Media) -> Vec<u8> {
    let mut out = Vec::with_capacity(m.bytes() + 64);
    text(&mut out, &m.name);
    for n in [m.w, m.h, m.len() as u32] {
        out.extend(n.to_le_bytes());
    }
    for i in 0..m.len() {
        let file = m.file(i).map_or(&[] as &[u8], |f| f.as_slice());
        out.extend(m.delay(i).to_le_bytes());
        out.extend((file.len() as u32).to_le_bytes());
        out.extend(file);
    }
    out
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let (a, b) = self.0.split_at_checked(n).ok_or("The timeline data is cut off")?;
        self.0 = b;
        Ok(a)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        self.take(N)?.try_into().map_err(|_| "The timeline data is cut off".to_string())
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn text(&mut self) -> Result<String, String> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| "A name in the timeline data is not valid".to_string())
    }
}

fn unpack(data: &[u8], limit: u64) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data).take(limit + 1).read_to_end(&mut out).map_err(|e| format!("The timeline data is damaged: {e}"))?;
    if out.len() as u64 > limit { Err("The timeline data is too large".into()) } else { Ok(out) }
}

fn sound_from_bytes(data: &[u8]) -> Result<Sound, String> {
    let mut r = Reader(data);
    let (name, rate, channels, n) = (r.text()?, r.u32()?, u16::from_le_bytes(r.array()?), u64::from_le_bytes(r.array()?));
    if !(1..=1_000_000).contains(&rate) || !(1..=64).contains(&channels) || n > MAX_SAMPLES as u64 || n % channels as u64 != 0 {
        return Err("A sound in the project has values that are not valid".into());
    }
    let (n, raw) = (n as usize, unpack(r.0, n * 4)?);
    if raw.len() != n * 4 {
        return Err("A sound in the project is cut off".into());
    }
    let sample = |i: usize| f32::from_le_bytes([raw[i], raw[n + i], raw[2 * n + i], raw[3 * n + i]]);
    let samples = (0..n).map(|i| Some(sample(i)).filter(|v| v.is_finite()).unwrap_or(0.0)).collect();
    Ok(Sound { name, rate, channels, samples })
}

fn media_from_bytes(data: &[u8]) -> Result<Media, String> {
    let mut r = Reader(data);
    let (name, w, h, n) = (r.text()?, r.u32()?, r.u32()?, r.u32()? as usize);
    if n > MAX_FRAMES || w > 30_000 || h > 30_000 {
        return Err("A video in the project has values that are not valid".into());
    }
    let mut frames = Vec::new();
    for _ in 0..n {
        let delay = Ticks::from_le_bytes(r.array()?);
        let size = r.u32()? as usize;
        frames.push((delay, Arc::new(r.take(size)?.to_vec())));
    }
    Media::new(name, w, h, frames)
}

fn interp(name: &str, n: &[Num]) -> Option<Interp> {
    let i = match (name, n) {
        ("hold", _) => Interp::Hold,
        ("linear", _) => Interp::Linear,
        ("easeIn", _) => Interp::EaseIn,
        ("easeOut", _) => Interp::EaseOut,
        ("easeInOut", _) => Interp::EaseInOut,
        ("bezier", [a, b, c, d]) => Interp::Bezier([a.0, b.0, c.0, d.0]),
        ("spring", [s, d, m]) => Interp::Spring { stiffness: s.0, damping: d.0, mass: m.0 },
        _ => return None,
    };
    i.is_valid().then_some(i)
}

fn track(prop: Prop, keys: Vec<StoredKey>, styles: &[Arc<StyleState>]) -> Result<Track, String> {
    if keys.len() > MAX_KEYS {
        return Err("The project has too many keyframes".into());
    }
    let mut out = Vec::with_capacity(keys.len());
    for StoredKey(time, value, name, amounts) in keys {
        let value = match value {
            StoredValue::Pair([a, b]) => PropValue::Pair([a.0, b.0]),
            StoredValue::Number(n) => PropValue::Number(n.0),
            StoredValue::Flag(f) => PropValue::Flag(f),
            StoredValue::Style(i) => PropValue::Style(styles.get(i).ok_or("A keyframe uses a style that does not exist")?.clone()),
            StoredValue::Warp(kind, [a, b, c]) => PropValue::Warp(Warp { kind, bend: a.0, horizontal: b.0, vertical: c.0 }),
        };
        if !prop.accepts(&value) || time.unsigned_abs() > MAX_TIME as u64 {
            return Err("A keyframe in the project is not valid".into());
        }
        out.push(Key { time, value, interp: interp(&name, &amounts).ok_or("A keyframe in the project has an unknown movement")? });
    }
    Ok(Track::from_keys(out))
}

pub fn load(state: &mut State, chunks: &[Chunk]) -> Result<(), String> {
    let Some(main) = chunks.iter().find(|c| c.name == "timeline") else { return Ok(()) };
    let stored: Stored = serde_json::from_slice(&unpack(&main.data, MAX_JSON)?).map_err(|e| format!("The timeline data is not valid: {e}"))?;
    if stored.version > VERSION {
        return Err("A newer version of the program wrote this timeline".into());
    }
    let mut tiles = Vec::new();
    while let Some(c) = chunks.iter().find(|c| c.name == format!("tile/{}", tiles.len())) {
        tiles.push(Arc::new(png::decode(&c.data, image::ImageFormat::Png, MAX_TILE_PIXELS)?));
    }
    let styles = stored.styles.iter().map(|s| StyleState::from_json(s, &tiles).map(Arc::new)).collect::<Result<Vec<_>, _>>()?;
    let mut next =
        State { next_id: stored.next_id, doc_size: stored.doc_size, cache: state.cache.clone(), playback: state.playback, ..State::default() };
    let time = |t: Ticks| if (0..=MAX_TIME).contains(&t) { Ok(t) } else { Err("The timeline data has a time that is not valid".to_string()) };
    for c in chunks {
        let id = |prefix: &str| c.name.strip_prefix(prefix).and_then(|n| n.parse::<u32>().ok());
        if let Some(id) = id("sound/") {
            next.sounds.insert(id, Arc::new(sound_from_bytes(&c.data)?));
        } else if let Some(id) = id("media/") {
            next.media.insert(id, Arc::new(media_from_bytes(&c.data)?));
        }
    }
    if let Some(f) = stored.frames {
        if f.list.is_empty() || f.list.len() > MAX_FRAMES {
            return Err("The timeline data has a wrong number of frames".into());
        }
        let mut frames = Vec::with_capacity(f.list.len());
        let mut total: Ticks = 0;
        for s in f.list {
            total = time(total + time(s.delay)?)?;
            let mut layers = std::collections::BTreeMap::new();
            for (id, visible, x, y, opacity, style) in s.layers {
                let style = styles.get(style).ok_or("A frame uses a style that does not exist")?.clone();
                layers.insert(id, LayerState { visible, x, y, opacity, style });
            }
            frames.push(Arc::new(AnimFrame { id: s.id, name: s.name, delay: s.delay, dispose: s.dispose, opacity: s.opacity, layers }));
        }
        let active = f.active.min(frames.len() - 1);
        let (new_layers_in_all_frames, propagate_first) = (f.new_layers_in_all_frames, f.propagate_first);
        next.timeline = Timeline::Frames(FrameAnimation { frames, active, plays: f.plays, new_layers_in_all_frames, propagate_first });
    } else if let Some(s) = stored.video {
        let mut v = VideoTimeline::new(s.rate, time(s.duration)?.max(1));
        if s.start_frame.unsigned_abs() > 1u64 << 40
            || s.markers.len() > MAX_MARKERS
            || !(1..=1000).contains(&s.onion.step)
            || s.onion.before.max(s.onion.after) > 8
        {
            return Err("The timeline data has a value that is not valid".into());
        }
        (v.drop_frame, v.start_frame, v.plays, v.onion, v.subpixel) =
            (s.drop_frame && s.rate.supports_drop_frame(), s.start_frame, s.plays, s.onion, s.subpixel);
        v.work = (time(s.work.0)?, time(s.work.1)?.min(v.duration));
        if v.work.0 >= v.work.1 {
            v.work = (0, v.duration);
        }
        v.current = time(s.current)?.min(v.duration);
        v.light = track(Prop::GlobalLight, s.light, &styles)?;
        for m in &s.markers {
            time(m.time)?;
            time(m.duration)?;
        }
        (v.markers, v.groups) = (s.markers, s.groups);
        for c in s.clips {
            let mut clip = Clip::new(time(c.start)?, time(c.duration)?);
            if c.offset.unsigned_abs() > MAX_TIME as u64 || time(clip.end()).is_err() || !(1..=1_000_000).contains(&c.speed) {
                return Err("A clip in the project is not valid".into());
            }
            if c.media.is_some_and(|m| !next.media.contains_key(&m)) {
                return Err("The frames of a video layer are missing in the project".into());
            }
            (clip.offset, clip.speed, clip.media, clip.intro, clip.outro) = (c.offset, c.speed, c.media, c.intro, c.outro);
            clip.anchor = c.anchor.map(|p| p.map(|n| n.0));
            clip.link_mask = c.link_mask.map(|p| p.map(|n| n.0));
            for t in [clip.intro, clip.outro].into_iter().flatten() {
                time(t.duration)?;
            }
            for (prop, keys) in c.tracks {
                clip.tracks.insert(prop, track(prop, keys, &styles)?);
            }
            v.clips.insert(c.layer, Arc::new(clip));
        }
        next.timeline = Timeline::Video(v);
    }
    for a in stored.audio {
        let (gain_db, pan) = (a.gain_db.0, a.pan.0);
        if !next.sounds.contains_key(&a.sound) {
            return Err("The data of a sound is missing in the project".into());
        }
        if gain_db.abs() > 200.0 || pan.abs() > 1.0 {
            return Err("A sound in the project has values that are not valid".into());
        }
        let clip = AudioClip {
            id: a.id,
            name: a.name,
            sound: a.sound,
            start: time(a.start)?,
            offset: time(a.offset)?,
            duration: time(a.duration)?,
            gain_db,
            pan,
            fade_in: time(a.fade_in)?,
            fade_out: time(a.fade_out)?,
            mute: a.mute,
        };
        next.audio.push(clip);
    }
    *state = next;
    Ok(())
}
