//! The timeline data: frame animation, video timeline, clips, keyframes, markers.
//!
//! All state refers to layers by `layer.id`, so it stays correct when layers move in the stack.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::interp::Interp;
use super::style::{StyleState, lerp, lerp_angle};
use super::time::{FrameRate, MAX_TIME, SECOND, Ticks, scale_floor};
use crate::rt_core::color::BlendMode;

/// Limits for lists, so that a damaged project file or a wrong parameter cannot use all memory.
pub const MAX_FRAMES: usize = 20_000;
pub const MAX_KEYS: usize = 100_000;
pub const MAX_MARKERS: usize = 10_000;

/// The two timeline types. A document has none, or one of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Timeline {
    #[default]
    None,
    Frames(FrameAnimation),
    Video(VideoTimeline),
}

// ---------------------------------------------------------------------------------------------
// Frame animation
// ---------------------------------------------------------------------------------------------

/// What happens to the picture of a frame before the next frame starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Dispose {
    /// The next frame starts with an empty canvas. The encoder selects the best file operation.
    #[default]
    Auto,
    /// The picture stays below the next frame.
    Keep,
    /// The canvas becomes empty.
    Background,
    /// The canvas shows again what it had before this frame.
    Previous,
}

pub const DISPOSE_NAMES: &[&str] = &["auto", "keep", "background", "previous"];

impl Dispose {
    pub fn name(self) -> &'static str {
        DISPOSE_NAMES[self as usize]
    }

    pub fn from_name(s: &str) -> Option<Dispose> {
        let all = [Dispose::Auto, Dispose::Keep, Dispose::Background, Dispose::Previous];
        all.into_iter().find(|d| d.name().eq_ignore_ascii_case(s))
    }
}

/// The state of one layer in one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerState {
    pub visible: bool,
    pub x: i32,
    pub y: i32,
    pub opacity: u8,
    pub style: Arc<StyleState>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnimFrame {
    /// Stable number for the UI.
    pub id: u32,
    pub name: String,
    pub delay: Ticks,
    pub dispose: Dispose,
    /// Opacity of the complete picture, 0 to 255.
    pub opacity: u8,
    /// Layer states by layer id. A layer without an entry has the state of the document.
    pub layers: BTreeMap<u32, LayerState>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrameAnimation {
    pub frames: Vec<Arc<AnimFrame>>,
    /// The frame that the document shows. The document always has the current state of this frame.
    pub active: usize,
    /// How often the animation plays. 0 means forever.
    pub plays: u32,
    /// A new layer is visible in all frames, not only in the active frame.
    pub new_layers_in_all_frames: bool,
    /// A change in the first frame changes all other frames too.
    pub propagate_first: bool,
}

impl FrameAnimation {
    pub fn duration(&self) -> Ticks {
        self.frames.iter().map(|f| f.delay).sum()
    }

    /// The frame that shows at the time `t`. A time after the end gives the last frame.
    pub fn frame_at(&self, t: Ticks) -> usize {
        let mut end = 0;
        for (i, f) in self.frames.iter().enumerate() {
            end += f.delay;
            if t < end {
                return i;
            }
        }
        self.frames.len().saturating_sub(1)
    }

    pub fn frame_start(&self, index: usize) -> Ticks {
        self.frames.iter().take(index).map(|f| f.delay).sum()
    }
}

// ---------------------------------------------------------------------------------------------
// Keyframes
// ---------------------------------------------------------------------------------------------

/// A property that can have keyframes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Prop {
    /// The layer offset in document pixels.
    Position,
    /// Horizontal and vertical scale in percent.
    Scale,
    /// Clockwise rotation in degrees. Values above 360 make more than one turn.
    Rotation,
    /// Percent.
    Opacity,
    Visible,
    /// Displacement of the layer mask in pixels.
    MaskPosition,
    MaskEnabled,
    Style,
    TextWarp,
    /// Angle and altitude in degrees. This track belongs to the document.
    GlobalLight,
}

pub const PROP_NAMES: &[&str] =
    &["position", "scale", "rotation", "opacity", "visible", "maskPosition", "maskEnabled", "style", "textWarp", "globalLight"];

impl Prop {
    pub const ALL: [Prop; 10] = [
        Prop::Position,
        Prop::Scale,
        Prop::Rotation,
        Prop::Opacity,
        Prop::Visible,
        Prop::MaskPosition,
        Prop::MaskEnabled,
        Prop::Style,
        Prop::TextWarp,
        Prop::GlobalLight,
    ];

    pub fn name(self) -> &'static str {
        PROP_NAMES[self as usize]
    }

    pub fn from_name(s: &str) -> Option<Prop> {
        Prop::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(s))
    }

    /// Checks the type and the range of a value for this property.
    pub fn accepts(self, v: &PropValue) -> bool {
        let within = |n: f64, max: f64| n.is_finite() && n.abs() <= max;
        match (self, v) {
            (Prop::Position | Prop::MaskPosition, PropValue::Pair(p)) => p.iter().all(|n| within(*n, 1.0e6)),
            (Prop::Scale, PropValue::Pair(p)) => p.iter().all(|n| within(*n, 100_000.0)),
            (Prop::GlobalLight, PropValue::Pair([a, h])) => within(*a, 360.0) && (0.0..=90.0).contains(h),
            (Prop::Rotation, PropValue::Number(n)) => within(*n, 1.0e6),
            (Prop::Opacity, PropValue::Number(n)) => (0.0..=100.0).contains(n),
            (Prop::Visible | Prop::MaskEnabled, PropValue::Flag(_)) => true,
            (Prop::Style, PropValue::Style(_)) => true,
            (Prop::TextWarp, PropValue::Warp(w)) => [w.bend, w.horizontal, w.vertical].iter().all(|n| within(*n, 100.0)),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WarpKind {
    #[default]
    None,
    Arc,
    Wave,
    Flag,
    Bulge,
}

pub const WARP_NAMES: &[&str] = &["none", "arc", "wave", "flag", "bulge"];

impl WarpKind {
    pub const ALL: [WarpKind; 5] = [WarpKind::None, WarpKind::Arc, WarpKind::Wave, WarpKind::Flag, WarpKind::Bulge];

    pub fn name(self) -> &'static str {
        WARP_NAMES[self as usize]
    }

    pub fn from_name(s: &str) -> Option<WarpKind> {
        Self::ALL.into_iter().find(|k| k.name().eq_ignore_ascii_case(s))
    }
}

/// A text warp. All amounts are in percent, -100 to 100.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Warp {
    pub kind: WarpKind,
    pub bend: f64,
    pub horizontal: f64,
    pub vertical: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PropValue {
    Pair([f64; 2]),
    Number(f64),
    Flag(bool),
    Style(Arc<StyleState>),
    Warp(Warp),
}

/// The value at the fraction `t` of the way from `a` to `b`.
pub fn mix(prop: Prop, a: &PropValue, b: &PropValue, t: f64) -> PropValue {
    if t == 0.0 {
        return a.clone();
    }
    match (a, b) {
        (PropValue::Pair(x), PropValue::Pair(y)) => PropValue::Pair(match prop {
            Prop::GlobalLight => [lerp_angle(x[0], y[0], t), lerp(x[1], y[1], t).clamp(0.0, 90.0)],
            _ => [lerp(x[0], y[0], t), lerp(x[1], y[1], t)],
        }),
        (PropValue::Number(x), PropValue::Number(y)) => {
            let v = lerp(*x, *y, t);
            PropValue::Number(if prop == Prop::Opacity { v.clamp(0.0, 100.0) } else { v })
        }
        (PropValue::Style(x), PropValue::Style(y)) => PropValue::Style(if x == y { x.clone() } else { Arc::new(StyleState::mix(x, y, t)) }),
        (PropValue::Warp(x), PropValue::Warp(y)) => {
            // "None" is the same as each other kind with the amount 0.
            let kind = if x.kind == WarpKind::None { y.kind } else { x.kind };
            let amounts = |w: &Warp| if w.kind == kind { [w.bend, w.horizontal, w.vertical] } else { [0.0; 3] };
            if x.kind != WarpKind::None && y.kind != WarpKind::None && x.kind != y.kind {
                return a.clone();
            }
            let (p, q) = (amounts(x), amounts(y));
            let at = |i: usize| lerp(p[i], q[i], t).clamp(-100.0, 100.0);
            PropValue::Warp(Warp { kind, bend: at(0), horizontal: at(1), vertical: at(2) })
        }
        _ => a.clone(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    /// Source time of the clip. For the global light it is the timeline time.
    pub time: Ticks,
    pub value: PropValue,
    /// The movement from this keyframe to the next one.
    pub interp: Interp,
}

/// Keyframes in ascending order of time. Two keyframes never have the same time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    keys: Vec<Key>,
}

impl Track {
    pub fn keys(&self) -> &[Key] {
        &self.keys
    }

    /// Builds a track from keys in any order. The last key with the same time wins.
    pub fn from_keys(keys: impl IntoIterator<Item = Key>) -> Track {
        let mut t = Track { keys: keys.into_iter().collect() };
        t.keys.sort_by_key(|k| k.time);
        t.keys.reverse();
        t.keys.dedup_by_key(|k| k.time);
        t.keys.reverse();
        t
    }

    /// Adds a key, or replaces the key with the same time. Returns its index.
    pub fn insert(&mut self, key: Key) -> usize {
        match self.keys.binary_search_by_key(&key.time, |k| k.time) {
            Ok(i) => {
                self.keys[i] = key;
                i
            }
            Err(i) => {
                self.keys.insert(i, key);
                i
            }
        }
    }

    pub fn remove(&mut self, index: usize) -> Option<Key> {
        (index < self.keys.len()).then(|| self.keys.remove(index))
    }

    pub fn retain(&mut self, keep: impl FnMut(&Key) -> bool) {
        self.keys.retain(keep);
    }

    /// Changes values without a change of the times.
    pub fn map_values(&mut self, mut f: impl FnMut(&mut PropValue)) {
        self.keys.iter_mut().for_each(|k| f(&mut k.value));
    }

    /// The nearest key that is not more than `tolerance` away from `t`.
    pub fn find_near(&self, t: Ticks, tolerance: Ticks) -> Option<usize> {
        let i = (0..self.keys.len()).min_by_key(|&i| (self.keys[i].time - t).abs())?;
        ((self.keys[i].time - t).abs() <= tolerance).then_some(i)
    }

    /// The value at `t`. Before the first key and after the last key the value does not change.
    pub fn value_at(&self, prop: Prop, t: Ticks) -> Option<PropValue> {
        let next = self.keys.partition_point(|k| k.time <= t);
        if next == 0 {
            return self.keys.first().map(|k| k.value.clone());
        }
        let a = &self.keys[next - 1];
        let Some(b) = self.keys.get(next) else { return Some(a.value.clone()) };
        let length = (b.time - a.time) as f64;
        let u = (t - a.time) as f64 / length;
        Some(mix(prop, &a.value, &b.value, a.interp.progress(u, length / SECOND as f64)))
    }

    /// True when all keys have the same value.
    pub fn is_constant(&self) -> bool {
        self.keys.windows(2).all(|w| w[0].value == w[1].value)
    }
}

// ---------------------------------------------------------------------------------------------
// Video timeline
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionKind {
    /// From or to transparency.
    Fade,
    /// The previous clip of the video group changes into this clip.
    CrossFade,
    Black,
    White,
    Color,
}

pub const TRANSITION_NAMES: &[&str] = &["fade", "crossFade", "black", "white", "color"];

impl TransitionKind {
    pub fn name(self) -> &'static str {
        TRANSITION_NAMES[self as usize]
    }

    pub fn from_name(s: &str) -> Option<Self> {
        use TransitionKind::*;
        [Fade, CrossFade, Black, White, Color].into_iter().find(|k| k.name().eq_ignore_ascii_case(s))
    }
}

/// A transition at the start or at the end of a clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration: Ticks,
    /// The color for [`TransitionKind::Color`].
    pub color: [u8; 3],
}

impl Transition {
    /// The color that the picture fades to, for the kinds with a color.
    pub fn solid(&self) -> Option<[u8; 3]> {
        match self.kind {
            TransitionKind::Black => Some([0; 3]),
            TransitionKind::White => Some([255; 3]),
            TransitionKind::Color => Some(self.color),
            TransitionKind::Fade | TransitionKind::CrossFade => None,
        }
    }
}

/// The playback speed 100 %.
pub const NORMAL_SPEED: u32 = 10_000;

/// The time range of one layer, with its keyframes.
///
/// A clip has a source time and a timeline time. The keyframes use the source time. So they move
/// with the clip, a trim does not move them, and a higher speed also plays them faster.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    /// The in point on the timeline.
    pub start: Ticks,
    /// The length on the timeline.
    pub duration: Ticks,
    /// The source time at the in point.
    pub offset: Ticks,
    /// Speed in 1/100 percent: 10 000 is the normal speed.
    pub speed: u32,
    /// Id of the frames for a video layer.
    pub media: Option<u32>,
    /// The center for scale and rotation in layer pixels. `None` uses the center of the content.
    pub anchor: Option<[f64; 2]>,
    /// The layer mask moves, turns and scales with the layer. The value is the layer offset that
    /// belongs to the mask in the document.
    pub link_mask: Option<[f64; 2]>,
    pub tracks: BTreeMap<Prop, Track>,
    pub intro: Option<Transition>,
    pub outro: Option<Transition>,
}

impl Clip {
    pub fn new(start: Ticks, duration: Ticks) -> Clip {
        Clip {
            start,
            duration,
            offset: 0,
            speed: NORMAL_SPEED,
            media: None,
            anchor: None,
            link_mask: None,
            tracks: BTreeMap::new(),
            intro: None,
            outro: None,
        }
    }

    /// The first time after the clip.
    pub fn end(&self) -> Ticks {
        self.start + self.duration
    }

    pub fn contains(&self, t: Ticks) -> bool {
        t >= self.start && t < self.end()
    }

    pub fn source_time(&self, t: Ticks) -> Ticks {
        self.offset + scale_floor(t - self.start, self.speed as i64, NORMAL_SPEED as i64)
    }

    /// The first timeline time that shows the source time `s` or a later one.
    pub fn timeline_time(&self, s: Ticks) -> Ticks {
        self.start - scale_floor(self.offset - s, NORMAL_SPEED as i64, self.speed.max(1) as i64)
    }

    pub fn value_at(&self, prop: Prop, t: Ticks) -> Option<PropValue> {
        self.tracks.get(&prop)?.value_at(prop, self.source_time(t))
    }
}

/// Clips that play one after the other in one row of the timeline panel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoGroup {
    pub id: u32,
    pub name: String,
    /// Layer ids in the order of time.
    pub layers: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub id: u32,
    pub time: Ticks,
    pub duration: Ticks,
    pub name: String,
    pub comment: String,
    pub color: [u8; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnionSkin {
    pub enabled: bool,
    pub before: u32,
    pub after: u32,
    /// Distance in frames between two skins.
    pub step: u32,
    /// Opacity in percent of the nearest skin and of the farthest skin.
    pub max_opacity: u8,
    pub min_opacity: u8,
    #[serde(with = "crate::studio5::blend::json")]
    pub blend: BlendMode,
}

impl Default for OnionSkin {
    fn default() -> Self {
        Self { enabled: false, before: 1, after: 1, step: 1, max_opacity: 50, min_opacity: 25, blend: BlendMode::Normal }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoTimeline {
    pub rate: FrameRate,
    pub drop_frame: bool,
    /// The timecode of frame 0, as a frame number.
    pub start_frame: i64,
    pub duration: Ticks,
    /// First time and end time of the work area.
    pub work: (Ticks, Ticks),
    /// The playhead.
    pub current: Ticks,
    /// How often an export plays. 0 means forever.
    pub plays: u32,
    /// Clips by layer id. A layer without a clip shows for the complete duration.
    pub clips: BTreeMap<u32, Arc<Clip>>,
    pub groups: Vec<VideoGroup>,
    /// Keyframes of the global light.
    pub light: Track,
    pub markers: Vec<Marker>,
    pub onion: OnionSkin,
    /// Moves layers in fractions of a pixel. Without it a moved layer keeps its exact pixels.
    pub subpixel: bool,
}

impl VideoTimeline {
    pub fn new(rate: FrameRate, duration: Ticks) -> VideoTimeline {
        VideoTimeline {
            rate,
            drop_frame: rate.supports_drop_frame(),
            start_frame: 0,
            duration,
            work: (0, duration),
            current: 0,
            plays: 1,
            clips: BTreeMap::new(),
            groups: Vec::new(),
            light: Track::default(),
            markers: Vec::new(),
            onion: OnionSkin::default(),
            subpixel: false,
        }
    }

    pub fn frame_count(&self) -> i64 {
        self.rate.frame_count(self.duration)
    }

    /// The clip of a layer. A layer without a clip gets one for the complete duration.
    pub fn clip(&self, layer: u32) -> Clip {
        self.clips.get(&layer).map_or_else(|| Clip::new(0, self.duration), |c| (**c).clone())
    }

    /// The clip for a change. This function creates it when the layer has none.
    pub fn clip_mut(&mut self, layer: u32) -> &mut Clip {
        let duration = self.duration;
        Arc::make_mut(self.clips.entry(layer).or_insert_with(|| Arc::new(Clip::new(0, duration))))
    }

    /// Makes the timeline longer when a clip ends later. The work area follows when it covered
    /// the complete timeline.
    pub fn extend_to(&mut self, end: Ticks) {
        let end = end.min(MAX_TIME);
        if end > self.duration {
            if self.work.1 == self.duration {
                self.work.1 = end;
            }
            self.duration = end;
        }
    }

    pub fn group_of(&self, layer: u32) -> Option<usize> {
        self.groups.iter().position(|g| g.layers.contains(&layer))
    }

    pub fn timecode(&self, t: Ticks) -> String {
        self.rate.timecode(self.rate.frame_at(t) + self.start_frame, self.drop_frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(time: Ticks, v: f64, interp: Interp) -> Key {
        Key { time, value: PropValue::Number(v), interp }
    }

    fn number(v: Option<PropValue>) -> f64 {
        match v {
            Some(PropValue::Number(n)) => n,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn names_and_enums_agree() {
        for (i, p) in Prop::ALL.into_iter().enumerate() {
            assert_eq!((p.name(), Prop::from_name(p.name())), (PROP_NAMES[i], Some(p)));
        }
        for n in DISPOSE_NAMES {
            assert_eq!(Dispose::from_name(n).unwrap().name(), *n);
        }
        for n in TRANSITION_NAMES {
            assert_eq!(TransitionKind::from_name(n).unwrap().name(), *n);
        }
        for n in WARP_NAMES {
            assert_eq!(WarpKind::from_name(n).unwrap().name(), *n);
        }
    }

    #[test]
    fn a_track_interpolates_between_keys_and_holds_outside() {
        let s = SECOND;
        let t = Track::from_keys([key(4 * s, 30.0, Interp::Linear), key(s, 10.0, Interp::Linear), key(2 * s, 20.0, Interp::Hold)]);
        let at = |x: Ticks| number(t.value_at(Prop::Rotation, x));
        assert_eq!((at(-s), at(0), at(s)), (10.0, 10.0, 10.0));
        assert_eq!(at(s + s / 2), 15.0);
        assert_eq!((at(2 * s), at(3 * s), at(4 * s - 1)), (20.0, 20.0, 20.0), "hold");
        assert_eq!((at(4 * s), at(99 * s)), (30.0, 30.0));
        assert_eq!(Track::default().value_at(Prop::Rotation, 0), None);
    }

    #[test]
    fn a_new_key_replaces_the_key_at_the_same_time() {
        let mut t = Track::from_keys([key(5, 1.0, Interp::Hold), key(5, 2.0, Interp::Hold), key(3, 0.0, Interp::Hold)]);
        assert_eq!(t.keys().len(), 2);
        assert_eq!(number(t.value_at(Prop::Rotation, 5)), 2.0, "the last one wins");
        assert_eq!(t.insert(key(5, 7.0, Interp::Hold)), 1);
        assert_eq!(t.insert(key(4, 7.0, Interp::Hold)), 1);
        assert_eq!(t.keys().len(), 3);
        assert_eq!((t.find_near(6, 1), t.find_near(6, 0), Track::default().find_near(0, 9)), (Some(2), None, None));
        assert!(t.remove(3).is_none() && t.remove(0).is_some());
    }

    #[test]
    fn opacity_stays_in_its_range_with_overshoot() {
        let curve = Interp::Bezier([0.3, 0.0, 0.3, 2.0]);
        let t = Track::from_keys([key(0, 20.0, curve), key(SECOND, 100.0, Interp::Hold)]);
        for k in 0..100 {
            let v = number(t.value_at(Prop::Opacity, SECOND / 100 * k));
            assert!((0.0..=100.0).contains(&v));
        }
        assert!((0..100).any(|k| number(t.value_at(Prop::Rotation, SECOND / 100 * k)) > 105.0), "a rotation goes past its target");
    }

    #[test]
    fn a_warp_can_grow_from_none() {
        let arc = PropValue::Warp(Warp { kind: WarpKind::Arc, bend: 40.0, horizontal: 10.0, vertical: 0.0 });
        let none = PropValue::Warp(Warp::default());
        let half = Warp { kind: WarpKind::Arc, bend: 20.0, horizontal: 5.0, vertical: 0.0 };
        assert_eq!(mix(Prop::TextWarp, &none, &arc, 0.5), PropValue::Warp(half));
        assert_eq!(mix(Prop::TextWarp, &arc, &none, 0.5), PropValue::Warp(half));
        let wave = PropValue::Warp(Warp { kind: WarpKind::Wave, bend: 90.0, ..Default::default() });
        assert_eq!(mix(Prop::TextWarp, &arc, &wave, 0.5), arc, "two different kinds do not mix");
    }

    #[test]
    fn values_have_a_type_and_a_range() {
        assert!(Prop::Opacity.accepts(&PropValue::Number(100.0)));
        assert!(!Prop::Opacity.accepts(&PropValue::Number(100.1)));
        assert!(!Prop::Opacity.accepts(&PropValue::Flag(true)));
        assert!(!Prop::Position.accepts(&PropValue::Pair([f64::NAN, 0.0])));
        assert!(!Prop::Scale.accepts(&PropValue::Pair([f64::INFINITY, 0.0])));
        assert!(Prop::Scale.accepts(&PropValue::Pair([-100.0, 100.0])), "a negative scale is a flip");
        assert!(!Prop::GlobalLight.accepts(&PropValue::Pair([0.0, 91.0])));
    }

    #[test]
    fn clip_times_convert_in_both_directions() {
        for speed in [100, 2_500, 3_333, NORMAL_SPEED, 13_700, 40_000, 1_000_000] {
            let c = Clip { offset: 12_345, speed, ..Clip::new(777, SECOND * 60) };
            assert_eq!(c.source_time(c.start), c.offset);
            for s in [12_345, 12_346, 99_999, SECOND, SECOND * 7 + 3] {
                let t = c.timeline_time(s);
                assert!(c.source_time(t) >= s, "speed {speed}");
                assert!(c.source_time(t - 1) < s, "speed {speed}");
            }
        }
        let c = Clip::new(10, 5);
        assert_eq!((c.contains(9), c.contains(10), c.contains(14), c.contains(15)), (false, true, true, false));
    }

    #[test]
    fn frame_lookup_uses_the_delays() {
        let frame = |id, delay| {
            Arc::new(AnimFrame { id, name: String::new(), delay, dispose: Dispose::Auto, opacity: 255, layers: BTreeMap::new() })
        };
        let a = FrameAnimation {
            frames: vec![frame(1, 10), frame(2, 0), frame(3, 5)],
            active: 0,
            plays: 0,
            new_layers_in_all_frames: true,
            propagate_first: false,
        };
        assert_eq!([0, 9, 10, 14, 15, 99].map(|t| a.frame_at(t)), [0, 0, 2, 2, 2, 2]);
        assert_eq!((a.duration(), a.frame_start(2)), (15, 10));
    }
}
